#!/usr/bin/env python3
"""Rank every z1 strategy in the catalog against Flowseal's, so duplication is measured, not guessed.

The maintainer's question is blunt: of the 171 `nfqws1` rows, which are Flowseal strategies that
somebody copied, renamed and inflated, and which carry something Flowseal does not? Reading 149
profiles by hand answers it once and cannot be repeated; this script answers it from the catalog's
own IR, which is the canonical form every row is compiled from.

Two similarities are reported, because they answer different questions:

* **tokens** — Jaccard over the flattened IR (windows, profile filters, ops, asset names). It treats a
  row as a bag of facts, so it catches "same strategy, one extra port" and "same strategy, one extra
  exclude list" without calling them identical. This is the ranking signal.
* **ops** — Jaccard over only the `--lua-desync` op names per profile (`fake`, `multisplit`, …). It is
  insensitive to windows and lists, so a high `ops` with a low `tokens` means the mechanism is shared
  but the coverage differs — the shape of a genuine variant rather than a copy.

`exact` marks an IR that is byte-identical after the regenerated `id`, `name` and `description` are
removed. That distinction matters: a copied row whose window was widened is not exact, but it is still
a copy, and the token ranking is what finds it.

Usage:

    scripts/zapret-z1-dedup.py                          # the resolved home's catalog
    scripts/zapret-z1-dedup.py --home <dir> --out list.csv
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import sqlite3
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DROP = {"id", "name", "description"}


def default_home() -> Path:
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
    for candidate in (home / "catalog-v1.sqlite3", home / "data" / "catalog-v1.sqlite3"):
        if candidate.exists():
            return candidate
    raise SystemExit(f"no catalog-v1.sqlite3 under {home}")


def supplier(name: str) -> str:
    head, sep, tail = name.rpartition(" [")
    if sep and tail.endswith("]"):
        return tail[:-1]
    return "?"


def upstream(name: str) -> str:
    return name.rpartition(" [")[0]


def strip(value):
    """The IR without the fields that are regenerated or cosmetic."""
    if isinstance(value, dict):
        return {key: strip(item) for key, item in value.items() if key not in DROP}
    if isinstance(value, list):
        return [strip(item) for item in value]
    return value


def tokens(value, prefix: str = "") -> set[str]:
    """Flatten the IR into a set of `<path>=<value>` facts.

    Lists contribute their items rather than their order: reordering profiles or ports does not
    change what the strategy does, and a fingerprint that said otherwise would report noise as a
    difference.
    """
    out: set[str] = set()
    if isinstance(value, dict):
        for key, item in value.items():
            out |= tokens(item, f"{prefix}.{key}" if prefix else key)
    elif isinstance(value, list):
        for item in value:
            out |= tokens(item, prefix)
    else:
        out.add(f"{prefix}={value}")
    return out


def op_tokens(value, prefix: str = "") -> set[str]:
    """Only the op names, per profile: the mechanism without its coverage."""
    out: set[str] = set()
    if isinstance(value, dict):
        for key, item in value.items():
            if key in ("window", "filter", "fake", "fooling", "asset", "sha256", "size", "name"):
                continue
            out |= op_tokens(item, f"{prefix}.{key}" if prefix else key)
    elif isinstance(value, list):
        for item in value:
            out |= op_tokens(item, prefix)
    return out


def jaccard(a: set[str], b: set[str]) -> float:
    if not a and not b:
        return 1.0
    return len(a & b) / len(a | b)


def load(db: Path) -> list[dict]:
    query = (
        "SELECT name, engine_family, test_outcome, test_answered, test_total, test_partial_groups, "
        "ir_json, provenance_json FROM zapret_strategies WHERE engine_family='nfqws1' "
        "ORDER BY sort_order;"
    )
    connection = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    try:
        rows = connection.execute(query).fetchall()
    finally:
        connection.close()
    out = []
    for name, family, outcome, answered, total, partial, ir_json, prov in rows:
        spec = strip(json.loads(ir_json))
        out.append(
            {
                "name": name,
                "upstream": upstream(name),
                "supplier": supplier(name),
                "outcome": outcome,
                "answered": answered,
                "total": total,
                "partial": partial,
                "tokens": tokens(spec),
                "ops": op_tokens(spec),
                "canon": json.dumps(spec, sort_keys=True, separators=(",", ":")),
                "source_file": json.loads(prov).get("source_file", ""),
            }
        )
    return out


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--home", type=Path, default=None)
    parser.add_argument("--out", type=Path, default=None)
    parser.add_argument("--top", type=int, default=0, help="print the ranking to stdout")
    args = parser.parse_args(argv)

    db = catalog_path(args.home if args.home is not None else default_home())
    rows = load(db)
    flowseal = [row for row in rows if row["supplier"] == "flowseal"]
    others = [row for row in rows if row["supplier"] != "flowseal"]
    if not flowseal:
        print("no flowseal rows in the catalog", file=sys.stderr)
        return 2

    fields = [
        "name",
        "supplier",
        "outcome",
        "answered",
        "total",
        "partial",
        "source_file",
        "exact_flowseal",
        "best_flowseal",
        "best_token_jaccard",
        "best_ops_jaccard",
        "best_other_zapretgui",
        "best_other_token_jaccard",
    ]
    out_rows = []
    for row in others:
        exact = [f["name"] for f in flowseal if f["canon"] == row["canon"]]
        ranked = sorted(
            (
                (jaccard(row["tokens"], f["tokens"]), jaccard(row["ops"], f["ops"]), f["name"])
                for f in flowseal
            ),
            reverse=True,
        )
        best_token = ranked[0][0]
        # The best ops match is reported separately: a strategy can share the mechanism with one
        # Flowseal row and the window with another.
        best_ops = max(ranked, key=lambda item: item[1])
        same_supplier = [o for o in others if o["supplier"] == row["supplier"] and o is not row]
        other = max(
            ((jaccard(row["tokens"], o["tokens"]), o["name"]) for o in same_supplier),
            default=(0.0, ""),
        )
        out_rows.append(
            {
                "name": row["name"],
                "supplier": row["supplier"],
                "outcome": row["outcome"],
                "answered": row["answered"],
                "total": row["total"],
                "partial": row["partial"],
                "source_file": row["source_file"],
                "exact_flowseal": ";".join(exact),
                "best_flowseal": ranked[0][2],
                "best_token_jaccard": f"{best_token:.3f}",
                "best_ops_jaccard": f"{best_ops[1]:.3f}",
                "best_other_zapretgui": other[1],
                "best_other_token_jaccard": f"{other[0]:.3f}",
            }
        )

    out_rows.sort(key=lambda r: (-float(r["best_token_jaccard"]), r["name"]))
    text = ""
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        with args.out.open("w", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=fields)
            writer.writeheader()
            writer.writerows(out_rows)
        print(f"{len(out_rows)} rows -> {args.out}")
    if args.top:
        writer = csv.DictWriter(sys.stdout, fieldnames=fields)
        writer.writeheader()
        writer.writerows(out_rows[: args.top])

    exact = sum(1 for row in out_rows if row["exact_flowseal"])
    close = sum(1 for row in out_rows if float(row["best_token_jaccard"]) >= 0.80)
    print(
        f"{len(flowseal)} flowseal, {len(out_rows)} other; "
        f"{exact} exact copies, {close} at token Jaccard >= 0.80",
        file=sys.stderr,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
