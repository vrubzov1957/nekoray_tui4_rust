#!/usr/bin/env python3
"""Check the vendored zapret2 presets against the z1→z2 porting contract.

`docs/zapret-z1-to-z2-adaptation.md` states what a faithful port of a zapret1 strategy to `nfqws2`
has to satisfy. Most of that contract is about *meaning* and can only be checked by measuring
(§5). Six rules are structural, and this script is those six: they are the ones that were already
broken in a preset the project ships, so they are the ones worth a gate.

Why a lint rather than a rewrite. The presets stay in the community's own `--lua-desync` dialect,
because that is the format the people who write these strategies edit — translating them into a form
only this project can regenerate would make the corpus unmaintainable by the community it comes from
(ADR-0194). What we owe instead is a check that says, at vendoring time, whether a port is faithful.
A rewrite would have to be repeated on every upstream revision; a check is repeated by a machine.

Rules:

* **P1 — no zapret1 flag in a zapret2 preset.** `--dpi-desync*` is `nfqws`'s option family; `nfqws2`
  has no such option. A preset carrying one was copied rather than translated, and the flag is at
  best ignored and at worst fatal.
* **P2 — a step that forges `tcp_ack` must also carry `tcp_ts_up`.** `nfqws1` did not preserve TCP
  option order, so the timestamp option always came first; `nfqws2` does, and Linux drops a
  valid-seq/invalid-ack packet *only* when the timestamp option leads (`docs/manual.md:3616,3629`,
  `lua/zapret-lib.lua:923`). Without it the forged segment is accepted and the split is defeated.
  This is the rule the shipped `general FAKE TLS AUTO v2` broke on twelve steps.
* **P3 — every `blob=` name resolves.** It is declared by a `--blob=` in the same file, is one of the
  three blobs the engine registers itself (`nfq2/nfqws.c:1971-1977`), or is a `0x…` literal. A name
  that resolves to nothing is a step the engine skips at runtime with a log line nobody reads.
* **P4 — `zapret-lib` loads first.** The other modules call into it at load time; a preset that
  initialises them first depends on the engine's own load order rather than on its own text.
* **P5 — a step that sends the real payload must not forge a header field.** `multisplit` and
  `multidisorder` transmit `desync.dis.payload`, and they call `rawsend_payload_segmented` with no
  options argument, so `rawsend_dissect_segmented` applies `desync_opts(desync)` — the whole fooling
  set — to those real segments (`lua/zapret-lib.lua:1233`, `lua/zapret-antidpi.lua:483`). `tcp_ts`
  then rewrites the real segment's timestamp, `tcp_ack` forges its acknowledgement, `tcp_seq` moves it
  and `tcp_md5` adds a header the peer never negotiated. `fakedsplit` shows the intended shape: it
  passes an explicit `opts_orig` and its own comment says «do not apply fooling to original parts
  except tcp_ts_up» (`lua/zapret-antidpi.lua:826`); `hostfakesplit` documents «FOOLING AND REPEATS
  APPLIED ONLY TO FAKES» (`:699`). Two presets shipped with the wrong shape — `general ALT11`,
  `general FAKE TLS AUTO ALT3` (both `multisplit` + `tcp_ts`) and `general FAKE TLS AUTO v2`
  (`multidisorder` + `tcp_ack`) — and all three measured `harmful` until that one argument was
  removed (`ADR-0199`).
  `repeats` and `tcp_ts_up` are deliberately **not** refused here, and that is a measurement rather
  than a reading of the contract: `general FAKE TLS AUTO ALT2` carries `repeats=8` on six
  `multisplit` steps and measures `reachable 9/9`, and `general ALT11` with `repeats=8` kept and only
  `tcp_ts` removed answered `google 200` three times. Duplicating a real segment at the same sequence
  number is wasteful; it is not what broke the flow.
* **P6 — a `fake`'s `tcp_seq` shift must park it outside the stream.** The receiver keeps whichever
  segment arrives first, so a fake shifted by two bytes overlaps the real payload by all but two and
  *is* the payload: the server then reads a TLS record whose length field is off by two and resets the
  connection. The corpus contains both values and both outcomes — every preset using `tcp_seq=2`
  (`general ALT8`, `general FAKE TLS AUTO ALT`, `general SIMPLE FAKE ALT`) measured `harmful`, and
  every preset using `tcp_seq=1000` (`general ALT4`, `general FAKE TLS AUTO ALT2`) measured
  `reachable 9/9`. 1000 is therefore the threshold, and it is a measurement rather than a theory:
  `tcp_ts` (as in `general SIMPLE FAKE ALT2`) is the other way to make the receiver drop the fake, and
  a preset using it passes this rule by not using `tcp_seq` at all.

Usage:

    scripts/zapret-z2-port-lint.py                       # the committed corpus
    scripts/zapret-z2-port-lint.py --presets-dir <clone>  # a fresh checkout, before vendoring

Exit status: 0 when every preset passes, 1 when any rule fires.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_PRESETS = ROOT / "fixtures" / "zapret2" / "presets"

# The blobs the engine registers before any `--blob=` runs (`nfq2/nfqws.c:1971-1977`). A preset may
# name them without declaring them, and a lint that demanded a declaration would be wrong.
ENGINE_BLOBS = {"fake_default_tls", "fake_default_http", "fake_default_quic"}

# `--blob=<name>:<source>` declares; `blob=<name>` inside a `--lua-desync` reference.
DECL = re.compile(r"--blob=([^:\s]+):")
REF = re.compile(r"(?:^|:)blob=([^:\s]+)")
LUA_DESYNC = re.compile(r"--lua-desync=(\S+)")
LUA_INIT = re.compile(r"--lua-init=(\S+)")
Z1_FLAG = re.compile(r"--dpi-desync[\w-]*")

# The desync functions that transmit the real payload. `multisplit` and `multidisorder` call
# `rawsend_payload_segmented` with no options, so `rawsend_dissect_segmented` hands them the whole
# `desync_opts()` fooling set (`lua/zapret-antidpi.lua:483`, `lua/zapret-lib.lua:1233`).
REAL_DATA_FUNCS = {"multisplit", "multidisorder", "split", "disorder"}

# The desync functions that transmit a forged payload, where fooling and `repeats` belong.
FAKE_FUNCS = {"fake", "fakedsplit", "hostfakesplit"}

# Args that forge a header field the peer's TCP stack reads. On a fake they are the point; on a real
# segment they corrupt it. `repeats` and `tcp_ts_up` are NOT here: both were measured harmless on a
# real `multisplit` (`general FAKE TLS AUTO ALT2` 9/9 with `repeats=8`, and `general ALT11` answering
# 200 with `repeats=8` and only `tcp_ts` removed) — see P5 in the module docstring.
REAL_DATA_FOOLING = re.compile(r"^(tcp_ts|tcp_ack|tcp_seq|tcp_md5)(=.*)?$")
TCP_SEQ = re.compile(r"^tcp_seq=(-?\d+)$")

# The smallest `tcp_seq` shift measured to work in this corpus. See P6 in the module docstring: the
# three presets that used 2 measured `harmful`, the two that used 1000 measured `reachable 9/9`.
MIN_FAKE_SEQ_SHIFT = 1000


def body(text: str) -> str:
    """The preset without its comments.

    Comments are stripped before any rule runs, and that is not a detail: `bobr/general ALT13
    mod+TIMER` documents its own `--lua-init` order in a comment that *quotes* a `--lua-init` line,
    so a lint reading comments would report the preset for describing itself correctly.
    """
    return "\n".join(
        line for line in text.splitlines() if not line.strip().startswith("#")
    )


def profiles(text: str) -> list[list[str]]:
    """Split a preset into profiles at `--new`, dropping comments and blank lines."""
    out: list[list[str]] = [[]]
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line == "--new":
            out.append([])
            continue
        out[-1].append(line)
    return [profile for profile in out if profile]


def check(path: Path) -> list[str]:
    """Every rule violation in one preset, as `line: message` strings."""
    text = body(path.read_text(encoding="utf-8", errors="replace"))
    problems: list[str] = []
    declared = {name for name in DECL.findall(text)}
    declared |= ENGINE_BLOBS

    # P1 — a zapret1 flag. Checked over the whole file: an occurrence anywhere is a copy-paste that
    # was never translated, and a per-profile report would repeat the same line N times.
    for match in Z1_FLAG.finditer(text):
        problems.append(
            f"P1 {match.group(0)} is a zapret1 option and does not exist in nfqws2"
        )

    # P4 — the library loads first. Only the first `--lua-init` can be wrong: it is the one that has
    # to be the library.
    inits = LUA_INIT.findall(text)
    if inits and "zapret-lib" not in Path(inits[0]).name:
        problems.append(
            f"P4 the first --lua-init is {inits[0]!r}; zapret-lib has to load before the modules "
            "that call into it"
        )

    for number, profile in enumerate(profiles(text), start=1):
        for line in profile:
            step = LUA_DESYNC.search(line)
            if step is None:
                continue
            args = step.group(1)
            func = args.split(":")[0]
            parts = args.split(":")[1:]

            # P2 — a forged ack without the option order that makes Linux drop it. Scoped to fakes:
            # a real segment must not forge an ack at all, and that is P5's business rather than
            # something `tcp_ts_up` can repair.
            if func not in REAL_DATA_FUNCS and "tcp_ack=" in args and "tcp_ts_up" not in args:
                problems.append(
                    f"P2 profile {number}: forges tcp_ack without tcp_ts_up — "
                    f"{func} step; nfqws2 preserves option order, so the forged "
                    "segment is accepted"
                )

            # P5 — a forged header field on the real payload.
            if func in REAL_DATA_FUNCS:
                offending = [part for part in parts if REAL_DATA_FOOLING.match(part)]
                if offending:
                    problems.append(
                        f"P5 profile {number}: {func} sends the real payload and forges "
                        f"{','.join(offending)} — the whole fooling set reaches the real "
                        "segments, so the peer reads a rewritten header"
                    )

            # P6 — a fake parked inside the stream.
            if func in FAKE_FUNCS:
                for part in parts:
                    shift = TCP_SEQ.match(part)
                    if shift and abs(int(shift.group(1))) < MIN_FAKE_SEQ_SHIFT:
                        problems.append(
                            f"P6 profile {number}: {func} shifts tcp_seq by "
                            f"{shift.group(1)}, less than the {MIN_FAKE_SEQ_SHIFT} needed to park "
                            "the fake outside the stream — the receiver keeps the fake and the real "
                            "payload is lost"
                        )

            # P3 — a blob reference that resolves to nothing.
            for name in REF.findall(args):
                if name.startswith("0x") or name in declared:
                    continue
                problems.append(
                    f"P3 profile {number}: blob {name!r} is neither declared in this file nor "
                    "registered by the engine"
                )
    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--presets-dir",
        type=Path,
        default=DEFAULT_PRESETS,
        help="where the presets are (default: the committed corpus)",
    )
    parser.add_argument(
        "--quiet", action="store_true", help="print only the presets that fail"
    )
    args = parser.parse_args(argv)

    presets = sorted(args.presets_dir.rglob("*.txt"))
    if not presets:
        print(f"no presets under {args.presets_dir}", file=sys.stderr)
        return 1

    failed = 0
    for path in presets:
        problems = check(path)
        if problems:
            failed += 1
            print(f"FAIL {path.relative_to(args.presets_dir)}")
            for problem in problems:
                print(f"     {problem}")
        elif not args.quiet:
            print(f"ok   {path.relative_to(args.presets_dir)}")

    total = len(presets)
    print(f"\n{total - failed} of {total} presets satisfy P1-P6")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
