#!/usr/bin/env python3
"""Deterministic summarizer for `benchmark_summary.csv` (written directly by the
benchmarking framework itself: `cargo run --release -p vectra-cli --example
benchmark_runner`). Emits aggregate stats + a markdown report — no LLM/agent
interpretation step.

Outputs (into --out-dir, default: alongside the CSV):
  <csvname>.summary.json   {rows, columns, per-numeric-column min/max/mean/median,
                            totals for ext_mm/travel_mm/filament_mm/slice_ms}
  <csvname>.summary.md     markdown tables: aggregate stats + full per-model table

Usage:
  python3 scripts/summarize_benchmark.py [path/to/benchmark_summary.csv] [--out-dir DIR]
Exit 0 on success, 2 on bad input.
"""
import argparse
import csv
import json
import os
import statistics
import sys

TOTAL_COLS = ["total_slice_ms", "slice_ms", "ext_mm", "travel_mm", "filament_mm"]


def is_num(v):
    try:
        float(v)
        return True
    except (TypeError, ValueError):
        return False


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("csv", nargs="?", default=os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "benchmark_summary.csv"))
    ap.add_argument("--out-dir", default=None)
    args = ap.parse_args()

    if not os.path.exists(args.csv):
        print(f"error: CSV not found: {args.csv}", file=sys.stderr)
        return 2
    out_dir = args.out_dir or os.path.dirname(os.path.abspath(args.csv))
    os.makedirs(out_dir, exist_ok=True)
    base = os.path.splitext(os.path.basename(args.csv))[0]

    with open(args.csv, newline="") as fh:
        rows = list(csv.DictReader(fh))
    if not rows:
        print(f"error: no rows in {args.csv}", file=sys.stderr)
        return 2
    cols = list(rows[0].keys())

    numeric = {}
    for c in cols:
        vals = [float(r[c]) for r in rows if is_num(r.get(c))]
        if vals and c != "model":
            numeric[c] = {
                "min": round(min(vals), 4), "max": round(max(vals), 4),
                "mean": round(statistics.mean(vals), 4), "median": round(statistics.median(vals), 4),
                **({"total": round(sum(vals), 4)} if c in TOTAL_COLS else {}),
            }

    summary = {"source_csv": os.path.abspath(args.csv), "rows": len(rows),
               "columns": cols, "numeric_stats": numeric}
    json_path = os.path.join(out_dir, base + ".summary.json")
    with open(json_path, "w") as fh:
        json.dump(summary, fh, indent=2)

    L = [f"# Benchmark summary — `{os.path.basename(args.csv)}` ({len(rows)} models)",
         "",
         "> GENERATED FILE — deterministic output of `scripts/summarize_benchmark.py`",
         f"> from the framework-written `{os.path.basename(args.csv)}`. No LLM/agent step.",
         "",
         "## Aggregate stats over all models (numeric columns)",
         "",
         "| column | min | max | mean | median |" + (" total |" if any("total" in v for v in numeric.values()) else ""),
         "|---|---|---|---|---|" + ("---|" if any("total" in v for v in numeric.values()) else "")]
    for c, st in numeric.items():
        row = f"| {c} | {st['min']} | {st['max']} | {st['mean']} | {st['median']} |"
        row += f" {st['total']} |" if "total" in st else (" |" if any("total" in v for v in numeric.values()) else "")
        L.append(row)
    L += ["", "## Per-model rows (verbatim from the framework CSV)", "",
          "| " + " | ".join(cols) + " |", "|" + "---|" * len(cols)]
    for r in rows:
        L.append("| " + " | ".join(str(r[c]) for c in cols) + " |")
    L.append("")
    md_path = os.path.join(out_dir, base + ".summary.md")
    with open(md_path, "w") as fh:
        fh.write("\n".join(L))

    print(f"wrote: {json_path}\n       {md_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
