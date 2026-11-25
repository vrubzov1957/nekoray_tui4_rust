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

# The scanner lives beside this file because the structural script and this verifier must agree on
# where a `#[cfg(test)] mod` begins and ends. A naive "first cfg(test) to the end of the file" rule
# reads production functions declared after an early test module as if they did not exist.
sys.path.insert(0, str(ROOT / "scripts"))
from rs_metrics import strip_code, test_module_spans  # noqa: E402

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
    """The file plus everything under its module directory, for a check about a *module*.

    Iteration 100 split inline test modules out (`app.rs` -> `app/tests.rs`) and the modal render arms
    into `modal/render/*.rs`. Most checks assert that a test name or a render arm exists, which is a
    property of the module rather than of one file. Use `read_file` when the check is about *absence*
    in production code, where a test file's text would be a false positive.
    """
    p = ROOT / path
    text = p.read_text(encoding="utf-8")
    if p.name == "mod.rs":
        directory = p.parent
    elif p.suffix == ".rs":
        directory = p.with_suffix("")
    else:
        return text
    if directory.is_dir() and directory != p:
        for child in sorted(directory.rglob("*.rs")):
            if child != p:
                text += "\n" + child.read_text(encoding="utf-8")
    return text


def read_file(path: str) -> str:
    """One file's text, for an absence check that must not see an extracted test module."""
    return (ROOT / path).read_text(encoding="utf-8")


def read_tree(path: str) -> str:
    """Alias kept for the few call sites that name the intent explicitly."""
    p = ROOT / path
    text = p.read_text(encoding="utf-8")
    if p.name == "mod.rs":
        directory = p.parent
    elif p.suffix == ".rs":
        directory = p.with_suffix("")
    else:
        return text
    if directory.is_dir() and directory != p:
        for child in sorted(directory.rglob("*.rs")):
            if child != p:
                text += "\n" + child.read_text(encoding="utf-8")
    return text


def read_control_app() -> str:
    """`AppService`'s implementation: `app.rs` plus the modules iteration 100 moved blocks into."""
    return "\n".join(
        read(path)
        for path in (
            "crates/neko-control/src/app.rs",
            "crates/neko-control/src/connect.rs",
            "crates/neko-control/src/dns.rs",
            "crates/neko-control/src/warp.rs",
            "crates/neko-control/src/warp/app.rs",
            "crates/neko-control/src/zapret.rs",
        )
    )


def _function_body(source: str, name: str) -> str:
    """The text of one `impl` method, from its signature to its closing brace at column 4.

    A nested block is indented further than the method body, so the first `\\n    }\\n` after the
    signature ends the method. Returns `""` when the method is absent, which lets a caller treat
    "not found" and "found but empty" the same way — a mutator that does not exist cannot be gated.
    """
    for prefix in (
        "    pub(crate) async fn ",
        "    pub(crate) fn ",
        "    pub async fn ",
        "    async fn ",
        "    pub fn ",
        "    fn ",
    ):
        start = source.find(f"{prefix}{name}(")
        if start >= 0:
            end = source.find("\n    }\n", start)
            return source[start:end] if end > 0 else source[start:]
    return ""


def _top_level_functions(source: str) -> dict[str, str]:
    """`{name: body}` for every function declared at **column 0** in `source`.

    The counterpart of `_function_body` for free functions. That one finds an `impl` method by its
    four-space indent; a rule that lives in a free function (`ADR-0148`'s read-back is one) is at
    column 0, where the method prefixes never match and the method terminator (`\\n    }\\n`) is the
    wrong width. Bodies run to the next column-0 declaration, so the slicing does not care in which
    order the functions appear.

    A `dict` rather than a list because every caller so far asks about **named** functions; the
    duplicate-name case cannot arise in a file that compiles.
    """
    starts = [
        (match.group("name"), match.start())
        for match in re.finditer(
            r"(?m)^(?:pub(?:\(crate\))?\s+)?(?:async\s+)?fn\s+(?P<name>\w+)\s*[<(]", source
        )
    ]
    bodies: dict[str, str] = {}
    for index, (name, start) in enumerate(starts):
        end = starts[index + 1][1] if index + 1 < len(starts) else len(source)
        bodies.setdefault(name, source[start:end])
    return bodies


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
    for name in ("sing-box", "xray", "sing-box-lx"):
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
                "sing-box-1.14.4-darwin-amd64-legacy-macos-10.13.tar.gz"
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
# Everything below reads the *committed* artifacts (`packaging/zapret-pack/flowseal/curated.toml`,
# `pack-v1.jsonl.deflate`, `fixtures/zapret2/ir/*.json`) and holds them against each other. It is not
# a substitute for `cargo run -p xtask -- zapret-pack-check`, which rebuilds them from the fixture
# corpus through the real gates and compares the bytes; it is the part that needs no toolchain, so a
# checkout can be told that its pack, its allowlist and its golden IR disagree before anything is
# compiled.

def _curated_toml() -> dict:
    return tomllib.loads(read("packaging/zapret-pack/flowseal/curated.toml"))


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
    raw = (ROOT / "packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate").read_bytes()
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
    #
    # **Repointed by iteration 69** (`zapret-strategy-audit-2026-11-11` §4.5): a curated entry may
    # carry an explicit `display`, because seventeen flowseal strategies exist once per engine and two
    # rows of one name made `nekotui zapret test "<name>"` answer `names 2 strategies` — the ambiguity
    # that produced the "9/9 and it does not work" impression, since the 9/9 belonged to the *other*
    # engine's row. The override renames the source token inside the brackets (`[flowseal·z2]`) and
    # nothing else, which is asserted rather than trusted: the display must still begin with the
    # curated upstream name and a space and `[`.
    upstream = {entry["slug"]: entry["name"] for entry in curated.get("strategy", [])}
    displays = {entry["slug"]: entry.get("display") for entry in curated.get("strategy", [])}
    for record in rest:
        if record.get("t") != "strategy":
            continue
        spec = record.get("spec", {})
        if record.get("name") != spec.get("name"):
            return False
        name = upstream.get(record["slug"], "")
        override = displays.get(record["slug"])
        if override is not None and not override.startswith(f"{name} ["):
            return False
        expected = override or f'{name} [{record["slug"].split("-")[0]}]'
        if spec.get("name") != expected:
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
    control = read_control_app()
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
    importer = (
        read("crates/neko-import/src/lib.rs")
        + read_tree("crates/neko-import/src/protocols/uri.rs")
        + read("crates/neko-import/src/tests.rs")
    )
    detector = read_file("crates/neko-import/src/detector.rs")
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
            "the acquire via list accepts a wildcard listener and still refuses a foreign one",
            "ip.is_loopback() || ip.is_unspecified()" in traffic,
        ),
        (
            "a one-node local file is inserted into the selected group, not a subscription group",
            "is_single_node_file(preview.source_kind, preview.servers.len())"
            in read_control_app(),
        ),
        (
            "the smart importer reads a wg-quick/AmneziaWG .conf by structure",
            "looks_like_wg_quick" in read("crates/neko-import/src/protocols/wgconf.rs")
            and "AmneziaWg" in domain_server
            and "parse_amnezia_wg" in importer,
        ),
        (
            "a rejected import entry states its reason and a vpn file is sent to the right door",
            "Rejected entries" in tui_modal
            and "invalid_reasons" in tui
            and "vpn_export_refusal" in read("crates/neko-control/src/warp.rs"),
        ),
        (
            "a WGx node writes an AmneziaWG .conf and the backend keeps it out of WARP/zapret groups",
            "to_amnezia_wg_conf" in read("crates/neko-domain/src/warp_node.rs")
            and "wgx_import_destination_refusal" in read_control_app(),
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
            # The remote resolver has one definition (`remote_doh`) and the primary's copy is the one
            # that rides the proxy outbound. Iteration 62 moved the block out of `compile_dns` and into
            # that helper so an AUX bridge can render the same server with its own detour — the
            # invariant follows the value instead of the literal it used to sit beside.
            "primary DNS remote resolver detours through proxy",
            "fn remote_doh(" in compiler
            and '"type":"https"' in compiler.replace(" ", "")
            and 'remote_doh(REMOTE_DNS_TAG,"proxy")' in compiler.replace(" ", ""),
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
            # The sixth surface: a channel up and no proxy server on it (`ADR-0064`, widened by
            # `ADR-0173`). Its surface is a grey of its own, so a header that reused the idle one
            # would silently lose the signal.
            and "HEADER_CHANNEL_SURFACE" in theme
            and "state.proxy_server_active()" in render
            # The mode **tag** (`● AUX`, `◆ SERVER SELECTED`, `○ RUNTIME OFF`) is gone by request: the
            # title row now counts the channels and names the planes at the end of one group
            # (`| 3 SOCKS (2 LAN) | TUN | SYSTEM |`), and the AUX state is carried by its surface
            # alone. Repointed rather than dropped, so a build that lost either composer — the
            # channel/LAN count, or the planes — still fails here.
            and "segments.push(\"TUN\".to_owned())" in render
            # A zapret exit is one of those channels (`ADR-0171`): the count reads the two
            # populations through one predicate, so a header that forgot the exits would say
            # `RUNTIME OFF` on a machine whose only way out is a strategy — the reported bug. The
            # colour is a narrower fact (`ADR-0173`): green means a proxy server, so the ladder also
            # reads `zapret_channel_count` for the channel grey.
            and "state.socks_channel_count()" in render
            and "state.zapret_channel_count()" in render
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
            "a lagging embedded event consumer resyncs instead of detaching (ADR-0225)",
            "fn forward_embedded_events(" in client
            and "RecvError::Lagged(skipped)" in client
            and "the local event stream lagged by" in client
            and "Event::ResyncRequired" in client,
        ),
        (
            "the group list moves the cursor before it scrolls, and a tester shows its progress (ADR-0228)",
            "GroupManager {\n        index: usize," in tui
            and "scroll: u16" in tui
            and "fn group_list_offset(" in tui_modal
            and "ModalState::GroupManager { scroll, .. }" in tui_modal
            and "operation.completed, total" in tui_modal,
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
            "a manual subscription refresh asks for the current source and reloads the table (ADR-0227)",
            "CACHE_CONTROL, \"no-cache\"" in read("crates/neko-control/src/subscription_service.rs")
            and "sub.etag.as_deref()" not in control
            and "reload_catalog(group_id, CatalogReason::SubscriptionRefresh)" in control
            and "current_group().await? == Some(group_id)" not in control
            and "mark_subscription_result(group_id, None, None, Some(error.message.clone()))" in control,
        ),
        (
            "a sidecar port lost before bind is retried, not reported as a node error (ADR-0211)",
            "detail.contains(\"address already in use\")" in read("crates/neko-control/src/warp.rs")
            and "detail.contains(\"bind:\")" in read("crates/neko-control/src/warp.rs"),
        ),
        (
            "a sweep releases each engine as its probe finishes and never invents a verdict (ADR-0244)",
            # The bound is the release call **inside** the completion loop, not `retain` at the end:
            # the old shape kept every per-node engine alive until the last row and turned a large
            # group into 390 concurrent processes. Three call sites: latency, speed and one-shot.
            control.count("this.release_test_sidecars(&in_flight).await;") >= 3
            and control.count("let in_flight = TestInFlight::default();") == 3
            and "fn sidecar_keep_set(plan: Vec<String>, in_flight: Vec<String>) -> Vec<String>" in control
            and "let keep = sidecar_keep_set(self.plan_sidecar_keys(), in_flight.keys().await);" in control
            # No verdict without a probe: the engine-failure table and the skip for `Unsupported`.
            and "ErrorCode::ExternalProcessFailed\n        | ErrorCode::Timeout\n        | ErrorCode::IoError => None" in control
            and "return None;" in control
            and 'reason_code: "xray_transport_requires_vless_security"' not in control,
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
            "fetch_controller_snapshot" in control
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
            "ModalState::GroupManager {" in tui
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
            and "counter_rate(base, latest)" in control
            and "checked_duration_since(last_emit)? < TRAFFIC_GRAPH_SAMPLE_INTERVAL" in control
            and "fn all_scope_rates" in control
            and "all_scope_rates(rates, runtime.applied.chain.is_some())" in control
            and "TRAFFIC_GRAPH_SOURCE_FRESHNESS" in control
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
            and "socks_channel_count() > 0 && state.graph != GraphMode::Off" in render
            and "inner.height >= 4" in render
            and "frame.render_widget(Clear, graph_rect)" in render
            and "Paragraph::new(lines), inner" in render
            and "GraphMode::Off => GraphMode::Primary" in reducer
            and "GraphMode::Primary => GraphMode::Aux" in reducer
            and "GraphMode::Aux => GraphMode::Zapret" in reducer
            and "GraphMode::Zapret => GraphMode::All" in reducer
            and "GraphMode::All => GraphMode::Off" in reducer,
        ),
        (
            "Shadowsocks SIP003 support is lossless for the whitelist and an unknown plugin is dropped",
            # The alias table has ONE home (`neko-domain`), because the importer and the compiler must
            # agree on it; a second copy is a second answer whose failure mode is a server the importer
            # accepts and the compiler rejects, or the reverse (ADR-0061). The three alias arms are
            # asserted literally so a spelling silently dropped from the whitelist fails the gate.
            "canonical_sip003_plugin" in domain_server
            and '"obfs-local" | "simple-obfs" | "obfs" => Some("obfs-local")' in domain_server
            and '"v2ray-plugin" => Some("v2ray-plugin")' in domain_server
            and "neko_domain::canonical_sip003_plugin" in normalize
            # A VLESS `flow` is only defined over raw TCP with TLS/REALITY (`ADR-0226`).
            and "fn validate_vless_flow_transport(" in normalize
            and "requires the tcp transport" in normalize
            and 'requires TLS, REALITY or the VLESS encryption layer' in normalize
            and "neko_domain::canonical_sip003_plugin" in compiler
            # Iteration 93 (`ADR-0244`): no pinned engine runs an unknown plugin and Xray has no
            # SIP003 field, so the importer drops the node instead of storing a row that can only fail.
            and "is not supported by any pinned engine" in normalize
            and 'reason_code: "shadowsocks_sip003_plugin"' not in normalize
            # Iteration 78 retired the one conflict this arm used to report: chacha aliases are the
            # `-ietf-` AEAD under another name, so the cipher no longer sends the node to Xray and
            # cannot conflict with a sing-box plugin (`ADR-0210`).
            and "shadowsocks_sip003_backend_conflict" not in normalize
            and "sing_box_shadowsocks_method" in read("crates/neko-import/src/normalize.rs")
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
            and 'row.push(" srv · ", muted);' in tui_modal
            and 'row.push(format!("rev {}", g.revision), muted);' in tui_modal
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
            not in read_control_app()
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
            "the auto-restore recipe is a launch that carries the policy, not a second launcher",
            # `dar` = daemon auto restore (`ADR-0166`): the run sets `NEKOTUI_RESTORE` and the
            # **daemon** restores, so the recipe must go through the ordinary packaged launcher, the
            # launcher must keep selecting no backend, and it must not strip the one variable the
            # policy travels in (it does strip `NEKOTUI_HOME` and `NEKOTUI_DAEMON_EXE`, on purpose).
            # The launch docs carry the same explanation, and this pins the heading they use.
            'run-package-dar policy="full":' in justfile
            and "NEKOTUI_RESTORE={{policy}} sh scripts/run-package.sh" in justfile
            and 'exec "$ui" "$@"' in run_package
            and "unset NEKOTUI_RESTORE" not in run_package
            and "Restore after a restart (`NEKOTUI_RESTORE`)" in read("docs/release.md")
            and 'pub const RESTORE_ON_START_ENV: &str = "NEKOTUI_RESTORE";'
            in read("crates/neko-domain/src/restore_on_start.rs"),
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
            and 'sing-box-1.14.4-darwin-amd64-legacy-macos-10.13.tar.gz' in singbox_manifest
            and '4591d9641e4cfda5de331414e8447aac56d10e43e01e413ef1cb8cf0e711a460' in singbox_manifest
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
            # ADR-0102 named empty Xray digests a stable-release blocker; the 26.10.31 bump closed it,
            # so a manifest that loses its literal pins is a regression rather than a pre-stable state.
            and 'version = "26.10.31"' in xray_manifest
            and 'sha256 = ""' not in xray_manifest
            and 'github_repository = "XTLS/Xray-core"' in xray_manifest
            and "Command::Xray" in xtask
            and "fetch_xray" in xtask
            and "release_digest" in xtask
            and "let xray = fetch_xray(Some(target)).await?" in xtask,
        ),
        (
            "XHTTP is a typed canonical transport whose engine is chosen by capability, not by name",
            "Supersedes: ADR-0022 decision 7" in xhttp_adr
            and "typed canonical transport" in xhttp_adr
            and "Transport::Xhttp" in domain_server
            and "pub enum XhttpMode" in domain_server
            and "transport_is_xhttp" in domain_server
            and "return RequiredBackend::SingBoxLx;" in domain_server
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
            "REQUIRED_MEMBERS" in archive_release
            and '"bin/xray",' in archive_release
            # `ADR-0209`: the AmneziaWG engine is a *third* required binary, not a replacement for
            # either of the two. A bundle without it installs an import that cannot connect.
            and '"bin/sing-box-lx",' in archive_release
            and '"bin/xray"' in read("scripts/verify-release-bundle.py")
            and '"bin/sing-box-lx",' in read("scripts/verify-release-bundle.py")
            and "verify_staging" in archive_release
            and "nekotui-win-helper.exe" in archive_release
            and 'work="$tmp/dist"' in packaging_smoke
            and "verify-release-bundle.py" in packaging_smoke
            and 'nekotui-$version-$target' not in packaging_smoke
            and "nekotui-$platform" in packaging_smoke,
        ),
        (
            "the launch pair ships with every bundle and `start_nekotui_sticky` only sets the policy",
            # A staged bundle is a directory that gets handed to somebody (`ADR-0168`): `start_nekotui` runs
            # the bundle beside itself, `start_nekotui_sticky` runs **`start_nekotui`** with `NEKOTUI_RESTORE=full`
            # instead of carrying a second copy of the launcher, and `xtask package` is the one place
            # that stages them — so `just package`, `package-target` and the release workflow all
            # carry them without a per-path step.
            "packaging/launch" in xtask
            and '"start_nekotui.sh", "start_nekotui_sticky.sh"' in xtask
            and '"start_nekotui.cmd", "start_nekotui_sticky.cmd"' in xtask
            and "LAUNCH_MEMBERS" in archive_release
            and "start_nekotui_sticky.cmd" in read("scripts/verify-release-bundle.py")
            and "start_nekotui_sticky.sh" in read("scripts/verify-release-bundle.py")
            # The delegation, on both platforms, and the one variable it exists for.
            and 'exec sh "$here/start_nekotui.sh"' in read("packaging/launch/start_nekotui_sticky.sh")
            and "NEKOTUI_RESTORE=full" in read("packaging/launch/start_nekotui_sticky.sh")
            and 'call "%~dp0start_nekotui.cmd"' in read("packaging/launch/start_nekotui_sticky.cmd")
            and 'set "NEKOTUI_RESTORE=full"' in read("packaging/launch/start_nekotui_sticky.cmd")
            # `start_nekotui` must not decide the policy: the pair differs by one variable, and a second
            # place that sets it would be a second answer to the same question.
            and "export NEKOTUI_RESTORE" not in read("packaging/launch/start_nekotui.sh")
            and 'set "NEKOTUI_RESTORE=full"' not in read("packaging/launch/start_nekotui.cmd"),
        ),
        (
            "the windows service starts a windowless daemon and every staging path carries it",
            "nekotuid-background.exe" in xtask
            and "nekotuid-background.exe" in archive_release
            and "nekotuid-background.exe" in package_ps1
            and "nekotuid-background.exe" in run_package_ps1
            and "nekotuid-background.exe" in run_package
            and "nekotuid-background.exe" in install_ps1
            and 'BACKGROUND_DAEMON_EXE: &str = "nekotuid-background.exe"'
            in read("crates/neko-platform/src/service.rs")
            and "the windowless daemon is missing from this installation"
            in read("crates/neko-platform/src/service.rs")
            and 'windows_subsystem = "windows"'
            in read("bins/nekotuid/src/bin/nekotuid-background.rs")
            and "run_daemon" in read("bins/nekotuid/src/bin/nekotuid-background.rs"),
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
    # The node's stored vocabulary — the credential types `spec_json` embeds. Read here because the
    # account guard below asserts the wire format where the type lives rather than where it is used.
    warp_node_domain = read("crates/neko-domain/src/warp_node.rs")
    warp_register = read("crates/neko-runtime/src/warp/register.rs")
    warp_redact = read("crates/neko-runtime/src/warp/redact.rs")
    # W-2 (handbook §18.2): the sidecar half of the subsystem, read for the same reason as the
    # account half — the invariants below are properties of text (a sweep on an error path, a table
    # that must stay empty, a member list three scripts have to agree on).
    warp_variants = read("crates/neko-runtime/src/warp/variants.rs")
    warp_spec = read("crates/neko-runtime/src/warp/spec.rs")
    # Iteration 78 moved the process owner out of `warp/` into the generic sidecar layer
    # (`ADR-0209`); the assertions below are about that owner, not about WARP.
    warp_engine = read("crates/neko-runtime/src/sidecar/process.rs")
    warp_probe = read("crates/neko-runtime/src/warp/probe.rs")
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
    app_service = read_control_app()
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
            "a zapret exit's own sing-box is its accounting source, and its API is loopback only",
            # `ADR-0208`. The controller is rendered into the document the container runs, published
            # on a second mapping that must never follow the exit onto the LAN, and found again by
            # the label an exit that outlived the daemon carries. Each term is a different failure:
            # no `clash_api` means no accounting at all, a wildcard publish puts the API on the
            # network, and no reader means the label is decoration.
            "CONTAINER_CONTROLLER_PORT" in zapret_exit
            and '"clash_api"' in zapret_exit
            and '"external_controller"' in zapret_exit
            and "LABEL_CONTROLLER" in zapret_exit
            and '"127.0.0.1:{}:{}"' in read("crates/neko-runtime/src/zapret/carrier.rs")
            and "spec.controller_port" in read("crates/neko-runtime/src/zapret/carrier.rs")
            and "exit::CONTAINER_CONTROLLER_PORT"
            in read("crates/neko-runtime/src/zapret/carrier.rs")
            and "running_exit_controllers" in read("crates/neko-control/src/zapret.rs")
            and "measurable_exits" in read("crates/neko-control/src/zapret.rs"),
        ),
        (
            "the accounting decision is recorded, not just implemented (ADR-0208)",
            # The source, the boundary, the label and the union each have a reason that is not
            # visible from the code: why the container's own sing-box and not `nft`, why the API is
            # loopback-only and unauthenticated, why the port is a label rather than host state, and
            # why `All` is not a sum. A document that drifts from the code is worse than none, so
            # this check names the four decisions rather than only the file.
            (
                ROOT
                / "docs/adr/ADR-0208-a-zapret-exits-own-sing-box-is-its-accounting-source.md"
            ).exists()
            and "experimental.clash_api.external_controller"
            in (
                ROOT
                / "docs/adr/ADR-0208-a-zapret-exits-own-sing-box-is-its-accounting-source.md"
            ).read_text(encoding="utf-8")
            and "nekotui.zapret.controller"
            in (
                ROOT
                / "docs/adr/ADR-0208-a-zapret-exits-own-sing-box-is-its-accounting-source.md"
            ).read_text(encoding="utf-8")
            and "all_scope_rates(rates, chain_applied)"
            in (
                ROOT
                / "docs/adr/ADR-0208-a-zapret-exits-own-sing-box-is-its-accounting-source.md"
            ).read_text(encoding="utf-8")
            and "ADR-0208" in zapret_exit,
        ),
        (
            "the graph names four scopes and All is the chain-aware union",
            # `ADR-0208`. The scopes are views: `Primary` and `Aux` may name the same byte in a
            # chain, which is why `All` is computed by one function that knows whether a chain is
            # applied rather than by a second addition at the emitter.
            "TrafficScope::Aux" in app_service
            and "TrafficScope::Zapret" in app_service
            and "fn all_scope_rates" in app_service
            and "runtime.applied.chain.is_some()" in app_service
            and "GraphMode::Aux" in read("crates/neko-tui/src/state.rs")
            and "GraphMode::Zapret" in read("crates/neko-tui/src/state.rs")
            and "GraphMode::Primary => GraphMode::Aux" in read("crates/neko-tui/src/reducer.rs")
            and "GraphMode::Aux => GraphMode::Zapret" in read("crates/neko-tui/src/reducer.rs")
            and "GraphMode::Zapret => GraphMode::All" in read("crates/neko-tui/src/reducer.rs")
            and "graph off/primary/aux/zapret/all" in read("crates/neko-tui/src/action.rs"),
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
            and (ROOT / "packaging/zapret-pack/flowseal/curated.toml").exists()
            and (ROOT / "packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate").exists(),
        ),
        (
            "the pack's source is pinned and the licence text it claims is the one committed",
            # §10.6 requires the builder to refuse when the pinned upstream has no licence file. This
            # upstream has none, so the refusal is enforced against our own copy: the manifest names
            # the file and its digest, and the digest is recomputed here rather than trusted.
            (ROOT / "upstream/flowseal-z2.toml").exists()
            and (ROOT / "LICENSES/flowseal-zapret-discord-youtube.txt").exists()
            and _license_digest_matches(
                "upstream/flowseal-z2.toml",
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
            read("packaging/zapret-pack/flowseal/curated.toml").count("[[strategy]]") >= 18
            and "local-flowseal-z2-1.10.3"
            in read("packaging/zapret-pack/flowseal/curated.toml")
            and "local-flowseal-z2-1.10.3"
            in read("upstream/flowseal-z2.toml")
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
            "the product ships no WARP engine beyond Xray (ADR-0207)",
            # Iteration 76 removed the one-release alternate engine together with its manifest, its
            # fetch command and every packaging slot. Asserted as an absence because a leftover
            # reference is exactly what a rename hides: the binary would be fetched, staged and
            # required by a build that has nothing able to run it.
            not (ROOT / "upstream/usque.toml").exists()
            and "usque" not in xtask_src.lower()
            and "usque" not in archive_release.lower()
            and "usque" not in install_sh.lower()
            and "usque" not in install_ps1.lower()
            and "usque" not in run_package.lower()
            and "usque" not in run_package_ps1.lower(),
        ),
        (
            "the account file is the engine's own wire format, secrets wrapped and Debug written by hand",
            # The **type** is the domain's since iteration 39's cleanup (`ADR-0117`): a node's
            # `spec_json` embeds it, and the field-for-field copy the runtime used to keep was deleted
            # rather than maintained twice. So the wire-format half of this guard is asserted where
            # the type now lives, and the file half where the file still does.
            "impl std::fmt::Debug for MasqueAccount" in warp_node_domain
            and "private_key" in warp_node_domain
            and "access_token" in warp_node_domain
            and "endpoint_h2_v4" in warp_node_domain
            # A field this product invented would be a field the engine's Go decoder has to survive.
            and "license" not in warp_node_domain
            # `0o600` on the file and `0o700` on the directory: the mode is set through the open
            # options rather than by a follow-up `chmod`, which is a window the file spends at the
            # process umask.
            and "0o600" in warp_account
            and "0o700" in warp_account
            # And the credential types are defined **once**. The duplicate this guard used to be
            # satisfied by is exactly what the cleanup removed.
            and "pub struct MasqueAccount" not in warp_account
            and "pub struct WgAccount" not in warp_account,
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
            # The invariant is the **bytes**, not who writes them. On `p256` 0.13 the crate's
            # `to_sec1_der` omitted the `[0]` curve element and Go's `x509.ParseECPrivateKey` — the
            # call a Go client makes on `account.json` — rejected the key with "unknown elliptic curve",
            # so this module hand-wrote the DER. `p256` 0.14 emits the element and its output equals
            # the Go vector byte-for-byte, so the workaround was deleted and the golden test now
            # compares the crate's encoder with `GOLDEN_SEC1`.
            #
            # Both halves are asserted: the crate's encoder is used, and no hand-written DER has
            # crept back. The second half is the one that would have passed the previous wording
            # while reintroducing the risk.
            "to_sec1_der()" in warp_register
            and "sec1_der_p256" not in warp_register
            and "der_tlv" not in warp_register
            and "sec1_matches_go_byte_for_byte" in warp_register
            and "encoded, GOLDEN_SEC1" in warp_register,
        ),
        # W-2 / handbook §18.2. Four groups, each failing for its own reason: the archive member
        # three scripts must agree on, the boundary rule over *every* file of the subsystem, the
        # sidecar's own lifecycle assertions, and the ADRs this handbook's steps introduced.
        (
            "the WARP sidecar is the Xray the bundle already ships, and nothing requires another",
            # Rule §22.20 and handbook §20.1, restated by `ADR-0203`/`ADR-0207`: the emergency channel
            # needs a binary that is in the archive, and Xray is that binary for both transports.
            # One member, four places — `xtask package` stages it, the archivist and the bundle
            # verifier require it, the installers and `run-package` resolve it — and the removal of
            # the second engine is the absence this asserts, because a leftover fetch would ship a
            # binary nothing in the product can start.
            '"xray.exe"' in xtask_src
            and '"bin/xray"' in archive_release
            and '"bin/xray"' in verify_release
            and "bin/xray" in install_sh
            and 'bin\\xray.exe' in install_ps1
            and "NEKOTUI_XRAY" in install_sh
            and "NEKOTUI_XRAY" in install_ps1
            and "bin/xray" in run_package
            and 'bin\\xray.exe' in run_package_ps1
            and "NEKOTUI_XRAY" in run_package
            and "NEKOTUI_XRAY" in run_package_ps1
            and "usque" not in xtask_src.lower(),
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
            and "both_renderers_name_the_xray_engine" in warp_spec
            and "an_attempt_and_a_profile_that_disagree_are_refused" in warp_spec
            # Readiness is not `Up` (rule §22.18): the engine answers "bound", the probe answers
            # "tunnelled", and the module docs must keep the two apart.
            and "readiness is not up" in warp_engine.lower()
            and "only_on_and_plus_are_a_tunnel" in warp_probe
            and "a_body_without_a_warp_line_is_an_error_and_not_off" in warp_probe
            # One engine for both transports: the dispatch has no second arm left (`ADR-0207`).
            and "WarpEngineKind::Usque" not in warp_spec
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
            "the removed WARP engine is recorded as superseded, not silently dropped (ADR-0207)",
            # `ADR-0207` is the record of the removal, and the two ADRs it replaces have to point at
            # it: a reader who opens `ADR-0078` or `ADR-0099` and finds an unchanged `Accepted` would
            # implement a contract no build still has. `ADR-0203`'s rollback is likewise marked
            # completed. Asserted as text because the links are the whole value of an ADR chain.
            (
                ROOT
                / "docs/adr/ADR-0207-one-warp-engine-and-it-is-the-xray-the-bundle-already-ships.md"
            ).exists()
            and "ADR-0207"
            in (ROOT / "docs/adr/ADR-0078-warp-account-is-ten-measured-fields.md").read_text(
                encoding="utf-8"
            )
            and "superseded in part"
            in (ROOT / "docs/adr/ADR-0078-warp-account-is-ten-measured-fields.md")
            .read_text(encoding="utf-8")
            .lower()
            and "**Status:** **Superseded**"
            in (
                ROOT
                / "docs/adr/ADR-0099-a-transport-chooses-the-engine-and-the-engine-is-a-property-of-a-profile.md"
            ).read_text(encoding="utf-8")
            and "ADR-0207"
            in (
                ROOT
                / "docs/adr/ADR-0099-a-transport-chooses-the-engine-and-the-engine-is-a-property-of-a-profile.md"
            ).read_text(encoding="utf-8")
            and "Completed (iteration 76, `ADR-0207`)"
            in (
                ROOT
                / "docs/adr/ADR-0203-masque-rides-the-xray-sidecar-and-its-tls-name-is-a-setting.md"
            ).read_text(encoding="utf-8"),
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
            "WARP is reachable from the shell and the keys (ADR-0117)",
            # The surface after the pivot: four routes, five CLI verbs, the lowercase `w` group key,
            # and no second catalogue anywhere. Asserted as text because a route that exists only in
            # the client is a `404` that reads like a missing feature rather than a bug.
            #
            # **Repointed by `ADR-0117`/`ADR-0118` (iteration 39).** The toggle/ensure/profile-use
            # routes and the `Event::WarpStateChanged` arm died with the subsystem they drove: a WARP
            # node is an ordinary `servers` row, so connecting, testing and deleting it are the
            # ordinary API. The deleted names are asserted **absent**, because a revert that put
            # `/v1/warp/up` or the snapshot event back would otherwise pass silently.
            (ROOT / "bins/nekotui/src/warp.rs").exists()
            and "WARP_STATUS_PATH" in read("crates/neko-api/src/wire.rs")
            and "WARP_ACQUIRE_PATH" in read("crates/neko-api/src/wire.rs")
            and "WARP_FORGET_PATH" in read("crates/neko-api/src/wire.rs")
            and "pub async fn warp_profile_add_generated"
            in read_control_app()
            and "KeyCode::Char('w') => Some(Action::WarpGroup)" in read("crates/neko-tui/src/input.rs")
            and "Action::WarpWindow" not in read("crates/neko-tui/src/input.rs")
            and "WARP_PROFILES_PATH" not in read("crates/neko-api/src/wire.rs")
            # The route *constants* are counted rather than one name being looked for, because a
            # doc comment may legitimately mention a retired path (this file's own does) while a
            # registered route may not. Ten is the whole surface since `ADR-0217`: read, setup,
            # acquire, forget, devices read/add, device delete, endpoints, scan, scan cancel,
            # accept. The five original ones are named beside the count.
            and "WARP_DEVICES_PATH" in read("crates/neko-api/src/wire.rs")
            and "WARP_SCAN_PATH" in read("crates/neko-api/src/wire.rs")
            and "WARP_ACCEPT_ENDPOINT_PATH" in read("crates/neko-api/src/wire.rs")
            and len(
                re.findall(
                    r"pub const WARP_\w+_PATH",
                    read("crates/neko-api/src/wire.rs"),
                )
            )
            == 10
            and "Event::WarpStateChanged" not in read("crates/neko-tui/src/app.rs")
            and "WarpSnapshot" not in read("crates/neko-api/src/wire.rs")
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
            "WARP is part of the product, not a cargo feature (ADR-0254)",
            # `ADR-0084` put the subsystem behind a `warp` feature, `ADR-0105` turned it on by default,
            # and iteration 100 removed the switch: 275 `#[cfg]` attributes and eight manifests were
            # paid for by every build, while no CI job ever built the off configuration. The product
            # needs WARP, so the honest representation is an ordinary module and ordinary dependencies.
            # The guard is the inverse of the one it replaces: reintroducing the flag anywhere is the
            # regression now.
            all(
                "warp = [" not in read(manifest) and 'default = ["warp"]' not in read(manifest)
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
            and "p256 = { workspace = true }" in read("crates/neko-runtime/Cargo.toml")
            and "x25519-dalek = { workspace = true }" in read("crates/neko-runtime/Cargo.toml")
            and "pub mod warp;" in read("crates/neko-domain/src/lib.rs")
            and "pub mod warp;" in read("crates/neko-runtime/src/lib.rs")
            and "pub mod warp;" in read("crates/neko-control/src/lib.rs")
            and "mod warp;" in read("crates/neko-store/src/lib.rs")
            and "--features warp" not in read("justfile")
            # No source file may carry the attribute again. `first` is filled by the loop below;
            # a comprehension over the whole tree is the part that cannot rot into a file list.
            and not any(
                'feature = "warp"' in path.read_text(encoding="utf-8", errors="replace")
                for root in ("crates", "bins", "tools")
                for path in (ROOT / root).rglob("*.rs")
            ),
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
            "`forget` takes the group, its nodes and the previous model's files (ADR-0117)",
            # §22.11 in the shape the new model gives it: the credentials live **inside the node
            # rows**, so forgetting the material means deleting the rows — and the two places the
            # previous model kept them in (`account.json` and `warp/profiles/`) go with them.
            #
            # **Repointed by `ADR-0117` (iteration 39).** The old guard pinned an ordering: `forget`
            # had to ask the engine to republish before reading the snapshot it had just invalidated,
            # because `registered` was composed from the file. There is no snapshot to read and no
            # file to compose from, so what replaces it is the stronger statement that a `forget`
            # which reports success has nothing left behind — asserted on the text **and** on the
            # test that proves it, because the text can be satisfied by a comment.
            "pub async fn forget(&self) -> Result<usize, PublicError>" in warp_control
            and "self.accounts.remove()" in warp_control
            and "std::fs::remove_dir_all(self.profiles.dir())" in warp_control
            and "delete_group(group.id, group.revision)" in warp_control
            and "forget_removes_the_group_and_the_legacy_files" in warp_slice,
        ),
        (
            "the WARP state row can hold no secret, and the fold retires it (rule §22.11)",
            # Asserted against the SQL rather than against the code that writes it: a later migration
            # that added a `token` column would otherwise ship into every backup silently.
            #
            # **Repointed by `ADR-0117` (iteration 39).** The table is now read by **nobody** — the
            # fold drops it, because every fact it carried is either derived (the phase) or gone with
            # the model (the slot, the previous Primary, the last probe). The guard keeps its SQL half
            # unchanged and gains the half that says the table is retired rather than left behind.
            "CREATE TABLE IF NOT EXISTS warp_state" in warp_migration
            and "CHECK(id = 1)" in warp_migration
            and "MIGRATION_12" in migrations
            and schema_step_is_current(migrations)
            and all(
                secret not in warp_migration.lower()
                for secret in ("access_token", "private_key", "license", "password")
            )
            and "upgrading_a_v11_database_creates_the_warp_state_row_without_a_secret" in migrations
            and "pub(crate) fn drop_warp_state_table(" in warp_store
            and "warp_drop_state_table" in warp_control,
        ),
        (
            "the WARP node is written in one place, self-contained (ADR-0117)",
            # **Repointed by `ADR-0117` (iteration 39).** The contract machinery is gone; the one
            # writer is `insert_warp_node`, reached through the actor message and the acquire
            # surface's `write_node`, and the fold writes the same shape for old installations — from
            # a table this module is also the only reader of.
            "pub(crate) fn insert_warp_node(" in read("crates/neko-store/src/warp.rs")
            and "WarpInsertNode" in read("crates/neko-store/src/actor.rs")
            and "pub async fn warp_insert_node(" in read("crates/neko-store/src/actor.rs")
            and "async fn write_node(" in read("crates/neko-control/src/warp.rs")
            and "fn spec_from_secrets(" in read("crates/neko-control/src/warp.rs")
            and "fn fold_warp_node(" in read("crates/neko-store/src/warp.rs")
            and "pub async fn fold(" in read("crates/neko-control/src/warp.rs")
            and "fn read_legacy_warp_profiles(" in read("crates/neko-store/src/warp.rs"),
        ),
        (
            "the sidecar layer cannot move the Primary at all (rule §22.16, strengthened by ADR-0117)",
            # **Repointed by `ADR-0117` (iteration 39).** The rule was an *ordering* — restore the
            # Primary before stopping the sidecar — and it needed asserting because a `down` that
            # stopped the engine first would still type-check. There is no `down` any more: the
            # sidecar layer starts and stops loopback processes and knows nothing about the plan, so
            # the ordering cannot be got wrong. The invariant is kept in its **stronger** form — the
            # control file must not name either Primary verb — because "cannot be got wrong" is what
            # the old guard was buying, and a later edit that reached for `connect_primary` from here
            # would put the hazard straight back.
            #
            # Asserted as the absence of a **definition**, not of the word: `up_spec`'s own doc names
            # `AppService::connect_primary` to explain why it is idempotent, and a guard that forbade
            # the word would forbid the explanation.
            "fn connect_primary(" not in warp_control
            and "fn disconnect_primary(" not in warp_control
            and "impl PrimarySwitch" not in warp_control
            and "async fn retain(" in warp_control
            and "async fn stop_running(" in warp_control,
        ),
        (
            "the acquire surface is written against handles, not against the runtime",
            # `ADR-0080` decision 1, kept in the shape the pivot left it. The two seams existed so
            # the `w` sequence could be driven without a runtime; the sequence is gone, and what
            # replaced it is an acquire path that takes a database, two resolvers and a config — no
            # `RuntimeHandle` anywhere — which is why `warp_slice` drives the whole of it
            # hermetically, and why the sidecar actor's own refusals are asserted there too.
            "pub struct WarpAcquire" in warp_control
            and "RuntimeHandle" not in warp_control
            and "fn warp_acquire(&self) -> WarpAcquire" in app_service
            and "WarpAcquire::new(" in warp_slice,
        ),
        (
            "the coordinator names no WARP engine of its own (rule §22.15, ADR-0207)",
            # The sidecar's path in the TUN rule used to be the coordinator's one line of WARP.
            # Since `ADR-0203` the sidecar **is** Xray, whose path is already pushed as the auxiliary
            # backend, so the honest statement is now an absence: no engine resolver parameter, no
            # second push, and no engine name for a branch to key on. A change that reintroduces one
            # is an ADR, not a detail.
            "runtime_process_paths.push(info.path.to_string_lossy().into_owned());" in coordinator
            and "UsqueInfo" not in coordinator
            and "usque" not in coordinator.lower(),
        ),
        (
            "the warp_slice suite pins the acquire surface (ADR-0117)",
            # **Repointed by `ADR-0117` (iteration 39).** The suite's catalogue tests (`w` primary
            # walk, `up`/healing, active-profile removal, doctor) died with the flow they drove; what
            # must survive is the acquire-and-fold proof and the refusals that still exist. The old
            # names are asserted **absent**: a revert that re-created the catalogue flow would fail
            # here rather than pass silently.
            "an_imported_file_becomes_a_self_contained_node_row" in warp_slice
            and "an_import_that_is_not_warp_creates_nothing" in warp_slice
            and "importing_the_same_file_twice_updates_one_row" in warp_slice
            and "the_fold_turns_the_legacy_account_into_a_node" in warp_slice
            and "a_node_whose_engine_is_missing_is_refused_by_name" in warp_slice
            and "up_creates_the_row_once_and_heals_a_deleted_one" not in warp_slice
            and "two_profiles_get_two_rows_on_two_ports" not in warp_slice
            and "the_w_key_walks_primary_a_to_warp_and_back" not in warp_slice
            and "forget_publishes_the_deletion_before_reading_its_own_snapshot" not in warp_slice
            and "doctor_names_the_first_missing_thing" not in warp_slice,
        ),
        (
            "no sidecar failure can move the Primary (rule §22.17, strengthened by ADR-0117)",
            # The rule was that `Failed` never moves the Primary. The subsystem that had a `Failed`
            # state is gone, and what is left is the same stronger statement as the §22.16 guard
            # above: the code that owns a sidecar has no way to touch the plan at all, so a probe
            # that does not tunnel cannot reach the user's connection even in principle. The failure
            # it *can* produce is named, because a refusal nobody can read is the other half of the
            # same rule.
            "fn connect_primary(" not in warp_control
            and "fn up_spec<'a>" in warp_control
            and "ErrorCode::WarpUnreachable" in warp_control,
        ),
        (
            "the upstream table is a linted table and not a free list",
            "every_candidate_satisfies_the_upstream_policy" in dns_presets
            and "CANDIDATES" in dns_presets
            and "udp://" not in dns_presets.split("fn every_candidate_satisfies_the_upstream_policy")[0],
        ),
        (
            "the two tier keys are distinct and the resolver's is on shift+h",
            "KeyCode::Char('z') => Some(Action::Zapret)" in tui_input
            and "KeyCode::Char('H') => Some(Action::Dns)" in tui_input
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
            #
            # **Repointed by `ADR-0117` (iteration 39).** The predicate takes the whole group now
            # rather than its name: the label is the identity, so a user who renames the group keeps
            # the hide, the pin and the `a` key.
            and "self.warp_hidden && is_warp_group(&self.groups[index])"
            in read("crates/neko-tui/src/state.rs")
            and "group.warp_label" in read("crates/neko-tui/src/state.rs")
            and "fn group_order" in read("crates/neko-tui/src/state.rs")
            # The hide is the session's and survives a catalogue refresh, which is the property the old
            # derivation needed a reconcile for and the filter gets for free. Asserted as its own test
            # name, because a regression here would be silent: the group would simply reappear.
            and "the_hide_survives_a_catalogue_refresh" in read("crates/neko-tui/src/state.rs")
            # …and the label, not the name, is what the predicate answers on. Asserted together with
            # its own test name, because either half alone is satisfiable by accident.
            and "the_label_is_the_identity_and_the_name_is_not" in read("crates/neko-tui/src/state.rs"),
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
            and "fn warp_add_next_field" in read("crates/neko-tui/src/app.rs")
            and "mod warp_add_navigation_tests" in read("crates/neko-tui/src/app.rs")
            # The WARP panel only generates: no source arm and no path row (`ADR-0217`).
            and "path: String::new()" not in read("crates/neko-tui/src/reducer.rs"),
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
            "a WARP profile publishes an ordinary node and the group is that node's group (ADR-0112, superseded by ADR-0117)",
            # **Repointed by `ADR-0117` (iteration 39).** One profile, one row, remains true - but the
            # row is now self-contained, so the assertions are about the two spec types and the
            # round trip, not about the pivot's slot machinery (folded away with the catalogue).
            (ROOT / "docs/adr/ADR-0112-a-warp-profile-publishes-an-ordinary-node-and-the-group-is-that-node-s-group.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0112-a-warp-profile-publishes-an-ordinary-node-and-the-group-is-that-node-s-group.md")
            and "Superseded by `ADR-0117`"
            in read("docs/adr/ADR-0112-a-warp-profile-publishes-an-ordinary-node-and-the-group-is-that-node-s-group.md")
            and "Wg(WgWarpSpec)," in read("crates/neko-domain/src/server.rs")
            and "Masque(MasqueWarpSpec)," in read("crates/neko-domain/src/server.rs")
            # Repointed by `ADR-0203` (iteration 74) and `ADR-0236` (iteration 88): the three badges
            # became two protocol labels (`WG`, `MASQUE`) and the engine suffix is composed, without
            # becoming three engines; the test name says so.
            and "the_two_warp_protocol_labels_are_wg_and_masque" in read("crates/neko-domain/src/server.rs")
            and "the_node_round_trips_through_its_wire_form" in read("crates/neko-domain/src/server.rs")
            # The machinery the pivot was built from is gone, not hidden.
            and "WarpRowRequest" not in read("crates/neko-store/src/warp.rs")
            and "ensure_row_for" not in read("crates/neko-store/src/warp.rs")
            and "the_warp_group_is_pinned_to_the_front_of_the_walk" in read("crates/neko-tui/src/state.rs")
            and "tunnel_creation_is_scoped_by_the_selected_group" in read("crates/neko-tui/src/reducer.rs"),
        ),
        (
            "a WARP node is the tunnel and the group stays dumb (ADR-0113, superseded by ADR-0117)",
            # **Repointed by `ADR-0117` (iteration 39).** The node is still the tunnel, but it now
            # carries its credentials, so the plan cannot read a sidecar address out of the spec:
            # the compiler refuses an unbridged node and the caller bridges it.
            (ROOT / "docs/adr/ADR-0113-a-warp-node-is-the-tunnel-and-the-group-stays-dumb.md").is_file()
            and "**Status:** Accepted"
            in read("docs/adr/ADR-0113-a-warp-node-is-the-tunnel-and-the-group-stays-dumb.md")
            and "Superseded by `ADR-0117`"
            in read("docs/adr/ADR-0113-a-warp-node-is-the-tunnel-and-the-group-stays-dumb.md")
            and "pub struct WgWarpSpec {" in read("crates/neko-domain/src/warp_node.rs")
            and "pub struct MasqueWarpSpec {" in read("crates/neko-domain/src/warp_node.rs")
            and "Self::Wg(v) => &v.tunnel," in read("crates/neko-domain/src/server.rs")
            and "WarpNodeSpec" not in read("crates/neko-domain/src/server.rs")
            and "sidecar_endpoint" not in read("crates/neko-domain/src/server.rs")
            # The data plane: the compiler refuses an unbridged node; the caller bridges.
            and "a sidecar node must be bridged" in read("crates/neko-runtime/src/singbox/compiler.rs")
            and "warp_socks_port" in read("crates/neko-runtime/src/tester.rs")
            and '"server":v.sidecar.host' not in read("crates/neko-runtime/src/singbox/compiler.rs")
            and "fn secrets_from_spec" in read("crates/neko-control/src/warp.rs")
            and "neko_runtime::synthetic_socks_spec(&stored.spec, port)" in read_control_app()
            # A `WGx`/`MASQUEx` node has no share-link form, so `y`/`Y` copy nothing. Repointed by
            # `ADR-0203`: `Masque` joined the arm when MASQUE moved to Xray; `ADR-0236` collapsed the
            # two spellings into one variant.
            and "ServerSpec::Awg(_) | ServerSpec::Wg(_) | ServerSpec::Masque(_) | ServerSpec::Mieru(_) => {"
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
            "an old WARP installation folds into self-contained nodes (ADR-0115, superseded by ADR-0117)",
            # **Repointed by `ADR-0117` (iteration 39).** The heal-not-refuse contract is gone with
            # the profile-key namespace; what an old installation gets instead is the fold - a
            # one-shot migration that writes the secrets into `spec_json` and drops the catalogue.
            (ROOT / "docs/adr/ADR-0115-a-row-under-the-warp-key-is-healed-not-refused.md").is_file()
            and "**Статус:** принято" in read("docs/adr/ADR-0115-a-row-under-the-warp-key-is-healed-not-refused.md")
            and "Superseded by `ADR-0117`" in read("docs/adr/ADR-0115-a-row-under-the-warp-key-is-healed-not-refused.md")
            and "fn fold_warp_node(" in read("crates/neko-store/src/warp.rs")
            and "drop_warp_profiles_table" in read("crates/neko-store/src/warp.rs")
            and "pub async fn fold(" in read("crates/neko-control/src/warp.rs")
            and "a WARP row is not a WARP node" not in read("crates/neko-store/src/warp.rs")
            and "upgrade_tests" not in read("crates/neko-store/src/warp.rs"),
        ),
        (
            "the obsolete WARP catalogue modal is removed while tunnel creation remains (ADR-0116)",
            (ROOT / "docs/adr/ADR-0116-the-warp-group-has-no-secondary-profile-catalogue.md").is_file()
            and "**Статус:** принято" in read("docs/adr/ADR-0116-the-warp-group-has-no-secondary-profile-catalogue.md")
            and "only_the_lowercase_warp_group_key_is_registered" in read("crates/neko-tui/src/input.rs")
            and "Action::WarpWindow" not in read("crates/neko-tui/src/action.rs")
            and "ModalState::WarpRemoveConfirm" not in read("crates/neko-tui/src/state.rs")
            and "WarpAdd" in read("crates/neko-tui/src/state.rs")
            and "ProcessIdentity::inspect(child_pid)" in read("crates/neko-runtime/src/sidecar/process.rs")
            and "a_busy_port_does_not_sweep_the_existing_sidecar_files"
            in read("crates/neko-runtime/src/sidecar/process.rs")
            and "recorded.pid, child_pid" in read("crates/neko-runtime/src/sidecar/process.rs"),
        ),
        (
            "shifted AUX digits are accepted across terminals and replace runtime-owned listeners",
            # Shifted digits arrive as either punctuation or digit+SHIFT. Once handled, an already
            # applied runtime listener is known to belong to us and must not be misclassified by the
            # separate Zapret container lookup.
            "shifted_aux_digits_accept_both_terminal_encodings" in read("crates/neko-tui/src/input.rs")
            and "runtime_owns_applied_port" in read_control_app()
            and "runtime_owns_applied_port(&current.applied.connections, target)"
            in read_control_app()
            and "a_runtime_owned_aux_port_does_not_need_the_zapret_lookup"
            in read_control_app()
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


def check_chain_invariants() -> None:
    """Chain-mode invariants from the implementation handbook (iteration 43).

    R14: the TUN bridge port is a function of the block base, and the literal 2208 is defined once,
    in `neko-domain/src/ports.rs`. R12: the chain protocol policy is one function. The check is
    textual and deliberately coarse; the unit tests in those files are the real evidence.
    """
    offenders: list[str] = []
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        rel = path.relative_to(ROOT).as_posix()
        if rel == "crates/neko-domain/src/ports.rs":
            continue
        text = path.read_text(encoding="utf-8")
        if re.search(r"\b2208\b", text) or "TUN_BRIDGE_PORT" in text:
            offenders.append(rel)
    require(
        "chain: the TUN bridge literal 2208 lives only in neko-domain ports (R14)",
        not offenders,
        f"literal or old constant outside ports.rs: {offenders}",
    )

    chain_user = [
        p.relative_to(ROOT).as_posix()
        for p in sorted((ROOT / "crates").rglob("*.rs"))
        if "pub const CHAIN_USER" in p.read_text(encoding="utf-8")
    ]
    require(
        "chain: CHAIN_USER is defined exactly once",
        chain_user == ["crates/neko-domain/src/chain.rs"],
        f"found in {chain_user}",
    )

    # `ADR-0239`/`R2` (iteration 89): the third level names its parent by **port**, and a plan
    # without chain intent carries none. The failure mode is a silent direct listener on the
    # third-level run, so the two halves are asserted together: the field must exist and be optional
    # in serde, and `normalize` must drop it when the session is gone.
    runtime_source = (ROOT / "crates/neko-domain/src/runtime.rs").read_text(encoding="utf-8")
    require(
        "chain: a third-level member names its parent by port (ADR-0239)",
        re.search(r"pub parent_port:\s*Option<u16>", runtime_source) is not None
        and "#[serde(default" in runtime_source,
        "`RuntimeConnection::parent_port` is missing or is not optional in serde",
    )
    normalize = runtime_source.split("pub fn normalize", 1)[-1]
    normalize = normalize.split("/// The AUX port the TUN exits through", 1)[0]
    require(
        "chain: a plan without chain intent keeps no third level (R2)",
        "self.chain.is_none()" in normalize
        and "retain(|conn| conn.parent_port.is_none())" in normalize,
        "`normalize` no longer drops third-level members when intent is absent",
    )

    domain_chain = (ROOT / "crates/neko-domain/src/chain.rs").read_text(encoding="utf-8")
    require(
        "chain: the snapshot's third level is optional (ADR-0237)",
        re.search(
            r"#\[serde\(default\)\]\s*\n\s*pub mega: Vec<ChainMegaMember>",
            domain_chain,
        )
        is not None,
        "`ChainSnapshot::mega` is missing its `#[serde(default)]`",
    )

    # `ADR-0240`/`ADR-0241`: the third level is a process of its own, so three places must know it —
    # the plan, the slot status, and the store's journal (which is what reaps an orphan after a crash).
    plan_source = (ROOT / "crates/neko-runtime/src/plan.rs").read_text(encoding="utf-8")
    require(
        "chain: the runtime plan carries the third level (ADR-0240)",
        "pub mega: Vec<SlotPlan>" in plan_source,
        "`RuntimePlan::mega` is missing",
    )
    require(
        "chain: the third level has its own slot state (ADR-0241)",
        re.search(r"#\[serde\(default\)\]\s*\n\s*pub mega: RuntimeStatus", runtime_source)
        is not None,
        "`SlotStates::mega` is missing or is not optional in serde",
    )
    compiler_source = (ROOT / "crates/neko-runtime/src/singbox/compiler.rs").read_text(
        encoding="utf-8"
    )
    require(
        "chain: the third level is one process per chain (ADR-0240)",
        "fn compile_mega(" in compiler_source
        and "pub mega_in_ports: HashMap<u16, u16>" in compiler_source
        and 'RuntimeSlot::Mega' in compiler_source,
        "the mega compiler or its internal-port input is missing",
    )
    journal_schema = (ROOT / "crates/neko-store/migrations/0031_runtime_journal_mega_slot.sql")
    require(
        "chain: the journal can hold several third-level rows (ADR-0240)",
        journal_schema.is_file()
        and "'mega'" in journal_schema.read_text(encoding="utf-8")
        and "PRIMARY KEY(slot, plan_hash)" in journal_schema.read_text(encoding="utf-8"),
        "the journal schema does not admit more than one `mega` row",
    )

    # `ADR-0242` (iteration 91): the third-level gesture is the daemon's decision, and the snapshot
    # can carry the third level. Three facts, because a route without a decision or a decision
    # without a way to reach it are both half a feature.
    control_app = (ROOT / "crates/neko-control/src/app.rs").read_text(encoding="utf-8")
    control_chain = (ROOT / "crates/neko-control/src/chain.rs").read_text(encoding="utf-8")
    api_wire = (ROOT / "crates/neko-api/src/wire.rs").read_text(encoding="utf-8")
    api_server = (ROOT / "crates/neko-api/src/server.rs").read_text(encoding="utf-8")
    require(
        "chain: the mega key is one daemon decision reached by one route (ADR-0242)",
        "pub async fn toggle_mega(" in control_app
        and "mega_key_intent(" in control_app
        and "fn check_mega_members" in control_chain
        and "mega_support(" in control_chain
        and 'pub const MEGA_PATH: &str = "/v1/runtime/mega";' in api_wire
        and "route(MEGA_PATH, post(toggle_mega))" in api_server,
        "the mega gesture, its policy or its route is missing",
    )
    require(
        "chain: a snapshot can carry the third level (ADR-0242)",
        'pub const LAYER_SCHEMA_VERSION: u32 = 3;' in (
            ROOT / "crates/neko-domain/src/layer.rs"
        ).read_text(encoding="utf-8")
        and re.search(
            r'#\[serde\(default, skip_serializing_if = "Vec::is_empty"\)\]\s*\n\s*pub mega: Vec<LayerMegaMember>',
            (ROOT / "crates/neko-domain/src/layer.rs").read_text(encoding="utf-8"),
        )
        is not None,
        "the layer schema is not 3 or it cannot carry `mega`",
    )

    # `ADR-0243` (iteration 92): the management mode is one key, one piece of state and one sentence
    # the footer paints. The three facts are asserted together because each alone is satisfiable by a
    # stub — a key with no mode, a mode with no state, or a badge with no channel — and the mode is
    # what makes the third level reachable from the product at all.
    tui_action = (ROOT / "crates/neko-tui/src/action.rs").read_text(encoding="utf-8")
    tui_input = (ROOT / "crates/neko-tui/src/input.rs").read_text(encoding="utf-8")
    tui_state = (ROOT / "crates/neko-tui/src/state.rs").read_text(encoding="utf-8")
    tui_chain = (ROOT / "crates/neko-tui/src/chain_view.rs").read_text(encoding="utf-8")
    require(
        "chain: the mega mode is one key over one channel and one badge (ADR-0243)",
        "MegaChainControl," in tui_action
        and '\n        "shift+m",' in tui_action
        and "KeyCode::Char('M') => Some(Action::MegaChainControl)," in tui_input
        and "pub mega_control: Option<MegaControl>," in tui_state
        and "pub fn reconcile_mega_control(" in tui_state
        and "pub fn mega_badge_text(parent_port: u16) -> String {" in tui_chain
        and '"MEGA-CHAIN MANAGEMENT MODE FOR :{parent_port} (Esc to exit)"' in tui_chain,
        "the key, its state, its reconcile or its badge text is missing",
    )
    require(
        "chain: the footer counts the third level and the map draws it (ADR-0243)",
        "Active { chains: usize, mega: usize }" in tui_chain
        and 'format!("CHAIN ACTIVE ({chains}+{mega})")' in tui_chain
        and "chain.mega.iter().map(|child| {" in tui_chain,
        "the footer count or the five-node map is missing",
    )

    policies = [
        p.relative_to(ROOT).as_posix()
        for p in sorted((ROOT / "crates").rglob("*.rs"))
        if re.search(r"^pub fn chain_support\(", p.read_text(encoding="utf-8"), re.M)
    ]
    require(
        "chain: the protocol policy is one function (R12)",
        policies == ["crates/neko-domain/src/chain.rs"],
        f"defined in {policies}",
    )

    # `CD-08`: a chain config never carries `domain_resolver` on a proxy outbound. The key is
    # legitimate elsewhere — the sing-box compiler sets it on ordinary outbounds, and `R5` keeps
    # that leak until after the release — so the check is scoped to the chain builder module, where
    # the only thing allowed to mention the key is the function that removes it. The second
    # assertion keeps the first from passing on a module that stopped mentioning the key at all.
    builder = ROOT / "crates/neko-runtime/src/chain.rs"
    producers = builder.read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
    # The **quoted** key, not the identifier: the function that removes it is named after it, and a
    # check that could not tell a name from a key would forbid the function it exists to require.
    producers_only = [
        line.strip() for line in producers.splitlines() if '"domain_resolver"' in line
    ]
    removals = [line for line in producers_only if ".remove(" in line]
    offenders = [line for line in producers_only if ".remove(" not in line]
    require(
        "chain: the builders never write `domain_resolver` (CD-08)",
        not offenders,
        f"a chain builder mentions the key outside a removal: {offenders}",
    )
    require(
        "chain: the removal itself is still there (CD-08)",
        len(removals) == 1,
        f"expected exactly one `.remove(\"domain_resolver\")`, found {len(removals)}",
    )

    # `R11`/`CD-21`: the chain session password reaches a config and nothing else. A `tracing` call
    # that names it is how it would leave the machine, and a redactor downstream is not a reason to
    # write it in the first place.
    leaky = [
        f"{path.relative_to(ROOT).as_posix()}:{number}"
        for path in sorted((ROOT / "crates").rglob("*.rs"))
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1)
        if "tracing::" in line and re.search(r"\bpassword\b", line, re.I)
    ]
    require(
        "chain: no tracing call mentions a password (R11)",
        not leaky,
        f"tracing calls naming a password: {leaky}",
    )

    # §9 makes chain logging **mandatory**: the events under one `tracing` target. Iteration 49
    # recorded that none of them existed, and the cost of that was measured — a live investigation of
    # the measurement path had to be done by reading sing-box's stderr. Two halves have to hold, and
    # either one alone is the failure mode this check exists for: every **name** is defined once
    # (so a rename cannot silently drop one), and every one of them is **emitted** from a call site (a
    # name nobody emits is exactly the state iteration 49 found). Iteration 56 added
    # `chain.upstream_restarted`: the applied plan's own upstream, not a WARP sidecar, stopped
    # answering and was re-applied (`ADR-0151`).
    log_events = {
        "CHAIN_LOG_INTENT_CHANGED": "chain.intent_changed",
        "CHAIN_LOG_APPLIED": "chain.applied",
        "CHAIN_LOG_REFUSED": "chain.refused",
        "CHAIN_LOG_PORT_RETRY": "chain.port_retry",
        "CHAIN_LOG_SIDECAR_RESTARTED": "chain.sidecar_restarted",
        "CHAIN_LOG_MEASURE_CANCELLED": "chain.measure_cancelled",
        "CHAIN_LOG_UPSTREAM_RESTARTED": "chain.upstream_restarted",
    }
    sources = {
        path.relative_to(ROOT).as_posix(): path.read_text(encoding="utf-8")
        for path in sorted((ROOT / "crates").rglob("*.rs"))
    }
    domain_chain = sources["crates/neko-domain/src/chain.rs"]
    missing_names = [
        name for name, literal in log_events.items() if f'"{literal}"' not in domain_chain
    ]
    require(
        "chain: every diagnostic name is defined once, in neko-domain",
        not missing_names,
        f"a name is missing from neko-domain/src/chain.rs: {missing_names}",
    )
    unemitted = [
        name
        for name in log_events
        if not any(
            name in text
            for rel, text in sources.items()
            if rel != "crates/neko-domain/src/chain.rs"
        )
    ]
    require(
        "chain: every §9 diagnostic is emitted from a call site",
        not unemitted,
        f"defined but never emitted: {unemitted}",
    )
    require(
        "chain: §9's event list is a single constant",
        "pub const CHAIN_LOG_EVENTS" in domain_chain,
        "CHAIN_LOG_EVENTS is missing, so the list has no single source",
    )


def check_layer_invariants() -> None:
    """Snapshot-layer invariants from the snapshot handbook (iteration 51, §16.7).

    Six facts, each of which is a rule the handbook states and none of which a unit test can hold on
    its own: a name that is defined once, a module that must not call a public mutator, a version
    pair, a schema number, an absence of I/O, and a capability constant that must stay closed until
    its gate does.
    """
    sources = {
        path.relative_to(ROOT).as_posix(): path.read_text(encoding="utf-8")
        for path in sorted((ROOT / "crates").rglob("*.rs"))
    }
    domain_layer = sources["crates/neko-domain/src/layer.rs"]
    control_layer = sources["crates/neko-control/src/layer.rs"]

    # 1. The nine diagnostic names are defined once, in the domain, and every one of them is emitted
    #    from a call site outside it. Both halves matter and either alone is the failure mode this
    #    check exists for: a name nobody emits is a diagnostic that does not exist.
    log_events = [
        "LAYER_LOG_CAPTURED",
        "LAYER_LOG_CAPTURE_REFUSED",
        "LAYER_LOG_PREVIEWED",
        "LAYER_LOG_RESTORE_STARTED",
        "LAYER_LOG_RESTORED",
        "LAYER_LOG_PARTIAL",
        "LAYER_LOG_ROLLED_BACK",
        "LAYER_LOG_RECOVERY_NEEDED",
        "LAYER_LOG_CANCELLED",
    ]
    missing = [name for name in log_events if f"pub const {name}" not in domain_layer]
    require(
        "layer: the diagnostic names are defined once, in neko-domain",
        not missing,
        f"missing from neko-domain/src/layer.rs: {missing}",
    )
    unemitted = [
        name
        for name in log_events
        if not any(
            name in text
            for rel, text in sources.items()
            if rel != "crates/neko-domain/src/layer.rs"
        )
    ]
    require(
        "layer: every diagnostic is emitted from a call site",
        not unemitted,
        f"defined but never emitted: {unemitted}",
    )
    require(
        "layer: the event list is a single constant",
        "pub const LAYER_LOG_EVENTS" in domain_layer,
        "LAYER_LOG_EVENTS is missing, so the list has no single source",
    )

    # 2. The restore transaction calls internal paths only (`F-04`, `§11.3`). The forbidden set is
    #    `G-2`'s list plus `ensure_primary`; the two positive assertions below keep the check from
    #    passing on a file that stopped calling anything at all.
    forbidden = [
        "connect_primary",
        "disconnect_primary",
        "toggle_aux",
        "toggle_lan",
        "toggle_tun",
        "set_chain",
        "stop_runtime",
        "set_system_proxy",
        "zapret_enable_at",
        "zapret_arm",
        "zapret_disable",
        "zapret_exit_down",
        "zapret_exit_lan",
        "enable_dns",
        "disable_dns",
        "ensure_primary",
    ]
    offenders = [name for name in forbidden if f"self.{name}(" in control_layer]
    require(
        "layer: the restore task calls no public mutator and never ensure_primary (F-04)",
        not offenders,
        f"calls found in neko-control/src/layer.rs: {offenders}",
    )
    require(
        "layer: the internal paths are still the ones it uses (F-04)",
        "self.apply_runtime(" in control_layer
        and "self.zapret_service()" in control_layer
        and "self.active_profile()" in control_layer,
        "the transaction no longer reaches the internal paths it is allowed to use",
    )
    # The sidecar prerequisite (`ADR-0112`): the connect paths ensure a WARP row's sidecar before
    # the apply, and the restore must do the same — this is the fact a snapshot of a WARP Primary
    # restored onto a stopped sidecar taught the hard way.
    require(
        "layer: the restore ensures the sidecar its plan needs (ADR-0112)",
        # Renamed by `ADR-0209`: the actor now serves WARP, AmneziaWG and an Xray-required AUX, so
        # the method names the node rather than one subsystem. The fact asserted is unchanged.
        "ensure_node_sidecar(" in control_layer
        and "plan_without_unserved(" in control_layer,
        "the transaction no longer ensures the sidecar before it applies",
    )

    # 3. `§10.3`: the minor version moved and the capability is declared, which is what a client
    #    reads before it shows the restore hint.
    #
    #    The pair moved once more in iteration 53: LAN sharing added `POST /v1/runtime/lan/set` and
    #    the `lan_share` capability without removing anything, so `api_minor` is `3` and both
    #    capabilities are declared (`ADR-0145`). A minor version and its capabilities move together —
    #    a client that reads the version to decide whether a route exists has to find the name it is
    #    looking for, and this check is what keeps the two halves from drifting apart.
    app = "\n".join(
        sources.get(path, "")
        for path in (
            "crates/neko-control/src/app.rs",
            "crates/neko-control/src/connect.rs",
            "crates/neko-control/src/dns.rs",
            "crates/neko-control/src/warp.rs",
            "crates/neko-control/src/warp/app.rs",
            "crates/neko-control/src/zapret.rs",
        )
    )
    require(
        "layer: api_minor is 3 and the `layer` and `lan_share` capabilities are declared (§10.3)",
        "api_minor: 3," in app
        and '"layer".into(),' in app
        and "neko_domain::CAP_LAN_SHARE.into()," in app,
        "neko-control/src/app.rs no longer declares the version and both capability halves",
    )

    # 4. `§6.1`: the schema step exists and is the current one. Parsed, not restated, since iteration
    #    21: the constant, the highest registered `MIGRATION_n` and its `.sql` file must agree. The
    #    last step that moved this was 26, the data-only lx repair (`ADR-0213`).
    migrations = sources["crates/neko-store/src/migrations.rs"]
    require(
        "layer: CURRENT_SCHEMA_VERSION names the highest registered step (§6.1, ADR-0169)",
        schema_step_is_current(migrations),
        "the schema version, the registered MIGRATION_n constants and the .sql files disagree",
    )

    # 5. `B-1`: the domain layer is pure. No runtime, no filesystem, no per-OS branch.
    #
    # Comments are stripped first, and that is not a loophole: the module's own header states the
    # rule it obeys ("no `tokio`, no per-OS branch"), and a check that forbade naming the rule would
    # make the documentation and the gate disagree. What is measured is the code.
    domain_code = "\n".join(
        line
        for line in domain_layer.splitlines()
        if not line.lstrip().startswith(("//", "*", "/*"))
    )
    impure = [
        token
        for token in ("tokio::", "std::fs", "cfg(target_os")
        if token in domain_code
    ]
    require(
        "layer: neko-domain/src/layer.rs stays pure (B-1)",
        not impure,
        f"found I/O or a platform branch in the domain layer: {impure}",
    )

    # 6. `G-2`: every public runtime mutator checks the gate. The runtime counterpart of this rule
    #    (`public_mutator_during_restore_is_busy`, §16.3) needs an engine to hold the transaction open,
    #    which this machine does not have; what can be asserted here is the rule itself, for all
    #    twenty-one, which is the part a future refactor would silently drop.
    #
    #    The body is delimited by the function's own closing brace at column 4 — a nested block is
    #    indented further, so the first `\n    }\n` after the signature is the end of the function.
    #
    #    **A mutator may also satisfy the rule by delegating to a gated helper**, which is how
    #    `set_lan`/`toggle_lan` work since iteration 53: both are one-line wrappers over `lan_move`,
    #    the single read-modify-write of `share_lan` (`R-02`), and `lan_move` is where the gate is
    #    taken. Requiring the literal token in every public body would have forced the check to be
    #    duplicated into two wrappers — and a duplicated check is exactly the kind of thing that gets
    #    dropped from one of them later. So the helper set is **derived, not listed**: any function in
    #    this file whose body takes the gate is a gated helper, and a public mutator passes by calling
    #    one. One hop only — a chain of delegations would make the rule unfalsifiable here.
    gated_helpers = {
        name
        for name in re.findall(r"\n    (?:pub(?:\(crate\))? )?async fn (\w+)\(", app)
        if "ensure_runtime_free" in _function_body(app, name)
    }
    mutators = [
        "connect_primary",
        "disconnect_primary",
        "toggle_aux",
        "toggle_mega",
        "set_lan",
        "toggle_lan",
        "toggle_tun",
        "set_system_proxy",
        "stop_runtime",
        "set_chain",
        "warp_setup",
        "warp_profile_add_generated",
        "warp_profile_add_import",
        "warp_forget",
        "zapret_enable",
        "zapret_arm",
        "zapret_enable_at",
        "zapret_exit_down",
        "zapret_exit_lan",
        "zapret_disable",
        "enable_dns",
        "disable_dns",
    ]
    ungated = []
    for name in mutators:
        signature = f"    pub async fn {name}("
        if app.find(signature) < 0:
            ungated.append(f"{name} (not found)")
            continue
        body = _function_body(app, name)
        delegates = [helper for helper in gated_helpers if f"self.{helper}(" in body]
        if "ensure_runtime_free" not in body and not delegates:
            ungated.append(name)
    require(
        "layer: every public runtime mutator checks the layer gate (G-2)",
        not ungated,
        f"mutators that neither check the gate nor delegate to one that does: {ungated}",
    )

    # 6. `§8.3`: each gate's value is a recorded decision, not a side effect of a refactor. The
    #    chain gate is **open** (`ADR-0142` — the owner's instruction after the first live restore,
    #    with the prerequisites wired and pinned); TUN-with-chain stays closed until the `S-TUN`
    #    spike. A further change to either value is a decision with a journal entry, so this check
    #    fails until that entry exists.
    require(
        "layer: RESTORE_CAPS carries the recorded gate values (§8.3, ADR-0142)",
        re.search(
            r"RESTORE_CAPS: RestoreCapabilities = RestoreCapabilities \{\s*"
            r"chain_restore: true,\s*tun_with_chain: false,\s*\}",
            control_layer,
        )
        is not None,
        "RESTORE_CAPS is missing or its gates moved without a decision record",
    )


def _is_test_module_file(rel: str) -> bool:
    """Whether a source file is an extracted test module rather than production code."""
    name = rel.rsplit("/", 1)[-1]
    return name == "tests.rs" or name.endswith("_tests.rs") or "/tests/" in rel


def check_lan_share_invariants() -> None:
    """LAN-share invariants from the implementation handbook (iteration 53, `HB` §12.3).

    Nine textual facts the handbook states and no unit test can hold on its own: a name that is
    defined once, a string that is built in one place, a function that is not called from the draw
    path, a mutation that has a single writer, and two pairs of numbers that must agree.

    The check is deliberately coarse and it is a **fuse, not a proof** — the handbook says so itself.
    The evidence is the test set in `HB` §5 and the manual matrix in `HB` §12.4. What this buys is
    that a later refactor which quietly moves one of these facts trips a red gate instead of shipping.
    """
    sources = {
        path.relative_to(ROOT).as_posix(): path.read_text(encoding="utf-8")
        for path in sorted(
            list((ROOT / "crates").rglob("*.rs")) + list((ROOT / "bins").rglob("*.rs"))
        )
        # Test bodies were inline when this check was written and `production()` cut them at the
        # module. Since iteration 100 they are their own files, so the same rule is applied to the
        # file list: a test may spell the string this check forbids, which is the point of a pin.
        if not _is_test_module_file(path.relative_to(ROOT).as_posix())
    }
    tui = {rel: text for rel, text in sources.items() if rel.startswith("crates/neko-tui/")}
    domain_lan = "crates/neko-domain/src/lan.rs"
    control_app = "crates/neko-control/src/app.rs"

    def production(text: str) -> str:
        """The code only: the test module is not the product, and neither is a comment.

        It matters here more than in `check_chain_invariants`: a *pinned-literal* test legitimately
        spells out the very string this check forbids in production — that is what makes it a pin —
        so a check that could not tell the test from the code would forbid the evidence it depends on.

        The cut is at the first test-gated **module**, not at the first `#[cfg(test)]` token. The tree
        carries inline `#[cfg(test)] fn`/`const`/`impl` helpers in five files, and a cut at the token
        would silently discard every line after one of them — turning this fuse off for the rest of
        that file without anything going red. A test module is what the convention puts last, so it is
        the boundary that is safe to cut at.
        """
        module = re.search(r"#\[cfg\(test\)\]\s*(?:pub(?:\(crate\))?\s*)?mod\s+\w+", text)
        body = text[: module.start()] if module else text
        return "\n".join(
            line for line in body.splitlines() if not line.lstrip().startswith("//")
        )

    # 1. `R-07`: the sharing URI is built by one function, and only there. Two halves, and either
    #    alone is the failure mode this check exists for — a builder nobody calls is dead code, and a
    #    second builder is two places that can disagree about the scheme.
    call_sites = sorted(
        rel for rel, text in sources.items() if re.search(r"(?<![\w])share_uri\(", production(text))
    )
    require(
        "lan share: `share_uri` is called only from the domain and the TUI (R-07)",
        all(rel == domain_lan or rel.startswith("crates/neko-tui/") for rel in call_sites)
        and domain_lan in call_sites,
        f"unexpected call sites: {[r for r in call_sites if not (r == domain_lan or r.startswith('crates/neko-tui/'))]}",
    )
    #    The scheme is centralized in `SHARE_SCHEME` so the spelling (`socks`/`socks5`) is one
    #    decision, and `share_uri` must build the wire string from it with the empty-userinfo `@`.
    domain_text = sources[domain_lan]
    require(
        "lan share: the scheme is one `SHARE_SCHEME` constant and `share_uri` builds `://@` from it (R-07)",
        "pub const SHARE_SCHEME" in domain_text and "{SHARE_SCHEME}://@" in domain_text,
        f"{domain_lan} must declare `SHARE_SCHEME` and build the URI from it with empty userinfo",
    )
    #    The *construction*, not the literal. `neko-import` legitimately carries `socks5?://` in its
    #    scheme tables — that is the importer recognising the scheme on the way **in**, which is the
    #    opposite direction from building one — so the check looks for the string being *assembled*.
    assemblers = sorted(
        rel
        for rel, text in sources.items()
        if rel != domain_lan
        and any(
            re.search(r'"socks5?://"', line)
            and any(
                marker in line
                for marker in ("format!", "concat!", "write!", ".push_str", ".to_string()", "+")
            )
            for line in production(text).splitlines()
        )
    )
    require(
        "lan share: no second place assembles a `socks://`/`socks5://` string (R-07)",
        not assemblers,
        f"a module other than {domain_lan} builds the URI: {assemblers}",
    )

    # 2. `R-09`: the capability name is one constant. A typo on either side of the wire would hide the
    #    whole feature silently — the daemon would announce a name the interface does not look for,
    #    or the interface would look for a name the daemon never announces — and neither would error.
    declared = sorted(rel for rel, text in sources.items() if '"lan_share"' in text)
    require(
        "lan share: the `lan_share` capability is defined once (R-09)",
        declared == [domain_lan],
        f"the literal appears in {declared}",
    )

    # 3. `R-05`: nothing on the Share path blocks the draw. `app.rs` as a whole cannot be asserted —
    #    the event loop lives there and `block_on` is how it lands its futures — so the rule is asked
    #    of the parts that are new: the two render modules, and every function whose name says it is
    #    part of this feature. A function added later under a Share name is covered without an edit.
    blocking: list[str] = []
    for rel, text in tui.items():
        if rel.endswith(("modal/share.rs", "qr.rs")) and "block_on" in production(text):
            blocking.append(rel)
        for name in re.findall(r"\bfn (\w*share\w*)\s*[<(]", text, re.I):
            if "block_on" in _function_body(text, name):
                blocking.append(f"{rel}::{name}")
    require(
        "lan share: nothing on the Share path blocks the draw (R-05)",
        not blocking,
        f"block_on inside the feature: {blocking}",
    )

    # 4. `R-05`, the other half: the interface is **sampled** in the key handler, never in the draw.
    #    `modal/mod.rs` is allowed to read `state.lan_interface` — that is the pre-existing `m` window
    #    address line, a field, and it does not match the call form this check looks for.
    draw_path = sorted(
        rel
        for rel, text in tui.items()
        if (rel.endswith("render.rs") or "/modal/" in rel)
        and re.search(r"lan_candidates\(|lan_interface\(", production(text))
    )
    require(
        "lan share: the draw path never samples an interface (R-05)",
        not draw_path,
        f"an interface enumeration is reachable from a frame: {draw_path}",
    )

    # 5. `R-06`: the route lookup is a fallback **inside one module**. It is the address of last
    #    resort, and a caller that reached for it directly would bypass the "only when enumeration
    #    failed" rule that `ADR-0053` states and the C8 fix implements.
    hint_sites = sorted(rel for rel, text in sources.items() if "route_hint" in text)
    require(
        "lan share: the route hint is read in one module (R-06)",
        hint_sites == ["crates/neko-platform/src/net.rs"],
        f"route_hint appears in {hint_sites}",
    )

    # 6. `R-02`: one writer. `share_lan` is a field on a plan the whole daemon reads, and the modal's
    #    whole correctness argument rests on the read-modify-write happening under one gate. A second
    #    assignment — anywhere, for any reason — breaks that argument silently, so this is asserted
    #    as a count and not as "the expected file mentions it".
    #    `(?![=>])` is what keeps a *comparison* and a *match guard* out of the count: the TUI's table
    #    renders the shared marker with `row.share_lan => "="`, which is a test of the field and a
    #    string in the same line, and reading it as a write would make the check unusable.
    writers = [
        (rel, line.strip())
        for rel, text in sources.items()
        for line in production(text).splitlines()
        if re.search(r"\.share_lan\s*=(?![=>])", line)
    ]
    require(
        "lan share: `share_lan` has exactly one writer (R-02)",
        len(writers) == 1 and writers[0][0] == control_app,
        f"expected one write in {control_app}, found {writers}",
    )
    require(
        "lan share: the single writer is the gated read-modify-write (R-02)",
        "connection.share_lan = target;" in _function_body(sources[control_app], "lan_move"),
        "the one assignment to share_lan moved out of lan_move",
    )

    # 7. `D-01`: the `m` window is the second door into the modal, and its footer is the only place
    #    the key is written down for a user who is already in that window. Losing the line would not
    #    break the key — it would make it undiscoverable, which is how the key came to be asked for.
    require(
        "lan share: the `m` window's footer still names the key (D-01)",
        any(
            re.search(r'let hint = "[^"]*n share[^"]*";', text) is not None
            for rel, text in sources.items()
            if rel.startswith("crates/neko-tui/src/modal/")
        ),
        "the connections window's footer no longer advertises `n share`",
    )

    # 8. The advertised version and the daemon's version are two numbers that must agree, and the
    #    number is **read**, not pinned: moving both together is a decision, moving one alone is the
    #    bug. A client that trusted the version and found the capability absent has no way to tell
    #    "not implemented" from "spelled differently".
    advertised = re.search(r"LAN_SHARE_API_MINOR: u32 = (\d+);", sources[domain_lan])
    announced = re.search(r"api_minor: (\d+),", sources[control_app])
    require(
        "lan share: the advertised minor version is the daemon's (R-09)",
        advertised is not None
        and announced is not None
        and advertised.group(1) == announced.group(1),
        f"LAN_SHARE_API_MINOR says {advertised and advertised.group(1)}, the daemon says "
        f"{announced and announced.group(1)}",
    )

    # 9. `D-10`, the one deliberate deviation from the handbook's sketch. The modal tells the user the
    #    code "needs 37×19"; the encoder, left to itself, picks the *smallest* version a payload fits
    #    and would draw a 25-module code for a short address — so the sentence the user reads would be
    #    false exactly when the terminal is too small for the size it names. The version is pinned so
    #    that the reserved geometry is the geometry drawn, for every address the product can produce.
    require(
        "lan share: the QR version is pinned to the size the modal names (D-10)",
        "const QR_VERSION: i16 = 4;" in sources["crates/neko-tui/src/qr.rs"]
        and "qrcode::Version::Normal(QR_VERSION)" in sources["crates/neko-tui/src/qr.rs"],
        "the QR is built at the encoder's choice, so a short address draws a code smaller than the "
        "41x21 the modal's own sentence promises",
    )

    # 10. `§8.2`'s lock order, and the deadlock it prevents: `layer_gate` is only ever `try_lock`ed
    #     and released at once, so a move that took `move_gate` **first** and then checked the snapshot
    #     gate would sit on the move gate for as long as a restore is running — and every other move
    #     would queue behind it instead of being told `RuntimeBusy`. The rule is a statement about
    #     line order, which is why it can be asserted here at all; the live counterpart
    #     (`lan_move_is_refused_during_restore`) needs a restore slow enough to hold the gate, which
    #     needs a stand.
    body = _function_body(sources[control_app], "lan_move")
    free_at = body.find("ensure_runtime_free")
    gate_at = body.find("move_gate.lock()")
    require(
        "lan share: the snapshot gate is checked before the move gate (HB §8.2)",
        free_at >= 0 and gate_at >= 0 and free_at < gate_at,
        "lan_move must call ensure_runtime_free() before taking move_gate, or a restore blocks "
        "every move instead of refusing one",
    )


def check_resync_invariants() -> None:
    """The raw tier's state across a rebuild from a bootstrap (`ADR-0148`).

    # The rule, and why it needs a fuse rather than only a test

    `UiState::from_bootstrap` is a complete-looking constructor whose `ZapretEngineSnapshot::default()`
    has `status: Idle`. That is a **claim** — "the tier is off" — and not an absence, so a caller that
    rebuilds the interface from a bootstrap without reading the raw tier back comes up lying about a
    container exit that is still steering: the virtual group is absent, the `z` control is white, and
    the next `z` reads the row, sees `running` and **stops a tier the user meant to start**.

    `BootstrapSnapshot` cannot answer the question: it is the coordinator's account of itself, and a
    container exit is not a coordinator slot. So the read-back has to happen, at every rebuild site,
    and the project names it once — `seed_after_bootstrap` — which is what makes it checkable.

    The unit test in `app.rs`'s `resync_tests` proves the arm that *was* wrong. This proves the set of
    arms, including ones that do not exist yet: a fourth rebuild site added without a read-back is one
    `from_bootstrap` more than it is a `seed_after_bootstrap`, and the counts below disagree.

    A **fuse, not a proof**, in the words `check_lan_share_invariants` already uses. The evidence is
    the test set; this is what keeps a later refactor from quietly deleting it.
    """
    tui_app = "crates/neko-tui/src/app.rs"
    text = read_file(tui_app)
    # Remove every `#[cfg(test)] mod ... { }` by its real range. The file keeps production functions
    # after the first test module (`apply_backend_event` is one), and truncating at the first
    # attribute silently drops them from the set this check is about.
    masked = strip_code(text)
    spans = test_module_spans(text, masked)
    skipped: set[int] = set()
    for start, end in spans:
        skipped.update(range(start - 1, end))
    body = "\n".join(
        line
        for index, line in enumerate(text.splitlines())
        if index not in skipped and not line.lstrip().startswith("//")
    )
    functions = _top_level_functions(body)

    # 1. The read-back exists, and it is the two reads a bootstrap cannot answer. Both halves, because
    #    they are two different facts about the machine that no bootstrap carries: which servers the
    #    applied connections point at, and what the raw tier is doing.
    seed = functions.get("seed_after_bootstrap", "")
    require(
        "resync: `seed_after_bootstrap` is the read-back, and it reads both halves a bootstrap omits",
        "resolve_runtime_servers(" in seed and "refresh_zapret_state(" in seed,
        f"{tui_app} must define `seed_after_bootstrap` as `resolve_runtime_servers` + "
        "`refresh_zapret_state`; a rebuild that skips either one reports a different machine than "
        "the one it is running on",
    )

    # 2. Every rebuild is paired with a read-back, counted **per function**. Per function and not
    #    globally because the global count is what a new arm inside an already-seeded function would
    #    preserve: `apply_backend_event` would still have three of each while one arm rebuilt alone.
    #
    #    `seed_after_bootstrap` itself is excluded, and the exclusion is the point rather than a
    #    convenience: it *is* the read-back, so it holds one call to itself-worth of the rule and no
    #    rebuild at all. Counting it would demand that the read-back rebuild something.
    unpaired = [
        f"{name}: {body.count('UiState::from_bootstrap(')} rebuild(s), "
        f"{body.count('seed_after_bootstrap(')} read-back(s)"
        for name, body in sorted(functions.items())
        if name != "seed_after_bootstrap"
        and body.count("UiState::from_bootstrap(") != body.count("seed_after_bootstrap(")
    ]
    require(
        "resync: every `from_bootstrap` rebuild is paired with a `seed_after_bootstrap` read-back",
        not unpaired,
        "a function rebuilds `UiState` from a bootstrap without reading the raw tier back — the "
        f"interface then reports the tier off over a container exit that is steering: {unpaired}",
    )

    # 3. The three sites `ADR-0148` names are still the three that rebuild. Named rather than counted
    #    so that a fourth site is a **deliberate** edit to this check — which is the moment the author
    #    is told it must go through `seed_after_bootstrap`.
    named = {"run_blocking", "apply_backend_event", "handle_modal_key"}
    guarded = {name for name, body in functions.items() if "UiState::from_bootstrap(" in body}
    require(
        "resync: the rebuild sites are the three `ADR-0148` names, all of them seeded",
        guarded == named,
        f"the set of functions rebuilding `UiState` from a bootstrap changed: {sorted(guarded)} "
        f"(`ADR-0148` names {sorted(named)}) — a fourth site must call `seed_after_bootstrap` and be "
        "added here",
    )

    # 4. And the ordering inside the arm that was wrong: the read-back comes **after** the rebuild.
    #    Seeding first would be overwritten one line later by `from_bootstrap`'s `Idle` default — a
    #    fix that reads as one and is not.
    arm = functions.get("apply_backend_event", "")
    rebuild_at = arm.find("*state = UiState::from_bootstrap(")
    seed_at = arm.find("seed_after_bootstrap(")
    require(
        "resync: the resync arm reads the raw tier back **after** it rebuilds the state",
        rebuild_at >= 0 and seed_at > rebuild_at,
        "the read-back must follow `*state = UiState::from_bootstrap(..)`; before it, the rebuild "
        "overwrites the read with the `Idle` default the whole rule exists to undo",
    )

    # 5. And the second entrance to the same hole (`ADR-0148`'s restore half): a finished **restore**
    #    moves the raw tier through the container placement, which writes the store row and emits no
    #    `ZapretEngineChanged`, while its preparation's stop *is* reported — so the one event that
    #    arrives says `Idle` over a tier the restore has already raised again. The arm must read the
    #    tier back for a restore, and after naming the kind, which is what makes the pairing visible.
    layer_at = arm.find("OperationKind::LayerRestore")
    restore_read_at = arm.find("refresh_zapret_state(", layer_at) if layer_at >= 0 else -1
    require(
        "resync: a finished restore reads the raw tier back (its zapret half emits no event)",
        layer_at >= 0 and restore_read_at > layer_at,
        "the `OperationFinished` arm must call `refresh_zapret_state` for a `LayerRestore`: the "
        "restore's zapret half is container-placement writes that emit no event, so the one event "
        "it produces (its preparation's stop) says `Idle` over a tier it has raised again",
    )


def check_layer_transaction_invariants() -> None:
    """A restore is one transaction: its outcome is decided by what it could not restore
    (`ADR-0149`).

    # The defect this fuse exists for

    A restore that raised **every** connection and **every** exit finished as an error. The line was
    *"snapshot restored in part: 3 connections and 1 zapret raised; skipped: none"* — printed red in
    the log and flashed red, over a transaction that had succeeded. "In part" and "skipped: none"
    cannot both be true, and the false half was the one the interface coloured.

    The cause is one branch: `skipped.is_empty() && warnings.is_empty()`. A **warning** is a fact
    about something the restore *did* raise (handbook §8.5); a **skip** is something it could not
    give. They are not two degrees of one thing, and folding them together turns every caveat into a
    failure. An error the user cannot act on costs them the signal, so the rule is: `skipped`
    decides, `warnings` describe.

    # And the second half: the transaction's own intermediates are not answers

    `zapret_prepare` stops every exit as the transaction's opening move, and the raise that follows
    is a container-placement write, which updates the store row and emits nothing (`ADR-0041`). The
    one event the window carries therefore says `Idle` over a tier the transaction is mid-way through
    raising — the reported "the control goes white and the group disappears for the whole restore".
    The hold is `restore_tier_hold`, and it is only ever read together with the transaction it
    belongs to.

    A **fuse, not a proof**: the evidence is the test set in `neko-control`'s `layer.rs` and
    `neko-tui`'s `app.rs`. This is what keeps a later refactor from quietly undoing it.
    """
    control = "crates/neko-control/src/layer.rs"
    state_rs = "crates/neko-tui/src/state.rs"
    control_text = read(control)
    control_fns = _top_level_functions(control_text)
    state_text = read(state_rs)

    # 1. The outcome is a value, and `skipped` alone decides it. `warnings.is_empty()` appearing in
    #    the deciding condition at all is the defect: it is what put a whole restore in the failure
    #    arm.
    outcome = control_fns.get("restore_outcome", "")
    require(
        "restore: the outcome is decided by `skipped` alone — a warning never makes it partial",
        "if !skipped.is_empty()" in outcome and "warnings.is_empty()" not in outcome,
        f"{control}'s `restore_outcome` must gate `complete` on `skipped` and nothing else; a "
        "warning is a fact about something the restore **did** raise, so folding it into the "
        "failure arm is what printed \"restored in part … skipped: none\" in red over a success",
    )

    # 2. `LayerPartial` belongs to the failure arm and nowhere else — which is the same rule seen
    #    from the caller: the success branch must not carry an error code.
    run = _function_body(control_text, "run_restore")
    complete_at = run.find("if outcome.complete {")
    else_at = run.find("} else {", complete_at)
    partial_at = run.find("ErrorCode::LayerPartial")
    require(
        "restore: `LayerPartial` is attached only when the transaction did not finish whole",
        complete_at >= 0 and 0 < else_at < partial_at,
        "`run_restore` must attach `ErrorCode::LayerPartial` in the `else` of `if outcome.complete` "
        "and nowhere before it; a success carrying an error code is a red line the user cannot act "
        "on",
    )

    # 3. A warning's sentence is written **once**, in the domain. The confirmation prints what the
    #    restore will do and the outcome prints what it did; two copies of the wording is how the
    #    two come to describe different problems.
    domain = read("crates/neko-domain/src/layer.rs")
    tui_warning_copies = [
        path.relative_to(ROOT).as_posix()
        for path in sorted((ROOT / "crates" / "neko-tui" / "src").rglob("*.rs"))
        if "fn warning_text" in path.read_text(encoding="utf-8")
    ]
    require(
        "restore: one wording for a warning, and it lives on `LayerWarning`",
        "pub fn text(&self) -> String" in domain and not tui_warning_copies,
        "a warning's sentence must be `LayerWarning::text` in neko-domain and nothing else; the "
        f"confirmation and the outcome print the same fact: {tui_warning_copies}",
    )

    # 4. The transaction's hold is read only together with the transaction. On its own it would be a
    #    claim that the tier is on, which is precisely the lie the hold exists to avoid saying in
    #    the other direction.
    enabled = _function_body(state_text, "zapret_enabled")
    require(
        "restore: the tier's hold is read only while the transaction that took it is running",
        "self.restore_tier_hold && self.layer_restore_running()" in enabled,
        f"{state_rs}'s `zapret_enabled` must consult `restore_tier_hold` together with "
        "`layer_restore_running()`; a hold that outlives its transaction claims the tier is on over "
        "a snapshot that leaves it off",
    )

    # 5. And it is taken where the transaction is first seen, from the tier's answer **as it stands
    #    then** — the answer the transaction has not touched yet — and dropped when it ends.
    upsert = _top_level_functions(read("crates/neko-tui/src/app.rs")).get("upsert_operation", "")
    require(
        "restore: the hold is taken when a restore opens and dropped when it closes",
        "OperationKind::LayerRestore" in upsert
        and "restore_tier_hold = state.zapret_enabled()" in upsert
        and "restore_tier_hold = false" in upsert,
        "`upsert_operation` must set `restore_tier_hold` from the tier's answer when a "
        "`LayerRestore` first appears and clear it when one leaves `Pending`/`Running`; taking it "
        "at the key instead would miss a restore another client started",
    )


def check_carrier_invariants() -> None:
    """The container carrier's load-bearing properties (iteration 55, `ADR-0150`).

    The product now **names** the carrier it talks to and may **start** it, so four things have to
    stay true as text. None of them is visible to the compiler, and each of them is a defect that was
    actually shipped or nearly shipped:

    * the product never rewrites the user's global docker configuration (`docker context use`), which
      would be a side effect of *asking a question*;
    * the runtime name has one reader, so the interface and the daemon cannot read one variable at
      two instants and disagree about which daemon holds the exits;
    * the wake is reached only from the modules the user drives — never from the layer restore, which
      would stall a transaction on a `colima start`;
    * every fixture that builds an `AppServiceConfig` pins its runtime, which is the fix for a real
      incident: the layer fixture's restore reached the developer's **live** daemon and deleted the
      exit they were using, because the ambient context happened to have nothing in it.

    The unit tests in `carrier.rs` and `zapret.rs` are the real evidence for the behaviour; these are
    the shapes that a refactor could quietly break.
    """
    carrier = "crates/neko-runtime/src/zapret/carrier.rs"
    rust = sorted((ROOT / "crates").rglob("*.rs")) + sorted((ROOT / "bins").rglob("*.rs"))
    sources = {
        p.relative_to(ROOT).as_posix(): p.read_text(encoding="utf-8")
        for p in rust
        if not _is_test_module_file(p.relative_to(ROOT).as_posix())
    }

    # `--context` is the pin; `context` as a subcommand is `docker context use`. The token is quoted
    # exactly, so a doc comment that *names* the command is not an offender.
    offenders = [rel for rel, text in sources.items() if '"context"' in text]
    require(
        "carrier: the product never runs `docker context` (ADR-0150)",
        not offenders,
        f"the subcommand token is spelled in {offenders}",
    )

    pins = [rel for rel, text in sources.items() if '"--context"' in text]
    require(
        "carrier: the context is pinned in exactly one place",
        pins == [carrier],
        f"`--context` is spelled in {pins}",
    )

    readers = [rel for rel, text in sources.items() if '"NEKOTUI_CTR_RUNTIME"' in text]
    require(
        "carrier: NEKOTUI_CTR_RUNTIME is read in exactly one place",
        readers == [carrier],
        f"the variable is read in {readers}",
    )

    callers = sorted(
        rel
        for rel, text in sources.items()
        if re.search(r"\bensure_(daemon|carrier)\b", text) is not None
    )
    # `auto_layer.rs` joined this list in iteration 63 (`ADR-0166`), and the property the check
    # exists for is unchanged: **the restore transaction never wakes the carrier**, because a
    # `colima start` inside it would stall a transaction on a virtual machine. The startup restore is
    # not the transaction — it waits for the carrier with a backoff *before* opening one, which is the
    # separation that keeps the transaction stall-free, so the new caller is exactly the shape the
    # rule wants rather than an exception to it. `layer.rs`, which holds `run_restore`, is absent from
    # the list and must stay absent.
    require(
        "carrier: the wake is reached only from `exit_up_with`, `zapret_arm` and the startup "
        "restore's pre-transaction wait (ADR-0150, ADR-0166)",
        # Iteration 100 moved `AppService`'s zapret methods out of `app.rs` into `zapret.rs`, so the
        # wake no longer appears in `app.rs` at all. The rule this asserts is unchanged: the restore
        # transaction (`layer.rs`) is not in the list and must stay out.
        callers
        == [
            "crates/neko-control/src/auto_layer.rs",
            "crates/neko-control/src/zapret.rs",
            carrier,
        ],
        f"the wake is named in {callers}",
    )
    require(
        "carrier: the restore transaction itself never wakes the carrier (ADR-0150)",
        "ensure_carrier" not in sources["crates/neko-control/src/layer.rs"]
        and "ensure_daemon" not in sources["crates/neko-control/src/layer.rs"],
        "neko-control/src/layer.rs must not wake the carrier: the startup restore waits before the "
        "transaction opens, and a wake inside it would stall the transaction",
    )

    # The bound is what keeps a hanging carrier start from becoming a keystroke-independent wait, so
    # the `start_nekotui` argv and its timeout have to be one line.
    starts = [line.strip() for line in sources[carrier].splitlines() if '["start"]' in line]
    require(
        "carrier: `colima start` is bounded by CARRIER_START_TIMEOUT",
        len(starts) == 1 and "CARRIER_START_TIMEOUT" in starts[0],
        f"the start invocation is {starts}",
    )

    unpinned = [
        rel
        for rel, text in sources.items()
        if "AppServiceConfig {" in text and "zapret_runtime" not in text
    ]
    require(
        "carrier: every AppServiceConfig pins its runtime (ADR-0150)",
        not unpinned,
        f"a fixture here would reach the developer's live daemon: {unpinned}",
    )


def check_packaged_defaults() -> None:
    """The first-run seed is shipped, parseable, and required by every installer (`ADR-0203`).

    The seeded name is a property of the build, so a typo would only surface as a fresh installation
    quietly presenting Cloudflare's name on a line where it does not pass. The checks are structural
    because the Rust test in `neko-platform` already proves the same file parses through the code that
    seeds it; this one is the gate for a tree where `cargo test` was not run.
    """
    path = ROOT / "packaging" / "defaults" / "nekotui-defaults.toml"
    if not path.exists():
        fail("packaged defaults: file exists", str(path.relative_to(ROOT)))
        return
    try:
        with path.open("rb") as fh:
            data = tomllib.load(fh)
    except Exception as exc:  # pragma: no cover - diagnostic script
        fail("packaged defaults: parses", f"{path.relative_to(ROOT)}: {exc}")
        return

    masque = data.get("warp", {}).get("masque", {})
    sni = str(masque.get("sni", "")).strip()
    labels = sni.split(".")
    valid = (
        bool(sni)
        and len(sni) <= 253
        and all(
            label
            and len(label) <= 63
            and not label.startswith("-")
            and not label.endswith("-")
            and re.fullmatch(r"[A-Za-z0-9-]+", label)
            for label in labels
        )
        and len(labels[-1]) >= 2
    )
    require("packaged defaults: the seeded SNI is a DNS name", valid, f"sni={sni!r}")
    require(
        "packaged defaults: yandex.ru is the seeded name",
        sni == "yandex.ru",
        f"sni={sni!r}",
    )
    candidates = masque.get("candidates") or []
    require(
        "packaged defaults: candidates are names, not blanks",
        isinstance(candidates, list)
        and all(isinstance(value, str) and value.strip() for value in candidates),
        repr(candidates),
    )

    unwanted = data.get("warp", {}).get("unwanted_colos") or []
    require(
        "packaged defaults: the undesirable colo list is seeded beside the MASQUE name (ADR-0217)",
        isinstance(unwanted, list)
        and all(isinstance(value, str) and value.strip() for value in unwanted)
        and any(value.strip().upper() == "DME" for value in unwanted),
        repr(unwanted),
    )

    xtask = read("tools/xtask/src/main.rs")
    require(
        "packaged defaults: the packager stages the file beside the binaries",
        "packaging/defaults/nekotui-defaults.toml" in xtask
        and 'root.join("nekotui-defaults.toml")' in xtask,
        "tools/xtask/src/main.rs does not copy packaging/defaults/nekotui-defaults.toml",
    )
    require(
        "packaged defaults: install.sh requires it in the archive",
        "nekotui-defaults.toml" in read("scripts/install.sh"),
        "scripts/install.sh does not check the bundle for nekotui-defaults.toml",
    )
    require(
        "packaged defaults: install.ps1 requires it in the archive",
        "nekotui-defaults.toml" in read("scripts/install.ps1"),
        "scripts/install.ps1 does not check the bundle for nekotui-defaults.toml",
    )
    dev = read("scripts/run-dev.sh")
    require(
        "packaged defaults: a dev run points at the repository copy",
        dev.count("NEKOTUI_DEFAULTS_FILE") >= 2,
        "scripts/run-dev.sh does not export NEKOTUI_DEFAULTS_FILE for both launch paths",
    )
    config = read("crates/neko-platform/src/config.rs")
    require(
        "packaged defaults: seeding is one-shot and guarded by its marker",
        "FirstRunDefaults::discover()" in config
        and "with_packaged_defaults" in config
        and "applied_defaults_format" in config
        and "backup_and_persist_seed" in config,
        "crates/neko-platform/src/config.rs does not apply the packaged seed once",
    )


def check_sidecar_engines() -> None:
    """Iteration 78: a third engine, AmneziaWG, and a chain that carries Xray-required nodes.

    Each assertion stands for a mechanism measured in the iteration-78 working document: the lx
    renderer reproduces the `.conf` fields, the hop reaches both engines' dialers, and the two
    failures are named rather than silently downgraded (`ADR-0209`, `ADR-0210`).
    """
    engines = read("crates/neko-domain/src/sidecar.rs")
    server = read("crates/neko-domain/src/server.rs")
    chain = read("crates/neko-domain/src/chain.rs")
    errors = read("crates/neko-domain/src/error.rs")
    manifest = read("upstream/sing-box-lx.toml")
    awg = read("crates/neko-runtime/src/sidecar/awg.rs")
    xray = read("crates/neko-runtime/src/xray/mod.rs")
    badge = read("crates/neko-tui/src/table.rs")
    install_ps1 = read("scripts/install.ps1")
    run_package = read("scripts/run-package.sh")
    run_package_ps1 = read("scripts/run-package.ps1")
    justfile = read("justfile")

    require(
        "engines: the kind names its stored spelling and its file name in one place (ADR-0209)",
        'Self::Xray => "xray"' in engines
        and 'Self::SingBoxLx => "sing-box-lx"' in engines
        and "pub const ALL: &'static [Self] = &[Self::Xray, Self::SingBoxLx, Self::Mieru];" in engines
        and '"sing_box_lx"' in engines,
        "crates/neko-domain/src/sidecar.rs does not carry the four engine facts",
    )
    require(
        "engines: AmneziaWG is a node kind that requires lx, and its badge ends in `lx`",
        "Awg(Box<AwgSpec>)," in server
        and 'Self::Awg => "AWG"' in server
        and "return RequiredBackend::SingBoxLx;" in server
        and 'neko_domain::RequiredBackend::SingBoxLx => label.push_str("lx")' in badge,
        "AWG is not a ServerSpec/RequiredBackend that renders as `AWGlx`",
    )
    require(
        "engines: WG/MASQUE are WireGuard/MASQUE over Xray and compose their suffix",
        "let is_a_warp_pair = matches!(" not in badge
        and "neko_domain::ProtocolKind::Wg" in badge
        and "neko_domain::ProtocolKind::Masque" in badge,
        "`protocol_badge` would print `WGxx` or claim an lx WARP path",
    )
    require(
        "engines: the lx pin is the measured build and covers every release target",
        'version = "1.14.4-lx.35"' in manifest
        and all(
            f"[target.{target}]" in manifest
            for target in (
                "x86_64-unknown-linux-gnu",
                "aarch64-unknown-linux-gnu",
                "x86_64-apple-darwin",
                "aarch64-apple-darwin",
                "x86_64-pc-windows-msvc",
            )
        ),
        "upstream/sing-box-lx.toml is not pinned for all five release targets",
    )
    require(
        "engines: the lx renderer starts a userspace endpoint and carries every AWG field (ADR-0209)",
        'endpoint.insert("type".into(), json!("wireguard"));' in awg
        and 'endpoint.insert("system".into(), json!(false));' in awg
        and 'insert_range(&mut endpoint, "h1", o.h1.as_ref());' in awg
        and 'insert_range(&mut endpoint, "h2", o.h2.as_ref());' in awg
        and 'insert_range(&mut endpoint, "h3", o.h3.as_ref());' in awg
        and 'insert_range(&mut endpoint, "h4", o.h4.as_ref());' in awg
        and 'endpoint.insert("header_protection_key".into(), json!(key.expose()));' in awg
        and 'insert_text(&mut endpoint, "i1", o.i1.as_deref());' in awg
        and 'endpoint.insert("detour".into(), json!(HOP_TAG));' in awg,
        "crates/neko-runtime/src/sidecar/awg.rs does not render the measured AWG shape",
    )
    require(
        "engines: Xray's chain hop is the same tag for an AUX, and the hash covers it (ADR-0210)",
        # One spelling, not two: the sidecar imports the plan's constant rather than restating it.
        "use crate::chain::CHAIN_HOP_TAG;" in xray
        and 'outbound["streamSettings"]["sockopt"]["dialerProxy"] = json!(CHAIN_HOP_TAG);' in xray
        and "hop.map(|hop| (hop.port, hop.password.expose()))" in xray
        and "_ => ChainSupport::Supported," in chain
        and "ChainSupport::Unsupported(ChainBlock::XrayRequired)" not in chain.split("#[cfg(test)]")[0]
        # The job names the engine, and the Primary is excluded on purpose: it keeps the
        # coordinator-managed Xray (`ADR-0210`). The test is named because a deleted test and a
        # passing one are otherwise indistinguishable.
        and "Some(SidecarJob::Xray(Box::new(spec.clone())))" in read("crates/neko-control/src/warp.rs")
        and "RequiredBackend::Xray if !is_primary => Some(SidecarJob::Xray(Box::new(spec.clone())))"
        in read("crates/neko-control/src/warp.rs")
        and "a_sidecar_job_names_the_stored_engine_and_the_primary_keeps_its_xray"
        in read("crates/neko-control/src/warp.rs")
        # The details window's `.conf` copy is the lossless export for AWG as well as WARP.
        and "neko_domain::ServerSpec::Awg(node) => Some(node.to_awg_conf())"
        in read("crates/neko-tui/src/app.rs"),
        "the Xray sidecar lost its hop, or the chain table produces the retired XrayRequired block",
    )
    require(
        "engines: a missing or silent sidecar has its own name, never a WARP one",
        "SidecarEngineUnavailable," in errors
        and "SidecarUnreachable," in errors,
        "crates/neko-domain/src/error.rs does not name the two sidecar failures",
    )
    import_structured = read("crates/neko-import/src/structured.rs")
    import_uri = read("crates/neko-import/src/protocols/uri.rs")
    require(
        "engines: a `vpn://` last_config is classified by its fields, not its shape (ADR-0209)",
        # Three live shapes: wg-quick text, a JSON object, and a JSON string holding that object.
        "fn embedded_wg_quick(" in import_structured
        and "object.get(\"config\").and_then(Value::as_str)" in import_structured
        and "fn awg_last_config(" in import_structured
        # A link cannot carry the fields: refuse and name the import that can.
        and "AmneziaWG parameter `{key}` cannot be represented" in import_uri
        and "import the `.conf` file or the Amnezia `vpn://` export" in import_uri,
        "the import path lost the vpn:// shape handling or the wireguard:// refusal",
    )
    require(
        "engines: every install/run surface carries the third binary (ADR-0209)",
        "upstreams: sing-box xray sing-box-lx" in justfile
        and "bin/sing-box-lx" in read("scripts/install.sh")
        and "NEKOTUI_SING_BOX_LX" in read("scripts/install.sh")
        and "bin\\sing-box-lx.exe" in install_ps1
        and "NEKOTUI_SING_BOX_LX" in install_ps1
        and "sing-box-lx" in run_package
        and "NEKOTUI_SING_BOX_LX" in run_package
        and "sing-box-lx.exe" in run_package_ps1
        and "NEKOTUI_SING_BOX_LX" in run_package_ps1,
        "sing-box-lx is fetched but a launch/install path does not carry it",
    )


def check_lx_ordinary_nodes() -> None:
    """Iteration 79: an ordinary XHTTP node has an lx engine, and the stored backend decides.

    Each assertion stands for a mechanism measured in the iteration-79 working document: the
    renderer is the stock outbound builder with XHTTP enabled, the job reads the stored engine, and
    the data step moves only the rows the stored engine cannot render (`ADR-0212`, `ADR-0213`).
    """
    server = read("crates/neko-domain/src/server.rs")
    compiler = read("crates/neko-runtime/src/singbox/compiler.rs")
    sidecar = read("crates/neko-runtime/src/sidecar/mod.rs")
    lx = read("crates/neko-runtime/src/sidecar/lx.rs")
    warp = read("crates/neko-control/src/warp.rs")
    app = read_control_app()
    tester = read("crates/neko-runtime/src/tester.rs")
    migrations = read("crates/neko-store/src/migrations.rs")
    adr = read("docs/adr/ADR-0213-the-stored-backend-is-the-engine-and-the-repair-moves-only-what-cannot-run.md")

    require(
        "lx nodes: the renderer is the stock outbound builder with XHTTP enabled (ADR-0212)",
        'Transport::Xhttp {' in compiler
        and 'xhttp["host"] = json!(host);' in compiler
        and "pub(crate) fn lx_sidecar_config(" in compiler
        and 'proxy["tag"] = json!("proxy");' in compiler
        and "set_detour(proxy)?;" in compiler
        and "crate::singbox::compiler::lx_sidecar_config(spec, port, hop)" in lx
        and 'label: format!("lx:{}:{}", endpoint.host, endpoint.port),' in lx
        and "engine: SidecarEngineKind::SingBoxLx," in lx,
        "the lx ordinary-node renderer is missing or no longer reuses the sing-box outbound builder",
    )
    require(
        "lx nodes: the job names lx, and the stored backend is what it reads (ADR-0213)",
        "Lx(Box<ServerSpec>)," in sidecar
        and "Self::Awg(_) | Self::Lx(_) => SidecarEngineKind::SingBoxLx," in sidecar
        and "(SidecarJob::Lx(spec), _) => lx::render(spec, port, config_path, hop)," in sidecar
        and "RequiredBackend::SingBoxLx => Some(SidecarJob::Lx(Box::new(spec.clone()))),"
        in warp
        and "stored_backend: neko_domain::RequiredBackend," in app
        and "crate::warp::sidecar_job_for(spec, stored_backend, is_primary)" in app
        and "stored.summary.required_backend," in app
        and "SidecarJob::Xray(_) | SidecarJob::Lx(_) | SidecarJob::Mieru(_)" in warp,
        "an lx node is not selected from its stored backend, or is not admitted on its listener",
    )
    require(
        "lx nodes: the repair moves only what Xray cannot render, and the tester follows the engine",
        "pub fn xray_can_render(&self) -> bool" in server
        and "Self::Vless(v) => v.tls.mode != TlsMode::Disabled || v.encryption_layer().is_some()," in server
        and "fn apply_xhttp_backend_migration(" in migrations
        and "!spec.xray_can_render()" in migrations
        and "wanted == neko_domain::RequiredBackend::SingBoxLx" in migrations
        # The version is parsed, not restated: `0027` moved it and a literal would go stale exactly
        # as it did when `0013` landed.
        and schema_step_is_current(migrations)
        and "RequiredBackend::SingBoxLx =>" in tester
        and "async fn run_lx(" in tester
        and "crate::sidecar::lx::render(spec, port, &paths.config, hop.as_ref())?" in tester
        and "The stored backend is the engine." in adr
        and "moves only what cannot run" in adr,
        "the data repair or the tester's engine choice is missing",
    )


def check_import_repairs_and_engine_routing() -> None:
    """Iteration 88: a mislabelled link is repaired, and each node goes to the engine that runs it.

    The failure modes this catches: the importer falls back to the scheme label instead of the
    structure, a repaired field is dropped before it reaches a renderer, or a transport no pinned
    engine can run is silently mapped to a different wire protocol (`ADR-0229`-`ADR-0236`).
    """
    uri = read("crates/neko-import/src/protocols/uri.rs")
    normalize = read("crates/neko-import/src/normalize.rs")
    server = read("crates/neko-domain/src/server.rs")
    compiler = read("crates/neko-runtime/src/singbox/compiler.rs")
    xray = read("crates/neko-runtime/src/xray/mod.rs")
    store = read("crates/neko-store/src/actor.rs")
    badge = read("crates/neko-tui/src/table.rs")
    require(
        "import: structural repairs recover a mislabelled link and never guess a credential (ADR-0229)",
        "fn decode_vmess_profile(" in uri
        and '"repair_ss_vmess_payload"' in uri
        and "fn repair_mislabeled_scheme(" in uri
        and 'scheme == "less"' in uri
        and '"repair_vmess_payload_envelope"' in uri,
        "the ss:// VMess envelope, the UUID credential or the explicit prefix table is missing",
    )
    require(
        "import: stock sing-box is the default and Xray/lx only answer for their own features (ADR-0230)",
        "transport_is_xray_only" in server
        and "Transport::TcpHttpHeader { .. } | Transport::Mkcp { .. }" in server
        and "if matches!(self, Self::Vless(v) if v.encryption_layer().is_some())" in server
        and "return RequiredBackend::SingBoxLx;" in server,
        "a new feature is routed without a stated engine rule, or the default engine is not sing-box",
    )
    require(
        "import: the VLESS encryption layer is a security layer and only lx renders it (ADR-0231)",
        "pub fn encryption_layer(&self) -> Option<&str>" in server
        and "tls(&v.tls) || v.encryption_layer().is_some()" in server
        and "v.tls.mode != TlsMode::Disabled || v.encryption_layer().is_some()" in server
        and "vless encryption cannot be rendered by stock sing-box" in compiler
        and 'x["encryption"] = json!(encryption);' in compiler,
        "VLESS encryption is not counted, not routed, or is rendered by the stock builder",
    )
    require(
        "import: ECH is stored as bytes and each engine gets its own envelope (ADR-0232)",
        "pub struct EchConfig {" in server
        and "fn ech_configs_pem(" in compiler
        and "BEGIN ECH CONFIGS" in compiler
        and 'options["echConfigList"] = json!(list);' in xray
        and '"warn_ech_requires_tls"' in normalize,
        "an engine is handed an ECH encoding it does not read, or a non-TLS ECH value is kept",
    )
    require(
        "import: Xray-only transports are typed and fail closed, never emulated (ADR-0233)",
        "TcpHttpHeader {" in server
        and "Mkcp {" in server
        and "Xray's TCP HTTP-header transport cannot be rendered by sing-box" in compiler
        and "the mKCP transport cannot be rendered by sing-box" in compiler
        and '("raw", "rawSettings", settings)' in xray
        and '("kcp", "kcpSettings", settings)' in xray,
        "a transport one engine cannot run was silently mapped to another wire protocol",
    )
    require(
        "import: Hysteria port hopping and Hysteria v1/HTTP proxy are first-class on stock sing-box (ADR-0234, ADR-0235)",
        '"mport", "ports", "server_ports"' in uri
        and "fn parse_hysteria(" in uri
        and "fn parse_http_proxy(" in uri
        and 'x["server_ports"] = json!(&v.server_ports);' in compiler
        and 'json!({"type":"hysteria"' in compiler
        and 'json!({"type":"http"' in compiler,
        "a Hysteria/Hysteria2 field or a whole protocol that stock sing-box runs is still dropped",
    )
    require(
        "import: XHTTP extra reaches only the flat fields lx exposes (ADR-0212, ADR-0233)",
        "fn xhttp_extra_fields(" in compiler
        and '"xPaddingBytes" => "x_padding_bytes"' in compiler
        and "extra.as_deref().and_then(xhttp_extra_fields)" in compiler,
        "the lx-only XHTTP fields are dropped or forwarded under an unrepresentable shape",
    )
    require(
        "naming: WG/MASQUE are the protocols and `x` is the engine suffix (ADR-0236)",
        '#[serde(rename = "wg", alias = "wgx")]' in server
        and '#[serde(rename = "masque", alias = "mx", alias = "mu")]' in server
        and '"wg" | "wgx" => Ok(ProtocolKind::Wg)' in store
        and '"masque" | "mx" | "mu" => Ok(ProtocolKind::Masque)' in store
        and 'ProtocolKind::Wg => "wg"' in store
        and 'ProtocolKind::Masque => "masque"' in store
        and '(ProtocolKind::Wg, "WGx")' in badge
        and '(ProtocolKind::Masque, "MASQUEx")' in badge,
        "the stored spelling or the badge composition drifted",
    )
    require(
        "import: the iteration records one ADR per widened contract",
        all(
            (ROOT / "docs/adr" / name).is_file()
            for name in (
                "ADR-0229-the-importer-trusts-structure-over-the-scheme-label.md",
                "ADR-0230-stock-sing-box-is-the-default-engine.md",
                "ADR-0231-vless-encryption-is-a-security-layer.md",
                "ADR-0232-ech-is-stored-as-bytes-and-rendered-per-engine.md",
                "ADR-0233-xray-only-transports-are-typed-and-fail-closed.md",
                "ADR-0234-hysteria2-port-hopping-is-server-ports.md",
                "ADR-0235-hysteria-v1-and-http-proxy-are-first-class-nodes.md",
                "ADR-0236-the-protocol-is-wg-and-x-is-the-engine-suffix.md",
            )
        ),
        "an ADR referenced by the working document is missing",
    )


def check_unencrypted_mark() -> None:
    """The table's `!` mark is derived once, stored, and read from the summary (ADR-0214).

    The failure mode this catches is a renderer that reads `spec_json` to answer the question: it
    would look right in a test and turn every list query into a full-row read, which the 100k
    contract forbids. Three places have to agree — the predicate, the migration that backfills the
    bit, and the badge — so all three are named.
    """
    server = read("crates/neko-domain/src/server.rs")
    migrations = read("crates/neko-store/src/migrations.rs")
    actor = read("crates/neko-store/src/actor.rs")
    table = read("crates/neko-tui/src/table.rs")
    adr = read("docs/adr/ADR-0214-the-table-marks-a-node-with-no-encryption.md")
    require(
        "encryption: one domain predicate answers what the `!` mark means (ADR-0214)",
        "pub fn is_encrypted(&self) -> bool" in server
        and "Self::Socks(_) => false," in server,
        "`ServerSpec::is_encrypted` is missing or no longer treats SOCKS as unencrypted",
    )
    require(
        "encryption: a plugin that supplies TLS keeps the `!` off a plain Shadowsocks row",
        "fn plugin_provides_tls(plugin: Option<&str>, opts: Option<&str>) -> bool" in server
        and "plugin_provides_tls(v.plugin.as_deref(), v.plugin_opts.as_deref())" in server,
        "the Shadowsocks TLS-plugin exception is missing from `is_encrypted`",
    )
    require(
        "encryption: the summary carries the derived bit and no query reads a spec for it",
        "pub unencrypted: bool," in server
        and "unencrypted" in actor
        and "fn apply_encryption_flag_migration(" in migrations
        and "spec.is_encrypted()" in migrations
        and "server.unencrypted" in table
        and "label.push('!')" in table,
        "the `!` mark is not stored, backfilled and rendered from the summary",
    )
    require(
        "encryption: the ADR records why the bit is stored and where it is ordered",
        "ADR-0214" in adr and "after the engine suffix" in adr and "v2ray-plugin" in adr,
        "ADR-0214 is missing or does not record the badge order and the plugin exception",
    )


def check_warp_service_badge() -> None:
    """A WARP row's service badge is measured through its tunnel, stored, and shown only in that group
    (ADR-0215).

    The failure mode is a second summary implementation: a WARP badge that re-derives "which groups
    answered" somewhere else would drift from the strategy table's badge the first time `MVP_TARGETS`
    changes. The check names the one classifier, the one entry point, the persistence and the group
    gate, so all four have to stay in step.
    """
    server = read("crates/neko-domain/src/server.rs")
    tester = read("crates/neko-runtime/src/zapret/tester.rs")
    app = read_control_app()
    actor = read("crates/neko-store/src/actor.rs")
    migration = read("crates/neko-store/migrations/0028_server_test_degree.sql")
    table = read("crates/neko-tui/src/table.rs")
    adr = read("docs/adr/ADR-0215-a-warp-row-shows-what-its-tunnel-carries.md")
    domain_warp = read("crates/neko-domain/src/warp.rs")
    require(
        "warp badge: one classifier and one entry point feed both tables (ADR-0215)",
        "pub fn degree_from_probes(" in tester
        and "pub async fn service_suite(" in tester
        and "degree_from_probes(&self.probes, &self.http2)" in tester,
        "the strategy report and the WARP suite no longer share `degree_from_probes`",
    )
    require(
        "warp badge: the degree is stored on the row and written only by a real suite",
        "pub test_degree: Option<crate::ZapretTestDegree>," in server
        and "fn patch_test_degree(" in actor
        and "test_total" in migration
        and "async fn record_service_suite(" in app
        and "neko_runtime::zapret::ProbeRoute::socks(port)" in app,
        "the service degree is not measured through the sidecar, stored and published",
    )
    require(
        "warp badge: the column exists only in the WARP group and is letters only",
        "let in_warp = state.in_warp_group();" in table
        and "let show_svc = in_warp && neko_domain::WARP_SERVICE_SUITE_ENABLED;" in table
        and "fn service_badge_display(" in table
        and "fn responsive_widths(width: u16, show_colo: bool, show_svc: bool)" in table
        and "exists only in the WARP group" in adr,
        "the `svc` column is not gated on the WARP group or does not use the shared badge",
    )
    require(
        "warp badge: the service suite is compiled out by default and both call sites obey the constant (ADR-0223)",
        "pub const WARP_SERVICE_SUITE_ENABLED: bool = false;" in domain_warp
        and "let show_svc = in_warp && neko_domain::WARP_SERVICE_SUITE_ENABLED;" in table
        and "if neko_domain::WARP_SERVICE_SUITE_ENABLED {" in app,
        "the WARP service suite is not compiled out at both the display and the speed-test call site",
    )


def check_chain_off_release() -> None:
    """Turning chain mode off releases its AUX channels, and the policy is one constant (ADR-0216).

    The call site must not restate the decision: the constant and the pure function are the only
    places it lives, so flipping the product answer cannot leave a second copy behind.
    """
    chain = read("crates/neko-control/src/chain.rs")
    app = read_control_app()
    adr = read(
        "docs/adr/ADR-0216-chain-off-releases-its-aux-and-the-policy-is-one-constant.md"
    )
    require(
        "chain off: the policy is a constant read by one pure function (ADR-0216)",
        "pub const RELEASE_AUX_ON_CHAIN_OFF: bool = true;" in chain
        and "pub fn connections_after_chain_off(" in chain
        and "if RELEASE_AUX_ON_CHAIN_OFF {" in chain,
        "`RELEASE_AUX_ON_CHAIN_OFF` is missing or no longer owns the decision",
    )
    require(
        "chain off: `set_chain(false)` applies the release and re-derives SOCKS",
        "crate::chain::connections_after_chain_off(std::mem::take(&mut desired.connections))"
        in app
        and "desired.socks_enabled = !desired.connections.is_empty();" in app,
        "`set_chain` no longer releases AUX or no longer derives `socks_enabled` from the result",
    )


def check_warp_catalogues() -> None:
    """The device/endpoint split and the colo fact (`ADR-0217`, `ADR-0218`).

    The two decisions that are easy to undo by accident are asserted together with the code that
    makes them true: a node must not grow a foreign key to a catalogue, and a scan must not quietly
    grow the service suite. The colo is checked on both testers, because "measured by `l`" is one
    call site a later edit can drop while the table still looks right.
    """
    migration = read("crates/neko-store/migrations/0029_warp_devices_endpoints.sql")
    store = read("crates/neko-store/src/warp.rs")
    control = read("crates/neko-control/src/warp.rs")
    app = read_control_app()
    scan = read("crates/neko-runtime/src/warp/scan.rs")
    table = read("crates/neko-tui/src/table.rs")
    state = read("crates/neko-tui/src/state.rs")
    tui_app = read("crates/neko-tui/src/app.rs")
    require(
        "WARP catalogues: a device and an endpoint are stored apart and a node points at neither (ADR-0217)",
        "CREATE TABLE warp_devices" in migration
        and "CREATE TABLE warp_endpoints" in migration
        and "FOREIGN KEY" not in migration
        and "UNIQUE(device_id, address, port)" in migration
        and "ALTER TABLE servers ADD COLUMN colo TEXT;" in migration
        and "pub async fn accept_endpoint(" in control
        and "ErrorCode::WarpEndpointDuplicate" in control,
        "the catalogues, the node snapshot rule or the duplicate refusal is missing",
    )
    require(
        "WARP scan: a bounded shuffle, one cheap trace, and a cancel flag (ADR-0217)",
        "pub const DEFAULT_BATCH: usize = 20;" in scan
        and "pub const MAX_BATCH: usize = 40;" in scan
        and "candidates.shuffle(&mut rng);" in scan
        and "warp_scan_cancel" in app
        and "probe(&key, socks, now_ms()).await" in app
        and "service_suite" not in scan,
        "the scanner lost its budget, its shuffle or its cheap-probe rule",
    )
    require(
        "WARP colo: both testers write it and the table draws it only in the WARP group (ADR-0218)",
        "fn record_warp_colo(" in app
        and app.count("record_warp_colo(") >= 3
        and "fn is_warp_spec(" in app
        and app.count("is_warp_spec(&stored.spec)") == 2
        and "fn colo_cell(" in table
        and "colo_is_unwanted" in state
        and "let in_warp = state.in_warp_group();" in table
        and "fn warp_bottom_next_row(" in tui_app
        and "picking" in tui_app
        and "[s] Select node" in read("crates/neko-tui/src/modal/mod.rs")
        and "fn scan_dots(" in read("crates/neko-tui/src/modal/mod.rs")
        and "[y] Create WARP-node" in read("crates/neko-tui/src/modal/mod.rs")
        and "[r] erase list and rescan   [Esc] close"
        in read("crates/neko-tui/src/modal/mod.rs"),
        "a tester no longer measures the colo, the column is not gated on the WARP group, or the "
        "acquire panel lost its Scan/Create rows",
    )
    require(
        "WARP colo: the live code is refreshed for every WARP registration, including a one-port pin (ADR-0224)",
        "pub fn is_warp_registration(&self) -> bool"
        in read("crates/neko-runtime/src/warp/profile.rs")
        and "observe_colo" in control
        and "SetColos" in control
        and "self.inner.warp.set_colos(observed)" in app,
        "a one-port registration is not observed for its edge, or the supervisor no longer records "
        "the colo its trace observed",
    )


def main() -> int:
    print(f"nekotui-rs bootstrap static verifier: {ROOT}")
    check_toml()
    check_upstream_manifest_schema()
    check_yaml()
    check_no_placeholders_or_shell()
    check_architecture_constants()
    check_chain_invariants()
    check_layer_invariants()
    check_lan_share_invariants()
    check_resync_invariants()
    check_layer_transaction_invariants()
    check_carrier_invariants()
    check_dns_subsystem()
    check_rust_delimiters()
    check_sqlite_100k()
    check_archive_hygiene()
    check_packaged_defaults()
    check_sidecar_engines()
    check_lx_ordinary_nodes()
    check_import_repairs_and_engine_routing()
    check_unencrypted_mark()
    check_warp_service_badge()
    check_warp_catalogues()
    check_chain_off_release()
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
