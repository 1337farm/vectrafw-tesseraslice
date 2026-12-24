#!/usr/bin/env python3
"""accuracy_vs_ref.py — benchy accuracy audit: ours vs Prusa ref vs mesh truth.

Compares OUR toolpaths (dump_all_layers TSV) and the Prusa reference G-code
against the actual STL surface (via ray_probe --dist signed distances):

  1. per-role mesh-distance distributions (mean/p50/p99) for ours + ref;
  2. outer-wall offset check: |dist| should cluster at w/2 (0.21 mm);
  3. violation counts: segments farther from the surface than role bounds;
  4. sub-layer scan: 1 mm column grid finds solid spans / void gaps thinner
     than half a layer height; reports whether each side extrudes there.

Usage:
  accuracy_vs_ref.py <ours.tsv> <ref.gcode> <stl> [--stride N] [--cap N]
                     [--sublayer] [--probe path/to/ray_probe]

Frames: ref = ours + (dx,dy) with dx,dy from bbox-center alignment computed
here (no magic constants); z is shared (both slice at nominal layer tops).
Queries run through ray_probe --dist (release), which uses the same
autocentered mesh as the slicer.

Exit 0 PASS / 1 FAIL (thresholds below); TSV summaries to stdout, diagnostics
to stderr.
"""
import math
import subprocess
import sys

# Reuse the reference parser (no duplication of G-code logic).
sys.path.insert(0, "/home/fff/vectrafw-tesseraslice/scripts")
from diff_print_vs_prusa import parse_reference_gcode_all

# ---- thresholds (calibrated 2026-11-03 benchy run 1; see CLAIM) ----
# Outer walls hug the boundary: centerline ~w/2 inside. Violations are
# asymmetric: sticking OUT (d > +0.10, elephant-foot/overhang excepted by
# volume) or sunk deep (d < -0.60). Interior roles (inner/solid/sparse) live
# at any depth by design — only printing in AIR (d > tol) is a violation.
OUTER_OUT = 0.10
OUTER_SUNK = -0.60
AIR_TOL = 0.10
FAIL_OUTER_RATE = 0.05    # fail if >5% of outer samples violate
FAIL_AIR_RATE = 0.01      # fail if >1% of any-role samples print in air
# -------------------------------------------------------------------------

ROLE_MAP = {  # ours TSV role -> audit bucket
    "Perimeter::Outer": "outer",
    "Perimeter::HoleOuter": "outer",
    "Perimeter::Inner": "inner",
    "Perimeter::HoleInner": "inner",
    "Perimeter::BrickStaggeredFull": "inner",
    "Perimeter::BrickBaseHalf": "inner",
    "Perimeter::BrickTopFlushHalf": "inner",
    "Perimeter::VariableWidth": "inner",
    "Skin::SolidTop": "solid",
    "Skin::SolidBottom": "solid",
    "Skin::TopSurface": "solid",
    "Infill::Gyroid": "sparse",
}


def load_ours(path, stride, cap):
    """Sampled (x, y, z, bucket) segment midpoints from dump_all_layers TSV."""
    pts = []
    n = 0
    with open(path) as f:
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) < 7:
                continue
            z = float(p[1])
            bucket = ROLE_MAP.get(p[3])
            if bucket is None:
                continue
            v = [tuple(map(float, q.split(","))) for q in p[6].split(" ") if q]
            for a, b in zip(v, v[1:]):
                n += 1
                if n % stride != 0 and bucket != "outer":
                    continue
                pts.append(((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, z, bucket))
                if len(pts) >= cap:
                    return pts
    return pts


def load_ref(path, zmap, dx, dy, stride, cap):
    """Sampled (x, y, z, bucket) extrusion-move midpoints, mapped to OUR frame."""
    ref, _ = parse_reference_gcode_all(path)
    pts = []
    n = 0
    for layer in sorted(ref):
        z = zmap[layer]
        for t, pls in ref[layer].items():
            bucket = "outer" if t == "WALL-OUTER" else (
                "inner" if t == "WALL-INNER" else (
                    "solid" if t.startswith("FILL") and "SOLID" in t else "sparse"))
            for pl in pls:
                for a, b in zip(pl, pl[1:]):
                    n += 1
                    if n % stride != 0 and bucket != "outer":
                        continue
                    pts.append(((a[0] + b[0]) / 2 - dx,
                                (a[1] + b[1]) / 2 - dy, z, bucket))
                    if len(pts) >= cap:
                        return pts
    return pts


def frame_offset(ours_path, ref_path):
    """Bbox-center dx,dy mapping ref frame -> ours frame (computed, not magic).

    Aligned on OUTER WALLS only: both slicers hug the same physical contour,
    so outer-wall bbox centers coincide. (Full-bead bboxes are polluted by
    asymmetric extras — our skirt vs ref support/brim — which biased the
    offset by ~0.6 mm in y and wrecked ref accuracy.)
    """
    ox0 = oy0 = 1e9
    ox1 = oy1 = -1e9
    with open(ours_path) as f:
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) < 7 or p[3] != "Perimeter::Outer":
                continue
            for q in p[6].split(" "):
                if not q:
                    continue
                x, y = map(float, q.split(","))
                ox0 = min(ox0, x)
                ox1 = max(ox1, x)
                oy0 = min(oy0, y)
                oy1 = max(oy1, y)
    ref, _ = parse_reference_gcode_all(ref_path)
    rx0 = ry0 = 1e9
    rx1 = ry1 = -1e9
    for subs in ref.values():
        for pl in subs.get("WALL-OUTER", []):
            for x, y in pl:
                rx0 = min(rx0, x)
                rx1 = max(rx1, x)
                ry0 = min(ry0, y)
                ry1 = max(ry1, y)
    return ((rx0 + rx1) / 2 - (ox0 + ox1) / 2,
            (ry0 + ry1) / 2 - (oy0 + oy1) / 2)


def probe(probe_bin, stl, pts):
    """Signed mesh distances for (x,y,z) list; returns [dist]."""
    q = "".join("%.3f,%.3f,%.3f\n" % (x, y, z) for x, y, z, _ in pts)
    out = subprocess.run([probe_bin, stl, "--dist"], input=q,
                         capture_output=True, text=True)
    if out.returncode != 0:
        sys.stderr.write(out.stderr[-2000:])
        raise SystemExit("ray_probe --dist failed")
    ds = []
    for line in out.stdout.splitlines():
        ds.append(float(line.split()[3]))
    assert len(ds) == len(pts), (len(ds), len(pts))
    return ds


def stats(ds):
    s = sorted(ds)
    n = len(s)
    mean = sum(s) / n
    p50 = s[n // 2]
    p99 = s[min(n - 1, int(n * 0.99))]
    return mean, p50, p99


def main():
    a = sys.argv[1:]
    ours_p, ref_p, stl = a[0], a[1], a[2]
    stride, cap, sublayer, probe_bin = 15, 12000, False, None
    i = 3
    while i < len(a):
        if a[i] == "--stride":
            stride = int(a[i + 1])
            i += 2
        elif a[i] == "--cap":
            cap = int(a[i + 1])
            i += 2
        elif a[i] == "--sublayer":
            sublayer = True
            i += 1
        elif a[i] == "--probe":
            probe_bin = a[i + 1]
            i += 2
        else:
            i += 1
    if probe_bin is None:
        probe_bin = "/home/fff/vectrafw-tesseraslice/target/release/examples/ray_probe"

    dx, dy = frame_offset(ours_p, ref_p)
    sys.stderr.write("frame offset dx=%.3f dy=%.3f\n" % (dx, dy))
    _, zmap = parse_reference_gcode_all(ref_p)

    ours = load_ours(ours_p, stride, cap)
    ref = load_ref(ref_p, zmap, dx, dy, stride, cap)
    sys.stderr.write("samples: ours=%d ref=%d\n" % (len(ours), len(ref)))

    od = probe(probe_bin, stl, ours)
    rd = probe(probe_bin, stl, ref)

    print("side\tbucket\tn\tmean\tp50\tp99\tviol\trate")
    fail = 0
    for side, pts, ds in (("ours", ours, od), ("ref", ref, rd)):
        by_b = {}
        for (_, _, _, b), d in zip(pts, ds):
            by_b.setdefault(b, []).append(d)
        for b in ("outer", "inner", "solid", "sparse"):
            ds = by_b.get(b, [])
            if not ds:
                continue
            mean, p50, p99 = stats(ds)
            if b == "outer":
                viol = sum(1 for d in ds if d > OUTER_OUT or d < OUTER_SUNK)
                rate = viol / len(ds)
                ok = rate <= FAIL_OUTER_RATE
            else:
                viol = sum(1 for d in ds if d > AIR_TOL)
                rate = viol / len(ds)
                ok = rate <= FAIL_AIR_RATE
            print("%s\t%s\t%d\t%.3f\t%.3f\t%.3f\t%d\t%.4f\t%s"
                  % (side, b, len(ds), mean, p50, p99, viol, rate,
                     "OK" if ok else "FAIL"))
            if not ok:
                fail = 1
    # outer offset from w/2: signed distance should sit at -0.21 (inside hug)
    for side, pts, ds in (("ours", ours, od), ("ref", ref, rd)):
        out = [d for (_, _, _, b), d in zip(pts, ds) if b == "outer"]
        if out:
            m = sum(abs(abs(d) - 0.21) for d in out) / len(out)
            print("%s\touter|d|-w/2\t%d\t%.4f" % (side, len(out), m))
            # z-split: first layer (elephant foot) vs the rest
            for band, pred in (("z<1", lambda z: z < 1.0),
                               ("z>=1", lambda z: z >= 1.0)):
                bd = [d for (_, _, z, b), d in zip(pts, ds)
                      if b == "outer" and pred(z)]
                if bd:
                    vo = sum(1 for d in bd if d > OUTER_OUT or d < OUTER_SUNK)
                    print("%s\touter-%s\t%d\tviol=%d\trate=%.4f"
                          % (side, band, len(bd), vo, vo / len(bd)))

    if sublayer:
        fail |= sublayer_scan(probe_bin, stl, ours_p, ref_p, dx, dy, zmap)

    print("ACCURACY: %s" % ("PASS" if fail == 0 else "FAIL"))
    return fail


def sublayer_scan(probe_bin, stl, ours_p, ref_p, dx, dy, zmap):
    """1 mm column grid: find solid spans / void gaps thinner than h/2."""
    import math
    xs = [80 + i for i in range(61)]
    ys = [94 + i for i in range(32)]
    q = "".join("%d,%d\n" % (x, y) for x in xs for y in ys)
    out = subprocess.run([probe_bin, stl, "--column"], input=q,
                         capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit("column scan failed")
    H = 0.228
    thin_solids, thin_voids = [], []
    for line in out.stdout.splitlines():
        f = line.split()
        x, y, n = float(f[0]), float(f[1]), int(f[2])
        zs = sorted((float(v) for v in f[3:]), reverse=True)
        # spans between consecutive crossings alternate solid/void; top span
        # is air. Solid spans are (zs[1]-zs[2]), (zs[3]-zs[4]), ...
        for k in range(1, len(zs) - 1, 2):
            top, bot = zs[k], zs[k + 1]
            if 0.001 < top - bot < H / 2:
                thin_solids.append((x, y, round(bot, 3), round(top, 3)))
        for k in range(2, len(zs) - 1, 2):
            top, bot = zs[k], zs[k + 1]
            if 0.001 < top - bot < H / 2:
                thin_voids.append((x, y, round(bot, 3), round(top, 3)))
    print("sublayer: thin_solids=%d thin_voids=%d (grid 1mm)" % (len(thin_solids), len(thin_voids)))
    feats = thin_solids[:10] + thin_voids[:10]
    for feat in feats:
        print("  feat x=%.1f y=%.1f z=[%.3f,%.3f]" % feat)
    # Presence check on the first few of each: is there extrusion nearby?
    return check_presence(feats, ours_p, ref_p, dx, dy, zmap)


def check_presence(feats, ours_p, ref_p, dx, dy, zmap):
    import math
    # index ours beads by layer z (rounded)
    ours_by_z = {}
    with open(ours_p) as f:
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) < 7:
                continue
            z = round(float(p[1]), 3)
            pts = [tuple(map(float, q.split(","))) for q in p[6].split(" ") if q]
            ours_by_z.setdefault(z, []).extend(pts)
    ref, _ = parse_reference_gcode_all(ref_p)
    ref_by_z = {}
    for layer, subs in ref.items():
        z = round(zmap[layer], 3)
        for sub in subs.values():
            for pl in sub:
                ref_by_z.setdefault(z, []).extend(
                    [(x - dx, y - dy) for x, y in pl])
    miss = 0
    for (x, y, z0, z1) in feats[:20]:
        zc = round((z0 + z1) / 2, 3)
        # nearest layer in each side
        oz = min(ours_by_z, key=lambda z: abs(z - zc))
        rz = min(ref_by_z, key=lambda z: abs(z - zc))
        od = min((math.hypot(px - x, py - y) for px, py in ours_by_z[oz]),
                 default=1e9)
        rd = min((math.hypot(px - x, py - y) for px, py in ref_by_z[rz]),
                 default=1e9)
        flag = ""
        if abs(oz - zc) > 0.114 + 1e-9 and od < 1.0:
            flag += " OURS-OFFLAYER"
            miss = 1
        if abs(rz - zc) > 0.114 + 1e-9 and rd < 1.0:
            flag += " REF-OFFLAYER"
        print("  zc=%.3f ours(dz=%.3f,xy=%.2f) ref(dz=%.3f,xy=%.2f)%s"
              % (zc, oz - zc, od, rz - zc, rd, flag))
    return 0  # informative in v1 (no fail; calibrates the detector)


if __name__ == "__main__":
    sys.exit(main())
