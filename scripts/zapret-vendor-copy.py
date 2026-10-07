#!/usr/bin/env python3
"""Copy the ZapretGUI installer's asset corpus into the repository.

The vendoring rule this script exists to enforce, stated once:

    An input that exists in a **public git repository** is copied by a script and pinned by a
    **commit**. An input that exists **only inside the distribution archive** is copied into the
    repository and pinned by the **archive digest** — recorded in `upstream/zapretgui.toml`.

Everything this script touches is in the second category, so every copy is recorded afterwards in
that manifest. See `fixtures/zapret/README.md` ("Which inputs a script may fetch") for the rule and
`scripts/zapret-vendor-candidates.py` for the gate funnel that decides which *presets* are worth
having; this script is deliberately about the *files a preset names*, not about whether the preset
is any good.

# What it never does

**It never overwrites a committed file.** The z1 asset tree mixes two upstreams: sixteen files come
from Flowseal and their digests are asserted by the golden tests. A ZapretGUI file with the same
basename but different bytes would silently invalidate them. So a name that already exists is
either *identical* (skipped, no work) or a *conflict* (reported, ours kept, and the conflict is the
thing a human has to look at).

Usage:
    python3 scripts/zapret-vendor-copy.py --source /path/to/exe_Zapret/Stable [--dry-run]
"""

from __future__ import annotations

import argparse
import hashlib
import shutil
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

# The destinations. `z1` is flat because the z1 converter resolves `--hostlist=lists/x.txt` to the
# basename; `z2` keeps the `bin/`/`lists/` shape because the z2 fixture tree already does.
Z1_ASSETS = REPO / "fixtures" / "zapret" / "assets"
Z2_ASSETS = REPO / "fixtures" / "zapret2" / "assets"
Z2_LUA = REPO / "fixtures" / "zapret2" / "lua"
CORPUS = REPO / "fixtures" / "zapret" / "corpus"

# `.py` is a generator (`gen_chrome_ch.py`), not a payload; `.exe`/`.dll`/`.sys` are Windows
# binaries our Linux exit cannot use.
SKIP_SUFFIXES = {".py", ".exe", ".dll", ".sys", ".pdb"}
TEXT_SUFFIXES = {".txt", ".lua", ".hex", ".json"}


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def normalise_text(data: bytes) -> bytes:
    """CRLF -> LF, the same normalisation the `.bat` corpus gets on copy."""
    return data.replace(b"\r\n", b"\n")


class Copier:
    def __init__(self, dry_run: bool) -> None:
        self.dry_run = dry_run
        self.copied: list[tuple[str, int]] = []
        self.skipped: list[str] = []
        self.conflicts: list[tuple[str, str, str]] = []

    def put(self, source: Path, destination: Path, category: str) -> None:
        if source.suffix.lower() in SKIP_SUFFIXES:
            return

        data = source.read_bytes()
        if source.suffix.lower() in TEXT_SUFFIXES:
            data = normalise_text(data)

        if destination.exists():
            if sha256(destination) == sha256(source) or destination.read_bytes() == data:
                self.skipped.append(f"{category}:{destination.name}")
                return
            self.conflicts.append(
                (f"{category}:{destination.name}", sha256(destination), sha256(source))
            )
            return

        if not self.dry_run:
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(data)
        self.copied.append((f"{category}:{destination.name}", len(data)))

    def copy_dir(self, source_dir: Path, destinations: list[Path], category: str) -> None:
        if not source_dir.is_dir():
            print(f"  ! missing source directory: {source_dir}", file=sys.stderr)
            return
        for entry in sorted(source_dir.iterdir()):
            if not entry.is_file():
                continue
            for destination in destinations:
                self.put(entry, destination / entry.name, category)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--source",
        required=True,
        type=Path,
        help="the unpacked installer tree (…/exe_Zapret/Stable)",
    )
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()

    source: Path = args.source
    if not source.is_dir():
        print(f"source is not a directory: {source}", file=sys.stderr)
        return 2

    mode = "DRY RUN" if args.dry_run else "copying"
    print(f"{mode} from {source}\n")

    copier = Copier(args.dry_run)

    # 1. Payload blobs. The z1 tree is flat; the z2 tree keeps `bin/`.
    copier.copy_dir(source / "bin", [Z1_ASSETS, Z2_ASSETS / "bin"], "bin")
    # 2. Lists. Only `lists/base` carries anything — `lists/user` is where a *user* puts theirs.
    copier.copy_dir(source / "lists" / "base", [Z1_ASSETS, Z2_ASSETS / "lists"], "lists")
    # 3. Lua modules, vendored whole: they are what a future G2 extension would need.
    copier.copy_dir(source / "lua", [Z2_LUA], "lua")
    # 4. The preset corpus, as **source**. Nothing imports these wholesale — the gate funnel
    #    (`zapret-vendor-candidates.py`) is what decides which of them are worth having.
    copier.copy_dir(source / "presets" / "winws1_builtin", [CORPUS / "winws1"], "winws1")
    copier.copy_dir(source / "presets" / "winws2_builtin", [CORPUS / "winws2"], "winws2")

    total = sum(size for _, size in copier.copied)
    print(f"copied    {len(copier.copied)} files ({total:,} bytes)")
    print(f"skipped   {len(copier.skipped)} (already present, byte-identical)")
    print(f"conflicts {len(copier.conflicts)} (a committed file with the same name differs)")

    if copier.conflicts:
        print("\nOurs is kept in every conflict below — the digests are what a human compares:")
        for name, ours, theirs in copier.conflicts:
            print(f"  {name}\n    ours   {ours}\n    theirs {theirs}")

    if args.dry_run:
        print("\n(dry run — nothing written)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
