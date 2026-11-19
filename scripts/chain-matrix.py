#!/usr/bin/env python3
"""Measure which (primary, aux) protocol pairs carry traffic in a chain (iteration 52).

# What this is, and what it is not

This is a **measurement rig**, not a product feature. It lives in `scripts/` and is not part of any
crate, because it exists to answer one question with evidence and then stop: *for which pairs of
supported protocols does the chain the product compiles actually carry a request?* The product's own
builders (`chain_in_inbound`, `chain_in_rule`, `chain_hop_socks`, `chain_hop_xray`, `set_detour`,
`strip_domain_resolver`, `ensure_dialer_proxy`) are pure functions of JSON, and their shapes are
pinned by `crates/neko-runtime/tests/chain_golden.rs`. This script emits **those exact shapes** —
see `chain_in_inbound()` and friends below, which mirror the Rust one for one. If the Rust changes,
the golden test fails; if this drifts, the matrix measures something the product does not build.
`--self-check` compares the emitted shapes against the invariants the golden test asserts.

# The topology

    curl ──► aux inbound ──► aux proxy outbound ──(detour)──► chain-hop SOCKS
                                                                    │
                                                                    ▼
                                                        primary chain-in (SOCKS)
                                                                    │
                                              route rule: inbound=chain-in → outbound=proxy
                                                                    │
                                                                    ▼
                                                     primary proxy outbound ──► primary server
                                                                    │
                                                                    ▼
                                                          dials the aux server ──► origin

So the request genuinely crosses **two** proxy protocols: the primary's and the aux's.

# Usage

    python3 scripts/chain-matrix.py                 # the full matrix
    python3 scripts/chain-matrix.py --only socks,vless-ws-tls
    python3 scripts/chain-matrix.py --json out.json --md out.md

Environment: the engines are taken from `target/nekotui-tools/bin` unless `NEKOTUI_SING_BOX` /
`NEKOTUI_XRAY` override them. Proxy variables are stripped from every child **and** from this
process's own view, because a Go engine taught us that lesson (see `ADR-0143`).
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

# ---------------------------------------------------------------------------------------------
# Environment hygiene: nothing here may inherit a proxy, and nothing here may set one.
# ---------------------------------------------------------------------------------------------
for _key in (
    "HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy",
    "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy",
):
    os.environ.pop(_key, None)

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "nekotui-tools" / "bin"
SING_BOX = Path(os.environ.get("NEKOTUI_SING_BOX", BIN / "sing-box"))
XRAY = Path(os.environ.get("NEKOTUI_XRAY", BIN / "xray"))

# The chain session's fixed facts (mirrors `CD-05`; the password is 32 bytes of base64 upstream and
# this is the same length so the redactor's rule would hold if this ever met it).
CHAIN_USER = "chain"
CHAIN_PASSWORD = base64.b64encode(b"chain-matrix-session-password").decode()
UUID = "00000000-0000-4000-8000-000000000052"
SS_PASSWORD = "matrix-ss-password"
TROJAN_PASSWORD = "matrix-trojan-password"
SS_METHOD = "aes-128-gcm"
SS_METHOD_XRAY = "chacha20-poly1305"  # classified `RequiredBackend::Xray` by `required_backend`

START_TIMEOUT = 8.0
PROBE_TIMEOUT = 12.0

# The public target a WARP-egress cell must use. A `wgx` node's egress is Cloudflare, so a loopback
# origin is unreachable through it — the only honest target is one on the public internet, and the
# only honest answer is the product's own verdict: `warp=on`/`warp=plus` (`warp/probe.rs::TRACE_URL`).
TRACE_URL = "https://www.cloudflare.com/cdn-cgi/trace"

# The WARP WireGuard nodes a `wgx` fixture is built from. They are read from the production
# catalogue rather than invented, because the account **is** the node: a synthetic key pair would
# start a sidecar and carry nothing. The file is a JSON array of `servers.spec_json` rows, mode 0600.
#
# Two are loaded, not one, because the two roles must not share an account: a Primary and an AUX both
# built from the same WARP registration would be two WireGuard sessions with one key, which the peer
# cannot tell apart — a conflict of the rig's making, not of the product's.
WARP_NODES = Path(os.environ.get("NEKOTUI_WARP_NODES",
                                 ROOT / "tmp" / "chain-matrix" / "warp-nodes.json"))
# The names the two WARP nodes take in the matrix. `wgx` is the product's own spelling of the node
# kind; the second is suffixed so a cell can name which registration each side used.
WARP_KIND_NAMES = ["wgx", "wgx-b"]


# ---------------------------------------------------------------------------------------------
# The product's own chain shapes, transcribed (see the module docstring).
# ---------------------------------------------------------------------------------------------
def chain_in_inbound(port: int) -> dict:
    return {
        "type": "socks",
        "tag": "chain-in",
        "listen": "127.0.0.1",
        "listen_port": port,
        "users": [{"username": CHAIN_USER, "password": CHAIN_PASSWORD}],
    }


def chain_in_rule() -> dict:
    return {"inbound": ["chain-in"], "outbound": "proxy"}


def chain_hop_socks(port: int) -> dict:
    return {
        "type": "socks",
        "tag": "chain-hop",
        "server": "127.0.0.1",
        "server_port": port,
        "version": "5",
        "username": CHAIN_USER,
        "password": CHAIN_PASSWORD,
    }


def chain_hop_xray(port: int) -> dict:
    return {
        "tag": "chain-hop",
        "protocol": "socks",
        "settings": {
            "servers": [{
                "address": "127.0.0.1",
                "port": port,
                "users": [{"user": CHAIN_USER, "pass": CHAIN_PASSWORD}],
            }],
        },
    }


def set_detour(outbound: dict) -> dict:
    outbound["detour"] = "chain-hop"
    return outbound


def strip_domain_resolver(outbound: dict) -> dict:
    outbound.pop("domain_resolver", None)
    return outbound


def ensure_dialer_proxy(outbound: dict) -> dict:
    stream = outbound.setdefault("streamSettings", {})
    sockopt = stream.setdefault("sockopt", {})
    sockopt["dialerProxy"] = "chain-hop"
    return outbound


# ---------------------------------------------------------------------------------------------
# Ports and processes
# ---------------------------------------------------------------------------------------------
def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def wait_port(port: int, timeout: float) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.4):
                return True
        except OSError:
            time.sleep(0.1)
    return False


class Proc:
    """One child engine, with its own log file so a failure can be read afterwards."""

    def __init__(self, argv: list[str], log_path: Path, cwd: Path):
        self.argv = argv
        self.log_path = log_path
        self.log = open(log_path, "wb")  # noqa: SIM115 - closed in stop()
        self.proc = subprocess.Popen(
            argv, stdout=self.log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
            cwd=cwd, env={},  # an empty environment: nothing ambient may move a dial
        )

    def alive(self) -> bool:
        return self.proc.poll() is None

    def stop(self) -> None:
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)
        self.log.close()

    def text(self) -> str:
        try:
            return self.log_path.read_text(errors="replace")
        except OSError:
            return ""


# ---------------------------------------------------------------------------------------------
# The origin: an HTTP server whose body proves which path the request took.
# ---------------------------------------------------------------------------------------------
ORIGIN_BODY = b"chain-matrix-origin-ok"


class OriginHandler(BaseHTTPRequestHandler):
    def do_GET(self):  # noqa: N802 - stdlib's spelling
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(ORIGIN_BODY)))
        self.end_headers()
        self.wfile.write(ORIGIN_BODY)

    def log_message(self, *args):  # silence
        pass


def start_origin() -> tuple[HTTPServer, int]:
    server = HTTPServer(("127.0.0.1", 0), OriginHandler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, port


# ---------------------------------------------------------------------------------------------
# TLS material
# ---------------------------------------------------------------------------------------------
def make_tls(work: Path) -> tuple[Path, Path, str]:
    """A localhost TLS pair, plus the leaf's SHA-256 in the **hex** spelling Xray pins by.

    Xray 26 removed `allowInsecure` (`infra/conf/transport_security.go:361`) and its own error names
    `pinnedPeerCertSha256` as the replacement; that field is `hex.DecodeString`, 32 bytes. So an Xray
    client fixture has to pin, not skip — which is also what the product would have to do.
    """
    import hashlib

    cert = work / "cert.pem"
    key = work / "key.pem"
    out = subprocess.run(
        [str(SING_BOX), "generate", "tls-keypair", "localhost"],
        capture_output=True, text=True, check=False,
    )
    if out.returncode != 0 or "PRIVATE KEY" not in out.stdout:
        raise SystemExit(f"cannot generate a TLS key pair: {out.stderr or out.stdout}")
    private = out.stdout.split("-----BEGIN PRIVATE KEY-----")[1].split("-----END PRIVATE KEY-----")[0]
    key.write_text("-----BEGIN PRIVATE KEY-----" + private + "-----END PRIVATE KEY-----\n")
    # The public half is the certificate sing-box prints between its own markers.
    cert_block = out.stdout.split("-----BEGIN CERTIFICATE-----")[1].split("-----END CERTIFICATE-----")[0]
    cert.write_text("-----BEGIN CERTIFICATE-----" + cert_block + "-----END CERTIFICATE-----\n")
    der = subprocess.run(
        ["openssl", "x509", "-in", str(cert), "-outform", "DER"],
        capture_output=True, check=True,
    ).stdout
    return cert, key, hashlib.sha256(der).hexdigest()


def make_reality(work: Path) -> tuple[str, str, str]:
    out = subprocess.run(
        [str(SING_BOX), "generate", "reality-keypair"], capture_output=True, text=True, check=True
    )
    private = out.stdout.split("PrivateKey:")[1].split("\n")[0].strip()
    public = out.stdout.split("PublicKey:")[1].split("\n")[0].strip()
    return private, public, "0123456789abcdef"


# ---------------------------------------------------------------------------------------------
# Node kinds: a server side and the two client shapes (sing-box outbound, Xray outbound)
# ---------------------------------------------------------------------------------------------
@dataclass
class Kind:
    name: str
    backend: str                 # "sing_box" | "xray"
    server: dict | None          # full sing-box or xray config, or None for a public-server node
    inbound_port: int = 0
    sing_outbound: dict | None = None   # the outbound a sing-box client uses
    xray_outbound: dict | None = None   # the outbound an Xray client uses
    # A QUIC protocol's inbound is UDP-only, so a TCP readiness probe against it can never succeed
    # and would report a healthy server as missing. The flag is the difference between "not up" and
    # "not TCP".
    udp_only: bool = False
    # True when this node's **server** lives on the public internet (`wgx`: Cloudflare's WARP
    # endpoint). It decides two things: the probe must use a public target, and — when such a node is
    # the Primary — an AUX whose server is loopback cannot be reached, because the AUX's dial to its
    # own server leaves through the Primary's public egress.
    public_server: bool = False


def tls_client(server_name: str = "localhost") -> dict:
    return {"enabled": True, "server_name": server_name, "insecure": True}


def noise_entries(decoy: dict) -> list[dict]:
    """`warp/decoy.rs::noise_entries` transcribed: the chain, then `jc` junk packets.

    `packet` is **base64**, not hex (`ADR-0102`; measured on the pin — a hex string is refused with
    `illegal base64 data at input byte 184`). The delays are the working configuration's own, and the
    order — chain first, junk second — is a measured recipe: chain alone answered 0 of 6, junk alone
    0 of 6, the two together 6 of 6.
    """
    entries: list[dict] = []
    for part in decoy["chain"]:
        if "bytes" in part:
            entries.append({
                "packet": base64.b64encode(bytes(part["bytes"])).decode(),
                "delay": "1-2",
            })
        else:
            count = part["random"]
            entries.append({"rand": f"{count}-{count}", "delay": "1-2"})
    low, high = sorted((decoy["jmin"], decoy["jmax"]))
    entries.extend({"rand": f"{low}-{high}", "delay": "1-3"} for _ in range(decoy["jc"]))
    return entries


def wgx_outbound(node: dict) -> dict:
    """The `wireguard` outbound `warp/xray_wg.rs::render` builds, transcribed field by field.

    The facts that are load-bearing and therefore not simplified away:

    * `noKernelTun: true` — without it this Xray fights the product's own Xray over routing table
      10230 (`ADR-0015`);
    * `keepAlive` as a **number** — a string is a `uint32` unmarshal error on the pinned Xray, and
      the `snake_case` spelling is *silently ignored*;
    * `reserved` from the account's `client_id`, omitted when absent;
    * the endpoint as a literal `IP:port`;
    * `finalmask.udp[noise]` — without the decoy a plain WireGuard handshake is dropped on this
      network (0 of 8, 0 of 6 measured; iteration 35 `warp-w0-findings.md` §12).
    """
    account = node["spec"]["account"]
    tunnel = node["spec"]["tunnel"]
    addresses = []
    if account["address_v4"]:
        addresses.append(f"{account['address_v4']}/32")
    if account["address_v6"]:
        addresses.append(f"{account['address_v6']}/128")
    settings: dict = {
        "secretKey": account["private_key"],
        "address": addresses,
        "mtu": account["mtu"],
        "noKernelTun": True,
        "peers": [{
            "publicKey": account["peer_public_key"],
            "allowedIPs": ["0.0.0.0/0", "::/0"],
            "endpoint": f"{tunnel['host']}:{tunnel['port']}",
            "keepAlive": 25,
        }],
    }
    if account.get("reserved"):
        settings["reserved"] = account["reserved"]
    outbound: dict = {"tag": "proxy", "protocol": "wireguard", "settings": settings}
    entries = noise_entries(node["spec"]["decoy"])
    if entries:
        outbound["streamSettings"] = {
            "finalmask": {"udp": [{"type": "noise", "settings": {"noise": entries}}]},
        }
    return outbound


def xray_tls_client(pin_hex: str, server_name: str = "localhost") -> dict:
    """An Xray TLS client that trusts the fixture's leaf **by pin**.

    Not `allowInsecure`: Xray 26 removed that key and refuses to start when it is `true`
    (`infra/conf/transport_security.go:361` → `PrintRemovedFeatureError`). `pinnedPeerCertSha256` is
    the replacement the engine's own message names, it is hex, and the pinned leaf is the one
    `make_tls` generated.
    """
    return {"serverName": server_name, "pinnedPeerCertSha256": pin_hex}


def build_kinds(work: Path, cert: Path, key: Path, pin: str, reality_priv: str, reality_pub: str,
                short_id: str) -> list[Kind]:
    kinds: list[Kind] = []

    def add(name, backend, server, sing_outbound=None, xray_outbound=None, udp_only=False):
        # The port the server actually listens on, read back from its own config: a second
        # `free_port()` here would be a different number and the readiness wait would watch nothing.
        listen = server["inbounds"][0]
        port = listen.get("listen_port") or listen["port"]
        kinds.append(Kind(name, backend, server, port, sing_outbound, xray_outbound, udp_only))

    # ── sing-box family ──────────────────────────────────────────────────────────────────────
    p = free_port()
    add("socks", "sing_box",
        {"inbounds": [{"type": "socks", "tag": "in", "listen": "127.0.0.1", "listen_port": p}]},
        {"type": "socks", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "version": "5"})

    p = free_port()
    add("shadowsocks", "sing_box",
        {"inbounds": [{"type": "shadowsocks", "tag": "in", "listen": "127.0.0.1",
                       "listen_port": p, "method": SS_METHOD, "password": SS_PASSWORD}]},
        {"type": "shadowsocks", "tag": "proxy", "server": "127.0.0.1", "server_port": p,
         "method": SS_METHOD, "password": SS_PASSWORD})

    p = free_port()
    add("vmess-tcp", "sing_box",
        {"inbounds": [{"type": "vmess", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID}]}]},
        {"type": "vmess", "tag": "proxy", "server": "127.0.0.1", "server_port": p,
         "uuid": UUID, "security": "auto"})

    p = free_port()
    add("vless-tcp", "sing_box",
        {"inbounds": [{"type": "vless", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID}]}]},
        {"type": "vless", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "uuid": UUID})

    p = free_port()
    add("vmess-ws-tls", "sing_box",
        {"inbounds": [{"type": "vmess", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID}],
                       "transport": {"type": "ws", "path": "/ws"},
                       "tls": {"enabled": True, "certificate_path": str(cert),
                               "key_path": str(key)}}]},
        {"type": "vmess", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "uuid": UUID,
         "security": "auto", "transport": {"type": "ws", "path": "/ws"},
         "tls": tls_client()})

    p = free_port()
    add("vless-ws-tls", "sing_box",
        {"inbounds": [{"type": "vless", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID}],
                       "transport": {"type": "ws", "path": "/ws"},
                       "tls": {"enabled": True, "certificate_path": str(cert),
                               "key_path": str(key)}}]},
        {"type": "vless", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "uuid": UUID,
         "transport": {"type": "ws", "path": "/ws"}, "tls": tls_client()})

    p = free_port()
    add("trojan-tls", "sing_box",
        {"inbounds": [{"type": "trojan", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"password": TROJAN_PASSWORD}],
                       "tls": {"enabled": True, "certificate_path": str(cert),
                               "key_path": str(key)}}]},
        {"type": "trojan", "tag": "proxy", "server": "127.0.0.1", "server_port": p,
         "password": TROJAN_PASSWORD, "tls": tls_client()})

    # vision: the flow the classifier keeps on sing-box (`xtls-rprx-vision`, not the udp443 form).
    p = free_port()
    add("vless-vision-tls", "sing_box",
        {"inbounds": [{"type": "vless", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID, "flow": "xtls-rprx-vision"}],
                       "tls": {"enabled": True, "certificate_path": str(cert),
                               "key_path": str(key)}}]},
        {"type": "vless", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "uuid": UUID,
         "flow": "xtls-rprx-vision", "tls": tls_client()})

    # reality: the handshake target is this process's own TLS origin.
    handshake_port = free_port()
    p = free_port()
    add("vless-reality", "sing_box",
        {"inbounds": [{"type": "vless", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID}],
                       "tls": {"enabled": True, "server_name": "localhost",
                               "reality": {"enabled": True,
                                           "handshake": {"server": "127.0.0.1",
                                                         "server_port": handshake_port},
                                           "private_key": reality_priv,
                                           "short_id": [short_id]}}}]},
        {"type": "vless", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "uuid": UUID,
         "tls": {"enabled": True, "server_name": "localhost",
                 "utls": {"enabled": True, "fingerprint": "chrome"},
                 "reality": {"enabled": True, "public_key": reality_pub, "short_id": short_id}}})
    kinds[-1].handshake_port = handshake_port  # type: ignore[attr-defined]

    # QUIC: hysteria2 and tuic are the two protocols the table warns about.
    p = free_port()
    add("hysteria2", "sing_box",
        {"inbounds": [{"type": "hysteria2", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"password": TROJAN_PASSWORD}],
                       "tls": {"enabled": True, "certificate_path": str(cert),
                               "key_path": str(key)}}]},
        {"type": "hysteria2", "tag": "proxy", "server": "127.0.0.1", "server_port": p,
         "password": TROJAN_PASSWORD, "tls": tls_client()}, udp_only=True)

    p = free_port()
    add("tuic", "sing_box",
        {"inbounds": [{"type": "tuic", "tag": "in", "listen": "127.0.0.1", "listen_port": p,
                       "users": [{"uuid": UUID, "password": TROJAN_PASSWORD}],
                       "tls": {"enabled": True, "certificate_path": str(cert),
                               "key_path": str(key)}}]},
        {"type": "tuic", "tag": "proxy", "server": "127.0.0.1", "server_port": p, "uuid": UUID,
         "password": TROJAN_PASSWORD, "tls": tls_client()}, udp_only=True)

    # ── the Xray-required family (what `required_backend()` classifies onto Xray) ─────────────
    # 1. a Shadowsocks cipher only Xray carries.
    p = free_port()
    add("ss-chacha20-xray", "xray",
        {"inbounds": [{"tag": "in", "listen": "127.0.0.1", "port": p, "protocol": "shadowsocks",
                       "settings": {"method": SS_METHOD_XRAY, "password": SS_PASSWORD,
                                    "network": "tcp,udp"}}]},
        xray_outbound={"tag": "proxy", "protocol": "shadowsocks",
                       "settings": {"servers": [{"address": "127.0.0.1", "port": p,
                                                 "method": SS_METHOD_XRAY,
                                                 "password": SS_PASSWORD}]}})

    # 2. VLESS over XHTTP — `Transport::Xhttp` is `RequiredBackend::Xray` by construction.
    p = free_port()
    add("vless-xhttp-xray", "xray",
        {"inbounds": [{"tag": "in", "listen": "127.0.0.1", "port": p, "protocol": "vless",
                       "settings": {"clients": [{"id": UUID}], "decryption": "none"},
                       "streamSettings": {"network": "xhttp",
                                          "xhttpSettings": {"path": "/x"},
                                          "security": "none"}}]},
        xray_outbound={"tag": "proxy", "protocol": "vless",
                       "settings": {"vnext": [{"address": "127.0.0.1", "port": p,
                                               "users": [{"id": UUID, "encryption": "none"}]}]},
                       "streamSettings": {"network": "xhttp", "xhttpSettings": {"path": "/x"},
                                          "security": "none"}})

    # 3. VLESS vision with the udp443 flow — the classifier's Xray marker.
    p = free_port()
    add("vless-vision-udp443-xray", "xray",
        {"inbounds": [{"tag": "in", "listen": "127.0.0.1", "port": p, "protocol": "vless",
                       "settings": {"clients": [{"id": UUID, "flow": "xtls-rprx-vision"}],
                                    "decryption": "none"},
                       "streamSettings": {"network": "tcp", "security": "tls",
                                          "tlsSettings": {"certificates": [{
                                              "certificateFile": str(cert),
                                              "keyFile": str(key)}]}}}]},
        xray_outbound={"tag": "proxy", "protocol": "vless",
                       "settings": {"vnext": [{"address": "127.0.0.1", "port": p,
                                               "users": [{"id": UUID, "encryption": "none",
                                                          "flow": "xtls-rprx-vision"}]}]},
                       "streamSettings": {"network": "tcp", "security": "tls",
                                          "tlsSettings": xray_tls_client(pin)}})

    # ── the WARP WireGuard family (`wgx`): the sidecar is Xray, the **server is Cloudflare** ─────
    # There is no local server to start and no loopback inbound to wait for: the node's server is
    # Cloudflare's WARP endpoint, which is why this kind is `public_server` and why every cell it
    # appears in must probe a public target.
    if WARP_NODES.exists():
        nodes = json.loads(WARP_NODES.read_text())
        for name, node in zip(WARP_KIND_NAMES, nodes, strict=False):
            kinds.append(Kind(
                name=name,
                backend="xray",
                server=None,
                sing_outbound=None,
                xray_outbound=wgx_outbound(node),
                udp_only=True,
                public_server=True,
            ))

    return kinds


# ---------------------------------------------------------------------------------------------
# Client configurations
# ---------------------------------------------------------------------------------------------
def sing_box_server_config(kind: Kind) -> dict:
    return {
        "log": {"level": "error", "timestamp": True},
        "inbounds": kind.server["inbounds"],
        "outbounds": [{"type": "direct", "tag": "direct"}],
    }


def xray_server_config(kind: Kind) -> dict:
    return {"log": {"loglevel": "warning"}, "inbounds": kind.server["inbounds"],
            "outbounds": [{"protocol": "freedom", "tag": "direct"}]}


def xray_client_config(kind: Kind, socks_port: int, chain_in_port: int | None) -> dict:
    """An Xray sidecar: a loopback SOCKS listener in front of `kind`'s Xray outbound.

    With `chain_in_port` the outbound carries `sockopt.dialerProxy` and a `chain-hop` outbound
    beside it — the shape the product uses for a `WGx` node (`xray_wg.rs:113/122`) and the shape
    §15.2's deferred "Xray-required AUX" path would use. Without it, this is exactly
    `xray/mod.rs::generate_config` for a primary.
    """
    outbound = json.loads(json.dumps(kind.xray_outbound))
    outbounds = [outbound]
    if chain_in_port is not None:
        ensure_dialer_proxy(outbound)
        outbounds.append(chain_hop_xray(chain_in_port))
    return {
        "log": {"loglevel": "warning"},
        "inbounds": [{"tag": "sidecar-in", "listen": "127.0.0.1", "port": socks_port,
                      "protocol": "socks",
                      "settings": {"auth": "noauth", "udp": True, "ip": "127.0.0.1"}}],
        "outbounds": outbounds,
    }


def primary_config(kind: Kind, chain_in_port: int, sidecar_port: int | None = None) -> dict:
    """The Primary: `chain-in`, the rule that feeds it, and the outbound it dials.

    `sidecar_port` is `None` for a sing-box node, whose own outbound is the node's; for an
    Xray-required node it is the loopback SOCKS port of the Xray sidecar, which is what
    `synthetic_socks_spec` produces in the product (`coordinator.rs:1245`) — the primary is *always*
    a sing-box process, and only its egress differs.
    """
    if sidecar_port is None:
        outbound = json.loads(json.dumps(kind.sing_outbound))
    else:
        outbound = {"type": "socks", "tag": "proxy", "server": "127.0.0.1",
                    "server_port": sidecar_port, "version": "5"}
    return {
        "log": {"level": "error"},
        "inbounds": [
            {"type": "socks", "tag": "primary-in", "listen": "127.0.0.1",
             "listen_port": free_port()},
            chain_in_inbound(chain_in_port),
        ],
        "outbounds": [outbound, {"type": "direct", "tag": "direct"}],
        "route": {"rules": [chain_in_rule()], "final": "proxy"},
    }


def aux_sing_box_config(kind: Kind, chain_in_port: int) -> dict:
    outbound = set_detour(strip_domain_resolver(json.loads(json.dumps(kind.sing_outbound))))
    return {
        "log": {"level": "error"},
        "inbounds": [{"type": "mixed", "tag": "aux-in", "listen": "127.0.0.1",
                      "listen_port": free_port()}],
        "outbounds": [outbound, chain_hop_socks(chain_in_port), {"type": "direct", "tag": "direct"}],
        "route": {"final": "proxy"},
    }


def direct_sing_box_config(kind: Kind) -> dict:
    """The kind's own client, with **no chain at all**.

    This is the control the matrix needs: a cell that fails has two possible causes — the chain, or
    a bad fixture — and a failure that also happens without a chain is a fact about the fixture. The
    control is measured for every kind before the matrix runs, and a kind that fails it takes every
    cell it appears in out of the matrix rather than filling the table with a lie.
    """
    return {
        "log": {"level": "error"},
        "inbounds": [{"type": "mixed", "tag": "direct-in", "listen": "127.0.0.1",
                      "listen_port": free_port()}],
        "outbounds": [json.loads(json.dumps(kind.sing_outbound)), {"type": "direct", "tag": "direct"}],
        "route": {"final": "proxy"},
    }


def direct_xray_config(kind: Kind) -> dict:
    return {
        "log": {"loglevel": "warning"},
        "inbounds": [{"tag": "direct-in", "listen": "127.0.0.1", "port": free_port(),
                      "protocol": "socks",
                      "settings": {"auth": "noauth", "udp": True, "ip": "127.0.0.1"}}],
        "outbounds": [json.loads(json.dumps(kind.xray_outbound))],
    }


def probe_target(*kinds: Kind, origin_port: int) -> tuple[str, object]:
    """The target and the judge for a probe that crosses the given nodes.

    A node whose **server** is public (`wgx`) puts its egress on Cloudflare, so a loopback origin is
    unreachable through it and the only honest target is the public trace — judged by the product's
    own `warp=on` rule, not by "the request returned 200".
    """
    if any(kind.public_server for kind in kinds):
        return TRACE_URL, check_warp
    return f"http://127.0.0.1:{origin_port}/", check_origin


def run_direct(work: Path, kind: Kind, origin_port: int) -> tuple[bool, str]:
    cfg = (direct_sing_box_config(kind) if kind.backend == "sing_box"
           else direct_xray_config(kind))
    path = work / f"direct-{kind.name}.json"
    path.write_text(json.dumps(cfg, indent=2))
    binary = SING_BOX if kind.backend == "sing_box" else XRAY
    argv = ([str(binary), "run", "-c", str(path)] if kind.backend == "sing_box"
            else [str(binary), "run", "-config", str(path)])
    proc = Proc(argv, work / f"direct-{kind.name}.log", work)
    try:
        inbound = inbound_port_of(cfg, "direct-in")
        if not wait_port(inbound, START_TIMEOUT):
            return False, "the direct inbound never bound"
        target, check = probe_target(kind, origin_port=origin_port)
        return probe(inbound, target, check, PROBE_TIMEOUT)
    finally:
        proc.stop()


def inbound_port_of(config: dict, tag: str) -> int:
    for entry in config["inbounds"]:
        if entry.get("tag") == tag:
            return entry.get("listen_port") or entry.get("port")
    raise KeyError(tag)


# ---------------------------------------------------------------------------------------------
# The product's policy table, transcribed (`crates/neko-domain/src/chain.rs::chain_support_for`
# plus `crates/neko-control/src/coordinator.rs`'s Xray-AUX guard). The measurement answers "does the
# shape carry traffic"; this answers "would the product build it". A cell can be `works` and still be
# `refused`, and that gap is the whole point of printing both.
# ---------------------------------------------------------------------------------------------
# Kinds the policy table knows and this rig cannot measure, each with the reason it is out of reach.
# Printed with the matrix so the table has no silent holes: a reader can see exactly what was not run.
UNMEASURABLE: list[tuple[str, str]] = [
    ("mu",
     "WARP MASQUE needs a live Cloudflare registration and a running Xray sidecar, which this rig "
     "does not create. The node is chainable in the product since `ADR-0203` (the hop rides "
     "`sockopt.dialerProxy`, and a TCP hop drops the QUIC attempt), so the cell is deferred rather "
     "than impossible."),
]


def aux_policy(aux: Kind) -> tuple[str, str]:
    """`(policy, reason)` for `aux` in the AUX role.

    Note the difference between `kind.backend` and the product's `required_backend()`: a `wgx` node's
    **sidecar** is Xray, but the node itself is `RequiredBackend::SingBox` — the plan's outbound is an
    ordinary SOCKS dial to the sidecar (`ADR-0113`) — so `chain_support_for` answers `Supported` for
    it, and the hop lives inside the sidecar's own config (`CD-04`).
    """
    if aux.name == "mu":
        # Since `ADR-0203` MASQUE is an Xray outbound with `sockopt.dialerProxy`, so the product
        # supports it in a chain. The rig cannot measure it without a registration (see
        # `UNMEASURABLE`), and the policy is still the product's answer, not the rig's.
        return ("supported", "")
    if aux.name.startswith("wgx"):
        return ("supported", "")
    if aux.backend == "xray":
        return ("refused", "XrayRequired: Xray-backed AUX is not enabled yet (handbook §15.2, PR C)")
    if aux.name in ("hysteria2", "tuic"):
        return ("warned", "QuicInChain (M-10)")
    return ("supported", "")


def verdict(cell: Cell, kinds: dict[str, Kind]) -> str:
    """One word that says what the cell means for the product, not just for the rig."""
    if cell.status == "not-run":
        return "not measured"
    if cell.status == "not-routable":
        return "not measurable here"
    if cell.status != "works":
        return "BROKEN"
    policy, _ = aux_policy(kinds[cell.aux])
    if policy == "refused":
        # Measured to carry traffic, but the product declines to build it. Not a physical limit.
        return "deferred"
    if policy == "warned":
        return "warned"
    return "works"


# ---------------------------------------------------------------------------------------------
# The measurement
# ---------------------------------------------------------------------------------------------
@dataclass
class Cell:
    primary: str
    aux: str
    status: str                  # "works" | "cannot-work" | "broken" | "not-run"
    detail: str = ""
    logs: str = ""


def check_origin(body: bytes) -> tuple[bool, str]:
    return (True, "ok") if body == ORIGIN_BODY else (False, f"unexpected body: {body[:80]!r}")


def check_warp(body: bytes) -> tuple[bool, str]:
    """The product's own verdict (`warp/probe.rs::parse_trace`): the body must say `warp=on|plus`.

    "The request succeeded" is not the question — a 200 from a proxy that is not the tunnel is
    exactly the failure an indicator must not call success.
    """
    text = body.decode("utf-8", "replace")
    warp = None
    for line in text.splitlines():
        if line.startswith("warp="):
            warp = line.split("=", 1)[1].strip()
    if warp in ("on", "plus"):
        return True, f"warp={warp}"
    return False, f"the trace did not say warp=on: {text[:160]!r}"


def probe(port: int, target: str, check, timeout: float) -> tuple[bool, str]:
    """One HTTP request through the given SOCKS port, judged by `check`."""
    import urllib.error
    import urllib.request

    proxy = f"http://127.0.0.1:{port}"
    handler = urllib.request.ProxyHandler({"http": proxy, "https": proxy})
    opener = urllib.request.build_opener(handler)
    try:
        with opener.open(target, timeout=timeout) as response:
            body = response.read()
        return check(body)
    except Exception as error:  # noqa: BLE001 - any failure is the measurement
        return False, f"{type(error).__name__}: {error}"


def start_engine(work: Path, tag: str, backend: str, cfg: dict) -> Proc:
    path = work / f"{tag}.json"
    path.write_text(json.dumps(cfg, indent=2))
    if backend == "sing_box":
        argv = [str(SING_BOX), "run", "-c", str(path)]
    else:
        argv = [str(XRAY), "run", "-config", str(path)]
    return Proc(argv, work / f"{tag}.log", work)


def run_cell(work: Path, primary: Kind, aux: Kind, origin_port: int) -> Cell:
    chain_in_port = free_port()
    procs: list[Proc] = []
    try:
        # ── the Primary ──────────────────────────────────────────────────────────────────────
        if primary.backend == "sing_box":
            prim_cfg = primary_config(primary, chain_in_port)
            prim = start_engine(work, f"primary-{primary.name}", "sing_box", prim_cfg)
            procs.append(prim)
        else:
            # An Xray-required node as Primary: the product starts the Xray sidecar and makes the
            # primary plan an ordinary sing-box dialling a synthetic SOCKS spec for it
            # (`coordinator.rs:1203-1246`). Modelled exactly, because the primary is the side that
            # must host `chain-in`.
            sidecar_port = free_port()
            side_cfg = xray_client_config(primary, sidecar_port, chain_in_port=None)
            procs.append(start_engine(work, f"xray-primary-{primary.name}", "xray", side_cfg))
            prim_cfg = primary_config(primary, chain_in_port, sidecar_port=sidecar_port)
            prim = start_engine(work, f"primary-{primary.name}", "sing_box", prim_cfg)
            procs.append(prim)
            if not wait_port(sidecar_port, START_TIMEOUT):
                return Cell(primary.name, aux.name, "broken",
                            "the Xray primary sidecar never bound", procs[-1].text())

        if not wait_port(chain_in_port, START_TIMEOUT):
            return Cell(primary.name, aux.name, "broken",
                        "the primary's chain-in never bound", prim.text())

        # ── the AUX ──────────────────────────────────────────────────────────────────────────
        if aux.backend == "sing_box":
            aux_cfg = aux_sing_box_config(aux, chain_in_port)
            aux_proc = start_engine(work, f"aux-{aux.name}", "sing_box", aux_cfg)
        else:
            aux_cfg = xray_client_config(aux, free_port(), chain_in_port=chain_in_port)
            aux_proc = start_engine(work, f"aux-{aux.name}", "xray", aux_cfg)
        procs.append(aux_proc)

        aux_in = inbound_port_of(aux_cfg, "sidecar-in" if aux.backend == "xray" else "aux-in")
        if not wait_port(aux_in, START_TIMEOUT):
            return Cell(primary.name, aux.name, "broken",
                        "the aux's inbound never bound", aux_proc.text())
        target, check = probe_target(primary, aux, origin_port=origin_port)
        ok, detail = probe(aux_in, target, check, PROBE_TIMEOUT)
        if ok:
            return Cell(primary.name, aux.name, "works", "")
        return Cell(primary.name, aux.name, "broken", detail,
                    "\n".join(p.text() for p in procs))
    finally:
        for proc in reversed(procs):
            proc.stop()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--only", help="comma-separated kind names to restrict the axes to")
    parser.add_argument("--json", help="write the cells as JSON here")
    parser.add_argument("--md", help="write the matrix as a markdown table here")
    parser.add_argument("--keep", action="store_true", help="do not delete the work directory")
    parser.add_argument("--self-check", action="store_true",
                        help="only verify the transcribed chain shapes, then exit")
    args = parser.parse_args()

    if args.self_check:
        return self_check()

    work = Path(tempfile.mkdtemp(prefix="nekotui-chain-matrix-"))
    try:
        cert, key, pin = make_tls(work)
        reality_priv, reality_pub, short_id = make_reality(work)
        kinds = build_kinds(work, cert, key, pin, reality_priv, reality_pub, short_id)
        if args.only:
            wanted = {name.strip() for name in args.only.split(",")}
            kinds = [kind for kind in kinds if kind.name in wanted]
        origin, origin_port = start_origin()

        servers: dict[str, Proc] = {}
        for kind in kinds:
            # A node whose server is on the public internet (`wgx` → Cloudflare) has nothing to
            # start: there is no local listener to wait for, and the node's own client is the fixture.
            if kind.server is None:
                continue
            cfg = (sing_box_server_config(kind) if kind.backend == "sing_box"
                   else xray_server_config(kind))
            path = work / f"server-{kind.name}.json"
            path.write_text(json.dumps(cfg, indent=2))
            argv = ([str(SING_BOX), "run", "-c", str(path)] if kind.backend == "sing_box"
                    else [str(XRAY), "run", "-config", str(path)])
            servers[kind.name] = Proc(argv, work / f"server-{kind.name}.log", work)

        # The reality server needs its handshake target to exist before it can be dialled.
        for kind in kinds:
            if kind.server is None:
                continue
            port = getattr(kind, "handshake_port", None)
            if port:
                servers[f"{kind.name}-handshake"] = Proc(
                    ["openssl", "s_server", "-accept", str(port), "-cert", str(cert),
                     "-key", str(key), "-www", "-quiet"],
                    work / f"handshake-{kind.name}.log", work)
            # A UDP-only inbound cannot answer a TCP connect, so it is given the time instead of a
            # probe. Reporting it as "did not bind" was a defect of this rig, not of the engine.
            if kind.udp_only:
                time.sleep(0.6)
            elif not wait_port(kind.inbound_port, START_TIMEOUT):
                print(f"  !! server {kind.name} did not bind {kind.inbound_port}", file=sys.stderr)

        # The control first: every kind must carry a request **outside** a chain, or its cells say
        # nothing about the chain.
        direct: dict[str, tuple[bool, str]] = {}
        for kind in kinds:
            ok, detail = run_direct(work, kind, origin_port)
            direct[kind.name] = (ok, detail)
            print(f"{'ok  ' if ok else 'CTRL'} direct {kind.name:24} {detail}", flush=True)

        cells: list[Cell] = []
        for primary in kinds:
            for aux in kinds:
                failed = [name for name in (primary.name, aux.name) if not direct[name][0]]
                if failed:
                    cells.append(Cell(primary.name, aux.name, "not-run",
                                      "the control failed for " + ", ".join(failed)))
                    continue
                # An AUX dials **its own server** through the chain (`detour`), so that dial leaves
                # through the Primary's egress. When the Primary's egress is public (`wgx` →
                # Cloudflare), a loopback AUX server is unreachable — from Cloudflare, `127.0.0.1` is
                # Cloudflare. This is a limit of a single-machine rig, not of the product: in
                # production every AUX server is on the public internet, which is exactly the case
                # `wgx` → `wgx` measures (both ends public).
                if primary.public_server and not aux.public_server:
                    cells.append(Cell(
                        primary.name, aux.name, "not-routable",
                        f"{aux.name}'s server is loopback and {primary.name}'s egress is public; "
                        f"the AUX dials its own server through the chain"))
                    continue
                cell = run_cell(work, primary, aux, origin_port)
                cells.append(cell)
                mark = {"works": "ok  ", "broken": "FAIL", "cannot-work": "n/a "}.get(
                    cell.status, "n/a ")
                print(f"{mark} {primary.name:24} -> {aux.name:24} {cell.detail}", flush=True)

        origin.shutdown()
        for proc in servers.values():
            proc.stop()

        if args.json:
            Path(args.json).write_text(json.dumps(
                [cell.__dict__ for cell in cells], indent=2))
        if args.md:
            Path(args.md).write_text(render_markdown(kinds, cells))
        print(f"\nwork directory: {work}")
        return 0
    finally:
        if not args.keep:
            shutil.rmtree(work, ignore_errors=True)


def render_markdown(kinds: list[Kind], cells: list[Cell]) -> str:
    by_name = {kind.name: kind for kind in kinds}
    names = [kind.name for kind in kinds]
    index = {(cell.primary, cell.aux): cell for cell in cells}
    lines = ["# The chain compatibility matrix (measured)", "",
             "`works` means a real HTTP request crossed **both** proxies and came back; every cell was",
             "run with a control that measures the same node **outside** a chain first.", "",
             "## What carries traffic", "",
             "| primary \\ aux | " + " | ".join(names) + " |",
             "|" + "---|" * (len(names) + 1)]
    for primary in names:
        row = [f"**{primary}**"]
        for aux in names:
            cell = index.get((primary, aux))
            row.append({"works": "✅", "broken": "❌", "cannot-work": "🚫"}.get(
                cell.status if cell else "", "–"))
        lines.append("| " + " | ".join(row) + " |")

    lines += ["", "## What the product builds (`chain_support_for`)", "",
              "`✅` supported, `⚠️` warned but built (M-10), `🚫` refused by policy.", "",
              "| primary \\ aux | " + " | ".join(names) + " |",
              "|" + "---|" * (len(names) + 1)]
    for primary in names:
        row = [f"**{primary}**"]
        for aux in names:
            policy, _ = aux_policy(by_name[aux])
            row.append({"supported": "✅", "warned": "⚠️", "refused": "🚫"}[policy])
        lines.append("| " + " | ".join(row) + " |")

    counts: dict[str, int] = {}
    for cell in cells:
        word = verdict(cell, by_name)
        counts[word] = counts.get(word, 0) + 1
    lines += ["", "## Verdicts", ""]
    for word in sorted(counts):
        lines.append(f"* **{word}**: {counts[word]} cells")

    lines += ["", "## The cells that are not plain `works`", ""]
    for cell in cells:
        word = verdict(cell, by_name)
        if word == "works":
            continue
        policy, reason = aux_policy(by_name[cell.aux])
        why = cell.detail if cell.status != "works" else reason
        lines.append(f"* `{cell.primary}` → `{cell.aux}`: **{word}** — {why}")

    lines += ["", "## Kinds in the policy table this rig cannot measure", ""]
    for name, why in UNMEASURABLE:
        lines.append(f"* `{name}`: {why}")
    return "\n".join(lines) + "\n"


def self_check() -> int:
    """The transcribed shapes must equal the ones the Rust golden test pins."""
    problems = []
    inbound = chain_in_inbound(20417)
    if inbound["type"] != "socks" or inbound["tag"] != "chain-in" or inbound["listen"] != "127.0.0.1":
        problems.append("chain_in_inbound shape")
    if inbound["users"][0]["username"] != "chain":
        problems.append("chain_in_inbound user")
    if chain_in_rule() != {"inbound": ["chain-in"], "outbound": "proxy"}:
        problems.append("chain_in_rule shape")
    hop = chain_hop_socks(20417)
    if (hop["type"], hop["version"], hop["server"]) != ("socks", "5", "127.0.0.1"):
        problems.append("chain_hop_socks shape")
    xhop = chain_hop_xray(20417)
    if xhop["settings"]["servers"][0]["users"][0]["user"] != "chain":
        problems.append("chain_hop_xray shape")
    if "version" in xhop:
        problems.append("chain_hop_xray must carry no version")
    if set_detour({"type": "vless"})["detour"] != "chain-hop":
        problems.append("set_detour")
    if "domain_resolver" in strip_domain_resolver({"type": "vless", "domain_resolver": "local"}):
        problems.append("strip_domain_resolver")
    if ensure_dialer_proxy({"streamSettings": {"finalmask": {"udp": []}}})["streamSettings"][
            "sockopt"]["dialerProxy"] != "chain-hop":
        problems.append("ensure_dialer_proxy")
    if problems:
        print("SELF-CHECK FAILED: " + ", ".join(problems))
        return 1
    print("self-check ok: the transcribed chain shapes match the product's builders")
    return 0


if __name__ == "__main__":
    sys.exit(main())
