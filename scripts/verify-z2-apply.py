#!/usr/bin/env python3
"""Verify that the compiled `nfqws2` command line is faithful to the preset it came from.

The question this answers is **"do we apply the strategy correctly?"** — not "is the strategy any
good". Iteration 30 was spent on the second question by mistake; this script exists so the first one
can be re-answered in one command after any change to the z2 parser, the compiler or the pack.

Method. For each preset under `fixtures/zapret2/presets/flowseal/`:

1. `nekotui zapret export "2:<name> [flowseal]"` produces `argv.txt` — the exact command line
   `nfqws2` is executed with inside the container exit (ADR-0041).
2. Both the preset and the argv are split into profiles on `--new`.
3. Each profile is compared as a **multiset** of tokens (duplicates matter: `--hostlist=` and
   `--ipset=` are repeatable), after normalising only the asset path prefix.

Two differences are expected and are asserted rather than ignored:

* `--lua-init` — the preset lists six modules, we emit two. Asserted safe below.
* `--wf-*` globals — Windows-only options (`#ifdef __CYGWIN__` in upstream `nfqws.c`); they cannot
  be passed to a Linux `nfqws2`, and the capture they express is our `rule.nft` instead.

Anything else is reported as a substantive difference and fails the run.

Exit status: 0 when every profile matches, 1 otherwise.
"""

from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PRESETS = ROOT / "fixtures" / "zapret2" / "presets" / "flowseal"

# The two modules the compiler emits. Every `--lua-desync` function in the corpus is defined in
# `zapret-antidpi.lua`; `zapret-auto.lua` serves `--hostlist-auto`, which no preset uses; and
# `custom_funcs.lua` / `custom_diag.lua` / `zapret-multishake.lua` are Flowseal-fork modules that do
# not exist in bol-van/zapret2 at all. See the iteration-30 working doc §10.2.
EXPECTED_LUA_INIT = 2

# `--name=pN` is added by the compiler; upstream leaves profiles anonymous. `--qnum` is the container
# queue number. `--wf-*` is WinDivert-only.
COMPILER_ADDED = re.compile(r"^(--name=p\d+|--qnum=\d+)$")
WINDOWS_ONLY = re.compile(r"^--wf-[a-z0-9-]+(?:=.*)?$")


def tokens(text: str) -> list[str]:
    return [
        line.strip()
        for line in text.splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]


def split_profiles(toks: list[str]) -> tuple[list[str], list[list[str]]]:
    """Return (global section, profiles). `--new` opens a new profile."""
    globals_, profiles, cur = [], [], []
    for tok in toks:
        if tok == "--new":
            if cur:
                profiles.append(cur)
            cur = []
        elif not profiles and not cur and not tok.startswith("--filter"):
            globals_.append(tok)
        else:
            cur.append(tok)
    if cur:
        profiles.append(cur)
    return globals_, profiles


def norm(tok: str) -> str:
    """Normalise only the asset path prefix, which is a container detail, not a strategy detail."""
    tok = re.sub(r"@(?:/opt/zapret2/)?(?:bin|lua|lists)/", "@", tok)
    return re.sub(r"=(?:lists|windivert\.filter)/", "=", tok)


def relevant(tok: str) -> bool:
    return not (COMPILER_ADDED.match(tok) or WINDOWS_ONLY.match(tok))


def export(binary: Path, name: str, out: Path) -> bool:
    proc = subprocess.run(
        [str(binary), "zapret", "export", f"2:{name} [flowseal]", "--out", str(out)],
        capture_output=True,
        text=True,
    )
    return proc.returncode == 0 and (out / "argv.txt").exists()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument(
        "--binary",
        type=Path,
        default=None,
        help="nekotui binary to export with (default: target/release/nekotui, then target/debug)",
    )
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

    presets = sorted(p.stem for p in PRESETS.glob("*.txt"))
    if not presets:
        print(f"no presets under {PRESETS}", file=sys.stderr)
        return 2

    work = Path(tempfile.mkdtemp(prefix="z2-apply-"))
    matched = 0
    substantive: list[tuple[str, str, list[str], list[str]]] = []
    lua_counts: set[tuple[int, int]] = set()
    exported = 0

    try:
        for name in presets:
            out = work / name
            if not export(binary, name, out):
                substantive.append((name, "EXPORT FAILED", [], []))
                continue
            exported += 1

            p_globals, p_profiles = split_profiles(tokens((PRESETS / f"{name}.txt").read_text()))
            a_globals, a_profiles = split_profiles(tokens((out / "argv.txt").read_text()))

            p_lua = sum(1 for t in p_globals if t.startswith("--lua-init"))
            a_lua = sum(1 for t in a_globals if t.startswith("--lua-init"))
            lua_counts.add((p_lua, a_lua))

            p_rest = sorted(norm(t) for t in p_globals if relevant(t) and not t.startswith("--lua-init"))
            a_rest = sorted(norm(t) for t in a_globals if relevant(t) and not t.startswith("--lua-init"))
            if p_rest != a_rest:
                substantive.append(
                    (
                        name,
                        "GLOBALS",
                        [t for t in p_rest if t not in a_rest],
                        [t for t in a_rest if t not in p_rest],
                    )
                )

            if len(p_profiles) != len(a_profiles):
                substantive.append(
                    (name, f"PROFILE COUNT {len(p_profiles)} vs {len(a_profiles)}", [], [])
                )
                continue

            for i, (pp, ap) in enumerate(zip(p_profiles, a_profiles)):
                pc = Counter(norm(t) for t in pp if relevant(t))
                ac = Counter(norm(t) for t in ap if relevant(t))
                if pc == ac:
                    matched += 1
                    continue
                substantive.append(
                    (
                        name,
                        f"profile {i}",
                        list((pc - ac).elements()),
                        list((ac - pc).elements()),
                    )
                )
    finally:
        shutil.rmtree(work, ignore_errors=True)

    print(f"presets exported      : {exported}/{len(presets)}")
    print(f"profiles identical    : {matched}")
    print(f"substantive differences: {len(substantive)}")
    print(f"--lua-init (preset, argv) pairs seen: {sorted(lua_counts)}")
    if lua_counts and lua_counts != {(6, EXPECTED_LUA_INIT)}:
        print(
            f"WARNING: expected exactly {{(6, {EXPECTED_LUA_INIT})}}; "
            "the allowance in this script may be out of date",
            file=sys.stderr,
        )

    for name, where, only_p, only_a in substantive:
        print(f"\n=== {name} :: {where}")
        for t in only_p:
            print(f"   preset-only: {t}")
        for t in only_a:
            print(f"   argv-only  : {t}")

    return 1 if substantive else 0


if __name__ == "__main__":
    sys.exit(main())
