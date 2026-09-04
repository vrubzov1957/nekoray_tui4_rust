#!/usr/bin/env python3
"""Non-Rust bootstrap checks for environments without rustc/cargo.

These checks are deliberately structural. They do not replace cargo build/test/clippy,
but they exercise the database schema/hot-path shape and guard the architecture invariants
that can be checked without compiling the Rust workspace.
"""
from __future__ import annotations

import hashlib
import os
import re
import sqlite3
import sys
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAILURES: list[str] = []
PASSES: list[str] = []


def ok(name: str) -> None:
    PASSES.append(name)
    print(f"PASS  {name}")


def fail(name: str, detail: str) -> None:
    FAILURES.append(f"{name}: {detail}")
    print(f"FAIL  {name}: {detail}")


def require(name: str, condition: bool, detail: str) -> None:
    (ok(name) if condition else fail(name, detail))


def read(path: str) -> str:
    return (ROOT / path).read_text(encoding="utf-8")


def check_toml() -> None:
    files = sorted(ROOT.rglob("*.toml"))
    try:
        for path in files:
            with path.open("rb") as fh:
                tomllib.load(fh)
    except Exception as exc:  # pragma: no cover - diagnostic script
        fail("TOML parse", f"{path.relative_to(ROOT)}: {exc}")
        return
    ok(f"TOML parse ({len(files)} files)")


def check_yaml() -> None:
    files = sorted((ROOT / ".github" / "workflows").glob("*.yml"))
    if not files:
        fail("workflow YAML", "no workflow files")
        return
    try:
        import yaml  # type: ignore
    except Exception:
        print("SKIP  workflow YAML: PyYAML unavailable")
        return
    try:
        for path in files:
            yaml.safe_load(path.read_text(encoding="utf-8"))
    except Exception as exc:
        fail("workflow YAML", f"{path.relative_to(ROOT)}: {exc}")
        return
    ok(f"workflow YAML ({len(files)} files)")


def check_no_placeholders_or_shell() -> None:
    implementation_roots = [ROOT / "crates", ROOT / "bins", ROOT / "tools"]
    text_files = [p for root in implementation_roots for p in root.rglob("*.rs")]
    bad: list[str] = []
    patterns = [r"\btodo!\s*\(", r"\bunimplemented!\s*\(", r"\bFIXME\b", r"\bTODO\b"]
    for path in text_files:
        text = path.read_text(encoding="utf-8")
        for pattern in patterns:
            if re.search(pattern, text, re.IGNORECASE if "todo" in pattern.lower() else 0):
                bad.append(f"{path.relative_to(ROOT)} matches {pattern}")
    require("no implementation TODO/unimplemented placeholders", not bad, "; ".join(bad[:8]))

    source = "\n".join(path.read_text(encoding="utf-8", errors="replace") for path in text_files)
    shell_patterns = ["sh\", \"-c", "cmd\", \"/C", "powershell\", \"-Command"]
    require("no obvious shell-string execution path", not any(p in source for p in shell_patterns), "found a shell command interpolation pattern")


def check_architecture_constants() -> None:
    actor = read("crates/neko-store/src/actor.rs")
    control = read("crates/neko-control/src/app.rs")
    runtime = read("crates/neko-runtime/src/coordinator.rs")
    event = read("crates/neko-control/src/event_hub.rs")
    tui = read("crates/neko-tui/src/app.rs") + read("crates/neko-tui/src/state.rs")
    traffic = read("crates/neko-tui/src/state.rs") + read("crates/neko-tui/src/traffic.rs")
    api = read("crates/neko-api/src/server.rs")
    table = read("crates/neko-tui/src/table.rs")

    checks = [
        ("DB queue capacity 128", "DB_QUEUE_CAPACITY: usize = 128" in actor),
        ("parser blocking semaphore 2", "Semaphore::new(2)" in control),
        ("runtime command queue 64", "const RUNTIME_QUEUE: usize = 64" in runtime or "const RUNTIME_QUEUE:usize=64" in runtime),
        ("UI event queue 512", "mpsc::channel::<UiEvent>(512)" in tui or "mpsc::channel(512)" in tui),
        ("SSE replay count 4096", "4096" in event),
        ("SSE replay bytes 8 MiB", "8*1024*1024" in event.replace(" ", "")),
        ("traffic graph bounded 600", "600" in traffic),
        ("normal API body max 1 MiB", "1024 * 1024" in api),
        ("import API body max 32 MiB", "32 * 1024 * 1024" in api),
        ("visible-row table slicing", "visible_projection_range" in table and "for projected in visible" in table),
    ]
    for name, condition in checks:
        require(name, condition, "expected invariant marker not found")


def check_rust_delimiters() -> None:
    # Lightweight scanner. It intentionally checks only gross delimiter balance; rustc remains mandatory.
    pairs = {')': '(', ']': '[', '}': '{'}
    for path in sorted(ROOT.rglob("*.rs")):
        text = path.read_text(encoding="utf-8")
        stack: list[tuple[str, int]] = []
        state = "code"
        block_depth = 0
        i = 0
        line = 1
        while i < len(text):
            c = text[i]
            n = text[i + 1] if i + 1 < len(text) else ""
            if c == "\n":
                line += 1
            if state == "code":
                if c == "/" and n == "/":
                    state = "line"; i += 2; continue
                if c == "/" and n == "*":
                    state = "block"; block_depth = 1; i += 2; continue
                if c == '"':
                    state = "string"; i += 1; continue
                if c == "'":
                    # Distinguish common lifetimes from character literals heuristically.
                    j = i + 1
                    escaped = False
                    found = False
                    while j < min(len(text), i + 8) and text[j] != "\n":
                        if not escaped and text[j] == "'":
                            found = True; break
                        if not escaped and text[j] == "\\":
                            escaped = True
                        else:
                            escaped = False
                        j += 1
                    if found:
                        state = "char"; i += 1; continue
                if c in "([{":
                    stack.append((c, line))
                elif c in ")]}":
                    if not stack or stack[-1][0] != pairs[c]:
                        fail("Rust gross delimiter scan", f"{path.relative_to(ROOT)}:{line}: mismatched {c}")
                        return
                    stack.pop()
                i += 1; continue
            if state == "line":
                if c == "\n": state = "code"
                i += 1; continue
            if state == "block":
                if c == "/" and n == "*": block_depth += 1; i += 2; continue
                if c == "*" and n == "/":
                    block_depth -= 1; i += 2
                    if block_depth == 0: state = "code"
                    continue
                i += 1; continue
            if state in {"string", "char"}:
                terminator = '"' if state == "string" else "'"
                if c == "\\": i += 2; continue
                if c == terminator: state = "code"
                i += 1; continue
        if stack:
            fail("Rust gross delimiter scan", f"{path.relative_to(ROOT)}: unclosed {stack[-3:]}")
            return
    ok("Rust gross delimiter scan")


def check_sqlite_100k() -> None:
    migration_paths = sorted((ROOT / "crates" / "neko-store" / "migrations").glob("*.sql"))
    if not migration_paths:
        fail("SQLite migration smoke", "no migrations")
        return
    actor = read("crates/neko-store/src/actor.rs")
    match = re.search(r'const SUMMARY_COLUMNS: &str = "([^"]+)";', actor)
    if not match:
        fail("SQLite compact summary smoke", "SUMMARY_COLUMNS not found")
        return
    columns = match.group(1)
    forbidden = {"spec_json", "raw_uri", "source_meta_json"}
    require("summary columns exclude full spec/raw/source metadata", not any(name in columns for name in forbidden), columns)

    with tempfile.TemporaryDirectory(prefix="nekotui-static-") as tmp:
        db_path = Path(tmp) / "catalog.sqlite3"
        conn = sqlite3.connect(db_path)
        conn.execute("PRAGMA foreign_keys=ON")
        for path in migration_paths:
            conn.executescript(path.read_text(encoding="utf-8"))
        tables = {row[0] for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        required = {"groups", "subscriptions", "servers", "profiles", "split_rules", "runtime_state", "runtime_journal", "system_proxy_journal"}
        require("SQLite migration creates handbook core tables", required <= tables, f"missing {sorted(required - tables)}")

        gid = "018f0000-0000-7000-8000-000000000001"
        now = 1_700_000_000_000
        conn.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?,?,?,?,?,?,?,?,?)",
            (gid, "perf", "manual", 1, 0, 0, now, now, 0),
        )
        insert_sql = """
        INSERT INTO servers(
          id,group_id,protocol,address,port,name,dedupe_schema,dedupe_key,sort_order,test_status,
          traffic_up_total,traffic_down_total,search_key,update_rev,spec_schema_version,spec_json,created_at,updated_at
        ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
        """
        rows = []
        for i in range(100_000):
            sid = f"{i:08x}-0000-7000-8000-{i:012x}"[-36:]
            rows.append((sid, gid, "vless", f"n{i % 251}.example", 443, f"node {i}", 1, hashlib.sha256(str(i).encode()).hexdigest(), i * 10, "unknown", 0, 0, f"node {i} vless n{i % 251}.example:443", 1, 1, '{"kind":"fixture","payload":"not-decoded-on-list"}', now, now))
            if len(rows) == 5000:
                conn.executemany(insert_sql, rows); rows.clear()
        if rows: conn.executemany(insert_sql, rows)
        conn.commit()

        query = f"SELECT {columns} FROM servers WHERE group_id=? ORDER BY sort_order,id"
        plan = [row[3] for row in conn.execute(f"EXPLAIN QUERY PLAN {query}", (gid,))]
        require("summary query uses group/order index", any("idx_servers_group_order" in item for item in plan), repr(plan))
        start = time.perf_counter()
        result = conn.execute(query, (gid,)).fetchall()
        elapsed_ms = (time.perf_counter() - start) * 1000.0
        require("100k compact summary row count", len(result) == 100_000, f"got {len(result)}")
        # Timing is informational because the artifact container is not reference hardware.
        print(f"INFO  100k compact SQLite summary: {elapsed_ms:.1f} ms in artifact container")
        conn.close()



def check_iteration_regressions() -> None:
    root_cargo = tomllib.loads(read("Cargo.toml"))
    workspace_version = root_cargo["workspace"]["package"]["version"]
    require("workspace version is bootstrap 1.2", workspace_version == "0.1.2", workspace_version)

    toolchain = tomllib.loads(read("rust-toolchain.toml"))
    require(
        "release toolchain remains pinned to Rust 1.98.1",
        toolchain.get("toolchain", {}).get("channel") == "1.98.1",
        repr(toolchain.get("toolchain", {}).get("channel")),
    )

    lock = read("Cargo.lock")
    local_packages = {
        "neko-api", "neko-control", "neko-domain", "neko-import", "neko-platform",
        "neko-runtime", "neko-store", "neko-tui", "nekotui", "nekotui-win-helper",
        "nekotuid", "xtask",
    }
    lock_versions: dict[str, str] = {}
    current: str | None = None
    for line in lock.splitlines():
        name_match = re.fullmatch(r'name = "([^"]+)"', line)
        if name_match:
            current = name_match.group(1)
            continue
        version_match = re.fullmatch(r'version = "([^"]+)"', line)
        if version_match and current in local_packages:
            lock_versions[current] = version_match.group(1)
            current = None
    bad_versions = {name: lock_versions.get(name) for name in sorted(local_packages) if lock_versions.get(name) != workspace_version}
    require("Cargo.lock local package versions match workspace", not bad_versions, repr(bad_versions))
    require("Cargo.lock is treated as committed/resolved input", "BOOTSTRAP LOCK SEED" not in lock, "stale seed marker remains")

    justfile = read("justfile")
    setup = justfile.split("setup:", 1)[1].split("\n\nbuild:", 1)[0] if "setup:" in justfile else ""
    require("setup preserves committed lockfile", "generate-lockfile" not in setup and "--locked" in setup, setup.strip())

    normalize = read("crates/neko-import/src/normalize.rs")
    structured = read("crates/neko-import/src/structured.rs")
    require(
        "build-log E0599 canonical_uri Option regression fixed",
        "canonical_uri(&mapped.spec, &mapped.name).ok()" not in normalize,
        "Option-returning canonical_uri still calls .ok()",
    )
    first_import = structured.split("\n", 8)[0:8]
    require(
        "build-log unused parse_vmess_object import removed",
        "parse_vmess_object" not in "\n".join(first_import),
        "parse_vmess_object remains in structured.rs import list",
    )

    paths_rs = read("crates/neko-platform/src/paths.rs")
    require(
        "daemon/TUI runtime path is per-user rather than per-process",
        "std::process::id()" not in paths_rs
        and 'format!("NekoTUI-{uid}")' in paths_rs
        and 'format!("nekotui-{uid}")' in paths_rs,
        "PID-scoped runtime path can split discovery/token/owner-lock between daemon and TUI",
    )

    owner_lock = read("crates/neko-platform/src/owner_lock.rs")
    require(
        "owner lock is private from creation on Unix",
        "OpenOptionsExt" in owner_lock and "options.mode(0o600)" in owner_lock,
        "owner lock relies only on post-create chmod",
    )
    require(
        "malformed runtime owner lock fails safe",
        "runtime owner lock is malformed; refusing automatic takeover" in owner_lock,
        "malformed owner lock may be quarantined without runtime-journal evidence",
    )

    main = read("bins/nekotui/src/main.rs")
    recover_call = "recover_before_runtime_start(&db, paths).await?"
    gate_pos = main.find("if recover_runtime")
    call_pos = main.find(recover_call)
    require(
        "safe embedded mode gates automatic runtime recovery",
        gate_pos != -1 and call_pos > gate_pos and call_pos - gate_pos < 220,
        "recovery call is not directly guarded by recover_runtime",
    )

    api = read("crates/neko-api/src/server.rs")
    sse_section = api[api.find("async fn events("):api.find("fn to_sse(")]
    require(
        "SSE resync closes stale stream",
        sse_section.count("return;") >= 2
        and "event replay gap" in sse_section
        and "client event lag" in sse_section
        and "break;" in sse_section,
        "resync_required can continue delivering deltas on a stale snapshot",
    )

    client = read("crates/neko-api/src/client.rs")
    constructor = client[client.find("pub fn new(base:"):client.find("async fn request<")]
    require(
        "remote SSE client has no global 15s whole-request timeout",
        ".timeout(Duration::from_secs(15))" not in constructor
        and "connect_timeout(Duration::from_millis(750))" in constructor,
        "shared reqwest client can expire a healthy long-lived SSE response",
    )
    require(
        "normal daemon JSON requests retain explicit timeout",
        ".timeout(Duration::from_secs(15))" in client[client.find("async fn request<"):client.find("impl Client")],
        "normal request timeout disappeared while fixing SSE",
    )

    event_hub = read("crates/neko-control/src/event_hub.rs")
    require(
        "SSE replay and live subscription are atomic in EventHub owner turn",
        "ReplaySubscribe" in event_hub and "replay_and_subscribe" in event_hub,
        "replay and subscribe can still race",
    )
    require(
        "public log sequence is allocated inside EventHub owner",
        "Cmd::Log { level, message }" in event_hub
        and "let (seq, _) = self.stats().await" not in event_hub,
        "concurrent events can desynchronize log entry and envelope sequence",
    )

    tui_app = read("crates/neko-tui/src/app.rs")
    require(
        "TUI establishes event stream before bootstrap snapshot",
        tui_app.find("client.events().await?") != -1
        and tui_app.find("client.events().await?") < tui_app.find("client.bootstrap().await?"),
        "bootstrap can miss events before live subscription is established",
    )

    require(
        "canonical runtime apply API is wired",
        '.route("/v1/runtime/apply", post(runtime_apply))' in api
        and '"/v1/runtime/apply"' in client,
        "runtime desired command is missing from server/client parity",
    )

    xtask = read("tools/xtask/src/main.rs")
    require(
        "perf generator creates fixture parent directory",
        "create_dir_all" in xtask and 'fixtures/perf' in xtask,
        "generate-perf can fail on a clean checkout",
    )

    upstream = tomllib.loads(read("upstream/sing-box.toml"))
    target = upstream.get("target", {})
    expected_targets = {
        "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-pc-windows-msvc",
    }
    bad_sha = {}
    for name in sorted(expected_targets):
        value = str(target.get(name, {}).get("sha256", ""))
        if not re.fullmatch(r"[0-9a-f]{64}", value):
            bad_sha[name] = value
    require("sing-box has literal SHA-256 pins for all release targets", not bad_sha, repr(bad_sha))

    workflows = list((ROOT / ".github" / "workflows").glob("*.yml"))
    moving = []
    for path in workflows:
        for line in path.read_text(encoding="utf-8").splitlines():
            if "uses:" in line and re.search(r"@[A-Za-zv][^ #]*", line):
                moving.append(f"{path.name}: {line.strip()}")
    require("GitHub Actions use immutable SHAs", not moving, "; ".join(moving[:8]))

def check_archive_hygiene() -> None:
    banned_parts = {"target", "dist", ".git", "__pycache__", ".pytest_cache", ".mypy_cache"}
    bad = []
    for path in ROOT.rglob("*"):
        rel = path.relative_to(ROOT)
        if any(part in banned_parts for part in rel.parts):
            bad.append(str(rel))
    require("repository has no generated build caches", not bad, ", ".join(bad[:8]))


def main() -> int:
    print(f"nekotui-rs bootstrap static verifier: {ROOT}")
    check_toml()
    check_yaml()
    check_no_placeholders_or_shell()
    check_architecture_constants()
    check_rust_delimiters()
    check_iteration_regressions()
    check_sqlite_100k()
    check_archive_hygiene()
    print(f"\nSummary: {len(PASSES)} passed, {len(FAILURES)} failed")
    if FAILURES:
        for item in FAILURES:
            print(f" - {item}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
