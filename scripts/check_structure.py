#!/usr/bin/env python3
"""Structural guard-rails: keep god-files, god-impls and god-functions from growing back.

Checks the thresholds that the largest files in this repository already cross:

  * production lines in one file;
  * lines in one `#[cfg(test)] mod`;
  * lines and methods in one `impl`;
  * lines in one function.

The default thresholds are chosen so today's tree fails only on known exceptions (see `ALLOWLIST`),
while a new god-object fails immediately. The allowlist is expected to **shrink**: every refactoring
stage removes the entries it fixed, and new code may not be added to a file on it.

Usage:
  python3 scripts/check_structure.py --root .
  python3 scripts/check_structure.py --root . --fail-prod 3000 --warn-prod 1500
  python3 scripts/check_structure.py --root . --strict   # warnings fail too
"""

from __future__ import annotations

import argparse
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from rs_metrics import SKIP_DIRS, is_test_module_file, strip_code, test_module_spans  # noqa: E402

# Files that are already over a threshold. The list may only shrink: after the test extraction and
# the impl split, entries are deleted from here. Adding a new path is a regression, not a fix.
#
# These five are over `--fail-prod` (3 000 production lines) at iteration 100's start. Test
# extraction does not reduce *production* lines, so they stay until stage 2b/2c/2e/3 splits their
# implementations; the split of `control/app.rs`'s four standalone blocks (stage 2a) is not enough to
# bring it under 3 000.
ALLOWLIST: set[str] = {
    "crates/neko-control/src/app.rs",
    "crates/neko-control/src/zapret.rs",
    "crates/neko-store/src/actor.rs",
    "crates/neko-tui/src/app.rs",
    "crates/neko-tui/src/state.rs",
}


def blocks(masked: str, opener: re.Pattern[str], *, brace_on_line: bool = False) -> list[tuple[int, int, str]]:
    """Find `... { ... }` by a regex opener; return (start, end, header)."""
    out = []
    for m in opener.finditer(masked):
        if brace_on_line:
            brace = masked.find("{", m.start(), m.end() + 1)
        else:
            brace = masked.find("{", m.start())
            semi = masked.find(";", m.start(), brace if brace >= 0 else len(masked))
            if brace < 0 or (semi >= 0 and semi < brace):
                continue  # a `fn` without a body: trait declaration or `;`
        if brace < 0:
            continue
        depth, end = 0, len(masked) - 1
        for i in range(brace, len(masked)):
            if masked[i] == "{":
                depth += 1
            elif masked[i] == "}":
                depth -= 1
                if depth == 0:
                    end = i
                    break
        out.append((m.start(), end, masked[m.start():brace].strip()))
    return out


IMPL = re.compile(r"^impl\b[^\n{]*\{", re.M)
FN = re.compile(r"^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+[A-Za-z_][A-Za-z0-9_]*", re.M)
METHOD = re.compile(r"^\s+(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+[A-Za-z_]", re.M)


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--root", default=".")
    ap.add_argument("--warn-prod", type=int, default=1500)
    ap.add_argument("--fail-prod", type=int, default=3000)
    ap.add_argument("--warn-test", type=int, default=800)
    ap.add_argument("--warn-impl", type=int, default=1200)
    ap.add_argument("--warn-impl-methods", type=int, default=60)
    ap.add_argument("--warn-fn", type=int, default=250)
    ap.add_argument("--strict", action="store_true", help="warnings fail too")
    args = ap.parse_args(argv)

    warnings: list[str] = []
    failures: list[str] = []

    for dirpath, dirnames, filenames in os.walk(args.root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for name in sorted(filenames):
            if not name.endswith(".rs"):
                continue
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, args.root)
            text = open(path, encoding="utf-8", errors="replace").read()
            masked = strip_code(text)
            total = text.count("\n") + (0 if text.endswith("\n") else 1)
            if is_test_module_file(path):
                spans = [(1, total)]
            else:
                spans = test_module_spans(text, masked)
            test_lines = sum(e - s + 1 for s, e in spans)
            prod = total - test_lines

            if rel not in ALLOWLIST:
                if prod > args.fail_prod:
                    failures.append(f"{rel}: {prod} production lines > {args.fail_prod}")
                elif prod > args.warn_prod:
                    warnings.append(f"{rel}: {prod} production lines > {args.warn_prod}")

            for s, e in spans:
                if e - s + 1 > args.warn_test:
                    warnings.append(
                        f"{rel}:{s}: test module of {e - s + 1} lines > {args.warn_test}; "
                        f"move it to its own file"
                    )

            for start, end, head in blocks(masked, IMPL, brace_on_line=True):
                s_line = text.count("\n", 0, start) + 1
                length = text.count("\n", start, end) + 1
                methods = len(METHOD.findall(masked[start:end]))
                if length > args.warn_impl or methods > args.warn_impl_methods:
                    warnings.append(
                        f"{rel}:{s_line}: `{head}` - {length} lines, {methods} methods"
                    )

            for start, end, head in blocks(masked, FN):
                s_line = text.count("\n", 0, start) + 1
                length = text.count("\n", start, end) + 1
                if length > args.warn_fn:
                    warnings.append(f"{rel}:{s_line}: `{head.splitlines()[0]}` - {length} lines > {args.warn_fn}")

    for w in warnings:
        print(f"warning: {w}")
    for f in failures:
        print(f"ERROR: {f}")
    print(f"\n{len(failures)} error(s), {len(warnings)} warning(s)")
    if failures or (args.strict and warnings):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
