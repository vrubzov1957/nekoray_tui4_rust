#!/usr/bin/env python3
"""Move inline `#[cfg(test)] mod ... { }` blocks out of large files into their own files.

This is a mechanical, behaviour-neutral operation:

  * module boundaries come from the same scanner as `rs_metrics.py`;
  * the attribute (`#[cfg(test)]` or `#[cfg(all(test, feature = "..."))]`) is preserved verbatim;
    only `mod name { ... }` becomes `mod name;`;
  * the body is moved without edits (one indentation level is removed);
  * the submodule path follows Rust's rules: `foo.rs` -> `foo/name.rs`,
    `mod.rs`/`lib.rs`/`main.rs` -> `<dir>/name.rs`;
  * `use super::*` keeps meaning the same thing: the submodule gets the same parent it had before.

Therefore `cargo test` must pass without a single change to a test.

A module that uses `include_str!`/`include_bytes!`/`include!` with a path relative to the file is
skipped: after the move that path would resolve somewhere else. The two known cases in this
repository are handled by hand.

Usage:
  python3 scripts/extract_test_modules.py --dry-run crates/neko-tui/src/app.rs
  python3 scripts/extract_test_modules.py --min-lines 200 crates/neko-tui/src/app.rs
  python3 scripts/extract_test_modules.py --min-lines 200 --all

After a run: `cargo fmt` and `cargo test --workspace`.
"""

from __future__ import annotations

import argparse
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from rs_metrics import SKIP_DIRS, strip_code, test_module_spans  # noqa: E402

MOD_LINE = re.compile(r"^(\s*)mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{")


def destination(src: str, module: str) -> str:
    directory = os.path.dirname(src)
    stem = os.path.splitext(os.path.basename(src))[0]
    if stem in ("mod", "lib", "main"):
        return os.path.join(directory, module + ".rs")
    return os.path.join(directory, stem, module + ".rs")


def extract(path: str, min_lines: int, dry: bool) -> list[tuple[str, int, str]]:
    text = open(path, encoding="utf-8", errors="replace").read()
    masked = strip_code(text)
    spans = test_module_spans(text, masked)
    lines = text.splitlines(keepends=True)
    moved: list[tuple[str, int, str]] = []

    for start, end in reversed(spans):
        if end - start + 1 < min_lines:
            continue
        block = lines[start - 1:end]
        idx = next((i for i, line in enumerate(block) if MOD_LINE.match(line)), None)
        if idx is None:
            print(f"skip {path}:{start}: no `mod name {{` found", file=sys.stderr)
            continue
        m = MOD_LINE.match(block[idx])
        assert m is not None
        module = m.group(2)
        if m.group(1):
            print(f"skip {path}:{start}: nested module `{module}`", file=sys.stderr)
            continue

        body_text = "".join(block[idx:])
        # `include_str!`/`include_bytes!`/`include!` with a relative path resolve against the file:
        # after the move the path points elsewhere. Leave those modules where they are.
        if re.search(r"\binclude(?:_str|_bytes)?!\s*\(", body_text):
            print(
                f"skip {path}:{start}: `{module}` uses include*! - the path is relative to the file",
                file=sys.stderr,
            )
            continue

        dest = destination(path, module)
        if os.path.exists(dest):
            print(f"skip {path}:{start}: {dest} already exists", file=sys.stderr)
            continue

        # Everything before `mod name` (attributes) stays in the parent; `{` becomes `;`.
        attributes = block[:idx]
        head = block[idx]
        open_brace = head.index("{")
        after_brace = head[open_brace + 1:]
        body_lines = ([after_brace] if after_brace.strip() else []) + block[idx + 1:]
        # The last line of the block is the module's `}`; it is not part of the body.
        assert body_lines and body_lines[-1].strip() == "}", f"{path}:{start}: no closing brace"
        body_lines = body_lines[:-1]

        # Remove exactly one indentation level (4 spaces or a tab).
        indents = [len(l) - len(l.lstrip(" ")) for l in body_lines if l.strip()]
        cut = min(indents) if indents else 0
        cut = min(cut, 4) if cut >= 4 else cut
        body = "".join(
            (l[cut:] if l.strip() and l.startswith(" " * cut) else l) for l in body_lines
        )
        rel = os.path.relpath(path)
        header = (
            f"// Tests extracted from `{rel}` (lines {start}-{end}) without changes.\n"
            f"// `use super::...` in this file still names the same parent module as before.\n\n"
        )
        content = header + body
        if not content.endswith("\n"):
            content += "\n"

        replacement = "".join(attributes) + f"mod {module};\n"
        lines[start - 1:end] = [replacement]
        moved.append((dest, end - start + 1, module))

        if not dry:
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            with open(dest, "w", encoding="utf-8") as fh:
                fh.write(content)

    if moved and not dry:
        text = "".join(lines)
        text = re.sub(r"\n{4,}", "\n\n\n", text)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)

    return list(reversed(moved))


def rust_files(root: str) -> list[str]:
    out = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for name in sorted(filenames):
            if name.endswith(".rs"):
                out.append(os.path.join(dirpath, name))
    return out


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("paths", nargs="*", help="files or directories; default: the whole workspace")
    ap.add_argument("--root", default=".")
    ap.add_argument("--min-lines", type=int, default=200, help="modules shorter than this stay")
    ap.add_argument("--all", action="store_true", help="walk the whole workspace")
    ap.add_argument("--dry-run", action="store_true")
    args = ap.parse_args(argv)

    targets = args.paths or ([args.root] if args.all else [])
    if not targets:
        ap.error("name files/directories or pass --all")

    files: list[str] = []
    for t in targets:
        if os.path.isdir(t):
            files.extend(rust_files(t))
        else:
            files.append(t)

    total_lines = 0
    total_modules = 0
    for path in files:
        moved = extract(path, args.min_lines, args.dry_run)
        if not moved:
            continue
        print(f"\n{path}")
        for dest, length, name in moved:
            print(f"  {length:6} lines  mod {name}  ->  {dest}")
        total_lines += sum(n for _, n, _ in moved)
        total_modules += len(moved)

    mode = "DRY RUN" if args.dry_run else "OK"
    print(f"\n{mode}: {total_modules} modules, {total_lines} lines moved")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
