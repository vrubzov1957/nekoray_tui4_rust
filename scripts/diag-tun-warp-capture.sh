#!/usr/bin/env bash
#
# Diagnose the iteration-40 bug: with the TUN up, a WARP node works as an AUX
# channel but NOT as the Primary — the machine loses internet and the browser
# fails at DNS.
#
# The question this answers, with a clean A/B:
#
#   A) no TUN            -> the WARP exit works (baseline)
#   B) TUN, endpoint NOT excluded from the route -> does the tunnel survive?
#   C) TUN, endpoint excluded via `route_exclude_address` -> does that fix it?
#
# It drives the **live** runtime's Primary as the exit, so the chain is exactly
# the failing one: TUN -> Primary SOCKS -> WARP sidecar -> WireGuard. It does not
# start a second xray, because two WireGuard clients on one key would fight over
# the Cloudflare endpoint and make the measurement meaningless.
#
# Run it as your normal user. `sudo` is used only to start/stop the two TUN
# processes. On exit — including on error or Ctrl-C — the TUNs are killed and
# every route they added is gone.
#
# Before running: connect the WARP (WGx) node as the **Primary**, TUN off.

set -uo pipefail

REPO="/Users/user/Dev/nekoray_tui4_rust"
BIN="$REPO/dist/darwin-arm64/bin"
SING_BOX="$BIN/sing-box"

TMPBASE="${TMPDIR:-/tmp}"; TMPBASE="${TMPBASE%/}"
WORK="$(mktemp -d "$TMPBASE/nekotui-tun-warp.XXXXXX")"
TUN_A_LOG="$WORK/tun-A.log"     # endpoint NOT excluded
TUN_B_LOG="$WORK/tun-B.log"     # endpoint excluded
TUN_A_CFG="$WORK/tun-A.json"
TUN_B_CFG="$WORK/tun-B.json"

PRIMARY_PORT=""     # the live Primary's user-facing SOCKS port
SIDECAR_PORT=""     # the live WARP sidecar's loopback SOCKS port
ENDPOINT=""         # the sidecar's WireGuard endpoint, IP:port
ENDPOINT_IP=""
PHYS_GW=""
PHYS_IF=""
TUN_A_UP=0
TUN_B_UP=0

# --- pretty printing ---------------------------------------------------------

c_reset=$'\033[0m'; c_bold=$'\033[1m'; c_red=$'\033[31m'
c_grn=$'\033[32m'; c_yel=$'\033[33m'; c_cyn=$'\033[36m'

say()  { printf '%s\n' "$*"; }
head1() { printf '\n%s==== %s ====%s\n' "$c_bold$c_cyn" "$*" "$c_reset"; }
ok()   { printf '  %sPASS%s  %s\n' "$c_grn" "$c_reset" "$*"; }
bad()  { printf '  %sFAIL%s  %s\n' "$c_red" "$c_reset" "$*"; }
info() { printf '  ....  %s\n' "$*"; }

# --- python (for JSON) -------------------------------------------------------

PY=""
for cand in python3 /opt/homebrew/bin/python3 /usr/bin/python3 \
            "$HOME/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3"; do
  if command -v "$cand" >/dev/null 2>&1; then PY="$cand"; break; fi
done
[ -n "$PY" ] || { say "no python3 found; cannot parse configs"; exit 2; }

jget() { "$PY" -c '
import json,sys
d=json.load(open(sys.argv[1]))
for k in sys.argv[2].split("."):
    d = d[int(k)] if k.isdigit() else d[k]
print(d)
' "$1" "$2" 2>/dev/null; }

# --- cleanup -----------------------------------------------------------------

cleanup() {
  local rc=$?
  say ""
  head1 "cleanup"
  # Kill the TUN processes by their unique config path — a `sudo` wrapper means
  # $! is the wrapper, not sing-box, so matching the command line is the only
  # reliable handle.
  if [ "$TUN_A_UP" = 1 ] || [ "$TUN_B_UP" = 1 ]; then
    sudo pkill -TERM -f "sing-box run -c $WORK/tun-" 2>/dev/null
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      pgrep -f "sing-box run -c $WORK/tun-" >/dev/null 2>&1 || break
      sleep 0.5
    done
    sudo pkill -KILL -f "sing-box run -c $WORK/tun-" 2>/dev/null
    info "TUN processes stopped"
  fi
  # sing-box removes its own routes on SIGTERM; re-assert the physical default
  # for the endpoint in case it did not, then prove the table is back.
  if [ -n "$ENDPOINT_IP" ]; then
    sudo route -n delete -host "$ENDPOINT_IP" >/dev/null 2>&1
  fi
  local left
  left="$(ifconfig 2>/dev/null | grep -c '^utun4')"
  info "utun4 present after cleanup: $left  (want 0)"
  info "default route now: $(route -n get default 2>/dev/null | awk '/gateway|interface/{printf "%s ", $2}')"
  if [ -n "$PHYS_GW" ]; then
    info "expected:          $PHYS_GW $PHYS_IF"
  fi
  info "work dir kept for the report: $WORK"
  exit $rc
}
trap cleanup EXIT INT TERM

# --- discovery ---------------------------------------------------------------

find_runtime() {
  head1 "discovering the live runtime"
  local best="" newest=0 d f ts
  for d in /var/folders/*/*/T/NekoTUI-*; do
    [ -d "$d/primary" ] || continue
    f="$(ls -t "$d"/primary/primary-*.json 2>/dev/null | head -1)"
    [ -n "$f" ] || continue
    ts="$(stat -f %m "$f" 2>/dev/null || echo 0)"
    if [ "$ts" -gt "$newest" ]; then newest="$ts"; best="$d"; fi
  done
  [ -n "$best" ] || { bad "no NekoTUI runtime dir with a primary config"; exit 2; }
  RT="$best"
  PRIMARY_CFG="$(ls -t "$RT"/primary/primary-*.json | head -1)"
  info "runtime dir : $RT"
  info "primary cfg : $PRIMARY_CFG"

  PRIMARY_PORT="$(jget "$PRIMARY_CFG" 'inbounds.0.listen_port')"
  local ob_type ob_server
  ob_type="$(jget "$PRIMARY_CFG" 'outbounds.0.type')"
  ob_server="$(jget "$PRIMARY_CFG" 'outbounds.0.server')"
  info "primary SOCKS port : $PRIMARY_PORT"
  info "primary outbound   : $ob_type -> $ob_server"

  if [ "$ob_type" != "socks" ] || [ "$ob_server" != "127.0.0.1" ]; then
    bad "the live Primary is NOT a WARP node (its outbound is $ob_type to $ob_server)."
    say  "      Connect the WARP (WGx) node as the Primary first, then re-run."
    exit 2
  fi
  SIDECAR_PORT="$(jget "$PRIMARY_CFG" 'outbounds.0.server_port')"
  info "sidecar SOCKS port : $SIDECAR_PORT"

  # The sidecar's own config carries the WireGuard endpoint we need to exclude.
  local sc="" s
  for s in "$RT"/warp/sidecars/*/config.json; do
    [ -f "$s" ] || continue
    # BSD grep has no `\b`; match the port followed by a non-digit or end of line.
    if grep -Eq "\"port\": *$SIDECAR_PORT([^0-9]|$)" "$s" 2>/dev/null; then sc="$s"; fi
  done
  if [ -z "$sc" ]; then
    sc="$(ls -t "$RT"/warp/sidecars/*/config.json 2>/dev/null | head -1)"
    info "no sidecar config matched port $SIDECAR_PORT; using the newest one"
  fi
  [ -n "$sc" ] || { bad "no WARP sidecar config found"; exit 2; }
  info "sidecar cfg        : $sc"
  ENDPOINT="$(grep -o '"endpoint": *"[^"]*"' "$sc" | head -1 | sed 's/.*"endpoint": *"//; s/"$//')"
  [ -n "$ENDPOINT" ] || { bad "could not read the WireGuard endpoint"; exit 2; }
  ENDPOINT_IP="${ENDPOINT%:*}"
  info "wireguard endpoint : $ENDPOINT"

  PHYS_GW="$(route -n get default 2>/dev/null | awk '/gateway:/{print $2}')"
  PHYS_IF="$(route -n get default 2>/dev/null | awk '/interface:/{print $2}')"
  info "physical default   : $PHYS_GW $PHYS_IF"
}

# --- probes ------------------------------------------------------------------

# Through a SOCKS port: exercises TUN-free path, and (with the TUN up) the
# sidecar's WireGuard while its UDP is being captured.
probe_socks() {
  local port="$1" out
  out="$(curl --socks5-hostname "127.0.0.1:$port" -sS -m 12 \
        https://www.cloudflare.com/cdn-cgi/trace 2>&1 | head -8)"
  if printf '%s' "$out" | grep -q '^ip='; then
    printf '  %sPASS%s  socks %s -> %s\n' "$c_grn" "$c_reset" "$port" \
      "$(printf '%s' "$out" | grep '^ip=' | head -1)"
    return 0
  fi
  printf '  %sFAIL%s  socks %s -> %s\n' "$c_red" "$c_reset" "$port" \
    "$(printf '%s' "$out" | tr '\n' ' ' | cut -c1-110)"
  return 1
}

# Plain traffic: with the TUN up this is the machine's own path, which is what
# the user reports as broken.
probe_plain() {
  local out
  out="$(env -u http_proxy -u https_proxy -u ALL_PROXY \
        curl --noproxy '*' -sS -m 12 \
        https://www.cloudflare.com/cdn-cgi/trace 2>&1 | head -8)"
  if printf '%s' "$out" | grep -q '^ip='; then
    printf '  %sPASS%s  plain -> %s\n' "$c_grn" "$c_reset" \
      "$(printf '%s' "$out" | grep '^ip=' | head -1)"
    return 0
  fi
  printf '  %sFAIL%s  plain -> %s\n' "$c_red" "$c_reset" \
    "$(printf '%s' "$out" | tr '\n' ' ' | cut -c1-110)"
  return 1
}

# --- the TUN -----------------------------------------------------------------

write_tun_config() {
  local path="$1" api_port="$2" extra_exclude="$3"
  "$PY" - "$path" "$api_port" "$PRIMARY_PORT" "$extra_exclude" <<'PYEOF'
import json, sys
path, api_port, primary_port, extra = sys.argv[1:5]
base_exclude = [
    "10.0.0.0/8", "172.16.0.0/15", "172.18.0.0/16",
    "172.19.0.4/30", "172.19.0.8/29", "172.19.0.16/28", "172.19.0.32/27",
    "172.19.0.64/26", "172.19.0.128/25", "172.19.1.0/24", "172.19.2.0/23",
    "172.19.4.0/22", "172.19.8.0/21", "172.19.16.0/20", "172.19.32.0/19",
    "172.19.64.0/18", "172.19.128.0/17", "172.20.0.0/14", "172.24.0.0/13",
    "192.168.0.0/16", "169.254.0.0/16", "224.0.0.0/24",
    "239.255.255.250/32", "255.255.255.255/32",
    "fc00::/7", "fe80::/10", "ff02::/16",
]
if extra:
    base_exclude = base_exclude + [extra]
cfg = {
    "log": {"level": "info", "timestamp": True},
    "dns": {
        "final": "remote",
        "rules": [{
            "action": "route", "server": "local",
            "domain_regex": [r"^[^.]+\.?$"],
            "domain_suffix": [".local", ".lan", ".home", ".home.arpa"],
        }],
        "servers": [
            {"tag": "local", "type": "local"},
            {"tag": "direct", "type": "local"},
            {"tag": "remote", "type": "https", "server": "1.1.1.1",
             "server_port": 443, "path": "/dns-query", "detour": "proxy",
             "tls": {"enabled": True, "server_name": "cloudflare-dns.com"}},
        ],
    },
    "experimental": {"clash_api": {"external_controller": f"127.0.0.1:{api_port}"}},
    "inbounds": [{
        "type": "tun", "tag": "tun-in", "address": ["172.19.0.1/30"], "mtu": 9000,
        "auto_route": True, "strict_route": True,
        "route_exclude_address": base_exclude,
    }],
    "outbounds": [
        {"type": "socks", "tag": "proxy", "server": "127.0.0.1",
         "server_port": int(primary_port), "version": "5"},
        {"type": "direct", "tag": "direct"},
        {"type": "block", "tag": "block"},
    ],
    "route": {
        "auto_detect_interface": True,
        "find_process": True,
        "rules": [
            {"inbound": ["tun-in"], "network": "icmp", "outbound": "direct"},
            {"inbound": ["tun-in"], "process_path": [
                "/Users/user/Dev/nekoray_tui4_rust/dist/darwin-arm64/bin/sing-box",
                "/Users/user/Dev/nekoray_tui4_rust/dist/darwin-arm64/bin/xray",
                "/Users/user/Dev/nekoray_tui4_rust/dist/darwin-arm64/bin/usque",
            ], "outbound": "direct"},
            {"inbound": ["tun-in"], "action": "sniff", "timeout": "1s"},
            {"inbound": ["tun-in"], "protocol": "dns", "action": "hijack-dns"},
        ],
        "final": "proxy",
        "default_domain_resolver": {"server": "direct", "strategy": "prefer_ipv4"},
    },
}
json.dump(cfg, open(path, "w"), indent=2)
PYEOF
}

start_tun() {
  local cfg="$1" log="$2" label="$3"
  say "  starting TUN $label ..."
  sudo "$SING_BOX" run -c "$cfg" >"$log" 2>&1 &
  local i iface=""
  for i in $(seq 1 60); do
    iface="$(sed 's/\x1b\[[0-9;]*m//g' "$log" 2>/dev/null | \
             grep -o 'started at utun[0-9]*' | head -1 | awk '{print $3}')"
    [ -n "$iface" ] && break
    sleep 0.25
  done
  if [ -z "$iface" ]; then
    bad "TUN $label did not come up; log tail:"
    tail -5 "$log" | sed 's/^/        /'
    return 1
  fi
  info "TUN $label up on $iface"
  sleep 1
  return 0
}

stop_tun() {
  sudo pkill -TERM -f "sing-box run -c $WORK/tun-" 2>/dev/null
  local i
  for i in $(seq 1 20); do
    pgrep -f "sing-box run -c $WORK/tun-" >/dev/null 2>&1 || break
    sleep 0.25
  done
  sleep 0.5
}

# How many WireGuard packets the TUN swallowed, and what it did with them.
capture_report() {
  local log="$1" label="$2"
  local n found direct
  n="$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -c "inbound/tun.*$ENDPOINT_IP" || true)"
  found="$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -c "found process path.*bin/xray" || true)"
  direct="$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -c "outbound/direct\[direct\].*packet" || true)"
  info "$label: captures of $ENDPOINT_IP = $n; xray process matches = $found; direct packet outbounds = $direct"
}

# --- main --------------------------------------------------------------------

head1 "iteration-40: is the TUN capturing the WARP sidecar's WireGuard the fault?"
say "  This hijacks the machine's traffic for the duration. Ctrl-C is safe: cleanup runs."
say "  work dir: $WORK"

find_runtime

head1 "A) baseline — no TUN"
probe_socks "$PRIMARY_PORT" || bad "the WARP exit is already broken with no TUN; fix that first"
probe_plain

head1 "B) TUN up, endpoint NOT excluded  (the reported failure)"
write_tun_config "$TUN_A_CFG" 47005 ""
if start_tun "$TUN_A_CFG" "$TUN_A_LOG" "A"; then
  TUN_A_UP=1
  probe_plain
  probe_socks "$PRIMARY_PORT"
  capture_report "$TUN_A_LOG" "TUN A"
  stop_tun
  TUN_A_UP=0
else
  bad "skipping B"
fi
sleep 1

head1 "C) TUN up, endpoint $ENDPOINT excluded  (the proposed fix)"
write_tun_config "$TUN_B_CFG" 47006 "$ENDPOINT_IP/32"
if start_tun "$TUN_B_CFG" "$TUN_B_LOG" "B"; then
  TUN_B_UP=1
  probe_plain
  probe_socks "$PRIMARY_PORT"
  capture_report "$TUN_B_LOG" "TUN B"
  info "route to the endpoint now: $(route -n get "$ENDPOINT_IP" 2>/dev/null | awk '/interface:/{print $2}')"
  stop_tun
  TUN_B_UP=0
else
  bad "skipping C"
fi

head1 "verdict"
say "  Compare B and C above:"
say "    B plain FAIL + C plain PASS  => the capture is the fault and the exclusion is the fix."
say "    B plain FAIL + C plain FAIL  => the capture is not (the whole) fault; the chain needs a deeper look."
say "    B plain PASS                 => the bug did not reproduce; the exit or the endpoint differs."
