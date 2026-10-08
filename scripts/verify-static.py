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
WARNINGS: list[str] = []

# One character, one escape, or a `\\u{…}` escape — see `_char_literal_end`. The trailing `'` and the
# exclusion of a bare newline are what keep a lifetime (`'a`) from matching.
_CHAR_LITERAL = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F_]+\}|.)|[^'\\\n])'")

# The five published platform directories. `tools/xtask/src/main.rs` owns this table and
# `scripts/archive-release.py` mirrors it, because one is Rust and the other is Python; the release
# bundle check below fails the moment the two disagree instead of shipping the wrong directory name.
PLATFORM_TARGET_PAIRS = (
    ("x86_64-unknown-linux-gnu", "linux-amd64"),
    ("aarch64-unknown-linux-gnu", "linux-arm64"),
    ("x86_64-apple-darwin", "darwin-amd64"),
    ("aarch64-apple-darwin", "darwin-arm64"),
    ("x86_64-pc-windows-msvc", "windows-amd64"),
)


def ok(name: str) -> None:
    PASSES.append(name)
    print(f"PASS  {name}")


def fail(name: str, detail: str) -> None:
    FAILURES.append(f"{name}: {detail}")
    print(f"FAIL  {name}: {detail}")


def require(name: str, condition: bool, detail: str) -> None:
    (ok(name) if condition else fail(name, detail))


def warn(name: str, detail: str) -> None:
    """Record an environmental condition instead of failing the gate.

    Some checks walk the *working tree* rather than the delivered archive, so a developer checkout
    trips them by merely existing (`target/`, `dist/`, `.git`). Those are reported here: visible in
    the output, counted in the summary, but never able to turn the exit code red.
    """
    WARNINGS.append(f"{name}: {detail}")
    print(f"WARN  {name}: {detail}")


def read(path: str) -> str:
    return (ROOT / path).read_text(encoding="utf-8")


def schema_step_is_current(migrations_text: str) -> bool:
    """Whether `CURRENT_SCHEMA_VERSION` names the highest step `neko-store` registers.

    The version is a *moving* number, so it is parsed rather than restated. The checks that use this
    used to hard-code it (`"CURRENT_SCHEMA_VERSION: i64 = 12" in migrations`), with a comment
    claiming the opposite — and the cost is exactly what the comment predicted: adding migration
    `0013` turned two unrelated invariants red while telling the reader nothing about them. Parsing
    also makes the check *stronger* than the literal it replaces: a hard-coded number keeps passing
    when the constant and the registered steps disagree, which is the one state this exists to catch.

    Three things are asserted together, because "current" is only meaningful as a conjunction: the
    constant is declared, it equals the highest registered `MIGRATION_n`, and a file for that step
    exists. A constant bumped without its `.sql`, or a step registered without bumping the constant,
    both fail here — and both are silent at runtime, because SQLite applies whatever it is handed.
    """
    declared = re.search(r"CURRENT_SCHEMA_VERSION:\s*i64\s*=\s*(\d+)", migrations_text)
    registered = [int(n) for n in re.findall(r"const MIGRATION_(\d+):", migrations_text)]
    if declared is None or not registered:
        return False
    version = int(declared.group(1))
    if version != max(registered):
        return False
    migrations_dir = ROOT / "crates/neko-store/migrations"
    return any(migrations_dir.glob(f"{version:04d}_*.sql"))


def golden_config(spec_rs: str) -> str:
    """The generated resolver config as committed — read out of `spec.rs`'s golden expectation.

    The verifier cannot run the generator, and the golden literal *is* what the generator produces:
    `the_seed_config_is_exactly_the_document_it_is_expected_to_be` fails the moment the two differ.
    Reading it back is what lets the manifest's `[config_schema]` be checked against the real
    document rather than against a second list of key names somebody also has to keep in step.

    Returns "" when there is no golden literal, so a missing one is a failing check rather than a
    traceback from deep inside a string index.
    """
    opening = 'let expected = "\\\n'
    if opening not in spec_rs:
        return ""
    start = spec_rs.index(opening) + len(opening)
    end = spec_rs.index('";', start)
    # The only escapes in the golden are the quotes around the bcrypt hash.
    return spec_rs[start:end].replace('\\"', '"')


def filter_url(entry: dict, source: dict) -> str:
    """The URL a catalog entry is fetched from.

    A list is named by its AdGuard number and its URL is the manifest's `[filters_source]` pattern
    applied to it; an explicit `url` on the entry is the escape hatch for a list that does not fit.
    """
    if entry.get("url"):
        return str(entry["url"])
    file = str(source["file"]).replace("{id}", str(entry["id"]))
    return f"{str(source['registry']).rstrip('/')}/{file}"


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


def check_upstream_manifest_schema() -> None:
    required_targets = {
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
        "x86_64-pc-windows-msvc",
    }
    for name in ("sing-box", "xray"):
        path = ROOT / "upstream" / f"{name}.toml"
        try:
            with path.open("rb") as fh:
                manifest = tomllib.load(fh)
        except Exception as exc:  # pragma: no cover - diagnostic script
            fail(f"{name} upstream manifest schema", f"parse failed: {exc}")
            continue

        targets = manifest.get("target")
        if not isinstance(targets, dict):
            fail(f"{name} upstream manifest schema", "missing [target] table")
            continue

        missing = sorted(required_targets - set(targets))
        malformed: list[str] = []
        for target_name, spec in targets.items():
            if not isinstance(spec, dict):
                malformed.append(f"{target_name}: target spec is not a table")
                continue
            missing_fields = [field for field in ("url", "archive", "member") if not isinstance(spec.get(field), str) or not spec.get(field)]
            if missing_fields:
                malformed.append(f"{target_name}: missing/non-string {','.join(missing_fields)}")
            sha = spec.get("sha256")
            if sha is not None and not isinstance(sha, str):
                malformed.append(f"{target_name}: sha256 is not a string")
            elif isinstance(sha, str) and sha and (len(sha) != 64 or any(ch not in '0123456789abcdefABCDEF' for ch in sha)):
                malformed.append(f"{target_name}: sha256 is not 64 hex chars")

        if missing:
            malformed.append(f"missing targets: {missing}")

        if name == "sing-box":
            legacy = "x86_64-apple-darwin-legacy-macos-10.13"
            spec = targets.get(legacy)
            if not isinstance(spec, dict):
                malformed.append(
                    "legacy macOS target is not a flat target key; quote target keys containing dots"
                )
            elif not str(spec.get("url", "")).endswith(
                "sing-box-1.13.21-darwin-amd64-legacy-macos-10.13.tar.gz"
            ):
                malformed.append("legacy macOS target has unexpected URL")

        require(
            f"{name} upstream manifest schema",
            not malformed,
            "; ".join(malformed),
        )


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
    trigger_failures = []
    for path in files:
        text = path.read_text(encoding="utf-8")
        if "  workflow_dispatch:" not in text:
            trigger_failures.append(f"{path.name}: missing workflow_dispatch")
        for automatic in ("  push:", "  pull_request:", "  pull_request_target:", "  schedule:"):
            if f"\n{automatic}" in text:
                trigger_failures.append(f"{path.name}: automatic trigger {automatic.strip()}")
    require(
        "all GitHub workflows are manual-only for pre-stable phase",
        not trigger_failures,
        "; ".join(trigger_failures),
    )

    action_pin_failures = []
    action_pattern = re.compile(r"^\s*uses:\s+[^@\s]+@([^#\s]+)", re.MULTILINE)
    for path in files:
        text = path.read_text(encoding="utf-8")
        for match in action_pattern.finditer(text):
            revision = match.group(1)
            if not re.fullmatch(r"[0-9a-fA-F]{40}", revision):
                action_pin_failures.append(f"{path.name}: unpinned action revision {revision!r}")
    require(
        "all GitHub Actions uses are pinned to full commit SHAs",
        not action_pin_failures,
        "; ".join(action_pin_failures),
    )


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


# ── The strategy pack's derived artifacts ──────────────────────────────────────────────────────
#
# Everything below reads the *committed* artifacts (`packaging/zapret-pack/curated.toml`,
# `pack-v1.jsonl.deflate`, `fixtures/zapret2/ir/*.json`) and holds them against each other. It is not
# a substitute for `cargo run -p xtask -- zapret-pack-check`, which rebuilds them from the fixture
# corpus through the real gates and compares the bytes; it is the part that needs no toolchain, so a
# checkout can be told that its pack, its allowlist and its golden IR disagree before anything is
# compiled.

def _curated_toml() -> dict:
    return tomllib.loads(read("packaging/zapret-pack/curated.toml"))


def _license_digest_matches(manifest: str, license_file: str) -> bool:
    """Whether `license_file` hashes to the digest `manifest` pins for it."""
    pinned = tomllib.loads(read(manifest)).get("license_sha256")
    if not isinstance(pinned, str):
        return False
    digest = hashlib.sha256((ROOT / license_file).read_bytes()).hexdigest()
    return digest == pinned


def _pack_matches_allowlist() -> bool:
    """Decode the committed pack and compare its header and slugs with `curated.toml`.

    The pack is raw-deflate compressed JSON Lines (one record per line), so this is decodable without
    the Rust format: which is the point, because a format that only its own writer can read is not a
    format a reviewer can check in a diff.
    """
    import json
    import zlib

    curated = _curated_toml()
    raw = (ROOT / "packaging/zapret-pack/pack-v1.jsonl.deflate").read_bytes()
    try:
        text = zlib.decompressobj(-15).decompress(raw).decode("utf-8")
    except (zlib.error, UnicodeDecodeError):
        return False
    records = [json.loads(line) for line in text.splitlines() if line.strip()]
    if not records:
        return False
    header, rest = records[0], records[1:]
    if header.get("pack") != "zapret-pack" or header.get("format") != 1:
        return False
    if header.get("id") != curated.get("pack_id"):
        return False
    # The header's Lua pin is a build-time fact: a pack built against another Lua names functions the
    # pinned image does not have (handbook §10.5 п.1).
    compat = None
    for line in read("packaging/zapret-pack/lua-index.txt").splitlines():
        if line.startswith("lua_compat="):
            compat = int(line.split("=", 1)[1].strip())
    if compat is None or header.get("lua", {}).get("compat") != compat:
        return False
    if header.get("lua", {}).get("version") != tomllib.loads(read("upstream/zapret2.toml"))["version"]:
        return False
    expected = {entry["slug"] for entry in curated.get("strategy", [])}
    found = {record["slug"] for record in rest if record.get("t") == "strategy"}
    if expected != found:
        return False
    # `ADR-0085` split the two strings `ADR-0081` had merged: the record's `name` is the spec's
    # **display** name `<upstream name> [<source>]`, and the slug is a different string that stays
    # the pack identity `pack install` reconciles against. So there are two assertions here, not one.
    # The first is the one that survived the split — the record cannot claim one thing and carry a
    # spec saying another. The second is the new one: the display name is exactly what the slug's
    # source token and the curated upstream name spell, so a rename that edited the spec but forgot
    # the record, or invented a source the slug does not begin with, fails here.
    upstream = {entry["slug"]: entry["name"] for entry in curated.get("strategy", [])}
    for record in rest:
        if record.get("t") != "strategy":
            continue
        spec = record.get("spec", {})
        if record.get("name") != spec.get("name"):
            return False
        if spec.get("name") != f'{upstream.get(record["slug"], "")} [{record["slug"].split("-")[0]}]':
            return False
    return True


def _golden_ir_matches_allowlist() -> bool:
    """Whether `fixtures/zapret2/ir/` holds one file per packed slug and nothing else.

    The golden IR is Z2-4's compiler input (`§5`: «10 фикстур-пресетов → IR JSON → argv»), so a
    strategy with no file cannot be compiled and an orphan file compiles a strategy the pack no
    longer ships.
    """
    expected = {f"{entry['slug']}.json" for entry in _curated_toml().get("strategy", [])}
    directory = ROOT / "fixtures/zapret2/ir"
    if not directory.is_dir():
        return False
    found = {path.name for path in directory.iterdir() if path.is_file()}
    return found == expected and expected


def check_architecture_constants() -> None:
    actor = read("crates/neko-store/src/actor.rs")
    control = read("crates/neko-control/src/app.rs")
    runtime = read("crates/neko-runtime/src/coordinator.rs")
    event = read("crates/neko-control/src/event_hub.rs")
    tui = read("crates/neko-tui/src/app.rs") + read("crates/neko-tui/src/state.rs")
    tui_input = read("crates/neko-tui/src/input.rs")
    tui_modal = read("crates/neko-tui/src/modal/mod.rs")
    server_details = read("crates/neko-tui/src/server_details.rs")
    traffic = read("crates/neko-tui/src/state.rs") + read("crates/neko-tui/src/traffic.rs")
    api = read("crates/neko-api/src/server.rs")
    table = read("crates/neko-tui/src/table.rs")
    compiler = read("crates/neko-runtime/src/singbox/compiler.rs")
    tester = read("crates/neko-runtime/src/tester.rs")
    reducer = read("crates/neko-tui/src/reducer.rs")
    render = read("crates/neko-tui/src/render.rs")
    theme = read("crates/neko-tui/src/theme.rs")
    supervisor = read("crates/neko-runtime/src/supervisor.rs")
    runtime_log = read("crates/neko-runtime/src/runtime_log.rs") + read("crates/neko-runtime/src/coordinator.rs")
    tui_main = read("bins/nekotui/src/main.rs")
    importer = read("crates/neko-import/src/lib.rs") + read("crates/neko-import/src/protocols/uri.rs")
    detector = read("crates/neko-import/src/detector.rs")
    normalize = read("crates/neko-import/src/normalize.rs")
    client = read("crates/neko-api/src/client.rs")
    store_catalog = read("crates/neko-store/src/catalog.rs")
    domain_dto = read("crates/neko-domain/src/dto.rs")
    backup = read("crates/neko-control/src/backup.rs")
    transfer = read("crates/neko-platform/src/transfer.rs")
    backup_adr = read("docs/adr/ADR-0019-full-config-backup-restore.md")
    process_adr = read("docs/adr/ADR-0013-process-attribution-observer.md")
    clipboard = read("crates/neko-platform/src/clipboard.rs")
    operation = read("crates/neko-domain/src/operation.rs")
    source = read("crates/neko-import/src/source.rs")
    elevation = read("crates/neko-platform/src/elevation.rs")
    paths = read("crates/neko-platform/src/paths.rs")
    tun_adr = read("docs/adr/ADR-0014-tun-session-authorization.md")
    xray_adr = read("docs/adr/ADR-0015-xray-indirect-fallback.md")
    dev_adr = read("docs/adr/ADR-0017-dev-recipe-is-direct-run.md")
    xhttp_adr = read("docs/adr/ADR-0023-typed-xhttp-transport.md")
    mojibake_adr = read("docs/adr/ADR-0024-mojibake-restore-and-relative-control-gate.md")
    handbook = read("docs/architecture/implementation-foundation-handbook-v1.md")
    domain_server = read("crates/neko-domain/src/server.rs")
    domain_group = read("crates/neko-domain/src/group.rs")
    control_groups = read("crates/neko-control/src/groups.rs")
    xray_runtime = read("crates/neko-runtime/src/xray/mod.rs")
    store_migrations = read("crates/neko-store/src/migrations.rs")
    run_dev = read("scripts/run-dev.sh")
    platform_logging = read("crates/neko-platform/src/logging.rs")
    xtask = read("tools/xtask/src/main.rs")
    xray_manifest = read("upstream/xray.toml")
    singbox_manifest = read("upstream/sing-box.toml")
    justfile = read("justfile")
    # Workflow files are still loaded defensively so a partially checked-out tree yields useful
    # architecture diagnostics instead of aborting the entire supplemental verifier.
    ci_path = ROOT / ".github/workflows/ci.yml"
    release_path = ROOT / ".github/workflows/release.yml"
    ci_workflow = ci_path.read_text(encoding="utf-8") if ci_path.exists() else ""
    release_workflow = release_path.read_text(encoding="utf-8") if release_path.exists() else ""
    install_sh = read("scripts/install.sh")
    install_ps1 = read("scripts/install.ps1")
    install_smoke = read("scripts/test-install-sh.sh")
    packaging_smoke = read("scripts/test-release-packaging.sh")
    platform_sh = read("scripts/platform.sh")
    package_sh = read("scripts/package.sh")
    run_package = read("scripts/run-package.sh")
    archive_release = read("scripts/archive-release.py")
    package_ps1 = read("scripts/package.ps1")
    run_package_ps1 = read("scripts/run-package.ps1")
    native_path = ROOT / ".github/workflows/native.yml"
    native_workflow = native_path.read_text(encoding="utf-8") if native_path.exists() else ""

    checks = [
        ("DB queue capacity 128", "DB_QUEUE_CAPACITY: usize = 128" in actor),
        ("parser blocking semaphore 2", "Semaphore::new(2)" in control),
        ("runtime command queue 64", "const RUNTIME_QUEUE: usize = 64" in runtime or "const RUNTIME_QUEUE:usize=64" in runtime),
        ("UI event queue 512", "mpsc::channel::<UiEvent>(512)" in tui or "mpsc::channel(512)" in tui),
        ("SSE replay count 4096", "4096" in event),
        ("SSE replay bytes 8 MiB", "8*1024*1024" in event.replace(" ", "")),
        ("traffic graph bounded 600", "TRAFFIC_HISTORY_LIMIT: usize = 600" in traffic),
        ("normal API body max 1 MiB", "1024 * 1024" in api),
        ("import API body max 32 MiB", "32 * 1024 * 1024" in api),
        ("full-config restore API body max 64 MiB", "64 * 1024 * 1024" in api),
        (
            "selected-server details expose copy/edit/delete without raw debug dump",
            '"Raw URI"' in server_details
            and '"Traffic",' in server_details
            and 'format!("{label:<label_width$} │ {value}")' in server_details
            and "pub(crate) fn format" in server_details
            and "Y copy URI · E edit · D delete · Esc close" in tui_modal
            # Both keys must reach `Details`. They are written as one or-pattern arm now that
            # clippy's `unnested_or_patterns` asks for `Char('e' | 'v')`; the two-arm spelling
            # stays acceptable so a future re-split of the arms does not fail this check.
            and (
                "KeyCode::Char('e' | 'v') => Some(Action::Details)" in tui_input
                or (
                    "KeyCode::Char('e') => Some(Action::Details)" in tui_input
                    and "KeyCode::Char('v') => Some(Action::Details)" in tui_input
                )
            ),
        ),
        (
            "full JSON backup/restore preserves IDs and uses a private bounded file path",
            'pub schema: String' in backup
            and 'pub id: ServerId' in backup
            and 'pub settings: AppConfig' in backup
            and '.mode(0o600)' in transfer
            and 'configuration backup exceeds the 64 MiB safety limit' in transfer
            and 'file://' in transfer
            and 'stop proxy/TUN runtime before restoring the full configuration' in control
            and 'filesystem/SQLite atomicity' in backup_adr,
        ),
        (
            "server toolbar removes top-row/group duplicates and service label is bracketed",
            "Action::RefreshSubscription" not in render[render.find("let toolbar ="):render.find("fn header_line")]
            and "Action::GroupManager" not in render[render.find("let toolbar ="):render.find("fn header_line")]
            and "Action::SystemProxy" not in render[render.find("let toolbar ="):render.find("fn header_line")]
            and "Service: [installed]" in render
            and "Service: [not installed]" in render,
        ),
        (
            "import detector keeps cheap early classification and bounded malformed fallback",
            "trimmed.to_ascii_lowercase()" not in detector
            and "starts_with_ascii_case_insensitive" in detector
            and "json_parse_fallback" in importer
            and "yaml_parse_fallback" in importer
            and "leading_uri_line_preserves_spaces_in_fragment_name" in importer,
        ),
        (
            "GeoIP probes follow reference provider priority under one shared budget",
            tester.find('"cloudflare-trace"') < tester.find('"ip-api"')
            < tester.find('"ipapi.co"') < tester.find('"ipwho.is"')
            and tester.find('"cloudflare-trace"') >= 0
            and "GEOIP_OVERALL_BUDGET" in tester
            and "for provider in GEOIP_PROVIDERS" in tester
            and "FuturesUnordered" not in tester[tester.find("async fn probe_geoip("):tester.find("async fn probe_geoip_provider")],
        ),
        ("visible-row table slicing", "visible_projection_range" in table and "for projected in visible" in table),
        (
            "sing-box explicit domain resolvers",
            '"default_domain_resolver"' in compiler and 'value["domain_resolver"]' in compiler,
        ),
        (
            "primary DNS remote resolver detours through proxy",
            '"type":"https"' in compiler.replace(" ", "")
            and '"detour":"proxy"' in compiler.replace(" ", ""),
        ),
        (
            "server tester captures bounded sing-box diagnostics",
            "PROCESS_LOG_BYTES" in tester and "Stdio::piped()" in tester and "with_process_log" in tester,
        ),
        (
            "server and event-log navigation wraps",
            "wrap_index" in reducer and "move_log" in reducer and "max_log_scroll" in reducer,
        ),
        (
            "bounded nested Base64 import remains enabled",
            "limits.max_depth" in importer and "looks_like_base64_token(text.trim())" in importer,
        ),
        (
            "runtime stdout/stderr uses bounded public-log bridge",
            "RuntimeLogLine" in runtime_log
            and "broadcast::channel(RUNTIME_LOG_QUEUE)" in runtime_log
            and "stdout_log_tx.send(RuntimeLogLine" in supervisor
            and "spawn_runtime_log_bridge" in control,
        ),
        (
            "interactive tracing uses rotating file streams without writing into Ratatui",
            "init_logging(&paths" in tui_main
            and 'format!("{stem}-lite.log")' in platform_logging
            and 'format!("{stem}-import.log")' in platform_logging
            and "DEFAULT_MAX_BYTES: u64 = 10 * 1024 * 1024" in platform_logging
            and "DEFAULT_ROTATED_FILES: usize = 4" in platform_logging
            and "RotatingWriter" in platform_logging
            and "sync_channel(DEFAULT_LOG_QUEUE_CAPACITY)" in platform_logging
            and "TrySendError::Full" in platform_logging
            and "dropped_events" in platform_logging
            and "sing_box=warn" in platform_logging
            and 'target: "neko_import::pipeline"' in importer
            and 'target: "neko_import::pipeline"' in source,
        ),
        (
            "runtime presentation requires observed-ready planes",
            "runtime_slot_ready" in tui
            and "observed.slot == slot && observed.ready" in tui
            and "effective_connection" in table,
        ),
        (
            "system proxy status re-observes OS state",
            "NativeSystemProxy.snapshot()" in control
            and "system proxy differs from the state applied by NekoTUI" in control
            and "runtime_slot_is_ready(&self.inner.runtime.snapshot(), RuntimeSlot::Primary)" in control,
        ),
        (
            "Go-style runtime header palette is stateful",
            "HEADER_IDLE_SURFACE" in theme
            and "HEADER_SOCKS_SURFACE" in theme
            and "HEADER_SYSTEM_SURFACE" in theme
            and "HEADER_TUN_SURFACE" in theme
            # The sixth state: an AUX channel up and no Primary held (ADR-0064). Its surface is a grey
            # of its own, so a header that reused the idle one would silently lose the signal.
            and "HEADER_AUX_SURFACE" in theme
            and "state.aux_only_active()" in render
            and "label: \"AUX\"" in render
            and "state.system_proxy_active()" in render
            and "state.tun_active()" in render,
        ),
        (
            "event log is one-row and tracks paused unseen lines",
            "log_unseen_lines" in tui
            and "format_log_clock" in render
            and "Intentionally no Wrap" in render
            and "PAUSED +{}" in render,
        ),
        (
            "event hub owns log sequence and 5000-line ring",
            "Log {" in event
            and "const LOG_RING: usize = 5000" in event
            and "let event_seq = seq.saturating_add(1)" in event,
        ),
        (
            "embedded startup separates selection from runtime recovery",
            "mode == BackendMode::Embedded" in control
            and "clear_runtime_desired" in control
            and "mode == BackendMode::Daemon" in control,
        ),
        (
            "latency/speed hotkeys use current-group and all-groups scopes",
            "start_speed_current_from" in control
            and "start_speed_current_from" in client
            and "client.start_speed_current_from(" in tui
            and "KeyCode::Char('l') => Some(Action::Latency)" in read("crates/neko-tui/src/input.rs")
            and "KeyCode::Char('L') => Some(Action::LatencyAll)" in read("crates/neko-tui/src/input.rs")
            and "KeyCode::Char('s') => Some(Action::Speed)" in read("crates/neko-tui/src/input.rs")
            and "KeyCode::Char('S') => Some(Action::SpeedAll)" in read("crates/neko-tui/src/input.rs")
            and "single-server speed tests are not exposed" in read("crates/neko-api/src/server.rs")
            and "start_speed_connected" not in client,
        ),
        (
            "source URL/file imports carry provenance into atomic subscription groups",
            "source_url: Option<String>" in domain_dto
            and "apply_source_import" in control
            and "ApplySourceImport" in actor
            and "SourceImportApplyResult" in store_catalog
            and "subscription group created" in control,
        ),
        (
            "file-backed subscription groups can refresh",
            'sub.source_type == "file"' in control
            and 'load_import_source(&sub.url, SourceKind::File' in control,
        ),
        (
            "source re-import updates imported shape without losing observed telemetry",
            "existing_rows_for_group" in actor
            and "preserve_observed_server_state" in actor
            and "update_existing_server(&tx, server)" in actor
            and 'assert_eq!(rows[0].latency_ms, Some(42))' in actor,
        ),
        (
            "macOS Finder clipboard preserves copied files as file URLs",
            "NSPasteboard" in clipboard
            and "readObjectsForClasses" in clipboard
            and 'Command::new("/usr/bin/osascript")' in clipboard
            and "normalize_clipboard_file_url" in clipboard,
        ),
        (
            "terminal-stable server names convert flags and strip unstable emoji/RTL",
            "stable_display_name" in normalize
            and "is_regional_indicator" in normalize
            and "stable_table_name" in table
            and '"[DE] Germany | [BL]"' in table,
        ),
        (
            "test result cells style availability independently from row",
            "test_result_display" in table
            and "TestStatus::Unavailable" in table
            and "theme::MUTED" in table
            and "TestStatus::Available" in table
            and "theme::GREEN" in table,
        ),
        (
            "process attribution observes Clash flows and suppresses TUN bridge duplicates",
            "spawn_connection_observer" in control
            and "processPath" in control
            and "connection_log_line" in control
            and 'Some("tun-bridge-in")' in control
            and "2 seconds" in process_adr,
        ),
        (
            "AUX process attribution reuses the 250 ms accounting snapshot",
            "fetch_aux_controller_snapshot" in control
            and "aux_process_ready" in control
            and "fetch_aux_connection_counters" not in control
            and "250 ms" in process_adr,
        ),
        (
            "sing-box compiler enables supported process discovery on all runtime planes",
            compiler.count('"find_process":true') >= 3,
        ),
        (
            "group manager edits name/kind/subscription URL with revisioned persistence",
            "UpdateGroup" in actor
            and "fn update_group(" in actor
            and '"/v1/groups/{id}/settings"' in api
            and "ModalState::EditGroup" in tui
            and "client.update_group(" in tui
            and "client.subscriptions()" in tui,
        ),
        (
            "group manager is a complete persistent create/switch/edit/reorder/delete workflow",
            "ModalState::GroupManager { index, error }" in tui
            and "ModalState::GroupDeleteConfirm" in tui
            and "manager_index: Some(*index)" in tui
            and "move_group_transactional" in tui
            and "client.reorder_groups(" in tui
            and "refresh_group_context" in tui
            and "GroupDeleteConfirm" in tui_modal
            and "Shift+↑↓" in tui_modal
            and "N new" in tui_modal
            and "D delete" in tui_modal,
        ),
        (
            "traffic graph uses committed one-second history, visible-window peaks and cached connection metadata",
            "GRAPH_FRAME_INTERVAL: Duration = Duration::from_millis(100)" in tui
            and "TRAFFIC_GRAPH_SAMPLE_INTERVAL: Duration = Duration::from_secs(1)" in control
            and "counter_rate(primary_base, current_primary)" in control
            and "elapsed < TRAFFIC_GRAPH_SAMPLE_INTERVAL" in control
            and "rates.primary_up.saturating_add(rates.aux_up)" in control
            and "rates.primary_down.saturating_add(rates.aux_down)" in control
            and "TRAFFIC_GRAPH_AUX_FRESHNESS" in control
            and "last.at_ms.div_euclid(1_000) >= second" in traffic
            and "TRAFFIC_HISTORY_LIMIT: usize = 600" in traffic
            and "let advanced = state.traffic.push(scope, sample);" in tui
            and "if visible && advanced" in tui
            and "let up_peak = max_value(&up);" in traffic
            and "let down_peak = max_value(&down);" in traffic
            and "TrafficWindow::from_history" in traffic
            and "fit_connection_label" in traffic
            and "ensure_traffic_connection_meta" in tui
            and "*only primary" in traffic
            and "traffic_sample_visible" in tui
            and "replace_runtime" in tui
            and "effective_connection_count() > 0 && state.graph != GraphMode::Off" in render
            and "inner.height >= 4" in render
            and "frame.render_widget(Clear, graph_rect)" in render
            and "Paragraph::new(lines), inner" in render
            and "GraphMode::Off => GraphMode::Primary" in reducer
            and "GraphMode::Primary => GraphMode::All" in reducer
            and "GraphMode::All => GraphMode::Off" in reducer,
        ),
        (
            "Shadowsocks SIP003 support is lossless for sing-box whitelist and fail-closed otherwise",
            # The alias table has ONE home (`neko-domain`), because the importer and the compiler must
            # agree on it; a second copy is a second answer whose failure mode is a server the importer
            # accepts and the compiler rejects, or the reverse (ADR-0061). The three alias arms are
            # asserted literally so a spelling silently dropped from the whitelist fails the gate.
            "canonical_sip003_plugin" in domain_server
            and '"obfs-local" | "simple-obfs" | "obfs" => Some("obfs-local")' in domain_server
            and '"v2ray-plugin" => Some("v2ray-plugin")' in domain_server
            and "neko_domain::canonical_sip003_plugin" in normalize
            and "neko_domain::canonical_sip003_plugin" in compiler
            and 'reason_code: "shadowsocks_sip003_plugin"' in normalize
            and 'reason_code: "shadowsocks_sip003_backend_conflict"' in normalize
            and "clash_shadowsocks_plugin_opts" in read("crates/neko-import/src/structured.rs")
            and 'x["plugin"] = json!(plugin)' in compiler
            and 'x["plugin_opts"] = json!(opts)' in compiler
            and "unsupported Shadowsocks SIP003 plugin for sing-box" in compiler
            and "shadowsocks_sip003_plugin_maps_to_sing_box_fields" in compiler,
        ),
        (
            "the group list holds the user's groups and never the raw tier's storage partition",
            "pub const fn is_user_group(self) -> bool" in domain_group
            and "matches!(self, Self::Manual | Self::Subscription)" in domain_group
            and "pub fn user_groups(groups: Vec<GroupSummary>) -> Vec<GroupSummary>" in control_groups
            and "pub fn complete_group_reorder(" in control_groups
            and "groups: crate::groups::user_groups(self.inner.db.list_groups().await?)" in control
            and "Ok(crate::groups::user_groups(" in control
            and "crate::groups::complete_group_reorder(&ordered_ids, &stored)?" in control
            and "async fn require_user_group(&self, group_id: GroupId)" in control
            and "fn not_a_user_group() -> PublicError" in control
            and "self.groups = neko_control::user_groups(groups);" in tui
            and "{} srv · rev {}" in tui_modal
            and 'format!("{} strategies", g.zapret_strategy_count)' not in tui_modal,
        ),
        (
            "the Primary is a role the plan may hold zero times",
            # The model: the flag is preserved, not invented, and the two readers exist.
            "pub fn primary(&self) -> Option<&RuntimeConnection>"
            in read("crates/neko-domain/src/runtime.rs")
            and "pub fn aux(&self) -> impl Iterator<Item = &RuntimeConnection>"
            in read("crates/neko-domain/src/runtime.rs")
            and "let has_primary = self.connections.iter().any(|c| c.primary);"
            in read("crates/neko-domain/src/runtime.rs")
            # The compiler and coordinator read the role, not index 0.
            and "let aux = desired.aux().collect::<Vec<_>>();" in compiler
            and "let primary = if let Some(primary_conn) = desired.primary()" in compiler
            and "let aux_needs_xray = desired.aux().any(|connection| {" in runtime
            and "primary: conn.primary," in runtime
            and "if let Some(primary) = desired.connections.iter_mut().find(|c| c.primary)"
            in runtime
            # The AUX toggle never promotes: the shortcut that made the selected server Primary is gone.
            and "return self.connect_primary(server_id).await;"
            not in read("crates/neko-control/src/app.rs")
            # TUN and the system proxy RESOLVE a Primary on an empty or AUX-only set (the persisted
            # selection, or the connection already up) rather than refusing it — the behaviour the
            # empty-runtime path always had. Both call one shared resolver.
            and "async fn ensure_primary(" in control
            and "self.ensure_primary(&mut desired, &profile).await?" in control
            and "select a server before enabling TUN" in control
            and "select a server before enabling the system proxy" in control
            and "TUN requires a Primary connection" in compiler,
        ),
        (
            "the distribution block has one base port and one derivation",
            "pub const DEFAULT_BASE_PORT: u16 = 2080;"
            in read("crates/neko-domain/src/ports.rs")
            and "pub const fn aux_port(base: u16, slot: u16) -> Option<u16>"
            in read("crates/neko-domain/src/ports.rs")
            and 'pub const BASE_PORT_ENV: &str = "NEKOTUI_BASE_PORT";'
            in read("crates/neko-domain/src/ports.rs")
            and "socks_port: neko_domain::ports::DEFAULT_BASE_PORT,"
            in read("crates/neko-platform/src/config.rs")
            and "neko_domain::ports::parse_base_port" in read("crates/neko-platform/src/config.rs")
            # The exit pool states only its span; the base is not a second literal here.
            and "pub const HOST_PORT_BASE" not in read("crates/neko-runtime/src/zapret/exit.rs")
            and "pub const HOST_PORT_SPAN: u16 = neko_domain::ports::AUX_SPAN;"
            in read("crates/neko-runtime/src/zapret/exit.rs")
            and "neko_domain::ports::aux_port(base, slot as u16)"
            in read("crates/neko-control/src/zapret.rs")
            and "neko_domain::ports::first_aux_port(self.base_port)"
            in read("crates/neko-control/src/zapret.rs")
            and "base_port: self.inner.cfg.app_config.socks_port," in control
            and "pub base_port: u16," in tui
            and "neko_domain::ports::aux_port(state.base_port, u16::from(digit))" in tui
            and 'run-package-port base="2080":' in read("justfile")
            and "NEKOTUI_BASE_PORT={{base}} sh scripts/run-package.sh" in read("justfile"),
        ),
        (
            "opening the virtual Zapret group does not block on the catalog",
            "struct PendingZapret" in tui
            and "fn request_zapret_read(" in tui
            and "fn apply_pending_zapret(" in tui
            and "fn place_zapret_cursor(" in tui
            # The view entry requests the read instead of awaiting it inline.
            and "request_zapret_read(client, rt, pending);" in read("crates/neko-tui/src/app.rs")
            and "apply_pending_zapret(&mut state, rt.block_on(finished.handle));"
            in read("crates/neko-tui/src/app.rs"),
        ),
        (
            "current-group tests start at cursor in the active projection order",
            "enum TestOrder" in operation
            and "test_rows_from" in control
            and "split_off(start)" in control
            and "start_latency_current_from" in control
            and "start_speed_current_from" in control
            and "test_selection_starts_at_cursor_and_never_includes_rows_above_it" in control,
        ),
        (
            "test operations expose scope for exact button highlight and repeat-to-cancel",
            "pub scope: Option<String>" in operation
            and "scope: busy_key.clone()" in read("crates/neko-control/src/operation_registry.rs")
            and "active_test_operation(state, Action::Latency)" in tui
            and "active_test_operation(state, Action::Speed)" in tui
            and 'Some("all-groups")' in tui
            and "test_operation_active(state, *action)" in render,
        ),
        (
            "two-level test confidence maps discovery blue and strict success green",
            "RELAXED_LATENCY_URLS" in tester
            and "probe_latency_relaxed" in tester
            and "pub strict: bool" in tester
            and "TestStatus::Reachable" in control
            and "TestStatus::Reachable" in table
            and "theme::BLUE" in table
            and "TestStatus::Available" in table
            and "theme::GREEN" in table,
        ),
        (
            "speed confidence requires quick payload evidence before blue and strict throughput for green",
            "RELAXED_SPEED_URLS" in tester
            and "RELAXED_SPEED_PROOF_BYTES" in tester
            and "RELAXED_SPEED_SAMPLE_BYTES" in tester
            and "probe_speed_relaxed" in tester
            and "quick data-path success" in tester
            and "Latency-only success is metadata" in tester
            and "relaxed_latency.is_some() || relaxed_down.is_some()" not in tester
            and "result.available && result.strict" in control
            and "TestStatus::Reachable" in control
            and "TestStatus::Unavailable" in control,
        ),
        (
            "speed GeoIP is proxied, persisted on success, and preserved on failed tests",
            "probe_geoip(" in tester
            and "ip-api" in tester
            and "ipapi.co" in tester
            and "ipwho.is" in tester
            and "cloudflare-trace" in tester
            and "NekoTUI-GeoIP/1.0" in tester
            and "geo_country_code=CASE WHEN ?5 IS NULL THEN geo_country_code ELSE ?5 END" in actor
            and "geo_city=CASE WHEN ?5 IS NULL THEN geo_city ELSE ?6 END" in actor
            and "speed_verdict_overrides_old_reachable_without_erasing_geo" in actor
            and "stable_table_display_name" in table
            and "[{country}, {city}]" in table
            and "patch_latency_result(server_id, result_status" not in control,
        ),
        (
            "legacy textual imports decode without two full fallback copies",
            "decode_text_bytes" in source
            and "utf-16le" in source
            and "windows-1251" in source
            and "windows-1252" in source
            and "single_byte_score" in source
            and "let cp1251 = decode_single_byte" not in source
            and "sanitize_or_reject_controls" in source
            and "decode_text_bytes" in control
            and "decode_text_bytes" in read("crates/neko-control/src/subscription_service.rs"),
        ),
        (
            "TUN paths are absolute and Linux authorization is isolated to private capability copies",
            "absolute_without_io" in paths
            and 'var_os("XDG_RUNTIME_DIR")' in paths
            and "current_uid()?" in paths
            and "std::process::id()" not in paths
            and "prepare_linux_capability_binary" in elevation
            and 'cap_net_admin,cap_net_raw=ep' in elevation
            # One role per privileged binary, each in its own private directory and each granted
            # only what it needs. The TUN sidecar, the zapret raw-tier engine and the nftables tool
            # that installs the engine's capture rule must never share a copy, or a file-capability
            # granted for one could be executed as another. Handbook §12.2 generalises ADR-0014 by
            # binary instead of hard-coding the sing-box path, so the check names every role rather
            # than one binary name — and the capture role's narrower grant is pinned too, because a
            # firewall tool has no use for `cap_net_raw` and widening it would be a silent
            # privilege escalation.
            and '".tun-capability"' in elevation
            and '".zapret-capability"' in elevation
            and '".zapret-capture-capability"' in elevation
            and "enum CapabilityRole" in elevation
            and '"sing-box-tun"' in elevation
            and '"nfqws"' in elevation
            and '"nft"' in elevation
            and '"cap_net_admin=ep"' in elevation
            and "the_three_capability_roles_never_share_a_copy" in elevation
            and "the_capture_role_is_granted_less_than_the_packet_engine" in elevation
            and "zapret_engine_run_command" in elevation
            and "zapret_capture_command" in elevation
            and "Primary/AUX" in tun_adr
            and "start_macos_sudo_keepalive_once" in elevation,
        ),
        (
            "sing-box bootstrap selects upstream legacy Darwin amd64 asset on old local macOS",
            '[target."x86_64-apple-darwin-legacy-macos-10.13"]' in singbox_manifest
            and 'sing-box-1.13.21-darwin-amd64-legacy-macos-10.13.tar.gz' in singbox_manifest
            and '4475aa81feb19c2090e48fca376bba1fc2df197657f05ce00d2041c78978d9d7' in singbox_manifest
            and "select_asset_target_for_macos_major" in xtask
            and "host_macos_major" in xtask
            and 'x86_64-apple-darwin-legacy-macos-10.13' in xtask
            and "macOS < 12 detected" in xtask
            and 'let expected_stamp = format!("{}\\n{target}\\n{asset_target}", manifest.version);' in xtask
            and "stdout={stdout:?} stderr={stderr:?}" in xtask
            and "old_intel_macos_uses_legacy_sing_box_asset_for_local_fetch" in xtask
            and "modern_or_explicit_macos_fetch_keeps_standard_asset" in xtask,
        ),
        (
            "Xray fallback is classifier-gated, persisted and supervised without generic retry",
            "Default remains sing-box" in xray_adr
            and "RequiredBackend" in xray_adr
            and "Arbitrary sing-box startup/test failure" in xray_adr
            and "loopback SOCKS" in xray_adr
            and "pub enum RequiredBackend" in domain_server
            and "required_backend(&self)" in domain_server
            and "runtime_backend" in store_migrations
            and "RunningXray" in xray_runtime
            and '.args(["run", "-test", "-config"])' in xray_runtime
            and "synthetic_socks_spec" in xray_runtime
            and "RequiredBackend::Xray" in tester
            and "RequiredBackend::Xray" in runtime
            and "protocol_badge" in table
            and "label.push('x')" in table
            and 'version = "26.3.27"' in xray_manifest
            and 'github_repository = "XTLS/Xray-core"' in xray_manifest
            and "Command::Xray" in xtask
            and "fetch_xray" in xtask
            and "release_digest" in xtask
            and "let xray = fetch_xray(Some(target)).await?" in xtask,
        ),
        (
            "XHTTP is a typed canonical transport rendered only by the auxiliary Xray backend",
            "Supersedes: ADR-0022 decision 7" in xhttp_adr
            and "typed canonical transport" in xhttp_adr
            and "Transport::Xhttp" in domain_server
            and "pub enum XhttpMode" in domain_server
            and "transport_requires_xray" in domain_server
            and "Xhttp" in read("crates/neko-import/src/canonical.rs")
            and "Xhttp" in normalize
            and "splithttp" in importer
            and "xhttpSettings" in read("crates/neko-import/src/structured.rs")
            and '"type", "xhttp".into()' in read("crates/neko-import/src/export.rs")
            and "xhttpSettings" in xray_runtime
            and "xhttp transport cannot be rendered by sing-box" in compiler,
        ),
        (
            "single-byte-decode mojibake is restored only on proof and the control gate stays relative",
            "repair_latin1_mojibake" in source
            and "restore_latin1_run" in source
            and "is_c1_control" in source
            and "let allowance = chars.saturating_div(4096).max(32);" not in source
            and "forbidden.saturating_mul(200) <= chars" in source
            and "repaired_mojibake" in source
            and "repair_latin1_mojibake" in control
            and "is_email_protection_placeholder" in importer
            and "EMAIL_PROTECTION_PLACEHOLDER_MESSAGE" in importer
            and "provider profile" in mojibake_adr,
        ),
        (
            "footer uses severity colors, dual core versions and terminal test counts",
            "FlashSeverity::Neutral => theme::MUTED" in render
            and "FlashSeverity::Success => theme::GREEN" in render
            and "FlashSeverity::Error => theme::RED" in render
            and 'sing-box {} · xray {}' in render
            and ".fg(theme::MUTED)" in render
            and "latency complete · {completed}/{total} · light" in control
            and "speed complete · {completed}/{total} · light" in control,
        ),
        (
            "BOM-less UTF-16 heuristic precedes UTF-8 fast path",
            source.find("likely_utf16(bytes)") < source.find("std::str::from_utf8(bytes)")
            and "decodes_short_utf16le_without_bom_by_nul_pattern" in source
            and "decodes_utf16be_without_bom_by_nul_pattern" in source,
        ),
        (
            "reachable status is coherent across domain/store and destructive cleanup is strict",
            "Reachable," in domain_server
            and "is_definitively_unavailable" in domain_server
            and '"reachable" => Ok(TestStatus::Reachable)' in actor
            and 'TestStatus::Reachable => "reachable"' in actor
            and "test_status='unavailable'" in actor
            and "test_status IN ('unavailable','error')" not in actor
            and "drop_unavailable_keeps_reachable_and_error_evidence" in actor,
        ),
        (
            "macOS TUN lets sing-box allocate utun instead of forcing nekotui0",
            'if os != "macos"' in compiler
            and 'inbound["interface_name"] = json!("nekotui0")' in compiler
            and "macos_tun_leaves_interface_name_and_stack_to_sing_box" in compiler,
        ),
        (
            "developer run is direct and upstream recipes include Xray",
            "dev: run" in justfile
            and "xray:" in justfile
            and "upstreams: sing-box xray" in justfile
            and "xray-check: upstream-check" in justfile
            and "NEKOTUI_XRAY" in run_dev
            and "just dev` is a direct alias" in dev_adr
            and "ADR-0017" in handbook
            and "bin/xray" in handbook,
        ),
        (
            "release workflow is manual and packages verified sing-box plus Xray",
            "workflow_dispatch:" in release_workflow
            and "cargo run -p xtask --locked -- package" in release_workflow
            and "scripts/prepare-release-metadata.sh" in release_workflow
            and "scripts/test-release-packaging.sh" in release_workflow
            and "image: ubuntu:20.04" in release_workflow
            and "ubuntu-24.04-arm" in release_workflow
            and "macos-15-intel" in release_workflow
            and "actions/upload-artifact@043fb46d1a93c77aae656e7c1c64a875d1fc6a0a" in release_workflow
            and "cargo install cargo-deny --version 0.20.2 --locked" in ci_workflow
            and "cargo install cargo-deny --version 0.20.2 --locked" in release_workflow
            and "cargo deny check" in ci_workflow
            and "cargo deny check" in release_workflow
            and "bin/xray" in install_sh
            and "bin\\xray.exe" in install_ps1,
        ),
        (
            "release bundles are addressed by platform and the two tables agree",
            all(
                f'("{target}", "{platform}")' in xtask
                and f'"{target}": "{platform}"' in archive_release
                for target, platform in PLATFORM_TARGET_PAIRS
            )
            and 'PathBuf::from("dist").join(platform)' in xtask
            and "dist / platform" in archive_release
            and "platform_for_target" in xtask
            and "no release platform mapping for target" in xtask,
        ),
        (
            "packaging refuses incomplete bundles and the smoke cannot destroy a real dist",
            'REQUIRED_MEMBERS = ("nekotui", "nekotuid", "bin/sing-box", "bin/xray", "bin/usque")'
            in archive_release
            and '"bin/usque"' in archive_release
            and '"bin/usque"' in read("scripts/verify-release-bundle.py")
            and "verify_staging" in archive_release
            and "nekotui-win-helper.exe" in archive_release
            and 'work="$tmp/dist"' in packaging_smoke
            and "verify-release-bundle.py" in packaging_smoke
            and 'nekotui-$version-$target' not in packaging_smoke
            and "nekotui-$platform" in packaging_smoke,
        ),
        (
            "package recipes are platform addressed and run-package reuses the in-app switch",
            "package:\n    sh scripts/package.sh" in justfile
            and "package-macos:\n    sh scripts/package.sh macos" in justfile
            and "package-linux:\n    sh scripts/package.sh linux" in justfile
            and "package-windows:\n    sh scripts/package.sh windows" in justfile
            and "package-target T:" in justfile
            and "run-package:\n    sh scripts/run-package.sh" in justfile
            and 'platform="$os-$arch"' in platform_sh
            and 'MINGW*|MSYS*|CYGWIN*) os="windows"' in platform_sh
            and "host-platform" in package_sh
            and "dist/$platform" in run_package
            and "platform.sh host-platform" in run_package
            and "NEKOTUI_DAEMON_EXE" in run_package
            and "nekotui-package" not in run_package
            and "exec \"$ui\" \"$@\"" in run_package
            and "--embedded" not in run_package
            and "--remote" not in run_package,
        ),
        (
            "packaged runs keep state in the platform application directories, not the build tree",
            "target/package-home" not in run_package
            and "target/package-home" not in run_package_ps1
            and "unset NEKOTUI_HOME" in run_package
            and "Remove-Item Env:NEKOTUI_HOME" in run_package_ps1
            and "unset NEKOTUI_DAEMON_EXE" in run_package
            and "Remove-Item Env:NEKOTUI_DAEMON_EXE" in run_package_ps1
            and "target/dev-home" in run_dev,
        ),
        (
            "release workflow records provenance and verifies the assembled bundle",
            "NEKOTUI_GIT_COMMIT: ${{ github.sha }}" in release_workflow
            and "NEKOTUI_DISTRIBUTION: release" in release_workflow
            and "NEKOTUI_BUILD_DATE_UTC=$(date -u +%Y-%m-%dT%H:%M:%SZ)" in release_workflow
            and "python3 scripts/verify-release-bundle.py dist" in release_workflow
            and "cargo run -p xtask --locked -- package --target" in release_workflow,
        ),
        (
            "Windows packaging keeps a native entry point and a parse gate",
            "nekotui-win-helper.exe" in package_ps1
            and "Remove-Item Env:NEKOTUI_HOME" in run_package_ps1
            and "Remove-Item Env:NEKOTUI_DAEMON_EXE" in run_package_ps1
            and "bin\\sing-box.exe" in run_package_ps1
            and "scripts/package.ps1" in native_workflow
            and "scripts/run-package.ps1" in native_workflow
            and "runner.os == 'Windows'" in native_workflow,
        ),
        (
            "installer smoke runs on the host platform instead of assuming Linux",
            'platform="linux-amd64"' not in install_smoke
            and 'platform="$os-$arch"' in install_smoke
            and "LaunchAgents/app.nekotui.nekotuid.plist" in install_smoke
            and "systemd/user/nekotuid.service" in install_smoke,
        ),
        (
            "original-order projection avoids per-row UUID string allocation",
            "(row.sort_order, row.id)" in control
            and "(self.summaries[i].sort_order, self.summaries[i].id)" in tui
            and "row.id.to_string()" not in control[control.find("fn test_rows_from"):control.find("fn is_internal_tun_bridge")],
        ),
    ]
    for name, condition in checks:
        require(name, condition, "expected invariant marker not found")


def _without_tests(text: str) -> str:
    """Return ``text`` with a trailing ``#[cfg(test)] mod tests { … }`` block removed.

    Rule checks read source text, and a test is allowed to say the thing the rule forbids in order
    to assert its absence. Cutting at the first `#[cfg(test)]` is exact here rather than
    approximate because the convention this repository follows is that the test module is the last
    item in its file — a file that grows code after it fails this silently, so the convention is
    what makes the cut safe, and it is worth a look when a rule check suddenly starts passing.
    """
    head, marker, _tests = text.partition("#[cfg(test)]")
    return head if marker else text


def _char_literal_end(text: str, i: int) -> int | None:
    """Return the index just past a character literal whose opening quote is at ``i``.

    Returns None when the quote starts a *lifetime*, because the two are the same character to
    this scan and guessing wrong silently eats delimiters. The heuristic that looked ahead for
    another quote on the same line turned `fn up<'a>(&'a self, …)` into one quoted literal, so the
    `(` that opens the argument list vanished and the matching `)` was reported as unbalanced — a
    false failure on code `rustc` accepts, and a false *pass* on the rest of the file. Rust itself
    cannot disambiguate the general case either, so this matches only the shapes a character
    literal actually has: one character, one escape, or a `\\u{…}` escape between the quotes. A
    lifetime is never one of those, so it is skipped and the delimiters around it stay counted.
    """
    match = _CHAR_LITERAL.match(text, i)
    return None if match is None else match.end()


def _raw_string_end(text: str, i: int) -> int | None:
    """Return the index just past a raw string starting at ``i``, or None if there is none.

    Recognizes `r"..."`, `r#"..."#` (any number of `#`), and the byte forms `br"..."` /
    `br#"..."#`. A raw string has no escape sequences, so its terminator is exact: the closing quote
    followed by exactly the opening run of `#`. The scan is bounded by the end of the text, so a
    malformed literal reports as unterminated rather than by wrapping around.
    """
    if text[i] == "b":
        if i + 1 >= len(text) or text[i + 1] != "r":
            return None
        cursor = i + 2
    elif text[i] == "r":
        cursor = i + 1
    else:
        return None
    hashes = 0
    while cursor < len(text) and text[cursor] == "#":
        hashes += 1
        cursor += 1
    if cursor >= len(text) or text[cursor] != '"':
        return None
    terminator = '"' + "#" * hashes
    end = text.find(terminator, cursor + 1)
    if end == -1:
        return len(text)
    return end + len(terminator)


def check_dns_subsystem() -> None:
    """The DNS resolver's invariants, and the ones a compile cannot see (ADR-0066…ADR-0075).

    Structural for the same reason the rest of this file is: most of these are properties of *text*
    rather than of a program. One digest written in two files, a key that has to stay case-sensitive, a
    unit file that has to keep naming `--once`, a shell script that has to keep preparing the second
    ecosystem without activating it — a Rust test cannot assert any of those without reading the same
    files, and reading them here means the invariant holds in a checkout where nothing has been built.

    The digest check is the one that earns its keep. `IMAGE_DIGEST` in `neko-runtime::dns::spec` and
    `digest` in `upstream/adguardhome.toml` are two copies of one decision, and two copies agree until
    one of them moves: the failure it prevents is a resolver pulled by one digest while the seed config
    in the same repository was written against the schema of another.
    """
    dns_domain = read("crates/neko-domain/src/dns.rs")
    dns_spec = read("crates/neko-runtime/src/dns/spec.rs")
    dns_presets = read("crates/neko-runtime/src/dns/presets.rs")
    dns_engine = read("crates/neko-runtime/src/dns/engine.rs")
    dns_module = read("crates/neko-runtime/src/dns/mod.rs")
    dns_endpoint = read("crates/neko-runtime/src/dns/endpoint.rs")
    dns_control = read("crates/neko-control/src/dns.rs")
    dns_cli = read("bins/nekotui/src/dns.rs")
    dns_bin_main = read("bins/nekotui/src/main.rs")
    system_dns = read("crates/neko-platform/src/system_dns.rs")
    dns_probe = read("crates/neko-platform/src/dns_probe.rs")
    dns_host_port = read("crates/neko-platform/src/dns_host_port.rs")
    tun_bypass = read("crates/neko-platform/src/tun_bypass.rs")
    net = read("crates/neko-platform/src/net.rs")
    zapret_exit = read("crates/neko-runtime/src/zapret/exit.rs")
    warp_account = read("crates/neko-runtime/src/warp/account.rs")
    warp_register = read("crates/neko-runtime/src/warp/register.rs")
    warp_redact = read("crates/neko-runtime/src/warp/redact.rs")
    # W-2 (handbook §18.2): the sidecar half of the subsystem, read for the same reason as the
    # account half — the invariants below are properties of text (a sweep on an error path, a table
    # that must stay empty, a member list three scripts have to agree on).
    warp_variants = read("crates/neko-runtime/src/warp/variants.rs")
    warp_spec = read("crates/neko-runtime/src/warp/spec.rs")
    warp_engine = read("crates/neko-runtime/src/warp/engine.rs")
    warp_probe = read("crates/neko-runtime/src/warp/probe.rs")
    warp_resolver = read("crates/neko-runtime/src/warp/resolver.rs")
    # W-3 (handbook §18.2): the control layer, the row's single writer, and the one line the
    # coordinator is allowed to carry. Read for the same reason as the W-2 set: every claim below is a
    # property of *text* — a boundary, an ordering, a table that must not be able to hold a secret.
    warp_control = read("crates/neko-control/src/warp.rs")
    _adr_0083 = ROOT / "docs/adr/ADR-0083-the-warp-variant-table-lists-the-engines-transports.md"
    _adr_0085 = (
        ROOT / "docs/adr/ADR-0085-the-strategys-name-is-a-display-name-and-its-slug-is-its-identity.md"
    )
    # The zapret2 export's asset walk. Iteration 27 found it returning only `spec.hostlists` for a
    # zapret2 spec, so every exported bundle named files it did not contain and zapret2 refused to
    # start (`nfqws.c`: `LoadAllHostLists()` -> `exit_clean(1)`). Asserted as text because the
    # regression is a *missing branch*, which a deleted test hides and a present one pins.
    zapret_assets = read("crates/neko-runtime/src/zapret/assets.rs")
    _z2_export_findings = ROOT / "docs/architecture/zapret2-export-assets-findings.md"
    warp_store = read("crates/neko-store/src/warp.rs")
    warp_migration = read("crates/neko-store/migrations/0012_warp_state.sql")
    coordinator = read("crates/neko-runtime/src/coordinator.rs")
    app_service = read("crates/neko-control/src/app.rs")
    warp_slice = read("crates/neko-control/tests/warp_slice.rs")
    archive_release = read("scripts/archive-release.py")
    verify_release = read("scripts/verify-release-bundle.py")
    install_sh = read("scripts/install.sh")
    install_ps1 = read("scripts/install.ps1")
    run_package = read("scripts/run-package.sh")
    run_package_ps1 = read("scripts/run-package.ps1")
    xtask_src = read("tools/xtask/src/main.rs")
    warp_sources = sorted((ROOT / "crates/neko-runtime/src/warp").glob("*.rs"))
    store_sources = sorted((ROOT / "crates/neko-store/src").glob("*.rs"))
    tui_input = read("crates/neko-tui/src/input.rs")
    tui_render = read("crates/neko-tui/src/render.rs")
    migrations = read("crates/neko-store/src/migrations.rs")
    dns_manifest = read("upstream/adguardhome.toml")
    install_zapret_sh = read("scripts/install-zapret.sh")
    install_zapret_ps1 = read("scripts/install-zapret.ps1")
    zapret_ctr_sh = read("scripts/zapret-ctr.sh")
    zapret_ctr_ps1 = read("scripts/zapret-ctr.ps1")
    justfile = read("justfile")

    # ── The pin, which is the one fact written twice on purpose ─────────────────────────────────
    spec_digest = re.search(r'IMAGE_DIGEST: &str\s*=\s*"([^"]+)"', dns_spec)
    manifest_digest = re.search(r'^digest\s*=\s*"([^"]+)"', dns_manifest, re.MULTILINE)
    digests = (spec_digest.group(1) if spec_digest else "", manifest_digest.group(1) if manifest_digest else "")
    require(
        "the resolver image digest is pinned in exactly one value",
        digests[0].startswith("sha256:") and len(digests[0]) == len("sha256:") + 64 and digests[0] == digests[1],
        f"spec.rs says {digests[0]!r}, upstream/adguardhome.toml says {digests[1]!r}",
    )

    # ── The filter catalog, and the manifest it is written against (ADR-0075) ───────────────────
    #
    # The lists are no longer a constant in the Rust source: they are a file, and the file is the
    # switch. So the properties that decide what the resolver blocks are properties of the *file*,
    # and they are checked by parsing it rather than by matching text — a swapped list would keep
    # every substring test in the repository passing.
    #
    # The manifest is read for the same reason. It is where the schema version and the registry
    # pattern are stated **once**, and a statement nothing reads is only a comment; this is what makes
    # it a contract. The Rust side embeds the same two files and joins them in
    # `the_generator_writes_every_key_the_manifest_names`; the checks below are that join seen from
    # outside the compiler.
    manifest = tomllib.loads(read("upstream/adguardhome.toml"))
    schema = manifest["config_schema"]
    source = manifest["filters_source"]

    # The generator writes its keys as literals — a document assembled from a lookup table is one
    # nobody can read — so the manifest's table and the output are joined here instead.
    generated = golden_config(dns_spec)
    require(
        "the golden config is readable out of spec.rs",
        bool(generated),
        "spec.rs has no `let expected` golden literal",
    )
    require(
        "the manifest's schema version is the one the generated config declares",
        f"schema_version: {schema['version']}" in generated,
        f"the manifest says {schema['version']} and the golden config does not declare it",
    )
    missing = [
        key
        for key in schema["top_level"]
        if not any(line.startswith(f"{key}:") for line in generated.splitlines())
    ]
    require(
        "every top-level key the manifest names is written by the generator",
        not missing,
        f"the generated config has no {missing}",
    )
    missing = [key for key in schema["filtering_keys"] if f"  {key}: " not in generated]
    require(
        "every filtering key the manifest names is written by the generator",
        not missing,
        f"the generated config has no {missing}",
    )
    missing = [key for key in schema["filter_entry"] if f"{key}: " not in generated]
    require(
        "every filters-entry key the manifest names is written by the generator",
        not missing,
        f"the generated config has no {missing}",
    )

    catalog_file = ROOT / "upstream" / "adguardhome-filters.toml"
    require(
        "the filter catalog is a file in the tree",
        catalog_file.is_file(),
        "upstream/adguardhome-filters.toml is missing",
    )
    catalog = tomllib.loads(catalog_file.read_text(encoding="utf-8")).get("filters", [])
    require(
        "the filter catalog declares at least one list",
        bool(catalog),
        "the catalog is empty",
    )
    # AdGuard Home keys a list's on-disk copy by id, and `idGenerator.fix` reassigns a duplicate or a
    # zero — which orphans the cache file. Both are the file's job to get right.
    catalog_ids = [entry.get("id") for entry in catalog]
    require(
        "every catalog entry has a unique, non-zero id",
        all(isinstance(i, int) and i > 0 for i in catalog_ids)
        and len(set(catalog_ids)) == len(catalog_ids),
        f"ids are {catalog_ids}",
    )
    # The catalog carries no URLs — that is the whole point of `[filters_source]` — so this checks
    # the *derived* one, which is the URL the resolver will actually fetch.
    insecure = [entry.get("name") for entry in catalog if not filter_url(entry, source).startswith("https://")]
    require(
        "every catalog entry resolves to an https url",
        not insecure,
        f"these do not: {insecure}",
    )
    # A refusal recorded without its reason is one the next person re-litigates.
    unreasoned = [
        entry.get("name", "?") for entry in catalog if not str(entry.get("why", "")).strip()
    ]
    require(
        "every catalog entry says why it is in the state it is in",
        not unreasoned,
        f"entries with no reason: {unreasoned}",
    )
    catalog_enabled = [entry for entry in catalog if entry.get("enabled")]
    require(
        "the catalog enables exactly the two security lists",
        [entry.get("id") for entry in catalog_enabled] == [11, 30],
        f"enabled ids are {[entry.get('id') for entry in catalog_enabled]}",
    )
    # The line ADR-0074 draws, now carried by the file rather than by a constant: what is enabled must
    # be a `purpose:security` list. The registry's own tag is *necessary and not sufficient* — it also
    # tags lists that would fight this subsystem (52) or refuse whole TLDs (56) — so the tag is the
    # floor and the named set above is the decision.
    require(
        "every enabled list is a purpose:security list",
        all(entry.get("purpose") == "security" for entry in catalog_enabled),
        f"enabled purposes are {[entry.get('purpose') for entry in catalog_enabled]}",
    )
    # The two lists AdGuard Home gives a resolver nobody configured — one an ad filter, one the AdAway
    # ad list — are *in the file*, disabled. The refusal is a statement rather than an omission, and
    # AdGuard Home's own documentation says a removed entry "will reset it to the default value".
    disabled_ids = {entry.get("id") for entry in catalog if not entry.get("enabled")}
    for ad_id, ad in ((1, "AdGuard DNS filter"), (2, "AdAway Default Blocklist")):
        require(
            f"the ad list {ad} is named in the catalog as a refusal",
            ad_id in disabled_ids,
            f"id {ad_id} ({ad}) is not a disabled entry in the catalog",
        )

    # ── The four decisions, each as the property that would be lost first ───────────────────────
    #
    # Two of these read a *test name* rather than the code it exercises, deliberately. The DNS module
    # documents `0.0.0.0` and `NET_ADMIN` in order to say it refuses both, so a substring test for the
    # words would fail on a correct file and a substring test for their absence would pass on one that
    # merely stopped mentioning them. What must not disappear is the assertion, and the assertion is
    # named.
    disable = re.search(r"pub async fn disable<E: DnsEffects>.*?\n}\n", dns_control, re.DOTALL)
    disable_body = disable.group(0) if disable else ""
    checks = [
        (
            "the resolver publishes every port on a specific address and none on a wildcard",
            "PortPublish::on_host" in dns_spec
            and "PortPublish::loopback" in dns_spec
            and "ensure_not_an_open_resolver" in dns_spec
            and "spec::ensure_not_an_open_resolver(&spec)?" in dns_engine
            and "the_resolver_publishes_no_port_on_a_wildcard_address" in dns_spec
            and "a_spec_that_exposes_the_resolver_is_refused_by_name" in dns_spec,
        ),
        (
            "the filter catalog is the switch, and the Rust source reads it rather than restating it",
            # ADR-0075. The scope of the filtering — which is what decides whether a name is refused —
            # is a property of the catalog file, checked by parsing it above. What is left to check
            # here is the *join*: that the source derives the lists from the file, and that no second
            # copy of the decision has crept back into Rust. A constant table would give the enabled
            # set two homes, which is the failure this replaced.
            "pub struct FilterList" in dns_spec
            and "#[serde(deny_unknown_fields)]" in dns_spec
            and 'include_str!("../../../../upstream/adguardhome-filters.toml")' in dns_spec
            and "pub fn filter_catalog()" in dns_spec
            and "for list in filter_catalog()" in dns_spec
            and "SECURITY_FILTERS" not in dns_spec
            # The manifest is embedded too, because the two facts read from it are the ones a stale
            # copy would be worst for: the schema version AdGuard Home *acts* on, and the registry the
            # lists come from. Both are read, never restated.
            and 'include_str!("../../../../upstream/adguardhome.toml")' in dns_spec
            and "pub fn schema_version()" in dns_spec
            and '"schema_version: {}", schema_version()' in dns_spec
            and "fn url_for(&self, id: u32)" in dns_spec
            and "list.url()" in dns_spec
            # And the rest of the filtering block is unchanged: on by default, switched by one
            # variable, the query log in memory, and no parental-control, safe-browsing or
            # blocked-services feature written into the generated config.
            and "protection_enabled" in dns_spec
            and "NEKOTUI_DNS_FILTERING" in dns_spec
            and "filtering_from_env" in dns_spec
            and "file_enabled: false" in dns_spec
            and "parental_enabled" not in dns_spec
            and "safebrowsing_enabled" not in dns_spec
            and "safe_search" not in dns_spec
            and "blocked_services" not in dns_spec
            and "not a way to defeat DPI" in dns_module,
        ),
        (
            "the resolver's container is its own, with no AUX slot and no capability",
            'pub const CONTAINER_NAME: &str = "nekotui-dns"' in dns_spec
            and "RestartPolicy::UnlessStopped" in dns_spec
            and "the_container_grants_no_capability_and_inherits_no_resolver" in dns_spec
            and "crate::ports" not in dns_spec,
        ),
        (
            "the resolver's egress rides the existing per-interface bypass, not a per-container rule",
            "nekotui.dns" not in tun_bypass
            and "nekotui.zapret.exit" not in tun_bypass
            and "CONTAINER_ROUTER_PREFIXES" in net
            and "is_container_router(&interface.name)" in net,
        ),
        (
            "the exit's own resolver is an address, so it never asks the system resolver",
            "an_exits_resolver_is_an_address_so_it_never_needs_the_system_resolver" in zapret_exit,
        ),
        (
            "restoring the system resolver happens before the engine is stopped",
            # Not "the first `engine_stop` follows the restore": `disable` has an early return for a
            # journal that holds no snapshot, and that branch stops the engine without restoring
            # anything — correctly, because there is nothing to restore and inventing one would write a
            # resolver configuration this module never observed. The property is about the path that
            # *does* restore, so it is read from the restore onwards.
            "restore_system" in disable_body
            and "engine_stop" in disable_body[disable_body.find("restore_system") :],
        ),
        (
            "a journal with no snapshot is stopped, not restored from a snapshot that is not there",
            "disabling_without_snapshot" in disable_body
            and disable_body.find("disabling_without_snapshot")
            < disable_body.find("restore_system"),
        ),
        (
            "the guard's one pass is what the boot units run, and its failure has an exit status",
            "--once" in dns_cli
            and "guard_is_failure" in dns_cli
            and "dns guard --once" in read("packaging/linux/systemd/nekotui-dns-guard.service.in")
            and "<string>--once</string>" in read("packaging/macos/launchd/app.nekotui.dns-guard.plist.in")
            and "dns guard --once" in read("packaging/windows/README.md"),
        ),
        (
            "the DNS journal schema step is numbered and registered",
            "MIGRATION_10" in migrations
            and (ROOT / "crates/neko-store/migrations/0010_dns_journal.sql").exists(),
        ),
        (
            "the zapret engine-family step is numbered, registered and current",
            "MIGRATION_11" in migrations
            and "MIGRATION_12" in migrations
            # The step is registered; whether the *current* version agrees with the registered steps
            # is a moving question, and `schema_step_is_current` answers it by parsing rather than by
            # restating a number here — see that function for why the literal this replaced was both
            # brittle and weaker.
            and schema_step_is_current(migrations)
            and (ROOT / "crates/neko-store/migrations/0011_zapret_engine_family.sql").exists()
            and "engine_family" in migrations,
        ),
        (
            "the zapret2 IR v2 types and their validator exist in the domain",
            "pub enum EngineFamily" in read("crates/neko-domain/src/zapret.rs")
            and "pub struct Nfqws2Program" in read("crates/neko-domain/src/zapret.rs")
            and "pub fn validate" in read("crates/neko-domain/src/zapret.rs"),
        ),
        (
            "the nfqws2 compiler checks every Lua name against the embedded index",
            "ZapretLuaUnknownFunction"
            in read("crates/neko-runtime/src/zapret/compile_nfqws2.rs")
            and "lua_compat=" in read("packaging/zapret-pack/lua-index.txt")
            and (ROOT / "packaging/zapret-pack/lua-index.txt").exists(),
        ),
        # ADR-0076: the engine and the Lua it loads are pinned together, and the image carries both.
        # The three assertions are separate because they fail for different reasons: the manifest is
        # the pin, the Dockerfile is the delivery, and the entrypoint is the choice. A commit that
        # drops any one of them produces an image that either cannot run a z2 exit or runs the wrong
        # engine, and none of the other two would notice.
        (
            "zapret2's engine and its Lua modules are pinned together by content (ADR-0076)",
            (ROOT / "upstream/zapret2.toml").exists()
            and "lua_compat" in read("upstream/zapret2.toml")
            and read("upstream/zapret2.toml").count("sha256 = ") >= 2
            # Six modules, each declared explicitly: an upstream module added without a pin update
            # must be a fetch failure, not a silently un-pinned file entering the image.
            and read("upstream/zapret2.toml").count("{ from = \"/lua/zapret-") == 12
            and (ROOT / "docs/adr/ADR-0076-one-exit-image-carries-both-engines.md").exists(),
        ),
        (
            "the exit image carries the zapret2 engine at the path the compiler names (ADR-0076)",
            # The path is not a preference: `neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR`
            # spells `/opt/zapret2/lua`, and every compiled argv emits absolute `--lua-init` paths
            # under it. An image that put the modules elsewhere would start and desynchronise
            # nothing, silently.
            "COPY zapret2/nfqws2 /opt/zapret2/nfqws2" in read("packaging/zapret-ctr/Dockerfile")
            and "COPY zapret2/lua /opt/zapret2/lua" in read("packaging/zapret-ctr/Dockerfile")
            and '"/opt/zapret2/lua"' in read("crates/neko-runtime/src/zapret/lua_index.rs"),
        ),
        (
            "the entrypoint picks the engine from the bundle and refuses an unknown name (ADR-0076)",
            "mount_dir/engine" in read("packaging/zapret-ctr/entrypoint.sh")
            and "nfqws2)" in read("packaging/zapret-ctr/entrypoint.sh")
            # A catch-all branch that falls back to `nfqws` would turn a corrupt bundle into a
            # running exit executing the wrong engine, which no other layer can detect.
            and "unknown engine" in read("packaging/zapret-ctr/entrypoint.sh")
            # And the choice is tested, with a fake-engine harness that must be able to fail.
            and (ROOT / "scripts/test-zapret-entrypoint.sh").exists(),
        ),
        (
            "both build scripts fetch the second engine family and key the cache on its Lua",
            "zapret-engine --family 2"
            in read("scripts/zapret-ctr.sh")
            and "zapret-engine --family 2" in read("scripts/zapret-ctr.ps1")
            # The Lua digest in the image stamp is what stops a Lua change reusing a cached image
            # whose Lua no longer matches the index the product was compiled against.
            and "digest_of_lua_dir" in read("scripts/zapret-ctr.sh")
            and "Get-DirectoryDigest" in read("scripts/zapret-ctr.ps1")
            # …and the banner is checked where it can actually be run: inside the Linux image.
            and "lua_compat_ver" in read("scripts/zapret-ctr.sh"),
        ),
        # The carrier's self-recovery (macOS, Colima). Two things are asserted rather than trusted:
        # that every command which used to die on a silent daemon asks for the recovery first, and
        # that the recovery only ever fires after its three-condition diagnosis — which is what
        # `scripts/test-colima-recovery.sh` drives against fakes, negative controls included. A
        # recovery that fired on a healthy carrier would be this script restarting a machine it was
        # asked only to measure; one without a bound would hang on the very fault it exists to fix,
        # because a port forwarder whose VM is dead accepts the connection and then waits.
        (
            "the macOS carrier recovers a dead VM, and only after its three-condition diagnosis",
            "ensure_daemon" in zapret_ctr_sh
            # doctor, repair, build and status — the four that would otherwise report a corpse as
            # an unstarted daemon.
            and zapret_ctr_sh.count("ensure_daemon") >= 5
            and "limactl stop -f" in zapret_ctr_sh
            and "limactl shell" in zapret_ctr_sh
            and (ROOT / "scripts/test-colima-recovery.sh").exists()
            and "smoke-carrier" in justfile,
        ),
        # The validator is only worth having if it matches the engine. These two tokens are the
        # measured divergence: `nfqws2` exits 1 with `invalid packet range value` for both, so a
        # validator accepting them would write a bundle that starts and then dies.
        (
            "the range validator refuses what the pinned engine refuses (ADR-0076)",
            '"d1-d"' in read("crates/neko-domain/src/zapret.rs")
            and "invalid packet range" in read("crates/neko-domain/src/zapret.rs"),
        ),
        # ADR-0081 / handbook §5 Z2-3. The pack is a build artifact, so these assertions are about the
        # *chain* that produces it: the parser and the gates exist in the importer, the build tool is
        # wired into the `just` surface, the source (including its licence text) is pinned, and the
        # committed artifacts are the ones that pin describes. Each fails for its own reason.
        (
            "the strategy pack is a reproducible artifact with a build and a check (ADR-0081)",
            (ROOT / "crates/neko-import/src/zapret/z2preset.rs").exists()
            and (ROOT / "crates/neko-import/src/zapret/pack.rs").exists()
            and (ROOT / "tools/xtask/src/zapret_pack.rs").exists()
            and "Command::ZapretPack" in read("tools/xtask/src/main.rs")
            # The two recipes §17.1 names, and the check must not be the build: one writes the
            # artifact, the other is the statement CI can run that the artifact matches its inputs.
            and "zapret-pack-build" in read("justfile")
            and "zapret-pack-check" in read("justfile")
            and (ROOT / "packaging/zapret-pack/curated.toml").exists()
            and (ROOT / "packaging/zapret-pack/pack-v1.jsonl.deflate").exists(),
        ),
        (
            "the pack's source is pinned and the licence text it claims is the one committed",
            # §10.6 requires the builder to refuse when the pinned upstream has no licence file. This
            # upstream has none, so the refusal is enforced against our own copy: the manifest names
            # the file and its digest, and the digest is recomputed here rather than trusted.
            (ROOT / "upstream/zapret2-youtube-discord.toml").exists()
            and (ROOT / "LICENSES/flowseal-zapret-discord-youtube.txt").exists()
            and _license_digest_matches(
                "upstream/zapret2-youtube-discord.toml",
                "LICENSES/flowseal-zapret-discord-youtube.txt",
            ),
        ),
        (
            "the committed pack decodes and matches the allowlist and the Lua pin",
            _pack_matches_allowlist(),
        ),
        (
            "the golden IR covers exactly the strategies the pack ships (Z2-4's input)",
            _golden_ir_matches_allowlist(),
        ),
        (
            "the pack records where its bytes came from, and the vendoring pivot is written down",
            # The pack's `[source]` is the provenance every packed strategy carries, so it has to name
            # the repository and the revision the fixtures were copied from — and the ADR that chose
            # that source rather than ZapretGUI has to be there for the reader who asks why.
            read("packaging/zapret-pack/curated.toml").count("[[strategy]]") >= 18
            and "7d5aec1bc7a8693dd20628f36ed40fb3d6897fc5"
            in read("packaging/zapret-pack/curated.toml")
            and "7d5aec1bc7a8693dd20628f36ed40fb3d6897fc5"
            in read("upstream/zapret2-youtube-discord.toml")
            and (ROOT / "fixtures/zapret2/README.md").exists()
            and (ROOT / "packaging/zapret-pack/README.md").exists(),
        ),
        (
            "the resolver's vocabulary and its own snapshot exist where the decision says",
            "pub enum DnsState" in dns_domain
            and "pub struct DnsSnapshot" in dns_domain
            and "pub struct DnsIncident" in dns_domain,
        ),
        # ADR-0078 / handbook §18.2. Six assertions, each failing for its own reason: the pin, the
        # account file's shape, the redaction rule, the registration's refusal to run without consent,
        # and the boundary rule that keeps the store and the control layer away from the secrets.
        (
            "the WARP engine is pinned twice on every staged platform (ADR-0078)",
            (ROOT / "upstream/usque.toml").exists()
            and read("upstream/usque.toml").count("member_sha256 = ") == 5
            and read("upstream/usque.toml").count("sha256 = ") >= 5,
        ),
        (
            "the account file is the engine's own wire format, secrets wrapped and Debug written by hand",
            "impl std::fmt::Debug for WarpAccount" in warp_account
            and "REDACTED_ACCOUNT_FIELD" in warp_account
            and "0o600" in warp_account
            # The two secrets, and the two names upstream spells for the device identity. A field this
            # product invented would be a field the engine's Go decoder has to survive.
            and "private_key" in warp_account
            and "access_token" in warp_account
            and "endpoint_h2_v4" in warp_account
            and "license:" not in warp_account,
        ),
        (
            "every WARP secret passes one redaction rule",
            "pub fn redact(" in warp_redact
            # All three places the rule has to reach, spelled as what they are rather than as a
            # comment: the failure bodies, the sidecar log and the account's own formatting.
            and "describe_failure" in warp_register
            and "redact::redact" in warp_register,
        ),
        (
            "registration cannot start without an explicit acceptance of Cloudflare's terms",
            # The refusal has to come **before** the client is even built, so no request can leave.
            "if !options.accept_tos" in warp_register
            and "ErrorCode::WarpTosRequired" in warp_register,
        ),
        (
            "the WARP runtime never reaches into the store or the control layer",
            # Handbook rule §22.14. `neko-store` has no mention of a WARP secret at all, and the
            # runtime must not be able to import the store to put one there.
            "private_key" not in read("crates/neko-store/src/zapret.rs")
            and "access_token" not in read("crates/neko-store/src/zapret.rs")
            and "neko_store" not in warp_account
            and "neko_store" not in warp_register
            and "neko_control" not in warp_account
            and "neko_control" not in warp_register,
        ),
        (
            "the SEC1 key encoding is the one Go's decoder accepts",
            # Measured: `p256::SecretKey::to_sec1_der` omits the `[0]` curve element and
            # `x509.ParseECPrivateKey` rejects the result with "unknown elliptic curve". The assertion
            # is on the encoder's own call, not on the golden vector — the vector necessarily contains
            # the same bytes, so a check on the file's text would pass with the element removed from
            # the code that writes it.
            "sec1_der_p256" in warp_register
            and "der_tlv(0xa0, &der_tlv(0x06, &P256_OID))" in warp_register
            and "sec1_matches_go_byte_for_byte" in warp_register,
        ),
        # W-2 / handbook §18.2. Four groups, each failing for its own reason: the archive member
        # three scripts must agree on, the boundary rule over *every* file of the subsystem, the
        # sidecar's own lifecycle assertions, and the ADRs this handbook's steps introduced.
        (
            "the WARP engine ships in the release archive, from the fetch to the installer",
            # Rule §22.20 and handbook §20.1. One member, five places: `xtask package` stages it,
            # the archivist and the bundle verifier require it, the installers copy and chmod it, and
            # `run-package` refuses a bundle without it. A change that drops any one of them produces
            # an install where `warp up` answers `WarpEngineUnavailable` while the archive still looks
            # complete to the other four.
            "let usque = fetch_usque(Some(target)).await?" in xtask_src
            and '"usque.exe"' in xtask_src
            and '"bin/usque"' in archive_release
            and '"bin/usque"' in verify_release
            and "bin/usque" in install_sh
            and 'bin\\usque.exe' in install_ps1
            and "NEKOTUI_USQUE" in install_sh
            and "NEKOTUI_USQUE" in install_ps1
            and "bin/usque" in run_package
            and 'bin\\usque.exe' in run_package_ps1
            and "NEKOTUI_USQUE" in run_package
            and "NEKOTUI_USQUE" in run_package_ps1,
        ),
        (
            "no file in the WARP runtime reaches for the store or the control layer (rule §22.14)",
            # The rule names the directory, not two files of it: a new module under `warp/` that
            # imported the store to remember a secret would be the exact breach the rule exists to
            # prevent, and the two-file version of this check would not notice. Both globs are
            # required to be non-empty so a renamed directory fails instead of passing vacuously.
            len(warp_sources) >= 9
            and all(
                "neko_store" not in p.read_text(encoding="utf-8")
                and "neko_control" not in p.read_text(encoding="utf-8")
                for p in warp_sources
            )
            # …and the other direction: the store must not name a WARP secret at all, in any file.
            # The test modules are excluded because naming a column in order to assert its *absence*
            # is this rule being enforced, not broken — `migrations.rs` lists `private_key` in
            # exactly that way. Every `#[cfg(test)]` module in the store is the last item in its
            # file, so the cut is exact rather than approximate.
            and len(store_sources) >= 8
            and all(
                "private_key" not in _without_tests(p.read_text(encoding="utf-8"))
                and "access_token" not in _without_tests(p.read_text(encoding="utf-8"))
                for p in store_sources
            ),
        ),
        (
            "the sidecar sweeps its files, refuses a recycled pid and resists an invented variant",
            # The three claims handbook §5 W-2 makes that a compile cannot see: the secret is
            # removed on the error path (`an_engine_that_exits_during_startup_leaves_nothing_behind`),
            # a pid whose identity does not match is left alone, and a corrupt account refuses with an
            # explanation rather than picking a first entry. Each test name is asserted because a
            # deleted test is otherwise indistinguishable from a passing one.
            "an_engine_that_exits_during_startup_leaves_nothing_behind" in warp_engine
            and "a_pid_file_whose_identity_does_not_match_is_left_alone" in warp_engine
            and "an_orphan_with_our_own_identity_is_terminated" in warp_engine
            and "a_fake_engine_that_binds_the_port_reaches_ready" in warp_engine
            # ADR-0083: the table lists the engine's two transports, and it is no longer gated on a
            # compile-time `warp=on` measurement; the probe (§22.18) is what keeps a bound-but-silent
            # sidecar from being called `Up`. The refusal test moved from an empty table to an account
            # that cannot supply an endpoint.
            and "the_table_lists_the_engines_two_transports_in_default_order" in warp_variants
            and "an_account_with_no_usable_endpoint_is_an_explained_refusal_not_a_silent_default"
            in warp_variants
            and "rendering_is_pure" in warp_spec
            and "the_config_carries_exactly_the_ten_fields_usque_reads" in warp_spec
            # Readiness is not `Up` (rule §22.18): the engine answers "bound", the probe answers
            # "tunnelled", and the module docs must keep the two apart.
            and "readiness is not up" in warp_engine.lower()
            and "only_on_and_plus_are_a_tunnel" in warp_probe
            and "a_body_without_a_warp_line_is_an_error_and_not_off" in warp_probe
            # The search order stops where ADR-0015 decision 7 says it stops: no `PATH` in release.
            and "ENV_OVERRIDE" in warp_resolver
            and "release_mode_never_reads_the_environment" in warp_resolver,
        ),
        (
            "ADR-0076 through ADR-0079 exist and carry a status (handbook §18.2)",
            # A decision that exists only in a report is a decision nothing links to, and an ADR
            # without a status cannot be cited as accepted by the step that introduced it.
            all(
                (path.exists())
                and (
                    "Status: Accepted" in path.read_text(encoding="utf-8")
                    or "**Status:** Accepted" in path.read_text(encoding="utf-8")
                )
                for path in (
                    ROOT / "docs/adr/ADR-0076-one-exit-image-carries-both-engines.md",
                    ROOT
                    / "docs/adr/ADR-0077-the-zapret2-strategy-is-an-additive-ir-v2-gated-by-the-pinned-lua-index.md",
                    ROOT / "docs/adr/ADR-0078-warp-account-is-ten-measured-fields.md",
                    ROOT / "docs/adr/ADR-0079-warp-variant-is-a-transport-not-a-host.md",
                )
            ),
        ),
        (
            "ADR-0080 exists and carries a status (handbook §18.2, §5 W-3)",
            # The handbook reserved ADR-0078 and ADR-0079 for W-3's decisions, and both numbers were
            # already taken by W-1 and W-2. The decisions themselves are real and have to live
            # somewhere citable, so they are ADR-0080 — and this check is what stops the next step from
            # inventing a fifth place to record them.
            (ROOT / "docs/adr/ADR-0080-warp-is-a-loopback-socks-row-and-a-sidecar-the-control-layer-owns.md").exists()
            and (
                "Status: Accepted"
                in (ROOT / "docs/adr/ADR-0080-warp-is-a-loopback-socks-row-and-a-sidecar-the-control-layer-owns.md").read_text(encoding="utf-8")
                or "**Status:** Accepted"
                in (ROOT / "docs/adr/ADR-0080-warp-is-a-loopback-socks-row-and-a-sidecar-the-control-layer-owns.md").read_text(encoding="utf-8")
            ),
        ),
        (
            "ADR-0083 exists and carries a status (handbook §5 W-4, ADR-0079's model)",
            # The empty table was a bootstrap rule whose cost was disabling WARP everywhere; the
            # decision to list the transports is a real architectural change and must be citable.
            _adr_0083.exists()
            and (
                "Status: Accepted" in _adr_0083.read_text(encoding="utf-8")
                or "**Status:** Accepted" in _adr_0083.read_text(encoding="utf-8")
            ),
        ),
        (
            "ADR-0085 exists and the display name is derived in exactly one place (§8.1 rule 2)",
            # ADR-0081 decision 1 made the spec's `name` *be* the slug, and the strategy list then
            # read `2 flowseal-z2-general-alt11` — the engine spelled twice, because §8.1 rule 2
            # already gives it its own column. ADR-0085 splits the display name from the slug that
            # `pack install` reconciles against, so the decision has to be citable and the split has
            # to hold: one function builds the name, and the pack record reads it back out of the
            # spec rather than repeating the upstream name it happens to also hold.
            _adr_0085.exists()
            and (
                "Status: Accepted" in _adr_0085.read_text(encoding="utf-8")
                or "**Status:** Accepted" in _adr_0085.read_text(encoding="utf-8")
            )
            and "pub fn display_name" in read("crates/neko-import/src/zapret/z2preset.rs")
            and "name: source.display_name()" in read("crates/neko-import/src/zapret/z2preset.rs")
            and "name: spec.name.clone()" in read("crates/neko-import/src/zapret/pack.rs"),
        ),
        (
            "WARP is reachable from the shell and the keys (handbook §5 W-4, §13.5)",
            # The surface the handbook names: a `nekotui warp` subcommand, the API routes, the
            # lowercase `w` group key, and the `Event` that repaints it. Asserted as text because a
            # route that exists only in the client is a `404` that reads like a missing feature rather
            # than a bug. Profile routes remain for CLI/service workflows; the TUI no longer exposes
            # the obsolete second profile catalogue (`ADR-0116`).
            (ROOT / "bins/nekotui/src/warp.rs").exists()
            and "WARP_STATUS_PATH" in read("crates/neko-api/src/wire.rs")
            and "WARP_TOGGLE_PATH" in read("crates/neko-api/src/server.rs")
            and "pub async fn warp_toggle" in read("crates/neko-api/src/client.rs")
            and "WARP_PROFILES_PATH" in read("crates/neko-api/src/wire.rs")
            and "WARP_PROFILE_USE_PATH" in read("crates/neko-api/src/wire.rs")
            and "pub async fn warp_profile_use" in read("crates/neko-api/src/client.rs")
            and "pub async fn warp_profile_add_generated"
            in read("crates/neko-control/src/app.rs")
            and "KeyCode::Char('w') => Some(Action::WarpGroup)" in read("crates/neko-tui/src/input.rs")
            and "Action::WarpWindow" not in read("crates/neko-tui/src/input.rs")
            and "Event::WarpStateChanged { snapshot }" in read("crates/neko-tui/src/app.rs")
            and "EMBEDDED_PACK" in read("crates/neko-control/src/zapret.rs"),
        ),
        (
            "the WARP group is revealed by `w` and the two ADRs say so (ADR-0104, ADR-0100)",
            # `w` changed meaning in iteration 36, and the change is the kind that goes wrong silently:
            # the key keeps working, it just does something else, and the ADR that described the old
            # meaning goes on reading as current. So three things are asserted together — the new ADR
            # exists and is Accepted, the old one carries a pointer to it at the decision that was
            # amended, and the registry row names the group rather than the channel. `ADR-0100`
            # decision 1 said "present unconditionally", which is the sentence the amendment corrects;
            # asserting the pointer rather than the sentence is what keeps the record honest without
            # freezing its wording.
            (ROOT / "docs/adr/ADR-0104-the-warp-group-is-revealed-by-w-and-the-emergency-channel-moves-to-enter.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0104-the-warp-group-is-revealed-by-w-and-the-emergency-channel-moves-to-enter.md")
            and "Amended by `ADR-0104`"
            in read("docs/adr/ADR-0100-the-warp-catalogue-is-a-virtual-group-over-warp-profiles.md")
            and "Discharged by `ADR-0104`"
            in read("docs/adr/ADR-0100-the-warp-catalogue-is-a-virtual-group-over-warp-profiles.md")
            and "Action::WarpGroup" in read("crates/neko-tui/src/action.rs")
            # Repointed by `ADR-0112` (iteration 38): the key still exists and still shows or hides the
            # group, but what it writes is one `bool` the walk filters on — `warp_group_shown`, the
            # derived presence and `GroupRef::Warp` are all gone. The assertion is kept rather than
            # dropped because "the registry row names the group rather than the channel" is still the
            # fact this check exists for, and a `w` that had quietly become the channel's switch again
            # would still satisfy the clause above.
            and "warp_hidden" in read("crates/neko-tui/src/state.rs")
            and "fn set_warp_hidden" in read("crates/neko-tui/src/state.rs"),
        ),
        (
            "the setup recipe installs both zapret engines, not only the flowseal-1 corpus",
            # The gap this pins: `zapret-ctr-setup` imported the `.bat` corpus and nothing else, so a
            # fresh install showed 22 `nfqws` strategies and zero `nfqws2` ones — the zapret2 pack had
            # its own command that no recipe called. Both halves are asserted, in the script and in
            # the recipe that composes them, because either one alone is a pipeline that still ships
            # one engine: the script command with no caller, or a caller naming a command that does
            # not exist.
            "pack-install" in read("scripts/zapret-ctr.sh")
            and "pack install" in read("scripts/zapret-ctr.sh")
            and "pack-install" in read("scripts/zapret-ctr.ps1")
            # The PowerShell mirror passes the subcommand as an argument vector rather than as one
            # string, so the two halves are checked as the text each script actually contains.
            and "@('zapret', 'pack', 'install')" in read("scripts/zapret-ctr.ps1")
            and "zapret-ctr-pack-install" in read("justfile")
            # The recipe itself: `import` and `pack-install` are two statements of one recipe, which
            # is what makes one command produce both engines.
            and read("justfile").index("{{ctr}} import") < read("justfile").index("{{ctr}} pack-install")
            # …and the vendored pack README no longer claims the setup recipe skips the pack. The
            # sentence was true before this iteration and would be the first thing a reader trusts.
            and "does **not** install the pack" not in read("packaging/zapret-pack/README.md"),
        ),
        (
            "the WARP subsystem is behind a `warp` feature that is on by default (ADR-0105)",
            # `ADR-0105` flips the default `ADR-0084` set, and it does so by discharging that ADR's
            # own removal criterion 1: the WireGuard-through-Xray transport now passes on the measured
            # network (`docs/architecture/warp-w0-findings.md` §12), so the channel has a job again
            # and hiding it from every build stopped being the honest representation of what is known.
            #
            # Asserted as four facts that have to hold together. Every crate that carries the
            # subsystem declares the feature **and** turns it on in `default`, because that is what
            # makes "on" a property of the build rather than of the invocation: the product reaches
            # WARP from `cargo run`, `just dev` and `just package` alike, with no recipe carrying a
            # flag. The **turn-it-off instruction** has to be in the manifest itself, because the
            # switch is meant to be a one-line edit by whoever decides to flip it back, and an
            # instruction that lives only in an ADR is an instruction nobody finds — note that the
            # quoted `default = []` is text in a comment, so a manifest whose real default was
            # reverted would still contain it, which is why the first clause is asserted separately
            # rather than inferred from this one. The forwarding chain has to reach every crate,
            # because a feature that enables nothing is indistinguishable from one that was never
            # declared. And the module declarations stay gated, because that is what makes the switch
            # a real off rather than a cosmetic one.
            all(
                'default = ["warp"]' in read(manifest)
                and "warp = [" in read(manifest)
                and "To turn it off" in read(manifest)
                and "replace this line with `default = []`" in read(manifest)
                for manifest in (
                    "crates/neko-domain/Cargo.toml",
                    "crates/neko-store/Cargo.toml",
                    "crates/neko-runtime/Cargo.toml",
                    "crates/neko-control/Cargo.toml",
                    "crates/neko-api/Cargo.toml",
                    "crates/neko-tui/Cargo.toml",
                    "bins/nekotui/Cargo.toml",
                    "bins/nekotuid/Cargo.toml",
                )
            )
            and "neko-domain/warp" in read("crates/neko-control/Cargo.toml")
            and "neko-store/warp" in read("crates/neko-control/Cargo.toml")
            and "neko-runtime/warp" in read("crates/neko-control/Cargo.toml")
            and "neko-control/warp" in read("crates/neko-api/Cargo.toml")
            and "neko-control/warp" in read("crates/neko-tui/Cargo.toml")
            and "neko-api/warp" in read("bins/nekotui/Cargo.toml")
            and "neko-tui/warp" in read("bins/nekotui/Cargo.toml")
            # The daemon has no `w` key to enable, so it forwards five crates and not six — the
            # asymmetry is the point of a per-crate flag, and asserting the absence keeps a later
            # "make them match" edit from pulling the TUI into the daemon.
            and "neko-api/warp" in read("bins/nekotuid/Cargo.toml")
            and "neko-tui/warp" not in read("bins/nekotuid/Cargo.toml")
            and all(
                '#[cfg(feature = "warp")]\npub mod warp;' in read(lib)
                for lib in (
                    "crates/neko-domain/src/lib.rs",
                    "crates/neko-runtime/src/lib.rs",
                    "crates/neko-control/src/lib.rs",
                )
            )
            and '#[cfg(feature = "warp")]\nmod warp;' in read("crates/neko-store/src/lib.rs")
            # The plumbing the unconditional code is written against stays unconditional, and this
            # is the half that is easy to get wrong: `ports::warp_port` reserves the slot above the
            # AUX block, so gating it would make the *size of a port block* depend on a build feature
            # — an AUX pool that shifts between two builds of the same product. The same argument
            # keeps migration `0012` unconditional (asserted above, by its registration).
            and '#[cfg(feature = "warp")]' not in read("crates/neko-domain/src/ports.rs")
            and "pub const fn warp_port(" in read("crates/neko-domain/src/ports.rs"),
        ),
        (
            "a zapret2 strategy's blobs and per-profile filters reach the exported bundle",
            # The invariant that iteration 27's z2 export violated: every file name in the emitted
            # argv must be materialised beside it, because zapret2 treats a missing hostlist as
            # fatal. Three things must hold together — the zapret2 branch exists, the unit test that
            # pins it exists, and the measurement is written down rather than living only in a
            # chat. A z2 spec reaching this function through the z1 fields alone returns four files
            # out of fifty-three and the export still reports success.
            "spec.nfqws2.as_ref()" in zapret_assets
            and "Nfqws2BlobSource::Asset { asset }" in zapret_assets
            and "collect_filter_assets" in zapret_assets
            and "a_zapret2_strategy_contributes_its_blobs_and_its_per_profile_filters"
            in zapret_assets
            and _z2_export_findings.exists()
            and "19 of 19" in _z2_export_findings.read_text(encoding="utf-8"),
        ),
        (
            "`forget` republishes before it reads the snapshot it invalidated",
            # §8.3: the account *file* decides `registered`. A service that deletes the file and
            # then reads the actor's previously published snapshot shows the user `registered: true`
            # for a machine that has just lost its account. The seam is `refresh`, and the test's
            # fake recomposes from the file the way the actor does.
            "fn refresh(&self) -> BoxFuture" in warp_control
            and "self.engine.refresh().await?" in warp_control
            and "forget_publishes_the_deletion_before_reading_its_own_snapshot" in warp_slice,
        ),
        (
            "the WARP state row can hold no secret, and its migration is registered (rule §22.11)",
            # Asserted against the SQL rather than against the code that writes it: a later migration
            # that added a `token` column would otherwise ship into every backup silently.
            "CREATE TABLE IF NOT EXISTS warp_state" in warp_migration
            and "CHECK(id = 1)" in warp_migration
            and "MIGRATION_12" in migrations
            and schema_step_is_current(migrations)
            and all(
                secret not in warp_migration.lower()
                for secret in ("access_token", "private_key", "license", "password")
            )
            and "upgrading_a_v11_database_creates_the_warp_state_row_without_a_secret" in migrations,
        ),
        (
            "the WARP row is written in one place and brought back to its contract",
            # §11.3: the user may delete the row, and an edit to its port has to be undone. Both are
            # the same operation only if there is exactly one writer of the contract — hence this
            # check on `neko_store`, and the absence of any catalog write in the control layer.
            #
            # **Repointed by `ADR-0112` (iteration 38).** The operation is per **profile** now, so the
            # writer is `ensure_row_for` and the contract is checked against the profile's name and its
            # derived port. `WARP_ROW_NAME` is gone with the one-row ceiling: a row is named after the
            # profile it publishes. The property is the same one, and it is the one §11.3 needs — one
            # writer, and idempotent, so "heal a row the user deleted" and "create the row the first
            # time" cannot drift apart.
            #
            # **Repointed again by `ADR-0113` (iteration 38, third round).** The contract now travels
            # as one `WarpRowRequest` instead of six positional arguments, and the row it writes is a
            # `Wgx`/`Mu` node rather than a SOCKS row. The property is unchanged and so is the reason:
            # one writer, one expression of the contract.
            "fn ensure_row_for(" in warp_store
            and "request: &WarpRowRequest" in warp_store
            and "fn matches_contract" in warp_store
            and "fn repair_row" in warp_store
            and "fn warp_node_spec" in warp_store
            and "fn next_free_slot" in warp_store
            # The node kind is written in exactly one place, and it is the store: the modal builds a
            # request, and the store is what turns it into a `ServerSpec`. A second writer — the
            # control layer assembling a `ServerSpec` itself — is how the badge and the address would
            # drift from the row's contract.
            and "ServerSpec::Wgx(node)" in warp_store
            and "ServerSpec::Mu(node)" in warp_store
            # The control layer reaches the row through exactly this call, and never through the
            # generic import path — a second writer is how the contract drifts. Asserted on the
            # call and its arguments rather than on `self.db.`, because rustfmt is free to break a
            # method chain across lines and a reformat is not a second writer.
            and ".warp_ensure_row_for(group.id, group.revision, request)" in warp_control
            and "fn row_request(&self, row: &WarpProfileRow, port: u16) -> WarpRowRequest"
            in warp_control
            and "apply_import" not in warp_control,
        ),
        (
            "OFF restores the Primary before the sidecar stops (rule §22.16)",
            # The ordering is the rule, and a compiler cannot see an ordering: a `down` that stopped the
            # engine first would still type-check. Asserted on the text **and** on the test that
            # proves the behaviour, because the text can be satisfied by a comment.
            warp_control.index("async fn restore_previous") > warp_control.index("async fn down")
            and "if holding {" in warp_control
            and "self.restore_previous(primary, state.previous_primary)" in warp_control
            and "a_failed_restore_leaves_the_sidecar_running" in warp_slice
            and "forget_keeps_the_account_when_the_primary_could_not_be_restored" in warp_slice,
        ),
        (
            "the `w` algorithm is written against two seams, not against the runtime",
            # `ADR-0080` decision 1. The empty `VARIANTS` table is what makes this necessary, and a
            # future edit that reaches for `RuntimeHandle` inside `WarpService` would make the
            # sequence untestable again — so the seam is checked as text.
            "pub trait TunnelEngine" in warp_control
            and "pub trait PrimarySwitch" in warp_control
            and "impl PrimarySwitch for AppService" in app_service
            # The service reads the Primary only through the handle it is given, which the actor owns
            # for reads and the trait owns for writes.
            and "runtime: Option<RuntimeHandle>" in warp_control
            and "fn current_primary(&self) -> Option<ServerId>;" in warp_control,
        ),
        (
            "the coordinator carries exactly one line of WARP (rule §22.15)",
            # The whole WARP presence in `coordinator.rs` is the sidecar's path in the TUN rule's
            # `process_path`. Anything else — a WARP-specific branch, a second push, a check on the
            # variant — is an ADR, so the count of WARP mentions in the file's own code is the check.
            "runtime_process_paths.push(warp.path.to_string_lossy().into_owned());" in coordinator
            and "warp: Option<&UsqueInfo>," in coordinator
            and coordinator.count("UsqueInfo") <= 4,
        ),
        (
            "the `w` sequence and the cannot-tunnel refusal are covered by named tests",
            # §5 W-3's pass criterion is a sequence, and a sequence nobody drives is a comment. Test
            # names are asserted because a deleted test is otherwise indistinguishable from a passing
            # one. The production gate's name changed with ADR-0083: with a populated table the refusal
            # comes from the engine, not the table, and the property is the same — an `up` that cannot
            # tunnel leaves no row, no group and no remembered id.
            #
            # **Two names repointed by `ADR-0112` (iteration 38).** `…_and_creates_nothing` and
            # `…_creates_nothing_and_moves_no_primary` became `a_sidecar_that_cannot_tunnel_refuses` and
            # `a_failed_up_leaves_the_node_but_moves_no_primary`, because the pivot reversed their second
            # clause: a failed `up` **does** leave a node now — a row is an ordinary catalogue entry and
            # a tunnel that is down is an ordinary state — and what it must not do is move the Primary.
            # The new names are asserted, and the old ones are asserted **absent**, so a revert that put
            # the old name back would fail here rather than pass by finding the string in a comment.
            "the_w_key_walks_primary_a_to_warp_and_back" in warp_slice
            and "a_sidecar_that_cannot_tunnel_refuses" in warp_slice
            and "a_sidecar_that_cannot_tunnel_refuses_and_creates_nothing" not in warp_slice
            and "up_creates_the_row_once_and_heals_a_deleted_one" in warp_slice
            and "two_profiles_get_two_rows_on_two_ports" in warp_slice
            and "w_off_does_not_restore_a_primary_the_user_has_moved_away_from" in warp_slice
            and "a_failed_up_leaves_the_node_but_moves_no_primary" in warp_slice
            and "a_failed_up_creates_nothing_and_moves_no_primary" not in warp_slice
            and "a_first_w_with_no_primary_disconnects_instead_of_inventing_one" in warp_slice
            and "failed_does_not_move_the_primary_and_a_restart_still_remembers_a" in warp_slice
            and "the_doctor_does_not_call_a_failed_channel_available" in warp_slice
            and "the_warp_sidecar_is_excluded_from_the_tun_route_by_process_path"
            in read("crates/neko-runtime/src/singbox/compiler.rs"),
        ),
        (
            "`Failed` is never a reason to move the Primary, and a restart does not forget (rule §22.17)",
            # The failure is the one state where the fallback is already carrying the user, so anything
            # that treats it as an event to react to would move them off it. The second half is the
            # subtle one: §7.3 п.4 skips the write-ahead when the Primary is already the WARP row, and
            # "skips" has to mean "leaves the remembered server alone" rather than "erases it" —
            # otherwise a `w` after a failure would forget where the user came from.
            "matches!(current, Some(id) if id == row)" in warp_control
            and "failed_does_not_move_the_primary_and_a_restart_still_remembers_a" in warp_slice,
        ),
        (
            "the upstream table is a linted table and not a free list",
            "every_candidate_satisfies_the_upstream_policy" in dns_presets
            and "CANDIDATES" in dns_presets
            and "udp://" not in dns_presets.split("fn every_candidate_satisfies_the_upstream_policy")[0],
        ),
        (
            "the two tier keys are case-sensitive and the resolver's is the upper one",
            "KeyCode::Char('z') => Some(Action::Zapret)" in tui_input
            and "KeyCode::Char('Z') => Some(Action::Dns)" in tui_input
            and 'ControlKind::Dns(' in tui_render
            and "theme::PURPLE" in tui_render,
        ),
        (
            "the CLI's subcommands are the three the decision document names",
            "DnsAction::Setup" in dns_cli
            and "DnsAction::Status" in dns_cli
            and "DnsAction::Guard" in dns_cli
            and "DnsAction::Doctor" in dns_cli
            and "Command::Dns" in dns_bin_main,
        ),
        (
            "both install scripts prepare the second ecosystem and activate neither",
            "--no-dns" in install_zapret_sh
            and "dns setup" in install_zapret_sh
            and "NoDns" in install_zapret_ps1
            and "dns setup" in install_zapret_ps1,
        ),
        (
            "both ecosystem scripts have a preparation command, and the recipes compose them",
            "cmd_dns_setup" in zapret_ctr_sh
            and "Invoke-DnsSetup" in zapret_ctr_ps1
            and "net-ctr-setup home=\"package\": (zapret-ctr-setup home) (dns-ctr-setup home)" in justfile
            and "dns-ctr-setup home=\"package\":" in justfile
            and "dns-ctr-doctor home=\"package\":" in justfile
            and "dns-ctr-status home=\"package\":" in justfile,
        ),
        (
            "the DNS half of the install is best effort and says so",
            "this is not a failed install" in install_zapret_sh
            and "this is not a failed install" in install_zapret_ps1,
        ),
        (
            "a readiness failure asks the host about the port before blaming the resolver",
            # ADR-0070. The sentence a user actually saw named the resolver while the resolver was
            # healthy and the container's published mapping had never reached the host. The invariant
            # is that the question is still asked: a refactor that dropped it would restore the
            # misleading message, and no compile would notice.
            "host_port_state" in dns_engine
            and "readiness_failure" in dns_engine
            and "dns_host_port" in dns_engine,
        ),
        (
            "the host-port check keeps three states, so no evidence is not reported as absence",
            "pub enum HostPortState" in dns_host_port
            and "Listening" in dns_host_port
            and "Absent" in dns_host_port
            and "Unknown" in dns_host_port
            and "ADR-0070" in dns_host_port,
        ),
        (
            "the resolver's port stays 53 while the address and the UI port are the movable parts",
            # ADR-0070 decision 1 and 2: 53 is forced by macOS and Windows naming an address and not a
            # port, so it must not become a knob. ADR-0071 moves the *address* into the spec instead —
            # `dns_host` — because that is the variable the container runtime answers, and a field is
            # how "make it configurable" gets added without anyone deciding it.
            "ui_host_port" in dns_spec
            and "pub dns_host: IpAddr" in dns_spec
            and "pub const DNS_PORT: u16 = neko_domain::dns::DNS_PORT" in dns_spec
            and "dns_host_port: u16" not in dns_spec,
        ),
        (
            "the address the machine is pointed at is discovered from the runtime and threaded once",
            # ADR-0071. `127.0.0.1:53` is the right answer only where the container runtime binds the
            # published port on this machine; on macOS the runtime is a virtual machine, and the
            # address the host reaches it at is that machine's own. The three markers below are the
            # three halves of the property: the discovery exists and reads the runtime's own answer,
            # the transaction asks for it rather than reading a constant, and a test fails if the
            # apply is ever given anything but the reported endpoint.
            "pub async fn publish_address" in dns_endpoint
            and "parse_colima_status" in dns_endpoint
            and "is_publishable_endpoint" in dns_endpoint
            and "async fn resolver_endpoint" in dns_control
            and "forget_publish_address" in dns_control
            and "effects.apply_system(&[endpoint.ip()], prompt)" in dns_control
            and "the_machine_is_pointed_at_the_address_the_effects_report_and_not_a_constant"
            in dns_control
            and "coverage_follows_the_address_it_is_judged_against_and_not_a_constant" in dns_control,
        ),
        (
            "a health observation spends its budget on more than one question",
            # ADR-0072. The first datagram through a newly created UDP mapping is lost (measured three
            # times out of three), and a health observation is the single probe behind both the status
            # line and the guard's rollback rule — so one dropped packet must not be read as a dead
            # resolver. The budget is the *same* as the probe it replaces, which is the part that keeps
            # this from being a new cost on the status-refresh path.
            "HEALTH_BUDGET: Duration = SWEEP_TIMEOUT" in dns_engine
            and "HEALTH_PROBE_SLICE" in dns_engine
            and "HEALTH_PROBE_PAUSE" in dns_engine
            and "async fn probe_until_answered" in dns_engine
            and "a_first_question_that_was_lost_is_not_the_answer" in dns_engine,
        ),
        (
            "an honest empty answer is an answer, and the two questions that need addresses still get them",
            # ADR-0073. The canary rolled a *working* resolver back, because `discord.com` has `A`
            # records and no `AAAA` records at all: a resolver that says so is right, and calling the
            # empty `NOERROR` unusable failed it. The invariant is the distinction itself — `NoData`
            # exists, a SOA in AUTHORITY is what separates it from `Unusable`, and the demand for real
            # addresses has not moved: it is still made of every positive name's `A` and of the control.
            "CanaryVerdict::NoData" in dns_probe
            and "pub const fn is_honest" in dns_probe
            and "enum Acceptance" in dns_control
            and "Acceptance::Records" in dns_control
            and "Acceptance::Exists" in dns_control
            and "Acceptance::Absent" in dns_control
            and "a_name_with_no_records_of_this_type_is_an_answer_and_not_a_failure" in dns_probe
            and "an_empty_noerror_without_a_soa_is_still_unusable" in dns_probe
            and "an_empty_noerror_with_a_soa_is_an_honest_negative_answer" in dns_probe,
        ),
        (
            "a pass that did not read the machine does not report what it would have found",
            # Found live, with the resolver armed and answering: `nekotui dns guard --once` printed
            # `Ready` and "the system resolver is not pointed at us", while `dns status` — two seconds
            # later — printed `On` at 192.168.64.2:53 with 5/5 coverage. The guard's pass decides from
            # the journal and the engine's health and never reads the OS resolver configuration (it runs
            # on nekotuid's five-second tick), so it may report `On` from ownership and health, and it
            # must not print a sentence about the machine that nobody checked. The invariant is the
            # third case: an endpoint line that distinguishes "not observed" from "not pointed at us",
            # keyed on `checked_at_ms`.
            "(true, true) => DnsState::On" in dns_control
            and "a_guard_pass_with_nothing_to_do_still_names_the_state_the_machine_is_in" in dns_control
            and "fn describe_endpoint" in dns_cli
            and "not observed by this command" in dns_cli
            and "an_unobserved_snapshot_does_not_claim_the_machine_is_not_pointed_at_us" in dns_cli,
        ),
        (
            "the WARP group's presence is derived from its catalogue (ADR-0106)",
            # The defect this pins is a *state* defect that no build gate can see: the group was in the
            # bar, the process restarted, and it was gone — because `warp_group_shown` was session state
            # with no relation to the catalogue it describes. Asserted as the derivation plus the two
            # halves it is derived from, because either half alone is a different (and wrong) rule: the
            # catalogue alone would make the group un-hideable, and the session flag alone is the bug.
            # The forward pointer in `ADR-0104` is asserted for the same reason the existing guard asserts
            # the `ADR-0100` one — an amendment that the amended decision does not mention leaves the old
            # sentence reading as current.
            #
            # **Repointed by `ADR-0112` (iteration 38).** The derivation is gone: the group is a real
            # `Manual` group and hiding it is a filter on the walk order. `ADR-0106` is therefore
            # superseded in full, and what this check asserts now is the replacement — the one flag, the
            # one filter, and the pointer that keeps `ADR-0106` from reading as current. The two halves
            # the old rule was derived from are still the two halves that matter, and they are asserted
            # through the filter: `warp_hidden` is the session's own, and the catalogue is no longer part
            # of the question (a group with no rows is an empty table, not an absent group).
            (ROOT / "docs/adr/ADR-0106-the-warp-groups-presence-is-derived-from-its-catalogue.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0106-the-warp-groups-presence-is-derived-from-its-catalogue.md")
            and "Superseded by `ADR-0112`"
            in read("docs/adr/ADR-0106-the-warp-groups-presence-is-derived-from-its-catalogue.md")
            and "Amended by `ADR-0106`"
            in read("docs/adr/ADR-0104-the-warp-group-is-revealed-by-w-and-the-emergency-channel-moves-to-enter.md")
            and "fn set_warp_hidden" in read("crates/neko-tui/src/state.rs")
            # The filter is on the walk order, applied before the sort, and it reads the flag — the three
            # facts together are what keeps `group_ref_at` and `group_ref_position` inverses.
            and "self.warp_hidden && is_warp_group(&self.groups[index].name)"
            in read("crates/neko-tui/src/state.rs")
            and "fn group_order" in read("crates/neko-tui/src/state.rs")
            # The hide is the session's and survives a catalogue refresh, which is the property the old
            # derivation needed a reconcile for and the filter gets for free. Asserted as its own test
            # name, because a regression here would be silent: the group would simply reappear.
            and "the_hide_survives_a_catalogue_refresh" in read("crates/neko-tui/src/state.rs"),
        ),
        (
            "the WARP terms are accepted by the action and not by a checkbox (ADR-0107)",
            # `ADR-0104` decision 5 asked for a checkbox "because §11.4 makes the acceptance the user's".
            # The rule is about the *user's* act, not about the widget: a checkbox that a person ticks is
            # not more of an act than a person pressing the key that obtains the profile. So the widget is
            # gone and the acceptance rides the keypress — asserted as an absence, because a leftover
            # `accept_tos` on the modal is exactly the field a later edit would read again. The gate
            # itself is not touched: it stays in `AppService`, one layer down, where `ADR-0104` put it.
            (ROOT / "docs/adr/ADR-0107-the-terms-are-accepted-by-the-action-not-by-a-checkbox.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0107-the-terms-are-accepted-by-the-action-not-by-a-checkbox.md")
            and "Amended by `ADR-0107`"
            in read("docs/adr/ADR-0104-the-warp-group-is-revealed-by-w-and-the-emergency-channel-moves-to-enter.md")
            and "accept_tos" not in read("crates/neko-tui/src/modal/mod.rs")
            and "accept_tos" not in read("crates/neko-tui/src/state.rs")
            and "accept_tos" not in read("crates/neko-tui/src/reducer.rs")
            # The statement that replaces it has to be *in the modal*, because it is what the keypress is
            # taken to accept; a decision recorded only in the ADR is not a disclosure to the user.
            and "accepts Cloudflare's terms of service" in read("crates/neko-tui/src/modal/mod.rs"),
        ),
        (
            "a WireGuard sweep draws from the endpoint pool and is bounded (ADR-0108)",
            # Measured, not assumed: the registration's `endpoint.v4` is one draw from the same pool the
            # sweep draws from (so it is not privileged), and the advertised port list is nearly constant
            # (50 once, 4 twice) — so `own address × every port` was both exhaustive for no reason and, on
            # a 50-port table, the reason connecting ran the whole 40-second budget. The bound is asserted
            # with its own constant, and the memory mechanism with its own test, because a remembered
            # endpoint that is only *reordered* is dropped as soon as the pool stops drawing it.
            (ROOT / "docs/adr/ADR-0108-a-wireguard-sweep-draws-from-the-endpoint-pool-and-is-bounded.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0108-a-wireguard-sweep-draws-from-the-endpoint-pool-and-is-bounded.md")
            and "Amended by `ADR-0108`"
            in read("docs/adr/ADR-0101-a-wireguard-registration-keeps-its-own-x25519-key.md")
            and "pub const MAX_ATTEMPTS: usize = 4;" in read("crates/neko-runtime/src/warp/profile.rs")
            and "fn promote_remembered" in read("crates/neko-runtime/src/warp/profile.rs")
            and "a_remembered_endpoint_is_added_and_the_table_stays_bounded"
            in read("crates/neko-runtime/src/warp/profile.rs")
            and "pub fn pool_endpoint_port" in read("crates/neko-runtime/src/warp/wgconf.rs")
            and "pub const OWN_ENDPOINT_PORT: u16 = 2408;" in read("crates/neko-runtime/src/warp/wgconf.rs"),
        ),
        (
            "the WARP add modal is a cursor list whose last row is the action (ADR-0109)",
            # The reported defect was navigation, and the shape of the fix is what makes `Enter` honest:
            # with four fields and a separate create key, `Enter` had to mean "move on" and a second key
            # meant "commit". Under a cursor, `Enter` *activates the row it is on* — the same model the
            # server list uses — and the last row is the create action. Asserted as the pure key function
            # plus its test, because the row indices are the contract: a reordered row that kept the old
            # index would activate the wrong thing, and only a pure function can be tested for that.
            (ROOT / "docs/adr/ADR-0109-the-add-modal-is-a-cursor-list-and-its-last-row-is-the-action.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0109-the-add-modal-is-a-cursor-list-and-its-last-row-is-the-action.md")
            and "Amended by `ADR-0107` and `ADR-0109`"
            in read("docs/adr/ADR-0104-the-warp-group-is-revealed-by-w-and-the-emergency-channel-moves-to-enter.md")
            and "fn warp_add_row_key" in read("crates/neko-tui/src/app.rs")
            and "mod warp_add_row_tests" in read("crates/neko-tui/src/app.rs"),
        ),
        (
            "a WARP transition never blocks the render thread and always leaves a notice (iteration 37)",
            # The freeze: `warp_profile_connect` awaited `rt.block_on(client.warp_toggle())` on the render
            # thread, and `toggle` sweeps the attempt table under a 40-second budget with an 8-second
            # per-attempt probe. With a 50-port table that is a minute of a frozen interface — for an
            # operation the user is entitled to see as an ordinary connect. The fix is the pending-work
            # shape the plane switch already used, so the invariant is that all three parts exist: the
            # intent, the background runner, and the single landing point. A notice in both directions is
            # asserted with it, because "no notice" and "frozen" were reported as two items and turned out
            # to share the wrong-flag cause (`ADR-0106`).
            #
            # **Repointed by `ADR-0112` (iteration 38).** Three of the symbols this check named are gone
            # and are replaced rather than dropped, because the invariant is unchanged: the transitions
            # are the sweep and the create now (the connect is the ordinary `Enter` and is not a WARP
            # transition at all), and the two notices are the ones `w` leaves. `warp_view_notice` and
            # `let target = !state.warp_group_shown;` went with the virtual view; `warp_protocol_badge`
            # and `warp_test_result_display` went with the group's own table — and their absence **is**
            # the invariant now, so it is asserted as an absence rather than as a repointed symbol: the
            # whole point of the pivot is that there is one table, and a second one reappearing is the
            # regression a guard should catch.
            "struct PendingWarp" in read("crates/neko-tui/src/app.rs")
            and "enum WarpIntent" in read("crates/neko-tui/src/app.rs")
            and "fn request_warp" in read("crates/neko-tui/src/app.rs")
            and "async fn run_warp_intent" in read("crates/neko-tui/src/app.rs")
            and "fn apply_pending_warp" in read("crates/neko-tui/src/app.rs")
            and "fn warp_in_flight" in read("crates/neko-tui/src/app.rs")
            # The two notices `w` leaves, and the one it leaves when the catalogue is empty — the third
            # answer `ADR-0106` decision 6 asked for, kept through the pivot.
            and "fn warp_hidden_notice" in read("crates/neko-tui/src/app.rs")
            and "fn warp_shown_notice" in read("crates/neko-tui/src/app.rs")
            and "fn warp_empty_notice" in read("crates/neko-tui/src/app.rs")
            # The key writes the flag rather than toggling a derived presence.
            and "state.set_warp_hidden(true);" in read("crates/neko-tui/src/app.rs")
            # …and the group is drawn by the ordinary table: no second table, no second badge, no second
            # test-result cell. The former W-profile catalogue is removed with the third-pass pivot.
            and "fn warp_table" not in read("crates/neko-tui/src/table.rs")
            and "fn warp_protocol_badge" not in read("crates/neko-tui/src/table.rs")
            and "fn warp_test_result_display" not in read("crates/neko-tui/src/table.rs")
            and "fn warp_profile_rows" not in read("crates/neko-tui/src/modal/mod.rs")
            and "ModalState::Warp {" not in read("crates/neko-tui/src/modal/mod.rs"),
        ),
        (
            "a WARP profile publishes an ordinary node and the group is that node's group (ADR-0112)",
            # The pivot, and the reason it is a guard rather than a paragraph: the whole iteration is the
            # claim that the group differs from an ordinary group in exactly three ways, and the claim is
            # falsifiable in one direction only — by the virtual machinery growing back. So the check
            # asserts the pivot's **positive** half (one profile, one row; the port derived from a slot;
            # the block that holds the slots) and the **negative** half (every symbol the old shape was
            # built from is gone). The negative half is what a later edit would break: re-adding
            # `GroupRef::Warp` is a one-line change that would compile and would silently restore the
            # second table.
            (ROOT / "docs/adr/ADR-0112-a-warp-profile-publishes-an-ordinary-node-and-the-group-is-that-node-s-group.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0112-a-warp-profile-publishes-an-ordinary-node-and-the-group-is-that-node-s-group.md")
            # Every ADR the pivot supersedes says so at the decision it superseded, which is the same
            # rule the `ADR-0100`/`ADR-0104` pointers above are asserted by.
            and "Superseded by `ADR-0112`"
            in read("docs/adr/ADR-0100-the-warp-catalogue-is-a-virtual-group-over-warp-profiles.md")
            and "Superseded by `ADR-0112`"
            in read("docs/adr/ADR-0104-the-warp-group-is-revealed-by-w-and-the-emergency-channel-moves-to-enter.md")
            and "Corrected by `ADR-0112`"
            in read("docs/adr/ADR-0110-the-warp-groups-keys-are-the-ordinary-groups-keys.md")
            and "Superseded by `ADR-0112`"
            in read("docs/adr/ADR-0111-enter-is-the-ordinary-connect-and-the-connect-is-silent.md")
            # The positive half. `ensure` is the operation the pivot rests on, the slot is what the port
            # is derived from, and the row is an ordinary node — a WARP node is a node.
            #
            # **Repointed by `ADR-0113` (iteration 38, third round).** The prerequisite is now keyed on
            # the **spec** (`ensure_sidecar_for`) rather than on the `warp_profiles.server_id` column,
            # and it is called from the two connect paths *and* the two test paths. That is the fix for
            # the reported "latency pings localhost in 1 ms" and "speed tests do not work": the tester
            # only ever holds a spec, so a prerequisite that needs a row id could not run there.
            and "pub async fn ensure(" in read("crates/neko-control/src/warp.rs")
            and "fn row_request(&self, row: &WarpProfileRow, port: u16) -> WarpRowRequest"
            in read("crates/neko-control/src/warp.rs")
            and "fn ensure_sidecar_for" in read("crates/neko-control/src/app.rs")
            and "spec.warp_node()" in read("crates/neko-control/src/app.rs")
            # Definition plus the two test paths (`probe_latency_row`, `probe_speed_server`).
            and read("crates/neko-control/src/app.rs").count("ensure_sidecar_for") >= 3
            and "fn ensure_row_for" in read("crates/neko-store/src/warp.rs")
            and "fn next_free_slot" in read("crates/neko-store/src/warp.rs")
            and "pub const WARP_SLOTS: u16 = 16;" in read("crates/neko-domain/src/ports.rs")
            and "pub const fn warp_port_at(" in read("crates/neko-domain/src/ports.rs")
            and "u16::MAX - AUX_SLOTS - WARP_SLOTS" in read("crates/neko-domain/src/ports.rs")
            and "sidecar_slot" in read("crates/neko-store/migrations/0016_warp_profile_rows.sql")
            and "server_id" in read("crates/neko-store/migrations/0016_warp_profile_rows.sql")
            # The transparent prerequisite, in the two places a row can be connected from.
            and read("crates/neko-control/src/app.rs").count("ensure_warp_sidecar") >= 3
            # The negative half, and it is asserted as **properties with tests** rather than as absent
            # strings. Three of the symbols the old shape was built from are named in the doc comments
            # that record their removal — this ADR's own subject is why each one went — so a `not in` on
            # the bare name would be satisfied by the explanation rather than by the code. Each property
            # below is a test that could not pass if the virtual machinery came back: a `WARP` group
            # that is a `GroupRef::Warp` again would fail the first, a presence derived from the
            # catalogue would fail the second, and a `d` that opened the profile's confirmation would
            # fail the last.
            and "the_warp_group_is_pinned_to_the_front_of_the_walk" in read("crates/neko-tui/src/state.rs")
            and "the_pin_survives_the_unsorted_order" in read("crates/neko-tui/src/state.rs")
            and "hiding_the_warp_group_closes_the_order_behind_it" in read("crates/neko-tui/src/state.rs")
            and "standing_on_a_hidden_group_leaves_the_bar_without_a_current_entry"
            in read("crates/neko-tui/src/state.rs")
            and "the_name_test_is_exact" in read("crates/neko-tui/src/state.rs")
            and "in_warp_group_reads_the_selection" in read("crates/neko-tui/src/state.rs")
            and "the_add_key_asks_for_a_tunnel_only_inside_the_group" in read("crates/neko-tui/src/reducer.rs")
            and "the_delete_key_is_the_ordinary_one_inside_the_group" in read("crates/neko-tui/src/reducer.rs")
            and "tunnel_creation_is_scoped_by_the_selected_group" in read("crates/neko-tui/src/reducer.rs")
            # The second table and the second key map, asserted as declarations — a module or an
            # `Action` variant is not a thing a comment contains.
            and "mod warp_table_tests" not in read("crates/neko-tui/src/table.rs")
            and "Action::WarpSweep" not in read("crates/neko-tui/src/action.rs")
            # **The WARP-specific tester is gone (`ADR-0113`).** `warp_profile_test`, the sweep's two
            # messages and the `Test` intent were deleted rather than moved, so these are asserted as
            # **absent declarations**: a function or an enum variant is not a thing a comment contains,
            # and the doc comments that record their removal would satisfy a substring test on the bare
            # name. What replaced them is the ordinary tester, which the group already has.
            and "fn warp_profile_test" not in read("crates/neko-tui/src/app.rs")
            and "fn warp_sweep_summary" not in read("crates/neko-tui/src/app.rs")
            and "WarpIntent::Test" not in read("crates/neko-tui/src/app.rs")
            and "WarpMessage::Sweep" not in read("crates/neko-tui/src/app.rs")
            # The obsolete second catalogue is removed, not hidden: no key/action/modal/renderer or
            # confirmation path remains. `d` is still the ordinary row delete in the server table.
            #
            # **Repointed by `ADR-0116` (fifth pass).** The bare `KeyCode::Char('W')` string returned:
            # the regression test proves the key is unbound by asserting `map_key` answers `None` for
            # it, so absence of the string would forbid the proof. The test's own name is the
            # invariant now — a bound `W` fails it, and no other line may carry it.
            and "Action::WarpWindow" not in read("crates/neko-tui/src/action.rs")
            and "fn only_the_lowercase_warp_group_key_is_registered" in read("crates/neko-tui/src/input.rs")
            and "ModalState::Warp {" not in read("crates/neko-tui/src/state.rs")
            and "ModalState::WarpRemoveConfirm" not in read("crates/neko-tui/src/app.rs")
            and "pub fn warp_profiles(" not in read("crates/neko-tui/src/state.rs")
            and "client.warp_profile_remove" not in read("crates/neko-tui/src/app.rs")
            and "ModalState::WarpAdd" in read("crates/neko-tui/src/modal/mod.rs")
            # The badge is the ordinary one, which is the whole of "the group is dumb": the colour is
            # chosen from `ProtocolKind` in the same match that paints a VLESS row.
            and "neko_domain::ProtocolKind::Wgx | neko_domain::ProtocolKind::Mu"
            in read("crates/neko-tui/src/table.rs")
            and "pub const BROWN: Color = Color::Rgb(180, 138, 92);"
            in read("crates/neko-tui/src/theme.rs")
            # The three differences, each asserted where it lives: `a` inside the group, the paste
            # refusal, and the hide.
            and "state.in_warp_group()" in read("crates/neko-tui/src/reducer.rs")
            and "fn paste_refusal" in read("crates/neko-tui/src/app.rs")
            and "fn toggle_warp_group" in read("crates/neko-tui/src/app.rs"),
        ),
        (
            "a WARP node is the tunnel and the group stays dumb (ADR-0113)",
            # The third round's claim, and it is a claim about **absence**: the group is ordinary
            # because no file in the dumb zone branches on WARP. That is only checkable as a set of
            # properties, so each clause below names the specific thing that would be true if the
            # second round's shape came back.
            (ROOT / "docs/adr/ADR-0113-a-warp-node-is-the-tunnel-and-the-group-stays-dumb.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0113-a-warp-node-is-the-tunnel-and-the-group-stays-dumb.md")
            # The two variants exist, are named, and are **not** behind the feature: `Wgx`/`Mu` are
            # node kinds like `Vless`, and gating them would put a `#[cfg]` on a match arm in the
            # runtime's compiler — the feature leaking into the data plane, which `ADR-0084` forbids.
            and "Wgx," in read("crates/neko-domain/src/server.rs")
            and "Mu," in read("crates/neko-domain/src/server.rs")
            and "pub struct WarpNodeSpec {" in read("crates/neko-domain/src/server.rs")
            and "pub sidecar: Endpoint," in read("crates/neko-domain/src/server.rs")
            and "pub tunnel: Endpoint," in read("crates/neko-domain/src/server.rs")
            and "pub profile_id: String," in read("crates/neko-domain/src/server.rs")
            # The address the node is *about* is the tunnel; the address the plan dials is a second,
            # separately named accessor. Conflating the two is the defect this ADR records.
            and "Self::Wgx(v) | Self::Mu(v) => &v.tunnel," in read("crates/neko-domain/src/server.rs")
            and "pub fn sidecar_endpoint(&self) -> Option<&Endpoint>" in read("crates/neko-domain/src/server.rs")
            and "pub fn warp_node(&self) -> Option<&WarpNodeSpec>" in read("crates/neko-domain/src/server.rs")
            # `ProtocolKind` is not gated: the node kind is ordinary, the subsystem is what the feature
            # gates. Asserted on the enum declaration's own line, which a `#[cfg]` would sit above.
            and '#[cfg(feature = "warp")]\npub enum ProtocolKind'
            not in read("crates/neko-domain/src/server.rs")
            # The data plane: the plan dials the **sidecar**, and the badge is the protocol's own name.
            and '"server":v.sidecar.host' in read("crates/neko-runtime/src/singbox/compiler.rs")
            and '"server_port":v.sidecar.port' in read("crates/neko-runtime/src/singbox/compiler.rs")
            # The store is the single writer of the node kind, and its contract covers the tunnel too,
            # so a row whose profile was re-pinned is repaired rather than believed.
            and "node.tunnel == request.tunnel" in read("crates/neko-store/src/warp.rs")
            and "node.sidecar.port == request.sidecar_port" in read("crates/neko-store/src/warp.rs")
            # The tunnel resolver draws nothing: the row would otherwise be repaired, and its group's
            # revision bumped, on every connect.
            and "pub fn dial_endpoint(secrets: &WarpSecrets, pinned: Option<&str>) -> Endpoint"
            in read("crates/neko-runtime/src/warp/profile.rs")
            and "pub const MASQUE_DIAL_PORT: u16 = 443;" in read("crates/neko-runtime/src/warp/profile.rs")
            # The pin is **not** inside the `is_sorted()` branch — `Original` is the state the
            # interface is in by default, and a pin there would not apply to it.
            and read("crates/neko-tui/src/state.rs").index(
                ".partition(|&index| is_warp_group(&self.groups[index].name));"
            )
            < read("crates/neko-tui/src/state.rs").index("if !self.group_sort.is_sorted()")
            # A `WGx`/`Mu` node has no share-link form, so `y`/`Y` copy nothing: `ADR-0037` rather than
            # a gap, because the Cloudflare endpoint means nothing without the profile's key.
            and "ServerSpec::Wgx(_) | ServerSpec::Mu(_) => None,"
            in read("crates/neko-import/src/export.rs"),
        ),
        (
            "the WARP counter and the group modal number the same walk (ADR-0114)",
            # The number is a position in GroupRef order (including virtual Zapret), and the total
            # is that order's own length. The two named regression tests hold the virtual/stored
            # pair and the exact WARP/Default positions, with the tier both armed and down.
            (ROOT / "docs/adr/ADR-0114-the-group-counter-numbers-one-walk.md").is_file()
            and "**Статус:** принято" in read("docs/adr/ADR-0114-the-group-counter-numbers-one-walk.md")
            and "pub fn current_group_number(&self) -> Option<usize>" in read("crates/neko-tui/src/state.rs")
            and "state.current_group_number().unwrap_or(1)" in read("crates/neko-tui/src/render.rs")
            and "state.group_count()," in read("crates/neko-tui/src/render.rs")
            and "the_bar_numbers_the_whole_walk_in_both_shapes" in read("crates/neko-tui/src/state.rs")
            and "the_group_modal_numbers_zapret_warp_and_default_as_one_walk"
            in read("crates/neko-tui/src/modal/mod.rs")
        ),
        (
            "a stale WARP row under its private key is repaired in place (ADR-0115)",
            # The profile-key namespace is owned by this subsystem. A previous pass wrote SOCKS
            # projections there; a later build must repair rather than turn the old spec into a
            # ConversionFailure modal. Hold both legacy/unreadable repair and compliant no-op.
            (ROOT / "docs/adr/ADR-0115-a-row-under-the-warp-key-is-healed-not-refused.md").is_file()
            and "**Статус:** принято" in read("docs/adr/ADR-0115-a-row-under-the-warp-key-is-healed-not-refused.md")
            and "Option<ServerSpec>" in read("crates/neko-store/src/warp.rs")
            and "serde_json::from_str::<ServerSpec>(&spec_json).ok()" in read("crates/neko-store/src/warp.rs")
            and 'invalid_db("a WARP row is not a WARP node")' not in read("crates/neko-store/src/warp.rs")
            and "a_legacy_row_is_repaired_rather_than_refused" in read("crates/neko-store/src/warp.rs")
            and "an_unreadable_row_is_repaired_rather_than_refused" in read("crates/neko-store/src/warp.rs")
            and "a_compliant_row_is_left_alone" in read("crates/neko-store/src/warp.rs")
        ),
        (
            "the obsolete WARP catalogue modal is removed while tunnel creation remains (ADR-0116)",
            (ROOT / "docs/adr/ADR-0116-the-warp-group-has-no-secondary-profile-catalogue.md").is_file()
            and "**Статус:** принято" in read("docs/adr/ADR-0116-the-warp-group-has-no-secondary-profile-catalogue.md")
            and "only_the_lowercase_warp_group_key_is_registered" in read("crates/neko-tui/src/input.rs")
            and "Action::WarpWindow" not in read("crates/neko-tui/src/action.rs")
            and "ModalState::WarpRemoveConfirm" not in read("crates/neko-tui/src/state.rs")
            and "WarpAdd" in read("crates/neko-tui/src/state.rs")
            and "ProcessIdentity::inspect(child_pid)" in read("crates/neko-runtime/src/warp/engine.rs")
            and "a_busy_port_does_not_sweep_the_existing_sidecar_files"
            in read("crates/neko-runtime/src/warp/engine.rs")
            and "recorded.pid, child_pid" in read("crates/neko-runtime/src/warp/engine.rs"),
        ),
        (
            "shifted AUX digits are accepted across terminals and replace runtime-owned listeners",
            # Shifted digits arrive as either punctuation or digit+SHIFT. Once handled, an already
            # applied runtime listener is known to belong to us and must not be misclassified by the
            # separate Zapret container lookup.
            "shifted_aux_digits_accept_both_terminal_encodings" in read("crates/neko-tui/src/input.rs")
            and "runtime_owns_applied_port" in read("crates/neko-control/src/app.rs")
            and "runtime_owns_applied_port(&current.applied.connections, target)"
            in read("crates/neko-control/src/app.rs")
            and "a_runtime_owned_aux_port_does_not_need_the_zapret_lookup"
            in read("crates/neko-control/src/app.rs")
        ),
        (
            "the README explains WARP and its cold-start constraint",
            # Keep the introduction beside the DNS section, and ensure the first-use caveat cannot
            # disappear while a later edit preserves only the feature overview.
            "## ☁️ Подсистема Cloudflare WARP" in read("README.md")
            and read("README.md").index("## ☁️ Подсистема Cloudflare WARP")
            < read("README.md").index("## 🛰️ Подсистема защиты DNS: AdGuard Home")
            and "не подходит для холодного старта" in read("README.md")
            and "2–3" in read("README.md")
            and "поднимите TUN" in read("README.md")
        ),
    ]
    for name, condition in checks:
        require(name, condition, "expected invariant marker not found")

    # ── The records ─────────────────────────────────────────────────────────────────────────────
    adr_dir = ROOT / "docs" / "adr"
    for number in ("0066", "0067", "0068", "0069", "0070", "0071", "0072", "0073", "0074", "0075", "0077"):
        matches = sorted(adr_dir.glob(f"ADR-{number}-*.md"))
        require(
            f"ADR-{number} exists exactly once",
            len(matches) == 1,
            f"expected one ADR-{number}-*.md, found {len(matches)}",
        )

    # The operational companion. The ADRs record what was decided and why; this is the file a person
    # reads to find out *how to actually do it* — turn the subsystem on, and change which lists it
    # blocks. A rename that left the ADRs pointing at nothing would lose the only "how" record there
    # is, and it would be silent: the code and the catalog would still be correct.
    ops = ROOT / "docs" / "architecture" / "adguard-home-operations.md"
    ops_text = ops.read_text(encoding="utf-8") if ops.is_file() else ""
    require(
        "the AdGuard Home operations document exists",
        ops.is_file(),
        "expected docs/architecture/adguard-home-operations.md",
    )
    require(
        "the operations document names the catalog as the switch and the variable that disables it",
        "upstream/adguardhome-filters.toml" in ops_text and "NEKOTUI_DNS_FILTERING" in ops_text,
        "expected the catalog path and the filtering variable to be named in the operations document",
    )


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
                # A raw string has no escape sequences, so a backslash before its closing quote does
                # not escape it. Missing that is not hypothetical: a Windows path written as
                # `r"\\.\pipe\"` leaves a naive scanner inside the literal forever, and every brace
                # after it is then counted against the wrong nesting depth. `r#`/`br#` forms with a
                # run of `#` in the terminator are handled too, since a raw string that contains a
                # quote needs them.
                raw_end = _raw_string_end(text, i)
                if raw_end is not None:
                    line += text.count("\n", i, raw_end)
                    i = raw_end; continue
                if c == '"':
                    state = "string"; i += 1; continue
                if c == "'" and _char_literal_end(text, i) is not None:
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

        # Exercise the SQL semantics used by DbHandle::patch_speed: the current speed verdict
        # replaces the current status/speed fields, but an absent Geo observation preserves Geo
        # and an absent speed-latency measurement preserves the previous latency value.
        probe_id = result[0][0]
        conn.execute(
            "UPDATE servers SET test_status='reachable',latency_ms=71,speed_down_mbps=12.5,geo_country_code='DE',geo_city='Frankfurt' WHERE id=?",
            (probe_id,),
        )
        conn.execute(
            "UPDATE servers SET test_status=?,latency_ms=CASE WHEN ? IS NULL THEN latency_ms ELSE ? END,speed_down_mbps=?,speed_up_mbps=?,geo_country_code=CASE WHEN ? IS NULL THEN geo_country_code ELSE ? END,geo_city=CASE WHEN ? IS NULL THEN geo_city ELSE ? END WHERE id=?",
            ("unavailable", None, None, None, None, None, None, None, None, probe_id),
        )
        speed_geo = conn.execute(
            "SELECT test_status,latency_ms,speed_down_mbps,speed_up_mbps,geo_country_code,geo_city FROM servers WHERE id=?",
            (probe_id,),
        ).fetchone()
        require(
            "SQLite speed verdict overrides old blue while preserving prior Geo",
            speed_geo == ("unavailable", 71, None, None, "DE", "Frankfurt"),
            repr(speed_geo),
        )

        # Timing is informational because the artifact container is not reference hardware.
        print(f"INFO  100k compact SQLite summary: {elapsed_ms:.1f} ms in artifact container")
        conn.close()


def check_archive_hygiene() -> None:
    banned_parts = {"target", "dist", ".git", "__pycache__", ".pytest_cache", ".mypy_cache"}
    bad = []
    for path in ROOT.rglob("*"):
        rel = path.relative_to(ROOT)
        if any(part in banned_parts for part in rel.parts):
            bad.append(str(rel))
    if bad:
        warn("repository has no generated build caches", ", ".join(bad[:8]))
    else:
        ok("repository has no generated build caches")


def main() -> int:
    print(f"nekotui-rs bootstrap static verifier: {ROOT}")
    check_toml()
    check_upstream_manifest_schema()
    check_yaml()
    check_no_placeholders_or_shell()
    check_architecture_constants()
    check_dns_subsystem()
    check_rust_delimiters()
    check_sqlite_100k()
    check_archive_hygiene()
    summary = f"\nSummary: {len(PASSES)} passed, {len(FAILURES)} failed"
    if WARNINGS:
        summary += f", {len(WARNINGS)} warned"
    print(summary)
    if WARNINGS:
        for item in WARNINGS:
            print(f" - {item}")
    if FAILURES:
        for item in FAILURES:
            print(f" - {item}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
