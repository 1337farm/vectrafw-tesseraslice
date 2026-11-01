#!/usr/bin/env python3
"""Diff one sliced layer against a reference slicer's G-code.

The reference G-code is produced by an *unmodified third-party slicer* (e.g.
`CuraEngine slice ... -l model.stl -o ref.gcode`) or is a pre-sliced file. We never
consume that output to print; it is only a geometric oracle for the layer we generate.

Inputs
------
1. `<reference.gcode>` - a CuraEngine/Cura or PrusaSlicer G-code file. Layer changes are
   marked with Cura's `;LAYER:n` or PrusaSlicer's `;LAYER_CHANGE`; extrusion type with
   `;TYPE:...` (Cura's `WALL-OUTER` or PrusaSlicer's `External perimeter`), extrusion
   moves `G1 ... E...`, travel moves `G0`/`G1` without E. Nothing from the reference is
   fed back into our slicer or printer.
2. `<our_layer.tsv>` - produced by
   `cargo run -p vectra-cli --example dump_layer -- model.stl <layer> > our_l0.tsv`
   (columns: index, role_tag, is_closed, vertex_count, "x,y x,y ...").

Generate the reference with the *same settings* as the profile under test. Wall widths,
wall count and solid-layer count change both the wall length and how much of a layer is
skin, so an unmatched reference is only useful as a smoke test. For the default
"fast prototype, structural" profile (0.228 mm layers, 4 walls of 0.42/0.54 mm,
3 bottom layers), a local CuraEngine works:

    CuraEngine slice -j fdmprinter.def.json -j fdmextruder.def.json \
      -s layer_height=0.228 -s layer_height_0=0.228 \
      -s wall_line_count=4 -s wall_line_width_0=0.42 -s wall_line_width_x=0.54 \
      -s skin_line_width=0.54 -s bottom_layers=3 -s top_layers=4 \
      -s adhesion_type=none -l model.stl -o ref.gcode

Cura drops the mesh onto the bed, so its layer 0 Z is `layer_height_0`. Our slicer
slices from the STL's own minimum Z: keep the model resting at z=0 (as Cura expects)
and compare 0-based layer N with layer N; a z-translated STL shifts every plane by
half a layer and makes horizontal features disagree.

Reports per class (outer wall / all walls / skin):
  * loop and segment counts, total length,
  * symmetric chamfer distance (reference -> ours, ours -> reference): p50/p95/max,
  * outer-wall bounding boxes,
  * our extrusion midpoints that fall outside the reference part outline, and solid
    skin/fill midpoints that fall in a reference void (even containment depth).
    Supports, rafts and purge structures print outside the part by design and are
    excluded from that containment check.

`band` (6th argument, `argv[5]`, default 0.35 mm) ignores points within that distance of a
reference contour: wall centreline placement differs by half a bead width between
slicers, and elephant-foot compensation shifts it further. Only points clearly away
from every reference ring count as outside/void intrusions.

Exit code is 1 when a hard defect is found (bead outside the reference part, solid
skin/fill deep in a void, or reference outer walls not covered by our walls at p95
above the tolerance), so it can gate a regression run. Extra passes on our side
(medial-axis fill, brick stacking) are reported but do not fail the diff because
they are intentional differences from the reference slicer.
"""

import math
import sys
from collections import defaultdict

WALL_TYPES = {"WALL-OUTER", "WALL-INNER"}

# Normalize PrusaSlicer's human-readable extrusion types to Cura's tags.
TYPE_ALIASES = {
    "EXTERNAL PERIMETER": "WALL-OUTER",
    "PERIMETER": "WALL-INNER",
    "OVERHANG PERIMETER": "WALL-INNER",
    "SOLID INFILL": "SKIN",
    "TOP SOLID INFILL": "SKIN",
    "BOTTOM SOLID INFILL": "SKIN",
    "BRIDGE INFILL": "SKIN",
    "INTERNAL INFILL": "FILL",
    "GAP FILL": "FILL",
    "SUPPORT MATERIAL": "SUPPORT",
    "SUPPORT MATERIAL INTERFACE": "SUPPORT",
    "CUSTOM": "UNKNOWN",
    # Our slicer emits Bridge::Line for bridging; treat it as SKIN so both
    # sides land in the same bucket (matches BRIDGE INFILL -> SKIN above).
    "BRIDGE::LINE": "SKIN",
}


# ----------------------------------------------------------------------------- geometry
def seg_seg_distance(a, b, c, d):
    """Minimum distance between segments ab and cd (2D)."""
    def pt_seg(p, s0, s1):
        px, py = p
        x0, y0 = s0
        x1, y1 = s1
        dx, dy = x1 - x0, y1 - y0
        den = dx * dx + dy * dy
        t = 0.0 if den == 0.0 else ((px - x0) * dx + (py - y0) * dy) / den
        t = max(0.0, min(1.0, t))
        qx, qy = x0 + t * dx, y0 + t * dy
        return math.hypot(px - qx, py - qy)

    if segments_intersect(a, b, c, d):
        return 0.0
    return min(
        pt_seg(a, c, d),
        pt_seg(b, c, d),
        pt_seg(c, a, b),
        pt_seg(d, a, b),
    )


def orient(a, b, c):
    return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])


_EPS_ORIENT = 1e-9


def segments_intersect(a, b, c, d):
    # Robust orientation test with epsilon: endpoint touch and collinear
    # overlap count as intersecting. Proof: orient() is the 2-D cross product
    # (b-a)x(c-a); sign gives side. Requiring strict (o1>0)!=(o2>0) misses
    # o==0 (touch). Using o1*o2<=eps covers touch/collinear.
    o1, o2 = orient(a, b, c), orient(a, b, d)
    o3, o4 = orient(c, d, a), orient(c, d, b)
    if abs(o1) <= _EPS_ORIENT or abs(o2) <= _EPS_ORIENT or abs(o3) <= _EPS_ORIENT or abs(o4) <= _EPS_ORIENT:
        # Touching: verify bounding boxes overlap (collinear or endpoint).
        def bbox_overlap(p, q, r, s):
            return (max(min(p[0], q[0]), min(r[0], s[0])) <= min(max(p[0], q[0]), max(r[0], s[0])) + _EPS_ORIENT
                and max(min(p[1], q[1]), min(r[1], s[1])) <= min(max(p[1], q[1]), max(r[1], s[1])) + _EPS_ORIENT)
        if o1 * o2 <= _EPS_ORIENT and o3 * o4 <= _EPS_ORIENT and bbox_overlap(a, b, c, d):
            return True
        # Non-collinear touch still counts only if boxes overlap.
        return o1 * o2 <= 0.0 and o3 * o4 <= 0.0 and bbox_overlap(a, b, c, d)
    return (o1 > 0) != (o2 > 0) and (o3 > 0) != (o4 > 0)


def point_in_polygon(p, poly):
    x, y = p
    inside = False
    n = len(poly)
    j = n - 1
    for i in range(n):
        xi, yi = poly[i]
        xj, yj = poly[j]
        if (yi > y) != (yj > y):
            x_cross = xi + (y - yi) * (xj - xi) / (yj - yi)
            if x < x_cross:
                inside = not inside
        j = i
    return inside


def polyline_length(pts):
    return sum(math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1])
               for i in range(len(pts) - 1))


def densify(polylines, step=0.25):
    pts = []
    for pl in polylines:
        for i in range(len(pl) - 1):
            ax, ay = pl[i]
            bx, by = pl[i + 1]
            d = math.hypot(bx - ax, by - ay)
            n = max(1, int(d / step))
            for k in range(n):
                t = k / n
                pts.append((ax + (bx - ax) * t, ay + (by - ay) * t))
    return pts


def segments_of(polylines):
    out = []
    for pl in polylines:
        for i in range(len(pl) - 1):
            out.append((pl[i], pl[i + 1]))
    return out


class SegmentGrid:
    """Uniform grid over segments for fast nearest-segment queries."""

    def __init__(self, segments, cell=1.0):
        self.cell = cell
        self.segments = segments
        self.grid = defaultdict(list)
        for idx, (a, b) in enumerate(segments):
            x0, x1 = sorted((a[0], b[0]))
            y0, y1 = sorted((a[1], b[1]))
            for gx in range(int(x0 // cell), int(x1 // cell) + 1):
                for gy in range(int(y0 // cell), int(y1 // cell) + 1):
                    self.grid[(gx, gy)].append(idx)

    def nearest(self, p):
        if not self.segments:
            return float("inf")
        gx, gy = int(p[0] // self.cell), int(p[1] // self.cell)
        best = float("inf")
        # Start at ring 0: the nearest segment is often in the query point's own
        # cell. Skipping it used to report sub-cell distances as ~one cell.
        for ring in range(0, 65):
            for dx in range(-ring, ring + 1):
                for dy in range(-ring, ring + 1):
                    if max(abs(dx), abs(dy)) != ring:
                        continue
                    for idx in self.grid.get((gx + dx, gy + dy), ()):
                        a, b = self.segments[idx]
                        best = min(best, pt_seg_sq(p, a, b))
            # Every unvisited cell is at least `ring * cell` away, so once the best
            # hit is no farther than that, no later ring can improve it.
            if math.sqrt(best) <= ring * self.cell:
                return math.sqrt(best)
        return math.sqrt(best)


def pt_seg_sq(p, a, b):
    px, py = p
    ax, ay = a
    bx, by = b
    dx, dy = bx - ax, by - ay
    den = dx * dx + dy * dy
    t = 0.0 if den == 0.0 else ((px - ax) * dx + (py - ay) * dy) / den
    t = max(0.0, min(1.0, t))
    qx, qy = ax + t * dx, ay + t * dy
    return (px - qx) ** 2 + (py - qy) ** 2


# -------------------------------------------------------------------------- G-code side
def parse_reference_gcode(path, want_layer):
    """Returns {type: [polyline, ...]} for the requested layer."""
    loops = defaultdict(list)
    current = []
    cur_type = "UNKNOWN"
    layer = -1
    active = False
    last = None
    last_e = None  # last seen absolute E value; reset by G92
    use_layer_change = None  # None until the file shows its layer marker format

    def flush():
        nonlocal current
        if len(current) >= 2:
            loops[cur_type].append(current)
        current = []

    with open(path, "r", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if line.startswith(";LAYER:"):
                use_layer_change = False
                if active:
                    flush()
                    break
                layer = int(line[7:])
                active = layer == want_layer
                continue
            if line == ";LAYER_CHANGE":
                if use_layer_change is False:
                    continue  # Cura file that also carries the other marker
                use_layer_change = True
                if active:
                    flush()
                    break
                layer += 1
                active = layer == want_layer
                continue
            if line.startswith("G92"):
                # Absolute extrusion baseline reset, e.g. `G92 E0`.
                for tok in line.split()[1:]:
                    if tok.startswith("E"):
                        try:
                            last_e = float(tok[1:])
                        except ValueError:
                            pass
                continue
            if not active:
                continue
            if line.startswith(";TYPE:"):
                flush()
                raw_type = line[6:].strip().upper()
                cur_type = TYPE_ALIASES.get(raw_type, raw_type)
                last = None
                continue
            if line.startswith(("G0", "G1")):
                x = y = None
                e_val = None
                for tok in line.split()[1:]:
                    if tok.startswith("X"):
                        try:
                            x = float(tok[1:])
                        except ValueError:
                            pass
                    elif tok.startswith("Y"):
                        try:
                            y = float(tok[1:])
                        except ValueError:
                            pass
                    elif tok.startswith("E"):
                        try:
                            e_val = float(tok[1:])
                        except ValueError:
                            pass
                if x is None or y is None:
                    continue
                p = (x, y)
                # Extrusion iff G1 with an E word that advances past the last
                # seen E. This handles `G92 E0` resets which otherwise look
                # like `E0` extrusion under a naive `E >= 0` test.
                if e_val is not None:
                    if last_e is None:
                        extrudes = e_val > 1e-9
                    else:
                        extrudes = e_val > last_e + 1e-9
                    last_e = e_val
                else:
                    extrudes = False
                if line.startswith("G1") and extrudes:
                    if last is not None and current and current[-1] != last:
                        # A type change with no ;TYPE line still splits the path.
                        flush()
                    if not current:
                        current = [last] if last is not None else []
                    if not current or current[-1] != p:
                        current.append(p)
                else:
                    # Travel/retract: end the current extrusion path at its last
                    # extruded point. Appending the travel destination would draw a
                    # phantom straight line across the part.
                    flush()
                last = p
    if active:
        flush()
    return loops


# ------------------------------------------------------------------------- our side
def parse_our_layer(path):
    beads = []
    with open(path, "r") as fh:
        for line in fh:
            line = line.rstrip("\n")
            if not line or line.startswith("layer "):
                continue
            parts = line.split("\t")
            if len(parts) != 5:
                continue
            _, role, closed, _n, pts = parts
            pts = pts.strip()
            poly = []
            if pts:
                for pair in pts.split(" "):
                    x, y = pair.split(",")
                    poly.append((float(x), float(y)))
            beads.append({"role": role, "closed": closed == "true", "pts": poly})
    return beads


def classify(role):
    if role == "Perimeter::Outer":
        return "OUTER"
    if role.startswith("Perimeter::Hole"):
        return "HOLE"
    if role.startswith("Perimeter::"):
        return "WALL"
    if role.startswith("Skin::"):
        return "SKIN"
    if role.startswith("Bridge::"):
        return "SKIN"
    if role.startswith("Infill::"):
        return "FILL"
    return "OTHER"


def stats(values):
    if not values:
        return (0.0, 0.0, 0.0)
    values = sorted(values)
    p50 = values[len(values) // 2]
    p95 = values[min(len(values) - 1, int(len(values) * 0.95))]
    return (p50, p95, values[-1])


def bbox(polylines):
    xs = [p[0] for pl in polylines for p in pl]
    ys = [p[1] for pl in polylines for p in pl]
    if not xs:
        return None
    return (min(xs), max(xs), min(ys), max(ys))


def largest_loop(polylines):
    best = None
    best_area = -1.0
    for pl in polylines:
        xs = [p[0] for p in pl]
        ys = [p[1] for p in pl]
        if not xs:
            continue
        area = (max(xs) - min(xs)) * (max(ys) - min(ys))
        if area > best_area:
            best_area = area
            best = pl
    return best


def loop_center(pl):
    xs = [p[0] for p in pl]
    ys = [p[1] for p in pl]
    return (0.5 * (min(xs) + max(xs)), 0.5 * (min(ys) + max(ys)))


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    ref_path, our_path = argv[1], argv[2]
    layer = int(argv[3]) if len(argv) > 3 else 0
    tol = float(argv[4]) if len(argv) > 4 else 0.35
    band = float(argv[5]) if len(argv) > 5 else 0.35
    align = "--no-align" not in argv

    ref_loops = parse_reference_gcode(ref_path, layer)
    our_beads = parse_our_layer(our_path)

    ref_outer = ref_loops.get("WALL-OUTER", [])
    ref_walls = [pl for t, pls in ref_loops.items() if t in WALL_TYPES for pl in pls]
    ref_skin = [pl for t, pls in ref_loops.items() if t == "SKIN" for pl in pls]
    # CuraEngine emits hole boundaries as WALL-OUTER; our slicer tags those
    # `Perimeter::HoleOuter` and keeps `Perimeter::Outer` for solid islands, so compare
    # "outer-equivalent" loops (solid islands + void boundaries) against WALL-OUTER.
    ours_outer = [b["pts"] for b in our_beads
                  if classify(b["role"]) in ("OUTER", "HOLE")]
    ours_walls = [b["pts"] for b in our_beads
                  if classify(b["role"]) in ("OUTER", "WALL", "HOLE")]
    ours_skin = [b["pts"] for b in our_beads if classify(b["role"]) == "SKIN"]

    offset = (0.0, 0.0)
    if align and ref_outer and ours_outer:
        r = loop_center(largest_loop(ref_outer))
        o = loop_center(largest_loop(ours_outer))
        offset = (r[0] - o[0], r[1] - o[1])
        shifted = []
        for pl in ref_outer:
            shifted.append([(x - offset[0], y - offset[1]) for (x, y) in pl])
        ref_outer = shifted
        ref_walls = [[(x - offset[0], y - offset[1]) for (x, y) in pl] for pl in ref_walls]
        ref_skin = [[(x - offset[0], y - offset[1]) for (x, y) in pl] for pl in ref_skin]
        ref_loops = {k: [[(x - offset[0], y - offset[1]) for (x, y) in pl] for pl in pls]
                     for k, pls in ref_loops.items()}

    print(f"layer {layer}")
    if align:
        print(f"  alignment (reference -> ours): dx={-offset[0]:+.3f} dy={-offset[1]:+.3f} mm")
    print(f"  reference loops by type: " +
          ", ".join(f"{k}={len(v)}" for k, v in sorted(ref_loops.items())))
    print(f"  rigid ref bbox outer: {bbox(ref_outer)}")
    print(f"  ours bbox outer:      {bbox(ours_outer)}")
    print("  note: 2D same-index comparison; Z is not compared. Keep the model resting at z=0,")
    print("  otherwise a z-translated STL shifts every plane by ~half a layer and looks like a defect.")
    if (len(ref_outer) == 0) != (len(ours_outer) == 0):
        print("  HINT: one side has no outer loops for this layer index. If the model was not at z=0")
        print("  in both slicers, layer N in one file corresponds to a different Z in the other.")

    def compare(name, ref, ours):
        if not ref or not ours:
            print(f"  [{name}] missing side: ref={len(ref)} ours={len(ours)}")
            return None
        ref_segs = segments_of(ref)
        our_segs = segments_of(ours)
        grid_ref = SegmentGrid(ref_segs)
        grid_ours = SegmentGrid(our_segs)
        fwd = [grid_ref.nearest(p) for p in densify(ours, 0.4)]
        bwd = [grid_ours.nearest(p) for p in densify(ref, 0.4)]
        ref_len = sum(polyline_length(pl) for pl in ref)
        our_len = sum(polyline_length(pl) for pl in ours)
        f = stats(fwd)
        b = stats(bwd)
        print(f"  [{name}] ref_len={ref_len:.1f}mm ours_len={our_len:.1f}mm "
              f"loops ref={len(ref)} ours={len(ours)}")
        print(f"  [{name}] ours->ref  p50={f[0]:.3f} p95={f[1]:.3f} max={f[2]:.3f} mm")
        print(f"  [{name}] ref->ours  p50={b[0]:.3f} p95={b[1]:.3f} max={b[2]:.3f} mm")
        return (f, b)

    outer_cmp = compare("outer wall", ref_outer, ours_outer)
    compare("all walls", ref_walls, ours_walls)
    if ref_skin:
        compare("skin", ref_skin, ours_skin)

    # Containment against the reference outline: odd containment depth is solid, an
    # even depth >= 2 is a reference void (hole), depth 0 is outside the part.
    # Wall centerlines legitimately sit half a bead inside a void boundary, so a
    # midpoint is only reported when it is clearly away from every reference ring.
    # Cura can split an outer wall where a thin wall is reclassified as inner,
    # leaving an open polyline. Point-in-polygon implicitly closes it, so add
    # that closing segment to the distance grid as well; otherwise points beside
    # the gap look several millimetres away from the reference.
    solid_rings = [pl + [pl[0]] if pl and pl[0] != pl[-1] else pl for pl in ref_outer]
    ring_grid = SegmentGrid(segments_of(solid_rings), cell=1.0) if solid_rings else None
    outside, in_void = [], []
    for bead in our_beads:
        # Supports, rafts and purge structures are intentionally printed outside the
        # part outline (and the reference profile may have them disabled entirely),
        # so only model geometry participates in the containment check.
        if bead["role"].split("::")[0] in ("Support", "Adhesion", "Purge", "Raft"):
            continue
        pts = bead["pts"]
        n = len(pts)
        segs = n if bead["closed"] else n - 1
        for i in range(max(0, segs)):
            a = pts[i]
            b = pts[(i + 1) % n]
            mid = (0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]))
            if solid_rings:
                if ring_grid.nearest(mid) < band:
                    continue
                depth = sum(1 for ring in solid_rings if point_in_polygon(mid, ring))
                if depth == 0:
                    outside.append((bead["role"], mid))
                elif depth % 2 == 0 and classify(bead["role"]) in ("SKIN", "FILL"):
                    # A wall centreline may legitimately sit just inside a void
                    # boundary (and elephant-foot compensation moves it further);
                    # solid skin/fill printed deep inside a void is the real defect.
                    in_void.append((bead["role"], mid))

    print(f"  our midpoints outside reference outer ring: {len(outside)}"
          + (f" e.g. {outside[:4]}" if outside else ""))
    print(f"  solid skin/fill inside a reference void:    {len(in_void)}"
          + (f" e.g. {in_void[:4]}" if in_void else ""))

    # Asymmetric checks: the reference may legitimately contain paths our slicer
    # expresses differently (Arachne wide walls, medial-axis fill). What must hold is
    # that every reference outline point is covered by ours, and that we print nothing
    # outside the part or deep inside a void.
    failed = (
        bool(outside)
        or bool(in_void)
        or (outer_cmp is not None and outer_cmp[1][1] > tol)
    )
    print("RESULT:", "DEFECT" if failed else "OK")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
