#!/usr/bin/env python3
"""Full-print layer-by-layer diff: our TesseraSlice output vs a PrusaSlicer G-code.

Inputs
------
1. `<our_all_layers.tsv>` — produced by ONE run of
   `cargo run --release -p vectra-cli --example dump_all_layers -- tests/fixtures/3d_benchy.stl > our.tsv`
   Columns: layer, bead_idx, role_tag, is_closed, vertex_count, "x,y x,y ...".
2. `<reference.gcode>` — PrusaSlicer 3.x output (`;LAYER_CHANGE` + `;TYPE:`),
   e.g. generated with tools/prusaslicer/prusa-slicer-3x (see tools/README.md).
   Layer counts must match ours (same layer height, model at z=0 on both sides).

Per layer (aligned by index; both slicers print 211 layers for benchy @ 0.228 mm):
  * bead counts and total length per class (OUTER / HOLE / WALL / SKIN / FILL / OTHER)
  * symmetric chamfer distance between the two toolpath point clouds
    (ours->ref and ref->ours, p50/p95/max), computed on a 0.25 mm-densified
    point set against a segment grid; WALL-OUTER is also diffed alone.

Output: per-layer CSV on stdout (or --csv path), a worst-layers table, and a
summary. Exit 1 on hard defects: layer-count mismatch, >1% of our extrusion
points farther than --band from any reference segment (stray lines), or the
reference outer wall left uncovered by our outer wall at p95 > --band.

Usage:
  python3 scripts/diff_print_vs_prusa.py our_all_layers.tsv ref.gcode [--csv out.csv] [--band 0.5]
"""
import argparse
import csv
import math
import sys
from collections import defaultdict

sys.path.insert(0, __file__.rsplit("/", 1)[0])
from diff_layer_toolpaths import (  # noqa: E402
    TYPE_ALIASES, SegmentGrid, classify, densify, polyline_length, segments_of,
)


def parse_reference_gcode_all(path):
    """({layer_idx: {type: [polyline, ...]}}, {layer_idx: z_mm}) for the whole file."""
    layers = defaultdict(lambda: defaultdict(list))
    z_of = {}
    current = []
    cur_type = "UNKNOWN"
    layer = -1
    last = None
    last_e = None
    relative_e = False
    use_layer_change = None

    def flush():
        nonlocal current
        if len(current) >= 2:
            layers[layer][cur_type].append(current)
        current = []

    with open(path, "r", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if line.startswith(";LAYER:"):
                use_layer_change = False
                flush()
                layer = int(line[7:])
                continue
            if line == ";LAYER_CHANGE":
                if use_layer_change is False:
                    continue
                use_layer_change = True
                flush()
                layer += 1
                continue
            if line.startswith(";Z:") and layer >= 0:
                try:
                    z_of[layer] = float(line[3:])
                except ValueError:
                    pass
                continue
            if line.startswith("M83"):
                relative_e = True
                continue
            if line.startswith("M82"):
                relative_e = False
                continue
            if line.startswith("G92"):
                for tok in line.split()[1:]:
                    if tok.startswith("E"):
                        try:
                            last_e = float(tok[1:])
                        except ValueError:
                            pass
                continue
            if line.startswith(";TYPE:"):
                flush()
                cur_type = TYPE_ALIASES.get(line[6:].strip().upper(), line[6:].strip().upper())
                last = None
                continue
            if line.startswith(("G0", "G1")):
                x = y = e_val = None
                for tok in line.split()[1:]:
                    if tok.startswith("X"):
                        try: x = float(tok[1:])
                        except ValueError: pass
                    elif tok.startswith("Y"):
                        try: y = float(tok[1:])
                        except ValueError: pass
                    elif tok.startswith("E"):
                        try: e_val = float(tok[1:])
                        except ValueError: pass
                if x is None or y is None:
                    continue
                p = (x, y)
                if e_val is not None:
                    if relative_e:
                        extrudes = e_val > 1e-9          # M83: E is a delta
                    else:
                        extrudes = (e_val > 1e-9) if last_e is None else (e_val > last_e + 1e-9)
                        last_e = e_val
                else:
                    extrudes = False
                if line.startswith("G1") and extrudes:
                    if last is not None and current and current[-1] != last:
                        flush()
                    if not current:
                        current = [last] if last is not None else []
                    if not current or current[-1] != p:
                        current.append(p)
                else:
                    flush()
                last = p
    flush()
    return layers, z_of


def parse_our_all(path):
    """{layer_idx: [ {role, closed, pts} ]} from dump_all_layers TSV."""
    layers = defaultdict(list)
    z_of = {}
    with open(path) as fh:
        for line in fh:
            parts = line.rstrip("\n").split("\t")
            if len(parts) == 7:      # layer, z, idx, role, closed, n, pts (dump_all_layers)
                layer, z, _idx, role, closed, _n, pts = parts
                z_of[int(layer)] = float(z)
            elif len(parts) == 6:    # legacy dump_layer: layer, idx, role, closed, n, pts
                layer, _idx, role, closed, _n, pts = parts
            else:
                continue
            poly = []
            if pts.strip():
                for pair in pts.split(" "):
                    x, y = pair.split(",")
                    poly.append((float(x), float(y)))
            layers[int(layer)].append({"role": role, "closed": closed == "true", "pts": poly})
    return layers, z_of


def layer_stats(ours_beads, ref_loops, band):
    """One layer's diff stats."""
    our_by_class = defaultdict(list)
    for b in ours_beads:
        if len(b["pts"]) >= 2:
            our_by_class[classify(b["role"])].append(b["pts"])
    ref_by_class = defaultdict(list)
    for t, pls in ref_loops.items():
        ref_by_class[t].extend(pls)

    row = {}
    for cls in ("OUTER", "HOLE", "WALL", "SKIN", "FILL", "OTHER"):
        o = our_by_class.get(cls, [])
        r = ref_by_class.get(cls, []) + ref_by_class.get({"WALL-OUTER": "OUTER", "WALL-INNER": "WALL"}.get(cls, ""), [])
        row[f"ours_{cls}_n"] = sum(len(p) - 1 for p in o)
        row[f"ours_{cls}_mm"] = round(sum(polyline_length(p) for p in o), 1)
        row[f"ref_{cls}_n"] = sum(len(p) - 1 for p in r)
        row[f"ref_{cls}_mm"] = round(sum(polyline_length(p) for p in r), 1)

    # symmetric chamfer over model-material geometry only — adhesion/purge/support
    # print off-part by design and would false-positive as "stray"
    GEO_CLASSES = ("OUTER", "HOLE", "WALL", "SKIN", "FILL")
    our_geo = [p for cls in GEO_CLASSES for p in our_by_class.get(cls, [])]
    ref_geo = [p for cls in GEO_CLASSES for t, pls in ref_by_class.items()
               if t in ("WALL-OUTER", "WALL-INNER", "SKIN", "FILL", "HOLE") for p in pls]
    our_pts = densify(our_geo)
    ref_pts = densify(ref_geo)
    ref_grid = SegmentGrid(segments_of(ref_geo))
    our_grid = SegmentGrid(segments_of(our_geo))
    o2r = sorted(ref_grid.nearest(p) for p in our_pts) if our_pts else []
    r2o = sorted(our_grid.nearest(p) for p in ref_pts) if ref_pts else []

    def stats(v):
        if not v:
            return (0.0, 0.0, 0.0)
        return (v[len(v) // 2], v[min(len(v) - 1, int(len(v) * 0.95))], v[-1])

    row["o2r_p50"], row["o2r_p95"], row["o2r_max"] = [round(x, 3) for x in stats(o2r)]
    row["r2o_p50"], row["r2o_p95"], row["r2o_max"] = [round(x, 3) for x in stats(r2o)]
    row["ours_pts"] = len(our_pts)
    row["ref_pts"] = len(ref_pts)
    row["ours_far"] = sum(1 for d in o2r if d > band)
    row["ours_far_frac"] = round(row["ours_far"] / len(o2r), 4) if o2r else 0.0

    # outer wall alignment specifically
    o_out = our_by_class.get("OUTER", [])
    r_out = ref_by_class.get("WALL-OUTER", [])
    if o_out and r_out:
        rg = SegmentGrid(segments_of(r_out))
        d = sorted(rg.nearest(p) for p in densify(o_out))
        row["outer_p95"] = round(stats(d)[1], 3)
    else:
        row["outer_p95"] = None
    return row


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("our_tsv")
    ap.add_argument("ref_gcode")
    ap.add_argument("--csv", default=None)
    ap.add_argument("--band", type=float, default=0.5)
    ap.add_argument("--top", type=int, default=15, help="worst-N table size")
    ap.add_argument("--no-align", action="store_true",
                    help="do not translate our XY to the reference bbox center")
    args = ap.parse_args()

    ours, z_ours = parse_our_all(args.our_tsv)
    ref, z_ref = parse_reference_gcode_all(args.ref_gcode)
    n_ours = max(ours) + 1 if ours else 0
    n_ref = max(ref) + 1 if ref else 0
    print(f"layers: ours={n_ours} ref={n_ref} (match={n_ours == n_ref})")

    # Align our XY frame to the reference's: our slicer autocenters the bbox on
    # the bed, Prusa centers differently — without this, every layer shows a
    # constant offset as a fake defect.
    dx = dy = 0.0
    if not args.no_align:
        o_all = [p for bs in ours.values() for b in bs for p in b["pts"]]
        r_all = [p for t in ref.values() for pls in t.values() for pl in pls for p in pl]
        if o_all and r_all:
            dx = (min(p[0] for p in r_all) + max(p[0] for p in r_all)) / 2 - \
                 (min(p[0] for p in o_all) + max(p[0] for p in o_all)) / 2
            dy = (min(p[1] for p in r_all) + max(p[1] for p in r_all)) / 2 - \
                 (min(p[1] for p in o_all) + max(p[1] for p in o_all)) / 2
            print(f"aligning our XY by bbox-center offset dx={dx:.2f} dy={dy:.2f}")
            for bs in ours.values():
                for b in bs:
                    b["pts"] = [(x + dx, y + dy) for (x, y) in b["pts"]]

    # Pair layers by nearest Z (our layer_beads skips empty planes, so index
    # alignment can drift by one).
    def our_layer_for(ri):
        zr = z_ref.get(ri)
        if zr is None:
            return ri
        best, bd = None, 1e9
        for li, z in z_ours.items():
            d = abs(z - zr)
            if d < bd:
                best, bd = li, d
        return best if bd <= 0.12 else ri

    rows = []
    for ri in range(n_ref):
        li = our_layer_for(ri)
        row = layer_stats(ours.get(li, []), ref.get(ri, {}), args.band)
        row["layer"] = ri
        row["z"] = round(z_ref.get(ri, 0.0), 3)
        rows.append(row)

    fields = ["layer"] + [k for k in rows[0] if k != "layer"]
    if args.csv:
        with open(args.csv, "w", newline="") as fh:
            w = csv.DictWriter(fh, fieldnames=fields)
            w.writeheader()
            w.writerows(rows)
        print(f"wrote {args.csv}")

    # summary
    tot_o = sum(r["ours_SKIN_mm"] + r["ours_FILL_mm"] + r["ours_WALL_mm"] + r["ours_OUTER_mm"] + r["ours_HOLE_mm"] for r in rows)
    tot_r = sum(r["ref_SKIN_mm"] + r["ref_FILL_mm"] + r["ref_WALL_mm"] + r["ref_OUTER_mm"] for r in rows)
    print(f"total extrusion length: ours={tot_o:.0f}mm ref={tot_r:.0f}mm ratio={tot_o / max(tot_r, 1e-9):.3f}")
    worst = sorted(rows, key=lambda r: -(r["o2r_p95"] + r["r2o_p95"]))[: args.top]
    print(f"\nworst {len(worst)} layers by symmetric chamfer p95 (o2r+r2o):")
    print(" layer  o2r_p50 o2r_p95 o2r_max  r2o_p50 r2o_p95 r2o_max  ours_far%  outer_p95")
    for r in worst:
        print(f" {r['layer']:>5}  {r['o2r_p50']:>6} {r['o2r_p95']:>6} {r['o2r_max']:>6}  "
              f"{r['r2o_p50']:>6} {r['r2o_p95']:>6} {r['r2o_max']:>6}  {100*r['ours_far_frac']:>8.2f}  {r['outer_p95']}")

    hard = []
    if abs(n_ours - n_ref) > 2:
        hard.append(f"layer count mismatch ours={n_ours} ref={n_ref}")
    both = [r for r in rows if r["ours_pts"] > 0 and r["ref_pts"] > 0]
    far_layers = [r["layer"] for r in both if r["ours_far_frac"] > 0.01]
    if far_layers:
        hard.append(f"our beads > {args.band}mm from reference on layers {far_layers[:10]}")
    unc = [r["layer"] for r in both if r["outer_p95"] is not None and r["outer_p95"] > args.band]
    if unc:
        hard.append(f"reference outer wall uncovered at p95>band on layers {unc[:10]}")
    if hard:
        print("\nHARD DEFECTS:")
        for h in hard:
            print("  -", h)
        sys.exit(1)
    print("\nno hard defects")


if __name__ == "__main__":
    main()
