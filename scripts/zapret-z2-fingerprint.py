#!/usr/bin/env python3
"""Fingerprint the zapret2 apply path, so "did anything change?" is one command.

The question this answers is **"is the strategy still applied exactly the way it was?"** — not "is
the strategy any good". Iteration 32 was opened because a maintainer saw `tests4.png` score worse
than `tests3.png` and read it as the zapret2 engine having been broken by iterations 30/31. Answering
that took three hours of archaeology: an IR diff against a database backup, an argv diff against an
export left behind by the older binary, and a per-asset `shasum`. This script is that archaeology,
reduced to one command and one file.

Method. For each preset under `fixtures/zapret2/presets/flowseal/`:

1. Read the row's `ir_json` from the catalog (the `id` is stripped: it is regenerated on every import
   and is not part of what the engine is told).
2. `nekotui zapret export "2:<name> [flowseal]" --out DIR` produces the bundle a container exit is
   started from — `argv.txt`, `rule.nft`, `singbox.json`, `engine` and `assets/`.
3. Hash each of those, plus a stable digest of the staged asset bytes keyed by file name.

The result is one line per preset. `--baseline` compares against a file written by an earlier run and
reports, per preset, exactly which part moved — so a difference is named rather than inferred.

Exit status: 0 when every preset matches the baseline (or no baseline was given), 1 on any difference.

Usage:

    scripts/zapret-z2-fingerprint.py --out /tmp/z2-now.txt
    scripts/zapret-z2-fingerprint.py --baseline /tmp/z2-now.txt
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PRESETS = ROOT / "fixtures" / "zapret2" / "presets" / "flowseal"

# The parts of the bundle that decide what the engine is told and what it can open. `engine` names the
# binary and is included because it is the one thing about the bundle that changes behaviour without
# changing a single flag. `ir` is not a file: it is the row the bundle was compiled from, and it is
# read from the catalog.
RENDERED = ("ir", "argv", "rule", "singbox", "engine", "assets")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def default_home() -> Path:
    """The catalog's home: `$NEKOTUI_HOME`, or the platform's own application directory."""
    env = os.environ.get("NEKOTUI_HOME")
    if env:
        return Path(env)
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "NekoTUI"
    if os.name == "nt":
        return Path(os.environ.get("APPDATA", Path.home())) / "NekoTUI"
    base = os.environ.get("XDG_DATA_HOME", Path.home() / ".local" / "share")
    return Path(base) / "nekotui"


def catalog_path(home: Path) -> Path:
    """The catalog database, wherever this home keeps it.

    A packaged home has it at the root; a development home keeps its data under `data/`. Both are
    real layouts, so both are accepted rather than one being declared canonical here.
    """
    for candidate in (home / "catalog-v1.sqlite3", home / "data" / "catalog-v1.sqlite3"):
        if candidate.exists():
            return candidate
    raise SystemExit(f"no catalog-v1.sqlite3 under {home}")


def upstream_name(name: str) -> str:
    """A catalog row's name with the supplier suffix removed.

    `ADR-0086` names a row `<upstream> [<supplier>]`; the preset files are named after the upstream
    half alone. Translating in one place keeps the two keyed alike instead of at every call site.
    """
    head, sep, tail = name.rpartition(" [")
    if sep and tail.endswith("]"):
        return head
    return name


def ir_digests(db: Path) -> dict[str, str]:
    """`upstream name -> sha256(ir_json with the `id` removed)` for every zapret2 flowseal row.

    Read through Python's own `sqlite3` rather than the CLI. The CLI refuses a catalog that has been
    copied or hard-linked away from the path it was written at — `unable to open database file (14)`
    on bytes that open fine in place, which is exactly the case this script exists for (comparing a
    restored backup against the live home). The module has no such objection, and it removes a
    dependency on the `sqlite3` binary being on `PATH`.

    The `id` is stripped because it is regenerated on every import and is not part of what the engine
    is told: a restored backup would otherwise differ from the live catalog on every row.
    """
    query = (
        "SELECT name, ir_json FROM zapret_strategies "
        "WHERE engine_family='nfqws2' AND name LIKE '%flowseal%' ORDER BY name;"
    )
    connection = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        rows = connection.execute(query).fetchall()
    finally:
        connection.close()
    digests: dict[str, str] = {}
    for name, ir_json in rows:
        spec = json.loads(ir_json)
        spec.pop("id", None)
        digests[upstream_name(name)] = sha256_bytes(
            json.dumps(spec, sort_keys=True, separators=(",", ":")).encode()
        )
    return digests


def assets_digest(assets_dir: Path) -> str:
    """A stable digest of the staged asset bytes, keyed by file name.

    Keyed by name rather than by path because the container opens these by name, and sorted because
    the directory's own order is a filesystem detail.
    """
    lines = []
    for path in sorted(assets_dir.iterdir()) if assets_dir.is_dir() else []:
        if path.is_file():
            lines.append(f"{path.name}={sha256_bytes(path.read_bytes())}")
    return sha256_bytes("\n".join(lines).encode())


def fingerprint(binary: Path, home: Path | None, name: str, out: Path) -> dict[str, str]:
    """Export one preset and hash the parts of what a container exit would be given.

    `home` is `None` for "whatever home the binary resolves on its own". It is passed through
    `NEKOTUI_HOME` when set, and the binary then reads a **developer** layout under it (`data/`,
    `config/`, `logs/`) rather than the packaged one — which is why [`catalog_path`] accepts both and
    why the caller must hand over a home laid out the way the binary will read it.
    """
    env = dict(os.environ)
    if home is not None:
        env["NEKOTUI_HOME"] = str(home)
    else:
        env.pop("NEKOTUI_HOME", None)
    proc = subprocess.run(
        [str(binary), "zapret", "export", f"2:{name} [flowseal]", "--out", str(out)],
        capture_output=True,
        text=True,
        env=env,
    )
    if proc.returncode != 0 or not (out / "argv.txt").exists():
        raise SystemExit(f"export failed for {name!r}: {proc.stderr.strip()[:400]}")

    def digest_of(filename: str) -> str:
        path = out / filename
        return sha256_bytes(path.read_bytes()) if path.exists() else "absent"

    return {
        "argv": digest_of("argv.txt"),
        "rule": digest_of("rule.nft"),
        "singbox": digest_of("singbox.json"),
        "engine": digest_of("engine"),
        "assets": assets_digest(out / "assets"),
    }


def parse_rows(lines: list[str]) -> dict[str, dict[str, str]]:
    """Read back the lines `--out` wrote. The name is everything before the last len(RENDERED) fields."""
    rows: dict[str, dict[str, str]] = {}
    for line in lines:
        if not line.strip() or line.startswith("#"):
            continue
        fields = line.split()
        name = " ".join(fields[: -len(RENDERED)])
        rows[name] = {
            key: value.split("=", 1)[1] for key, value in zip(RENDERED, fields[-len(RENDERED) :])
        }
    return rows


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--binary", type=Path, default=None)
    ap.add_argument(
        "--home",
        type=Path,
        default=None,
        help="fingerprint this home instead of the resolved one; the binary reads a developer "
        "layout under it (catalog at <home>/data/catalog-v1.sqlite3)",
    )
    ap.add_argument("--out", type=Path, default=None, help="write the fingerprint here")
    ap.add_argument("--baseline", type=Path, default=None, help="compare against a previous run")
    args = ap.parse_args()

    binary = args.binary
    if binary is None:
        for cand in (ROOT / "target/release/nekotui", ROOT / "target/debug/nekotui"):
            if cand.exists():
                binary = cand
                break
    if binary is None or not binary.exists():
        print("no nekotui binary found; build one or pass --binary", file=sys.stderr)
        return 2

    # The catalog is read from the same home the export will use. Without `--home` that is the home
    # the binary resolves on its own, and `default_home()` must agree with it — the comparison below
    # is what keeps the two from drifting apart silently.
    home = args.home
    db = catalog_path(home if home is not None else default_home())
    irs = ir_digests(db)
    presets = sorted(p.stem for p in PRESETS.glob("*.txt"))
    if not presets:
        print(f"no presets under {PRESETS}", file=sys.stderr)
        return 2

    work = Path(tempfile.mkdtemp(prefix="z2-fingerprint-"))
    label = home if home is not None else "resolved"
    lines = [f"# zapret2 apply fingerprint · home={label} · binary={binary}"]
    try:
        for name in presets:
            parts = fingerprint(binary, home, name, work / name)
            parts["ir"] = irs.get(name, "absent-from-catalog")
            lines.append("  ".join([name, *(f"{k}={parts[k]}" for k in RENDERED)]))
    finally:
        shutil.rmtree(work, ignore_errors=True)

    text = "\n".join(lines) + "\n"
    if args.out:
        args.out.write_text(text)
    print(text, end="")

    if not args.baseline:
        print(f"fingerprinted {len(presets)} presets")
        return 0

    baseline = parse_rows(args.baseline.read_text().splitlines())
    current = parse_rows(lines)

    differences = 0
    for name in sorted(set(baseline) | set(current)):
        before, after = baseline.get(name), current.get(name)
        if before is None or after is None:
            print(f"=== {name}: present in only one side", file=sys.stderr)
            differences += 1
            continue
        moved = [key for key in RENDERED if before.get(key) != after.get(key)]
        if moved:
            differences += 1
            print(f"=== {name}: {', '.join(moved)} changed", file=sys.stderr)
            for key in moved:
                print(f"      baseline {key}={before.get(key)}", file=sys.stderr)
                print(f"      current  {key}={after.get(key)}", file=sys.stderr)

    if differences:
        print(f"DIFFERENT: {differences} preset(s) moved", file=sys.stderr)
        return 1
    print(f"IDENTICAL: all {len(current)} presets match the baseline")
    return 0


if __name__ == "__main__":
    sys.exit(main())
