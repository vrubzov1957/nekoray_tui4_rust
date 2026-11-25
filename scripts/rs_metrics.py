#!/usr/bin/env python3
"""Measure a Rust workspace without building it: sizes, tests, surface, hot spots.

Counts from the sources, without rustc or syn:

  * total / production / `#[cfg(test)]` lines;
  * `fn` and `pub` items;
  * `.unwrap()` / `.expect(`;
  * the median and the largest files by production lines.

Test lines are measured against the real boundaries of each `#[cfg(test)] mod ... { }` (the scanner
understands strings, raw strings, char literals and comments) rather than "from the first cfg(test)
to the end of the file" - otherwise a file whose test module sits in the middle gets a wrong share.

Usage:
  python3 scripts/rs_metrics.py --root . --out metrics.md
  python3 scripts/rs_metrics.py --json files.json
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import re
import sys
from dataclasses import dataclass, asdict

SKIP_DIRS = {"target", "target-head", ".git", "dist", "upstream", "fixtures", "tmp"}


def is_test_module_file(path: str) -> bool:
    """Whether this file is a test module extracted from a production file.

    `extract_test_modules.py` writes `foo/tests.rs`, `foo/<name>_tests.rs` and, for `mod.rs`/`lib.rs`,
    `<dir>/tests.rs`. Those are all tests: counting them as production is what made the first
    post-extraction metrics table claim the workspace had grown.
    """
    name = os.path.basename(path)
    return name == "tests.rs" or name.endswith("_tests.rs")


def strip_code(text: str) -> str:
    """Return a string of the same length with string and comment contents blanked out.

    This is what lets brace counting survive `"{"`, `'}'`, `// }` and `r#"..."#`. Every newline is
    preserved, so line numbers and offsets stay valid.
    """
    out = list(text)
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            while i < n and text[i] != "\n":
                out[i] = " "
                i += 1
        elif c == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            out[i] = out[i + 1] = " "
            i += 2
            while i < n and depth:
                if text.startswith("/*", i):
                    depth += 1
                    out[i] = out[i + 1] = " "
                    i += 2
                elif text.startswith("*/", i):
                    depth -= 1
                    out[i] = out[i + 1] = " "
                    i += 2
                else:
                    if text[i] != "\n":
                        out[i] = " "
                    i += 1
        elif c == "r" and i + 1 < n and text[i + 1] in '#"':
            j = i + 1
            hashes = 0
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                end = text.find('"' + "#" * hashes, j + 1)
                end = n if end < 0 else end + 1 + hashes
                for k in range(i, min(end, n)):
                    if text[k] != "\n":
                        out[k] = " "
                i = end
            else:
                i += 1
        elif c == '"':
            out[i] = " "
            i += 1
            while i < n and text[i] != '"':
                if text[i] == "\\":
                    out[i] = " "
                    i += 1
                if i < n and text[i] != "\n":
                    out[i] = " "
                i += 1
            if i < n:
                out[i] = " "
                i += 1
        elif c == "'":
            # A char literal or a lifetime; a literal closes on the second `'`.
            if i + 2 < n and (text[i + 2] == "'" or (text[i + 1] == "\\" and i + 3 < n)):
                j = i + 1
                out[i] = " "
                while j < n and text[j] != "'":
                    if text[j] == "\\":
                        j += 1
                    if j < n:
                        out[j] = " "
                    j += 1
                if j < n:
                    out[j] = " "
                    i = j + 1
                else:
                    i += 1
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


@dataclass
class FileMetrics:
    path: str
    crate: str
    total_lines: int
    test_lines: int
    test_modules: int
    prod_lines: int
    functions: int
    pub_items: int
    unwraps: int
    unsafe_tokens: int


def crate_of(path: str) -> str:
    path = os.path.normpath(path)
    parts = path.split(os.sep)
    if len(parts) >= 3 and parts[0] in ("crates", "bins", "tools"):
        return parts[0] + "/" + parts[1]
    return parts[0] if parts else "other"


def test_module_spans(text: str, masked: str) -> list[tuple[int, int]]:
    """Line ranges of every `#[cfg(test)] mod ... { ... }` (1-based, inclusive)."""
    spans: list[tuple[int, int]] = []
    # `#[cfg(test)]`, `#[cfg(all(test, feature = "..."))]` and nested forms: find the end of the
    # whole attribute first, then check that it mentions `test`.
    for start in (m.start() for m in re.finditer(r"#\[\s*cfg\s*\(", masked)):
        depth, i = 0, start
        while i < len(masked):
            c = masked[i]
            if c in "([":
                depth += 1
            elif c in ")]":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        if i >= len(masked):
            continue
        attribute = masked[start:i + 1]
        if not re.search(r"\btest\b", attribute):
            continue
        # `cfg(any(windows, test))` is production code compiled for tests too; it is not a test
        # module.
        if re.search(r"\b(?:windows|unix|target_\w+)\b", attribute):
            continue
        tail = masked[i + 1:]
        # Between the attribute and `mod` only whitespace (blanked doc comments) and other
        # attributes are allowed. Otherwise `#[cfg(test)]` on a `const`/`fn` would pull in the next
        # module.
        mod = re.match(r"\s*(?:#\[[^\]]*\]\s*)*mod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{", tail)
        if not mod:
            continue
        brace = i + 1 + mod.end() - 1
        depth = 0
        end = brace
        for i in range(brace, len(masked)):
            if masked[i] == "{":
                depth += 1
            elif masked[i] == "}":
                depth -= 1
                if depth == 0:
                    end = i
                    break
        start_line = text.count("\n", 0, start) + 1
        end_line = text.count("\n", 0, end) + 1
        spans.append((start_line, end_line))
    # A nested module must not be counted twice: the outer range wins.
    spans.sort()
    merged: list[tuple[int, int]] = []
    for s, e in spans:
        if merged and s <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(merged[-1][1], e))
        else:
            merged.append((s, e))
    return merged


def measure(path: str) -> FileMetrics:
    text = open(path, encoding="utf-8", errors="replace").read()
    total = text.count("\n") + (0 if text.endswith("\n") else 1)
    masked = strip_code(text)
    if is_test_module_file(path):
        spans = [(1, total)]
    else:
        spans = test_module_spans(text, masked)
    test_lines = sum(e - s + 1 for s, e in spans)
    functions = len(re.findall(r"\bfn\s+[A-Za-z_]", masked))
    pub_items = len(
        re.findall(
            r"^\s*pub(?:\([^)]*\))?\s+(?:async\s+)?(?:fn|struct|enum|trait|const|static|type|mod)\b",
            masked,
            re.M,
        )
    )
    unwraps = len(re.findall(r"\.unwrap\(\)|\.expect\(", masked))
    unsafe_tokens = len(re.findall(r"\bunsafe\b", masked))
    return FileMetrics(
        path=path,
        crate=crate_of(path),
        total_lines=total,
        test_lines=test_lines,
        test_modules=len(spans),
        prod_lines=total - test_lines,
        functions=functions,
        pub_items=pub_items,
        unwraps=unwraps,
        unsafe_tokens=unsafe_tokens,
    )


def collect(root: str) -> list[FileMetrics]:
    rows = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        if os.path.basename(dirpath) in SKIP_DIRS:
            continue
        for name in filenames:
            if not name.endswith(".rs"):
                continue
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, root)
            if rel.startswith(".."):
                continue
            rows.append(measure(path))
    return rows


def md_table(rows: list[FileMetrics], root: str) -> str:
    out = []
    crates: dict[str, collections.Counter] = collections.defaultdict(collections.Counter)
    for r in rows:
        c = crates[r.crate]
        c["files"] += 1
        for k in ("total_lines", "test_lines", "prod_lines", "functions", "pub_items", "unwraps"):
            c[k] += getattr(r, k)
    total = sum(c["total_lines"] for c in crates.values())
    prod = sum(c["prod_lines"] for c in crates.values())
    test = sum(c["test_lines"] for c in crates.values())
    out.append("## Crates\n")
    out.append("| crate | files | lines | production | tests | tests % | fn | pub | unwrap |")
    out.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    for c, a in sorted(crates.items(), key=lambda kv: -kv[1]["total_lines"]):
        pct = 100 * a["test_lines"] / a["total_lines"] if a["total_lines"] else 0
        out.append(
            f"| `{c}` | {a['files']} | {a['total_lines']} | {a['prod_lines']} | "
            f"{a['test_lines']} | {pct:.1f}% | {a['functions']} | {a['pub_items']} | {a['unwraps']} |"
        )
    pct = 100 * test / total if total else 0
    out.append(
        f"| **total** | {sum(a['files'] for a in crates.values())} | **{total}** | **{prod}** | "
        f"**{test}** | **{pct:.1f}%** | "
        f"{sum(a['functions'] for a in crates.values())} | {sum(a['pub_items'] for a in crates.values())} | "
        f"{sum(a['unwraps'] for a in crates.values())} |"
    )

    out.append("\n## 25 largest files by production lines\n")
    out.append("| production | tests | tests % | total | fn | pub | file |")
    out.append("|---:|---:|---:|---:|---:|---:|---|")
    for r in sorted(rows, key=lambda r: -r.prod_lines)[:25]:
        pct = 100 * r.test_lines / r.total_lines if r.total_lines else 0
        out.append(
            f"| {r.prod_lines} | {r.test_lines} | {pct:.0f}% | {r.total_lines} | "
            f"{r.functions} | {r.pub_items} | `{r.path}` |"
        )

    out.append("\n## Test modules over 600 lines\n")
    out.append("| test lines | total | tests % | modules | file |")
    out.append("|---:|---:|---:|---:|---|")
    for r in sorted(rows, key=lambda r: -r.test_lines):
        if r.test_lines > 600:
            pct = 100 * r.test_lines / r.total_lines if r.total_lines else 0
            out.append(
                f"| {r.test_lines} | {r.total_lines} | {pct:.0f}% | {r.test_modules} | `{r.path}` |"
            )

    big = [r for r in rows if r.prod_lines >= 1000]
    out.append(
        f"\nFiles with production >= 1000 lines: **{len(big)}**, holding "
        f"**{sum(r.prod_lines for r in big)}** production lines "
        f"({100 * sum(r.prod_lines for r in big) / prod:.0f}% of all production lines)."
    )
    return "\n".join(out) + "\n"


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--root", default=".")
    ap.add_argument("--out", help="write the markdown here (default: stdout)")
    ap.add_argument("--json", help="write the raw metrics here as JSON")
    args = ap.parse_args(argv)

    rows = collect(args.root)
    if args.json:
        with open(args.json, "w", encoding="utf-8") as fh:
            json.dump([asdict(r) for r in rows], fh, ensure_ascii=False, indent=1)
    text = md_table(rows, args.root)
    if args.out:
        with open(args.out, "w", encoding="utf-8") as fh:
            fh.write(text)
    else:
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
