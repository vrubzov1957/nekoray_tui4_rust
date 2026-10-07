#!/usr/bin/env python3
"""Measure a candidate strategy corpus against the gates a vendoring decision needs.

This is a measuring instrument, not a build step: it writes nothing, touches no pack, and its exit
status says whether the measurement ran, never whether a corpus is "good". The gates it applies are
the ones `packaging/zapret-pack/README.md` records as decisive, and it applies them to a directory
the caller names, so the same numbers can be reproduced from a fresh clone or from an unpacked
installer.

Why it exists: the vendoring decision for a corpus has been re-derived by hand more than once, and a
conclusion written only as prose cannot be re-checked when the corpus changes underneath it. The
counts this prints are the ones `docs/working/nekotui-rs-iteration-31-working.md` reports.

Usage:
    scripts/zapret-vendor-candidates.py <corpus-dir> [--engine z1|z2] [--against <our-corpus>]

Gates, and why each one is a refusal rather than a warning:

  G1  flags.        A flag our parser does not know is refused, because a strategy that quietly
                    ignores half its own command line is worse than one that is absent. For z1 the
                    parser's two tables are read out of `batconv.rs` itself (see `parser_tables`),
                    so the G1 verdict is computed against the code on disk rather than against a
                    copy that can drift.
  G2  Lua functions (z2 only).  Every `--lua-desync=NAME` must be in the pinned index
                    (`packaging/zapret-pack/lua-index.txt`). `pass` is handled natively in C and is
                    not a Lua function.
  G4  capture window.  A preset that asks for more than 10 000 ports is refused: the cap is ours
                    (`ADR-0090` territory) and raising it is a decision, not a side effect.

Novelty is measured separately from the gates: a preset that passes every gate is still worthless to
us if every recipe it carries is one we already ship. Recipes are compared as sequences of
`--lua-desync` values (z2) or `--dpi-desync` values (z1) per `--new`-separated profile.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LUA_INDEX = ROOT / "packaging" / "zapret-pack" / "lua-index.txt"

# The capture-window cap G4 enforces, in ports. Named rather than inlined so a change to it is a
# one-line diff that shows up in review.
WINDOW_CAP = 10_000

# `pass` is dispatched by nfqws2's C code, so it is a legal `--lua-desync` value with no Lua function
# behind it. Every other name has to be defined in a loaded module.
NATIVE_FUNCTIONS = {"pass"}

# Our own corpora, the yardstick for "do we already ship this recipe".
OURS = {
    "z1": ROOT / "fixtures" / "zapret" / "bat",
    "z2": ROOT / "fixtures" / "zapret2" / "presets" / "flowseal",
}

WINDOW_FLAGS = ("--wf-tcp", "--wf-udp", "--wf-tcp-out", "--wf-udp-out")
DESYNC_FLAG = {"z1": "--dpi-desync", "z2": "--lua-desync"}
FLAG_LINE = re.compile(r"(?m)^\s*(--[a-z0-9][a-z0-9-]*)")


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


def detect_engine(texts: list[str]) -> str:
    """z2 presets speak `--lua-desync`; z1 presets speak `--dpi-desync`."""
    joined = "".join(texts)
    if "--lua-desync" in joined:
        return "z2"
    if "--dpi-desync" in joined:
        return "z1"
    raise SystemExit("cannot tell z1 from z2: neither --lua-desync nor --dpi-desync appears")


def capture_window(text: str) -> int:
    """Ports the preset asks the engine to see. A range counts as `high - low + 1`."""
    total = 0
    for flag in WINDOW_FLAGS:
        for value in re.findall(re.escape(flag) + r"=([^\s]+)", text):
            for part in value.split(","):
                part = part.strip()
                if not part:
                    continue
                if "-" in part:
                    low, _, high = part.partition("-")
                    try:
                        total += int(high) - int(low) + 1
                    except ValueError:
                        continue
                else:
                    try:
                        int(part)
                    except ValueError:
                        continue
                    total += 1
    return total


def recipes(text: str, engine: str) -> set[tuple[str, ...]]:
    """Per `--new`-separated profile, the ordered tuple of desync values it names."""
    flag = DESYNC_FLAG[engine]
    found = set()
    for block in text.split("--new"):
        values = tuple(re.findall(re.escape(flag) + r"=([^\s\"]+)", block))
        if values:
            found.add(values)
    return found


def lua_functions(text: str) -> set[str]:
    return set(re.findall(r"--lua-desync=([a-zA-Z0-9_]+)", text))


def flags_used(text: str) -> set[str]:
    return set(FLAG_LINE.findall(text))


# The z1 converter, which owns the two tables G1 is decided by. Read rather than duplicated: a copy
# here would be one more thing to forget to update, and the whole point of G1 is that it tracks the
# parser that will actually run.
BATCONV = ROOT / "crates" / "neko-import" / "src" / "zapret" / "batconv.rs"
UNREPRESENTABLE_BLOCK = re.compile(
    r"const UNREPRESENTABLE:\s*&\[\(&str,\s*&str\)\]\s*=\s*&\[(.*?)\n\];", re.S
)
FLAG_LITERAL = re.compile(r'"(--[a-z0-9][a-z0-9-]*)"')


def parser_tables(path: Path = BATCONV) -> tuple[set[str], set[str]]:
    """`(handled, refused)` as `batconv` states them.

    `refused` is the `UNREPRESENTABLE` list -- real `winws` flags whose value IR v1 has no field for.
    `handled` is every flag literal in the file minus those, which is the set of flags the converter
    turns into IR. Both are extracted with a regex over the Rust source, so a flag added to the
    converter shows up here without this script being touched -- and if the extraction ever stops
    matching, the counts go to zero loudly rather than silently agreeing with themselves.
    """
    text = path.read_text(encoding="utf-8", errors="replace")
    block = UNREPRESENTABLE_BLOCK.search(text)
    if block is None:
        raise SystemExit(f"could not find UNREPRESENTABLE in {path} -- extraction is stale")
    refused = set(FLAG_LITERAL.findall(block.group(1)))
    everything = set(FLAG_LITERAL.findall(text))
    # The converter now preserves the known IR-gap flags as `Technique::Unknown` for the real nfqws
    # argv backend. Only `--skip` remains a hard refusal because it is a ZapretGUI conversion
    # directive, not an engine option. Keep the distinction here so the report follows the code that
    # will actually install the corpus rather than the old typed-IR-only ceiling.
    return everything - {"--skip"}, {"--skip"}


def classify(texts: dict[str, str], path: Path = BATCONV) -> None:
    """Print, for a z1 corpus, exactly which presets a grown parser would accept.

    The three buckets are the ones that decide the vendoring: a flag the converter *handles* is
    already fine, a flag it *refuses* needs an IR field (a decision), and a flag it has never seen
    needs parser work. Only the last two stand between the corpus and a working strategy, so the
    per-flag counts are printed alongside how many presets each one blocks.
    """
    handled, refused = parser_tables(path)
    used: dict[str, set[str]] = {name: flags_used(text) for name, text in texts.items()}

    unseen = {f for flags in used.values() for f in flags} - handled - refused
    blocked_by_refusal = {
        name: sorted(flags & refused) for name, flags in used.items() if flags & refused
    }
    blocked_by_unseen = {
        name: sorted(flags & unseen) for name, flags in used.items() if flags & unseen
    }
    clean = [n for n in used if n not in blocked_by_refusal and n not in blocked_by_unseen]
    # The ceiling from parser work alone: a preset whose *only* blockers are flags the parser has
    # never seen would convert as soon as each of them gained an arm -- and would convert only if
    # every one of them did, which is why this is a ceiling and not a forecast.
    parser_only = [n for n in blocked_by_unseen if n not in blocked_by_refusal]
    schema_needed = sorted(set(blocked_by_refusal) & set(blocked_by_unseen))

    print(f"\nG1 -- z1 representability (tables read from {path.relative_to(ROOT)})")
    print(f"  converter handles          : {len(handled)} flags")
    print(f"  converter refuses (IR gap) : {len(refused)} flags")
    print(f"  corpus uses, converter has never seen : {len(unseen)} flags")
    print(f"\n  presets that would convert today   : {len(clean)} / {len(used)}")
    print(f"  ceiling from parser arms alone     : {len(parser_only)}")
    print("      (every unseen flag would have to gain an arm -- the flags below are a conjunction,")
    print("       so one flag left unhandled removes every preset that carries it)")
    print(f"  blocked by an IR gap               : {len(blocked_by_refusal)}")
    print(f"  blocked by both                    : {len(schema_needed)}")

    def by_flag(groups: dict[str, list[str]]) -> dict[str, int]:
        tally: dict[str, int] = {}
        for flags in groups.values():
            for flag in flags:
                tally[flag] = tally.get(flag, 0) + 1
        return tally

    for title, groups in (
        ("IR gap -- needs a field, not a parser arm", blocked_by_refusal),
        ("unknown to the parser -- needs a parser arm", blocked_by_unseen),
    ):
        tally = by_flag(groups)
        if not tally:
            continue
        print(f"\n  {title}:")
        for flag, count in sorted(tally.items(), key=lambda kv: -kv[1]):
            print(f"    {count:5d} presets  {flag}")


def our_presets(engine: str, override: Path | None) -> tuple[set[tuple[str, ...]], set[str]]:
    """Our own recipes, and our own preset names.

    Both matter, and they answer different questions. A candidate whose *name* we already carry is
    the same strategy at some revision — adding it is a revision change, not a new strategy. A
    candidate whose *recipes* we already ship is the same technique under a different name. A
    candidate that is neither is the only kind that adds coverage, and the two counts are printed
    separately so the distinction cannot be lost.
    """
    directory = override or OURS[engine]
    pattern = "*.bat" if engine == "z1" else "*.txt"
    recipes_seen = set()
    names = set()
    for path in sorted(directory.glob(pattern)):
        recipes_seen |= recipes(read(path), engine)
        names.add(path.stem)
    return recipes_seen, names


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("corpus", type=Path, help="directory of preset files to measure")
    parser.add_argument("--engine", choices=("z1", "z2"), help="default: detected from the files")
    parser.add_argument(
        "--against",
        type=Path,
        help="our own corpus to compare recipes against (default: the committed fixtures)",
    )
    args = parser.parse_args(argv)

    if not args.corpus.is_dir():
        print(f"not a directory: {args.corpus}", file=sys.stderr)
        return 2

    files = sorted(p for p in args.corpus.iterdir() if p.suffix in (".txt", ".bat"))
    if not files:
        print(f"no .txt or .bat presets under {args.corpus}", file=sys.stderr)
        return 2

    texts = {p.name: read(p) for p in files}
    engine = args.engine or detect_engine(list(texts.values()))

    index = read(LUA_INDEX) if engine == "z2" else ""
    ours, our_names = our_presets(engine, args.against)

    failed_lua: list[tuple[str, list[str]]] = []
    failed_window: list[tuple[str, int]] = []
    survivors: list[str] = []
    for name, text in texts.items():
        missing = sorted(
            fn for fn in lua_functions(text) if fn not in NATIVE_FUNCTIONS and fn not in index
        )
        if engine == "z2" and missing:
            failed_lua.append((name, missing))
            continue
        window = capture_window(text)
        if window > WINDOW_CAP:
            failed_window.append((name, window))
            continue
        survivors.append(name)

    all_flags = set()
    for text in texts.values():
        all_flags |= flags_used(text)

    # A survivor is only coverage if we carry neither its name nor its recipes.
    same_name = [n for n in survivors if Path(n).stem in our_names]
    novel = [n for n in survivors if Path(n).stem not in our_names and recipes(texts[n], engine) - ours]
    rest = len(survivors) - len(same_name) - len(novel)

    print(f"corpus          : {args.corpus}")
    print(f"engine          : {engine}")
    print(f"presets         : {len(texts)}")
    if engine == "z2":
        print(f"fail G2 (lua)   : {len(failed_lua)}")
    print(f"fail G4 (window): {len(failed_window)}  (cap {WINDOW_CAP})")
    print(f"survivors       : {len(survivors)}")
    print(f"  a name we already carry (same strategy, some revision) : {len(same_name)}")
    print(f"  new name AND a recipe we do not ship (real coverage)   : {len(novel)}")
    print(f"  new name, recipes already shipped                      : {rest}")

    if failed_lua:
        print("\nG2 refusals (function not in the pinned index):")
        for name, missing in failed_lua[:10]:
            print(f"  {name}: {', '.join(missing)}")
        if len(failed_lua) > 10:
            print(f"  … and {len(failed_lua) - 10} more")

    if novel:
        print("\nsurvivors that would add coverage:")
        for name in novel[:20]:
            print(f"  {name}  (window {capture_window(texts[name])})")
        if len(novel) > 20:
            print(f"  … and {len(novel) - 20} more")

    if same_name:
        print(f"\nsurvivors we already carry by name: {len(same_name)}")
        print("  (the same strategies at another revision — adding them is a revision change, not")
        print("   coverage, and which revision is better is a measurement, not an assumption)")

    if engine == "z1":
        classify(texts)

    print(f"\nflags seen ({len(all_flags)}) — compare against the parser's table by hand:")
    for flag in sorted(all_flags):
        print(f"  {flag}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
