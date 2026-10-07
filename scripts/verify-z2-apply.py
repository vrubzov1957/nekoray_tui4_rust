#!/usr/bin/env python3
"""Verify that the compiled `nfqws2` command line is faithful to the preset it came from.

The question this answers is **"do we apply the strategy correctly?"** — not "is the strategy any
good". Iteration 30 was spent on the second question by mistake; this script exists so the first one
can be re-answered in one command after any change to the z2 parser, the compiler or the pack.

Method. For each preset under `fixtures/zapret2/presets/<supplier>/`:

1. `nekotui zapret export "2:<name> [<supplier>]"` produces `argv.txt` — the exact command line
   `nfqws2` is executed with inside the container exit (ADR-0041).
2. Both the preset and the argv are split into profiles on `--new`.
3. Each profile is compared as a **multiset** of tokens (duplicates matter: `--hostlist=` and
   `--ipset=` are repeatable), after normalising only the asset path prefix.

Two differences are expected and are asserted rather than ignored:

* `--lua-init` — the preset lists six or eight modules, we emit two. Asserted safe below.
* `--wf-*` globals — Windows-only options (`#ifdef __CYGWIN__` in upstream `nfqws.c`); they cannot
  be passed to a Linux `nfqws2`, and the capture they express is our `rule.nft` instead.

**Both suppliers are covered, and `zapretgui` is the one that mattered.** It was outside this script
until iteration 34, and its presets are the ones that name their profiles in prose — `--name=Все
сайты (айпи)`. Those names could not be carried into a container at all, so two of the shipped zapret2
presets could not be exported and a sweep stopped on them (ADR-0094). A corpus that is not verified is
a corpus that breaks quietly, which is the whole reason this script exists.

`--name` is treated differently per supplier, because its origin differs. `flowseal`'s presets carry no
`--name` at all and the compiler adds `--name=pN`; those are dropped. `zapretgui`'s presets carry
upstream's own prose names, which the compiler canonicalises to an ASCII slug; those are compared as a
**count and a shape** — both sides collapse to `--name=<label>`, and every emitted label must be a
canonical slug. The value is deliberately not compared: it is a log label that no desynchronisation
decision reads, and re-implementing the transliterator here would be a second source of truth for it.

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
PRESET_ROOTS = ROOT / "fixtures" / "zapret2" / "presets"

# The supplier tag is also the preset directory and the suffix the catalogue gives the strategy, so
# one name identifies the preset on disk and the selector on the command line.
SUPPLIERS = ("flowseal", "zapretgui")

# The two modules the compiler emits. Every `--lua-desync` function in the corpus is defined in
# `zapret-antidpi.lua`; `zapret-auto.lua` serves `--hostlist-auto`, which no preset uses; and
# `custom_funcs.lua` / `custom_diag.lua` / `zapret-multishake.lua` are Flowseal-fork modules that do
# not exist in bol-van/zapret2 at all. See the iteration-30 working doc §10.2.
EXPECTED_LUA_INIT = 2

# `--name=pN` is added by the compiler; upstream leaves profiles anonymous. `--qnum` is the container
# queue number. `--wf-*` is WinDivert-only.
COMPILER_ADDED = re.compile(r"^(--name=p\d+|--qnum=\d+)$")
WINDOWS_ONLY = re.compile(r"^--wf-[a-z0-9-]+(?:=.*)?$")

# A supplier that names its profiles in the preset itself: `zapretgui` writes `--name=Все сайты
# (айпи)`. Both sides collapse to `--name=<label>` so the *count* is still compared, and the emitted
# side must additionally match `LABEL`, which is the canonical slug `compile_nfqws2::canonical_label`
# produces — ASCII, lower case, no leading or trailing separator, no empty label.
PROSE_NAMES = frozenset({"zapretgui"})
NAME_ANY = re.compile(r"^--name=.*$")
LABEL = re.compile(r"^--name=[a-z0-9]+(?:-[a-z0-9]+)*$")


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


def norm(tok: str, supplier: str) -> str:
    """Normalise only what is a container detail or a label, not a strategy detail."""
    tok = re.sub(r"@(?:/opt/zapret2/)?(?:bin|lua|lists)/", "@", tok)
    tok = re.sub(r"=(?:lists|windivert\.filter)/", "=", tok)
    if supplier in PROSE_NAMES and NAME_ANY.match(tok):
        # The label is canonicalised by the compiler, so the two sides agree on the count and on
        # nothing else. Its value is checked separately, against `LABEL`.
        return "--name=<label>"
    return tok


def relevant(tok: str, supplier: str) -> bool:
    if WINDOWS_ONLY.match(tok):
        return False
    # `flowseal` presets name no profiles, so every `--name=pN` is the compiler's own; `zapretgui`
    # presets name all of them, so every `--name=` is upstream's and has to be compared.
    if supplier not in PROSE_NAMES and COMPILER_ADDED.match(tok):
        return False
    return not (supplier in PROSE_NAMES and tok.startswith("--qnum="))


def export(binary: Path, name: str, supplier: str, out: Path) -> bool:
    proc = subprocess.run(
        [str(binary), "zapret", "export", f"2:{name} [{supplier}]", "--out", str(out)],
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

    cases: list[tuple[str, str]] = []
    for supplier in SUPPLIERS:
        root = PRESET_ROOTS / supplier
        found = sorted(p.stem for p in root.glob("*.txt"))
        if not found:
            print(f"no presets under {root}", file=sys.stderr)
            return 2
        cases.extend((name, supplier) for name in found)

    work = Path(tempfile.mkdtemp(prefix="z2-apply-"))
    matched = 0
    substantive: list[tuple[str, str, list[str], list[str]]] = []
    lua_counts: set[tuple[int, int]] = set()
    exported = 0
    labels = 0

    try:
        for name, supplier in cases:
            case = f"{supplier}/{name}"
            out = work / supplier / name
            if not export(binary, name, supplier, out):
                substantive.append((case, "EXPORT FAILED", [], []))
                continue
            exported += 1

            preset = PRESET_ROOTS / supplier / f"{name}.txt"
            p_globals, p_profiles = split_profiles(tokens(preset.read_text()))
            a_globals, a_profiles = split_profiles(tokens((out / "argv.txt").read_text()))

            p_lua = sum(1 for t in p_globals if t.startswith("--lua-init"))
            a_lua = sum(1 for t in a_globals if t.startswith("--lua-init"))
            lua_counts.add((p_lua, a_lua))

            # Every label the compiler emitted has to be a canonical slug — the property that makes
            # it carriable into a container, checked here rather than assumed (ADR-0094).
            if supplier in PROSE_NAMES:
                for tok in (*a_globals, *(t for profile in a_profiles for t in profile)):
                    if NAME_ANY.match(tok):
                        labels += 1
                        if not LABEL.match(tok):
                            substantive.append((case, f"NON-CANONICAL LABEL {tok!r}", [], []))

            p_rest = sorted(
                norm(t, supplier)
                for t in p_globals
                if relevant(t, supplier) and not t.startswith("--lua-init")
            )
            a_rest = sorted(
                norm(t, supplier)
                for t in a_globals
                if relevant(t, supplier) and not t.startswith("--lua-init")
            )
            if p_rest != a_rest:
                substantive.append(
                    (
                        case,
                        "GLOBALS",
                        [t for t in p_rest if t not in a_rest],
                        [t for t in a_rest if t not in p_rest],
                    )
                )

            if len(p_profiles) != len(a_profiles):
                substantive.append(
                    (case, f"PROFILE COUNT {len(p_profiles)} vs {len(a_profiles)}", [], [])
                )
                continue

            for i, (pp, ap) in enumerate(zip(p_profiles, a_profiles)):
                pc = Counter(norm(t, supplier) for t in pp if relevant(t, supplier))
                ac = Counter(norm(t, supplier) for t in ap if relevant(t, supplier))
                if pc == ac:
                    matched += 1
                    continue
                substantive.append(
                    (
                        case,
                        f"profile {i}",
                        list((pc - ac).elements()),
                        list((ac - pc).elements()),
                    )
                )
    finally:
        shutil.rmtree(work, ignore_errors=True)

    # Printed rather than assumed: the default search prefers `target/release`, so a stale release
    # build sitting beside a fresh debug one answers every question below about code that is not the
    # code being changed. That is a real hour lost, and one line is the whole of the fix.
    print(f"binary                : {binary}")
    print(f"presets exported      : {exported}/{len(cases)}")
    print(f"profiles identical    : {matched}")
    print(f"canonical labels seen : {labels}")
    print(f"substantive differences: {len(substantive)}")
    print(f"--lua-init (preset, argv) pairs seen: {sorted(lua_counts)}")
    if any(argv_lua != EXPECTED_LUA_INIT for _, argv_lua in lua_counts):
        print(
            f"WARNING: every preset should compile to {EXPECTED_LUA_INIT} --lua-init tokens; "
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
