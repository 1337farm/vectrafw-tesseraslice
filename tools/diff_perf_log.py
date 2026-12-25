#!/usr/bin/env python3
"""Diff two VECTRA_PERF_LOG JSONs and emit finding -> AnTT invariant -> code action."""
import argparse
import json
import sys

DEFAULT_MIN_BUCKET_BYTES = 1024


def load(path: str) -> dict:
    with open(path) as f:
        return json.load(f)


def stage_map(doc: dict) -> dict:
    return {s["stage"]: s for s in doc.get("stages", [])}


def avg(b: int, o: int) -> float:
    return (b / o) if o else 0.0


def main() -> None:
    ap = argparse.ArgumentParser(
        description="Detect ops-down/bytes-up inversions and cross-bucket pool stealing."
    )
    ap.add_argument("before", help="Baseline VECTRA_PERF_LOG JSON")
    ap.add_argument("after", help="Candidate VECTRA_PERF_LOG JSON")
    ap.add_argument(
        "--min-bucket-bytes",
        type=int,
        default=DEFAULT_MIN_BUCKET_BYTES,
        help="Minimum expected pooled buffer size in bytes (default: 1024)",
    )
    ap.add_argument(
        "--strict",
        action="store_true",
        help="Exit with code 1 if any FAIL or WARN finding is emitted",
    )
    args = ap.parse_args()

    a, b = load(args.before), load(args.after)
    sa, sb = stage_map(a), stage_map(b)
    names = sorted(set(sa) | set(sb))

    tot_ops_a = sum(s.get("alloc_excl_ops", 0) for s in sa.values())
    tot_ops_b = sum(s.get("alloc_excl_ops", 0) for s in sb.values())
    tot_b_a = sum(s.get("alloc_excl_bytes", 0) for s in sa.values())
    tot_b_b = sum(s.get("alloc_excl_bytes", 0) for s in sb.values())
    d_tot_ops = tot_ops_b - tot_ops_a
    d_tot_b = tot_b_b - tot_b_a

    print(
        f"DIFF {args.before} -> {args.after} | "
        f"ops {tot_ops_a:,}->{tot_ops_b:,} ({d_tot_ops:+,}) | "
        f"MB {tot_b_a/1e6:.2f}->{tot_b_b/1e6:.2f} ({d_tot_b/1e6:+.2f} MB) | "
        f"wall {a.get('wall_ms', 0):.1f}->{b.get('wall_ms', 0):.1f} ms"
    )

    findings = []
    if d_tot_ops < 0 and d_tot_b > 0:
        findings.append((
            "FAIL",
            "INVERSION_RUN",
            "total(alloc_excl)",
            f"ops {tot_ops_a:,}->{tot_ops_b:,} ({d_tot_ops:+,}), "
            f"bytes {tot_b_a/1e6:.2f}->{tot_b_b/1e6:.2f} MB ({d_tot_b/1e6:+.2f} MB)",
            "SlicerOptimizations.workop_dominates / SlicerVertexPools.pool_byte_regression_witness",
            "Inspect top Δalloc_excl_bytes growth stages below; do not claim a win from ops count alone.",
        ))

    gains, savings = 0, 0
    for n in names:
        x, y = sa.get(n, {}), sb.get(n, {})
        oa, ob = x.get("alloc_excl_ops", 0), y.get("alloc_excl_ops", 0)
        ba, bb = x.get("alloc_excl_bytes", 0), y.get("alloc_excl_bytes", 0)
        do, db = ob - oa, bb - ba
        if db > 0:
            gains += db
        elif db < 0:
            savings += -db
        aa, ab = avg(ba, oa), avg(bb, ob)

        if do <= 0 and db >= 4096:
            findings.append((
                "WARN",
                "INVERSION_STAGE",
                n,
                f"d_ops={do:+,}, d_bytes={db:+,} ({db/1e6:+.3f} MB), avg {aa:.0f}->{ab:.0f} B",
                "SlicerVertexPools.bounded_amp_bytes_bound",
                "Check realloc doubling, oversized Vec::with_capacity cold misses, or pool-bucket promotion.",
            ))
        if aa > 0 and ab >= 1.25 * aa and db >= 8192:
            findings.append((
                "WARN",
                "AVG_JUMP",
                n,
                f"avg {aa:.0f}->{ab:.0f} B ({ab/aa:.2f}x), d_bytes={db:+,}",
                "SlicerVertexPools.bounded_pop_same_bucket / poolable_implies_non_tiny",
                "Audit capacity hints or pool push/pop bucket alignment in this stage.",
            ))
        if do > 50 and 0 < ab < args.min_bucket_bytes:
            findings.append((
                "INFO",
                "COLD_SMALL",
                n,
                f"d_ops={do:+,}, avg={ab:.0f} B < min_bucket={args.min_bucket_bytes} B",
                "SlicerVertexPools.poolable_cap",
                "Route through reusable scratch Vec or BeadVertexPool; avoid unpoolable cap < 16 allocs.",
            ))

    if savings > 0 and gains / savings > 1.0:
        findings.append((
            "FAIL",
            "BYTE_AMP",
            "cross-stage",
            f"growth={gains/1e6:.3f} MB vs savings={savings/1e6:.3f} MB (ratio={gains/savings:.2f}x)",
            "SlicerVertexPools.tier_isolated_pop_preserves_wall / small_tier_disjoint_from_wall",
            "Isolate high-capacity wall/clip pools from small skin/infill/bridge pools; avoid pop() -> (0..16).rev().",
        ))

    if not findings:
        print("[PASS] No ops/bytes inversions, avg-size jumps, or cross-stage byte amplification detected.")
        return

    for sev, kind, target, metrics, invariant, action in findings:
        print(f"[{sev}] {kind} stage={target} | {metrics}")
        print(f"  AnTT invariant: {invariant}")
        print(f"  action: {action}")

    if args.strict and any(f[0] in ("FAIL", "WARN") for f in findings):
        sys.exit(1)


if __name__ == "__main__":
    main()
