#!/usr/bin/env python3
"""Repo-root static server + local slice API (with live streaming) for the viewer.

Serves the repo root (so /viewer/, /target/benchy.vir, /tools/hil/ all work)
and adds:

  GET  /api/slice/status            -> readiness + layer math constants + default model info
  POST /api/slice?name=foo.stl      -> blocking: STL body -> 200 .vir bytes (compat/tests)
  POST /api/slice?default=benchy    -> blocking: slice tests/fixtures/3d_benchy.stl
  POST /api/slice/start?name=foo.stl|?default=benchy  -> {"job": id} (STL body for uploads)
  GET  /api/slice/progress?job=id   -> SSE (text/event-stream) of vectra-cli --stream events
  GET  /api/slice/result?job=id     -> 200 .vir bytes once done (409 while running, 404 unknown)
  GET  /shots/                         -> frame review gallery (Copy-id + per-card delete; one inline copy script, no remote URLs)
  GET  /shots/view?img=<f>            -> frame page: click-to-pin, regions, comments
  POST /shots/upload                   -> multipart PNG/JPEG upload (32 MiB cap, magic-checked)
  POST /shots/annotate                 -> pin / rect-from-pins / comment / delete (sidecar JSON)
  GET  /api/shots                      -> JSON list of frames + note counts
  GET  /api/shots/notes?img=<f>        -> JSON sidecar (natural-px marks; image never modified)

Slicing runs `target/release/vectra-cli slice <in.stl> <out.vir> "<intent>" --stream`
(argv list only, no shell) in a fresh temp dir, streaming its per-layer JSON
events to /progress. Uploads capped at 256 MiB, names sanitized to basenames.

Layer-count math (mirrors vectra-cli/src/lib.rs:1169):
  layers = max(1, ceil(max(z_max - z_min, h) / h)),  h = 0.228 mm for the
  "supportless, fast prototype, structural" intent (profile pinned by
  tests/test_benchy_prusa_comparison.rs; calibrated on benchy: z 0..48.0 mm ->
  ceil(48.0/0.228) = 211 = actual .vir layer count).

Usage:
  python3 tools/serve.py [--port 8081] [--host 0.0.0.0]
  # then open http://<lan-ip>:8081/viewer/ (default host binds all interfaces;
  # --host 127.0.0.1 restricts to loopback)
"""
import argparse
import calendar
import gzip
import hashlib
import html
import json
import math
import os
import re
import shutil
import hashlib
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid
import zlib
from collections import OrderedDict
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOG_DIR = os.path.join(REPO, "target", "logs")
CLIENT_LOG = os.path.join(LOG_DIR, "client.log")  # JSONL, rotated at 5 MiB
ERROR_SPOOL_DIR = os.path.join(LOG_DIR, "errors")  # one file per client error
ERROR_SPOOL_KEEP = 20  # newest spool files kept; older pruned on each write
LOG_MAX_BYTES = 5 * 1024 * 1024
# VECTRA_CLI is a scoped test override; production defaults to the release CLI.
CLI = os.environ.get("VECTRA_CLI", os.path.join(REPO, "target/release/vectra-cli"))
DEFAULT_STL = os.path.join(REPO, "tests/fixtures/3d_benchy.stl")
INTENT = "supportless, fast prototype, structural"
LAYER_HEIGHT_MM = 0.228  # see module docstring for provenance/calibration
MAX_UPLOAD = 256 * 1024 * 1024
SLICE_TIMEOUT_S = 900
NAME_RE = re.compile(r"^[A-Za-z0-9._-]+$")

# CLAIM-1116: build identity for the viewer title superscript. Derived once
# at startup from the serving tree's git HEAD (short hash + commit time in
# UTC + dirty flag); falls back to "unknown" off-git (exported tarball) so
# /api/version never 500s. A phone screenshot of the title then proves
# exactly which build rendered it. Stdlib only (time is already imported).
def _build_version():
    try:
        h = subprocess.run(["git", "rev-parse", "--short=12", "HEAD"],
                           cwd=REPO, capture_output=True, text=True, timeout=10)
        t = subprocess.run(["git", "log", "-1", "--format=%ct"],
                           cwd=REPO, capture_output=True, text=True, timeout=10)
        d = subprocess.run(["git", "status", "--porcelain"],
                           cwd=REPO, capture_output=True, text=True, timeout=10)
        if h.returncode != 0 or t.returncode != 0:
            raise RuntimeError("git HEAD unreadable")
        stamp = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(int(t.stdout.strip())))
        return {"commit": h.stdout.strip(), "built_utc": stamp,
                "dirty": bool(d.stdout.strip())}
    except Exception:
        return {"commit": "unknown", "built_utc": "unknown", "dirty": False}


BUILD_VERSION = _build_version()

# CLAIM-1156: lockstep build identity. The header stamp used to freeze at
# server startup (git HEAD commit time only), so a dirty tree or an old
# daemon showed a stale time and hid viewer-asset drift. /api/version now
# answers every request from the live tree: the server/slicer side (git HEAD
# + commit UTC + dirty, via _build_version) AND the viewer side (sha256 over
# the served viewer assets + newest asset mtime in the same UTC shape, so
# the viewer reuses one local-time formatter). Both halves are read in the
# same request, so the two hashes can never disagree about tree state.
# Stdlib only; failures degrade field-wise to "unknown", never 500.
VIEWER_STAMP_FILES = ("viewer/index.html", "viewer/viewer_native.js")


def _viewer_version():
    try:
        newest = 0.0
        h = hashlib.sha256()
        for rel in VIEWER_STAMP_FILES:
            p = os.path.join(REPO, rel)
            with open(p, "rb") as f:
                h.update(f.read())
            mt = os.path.getmtime(p)
            if mt > newest:
                newest = mt
        stamp = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(newest))
        return {"viewer": h.hexdigest()[:12], "viewer_built_utc": stamp}
    except Exception:
        return {"viewer": "unknown", "viewer_built_utc": "unknown"}


def _live_version():
    try:
        v = _build_version()
        v.update(_viewer_version())
        return v
    except Exception:
        return dict(BUILD_VERSION)

# Shots review (CLAIM-1008): hosted render frames + pixel-anchored review.
# Images live in tools/shots/img/ (served statically); every mark the user
# places is appended to tools/shots/notes/<img>.json (sidecar) — originals
# are never modified, so display px always map back to natural px exactly.
SHOTS_DIR = os.path.join(REPO, "tools", "shots")
SHOTS_IMG_DIR = os.path.join(SHOTS_DIR, "img")
SHOTS_NOTES_DIR = os.path.join(SHOTS_DIR, "notes")
SHOTS_MAX_UPLOAD = 32 * 1024 * 1024
SHOTS_DISPLAY_W = 960  # CSS px wide the /shots/view page renders each frame
# CLAIM-1023: the 8 direct-manipulation grips per rect: 4 corners + 4 edge
# centers. Order is fixed (clockwise from NW) so the view page and the
# test fence enumerate the same set; the drag script maps each name to the
# corners it pulls (w->x0, e->x1, n->y0, s->y1, corners pull both axes).
SHOTS_HANDLES = ("nw", "n", "ne", "e", "se", "s", "sw", "w")
SHOT_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*\.(png|jpg|jpeg)$", re.IGNORECASE)

BENCHMARK_MODELS_DIR = os.path.join(REPO, "tests", "fixtures", "benchmark_models")
BENCHMARK_MODELS = {
    "3d_benchy": {
        "id": "3d_benchy",
        "name": "3D Benchy",
        "description": "Classic all-in-one 3D print benchmark (overhangs, hull, roof, text)",
        "file": "3d_benchy.stl",
    },
    "dragon": {
        "id": "dragon",
        "name": "Water / Stanford Dragon",
        "description": "Organic curvature, high-density mesh, horns, wings & scales",
        "file": "dragon.stl",
    },
    "autodesk_kickstarter_fdm": {
        "id": "autodesk_kickstarter_fdm",
        "name": "Autodesk & Kickstarter FDM Test",
        "description": "Standardized protocol: 15°-70° overhangs, bridges, tolerance holes, spires",
        "file": "autodesk_kickstarter_fdm.stl",
    },
    "all_in_one_torture": {
        "id": "all_in_one_torture",
        "name": "All-In-One Torture Test",
        "description": "Bridges, overhang angles, debossed scale, spikes & stringing towers",
        "file": "all_in_one_torture.stl",
    },
    "print_in_place_flexi_rex": {
        "id": "print_in_place_flexi_rex",
        "name": "Print-In-Place Flexi Rex",
        "description": "Articulated print-in-place hinges with 0.3mm-0.4mm joint clearances",
        "file": "print_in_place_flexi_rex.stl",
    },
    "tolerance_gauge": {
        "id": "tolerance_gauge",
        "name": "Concentric Tolerance Gauge",
        "description": "Precision clearance test (0.1mm, 0.2mm, 0.3mm, 0.4mm, 0.5mm gaps)",
        "file": "tolerance_gauge.stl",
    },
    "calibration_cube": {
        "id": "calibration_cube",
        "name": "20mm XYZ Calibration Cube",
        "description": "Dimensional accuracy, sharp corners, axis orientation",
        "file": "calibration_cube.stl",
    },
    "stanford_bunny": {
        "id": "stanford_bunny",
        "name": "Stanford Bunny",
        "description": "Complex organic surfaces, freeform topology & curvature",
        "file": "stanford_bunny.stl",
    },
    "bridge_torture": {
        "id": "bridge_torture",
        "name": "Horizontal Bridge Torture",
        "description": "Multi-span bridging spans from 10mm to 50mm",
        "file": "bridge_torture.stl",
    },
    "overhang_torture": {
        "id": "overhang_torture",
        "name": "Cantilever Overhang Torture",
        "description": "Stepped overhang angles from 20° to 70°",
        "file": "overhang_torture.stl",
    },
    "thin_feature_stress": {
        "id": "thin_feature_stress",
        "name": "Thin Walls & Feature Stress",
        "description": "Single-perimeter thin walls and pin extrusions",
        "file": "thin_feature_stress.stl",
    },
}

SLICER_ENGINES = {
    "tessera": {
        "id": "tessera",
        "name": "Tessera Slicer (Native VIR Stream)",
        "format": "vir",
        "description": "std-only Rust Tessera slicer with live per-layer streaming splines",
    },
    "prusa29": {
        "id": "prusa29",
        "name": "PrusaSlicer 2.9 (G-code)",
        "format": "gcode",
        "description": "PrusaSlicer 2.9.2 engine with matched FDM baseline profile",
    },
    "prusa30": {
        "id": "prusa30",
        "name": "PrusaSlicer 3.0 (G-code)",
        "format": "gcode",
        "description": "PrusaSlicer 3.0 alpha engine with matched profile",
    },
}

PRUSA29_INI = os.path.join(REPO, "scripts", "benchy_matched_prusa.ini")
PRUSA30_JSON = os.path.join(REPO, "scripts", "benchy_matched_prusa_3x.json")

# PrusaSlicer binary resolution (mirrors tests/common/mod.rs::prusa_slicer_bin).
# Repo-local aarch64 wrappers exist only on the Linux provisioned host; on
# macOS the DMG app bundles (or $PRUSA29_BIN/$PRUSA30_BIN env overrides) win.
# App bundles need no LD_LIBRARY_PATH (self-contained Frameworks dir).
_PRUSA29_CANDIDATES = [
    os.path.join(REPO, "tools", "prusaslicer", "prusa-slicer"),
    os.path.join(REPO, "tools", "prusaslicer", "root", "usr", "bin", "prusa-slicer"),
    "/tmp/opencode/prusa/usr/bin/prusa-slicer",
    "/tmp/opencode/prusa/PrusaSlicer-2.9.7.app/Contents/MacOS/PrusaSlicer",
    "/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer",
    "/usr/local/bin/prusa-slicer",
    "/opt/homebrew/bin/prusa-slicer",
]
_PRUSA30_CANDIDATES = [
    os.path.join(REPO, "tools", "prusaslicer", "prusa-slicer-3x"),
    "/tmp/opencode/prusa/PrusaSlicer-3.0.0-alpha14.app/Contents/MacOS/PrusaSlicer",
    "/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer",
]


def _first_executable(candidates):
    for cand in candidates:
        if cand and os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    return None


def resolve_prusa_bin(slicer="prusa29"):
    """Return a usable PrusaSlicer binary for the engine, or None.

    $PRUSA29_BIN / $PRUSA30_BIN override; then engine-preferred candidates;
    then the other engine's candidates (a 3.x bundle slices the 2.9 INI
    profile and vice versa — CLI flags used here are stable across 2.x/3.x).
    On macOS the repo-local wrappers are aarch64 Linux binaries, so the
    .app bundles sort first there.
    """
    import sys as _sys

    env = os.environ.get("PRUSA30_BIN" if slicer == "prusa30" else "PRUSA29_BIN", "")
    if env and os.path.isfile(env) and os.access(env, os.X_OK):
        return env
    primary = _PRUSA30_CANDIDATES if slicer == "prusa30" else _PRUSA29_CANDIDATES
    fallback = _PRUSA29_CANDIDATES if slicer == "prusa30" else _PRUSA30_CANDIDATES
    # Engine preference first, host suitability second: on macOS the
    # repo-local wrappers are aarch64 Linux binaries, so .app bundles sort
    # ahead of wrappers within the same preference tier.
    ordered = sorted(enumerate(primary + fallback),
                     key=lambda t: (0 if t[0] < len(primary) else 1,
                                    0 if ".app/Contents/MacOS/" in (t[1] or "") and _sys.platform == "darwin" else 1,
                                    t[1] or ""))
    seen = set()
    for _, cand in ordered:
        if cand in seen:
            continue
        seen.add(cand)
        if cand and os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    return None


def _prusa_env_for(bin_path):
    """LD_LIBRARY_PATH only for raw deb-tree binaries (bundled libs beside
    them); wrappers and macOS .app bundles set up their own environment."""
    if bin_path.startswith("/tmp/opencode/prusa/usr/bin"):
        return {
            "LD_LIBRARY_PATH": "/tmp/opencode/prusa/usr/lib/aarch64-linux-gnu:"
            "/tmp/opencode/prusa/usr/lib/aarch64-linux-gnu/PrusaSlicer"
        }
    tree = bin_path[: -len("/usr/bin/prusa-slicer")] if bin_path.endswith("/usr/bin/prusa-slicer") else None
    if tree and tree not in (os.path.join(REPO, "tools", "prusaslicer", "root"), "/tmp/opencode/prusa"):
        return {
            "LD_LIBRARY_PATH": tree + "/usr/lib/aarch64-linux-gnu:"
            + tree + "/usr/lib/aarch64-linux-gnu/PrusaSlicer"
        }
    return None

_print_lock = threading.Lock()
_jobs = {}
_jobs_lock = threading.Lock()
# SECURITY (WEB-01): bound concurrent slice jobs and reap stale ones so the
# job dict / tmpdirs / subprocesses cannot grow without limit.
JOB_SEMAPHORE = threading.BoundedSemaphore(2)
JOB_TTL_S = 2 * 900 + 120  # created + 2x slice timeout + slack


def _reap_stale_jobs():
    now = time.time()
    with _jobs_lock:
        stale = [
            jid for jid, j in _jobs.items()
            if (j["status"] != "running" and now - j["created"] > 60)
            or (now - j["created"] > JOB_TTL_S)
        ]
    for jid in stale:
        with _jobs_lock:
            job = _jobs.pop(jid, None)
        if job:
            proc = job.get("proc")
            if proc is not None and proc.poll() is None:
                try:
                    proc.kill()
                    proc.wait(timeout=2)
                except Exception:
                    pass
            shutil.rmtree(job["tmpdir"], ignore_errors=True)
            JOB_SEMAPHORE.release()  # free the slot of the reaped job


def cancel_job(job_id):
    """Cancel and reap an in-flight or unfetched slice job, freeing its slot."""
    if not job_id:
        return False
    with _jobs_lock:
        job = _jobs.pop(job_id, None)
    if not job:
        return False
    proc = job.get("proc")
    if proc is not None and proc.poll() is None:
        try:
            proc.kill()
            proc.wait(timeout=2)
        except Exception:
            pass
    shutil.rmtree(job["tmpdir"], ignore_errors=True)
    JOB_SEMAPHORE.release()
    log("job %s cancelled by client" % job_id)
    return True


_DEFAULT_STL_INFO_CACHE = None


def default_stl_info():
    """Cached z-bounds/est_layers of the default STL (WEB-05: computed once)."""
    global _DEFAULT_STL_INFO_CACHE
    if _DEFAULT_STL_INFO_CACHE is None and os.path.isfile(DEFAULT_STL):
        data = open(DEFAULT_STL, "rb").read()
        zb = stl_z_bounds(data)
        _DEFAULT_STL_INFO_CACHE = {
            "size_bytes": len(data),
            "z_min_mm": zb[0] if zb else None, "z_max_mm": zb[1] if zb else None,
            "height_mm": (zb[1] - zb[0]) if zb else None,
            "est_layers": est_layers(*zb) if zb else None,
        }
    return _DEFAULT_STL_INFO_CACHE


def log(msg):
    with _print_lock:
        print("[serve] " + msg, flush=True)


def append_client_log(entry):
    """Append one JSON line to the client error/telemetry log (rotated)."""
    try:
        os.makedirs(LOG_DIR, exist_ok=True)
        if os.path.isfile(CLIENT_LOG) and os.path.getsize(CLIENT_LOG) > LOG_MAX_BYTES:
            os.replace(CLIENT_LOG, CLIENT_LOG + ".1")
        with open(CLIENT_LOG, "a", encoding="utf-8") as fh:
            fh.write(json.dumps(entry, default=str)[:4000] + "\n")
    except OSError:
        pass


def read_client_log(tail):
    try:
        with open(CLIENT_LOG, encoding="utf-8") as fh:
            lines = fh.read().splitlines()
        return [json.loads(l) for l in lines[-tail:] if l.strip()]
    except (OSError, json.JSONDecodeError):
        return []


_spool_counter = 0


def spool_error_file(entry):
    """Mirror one client entry to its own file; cap the directory.

    Returns the filename (the user-facing reference) or None. The entry
    gains a "ref" field, so client.log and GET /api/logs carry the same
    reference. Only err-*.json files are ever pruned, newest 20 win."""
    global _spool_counter
    try:
        os.makedirs(ERROR_SPOOL_DIR, exist_ok=True)
        _spool_counter += 1
        name = "err-%s-p%d-%04d.json" % (
            time.strftime("%Y%m%d-%H%M%S", time.gmtime()),
            os.getpid(), _spool_counter % 10000)
        entry["ref"] = name
        with open(os.path.join(ERROR_SPOOL_DIR, name), "w", encoding="utf-8") as fh:
            fh.write(json.dumps(entry, default=str)[:32768] + "\n")
        names = sorted(fn for fn in os.listdir(ERROR_SPOOL_DIR)
                       if fn.startswith("err-") and fn.endswith(".json"))
        for old in names[:-ERROR_SPOOL_KEEP]:
            try:
                os.remove(os.path.join(ERROR_SPOOL_DIR, old))
            except OSError:
                pass
        return name
    except OSError:
        return None


def sanitize_name(name):
    if not name or "/" in name or "\\" in name:
        return None
    name = re.sub(r'[\s()]+', '_', os.path.basename(name or 'upload.stl'))
    if not NAME_RE.match(name) or not name.lower().endswith(".stl"):
        return None
    return name


def stl_z_bounds(data):
    """(z_min, z_max) of an STL (binary or ASCII). None if unparseable."""
    if len(data) >= 84:
        head = data[:80].lstrip()[:5].lower()
        is_ascii = head == b"solid" and b"facet" in data[:512].lower()
        if not is_ascii:
            try:
                (n,) = struct.unpack_from("<I", data, 80)
                if 84 + n * 50 == len(data) or 84 + n * 50 <= len(data):
                    zmin, zmax = math.inf, -math.inf
                    off = 84
                    for _ in range(n):
                        for k in (20, 32, 44):  # z of v1, v2, v3
                            (z,) = struct.unpack_from("<f", data, off + k)
                            if z < zmin:
                                zmin = z
                            if z > zmax:
                                zmax = z
                        off += 50
                    if n > 0 and zmin <= zmax:
                        return zmin, zmax
            except struct.error:
                pass
        else:
            try:
                txt = data[:64 * 1024 * 1024].decode("ascii", "replace")
                zs = [float(m.group(3)) for m in re.finditer(r"vertex\s+(\S+)\s+(\S+)\s+(\S+)", txt)]
                if zs:
                    return min(zs), max(zs)
            except Exception:
                pass
    return None


def est_layers(zmin, zmax, h=LAYER_HEIGHT_MM):
    """Exact pre-slice layer count — mirrors vectra-cli/src/lib.rs:1169."""
    return max(1, math.ceil(max(zmax - zmin, h) / h))


# Cap on welded vertices / edges held in RAM by stl_mesh_stats: past this the
# mesh is sampled and the counts are flagged approximate instead of exact.
_MESH_STAT_VERT_CAP = 1 << 20


def stl_mesh_stats(data):
    """Mesh metrics for an STL buffer: tris, unique verts, unique edges.

    Binary STL facets are 50 bytes (normal 12 + 3x vertex 12 + attr 2); vertices
    are welded by raw float32 bytes so no float parsing is needed. Faces (F)
    are exact; verts (V) and edges (E) are exact unless the cap trips, in
    which case `approx` is True. `watertight` is True when every edge is
    shared by exactly 2 facets (closed manifold, V - E + F == 2); None when
    it could not be determined (capped or unparseable). ASCII STL counts
    `facet` blocks for F and welds on the vertex text lines.
    """
    if not data or len(data) < 84:
        return None
    head = data[:80].lstrip()[:5].lower()
    is_ascii = head == b"solid" and b"facet" in data[:512].lower()
    if not is_ascii:
        try:
            (n,) = struct.unpack_from("<I", data, 80)
        except struct.error:
            return None
        if n <= 0 or 84 + n * 50 > len(data):
            return None
        mv = memoryview(data)
        v2i = {}
        edge_counts = {}
        approx = False
        base = 84
        for i in range(n):
            off = base + i * 50 + 12  # skip normal
            try:
                a = bytes(mv[off:off + 12])
                b = bytes(mv[off + 12:off + 24])
                c = bytes(mv[off + 24:off + 36])
            except ValueError:
                return None
            idx = []
            for v in (a, b, c):
                j = v2i.get(v)
                if j is None:
                    if len(v2i) >= _MESH_STAT_VERT_CAP:
                        approx = True
                        break
                    j = len(v2i)
                    v2i[v] = j
                idx.append(j)
            if approx:
                break
            for u, v in ((idx[0], idx[1]), (idx[1], idx[2]), (idx[2], idx[0])):
                key = (u << 32) | v if u < v else (v << 32) | u
                edge_counts[key] = edge_counts.get(key, 0) + 1
                if len(edge_counts) >= _MESH_STAT_VERT_CAP * 3:
                    approx = True
                    break
            if approx:
                break
        verts, edges = len(v2i), len(edge_counts)
        watertight = None
        if not approx:
            boundary = sum(1 for c in edge_counts.values() if c != 2)
            watertight = boundary == 0
        return {"format": "binary", "tris": n, "verts": verts,
                "edges": edges, "watertight": watertight, "approx": approx}
    try:
        txt = data.decode("ascii")
    except (UnicodeDecodeError, ValueError):
        return None
    tris = txt.count("facet normal")
    if tris <= 0:
        return None
    verts_set = set()
    approx = False
    for m in re.finditer(r"vertex\s+(\S+)\s+(\S+)\s+(\S+)", txt):
        verts_set.add((m.group(1), m.group(2), m.group(3)))
        if len(verts_set) >= _MESH_STAT_VERT_CAP:
            approx = True
            break
    # ASCII edge walk would need facet grouping; report the closed-mesh
    # Euler edge count as an estimate instead of a second full parse.
    verts = len(verts_set)
    return {"format": "ascii", "tris": tris, "verts": verts,
            "edges": verts + tris - 2 if not approx else None,
            "watertight": None, "approx": approx}


def _vpb1_layer_event(ev):
    """Require VPB1 for every layer, including empty layers; never translate legacy events."""
    if ev.get("event") == "layer" and (
            ev.get("packet_encoding") != "vir-plane-v1"
            or not isinstance(ev.get("packets_b64"), str)
            or "packets" in ev):
        raise ValueError("layer streams require vir-plane-v1 packets_b64 only")
    return ev


GYROID_MODES = ("standard", "aspect14", "bulge1x", "bulge")
SLICE_LRU_MAX_ENTRIES = 16
SLICE_LRU_MAX_BYTES = 128 * 1024 * 1024  # 128 MiB RAM cap


class SliceLruCache:
    """Thread-safe bounded LRU cache for sliced .vir payloads, keyed by
    (build_version_fingerprint, stl_md5, slicer, intent)."""

    def __init__(self, max_entries=SLICE_LRU_MAX_ENTRIES, max_bytes=SLICE_LRU_MAX_BYTES):
        self._max_entries = max(1, int(max_entries))
        self._max_bytes = max(1, int(max_bytes))
        self._entries = OrderedDict()
        self._total_bytes = 0
        self._lock = threading.Lock()
        self.hits = 0
        self.misses = 0

    def get(self, key):
        with self._lock:
            val = self._entries.get(key)
            if val is None:
                self.misses += 1
                return None
            self._entries.move_to_end(key)
            self.hits += 1
            return val

    def put(self, key, payload):
        if isinstance(payload, dict) and isinstance(payload.get("raw"), (bytes, bytearray)):
            entry = payload
            size = len(entry["raw"]) + (len(entry["gz"]) if entry.get("gz") else 0)
        elif isinstance(payload, (bytes, bytearray)):
            data = bytes(payload)
            entry = {"raw": data, "gz": None}
            size = len(data)
        else:
            return
        if size == 0 or size > self._max_bytes:
            return
        with self._lock:
            old = self._entries.pop(key, None)
            if old is not None:
                self._total_bytes -= self._entry_size(old)
            self._entries[key] = entry
            self._total_bytes += size
            while (
                len(self._entries) > self._max_entries
                or self._total_bytes > self._max_bytes
            ):
                _, evicted = self._entries.popitem(last=False)
                self._total_bytes -= self._entry_size(evicted)

    @staticmethod
    def _entry_size(entry):
        if isinstance(entry, dict):
            return len(entry.get("raw") or b"") + len(entry.get("gz") or b"")
        return len(entry)

    def get_bytes(self, key):
        entry = self.get(key)
        if entry is None:
            return None
        return entry["raw"] if isinstance(entry, dict) else entry

    def clear(self):
        with self._lock:
            self._entries.clear()
            self._total_bytes = 0

    def stats(self):
        with self._lock:
            return {
                "entries": len(self._entries),
                "bytes": self._total_bytes,
                "max_entries": self._max_entries,
                "max_bytes": self._max_bytes,
                "hits": self.hits,
                "misses": self.misses,
            }


SLICE_LRU = SliceLruCache()


def cli_build_fingerprint(cli_path=None):
    """Build-version key combining server git BUILD_VERSION + live CLI binary
    size/mtime_ns + optional .stamp file, so any rebuild or checkout automatically
    invalidates cached .vir entries without needing a server restart."""
    path = cli_path or CLI
    bv = BUILD_VERSION.get("hash", "unknown") if isinstance(BUILD_VERSION, dict) else "unknown"
    dirty = "dirty" if (isinstance(BUILD_VERSION, dict) and BUILD_VERSION.get("dirty")) else "clean"
    try:
        st = os.stat(path)
        bin_sig = "%d:%d" % (st.st_size, st.st_mtime_ns)
    except OSError:
        bin_sig = "missing"
    stamp_path = path + ".stamp"
    stamp_sig = ""
    try:
        with open(stamp_path, "r", encoding="utf-8") as sf:
            stamp_sig = sf.readline().strip()
    except OSError:
        pass
    return "%s:%s:%s:%s" % (bv, dirty, bin_sig, stamp_sig)


_STL_MD5_CACHE = OrderedDict()
_STL_MESH_CACHE = OrderedDict()
_STL_META_LOCK = threading.Lock()
_STL_META_MAX = 32


def _stat_sig(path):
    st = os.stat(path)
    return (os.path.abspath(path), st.st_size, st.st_mtime_ns)


def file_md5(path):
    sig = None
    try:
        sig = _stat_sig(path)
        with _STL_META_LOCK:
            hit = _STL_MD5_CACHE.get(sig)
            if hit is not None:
                _STL_MD5_CACHE.move_to_end(sig)
                return hit
    except OSError:
        pass
    h = hashlib.md5()
    with open(path, "rb") as fh:
        while True:
            chunk = fh.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    digest = h.hexdigest()
    if sig is not None:
        with _STL_META_LOCK:
            _STL_MD5_CACHE[sig] = digest
            while len(_STL_MD5_CACHE) > _STL_META_MAX:
                _STL_MD5_CACHE.popitem(last=False)
    return digest


def cached_stl_mesh_stats(path):
    """Cached stl_mesh_stats keyed by (abspath, size, mtime_ns) so repeat
    slices of fixture STLs skip the ~2.1s pure-Python 225k-tri mesh scan."""
    sig = None
    try:
        sig = _stat_sig(path)
        with _STL_META_LOCK:
            hit = _STL_MESH_CACHE.get(sig)
            if hit is not None:
                _STL_MESH_CACHE.move_to_end(sig)
                return hit
    except OSError:
        return None
    try:
        with open(path, "rb") as fh:
            stats = stl_mesh_stats(fh.read())
    except OSError:
        return None
    if sig is not None and stats is not None:
        with _STL_META_LOCK:
            _STL_MESH_CACHE[sig] = stats
            while len(_STL_MESH_CACHE) > _STL_META_MAX:
                _STL_MESH_CACHE.popitem(last=False)
    return stats


def slice_cache_key(stl_path, slicer, intent, cli_path=None):
    return (cli_build_fingerprint(cli_path), file_md5(stl_path), slicer, intent)


def intent_for_gyroid_mode(gyroid_mode):
    m = (gyroid_mode or "standard").strip().lower()
    if m not in GYROID_MODES or m == "standard":
        return INTENT
    return "%s, gyroid:%s" % (INTENT, m)


def run_slice(stl_path, vir_path, stream=False, gyroid_mode="standard"):
    intent = intent_for_gyroid_mode(gyroid_mode)
    cache_key = None
    if not stream:
        try:
            cache_key = slice_cache_key(stl_path, "tessera", intent)
            cached = SLICE_LRU.get_bytes(cache_key)
            if cached is not None:
                with open(vir_path, "wb") as out_fh:
                    out_fh.write(cached)
                return subprocess.CompletedProcess(
                    [CLI, "slice", stl_path, vir_path, intent], 0, "", ""
                )
        except OSError:
            cache_key = None
    cmd = [CLI, "slice", stl_path, vir_path, intent] + (["--stream"] if stream else [])
    res = subprocess.run(cmd, cwd=REPO, capture_output=True, text=True,
                         timeout=SLICE_TIMEOUT_S)
    if res.returncode == 0 and cache_key is not None and os.path.isfile(vir_path):
        try:
            with open(vir_path, "rb") as fh:
                SLICE_LRU.put(cache_key, fh.read())
        except OSError:
            pass
    return res


def cli_unavailable_error():
    return ("vectra-cli unavailable: %s is missing; build it with "
            "cargo build --release -p vectra-cli" % os.path.relpath(CLI, REPO))


def run_slice_prusa(stl_path, out_gcode_path, slicer="prusa29"):
    prusa_bin = resolve_prusa_bin(slicer)
    if prusa_bin is None:
        raise FileNotFoundError(
            "no usable PrusaSlicer binary for %s (set $%s_BIN)" % (slicer, slicer.upper()))
    if slicer == "prusa30":
        cmd = [prusa_bin, "--export-gcode", "--load", PRUSA30_JSON, "-o", out_gcode_path, stl_path]
    else:
        cmd = [prusa_bin, "--export-gcode", "--load", PRUSA29_INI, "-o", out_gcode_path, stl_path]
    env = _prusa_env_for(prusa_bin)
    return subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, timeout=SLICE_TIMEOUT_S,
                          env={**os.environ, **env} if env else None)


def run_benchmark_suite(stl_path, model_id=None):
    """Run all 3 slicer engines on stl_path, measuring exact wall-clock time and output size."""
    tmpdir = tempfile.mkdtemp(prefix="bench-", dir=os.path.join(REPO, "target", "tmp")
                              if os.path.isdir(os.path.join(REPO, "target")) else None)
    results = []
    try:
        # 1. Tessera Slicer (Native VIR)
        tmp_vir = os.path.join(tmpdir, "out_tessera.vir")
        t0 = time.perf_counter()
        r_vir = run_slice(stl_path, tmp_vir)
        t_vir = time.perf_counter() - t0
        vir_ok = (r_vir.returncode == 0) and os.path.isfile(tmp_vir)
        vir_sz = os.path.getsize(tmp_vir) if vir_ok else 0

        # 2. PrusaSlicer 2.9 (G-code baseline)
        tmp_p29 = os.path.join(tmpdir, "out_prusa29.gcode")
        t0 = time.perf_counter()
        try:
            r_p29 = run_slice_prusa(stl_path, tmp_p29, slicer="prusa29")
            t_p29 = time.perf_counter() - t0
            p29_ok = (r_p29.returncode == 0) and os.path.isfile(tmp_p29)
            p29_err = None if p29_ok else ("prusa-slicer 2.9 exited %d" % r_p29.returncode)
        except (FileNotFoundError, subprocess.TimeoutExpired) as e:
            t_p29 = time.perf_counter() - t0
            p29_ok, r_p29, p29_err = False, None, "prusa-slicer 2.9 unavailable: %s" % e
        p29_sz = os.path.getsize(tmp_p29) if p29_ok else 0

        # 3. PrusaSlicer 3.0 (G-code)
        tmp_p30 = os.path.join(tmpdir, "out_prusa30.gcode")
        t0 = time.perf_counter()
        try:
            r_p30 = run_slice_prusa(stl_path, tmp_p30, slicer="prusa30")
            t_p30 = time.perf_counter() - t0
            p30_ok = (r_p30.returncode == 0) and os.path.isfile(tmp_p30)
            p30_err = None if p30_ok else ("prusa-slicer-3x exited %d" % r_p30.returncode)
        except (FileNotFoundError, subprocess.TimeoutExpired) as e:
            t_p30 = time.perf_counter() - t0
            p30_ok, r_p30, p30_err = False, None, "prusa-slicer-3x unavailable: %s" % e
        p30_sz = os.path.getsize(tmp_p30) if p30_ok else 0

        # Baseline time for speedup calculation: Prusa 2.9 (or Tessera if Prusa failed)
        base_time = t_p29 if (p29_ok and t_p29 > 0) else (t_vir if t_vir > 0 else 1.0)

        results.append({
            "slicer": "tessera",
            "name": SLICER_ENGINES["tessera"]["name"],
            "format": "vir",
            "time_s": round(t_vir, 3) if vir_ok else None,
            "size_bytes": vir_sz,
            "speedup": round(base_time / t_vir, 2) if (vir_ok and t_vir > 0) else None,
            "status": "ok" if vir_ok else "error",
            "error": None if vir_ok else ("vectra-cli exited %d: %s" % (r_vir.returncode, (r_vir.stderr or "")[-500:]))
        })

        results.append({
            "slicer": "prusa29",
            "name": SLICER_ENGINES["prusa29"]["name"],
            "format": "gcode",
            "time_s": round(t_p29, 3) if p29_ok else None,
            "size_bytes": p29_sz,
            "speedup": round(base_time / t_p29, 2) if (p29_ok and t_p29 > 0) else None,
            "status": "ok" if p29_ok else "error",
            "error": p29_err
        })

        results.append({
            "slicer": "prusa30",
            "name": SLICER_ENGINES["prusa30"]["name"],
            "format": "gcode",
            "time_s": round(t_p30, 3) if p30_ok else None,
            "size_bytes": p30_sz,
            "speedup": round(base_time / t_p30, 2) if (p30_ok and t_p30 > 0) else None,
            "status": "ok" if p30_ok else "error",
            "error": p30_err
        })

    finally:
        shutil.rmtree(tmpdir, ignore_errors=True)

    model_meta = BENCHMARK_MODELS.get(model_id, {}) if model_id else {}
    return {
        "model_id": model_id,
        "model_name": model_meta.get("name", os.path.basename(stl_path)),
        "model_file": os.path.basename(stl_path),
        "model_size_bytes": os.path.getsize(stl_path) if os.path.isfile(stl_path) else 0,
        "results": results,
    }


def _run_job(job):
    """Background thread: run slicer (vectra-cli, prusa29, or prusa30), collect events."""
    slicer = job.get("slicer", "tessera")
    try:
        if slicer == "tessera":
            intent = job.get("intent", INTENT)
            cache_key = None
            try:
                cache_key = slice_cache_key(job["stl_path"], slicer, intent)
                cached_entry = SLICE_LRU.get(cache_key)
                if cached_entry is not None:
                    raw_bytes = cached_entry["raw"] if isinstance(cached_entry, dict) else cached_entry
                    with _jobs_lock:
                        job["cached_entry"] = cached_entry if isinstance(cached_entry, dict) else {"raw": raw_bytes, "gz": None}
                        job["status"] = "done"
                        job["events"].append({
                            "event": "complete",
                            "name": job["out_name"],
                            "format": "vir",
                            "mesh": job.get("mesh"),
                            "vir_bytes": len(raw_bytes),
                            "cached": True,
                        })
                    log("job %s cache HIT (%d bytes, %s)" % (job["id"], len(raw_bytes), intent))
                    return
            except OSError:
                cache_key = None

            # SECURITY (WEB-02): stderr goes to a temp file, not a pipe — a full
            # 64 KiB stderr pipe would deadlock `for line in proc.stdout` forever.
            err_fh = tempfile.TemporaryFile(mode="w+")
            proc = subprocess.Popen(
                [CLI, "slice", job["stl_path"], job["vir_path"], intent, "--stream"],
                cwd=REPO, stdout=subprocess.PIPE, stderr=err_fh, text=True,
            )
            job["proc"] = proc
            for line in proc.stdout:
                line = line.strip()
                if not line:
                    continue
                try:
                    ev = json.loads(line)
                except json.JSONDecodeError:
                    ev = {"event": "log", "line": line[:500]}
                ev = _vpb1_layer_event(ev)
                with _jobs_lock:
                    job["events"].append(ev)
            try:
                rc = proc.wait(timeout=SLICE_TIMEOUT_S)
            except subprocess.TimeoutExpired:
                proc.kill()  # never leave an orphaned slicer burning CPU
                proc.wait()
                raise
            err_fh.seek(0)
            err_tail = (err_fh.read() or "")[-1500:]
            err_fh.close()
            if rc == 0 and os.path.isfile(job["vir_path"]):
                cached_entry = None
                if cache_key is not None:
                    try:
                        with open(job["vir_path"], "rb") as fh:
                            raw = fh.read()
                        cached_entry = {"raw": raw, "gz": None}
                        SLICE_LRU.put(cache_key, cached_entry)
                    except OSError:
                        pass
                with _jobs_lock:
                    if cached_entry is not None:
                        job["cached_entry"] = cached_entry
                    job["status"] = "done"
                    job["events"].append({"event": "complete", "name": job["out_name"],
                                          "format": "vir", "mesh": job.get("mesh"),
                                          "vir_bytes": os.path.getsize(job["vir_path"]),
                                          "cached": False})
            else:
                with _jobs_lock:
                    job["status"] = "error"
                    job["error"] = "vectra-cli exited %d: %s" % (rc, err_tail)
                    job["events"].append({"event": "error", "error": job["error"]})
        elif slicer == "prusa29":
            prusa_bin = resolve_prusa_bin("prusa29")
            if prusa_bin is None:
                with _jobs_lock:
                    job["status"] = "error"
                    job["error"] = "no usable PrusaSlicer binary for prusa29 (set $PRUSA29_BIN)"
                    job["events"].append({"event": "error", "error": job["error"]})
                return
            prusa_env = _prusa_env_for(prusa_bin)
            cmd = [prusa_bin, "--export-gcode", "--load", PRUSA29_INI, "-o", job["out_path"], job["stl_path"]]
            proc = subprocess.Popen(cmd, cwd=REPO, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                    env={**os.environ, **prusa_env} if prusa_env else None)
            job["proc"] = proc
            for line in proc.stdout:
                line = line.strip()
                if not line:
                    continue
                m = re.match(r"^(\d+)\s*=>\s*(.*)", line)
                if m:
                    ev = {"event": "progress", "pct": int(m.group(1)), "message": m.group(2)}
                else:
                    ev = {"event": "log", "line": line[:500]}
                with _jobs_lock:
                    job["events"].append(ev)
            try:
                rc = proc.wait(timeout=SLICE_TIMEOUT_S)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            with _jobs_lock:
                if rc == 0 and os.path.isfile(job["out_path"]):
                    job["status"] = "done"
                    job["events"].append({
                        "event": "complete",
                        "format": "gcode",
                        "name": job["out_name"],
                        "mesh": job.get("mesh"),
                        "gcode_bytes": os.path.getsize(job["out_path"]),
                    })
                else:
                    job["status"] = "error"
                    job["error"] = "prusa-slicer (2.9) exited %d" % rc
                    job["events"].append({"event": "error", "error": job["error"]})
        elif slicer == "prusa30":
            prusa_bin = resolve_prusa_bin("prusa30")
            if prusa_bin is None:
                with _jobs_lock:
                    job["status"] = "error"
                    job["error"] = "no usable PrusaSlicer binary for prusa30 (set $PRUSA30_BIN)"
                    job["events"].append({"event": "error", "error": job["error"]})
                return
            prusa_env = _prusa_env_for(prusa_bin)
            cmd = [prusa_bin, "--export-gcode", "--load", PRUSA30_JSON, "-o", job["out_path"], job["stl_path"]]
            proc = subprocess.Popen(cmd, cwd=REPO, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                    env={**os.environ, **prusa_env} if prusa_env else None)
            job["proc"] = proc
            for line in proc.stdout:
                line = line.strip()
                if not line:
                    continue
                m = re.match(r"^(\d+)\s*=>\s*(.*)", line)
                if m:
                    ev = {"event": "progress", "pct": int(m.group(1)), "message": m.group(2)}
                else:
                    ev = {"event": "log", "line": line[:500]}
                with _jobs_lock:
                    job["events"].append(ev)
            try:
                rc = proc.wait(timeout=SLICE_TIMEOUT_S)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            with _jobs_lock:
                if rc == 0 and os.path.isfile(job["out_path"]):
                    job["status"] = "done"
                    job["events"].append({
                        "event": "complete",
                        "format": "gcode",
                        "name": job["out_name"],
                        "mesh": job.get("mesh"),
                        "gcode_bytes": os.path.getsize(job["out_path"]),
                    })
                else:
                    job["status"] = "error"
                    job["error"] = "prusa-slicer-3x exited %d" % rc
                    job["events"].append({"event": "error", "error": job["error"]})
        else:
            with _jobs_lock:
                job["status"] = "error"
                job["error"] = "unknown slicer engine: %s" % slicer
                job["events"].append({"event": "error", "error": job["error"]})
    except subprocess.TimeoutExpired:
        with _jobs_lock:
            job["status"] = "error"
            job["error"] = "slice timed out after %ds" % SLICE_TIMEOUT_S
            job["events"].append({"event": "error", "error": job["error"]})
    except FileNotFoundError:
        with _jobs_lock:
            job["status"] = "error"
            job["error"] = cli_unavailable_error()
            job["events"].append({"event": "error", "error": job["error"]})
    except Exception as e:  # noqa: BLE001
        with _jobs_lock:
            job["status"] = "error"
            job["error"] = str(e)
            job["events"].append({"event": "error", "error": str(e)})


def start_job(stl_path, name, slicer="tessera", gyroid_mode="standard", copy_stl=True):
    tmpdir = tempfile.mkdtemp(prefix="slice-", dir=os.path.join(REPO, "target", "tmp")
                              if os.path.isdir(os.path.join(REPO, "target")) else None)
    base_name = name[:-4] if name.lower().endswith(".stl") else name
    format_type = "gcode" if slicer in ("prusa29", "prusa30") else "vir"
    ext = "." + format_type
    out_name = (base_name + "_" + slicer + ext) if slicer != "tessera" else (base_name + ext)
    out_path = os.path.join(tmpdir, out_name)
    # Read-only fixture STLs (copy_stl=False) are passed directly without copying
    # 11+ MB to tmpdir on every slice; uploaded STLs are copied into the job tmpdir
    # so the upload temp dir can be freed immediately.
    if copy_stl:
        job_stl = os.path.join(tmpdir, os.path.basename(name))
        if os.path.abspath(stl_path) != os.path.abspath(job_stl):
            shutil.copyfile(stl_path, job_stl)
    else:
        job_stl = stl_path
    job = {
        "id": uuid.uuid4().hex[:12],
        "name": name,
        "slicer": slicer,
        "intent": intent_for_gyroid_mode(gyroid_mode),
        "format": format_type,
        "out_name": out_name,
        "out_path": out_path,
        "vir_path": out_path if format_type == "vir" else None,
        "gcode_path": out_path if format_type == "gcode" else None,
        "status": "running",
        "events": [],
        "stl_path": job_stl,
        "tmpdir": tmpdir,
        "error": None,
        "created": time.time(),
    }
    if not copy_stl and os.path.abspath(job_stl) == os.path.abspath(DEFAULT_STL):
        dinfo = get_default_stl_info()
        job["mesh"] = dinfo.get("mesh") if dinfo else cached_stl_mesh_stats(job_stl)
    else:
        job["mesh"] = cached_stl_mesh_stats(job_stl)
    with _jobs_lock:
        _jobs[job["id"]] = job
    threading.Thread(target=_run_job, args=(job,), daemon=True).start()
    return job


_cached_default_stl_info = None

def get_default_stl_info():
    global _cached_default_stl_info
    if _cached_default_stl_info is not None:
        return _cached_default_stl_info
    if os.path.isfile(DEFAULT_STL):
        try:
            data = open(DEFAULT_STL, "rb").read()
            zb = stl_z_bounds(data)
            _cached_default_stl_info = {
                "size_bytes": len(data),
                "z_min_mm": zb[0] if zb else None, "z_max_mm": zb[1] if zb else None,
                "height_mm": (zb[1] - zb[0]) if zb else None,
                "est_layers": est_layers(*zb) if zb else None,
                "mesh": stl_mesh_stats(data),
            }
        except Exception:
            pass
    return _cached_default_stl_info


def _accepts_gzip(headers):
    """True only when gzip (or *) is explicitly accepted with a nonzero qvalue."""
    for item in headers.get("Accept-Encoding", "").split(","):
        parts = [part.strip() for part in item.split(";")]
        if parts[0].lower() not in ("gzip", "*"):
            continue
        quality = 1.0
        for param in parts[1:]:
            if param.lower().startswith("q="):
                try:
                    quality = float(param[2:])
                except ValueError:
                    quality = 0.0
        if quality > 0:
            return True
    return False


# Static `.vir` containers are byte-plane-transposed (great gzip substrate)
# but SimpleHTTPRequestHandler serves them raw: benchy 8.0MB -> 3.5MB,
# bunny 73MB -> 14MB at gzip -1. Text assets were equally raw: the vendored
# three.js alone is 659KB + 1.47MB per viewer load (166KB + 378KB gzipped,
# ~50ms once, cached). CLAIM-1152 serves gzip when the client accepts it so
# fetch transfer (usually the slowest leg on tailscale/cell) shrinks 2-5x.
# Browsers transparently decode before the stream reader, so the viewer's
# byte pump is unchanged; the compressed bytes are cached by (mtime, size)
# so only the first hit pays (~0.4s benchy, ~1s bunny at level 1).
# Carve-out: the live slice stream is NOT compressed on demand here —
# `_sse_progress` keeps its opt-in `?gzip=1` (sync-flushed per event; the
# default raw stream preserves live delivery) and one-shot slice results
# already gzip at level 1. Everything else (static bytes, JSON, shots
# HTML) compresses whenever the client accepts it.
_GZIP_CACHE = {}
_GZIP_CACHE_LOCK = threading.Lock()
_GZIP_STATIC_EXTS = (".vir", ".gcode", ".wasm")
# Text assets: viewer HTML/JS/CSS/JSON + vendored three.js. `.stl` is
# deliberately excluded: binary STL (the common case) barely compresses
# while large ASCII STLs would burn seconds on demand; slicing reads
# models from disk, never over this wire.
_GZIP_TEXT_EXTS = (".html", ".htm", ".js", ".mjs", ".css", ".json",
                   ".svg", ".txt", ".wgsl", ".xml", ".map")


def _gzipped_static_payload(fs_path):
    try:
        st = os.stat(fs_path)
    except OSError:
        return None
    if not os.path.isfile(fs_path):
        return None
    key = (fs_path, st.st_mtime_ns, st.st_size)
    with _GZIP_CACHE_LOCK:
        hit = _GZIP_CACHE.get(key)
    if hit is not None:
        return hit
    try:
        with open(fs_path, "rb") as fh:
            data = fh.read()
    except OSError:
        return None
    payload = gzip.compress(data, compresslevel=1, mtime=0)
    with _GZIP_CACHE_LOCK:
        _GZIP_CACHE[key] = payload
        # Bound memory: keep only the newest 8 payloads (bunny gz ~14MB).
        while len(_GZIP_CACHE) > 8:
            _GZIP_CACHE.pop(next(iter(_GZIP_CACHE)))
    return payload


# One-shot slice responses (blocking POST /api/slice, GET /api/slice/result)
# are each fetched exactly once — no cache amortizes the cost — so the level
# dominates latency: benchy 8.3MB took 4839ms at the gzip default (level 9)
# vs 602ms at level 1 for 3% more bytes (measured 2026-12-13, CLAIM-1150).
# mtime=0 keeps the bytes deterministic, so tests pin the exact payload.
def _gzip_result_payload(data):
    return gzip.compress(data, compresslevel=1, mtime=0)


def sanitize_shot(name):
    if not name or "/" in name or "\\" in name or name.startswith("."):
        return None
    if len(name) > 128 or not SHOT_NAME_RE.match(name):
        return None
    return name


# CLAIM-1023: human-readable capture line. Filenames carry a UTC stamp in
# one of two shapes, e.g. banding-before-2026-12-04T2357Z.png (compact) or
# viewer-snapshot-2026-12-05T02-34-44-028Z-page.png (dashed + millis).
# Parsed server-side so the line renders with JS disabled; files without a
# stamp fall back to the file mtime. Format: "Dec 4, 2026, 9:35 PM".
# CLAIM-1106: the stamp is UTC wall-clock (trailing Z) but the app is read
# where the frames are taken — displaying it verbatim turns evening
# captures into the next day. Interpret as a UTC epoch and render
# server-local wall-clock; same format string, correct day.
SHOT_STAMP_RES = (
    re.compile(r"(\d{4})-(\d{2})-(\d{2})T(\d{2})-(\d{2})-(\d{2})-\d+Z"),
    re.compile(r"(\d{4})-(\d{2})-(\d{2})T(\d{2})(\d{2})Z"),
)
_SHOT_MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul",
                "Aug", "Sep", "Oct", "Nov", "Dec")


def shot_stamp_label(fn, mtime=None):
    y = mo = d = hh = mm = None
    for rx in SHOT_STAMP_RES:
        m = rx.search(fn or "")
        if m:
            y, mo, d, hh, mm = (int(m.group(1)), int(m.group(2)),
                                int(m.group(3)), int(m.group(4)), int(m.group(5)))
            break
    if y is None:
        if mtime is None:
            return ""
        t = time.localtime(mtime)
        y, mo, d, hh, mm = t.tm_year, t.tm_mon, t.tm_mday, t.tm_hour, t.tm_min
    else:
        try:
            t = time.localtime(calendar.timegm((y, mo, d, hh, mm, 0, 0, 0, 0)))
        except (OverflowError, ValueError):
            return ""
        y, mo, d, hh, mm = t.tm_year, t.tm_mon, t.tm_mday, t.tm_hour, t.tm_min
    if not (1 <= mo <= 12 and 1 <= d <= 31 and hh < 24 and mm < 60):
        return ""
    ap = "AM" if hh < 12 else "PM"
    h12 = hh % 12 or 12  # 0 -> 12 AM, 12 -> 12 PM, 13 -> 1 PM
    return "%s %d, %d, %d:%02d %s" % (_SHOT_MONTHS[mo - 1], d, y, h12, mm, ap)


def image_dims(path):
    """Natural (w, h) of a PNG/JPEG via magic bytes + header parse, stdlib only."""
    try:
        with open(path, "rb") as fh:
            sig = fh.read(24)
        if len(sig) >= 24 and sig[:8] == b"\x89PNG\r\n\x1a\n":
            return struct.unpack(">II", sig[16:24])
        if len(sig) >= 2 and sig[:2] == b"\xff\xd8":
            with open(path, "rb") as fh:
                data = fh.read(SHOTS_MAX_UPLOAD + 16)
            i, n = 2, len(data)
            while i + 9 < n:
                if data[i] != 0xFF:
                    i += 1
                    continue
                m = data[i + 1]
                if m in (0xC0, 0xC1, 0xC2):
                    h, w = struct.unpack(">HH", data[i + 5:i + 9])
                    return w, h
                if m in (0xD8, 0xD9) or (0xD0 <= m <= 0xD7) or m == 0x01:
                    i += 2
                    continue
                ln = struct.unpack(">H", data[i + 2:i + 4])[0]
                if ln < 2:
                    break
                i += 2 + ln
    except OSError:
        pass
    return 0, 0


def read_shot_notes(img):
    try:
        with open(os.path.join(SHOTS_NOTES_DIR, img + ".json"), "r", encoding="utf-8") as fh:
            v = json.load(fh)
        return v if isinstance(v, list) else []
    except (OSError, ValueError):
        return []


def append_shot_note(img, note):
    os.makedirs(SHOTS_NOTES_DIR, exist_ok=True)
    notes = read_shot_notes(img)
    note["id"] = (max([n.get("id", 0) for n in notes]) + 1) if notes else 1
    note["ts"] = time.time()
    notes.append(note)
    tmp = os.path.join(SHOTS_NOTES_DIR, img + ".json.tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(notes, fh, indent=1)
    os.replace(tmp, os.path.join(SHOTS_NOTES_DIR, img + ".json"))
    return note


def delete_shot_note(img, nid):
    notes = [n for n in read_shot_notes(img) if n.get("id") != nid]
    os.makedirs(SHOTS_NOTES_DIR, exist_ok=True)
    tmp = os.path.join(SHOTS_NOTES_DIR, img + ".json.tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(notes, fh, indent=1)
    os.replace(tmp, os.path.join(SHOTS_NOTES_DIR, img + ".json"))
    return len(notes)


def update_shot_note(img, nid, text=None, geom=None):
    # CLAIM-1014/1015: edit a mark's text and/or geometry in place.
    # geom is natural-px: pin -> {x, y}, rect -> {x0, y0, x1, y1}
    # (already clamped/ordered by the caller). Returns (True, "") on
    # success, (False, reason) when the id is unknown or the geometry
    # does not match the mark kind. Atomic tmp+replace like the other
    # sidecar writers; the image bytes are never touched.
    notes = read_shot_notes(img)
    found = False
    for n in notes:
        if n.get("id") != nid:
            continue
        found = True
        if text is not None:
            n["text"] = text[:2000]
        if geom:
            if n.get("kind") == "pin" and set(geom) >= {"x", "y"}:
                n["x"], n["y"] = geom["x"], geom["y"]
            elif n.get("kind") == "rect" and set(geom) >= {"x0", "y0", "x1", "y1"}:
                n["x0"], n["y0"], n["x1"], n["y1"] = (geom["x0"], geom["y0"],
                                                            geom["x1"], geom["y1"])
            else:
                return False, "geometry does not match mark kind"
    if not found:
        return False, "unknown id"
    os.makedirs(SHOTS_NOTES_DIR, exist_ok=True)
    tmp = os.path.join(SHOTS_NOTES_DIR, img + ".json.tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(notes, fh, indent=1)
    os.replace(tmp, os.path.join(SHOTS_NOTES_DIR, img + ".json"))
    return True, ""


def read_shot_caption(img):
    try:
        with open(os.path.join(SHOTS_NOTES_DIR, img + ".caption.txt"), "r", encoding="utf-8") as fh:
            return fh.read()[:2000]
    except OSError:
        return ""


def write_shot_caption(img, text):
    os.makedirs(SHOTS_NOTES_DIR, exist_ok=True)
    tmp = os.path.join(SHOTS_NOTES_DIR, img + ".caption.txt.tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        fh.write((text or "")[:2000])
    os.replace(tmp, os.path.join(SHOTS_NOTES_DIR, img + ".caption.txt"))


def shots_list():
    out = []
    if not os.path.isdir(SHOTS_IMG_DIR):
        return out
    # Newest upload/capture first (by file mtime, tie-breaking by filename
    # descending); the gallery and the JSON API share this order.
    entries = []
    for fn in os.listdir(SHOTS_IMG_DIR):
        if not sanitize_shot(fn):
            continue
        p = os.path.join(SHOTS_IMG_DIR, fn)
        if not os.path.isfile(p):
            continue
        entries.append((os.path.getmtime(p), fn, p))
    entries.sort(key=lambda t: (t[0], t[1]), reverse=True)
    for _, fn, p in entries:
        w, h = image_dims(p)
        out.append({"img": fn, "bytes": os.path.getsize(p),
                    "w": w, "h": h, "notes": len(read_shot_notes(fn))})
    return out


def parse_multipart_file(body, ctype):
    """Minimal single-file multipart parser. Returns (filename, data) or (None, None)."""
    m = re.search(r"boundary=([^;]+)", ctype or "")
    if not m:
        return None, None
    boundary = ("--" + m.group(1).strip().strip('"')).encode("ascii", "replace")
    for part in body.split(boundary)[1:]:
        if part.startswith(b"--"):
            continue
        head, sep, payload = part.partition(b"\r\n\r\n")
        if not sep or b'name="shot"' not in head:
            continue
        fn = re.search(rb'filename="([^"]*)"', head)
        fname = fn.group(1).decode("utf-8", "replace") if fn else "upload.png"
        if payload.endswith(b"\r\n"):
            payload = payload[:-2]
        return os.path.basename(fname), payload
    return None, None


def parse_form_fields(body, ctype):
    # CLAIM-1037: browser fetch posts FormData as multipart/form-data while
    # plain HTML forms post urlencoded. parse_qs alone reads a multipart blob
    # as one garbage key, so every fetch mutation missed `img` and the page
    # "saved" into a 404 + location.reload(). Accept both encodings and
    # return {name: [values]} exactly like parse_qs, so call sites stay put.
    ct = (ctype or "").split(";")[0].strip().lower()
    if ct != "multipart/form-data":
        return parse_qs(body.decode("utf-8", "replace"))
    m = re.search(r"boundary=([^;]+)", ctype or "")
    if not m:
        return {}
    boundary = ("--" + m.group(1).strip().strip('"')).encode("ascii", "replace")
    out = {}
    for part in body.split(boundary)[1:]:
        if part.startswith(b"--"):
            continue
        head, sep, payload = part.partition(b"\r\n\r\n")
        if not sep:
            continue
        nm = re.search(rb'name="([^"]*)"', head)
        if not nm or b'filename="' in head:
            continue
        if payload.endswith(b"\r\n"):
            payload = payload[:-2]
        out.setdefault(nm.group(1).decode("utf-8", "replace"), []).append(
            payload.decode("utf-8", "replace"))
    return out


def shot_ext_for(data):
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return ".png"
    if data[:2] == b"\xff\xd8":
        return ".jpg"
    return None


# CLAIM-1080: the rect delete affordance is a crisp inline-SVG trashcan
# (currentColor stroke, no emoji blob at 8px, zero remote assets).
SHOTS_TRASH_SVG = ('<svg viewBox="0 0 16 16" width="9" height="9" aria-hidden="true">'
                   '<path d="M2.5 4h11M6.5 4V2.5h3V4M4 4l.8 9.2a1 1 0 0 0 1 .8h4.4'
                   'a1 1 0 0 0 1-.8L12 4M6.8 6.8v3.6M9.2 6.8v3.6" fill="none"'
                   ' stroke="currentColor" stroke-width="1.5" stroke-linecap="round"'
                   ' stroke-linejoin="round"/></svg>')


class Handler(SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def __init__(self, *a, **kw):
        super().__init__(*a, directory=REPO, **kw)

    def end_headers(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        # CLAIM-1101: the shots SPA navigates by fetch with X-SPA (and the
        # mark/delete/upload fetches send X-Requested-With, which the server
        # reads to answer JSON instead of 303); both ride a CORS preflight
        # that this allowlist must grant, or every navigation falls back to
        # a hard full-page load.
        self.send_header("Access-Control-Allow-Headers", "Content-Type, Accept-Encoding, Range, X-SPA, X-Requested-With, If-None-Match")
        # CLAIM-1045: frame PNGs are re-fetched per screen without this — over
        # tailscale that is ~1.4MB per gallery<->review hop. Cache them privately
        # for 60s (same-name overwrites surface within a minute). Static binary
        # & script assets (.vir/.wasm/.js/.css) use ETag + Cache-Control: no-cache
        # so reloads validate with 304 Not Modified (0 bytes) while never going
        # stale on rebuild. Everything dynamic (HTML/JSON/API) stays no-store.
        clean_path = self.path.split("?", 1)[0]
        if clean_path.startswith("/tools/shots/img/"):
            self.send_header("Cache-Control", "private, max-age=60")
        elif clean_path.endswith(_GZIP_STATIC_EXTS + _GZIP_TEXT_EXTS):
            self.send_header("Cache-Control", "no-cache")
        else:
            self.send_header("Cache-Control", "no-store, no-cache, must-revalidate, max-age=0")
        self.send_header("Accept-Ranges", "bytes")
        super().end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, fmt, *args):
        log("%s - %s" % (self.address_string(), fmt % args))

    # ------------------------------------------------------------- GET
    def _serve_static_maybe_gzip(self, upath):
        """Serve a static binary or text asset with gzip when accepted.

        Returns True when this request was fully answered (caller returns).
        Range requests fall through to the stock handler: ranges address
        the encoded bytes and the viewer never uses them. HEAD answers
        headers only.
        """
        if not upath.endswith(_GZIP_STATIC_EXTS + _GZIP_TEXT_EXTS):
            return False
        if self.headers.get("Range"):
            return False
        if not _accepts_gzip(self.headers):
            return False
        fs_path = self.translate_path(upath)
        if not fs_path.startswith(REPO + os.sep) and fs_path != REPO:
            return False
        try:
            st = os.stat(fs_path)
        except OSError:
            return False
        etag = '"%x-%x"' % (st.st_size, st.st_mtime_ns)
        inm = self.headers.get("If-None-Match", "")
        if etag in inm:
            self.send_response(304)
            self.send_header("ETag", etag)
            self.send_header("Vary", "Accept-Encoding")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return True
        payload = _gzipped_static_payload(fs_path)
        if payload is None:
            return False
        self.send_response(200)
        self.send_header("Content-Type", self.guess_type(fs_path))
        self.send_header("Content-Encoding", "gzip")
        self.send_header("Vary", "Accept-Encoding")
        self.send_header("ETag", etag)
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Last-Modified", self.date_time_string(st.st_mtime))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(payload)
        return True

    def do_GET(self):
        u = urlparse(self.path)
        q = parse_qs(u.query)
        if u.path in ("/", "/index.html"):
            self.send_response(302)
            self.send_header("Location", "/viewer/")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if u.path == "/api/version":
            return self._json(200, _live_version())
        if u.path == "/api/logs":
            try:
                tail = int(q.get("tail", ["200"])[0] or 200)
            except ValueError:
                tail = 200
            return self._json(200, {"log": os.path.relpath(CLIENT_LOG, REPO), "entries": read_client_log(tail)})
        if u.path == "/api/slice/models":
            models_list = []
            for mid, m in BENCHMARK_MODELS.items():
                p = os.path.join(BENCHMARK_MODELS_DIR, m["file"])
                sz = os.path.getsize(p) if os.path.isfile(p) else 0
                models_list.append({
                    "id": mid,
                    "name": m["name"],
                    "description": m["description"],
                    "file": m["file"],
                    "size_bytes": sz,
                })
            slicers_list = list(SLICER_ENGINES.values())
            return self._json(200, {
                "models": models_list,
                "slicers": slicers_list,
            })
        if u.path == "/api/slice/status":
            info = {"ok": os.path.isfile(CLI), "cli": os.path.relpath(CLI, REPO),
                    "cli_fingerprint": cli_build_fingerprint(),
                    "default_stl": os.path.relpath(DEFAULT_STL, REPO), "intent": INTENT,
                    "layer_height_mm": LAYER_HEIGHT_MM}
            stl_info = get_default_stl_info()
            if stl_info:
                info["default_stl_info"] = stl_info
            return self._json(200, info)
        if u.path == "/api/slice/progress":
            return self._sse_progress(q.get("job", [None])[0],
                                      gzip_requested=q.get("gzip", ["0"])[0] == "1")
        if u.path == "/api/slice/result":
            return self._result(q.get("job", [None])[0])
        if u.path == "/api/slice/benchmark":
            return self._handle_benchmark(q)
        if u.path.startswith("/api/slice"):
            return self._json(405, {"error": "unknown /api/slice GET; use /status, /progress?job=, /result?job=, /benchmark"})
        if u.path in ("/shots", "/shots/"):
            return self._shots_gallery()
        if u.path == "/shots/view":
            img = sanitize_shot(q.get("img", [None])[0])
            if img is None:
                return self._json(400, {"error": "bad ?img="})
            return self._shots_view(img, q.get("edit", [None])[0])
        if u.path == "/api/shots":
            return self._json(200, {"shots": shots_list()})
        if u.path == "/api/shots/notes":
            img = sanitize_shot(q.get("img", [None])[0])
            if img is None:
                return self._json(400, {"error": "bad ?img="})
            w, h = image_dims(os.path.join(SHOTS_IMG_DIR, img))
            return self._json(200, {"img": img, "w": w, "h": h,
                                    "notes": read_shot_notes(img)})
        if self._serve_static_maybe_gzip(u.path):
            return
        if self.command == "HEAD":
            return super().do_HEAD()
        return super().do_GET()

    def do_HEAD(self):
        self.do_GET()

    def _sse_progress(self, job_id, gzip_requested=False):
        with _jobs_lock:
            job = _jobs.get(job_id)
        if not job:
            return self._json(404, {"error": "unknown job"})
        gzip_stream = gzip_requested and _accepts_gzip(self.headers)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        if gzip_stream:
            self.send_header("Content-Encoding", "gzip")
            self.send_header("Vary", "Accept-Encoding")
        self.end_headers()
        compressor = zlib.compressobj(wbits=16 + zlib.MAX_WBITS) if gzip_stream else None

        def write_event(ev):
            payload = ("data: " + json.dumps(ev) + "\n\n").encode()
            if compressor:
                # A sync flush after every SSE event preserves live delivery through
                # gzip; buffering until process exit would turn progress into a blob.
                payload = compressor.compress(payload) + compressor.flush(zlib.Z_SYNC_FLUSH)
            self.wfile.write(payload)
            self.wfile.flush()

        sent = 0
        deadline = time.time() + SLICE_TIMEOUT_S + 60
        try:
            while time.time() < deadline:
                with _jobs_lock:
                    evs = job["events"][sent:]
                    terminal = job["status"] != "running"
                for ev in evs:
                    write_event(ev)
                    sent += 1
                if terminal:
                    break
                time.sleep(0.05)
            if not terminal:
                write_event({"event": "error", "error": "progress timeout"})
            if compressor:
                self.wfile.write(compressor.flush(zlib.Z_FINISH))
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def _result(self, job_id):
        with _jobs_lock:
            job = _jobs.get(job_id)
        if not job:
            return self._json(404, {"error": "unknown or already-fetched job"})
        if job["status"] == "running":
            return self._json(409, {"error": "still slicing", "job": job_id})
        with _jobs_lock:
            _jobs.pop(job_id, None)  # terminal job: consume it now
        try:
            if job["status"] == "error":
                return self._json(500, {"error": job["error"]})
            cached_entry = job.get("cached_entry")
            gzip_result = _accepts_gzip(self.headers)
            if cached_entry is not None:
                data = cached_entry["raw"]
                if gzip_result:
                    if cached_entry.get("gz") is None:
                        cached_entry["gz"] = _gzip_result_payload(data)
                    payload = cached_entry["gz"]
                else:
                    payload = data
            else:
                out_file = job["out_path"]
                data = open(out_file, "rb").read()
                payload = _gzip_result_payload(data) if gzip_result else data
            self.send_response(200)
            if job.get("format") == "gcode":
                self.send_header("Content-Type", "text/x-gcode; charset=utf-8")
                self.send_header("X-Slice-Format", "gcode")
            else:
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("X-Slice-Format", "vir")
            if gzip_result:
                self.send_header("Content-Encoding", "gzip")
                self.send_header("Vary", "Accept-Encoding")
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("X-Slice-Name", job["out_name"])
            self.send_header("X-Slice-Engine", job.get("slicer", "tessera"))
            self.end_headers()
            self.wfile.write(payload)
            log("job %s done: %s (%d bytes %s)" % (job_id, job["out_name"], len(data), job.get("format", "vir")))
        finally:
            shutil.rmtree(job["tmpdir"], ignore_errors=True)  # only reached on terminal jobs
            JOB_SEMAPHORE.release()  # WEB-01: free the concurrency slot

    def _handle_benchmark(self, q):
        model_id = q.get("model", ["calibration_cube"])[0]
        if "default" in q or model_id == "benchy":
            if not os.path.isfile(DEFAULT_STL):
                return self._json(404, {"error": "default STL missing"})
            stl_path = DEFAULT_STL
            model_id = "3d_benchy"
        elif model_id in BENCHMARK_MODELS:
            m = BENCHMARK_MODELS[model_id]
            stl_path = os.path.join(BENCHMARK_MODELS_DIR, m["file"])
            if not os.path.isfile(stl_path):
                return self._json(404, {"error": "benchmark STL missing: " + m["file"]})
        else:
            return self._json(400, {"error": "unknown benchmark model: %s" % model_id})

        try:
            log("starting 3-engine benchmark for model: %s (%s)" % (model_id, stl_path))
            res = run_benchmark_suite(stl_path, model_id)
            return self._json(200, res)
        except Exception as e:
            return self._json(500, {"error": "benchmark failed: " + str(e)})

    # ------------------------------------------------------------ POST
    def do_POST(self):
        u = urlparse(self.path)
        if u.path in ("/api/log", "/api/log-error"):
            length = int(self.headers.get("Content-Length") or 0)
            if length <= 0 or length > 64 * 1024:
                return self._json(400, {"error": "bad log body"})
            try:
                entry = json.loads(self.rfile.read(length))
            except json.JSONDecodeError:
                return self._json(400, {"error": "bad json"})
            entry.setdefault("ts", time.time())
            entry["ip"] = self.client_address[0]
            spool_error_file(entry)
            append_client_log(entry)
            self.send_response(204)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if u.path == "/shots/upload":
            return self._handle_shots_upload()
        if u.path == "/shots/annotate":
            return self._handle_shots_annotate()
        if u.path == "/shots/delete":
            return self._handle_shots_delete()
        if not u.path.startswith("/api/slice"):
            return self._json(404, {"error": "not found"})
        q = parse_qs(u.query)
        if u.path == "/api/slice/benchmark":
            return self._handle_benchmark(q)
        if u.path == "/api/slice/cancel":
            jid = q.get("job", [None])[0]
            return self._json(200, {"cancelled": cancel_job(jid)})
        streaming = u.path == "/api/slice/start"

        slicer = q.get("slicer", ["tessera"])[0]
        if slicer not in SLICER_ENGINES:
            slicer = "tessera"
        gyroid_mode = q.get("gyroid_mode", ["standard"])[0].strip().lower()
        if gyroid_mode not in GYROID_MODES:
            gyroid_mode = "standard"
        if slicer == "tessera" and not os.path.isfile(CLI):
            return self._json(503, {"error": cli_unavailable_error()})

        tmpdir = None
        try:
            if "model" in q:
                model_id = q.get("model", [""])[0]
                if model_id not in BENCHMARK_MODELS:
                    return self._json(400, {"error": "unknown benchmark model: %s" % model_id})
                m = BENCHMARK_MODELS[model_id]
                stl_path = os.path.join(BENCHMARK_MODELS_DIR, m["file"])
                if not os.path.isfile(stl_path):
                    return self._json(404, {"error": "model STL missing: " + m["file"]})
                name = m["file"]
            elif "default" in q:
                if not os.path.isfile(DEFAULT_STL):
                    return self._json(404, {"error": "default STL missing: " + os.path.relpath(DEFAULT_STL, REPO)})
                stl_path, name = DEFAULT_STL, "benchy.stl"  # out_name -> benchy.vir (matches blocking API)
            else:
                name = sanitize_name(q.get("name", [None])[0])
                if not name:
                    return self._json(400, {"error": "bad or missing ?name= (must be a .stl basename)"})
                try:
                    length = int(self.headers.get("Content-Length") or 0)
                except ValueError:
                    return self._json(400, {"error": "bad Content-Length"})
                if length <= 0:
                    return self._json(400, {"error": "empty body (send the STL bytes)"})
                if length > MAX_UPLOAD:
                    return self._json(413, {"error": "upload too large (>256 MiB)"})
                tmpdir = tempfile.mkdtemp(prefix="slice-", dir=os.path.join(REPO, "target", "tmp")
                                          if os.path.isdir(os.path.join(REPO, "target")) else None)
                stl_path = os.path.join(tmpdir, name)
                # SECURITY (WEB-04): stream the body to disk in chunks with a
                # hard cap — never buffer the whole upload in RAM.
                received = 0
                with open(stl_path, "wb") as fh:
                    while received < length:
                        chunk = self.rfile.read(min(1024 * 1024, length - received))
                        if not chunk:
                            break
                        received += len(chunk)
                        if received > MAX_UPLOAD:
                            return self._json(413, {"error": "upload too large (>256 MiB)"})
                        fh.write(chunk)
                if received != length:
                    return self._json(400, {"error": "truncated body"})

            base_name = name[:-4] if name.lower().endswith(".stl") else name
            format_type = "gcode" if slicer in ("prusa29", "prusa30") else "vir"
            ext = "." + format_type
            out_name = (base_name + "_" + slicer + ext) if slicer != "tessera" else (base_name + ext)

            if streaming:
                _reap_stale_jobs()
                if not JOB_SEMAPHORE.acquire(blocking=False):
                    return self._json(429, {"error": "too many concurrent slice jobs (max 2)"})
                try:
                    job = start_job(
                        stl_path, name, slicer=slicer, gyroid_mode=gyroid_mode,
                        copy_stl=(tmpdir is not None),
                    )
                except Exception:
                    JOB_SEMAPHORE.release()
                    raise
                if tmpdir is not None:
                    shutil.rmtree(tmpdir, ignore_errors=True)
                    tmpdir = None
                log("job %s started: %s (%s, %d bytes)" % (job["id"], name, slicer, os.path.getsize(stl_path)))
                return self._json(200, {"job": job["id"], "name": name, "out_name": out_name, "slicer": slicer, "format": format_type, "mesh": job.get("mesh")})

            if tmpdir is None:
                tmpdir = tempfile.mkdtemp(prefix="slice-", dir=os.path.join(REPO, "target", "tmp")
                                          if os.path.isdir(os.path.join(REPO, "target")) else None)
            out_path = os.path.join(tmpdir, out_name)
            log("slicing %s (%d bytes) with %s -> %s" % (name, os.path.getsize(stl_path), slicer, out_name))
            if slicer == "tessera":
                try:
                    res = run_slice(stl_path, out_path, gyroid_mode=gyroid_mode)
                except FileNotFoundError:
                    return self._json(503, {"error": cli_unavailable_error()})
                except subprocess.TimeoutExpired:
                    return self._json(504, {"error": "slice timed out after %ds" % SLICE_TIMEOUT_S})
                if res.returncode != 0 or not os.path.isfile(out_path):
                    tail = (res.stderr or res.stdout or "")[-1500:]
                    return self._json(500, {"error": "vectra-cli slice failed (exit %d): %s" % (res.returncode, tail)})
            else:
                try:
                    res = run_slice_prusa(stl_path, out_path, slicer=slicer)
                except subprocess.TimeoutExpired:
                    return self._json(504, {"error": "slice timed out after %ds" % SLICE_TIMEOUT_S})
                if res.returncode != 0 or not os.path.isfile(out_path):
                    tail = (res.stderr or res.stdout or "")[-1500:]
                    return self._json(500, {"error": "%s slice failed (exit %d): %s" % (slicer, res.returncode, tail)})

            data = open(out_path, "rb").read()
            gzip_result = _accepts_gzip(self.headers)
            payload = _gzip_result_payload(data) if gzip_result else data
            self.send_response(200)
            if format_type == "gcode":
                self.send_header("Content-Type", "text/x-gcode; charset=utf-8")
                self.send_header("X-Slice-Format", "gcode")
            else:
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("X-Slice-Format", "vir")
            if gzip_result:
                self.send_header("Content-Encoding", "gzip")
                self.send_header("Vary", "Accept-Encoding")
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("X-Slice-Name", out_name)
            self.send_header("X-Slice-Engine", slicer)
            self.end_headers()
            self.wfile.write(payload)
            log("sliced ok: %s (%d bytes %s)" % (out_name, len(data), format_type))
        finally:
            # WEB-03: tmpdir is None on early error returns — guard the cleanup.
            if not streaming and tmpdir is not None:
                shutil.rmtree(tmpdir, ignore_errors=True)

    # ---- Shots review (CLAIM-1008 marks; CLAIM-1023 SPA theme) ----
    # Single inline theme: dark cards, sticky toolbar, consistent spacing.
    # Older selectors (.thumb/.frame/.rect/.lbl/del-armed/touch-action)
    # are kept so earlier fences still match; each .handle grip is a 10px
    # box + 2px border = 14px span, so margin -7px centers it on its edge.
    # Coarse pointers override to an 18px box / -11px margin (touch target).
    SHOTS_CSS = ("body{font-family:system-ui,sans-serif;max-width:1040px;"
                 "margin:2em auto;padding:0 1em;color:#e8edf2;background:#0f141a}"
                 " a{color:#8ab4ff}"
                 " .shots-toolbar{position:sticky;top:0;z-index:50;display:flex;"
                 "gap:.8em;align-items:center;background:#161d26;"
                 "border:1px solid #2a3542;border-radius:10px;padding:.6em .9em;margin:0 0 1em}"
                 " .shots-toolbar .shots-title{font-weight:700}"
                 " .shots-toolbar input[type=search]{margin-left:auto;background:#0f141a;"
                 "color:#e8edf2;border:1px solid #2a3542;border-radius:6px;padding:.3em .6em}"
                 " .cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(230px,1fr));gap:14px}"
                 " .cols-ctl{display:inline-flex;align-items:center;gap:.5em;margin:.2em 0 .8em;font-size:14px}"
                 " .cols-ctl input[type=range]{width:140px;accent-color:#4da3ff}"
                 " .thumb{background:#161d26;border:1px solid #2a3542;border-radius:10px;"
                 "padding:10px;text-align:center}"
                 " .thumb img{max-width:100%;height:auto;border-radius:6px}"
                 " .shot-date{color:#9aa7b4;font-size:12px}"
                 " .frame{position:relative;line-height:0;background:#000;"
                 "border:1px solid #2a3542;border-radius:8px;overflow:hidden;max-width:100%}"
                 " .frame img{max-width:100%;height:auto}"
                  " #shot-frame{touch-action:none}"
                 " .rect{position:absolute;border:2px solid #f00;background:rgba(255,0,0,.08);"
                 "z-index:2;touch-action:none}"
                 " .rect[data-id]{cursor:move}"
                 " .handle{position:absolute;width:10px;height:10px;margin:-7px;background:#fff;"
                 "border:2px solid #f00;border-radius:50%;touch-action:none;z-index:6}"
                 " .handle[data-h=nw]{left:0;top:0;cursor:nwse-resize}"
                 " .handle[data-h=n]{left:50%;top:0;cursor:ns-resize}"
                 " .handle[data-h=ne]{left:100%;top:0;cursor:nesw-resize}"
                 " .handle[data-h=e]{left:100%;top:50%;cursor:ew-resize}"
                 " .handle[data-h=se]{left:100%;top:100%;cursor:nwse-resize}"
                 " .handle[data-h=s]{left:50%;top:100%;cursor:ns-resize}"
                 " .handle[data-h=sw]{left:0;top:100%;cursor:nesw-resize}"
                 " .handle[data-h=w]{left:0;top:50%;cursor:ew-resize}"
                 " .lbl{position:absolute;font-size:10px;line-height:1.4;background:rgba(255,0,0,.55);"
                 "color:#fff;padding:0 4px;border-radius:3px;white-space:nowrap;z-index:3}"
                 " form{margin:1em 0;line-height:1.6}"
                 " table{border-collapse:collapse;line-height:1.4}"
                 " td,th{border:1px solid #2a3542;padding:2px 8px;text-align:left}"
                  " #shot-frame.draw-armed img{touch-action:none;cursor:crosshair}"
                 " button.del-armed{background:#b3261e!important;color:#fff!important;"
                 "border-color:#7a1a14!important;font-weight:700}"
                 " @media(max-width:640px){body{margin:0 auto;padding:0 .6em}"
                 " .shots-toolbar{flex-wrap:wrap;gap:.5em;padding:.5em .6em}"
                 " .shots-toolbar input[type=search]{margin-left:0;flex:1 1 140px;"
                 "min-height:44px;font-size:16px}"
                 " .cards{grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:10px}"
                 " .thumb{padding:8px}"
                 " button{min-height:44px}"
                 " .frame{border-radius:6px}"
                 " form input[type=text],form input[type=number]{max-width:100%;font-size:16px}}"
                 " @media(pointer:coarse){.handle{width:18px;height:18px;margin:-11px}}")

    # CLAIM-1026 revamp: design tokens, transitions, responsive grids, inline
    # label editing. Appended after SHOTS_CSS so every earlier fence still
    # matches verbatim. Dependency-free inline CSS only, system-ui stack,
    # no remote URLs anywhere here.
    SHOTS_CSS2 = (":root{--shots-bg:#0f141a;--shots-card:#161d26;--shots-line:#2a3542;"
                  "--shots-ink:#e8edf2;--shots-muted:#9aa7b4;--shots-accent:#8ab4ff;"
                  "--shots-danger:#b3261e;--shots-radius:10px;--shots-gap:14px}"
                  " #shots-app.shots-swap-enter{animation:shots-swap .18s ease-out}"
                  " @keyframes shots-swap{from{opacity:0;transform:translateY(6px)}"
                  "to{opacity:1;transform:none}}"
                  " @media(prefers-reduced-motion:reduce){"
                  "#shots-app.shots-swap-enter{animation:none}"
                  " .shot-thumb{animation:none}}"
                  " .shots-toolbar{box-sizing:border-box;max-width:100%}"
                  " .shots-toolbar>*{min-width:0}"
                  " .shot-link{text-decoration:none}"
                  " .shot-thumb{display:block;aspect-ratio:4/3;overflow:hidden;border-radius:6px;"
                  "background:linear-gradient(100deg,#1c2530 40%,#232f3d 50%,#1c2530 60%);"
                  "background-size:200% 100%;animation:shots-skel 1.4s linear infinite}"
                  " @keyframes shots-skel{from{background-position:180% 0}to{background-position:-20% 0}}"
                  " .shot-thumb img{width:100%;height:100%;object-fit:cover;display:block}"
                  " .shot-meta{padding:.4em 0 .2em}"
                  " .shot-dims{color:#9aa7b4;font-size:12px}"
                  " .card-actions{display:flex;gap:.5em;align-items:center;justify-content:center;"
                  "flex-wrap:wrap;margin-top:.5em}"
                  " .card-actions button{min-height:44px}"
                  " .shots-empty{color:#9aa7b4;border:1px dashed #2a3542;border-radius:10px;"
                  "padding:1em;text-align:center}"
                  " .review-grid{display:grid;grid-template-columns:minmax(0,1fr) 340px;"
                  "gap:16px;align-items:start}"
                  " .review-frame{min-width:0}"
                  " .review-side{min-width:0}"
                  " .frame{box-sizing:border-box}"
                  " .frame img{display:block}"
                  " .table-wrap{overflow-x:auto;max-width:100%}"
                  " #cmt-text{width:100%;box-sizing:border-box;font-size:16px;min-height:44px}"
                  " .review-side input[type=text],.review-side input[type=number]{"
                  "font-size:16px;max-width:100%;box-sizing:border-box}"
                  " .review-side button,.review-side input[type=submit]{min-height:44px}"
                  " .lbl{touch-action:manipulation}"
                  " #shots-heading:focus{outline:none}"
                  " :focus-visible{outline:2px solid #8ab4ff;outline-offset:2px}"
                  " @media(max-width:720px){.review-grid{grid-template-columns:1fr}}"
                  " @media(max-width:700px){.cards{grid-template-columns:repeat(2,1fr)}}"
                  " @media(max-width:480px){.cards{grid-template-columns:1fr}}")

    # CLAIM-1032: button theme + multiline note box. Appended after
    # SHOTS_CSS2 so every earlier fence still matches verbatim.
    # Dependency-free inline CSS only, system-ui stack, no remote URLs.
    SHOTS_CSS3 = (" button,[type=submit],[type=button]{font:inherit;cursor:pointer;"
                  "border:1px solid #35465a;border-radius:999px;padding:.45em 1.1em;"
                  "background:linear-gradient(180deg,#2a3542,#202b38);color:#e8edf2}"
                  " button:hover,[type=submit]:hover,[type=button]:hover{filter:brightness(1.15)}"
                  " button:active,[type=submit]:active{transform:translateY(1px)}"
                  " button[data-copy]{border-color:#3b6fd4;color:#cfe0ff}"
                  " input[value=delete],button[data-del]{background:transparent;"
                  "border-color:#b3261e;color:#ff9d94}"
                  " button[data-del].del-armed{background:#b3261e!important;color:#fff!important}"
                  " #cmt-text{width:100%;box-sizing:border-box;min-height:88px;resize:vertical;"
                  "background:#0f141a;color:#e8edf2;border:1px solid #2a3542;border-radius:8px;"
                  "padding:.5em .7em;font:inherit;font-size:16px;line-height:1.5}"
                  " .mark-edit{display:flex;flex-wrap:wrap;gap:.4em;align-items:center}"
                  " .mark-edit input[name=text]{flex:1 1 160px;min-height:44px;background:#0f141a;"
                  "color:#e8edf2;border:1px solid #2a3542;border-radius:6px;padding:.3em .6em}"
                  " .mark-x{position:absolute;z-index:5;margin:0;line-height:1}"
                  " .mark-x button{width:30px;height:30px;min-height:0;min-width:0;padding:0;"
                  "border-radius:50%;font-size:16px;line-height:1;background:rgba(10,14,20,.8);"
                  "border:1px solid #f00;color:#fff}"
                  " @media(pointer:coarse){.mark-x button{width:44px;height:44px;min-height:44px;font-size:20px}}"
                  " .mark-x button.del-armed{width:auto;height:30px;min-height:0;border-radius:999px;"
                  "font-size:12px;padding:0 .9em}"
                  " @media(pointer:coarse){.mark-x button.del-armed{height:44px;font-size:14px}}")
    # CLAIM-1036: card exit animation — the leaving card fades and
    # collapses over 180ms so grid siblings glide up instead of snapping
    # (no scroll jump). Reduced motion removes the transition entirely.
    SHOTS_CSS4 = (" .thumb{transition:opacity .18s ease,transform .18s ease,"
                  "max-height .18s ease,margin-top .18s ease,margin-bottom .18s ease,"
                  "padding-top .18s ease,padding-bottom .18s ease}"
                  " .thumb.leaving{opacity:0;transform:scale(.96);overflow:hidden;"
                  "max-height:0!important;margin-top:0!important;margin-bottom:0!important;"
                  "padding-top:0!important;padding-bottom:0!important}"
                  " @media(prefers-reduced-motion:reduce){"
                  ".thumb{transition:none}.thumb.leaving{transition:none}}")
    # CLAIM-1038: review in-place callbacks — selected marks
    # highlight without a POST; deleted marks fade over 180ms
    # (reduced motion removes the transition). No reloads.
    SHOTS_CSS5 = (" .rect.selected{outline:2px solid #6cf;outline-offset:1px}"
                  " .lbl.selected{background:#12324a;border-radius:4px}"
                  " .rect.leaving,.lbl.leaving{opacity:0;transition:opacity .18s ease}"
                  " tr.leaving{opacity:0;transition:opacity .18s ease}"
                  " @media(prefers-reduced-motion:reduce){"
                  ".rect.leaving,.lbl.leaving,tr.leaving{transition:none;opacity:0}}")
    # CLAIM-1044: no-scroll layouts (gallery page locked, cards grid
    # inner-scrolls vertically only; editor viewport-fits with zero page
    # scroll). Appended after SHOTS_CSS5 so every earlier fence still
    # matches verbatim.
    SHOTS_CSS6 = (" body.shots-gallery{height:100vh;height:100dvh;overflow:hidden;display:flex;flex-direction:column}"
                  " body.shots-gallery .shots-toolbar{flex:0 0 auto}"
                  " body.shots-gallery #shots-app{flex:1 1 auto;min-height:0;min-width:0;display:flex;flex-direction:column;overflow:hidden}"
                  " #shots-app>.cards{flex:1 1 auto;min-height:0;min-width:0;overflow-y:auto;overflow-x:hidden;max-width:100%}"
                  " body.shots-gallery .thumb{min-width:0;overflow:hidden}"
                  " body.shots-gallery .shot-meta{min-width:0}"
                  " body.shots-gallery .card-actions{min-width:0}"
                  " body.shots-view{height:100vh;height:100dvh;overflow:hidden}"
                  " body.shots-view #shots-app{min-height:0;min-width:0}"
                  " body.shots-view .review-side{overflow-y:auto;min-height:0;min-width:0}"
                  " body.shots-view .review-frame .frame{margin:0 auto}")

    # CLAIM-1046 gallery slim bar: one compact row (count + inline
    # upload + cols slider) replacing the old h1/help/h2/form stack.
    # Appended after SHOTS_CSS6 so every earlier fence still matches verbatim.
    SHOTS_CSS7 = (" .shots-bar{display:flex;flex-wrap:wrap;align-items:center;"
                  "gap:.35em .9em;margin:0 0 .5em;padding:.45em .7em;"
                  "background:#161d26;border:1px solid #2a3542;border-radius:10px}"
                  " .shots-count{font-size:13px;color:#9aa7b4;margin:0}"
                  " .shots-bar form{margin:0;display:inline-flex;align-items:center;"
                  "gap:.4em;flex-wrap:wrap;min-width:0}"
                  " .shots-pick{display:inline-block;border:1px solid #35465a;"
                  "border-radius:999px;padding:.45em 1.1em;cursor:pointer;"
                  "background:linear-gradient(180deg,#2a3542,#202b38);color:#e8edf2}"
                  " .shots-pick:hover{filter:brightness(1.15)}"
                  " .shots-pick input[type=file]{display:none}"
                  " .shots-file{font-size:13px;color:#9aa7b4;max-width:20ch;"
                  "white-space:nowrap;overflow:hidden;text-overflow:ellipsis}"
                  " .shots-bar .cols-ctl{margin:0}"
                  " #shots-app>.cards{overscroll-behavior:contain}"
                  " body.shots-gallery .shot-meta{white-space:nowrap;overflow:hidden;"
                  "text-overflow:ellipsis;font-size:13px}")

    # CLAIM-1046 review editor viewport-fit + grip reachability (review owns
    # SHOTS_CSS8; gallery owns SHOTS_CSS7, no overlap). body.shots-view already
    # locks the page (CSS6); this makes #shots-app a flex column that fills the
    # viewport so the grid can never push content below the fold: the frame
    # column inner-scrolls with the fitted frame centered, the side panel
    # inner-scrolls. Grips keep their 18px look but gain a 44px+ hit area via
    # an invisible ::before pad. The rect is lifted to z-index:8 (above the
    # base z-index:2 stacking context) and the sibling mark-x form to z-index:9
    # (CLAIM-1070: the x sits inside the rect box, so at any lower z the rect
    # layer -- grips included -- paints and hit-tests over it and the x can
    # never be tapped; grips stay grabbable via the fat zone outside the x).
    # Mobile stacks frame over side inside the same locked viewport (grid
    # inner-scrolls, the page itself never does). Dependency-free inline CSS.
    SHOTS_CSS8 = (" body.shots-view{display:flex;flex-direction:column}"
                  " body.shots-view .shots-toolbar{flex:0 0 auto}"
                  " body.shots-view #shots-app{flex:1 1 auto;min-height:0;min-width:0;display:flex;flex-direction:column;overflow:hidden}"
                  " body.shots-view .review-grid{flex:1 1 auto;min-height:0;min-width:0;overflow:hidden}"
                  " body.shots-view .review-frame{min-height:0;min-width:0;overflow:auto;display:flex;background:#0b0f14;border:1px solid #2a3542;border-radius:10px;padding:8px}"
                  " body.shots-view .review-frame .frame{margin:auto}"
                  " body.shots-view .review-side{overflow:hidden;min-height:0;min-width:0;height:0;background:none;border:0;padding:0;margin:0}"
                  " .review-frame .rect{z-index:8}"
                  " .review-frame form.mark-x{z-index:9}"
                  " .handle::before{content:"";position:absolute;top:-14px;right:-14px;bottom:-14px;left:-14px}"
                  " @media(pointer:coarse){.handle::before{top:-16px;right:-16px;bottom:-16px;left:-16px}}"
                  " @media(max-width:720px){body.shots-view .review-grid{display:flex;flex-direction:column;overflow-y:auto}}"
                  " @media(max-width:720px){body.shots-view .review-frame{margin-bottom:12px}}")

    # CLAIM-1047 mobile condense: phone-size tightening for the shared toolbar
    # shell, the gallery slim bar, and the per-page help dialogs. Appended
    # after SHOTS_CSS8 so every earlier fence still matches verbatim.
    # Dependency-free inline CSS only, system-ui stack, no remote URLs.
    SHOTS_CSS9 = (" dialog#shots-help-dlg{border:1px solid #2a3542;border-radius:10px;"
                  "background:#161d26;color:#e8edf2;max-width:min(92vw,26rem);"
                  "margin:auto;padding:1em 1.2em;line-height:1.5}"
                  " dialog#shots-help-dlg::backdrop{background:rgba(0,0,0,.6)}"
                  " dialog#shots-help-dlg h2{margin-top:0}"
                  " dialog#shots-help-dlg button{min-height:44px;min-width:44px}"
                  " .shots-hint{color:#9aa7b4;font-size:13px;margin:.4em 0}"
                  " #shots-help{min-height:44px;min-width:44px}"
                  " @media(max-width:640px){.shots-toolbar{gap:.4em;padding:.4em .6em}"
                  " .shots-bar{gap:.3em .6em;padding:.4em .6em;margin-bottom:.4em}"
                  " dialog#shots-help-dlg{padding:.9em 1em}"
                  " .shots-hint{font-size:12px}}")

    # CLAIM-1050 one-line toolbar: the shared header (Frames + title +
    # filter + JSON + ?) must never wrap the ? onto a second row at phone
    # widths. Appended after SHOTS_CSS9 so every earlier fence matches
    # verbatim; later-in-cascade beats the mobile flex-wrap:wrap above.
    SHOTS_CSS10 = (" .shots-toolbar{flex-wrap:nowrap}"
                   " .shots-toolbar .shots-title{flex:1 1 auto;min-width:0;"
                   "white-space:nowrap;overflow:hidden;text-overflow:ellipsis}"
                   " .shots-toolbar input[type=search]{flex:0 1 140px;min-width:0;margin-left:0}"
                   " .shots-toolbar a,.shots-toolbar button{flex:0 0 auto;white-space:nowrap}")

    # CLAIM-1051 gallery readability: full uncropped thumbs plus compact
    # card buttons. Phone screenshots are tall portraits, so the 4/3 cover
    # crop hid the content in a sliver; thumbs now show the whole image.
    # CLAIM-1052: cap thumb height (70vh) with the inner content scrolling
    # so one tall frame cannot push the grid off screen. Card buttons
    # shrink so Copy id + Delete fit one row and stay tappable.
    # Appended after SHOTS_CSS10 so every earlier fence matches verbatim.
    SHOTS_CSS11 = (" .shot-thumb{aspect-ratio:auto;max-height:70vh;overflow-y:auto;"
                   "overscroll-behavior:contain;display:block}"
                   " .shot-thumb img{width:100%;height:auto;object-fit:contain;display:block}"
                   " .card-actions{flex-wrap:nowrap}"
                   " .card-actions button{min-height:38px;padding:.3em .8em;font-size:14px;"
                   "white-space:nowrap}")

    # CLAIM-1052 preview condense: the frame id + date collapsed into a
    # frame-meta collapsible block (closed by default); CLAIM-1130 removed
    # the block (the stamp moved into the sheet panel) and the nav/delete
    # actions sit in the sheet head. Appended after SHOTS_CSS11 so every
    # earlier fence matches verbatim.
    SHOTS_CSS12 = (" .frame-bar{display:flex;flex-wrap:nowrap;align-items:center;gap:.6em}"
                   " .frame-bar form{flex:0 0 auto;margin:0}"
                   " .frame-meta{margin:.4em 0}"
                   " .frame-meta>summary{min-height:44px;display:flex;align-items:center;"
                   "gap:.5em;cursor:pointer;list-style:none}"
                   " .frame-meta h1{font-size:1.1em;margin:.2em 0;white-space:nowrap;"
                   "overflow:hidden;text-overflow:ellipsis}")

    # CLAIM-1053: the 20851.jpg top stack never overflows on narrow phones.
    # The frame-bar wraps instead of forcing horizontal scroll, its <p>
    # default margins are trimmed, and the shared toolbar / review grid sit
    # tighter on the view page. A /*shots-css:N*/ token rides at the head of
    # the bundle so the SPA swap can detect a stale <head> (old CSS + new
    # markup) and fall back to a full load. Appended after SHOTS_CSS12 so
    # every earlier fence matches verbatim.
    SHOTS_CSS_VER = 46
    SHOTS_CSS13 = (" .frame-bar{flex-wrap:wrap;row-gap:.4em;margin:.5em 0}"
                   " body.shots-view .shots-toolbar{margin-bottom:.6em}"
                   " body.shots-view .review-grid{margin-top:.2em}")

    # CLAIM-1057: gallery cards show the full inner card — the 70vh cap and
    # inner scroll from CLAIM-1052 are lifted (later cascade wins), the page
    # scrolls instead of the thumb. Appended after SHOTS_CSS13 so every
    # earlier fence still matches verbatim.
    SHOTS_CSS14 = (" .shot-thumb{max-height:none;overflow:visible}")

    # CLAIM-1058: single-column truth — reserve skeleton height so loading
    # cards are never 0-height strips, compact the view top stack (1em form
    # margins, frame-bar/meta margins), and cap the frame at its container
    # so pre-fit or no-JS renders never overflow. Appended after
    # SHOTS_CSS14 so every earlier fence still matches verbatim.
    SHOTS_CSS15 = (" .shot-thumb{min-height:140px}"
                   " body.shots-view form{margin:.2em 0}"
                   " body.shots-view .frame-meta{margin:.2em 0}"
                   " body.shots-view .frame-bar{margin:.3em 0;gap:.4em}"
                   " #shot-frame{max-width:100%}")

    # CLAIM-1059: the page actually scrolls. CLAIM-1057 said "page scrolls
    # instead" but only lifted the .shot-thumb cap (SHOTS_CSS14) — the body
    # stayed locked (SHOTS_CSS6: body.shots-gallery{height:100dvh;
    # overflow:hidden}) and .cards stayed the inner scroll container
    # (#shots-app>.cards{overflow-y:auto}), so the page never scrolled and
    # tall phone portraits were trapped in a nested grid scroller. Unlock the
    # gallery page here (later cascade wins): body height auto + overflow
    # visible, and #shots-app / .cards stop clipping/scrolling so the whole
    # page scrolls as one column. Appended after SHOTS_CSS15 so every earlier
    # fence still matches verbatim.
    SHOTS_CSS16 = (" body.shots-gallery{height:auto;overflow:visible}"
                   " body.shots-gallery #shots-app{overflow:visible}"
                   " #shots-app>.cards{overflow:visible}")

    # CLAIM-1065 mobile density: on phone widths the buttons are far too
    # tall (44px pills) so barely one header line fits. Tighten every control
    # at <=640px / <=480px so more content fits above the fold: buttons drop
    # to ~34px, the toolbar/gallery bar collapse to one dense row, card and
    # review controls shrink. The coarse-pointer 44px .mark-x delete target
    # stays (SHOTS_CSS3). Appended after SHOTS_CSS16 so every earlier fence
    # still matches verbatim; the later cascade wins. Dependency-free inline
    # CSS only, system-ui stack, no remote URLs.
    SHOTS_CSS17 = (" @media(max-width:640px){"
                   " button,[type=submit],[type=button]{min-height:34px;"
                   "padding:.28em .7em;font-size:13px}"
                   " .shots-toolbar{gap:.3em;padding:.35em .5em;margin-bottom:.5em}"
                   " .shots-toolbar .shots-title{font-size:15px;flex:1 1 auto;min-width:0}"
                   " .shots-toolbar input[type=search]{flex:0 1 100px;min-width:0;"
                   "min-height:34px;padding:.25em .5em;font-size:14px}"
                   " .shots-toolbar a,.shots-toolbar button{flex:0 0 auto}"
                   " .shots-bar{gap:.25em .5em;padding:.3em .5em;margin:0 0 .35em}"
                   " .shots-bar form{gap:.3em;flex-wrap:nowrap;min-width:0}"
                   " .shots-pick{padding:.28em .7em;font-size:13px}"
                   " .shots-count,.shots-file{font-size:12px}"
                   " .shots-bar .cols-ctl{margin:0;font-size:12px;gap:.35em}"
                   " .cols-ctl input[type=range]{width:96px}"
                   " .card-actions{gap:.4em;margin-top:.35em}"
                   " .card-actions button{min-height:32px;padding:.24em .7em;"
                   "font-size:13px}"
                   " .shot-meta{font-size:12px;padding:.3em 0 .15em}"
                   " .shot-date,.shot-dims{font-size:11px}"
                   " body.shots-view .review-side{padding:0}"
                   " .review-side input[type=text],.review-side input[type=number]{"
                   "min-height:34px;font-size:14px}"
                   " .review-side button,.review-side input[type=submit]{min-height:34px;"
                   "padding:.28em .7em;font-size:13px}"
                   " .mark-edit input[name=text]{min-height:34px}"
                   " #cmt-text{min-height:64px;font-size:14px}"
                   " #frame-caption{min-height:44px;font-size:14px}"
                   " .frame-meta>summary{min-height:36px}"
                   " body.shots-view form{margin:.15em 0}"
                   " body.shots-view .frame-bar{margin:.25em 0;gap:.35em}}"
                   " @media(max-width:480px){"
                   " .shots-toolbar input[type=search]{flex:0 1 78px}"
                   " .cols-ctl input[type=range]{width:80px}}"
                   " @media(pointer:coarse){.mark-x button{width:44px;height:44px;"
                   "min-height:44px;font-size:20px}}")

    # CLAIM-1066 mobile comfort pass: the gallery AND the per-frame view are
    # genuinely phone-friendly at 390x844 and on small tablets. A previous
    # pass (SHOTS_CSS17) shrank buttons to 34px and tightened the toolbar/bar
    # at <=640px; this goes further — the view top stack wraps cleanly with
    # compact tappable controls, the review grid centers an uncramped frame
    # with ~34px side inputs/buttons, the gallery goes single-column with a
    # full-width thumb at <=480px, and large vertical gaps collapse so more
    # fits per screen. The coarse-pointer 44px .mark-x delete target is
    # untouched (SHOTS_CSS3); every other control stays 32-34px. Appended
    # after SHOTS_CSS17 so every earlier fence still matches verbatim; the
    # later cascade wins. Dependency-free inline CSS only, system-ui stack,
    # no remote URLs anywhere here.
    SHOTS_CSS18 = (" @media(max-width:640px){"
                   " body{margin:0 auto;padding:0 .6em}"
                   " .frame-bar{flex-wrap:wrap;row-gap:.4em;column-gap:.5em;"
                   "margin:.3em 0}"
                   " .frame-bar>a{min-height:34px;display:inline-flex;"
                   "align-items:center;padding:.28em .6em}"
                   " .frame-bar form{margin:0}"
                   " .frame-bar button,.frame-bar [type=submit]{min-height:32px;"
                   "padding:.24em .65em;font-size:13px;white-space:nowrap}"
                   " .frame-meta{margin:.2em 0}"
                   " .frame-meta>summary{min-height:34px;gap:.4em}"
                   " body.shots-view .review-grid{gap:10px;margin-top:.2em}"
                   " body.shots-view .review-frame{padding:6px}"
                   " body.shots-view .review-frame .frame{margin:0 auto}"
                   " body.shots-view .review-side{padding:0}"
                   " .review-side h2{margin:.4em 0 .25em;font-size:1em}"
                   " .review-side form{margin:.2em 0}"
                   " .review-side input[type=text],.review-side input[type=number]{"
                   "min-height:34px;font-size:14px}"
                   " .review-side button,.review-side input[type=submit]{min-height:34px;"
                   "padding:.26em .7em;font-size:13px}"
                   " .mark-edit{gap:.35em}"
                   " .mark-edit input[name=text]{min-height:32px;font-size:14px;"
                   "flex:1 1 120px}"
                   " .table-wrap{overflow-x:auto;max-width:100%;"
                   "-webkit-overflow-scrolling:touch}"
                   " .table-wrap table{font-size:12px}"
                   " .table-wrap td,.table-wrap th{padding:2px 6px}"
                   " .shots-bar{gap:.3em .5em;padding:.35em .5em;margin:0 0 .4em}"
                   " .shots-toolbar{margin-bottom:.6em}"
                   " .shots-empty{padding:.7em}"
                   " #cmt-text{min-height:56px;font-size:14px}"
                   " #frame-caption{min-height:44px;font-size:14px}"
                   " form{margin:.2em 0}"
                   " .shot-thumb{min-height:120px}"
                   " .card-actions{gap:.4em;margin-top:.35em}"
                   " .card-actions button{min-height:32px;padding:.24em .7em;"
                   "font-size:13px}"
                   " .shot-meta{font-size:12px;padding:.3em 0 .15em}"
                   " .shot-date,.shot-dims{font-size:12px}}"
                   " @media(max-width:480px){"
                   " .cards{grid-template-columns:1fr;gap:10px}"
                   " .thumb{padding:8px}"
                   " .shot-thumb{min-height:0;max-height:none}"
                   " .shot-meta{white-space:normal;overflow:visible;"
                   "text-overflow:clip;font-size:12px}"
                   " .shot-dims{display:block;margin-top:.15em}"
                   " .shots-bar{align-items:flex-start}"
                   " .shots-file{max-width:14ch}"
                   " .review-side{padding:.5em .55em}}"
                   " @media(pointer:coarse){.mark-x button{width:44px;height:44px;"
                   "min-height:44px;font-size:20px}}")

    # CLAIM-1071: the view top stack loses its duplicate back link (the
    # toolbar already has Frames, and the review crumb covers navigation)
    # and the frame delete becomes an overlay pinned to the top-right of
    # the preview itself (div.frame is position:relative), so it sits on
    # top of the picture and stays fixed there. The <p class=frame-bar>
    # keeps Copy id; fences pinning the bar markup and the Delete string
    # hold verbatim. Appended after SHOTS_CSS18 so every earlier fence
    # still matches verbatim; the later cascade wins. Dependency-free
    # inline CSS only, system-ui stack, no remote URLs anywhere here.
    SHOTS_CSS19 = (" .frame-del{position:absolute;top:8px;right:8px;z-index:30;margin:0}"
                   " .frame-del button{background:rgba(20,20,24,.72);color:#fff;"
                   "border:1px solid rgba(255,255,255,.35);border-radius:8px;"
                   "min-height:34px;line-height:normal}"
                   " .frame-del button.del-armed{background:#b3261e!important;color:#fff!important}")

    # CLAIM-1072: halve the oversized view controls (owner: buttons and big
    # text are twice too large) and house Copy id + Delete this frame at
    # the top of the Frame notes column. Later cascade wins over the 34px
    # phone rules: view buttons drop to ~18px, inputs to ~22px, headings
    # and hint text shrink, toolbar/table/meta tighten. Floor fonts at
    # 11px so text stays legible. .mark-x is exempt (its 30/44px target is
    # the CLAIM-1070 tap fix — shrinking it would re-break the delete x).
    # .frame-del is no longer an overlay: CLAIM-1074 moved it (with Copy id
    # and the filename) into a .frame-bottom bar under the preview, rendered
    # in normal flow (position:static beats the SHOTS_CSS19 absolute), keeping
    # its dark pill so Delete stays distinct from Copy id. The old
    # .frame-bar/.frame-actions CSS stays (harmless) so earlier fences match.
    # Appended after SHOTS_CSS19; dependency-free inline CSS only.
    SHOTS_CSS20 = (" body.shots-view button,body.shots-view [type=submit],"
                   "body.shots-view [type=button]{min-height:18px;padding:.14em .5em;font-size:11px}"
                   " body.shots-view input[type=text],body.shots-view input[type=number],"
                   "body.shots-view textarea{min-height:22px;font-size:12px;padding:.15em .4em}"
                   " body.shots-view .mark-x button{min-height:0;padding:0;font-size:16px}"
                   " body.shots-view h1{font-size:1em;margin:.15em 0}"
                   " body.shots-view h2{font-size:.85em;margin:.2em 0}"
                   " body.shots-view .shots-hint{font-size:11px;margin:.2em 0}"
                   " body.shots-view .shots-toolbar{gap:.3em;padding:.25em .5em;margin-bottom:.4em}"
                   " body.shots-view .shots-toolbar .shots-title{font-size:13px}"
                   " body.shots-view .shots-toolbar input[type=search]{min-height:20px;font-size:12px}"
                   " body.shots-view .review-side{padding:.4em .6em}"
                   " .frame-actions{display:flex;gap:.4em;align-items:center;margin:.1em 0 .3em}"
                   " .frame-actions form{margin:0}"
                   " .frame-actions .frame-del{position:static}"
                   " body.shots-view .frame-meta{margin:.15em 0}"
                   " body.shots-view .frame-meta>summary{min-height:24px}"
                   " body.shots-view .table-wrap table{font-size:11px}"
                   " body.shots-view .table-wrap td,body.shots-view .table-wrap th{padding:1px 5px}")

    # CLAIM-1073: label tag becomes a small see-through number chip
    # (10px on translucent red so the picture shows through; clamped to
    # top>=0 server- and client-side so it never clips under the frame's
    # overflow:hidden) and the broken tap-to-rename editor is gone
    # (the label-tap editing script is removed; the tag is display-only,
    # renaming stays in the Marks table row where kind=update already works).
    # Same pass tightens the view chrome for maximum picture space:
    # smaller grid gap/frame padding, slimmer notes inputs. Appended after
    # SHOTS_CSS20; dependency-free inline CSS only, no remote URLs.
    SHOTS_CSS21 = (" body.shots-view .review-grid{gap:6px}"
                   " body.shots-view .review-frame{padding:4px}"
                   " body.shots-view .review-side{padding:.3em .5em}"
                   " #frame-caption{min-height:30px}"
                   " #cmt-text{min-height:44px}")

    # CLAIM-1074: the filename + Copy id + Delete this frame move out of
    # the notes column into a bottom bar under the preview (the review-frame
    # flex column stacks frame + bar; the dark overlay style on .frame-del is
    # reset to a normal row button, still turning red when armed). Headers
    # drop to the compact 11px scale on both pages, and gallery thumbs shrink
    # (single-column thumbs cap at 180px via the cols-1 class colsApply now
    # toggles; skeleton reserve 70px; titles 11px, dims/date 10px).
    # Appended after SHOTS_CSS21; dependency-free inline CSS only.
    SHOTS_CSS22 = (" body.shots-view .review-frame{flex-direction:column}"
                   " .frame-bottom{display:flex;flex-wrap:wrap;gap:.4em;align-items:center;"
                   "justify-content:center;margin:.4em 0 0}"
                   " .frame-bottom .frame-name{font-size:11px;color:#9aa7b4;overflow:hidden;"
                   "text-overflow:ellipsis;white-space:nowrap;max-width:100%}"
                   " .frame-bottom button{background:#3a4656;color:#fff;border:1px solid #4a586a;"
                   "border-radius:6px}"
                   " .frame-bottom .frame-del{position:static;margin:0}"
                   " body.shots-view h1{font-size:11px}"
                   " body.shots-view h2{font-size:11px}"
                   " .shots-toolbar .shots-title{font-size:11px}"
                   " body.shots-gallery .shots-toolbar{gap:.3em;padding:.25em .5em}"
                   " body.shots-gallery .shots-toolbar input[type=search]{min-height:20px;font-size:11px}"
                   " body.shots-gallery .shots-toolbar a,body.shots-gallery .shots-toolbar button{font-size:11px}"
                   " body.shots-gallery .shots-count{font-size:11px}"
                   " body.shots-gallery .cols-ctl{font-size:11px}"
                   " body.shots-gallery .shot-meta{font-size:11px}"
                   " body.shots-gallery .shot-dims,body.shots-gallery .shot-date{font-size:10px}"
                   " .shot-thumb{min-height:70px}"
                   " body.shots-gallery .cards.cols-1 .shot-thumb{max-width:180px;"
                   "margin-left:auto;margin-right:auto}"
                   " dialog h2{font-size:11px}")

    # CLAIM-1075: the top heading leaves visual flow (screen-reader-only h1
    # keeps the skip-link focus target, tab title, and SPA title sync while
    # the picture gets the full top); the filename + Copy id + Delete this
    # frame move with the collapsed details into the notes column, which
    # stacks below the preview on phones (the bottom scroll area). The old
    # .frame-bottom rules stay (harmless) so earlier fences match verbatim.
    # Appended after SHOTS_CSS22; dependency-free inline CSS only.
    SHOTS_CSS23 = (" body.shots-view h1{position:absolute;width:1px;height:1px;"
                   "overflow:hidden;clip:rect(0 0 0 0);white-space:nowrap;margin:0}"
                   " .side-actions{display:flex;flex-wrap:wrap;gap:.4em;align-items:center;"
                   "margin:0 0 .4em}"
                   " .side-actions .frame-name{font-size:11px;color:#9aa7b4;overflow:hidden;"
                   "text-overflow:ellipsis;white-space:nowrap;max-width:100%}"
                   " .side-actions button{background:#3a4656;color:#fff;border:1px solid #4a586a;"
                   "border-radius:6px}"
                   " .side-actions .frame-del{position:static;margin:0}")

    # CLAIM-1076: the pre-note box and Frame notes caption box are gone —
    # the flow is draw-first, then note in the row editor — and every
    # rectangle carries a pencil affordance next to its delete x that
    # focuses that mark's row-editor input (scrolling it into view). Same
    # 30/44px circle treatment as .mark-x so the tap target stays
    # thumb-sized; exempt from the SHOTS_CSS20 11px shrink like .mark-x.
    # Appended after SHOTS_CSS23; dependency-free inline CSS only.
    SHOTS_CSS24 = (" .mark-edit-open{position:absolute;z-index:9;margin:0;line-height:1;"
                   "width:30px;height:30px;min-height:0;min-width:0;padding:0;"
                   "border-radius:50%;font-size:14px;background:rgba(10,14,20,.8);"
                   "border:1px solid #6cf;color:#cfe0ff;cursor:pointer}"
                   " @media(pointer:coarse){.mark-edit-open{width:44px;height:44px;"
                   "min-height:44px;font-size:18px}}"
                   " body.shots-view .mark-edit-open{min-height:0;padding:0}")

    # CLAIM-1077: scrolling the Marks list must never move the page or
    # flash a page-level scrollbar (wheel scroll-chaining out of the
    # nested list). .table-wrap becomes its own bounded vertical scroller
    # with overscroll-behavior:contain so the gesture stays inside the
    # list; __shotsMarkEdit opens the bottom editor (replacing the list),
    # only this box, never the page. 38vh keeps several rows visible while
    # the rest of the notes column stays put. Later cascade wins; the
    # earlier overflow-x rules stay so their fences match verbatim.
    # Appended after SHOTS_CSS24; dependency-free inline CSS only.
    SHOTS_CSS25 = (" .table-wrap{overscroll-behavior:contain}"
                   " body.shots-view .table-wrap{overflow-y:auto;max-height:38vh;"
                   "overscroll-behavior:contain}")

    # CLAIM-1078: mark rows show raw text + one-line Edit/Delete actions; the
    # note editor lives in the review-side column below the Marks table
    # (replaces it while open). Inline CSS only, appended after SHOTS_CSS25.
    SHOTS_CSS26 = (" .mark-actions{display:flex;flex-wrap:nowrap;gap:.5em;align-items:center}"
                   " .mark-actions .mark-text{flex:1 1 auto;min-width:0;overflow:hidden;"
                   "text-overflow:ellipsis;white-space:nowrap}"
                   " .mark-actions .mark-text:empty::before{content:\"no note\";opacity:.55;font-style:italic}"
                   " .mark-actions form{margin:0;flex:0 0 auto;display:flex;gap:.4em;align-items:center}"
                   " .mark-edit-btn{flex:0 0 auto}"
                   " #mark-editor{margin:.6em 0 0;border-top:1px solid #2a3542;padding-top:.6em}"
                   " #mark-editor textarea{width:100%;box-sizing:border-box;min-height:120px;resize:vertical;"
                   "background:#0f141a;color:#e8edf2;border:1px solid #2a3542;border-radius:8px;"
                   "padding:.5em .7em;font:inherit;font-size:16px;line-height:1.5}"
                   " #mark-editor .mark-editor-actions{display:flex;gap:.5em;margin-top:.5em}")

    # CLAIM-1079: rectangle overlay buttons (delete + edit pencil)
    # show only on tap/focus of their rectangle: body.selon (added by
    # the select script, so JS-only) gates them, and no-JS keeps them
    # always visible. Both are half size (15px desktop / 22px coarse)
    # with the later cascade winning over the older 30/44px rules;
    # the trashcan glyph survives the Sure? arm cycle via data-t.
    # Inline CSS only, appended after SHOTS_CSS26.
    SHOTS_CSS27 = (" body.selon .mark-x,"
                   " body.selon .mark-edit-open{opacity:0;pointer-events:none}"
                   " body.selon .mark-x.show,"
                   " body.selon .mark-edit-open.show{opacity:1;pointer-events:auto}"
                   " body.selon .mark-x:has(button.del-armed),"
                   " body.selon .mark-x:focus-within,"
                   " body.selon .mark-edit-open:focus{opacity:1;pointer-events:auto}"
                   " body.shots-view .mark-x button{width:15px;height:15px;min-height:0;min-width:0;"
                   "padding:0;font-size:8px}"
                   " @media(pointer:coarse){body.shots-view .mark-x button{width:22px;height:22px;"
                   "min-height:22px;font-size:10px}}"
                   " body.shots-view .mark-edit-open{width:15px;height:15px;min-height:0;min-width:0;"
                   "padding:0;font-size:7px}"
                   " @media(pointer:coarse){body.shots-view .mark-edit-open{width:22px;height:22px;"
                   "min-height:22px;font-size:9px}}"
                   " body.shots-view .mark-x button.del-armed{width:auto;height:15px;min-height:0;"
                   "border-radius:999px;font-size:8px;padding:0 .9em}"
                   " @media(pointer:coarse){body.shots-view .mark-x button.del-armed{height:22px;"
                   "min-height:22px;font-size:10px}}")

    SHOTS_CSS28 = (" body.shots-view .mark-x button{display:inline-flex;align-items:center;"
                   "justify-content:center}"
                   " body.shots-view .mark-x button svg{display:block;width:11px;height:11px}"
                   " @media(pointer:coarse){body.shots-view .mark-x button svg{width:14px;height:14px}}")

    # CLAIM-1081: the rect overlay buttons shrink again (15px -> 12px desktop,
    # 22px -> 18px coarse) and sit as one right-aligned pair: delete at
    # right-2px, pencil 2px left of it, both at top+2px; the number chip moves
    # inside the rect's top-left corner. The Sure? pill keeps auto width.
    # The frame-delete form leaves the side-actions row for the page bottom
    # (.frame-bottom-del), next to the editor. Appended after SHOTS_CSS28 so
    # every earlier fence matches verbatim.
    SHOTS_CSS29 = (" body.shots-view .mark-x button{width:12px;height:12px;min-height:0}"
                   " @media(pointer:coarse){body.shots-view .mark-x button{width:18px;height:18px;min-height:18px}}"
                   " body.shots-view .mark-x button svg{width:9px;height:9px}"
                   " @media(pointer:coarse){body.shots-view .mark-x button svg{width:11px;height:11px}}"
                   " body.shots-view .mark-edit-open{width:12px;height:12px;min-height:0;font-size:6px}"
                   " @media(pointer:coarse){body.shots-view .mark-edit-open{width:18px;height:18px;min-height:18px;font-size:8px}}"
                   " body.shots-view .mark-x button.del-armed{height:12px}"
                   " @media(pointer:coarse){body.shots-view .mark-x button.del-armed{height:18px;min-height:18px}}"
                   " body.shots-view .frame-bottom-del{margin:.6em 0 0}"
                   " body.shots-view .frame-bottom-del .frame-del{margin:0}")

    # CLAIM-1091: the mark-row Edit/Delete pair renders as one matched,
    # start-aligned unit, and the header ? stops dwarfing the slim bar.
    # Defect 1: the row Edit was a bare unstyled link while row Delete was
    # a default submit, so the pair mismatched in height and weight and the
    # Delete sat at the row end looking like a stray browser button.
    # .mark-edit-btn now shares the review 11px button metrics (same
    # min-height/padding/border/radius as the delete submit) and both sit
    # adjacent after the note text; the delete form keeps margin:0 so no
    # extra gap opens. Defect 2: #shots-help was a 44px square (SHOTS_CSS9)
    # in an 11px bar. It is now 22px (half height/width), shares the bar
    # height via align-self:center, and the review bar padding shrinks so
    # the whole title bar is shorter. Appended after SHOTS_CSS29 so every
    # earlier fence matches verbatim.
    SHOTS_CSS30 = (" .mark-actions .mark-edit-btn{display:inline-flex;align-items:center;"
                   "min-height:18px;padding:.14em .5em;font-size:11px;color:#fff;"
                   "background:#3a4656;border:1px solid #4a586a;border-radius:6px;"
                   "text-decoration:none;white-space:nowrap}"
                   " .mark-actions form.mark-del{margin:0;flex:0 0 auto}"
                   " #shots-help{min-height:0;min-width:0;width:22px;height:22px;"
                   "padding:0;font-size:12px;line-height:22px;text-align:center;align-self:center}"
                   " body.shots-view .shots-toolbar{padding:.15em .4em;gap:.3em}")

    # CLAIM-1099: the preview toolbar joins the gallery 11px scale (frame
    # 20891.jpg: Frames/review/JSON render oversized next to the compact
    # filter input). Defect 1: body.shots-view .shots-toolbar
    # .shots-title{font-size:13px} (SHOTS_CSS20, three classes) beats the
    # later global 11px title rule (SHOTS_CSS22, two classes) on
    # specificity, so the preview title paints 13px while the gallery
    # paints 11px. Defect 2: the 11px toolbar-link rule is scoped
    # body.shots-gallery only, leaving the preview Frames/JSON links with
    # no size rule at all (~16px body default). Equal-specificity view
    # rules appended last win the cascade on both pages alike. Appended
    # after SHOTS_CSS30 so every earlier fence matches verbatim.
    # Dependency-free inline CSS only, no remote URLs anywhere here.
    SHOTS_CSS31 = (" body.shots-view .shots-toolbar .shots-title{font-size:11px}"
                   " body.shots-view .shots-toolbar a,body.shots-view .shots-toolbar button{font-size:11px}"
                   " body.shots-view .shots-toolbar input[type=search]{font-size:11px}")

    # CLAIM-1100: the toolbar chrome both pages share (Frames + title +
    # filter + JSON + ?) is one rule block both pages build from — no
    # per-page copies left to drift (frame 20891.jpg follow-up: padding
    # still differed after the CLAIM-1099 font fix, gallery .25em .5em vs
    # view .15em .4em). body:is(.shots-gallery,.shots-view) keeps a single
    # declaration at (0,2,1) specificity, tying the older page-scoped rules
    # and winning by coming last: box (gap/padding/margin/align) plus the
    # 11px type scale, identical on gallery and preview alike. Appended
    # after SHOTS_CSS31 so every earlier fence matches verbatim.
    # Dependency-free inline CSS only, no remote URLs anywhere here.
    SHOTS_CSS32 = (" body:is(.shots-gallery,.shots-view) .shots-toolbar{"
                   "gap:.3em;padding:.15em .4em;margin-bottom:.4em;align-items:center}"
                   " body:is(.shots-gallery,.shots-view) .shots-toolbar .shots-title{font-size:11px}"
                   " body:is(.shots-gallery,.shots-view) .shots-toolbar a,"
                   "body:is(.shots-gallery,.shots-view) .shots-toolbar button{font-size:11px}"
                   " body:is(.shots-gallery,.shots-view) .shots-toolbar input[type=search]{min-height:20px;font-size:11px}")

    # CLAIM-1102: the gallery thumb shimmer stops lying after load (owner:
    # the top card paints a "loading" bar though its image is loaded). The
    # .shot-thumb gradient ran shots-skel infinite with no load hook to ever
    # clear it, and the min-height:70px reserve plus aspect-ratio:auto plus
    # contain leave a gap strip under short/wide thumbs where the sweep plays
    # forever. Pure-CSS fix, no JS: the sweep runs 3 iterations (~4.2s,
    # covering real loads) then fill-mode forwards parks the final flat
    # keyframe, so the rest state is plain card color. The reduced-motion
    # kill is re-asserted after, since the later animation shorthand would
    # otherwise re-enable it. Appended after SHOTS_CSS32 so every earlier
    # fence matches verbatim. Dependency-free inline CSS only, no remote
    # URLs anywhere here.
    SHOTS_CSS33 = (" .shot-thumb{background:#1c2530;animation:shots-skel 1.4s linear 3;animation-fill-mode:forwards}"
                   " @keyframes shots-skel{from{background-image:linear-gradient(100deg,#1c2530 40%,#232f3d 50%,#1c2530 60%);background-size:200% 100%;background-position:180% 0}"
                   "80%{background-image:linear-gradient(100deg,#1c2530 40%,#232f3d 50%,#1c2530 60%);background-size:200% 100%;background-position:-20% 0}"
                   "to{background-image:none;background-color:#1c2530}}"
                   " @media(prefers-reduced-motion:reduce){.shot-thumb{animation:none}}")

    # CLAIM-1103 onload kill: the finite sweep (SHOTS_CSS33) is only a
    # fallback now. A delegated hook in the gallery inline IIFE below adds
    # .is-loaded to span.shot-thumb the moment its img fires load (or is
    # already complete with naturalWidth>0 on cached/SPA-swapped renders),
    # and this rule parks the thumb flat immediately instead of waiting out
    # the ~4.2s sweep. Later equal-specificity rule wins; no-JS clients keep
    # the finite sweep. Dependency-free inline CSS only, no remote URLs.
    SHOTS_CSS34 = (" .shot-thumb.is-loaded{animation:none;background:#1c2530;background-image:none}")

    # CLAIM-1104 one-column fill: the CSS22 cols-1 rule caps single-column
    # thumbs at 180px centered, so 1-column frames shrink instead of filling
    # the pool. Same selector, later block wins: cap off, auto margins off.
    # The grid column is already full width and img is width:100% upstream.
    SHOTS_CSS35 = (" body.shots-gallery .cards.cols-1 .shot-thumb{max-width:none;"
                   "margin-left:0;margin-right:0}")

    # CLAIM-1118 tall-frame touch scroll: the whole photo carried
    # touch-action:none (the #shot-frame rule plus the unconditionally
    # applied draw-armed class), so on tall phone screenshots every touch
    # gesture starting on the picture was captured for rect-drawing and the
    # locked page could never scroll. The base frame/img now allow vertical
    # pan + pinch-zoom so scrolls reach the grid scroller (a scroll take-over
    # fires pointercancel, which the draw handler already cleans up);
    # draw-armed restores none + crosshair for annotation. Rect bodies and
    # grips keep none -- small precise targets. On phones (<=720px, where the
    # grid stacks into one scrolling column) the Marks list also unbouds:
    # its 38vh inner scroller + overscroll contain turned every gesture
    # starting on the list into a dead end -- the column could neither
    # continue past the list nor scroll back. Desktop keeps the bounded
    # list (CLAIM-1077 intent). On phones every text-entry control also
    # drops below iOS's 16px focus-zoom threshold (gallery search 11px,
    # toolbar/review/caption/editor inputs 13-14px), so tapping one
    # force-zooms the page. At phone widths all text inputs and textareas
    # floor at 16px -- buttons keep the compact scale. Later cascade wins.
    # Dependency-free inline CSS only, no remote URLs.
    SHOTS_CSS36 = (" #shot-frame{touch-action:pan-y pinch-zoom}"
                   " #shot-frame img{touch-action:pan-y pinch-zoom}"
                   " #shot-frame.draw-armed{touch-action:none}"
                   " #shot-frame.draw-armed img{touch-action:none;cursor:crosshair}"
                   " #draw-toggle[aria-pressed=true]{border-color:#4da3ff;color:#fff}"
                   " @media(max-width:720px){body.shots-view .table-wrap{max-height:none;"
                   "overflow:visible;overscroll-behavior:auto}"
                   " @media(max-width:720px){body.shots-gallery .shots-toolbar input[type=search],"
                   "body.shots-view .shots-toolbar input[type=search],"
                   "body.shots-view .review-side input[type=text],"
                   "body.shots-view .review-side input[type=number],"
                   "body.shots-view .review-side input[name=text],"
                   "body.shots-view .review-side textarea,"
                   "body.shots-view #mark-editor-text,"
                   "body.shots-view #frame-caption{font-size:16px}}")

    # CLAIM-1120 bottom-sheet marks: the Marks table becomes a fixed
    # footer sheet (collapsed to an 82px peek: 47px toggle + 35px identity
    # head; tapping it slides the
    # panel up over the image, which never reserves height for it), and
    # each mark becomes a card -- id + cropped range preview on the
    # left, delete + inline note on the right. Edit buttons and the
    # bottom note editor are gone; card textareas live-save into the
    # same kind=update forms. The frame section goes full width directly
    # under the header toolbar. Dependency-free inline CSS, no remotes.
    SHOTS_CSS37 = (" body.shots-view .review-grid{display:flex;flex-direction:column;overflow-y:auto;overflow-x:hidden;"
                   "padding-bottom:58px}"
                   " body.shots-view .view-toolbar{margin:.2em 0 .4em}"
                   " body.shots-view .review-frame{max-width:100%}"
                   " body.shots-view #shot-frame{margin:0 auto}"
                   " body.shots-view #shot-frame img{width:100%;height:auto;display:block}"
                   " body.shots-view .review-side{order:-1;max-height:none;overflow:visible}"
                   " #marks-sheet{position:fixed;left:0;right:0;bottom:0;z-index:60;"
                   "background:#161d26;border-top:1px solid #2a3542;"
                   "transform:translateY(calc(100% - 47px));transition:transform .25s ease}"
                   " #marks-sheet.open{transform:none}"
                   " #marks-sheet-toggle{display:flex;align-items:center;gap:.6em;width:100%;"
                   "min-height:47px;padding:0 .8em;background:none;border:0;color:#fff;"
                   "font-size:15px;touch-action:pan-y;cursor:pointer}"
                   " #marks-sheet-toggle .sheet-grip{width:36px;height:4px;border-radius:2px;background:#4a586a}"
                   " #marks-sheet-toggle .sheet-chev{margin-left:auto;transition:transform .25s ease}"
                   " #marks-sheet.open .sheet-chev{transform:rotate(180deg)}"
                   " #marks-sheet-panel{max-height:68dvh;overflow-y:auto;overscroll-behavior:contain;"
                   "touch-action:pan-y;padding:.2em .7em .9em}"
                   " #marks-sheet-panel h2{font-size:1em;margin:.4em 0}"
                   " .mark-cards{display:flex;flex-direction:column;gap:.6em}"
                   " .mark-cards .shots-empty{margin:0}"
                   " .mark-card{display:flex;gap:.7em;background:#1c2530;border:1px solid #2a3542;"
                   "border-radius:10px;padding:.6em}"
                   " .mark-card-main{flex:0 0 auto;min-width:0;max-width:45%;display:flex;"
                   "flex-direction:column;gap:.25em}"
                   " .mark-card-main .mark-id{font-weight:700}"
                   " .mark-preview{position:relative;display:block;overflow:hidden;"
                   "background:#0b0f14;border-radius:6px}"
                   " .mark-preview img{position:absolute;max-width:none}"
                   " .mark-geom{font-size:11px;color:#9aa7b4;overflow-wrap:anywhere}"
                   " .mark-card-side{flex:1 1 auto;min-width:0;display:flex;flex-direction:column;gap:.4em}"
                   " .mark-card-side form{margin:0}"
                   " .mark-card-side textarea{width:100%;box-sizing:border-box;min-height:44px;"
                   "font-size:16px;background:#0f141b;color:#e8edf2;border:1px solid #4a586a;border-radius:8px}"
                   " .mark-card-side button,.mark-card-side input[type=submit]{min-height:44px}")

    # CLAIM-1121: gallery thumbs show plain red boxes only. Each rect
    # note renders one server-side .g-rect span with percentage offsets
    # (resolution-independent at any thumb width); pointer-events none so
    # taps fall through to the frame link. No handles, labels, or buttons.
    SHOTS_CSS38 = (" .shot-thumb{position:relative;display:inline-block}"
                   " .g-rect{position:absolute;border:2px solid #e33;box-sizing:border-box;pointer-events:none}")

    SHOTS_CSS39 = (" #shot-frame:not(.locked){touch-action:none}"
                   " #shot-frame:not(.locked) img{touch-action:none;cursor:crosshair}"
                   " #shot-frame.locked{touch-action:pan-y}"
                   " #shot-frame.locked img{touch-action:pan-y;cursor:default}"
                   " #lock-toggle[aria-pressed=true]{border-color:#e33;color:#fff}")

    # CLAIM-1126: frame identity lives in the slide-up head -- the
    # sheet header owns name + Copy id + Lock + Delete, visible in
    # the 82px peek (47px toggle + 35px nowrap head row). The old
    # .side-actions rules stay (harmless) so earlier fences match.
    SHOTS_CSS40 = (" #marks-sheet{transform:translateY(calc(100% - 82px))}"
                   " #marks-sheet-head{display:flex;flex-wrap:nowrap;gap:.4em;align-items:center;"
                   "min-height:35px;padding:0 .8em}"
                   " #marks-sheet-head .frame-name{flex:1 1 auto;min-width:0;font-size:11px;color:#9aa7b4;"
                   "overflow:hidden;text-overflow:ellipsis;white-space:nowrap}"
                   " #marks-sheet-head button{background:#3a4656;color:#fff;border:1px solid #4a586a;"
                   "border-radius:6px}"
                   " #marks-sheet-head .frame-del{position:static;margin:0}")

    # CLAIM-1127: gallery note texts expand in place -- the N-notes
    # affordance is a native <details> disclosure (zero JS, no-JS
    # safe), listing every note text under the frame summary.
    SHOTS_CSS41 = (" .frame-notes{margin:.15em 0 0}"
                   " .frame-notes>summary{cursor:pointer}"
                   " .frame-notes-list{margin:.2em 0;padding-left:1.2em;font-size:11px;color:#e8edf2}"
                   " .frame-notes-list li{margin:.1em 0;overflow-wrap:anywhere}")

    # CLAIM-1129: one-row sheet head -- date + name + Copy + Lock +
    # Delete share a single nowrap line (date pulled down from the
    # details box; name ellipsizes; buttons compact) so the 82px
    # peek holds on phones.
    SHOTS_CSS42 = (" #marks-sheet-head{overflow:hidden}"
                   " #marks-sheet-head .shot-date{flex:0 0 auto;font-size:10px;color:#9aa7b4;white-space:nowrap}"
                   " #marks-sheet-head button{font-size:11px;white-space:nowrap;padding:.15em .45em}"
                   " body.shots-view .review-grid{padding-bottom:84px;margin-top:0;gap:0}"
                   " body.shots-view .view-toolbar{margin:0}"
                   " body.shots-view .review-frame{padding:2px}"
                   " body.shots-view .review-side{position:absolute;width:0;height:0;overflow:hidden;padding:0;margin:0;border:0}")

    # CLAIM-1130: the updated stamp moves into the slide-up sheet panel
    # as its first line (10px muted, nowrap) -- the review top keeps
    # only the sr-only h1, no collapsible block. Appended after
    # SHOTS_CSS42 so every earlier fence matches verbatim.
    SHOTS_CSS43 = (" .sheet-updated{font-size:10px;color:#9aa7b4;white-space:nowrap;margin:.2em 0}")

    # BROKEN-1131: the Lock toggle wired itself with getElementById at
    # parse time, before the footer markup exists on a full load, so the
    # button silently did nothing and touch phones stayed locked (no
    # drag/select). Wiring is now delegated (works pre-DOMContentLoaded)
    # with a ready-state label re-sync; the no-JS draw form keeps
    # margin:0 so the emptied review side collapses to zero height.
    # Appended after SHOTS_CSS43 so every earlier fence matches verbatim.
    SHOTS_CSS44 = (" #draw-form{margin:0}"
                   " .sheet-file{font-size:11px;color:#e8edf2;white-space:nowrap;overflow:hidden;"
                   "text-overflow:ellipsis;margin:.2em 0}")

    # BROKEN-1132: the Delete pill moves off the top of the note box to
    # the card's bottom-right corner. DOM order stays del-form/edit-form
    # (server markup and live __shotsAddRow agree), so the flex column
    # only re-orders visually: note first, Delete last + right-aligned.
    # The 44px touch target is untouched. Appended after SHOTS_CSS44 so
    # every earlier fence matches verbatim.
    SHOTS_CSS45 = (" .mark-card-side .mark-edit{order:1}"
                   " .mark-card-side .mark-del{order:2;align-self:flex-end;margin:0}")

    # CLAIM-1023 SPA shell: sticky toolbar (Gallery tab + live filter) plus
    # a delegated navigator. Same-server /shots links swap only
    # <main id=shots-app> via fetch, history.pushState keeps the URL, and
    # popstate re-fetches. Swapped inline scripts are re-executed so mark
    # tools rewire after a swap; with JS disabled the plain links and forms
    # still full-render server-side. No remote URLs anywhere here.
    # Single source of truth for the Copy-id clipboard prompt, shared with
    # viewer/index.html + viewer/viewer_native.js via viewer/shots_copy.js.
    with open(os.path.join(REPO, "viewer", "shots_copy.js"), "r", encoding="utf-8") as _f:
        _SHOTS_COPY_JS = _f.read().strip()

    SHOTS_SPA_JS = ('<script>(function(){'
                    'var app=document.getElementById("shots-app");if(!app)return;'
                    + _SHOTS_COPY_JS +
                    'function wireFilter(){var f=document.getElementById("shots-filter");'
                    'if(!f||f.__wired)return;f.__wired=1;'
                    'f.addEventListener("input",function(){'
                    'var q=(f.value||"").toLowerCase();'
                    'var cards=document.querySelectorAll("#shots-app .thumb");'
                    'var shown=0;'
                    'for(var i=0;i<cards.length;i++){'
                    'var hit=cards[i].textContent.toLowerCase().indexOf(q)>=0;'
                    'cards[i].style.display=hit?"":"none";if(hit)shown++;}'
                    'var nm=document.getElementById("shots-nomatch");'
                    'if(nm)nm.hidden=!(cards.length>0&&shown===0);});'
                    'f.addEventListener("keydown",function(ev){'
                    'if(!ev||ev.key!=="Enter")return;'
                    'var q=(f.value||"").toLowerCase();if(!q)return;'
                    'if(ev.preventDefault)ev.preventDefault();'
                    'function go(h){if(window.__shotsGo)window.__shotsGo(h);else location.href=h;}'
                    'var cards2=document.querySelectorAll("#shots-app .thumb");'
                    'for(var j=0;j<cards2.length;j++){'
                    'var a=cards2[j].querySelector("a");'
                    'var t=(cards2[j].textContent||"").toLowerCase();'
                    'if(t.indexOf(q)>=0&&a&&a.getAttribute("href")){go(a.getAttribute("href"));return;}}'
                    'if(!window.fetch)return;'
                    'fetch("/api/shots").then(function(r){return r.json();}).then(function(d){'
                    'var s=(d&&(d.shots||d))||[];'
                    'for(var k=0;k<s.length;k++){var m2=String(s[k].img||s[k]);'
                    'if(m2.toLowerCase().indexOf(q)>=0){go("/shots/view?img="+encodeURIComponent(m2));return;}}'
                    'var ne=document.getElementById("shots-nomatch");if(ne)ne.hidden=false;});});}'
                    'wireFilter();'
                    'function swapDoc(t){'
                    'var cv=((document.querySelector("style")||{}).textContent||"");'
                    'var cm=cv.match(/shots-css:(\\d+)/);var nm=(t.match(/shots-css:(\\d+)/)||[])[1];'
                    'if(nm&&cm&&cm[1]&&nm!==cm[1])return false;'
                    'var m=t.match(/<main id="shots-app">([\\s\\S]*)<\\/main>/);'
                    'if(!m)return false;app.innerHTML=m[1];wireFilter();' 'var bm=t.match(/<body class="([^"]*)">/);if(bm&&bm[1])document.body.className=bm[1];' 'var tm=t.match(/<span class=shots-title>([\\s\\S]*?)<\\/span>/);if(tm){var st=document.querySelector(".shots-toolbar .shots-title");if(st)st.innerHTML=tm[1];}'
                    'var sc=app.querySelectorAll("script");'
                    'for(var k=0;k<sc.length;k++){var ns=document.createElement("script");'
                    'ns.textContent=sc[k].textContent;document.body.appendChild(ns);'
                    'ns.parentNode.removeChild(ns);}'
                    'var ti=t.indexOf("<title>");'
                    'if(ti>=0){var tj=t.indexOf("</title>",ti);'
                    'if(tj>ti)document.title=t.substring(ti+7,tj);}'
                    'app.classList.remove("shots-swap-enter");void app.offsetWidth;'
                    'app.classList.add("shots-swap-enter");'
                    'var h=app.querySelector("h1");'
                    'if(h){h.setAttribute("tabindex","-1");'
                    'try{h.focus({preventScroll:true});}catch(_){try{h.focus();}catch(_2){}}}'
                    'app.removeAttribute("aria-busy");return true;}'
                    'document.addEventListener("click",function(e){'
                    'if(e.metaKey||e.ctrlKey||e.shiftKey)return;'
                    'var a=e.target&&e.target.closest?e.target.closest("a[data-spa]"):null;'
                    'if(!a)return;var href=a.getAttribute("href");'
                    'if(!href||href.indexOf("/shots")!==0)return;'
                     'e.preventDefault();window.__shotsGo(href);});'
                     'window.__shotsGo=function(href){'
                     'app.setAttribute("aria-busy","true");'
                     'fetch(href,{headers:{"X-SPA":"1"}}).then(function(r){return r.text();})'
                     '.then(function(t){if(swapDoc(t)){history.pushState({spa:1},"",href);}else{location.href=href;}})'
                     '.catch(function(){location.href=href;});};'
                    'window.addEventListener("popstate",function(){'
                    'app.setAttribute("aria-busy","true");'
                    'fetch(location.href,{headers:{"X-SPA":"1"}}).then(function(r){return r.text();})'
                    '.then(function(t){if(!swapDoc(t))location.reload();})'
                    '.catch(function(){location.reload();});});'
                    '})();</script>')

    def _shots_page(self, title, body, crumb=None, cls=""):
        shell = ("<header class=shots-toolbar>"
                 '<a href="/viewer/" title="Back to 3D Viewer">3D</a>'
                 '<a data-spa data-spa-tab href="/shots/">Frames</a>'
                 '<span class=shots-title>%s</span>'
                 '<input id=shots-filter type=search placeholder="filter frames..." list=shots-frames autocomplete=off>'
                 '<a href="/api/shots">JSON</a><button type=button id=shots-help aria-haspopup=dialog>?</button></header>'
                 '<main id="shots-app">%s</main>') % (html.escape(crumb if crumb is not None else title), body)
        doc = ("<!DOCTYPE html><html><head><meta charset=utf-8>"
               "<meta name=viewport content=\"width=device-width,initial-scale=1\">"
               "<title>%s</title>"
               '<style>/*shots-css:%d*/%s</style></head><body class="%s">%s%s</body></html>') % (
                   html.escape(title), self.SHOTS_CSS_VER, self.SHOTS_CSS + self.SHOTS_CSS2 + self.SHOTS_CSS3 + self.SHOTS_CSS4 + self.SHOTS_CSS5 + self.SHOTS_CSS6 + self.SHOTS_CSS7 + self.SHOTS_CSS8 + self.SHOTS_CSS9 + self.SHOTS_CSS10 + self.SHOTS_CSS11 + self.SHOTS_CSS12 + self.SHOTS_CSS13 + self.SHOTS_CSS14 + self.SHOTS_CSS15 + self.SHOTS_CSS16 + self.SHOTS_CSS17 + self.SHOTS_CSS18 + self.SHOTS_CSS19 + self.SHOTS_CSS20 + self.SHOTS_CSS21 + self.SHOTS_CSS22 + self.SHOTS_CSS23 + self.SHOTS_CSS24 + self.SHOTS_CSS25 + self.SHOTS_CSS26 + self.SHOTS_CSS27 + self.SHOTS_CSS28 + self.SHOTS_CSS29 + self.SHOTS_CSS30 + self.SHOTS_CSS31 + self.SHOTS_CSS32 + self.SHOTS_CSS33 + self.SHOTS_CSS34 + self.SHOTS_CSS35 + self.SHOTS_CSS36 + self.SHOTS_CSS37 + self.SHOTS_CSS38 + self.SHOTS_CSS39 + self.SHOTS_CSS40 + self.SHOTS_CSS41 + self.SHOTS_CSS42 + self.SHOTS_CSS43 + self.SHOTS_CSS44 + self.SHOTS_CSS45, cls, shell, self.SHOTS_SPA_JS)
        raw = doc.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        # CLAIM-1152: the shell inlines ~45 CSS blobs + the SPA script
        # (100s of KB); gzip it like every other text asset when accepted.
        if _accepts_gzip(self.headers):
            raw = _gzip_result_payload(raw)
            self.send_header("Content-Encoding", "gzip")
            self.send_header("Vary", "Accept-Encoding")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(raw)

    def _shots_gallery(self):
        items = shots_list()
        cards = []
        for it in items:
            # CLAIM-1020: the readonly id input is gone — a Copy id button
            # (clipboard API + textarea fallback, one delegated listener at
            # the bottom of the page) plus a per-card Delete form reusing
            # POST /shots/delete with the same two-step arm as the view page.
            # CLAIM-1023: cards carry a server-rendered capture date line
            # (shot_stamp_label) and data-spa links for swap navigation.
            stamp = shot_stamp_label(it["img"], os.path.getmtime(
                os.path.join(SHOTS_IMG_DIR, it["img"])))
            _ns = read_shot_notes(it["img"])
            gb = []
            if it["w"] > 0 and it["h"] > 0:
                for _n in _ns:
                    if _n.get("kind") == "rect":
                        gb.append('<span class=g-rect style="left:%.2f%%;top:%.2f%%;width:%.2f%%;height:%.2f%%"></span>' % (_n["x0"] * 100.0 / it["w"], _n["y0"] * 100.0 / it["h"], (_n["x1"] - _n["x0"]) * 100.0 / it["w"], (_n["y1"] - _n["y0"]) * 100.0 / it["h"]))
            gb = "".join(gb)
            tls = "".join(
                '<li>#%d \u2014 %s</li>' % (_n.get("id", 0),
                    html.escape(str(_n.get("text", ""))))
                for _n in _ns if _n.get("text"))
            cards.append(
                '<div class=thumb><a data-spa class=shot-link href="/shots/view?img=%s">'
                '<span class=shot-thumb>'
                '<img src="/tools/shots/img/%s" width="320" alt="%s" loading="eager" decoding="async">%s</span></a>'
                '<div class=shot-meta><a data-spa href="/shots/view?img=%s">%s</a> '
                '<span class=shot-date>%s</span> '
                '<details class=frame-notes><summary class=shot-dims>%dx%d px, %d notes</summary>'
                '<ul class=frame-notes-list>%s</ul></details></div>'
                '<div class=card-actions>'
                '<button type=button data-copy="%s" title="copies the frame filename id">Copy id</button> '
                '<form action="/shots/delete" method="post" '
                'style="display:inline;margin:0">'
                '<input type=hidden name=img value="%s">'
            # CLAIM-1021: two-step delete — first tap arms the button
            # ("Sure?" on red), second tap submits. No native confirm
            # dialog (blocked/awkward in phone webviews); arming one card
            # disarms the others, and an unconfirmed arm relaxes after 3s.
                '<button type=button data-del>Delete</button></form>'
                '</div></div>' % (
                    html.escape(it["img"], quote=True), html.escape(it["img"], quote=True),
                    html.escape(it["img"]), gb, html.escape(it["img"], quote=True),
                    html.escape(it["img"]), html.escape(stamp),
                    it["w"], it["h"], it["notes"], tls,
                    html.escape(it["img"]), html.escape(it["img"], quote=True)))
        # CLAIM-1087: native autocomplete for the toolbar filter — one
        # <option> per frame id; no JS, works with the existing wireFilter.
        opts = "".join('<option value="%s">' % html.escape(it["img"], quote=True) for it in items)
        body = ("<div class=shots-bar>"
                "<p class=shots-count>%d frames · tap one to comment</p>"
                                '<form action="/shots/upload" method="post" enctype="multipart/form-data">'
                '<label class=shots-pick>Choose frame<input type=file name=shot accept="image/png,image/jpeg" hidden onchange="this.files[0]&&(shotsfile.textContent=this.files[0].name,this.form.submit())"></label> '
                '<span class=shots-file id=shotsfile>no file chosen</span> '
                '<input type=submit value=Upload></form> '
                ''
                 '<label class=cols-ctl>Columns per row <input type=range id=shots-cols min=1 max=4 step=1 value=1> <output id=shots-cols-n>1</output></label>'
                '</div>'
                '<div class=cards>%s</div>'
                '<datalist id=shots-frames>%s</datalist>'
                '<p class=shots-empty id=shots-nomatch hidden>no frames match this filter</p>'
                '<dialog id=shots-help-dlg><h2>Frames help</h2>'
                '<p>A frame is one captured picture. Tap a frame to open it, add a note, and draw rectangles.</p>'
                '<p>Marks store sidecar pixel coordinates in natural pixels. The frame list is JSON at <a href="/api/shots">/api/shots</a>.</p>'
                '<p>The Columns per row slider sets how many cards fit across the grid.</p>'
                '<button type=button id=shots-help-close>Close</button></dialog>'
                '<script>(function(){'
                'var btn=document.getElementById("shots-help");'
                'if(btn&&!btn.__helpWired){btn.__helpWired=1;'
                'btn.addEventListener("click",function(){'
                'var d0=document.getElementById("shots-help-dlg");if(!d0)return;'
                'if(d0.showModal){try{d0.showModal();}catch(_){d0.setAttribute("open","");}}'
                'else{d0.setAttribute("open","");}});}'
                'var dlg=document.getElementById("shots-help-dlg");'
                'if(dlg&&!dlg.__wired){dlg.__wired=1;'
                'var c=dlg.querySelector("#shots-help-close");'
                'if(c){c.addEventListener("click",function(){'
                'if(dlg.close)dlg.close();else dlg.removeAttribute("open");});}'
                'dlg.addEventListener("click",function(e){'
                'if(e.target===dlg){if(dlg.close)dlg.close();else dlg.removeAttribute("open");}});}'
                '})();</script>'
                '<script>(function(){if(window.__shotsDel)return;window.__shotsDel=1;'
                'document.addEventListener("click",function(e){'
                'var d=e.target&&e.target.closest?e.target.closest("[data-del]"):null;'
                'if(d){if(d.classList.contains("del-armed")){'
'var f=d.closest?d.closest("form"):null;'
'if(f&&window.fetch&&window.FormData){'
'fetch(f.action,{method:"POST",body:new FormData(f),'
'headers:{"X-Requested-With":"fetch"}})'
'.then(function(r){return r.json();}).then(function(del){'
'if(del&&del.ok)__shotsCardGone(f);else f.submit();})'
'.catch(function(){f.submit();});}'
'else if(f)f.submit();}else{'
                'var o=document.querySelectorAll("[data-del].del-armed");'
                'for(var k=0;k<o.length;k++){o[k].classList.remove("del-armed");o[k].textContent="Delete";}'
                'd.classList.add("del-armed");d.textContent="Sure?";'
                'setTimeout(function(){d.classList.remove("del-armed");d.textContent="Delete";},3000);}'
                'return;}'
                'var b=e.target&&e.target.closest?e.target.closest("[data-copy]"):null;'
                'if(!b)return;var t=(window.__shotsCopyText?window.__shotsCopyText(b.getAttribute("data-copy")):b.getAttribute("data-copy"));'
                'function done(){b.textContent="Copied";'
                'setTimeout(function(){b.textContent="Copy id";},1200);}'
                'function fb(){var ta=document.createElement("textarea");ta.value=t;'
                'document.body.appendChild(ta);ta.select();'
                'try{document.execCommand("copy");done();}catch(_){}'
                'if(ta.parentNode)ta.parentNode.removeChild(ta);}'
                'if(navigator.clipboard&&navigator.clipboard.writeText){'
                'navigator.clipboard.writeText(t).then(done,function(){fb();});}'
                'else{fb();}});'
'window.__shotsCardGone=function(f){'
'var card=f.closest?f.closest(".thumb"):null;'
'if(!card){location.reload();return;}'
'var rm=function(){'
'var cards=card.parentNode;'
'if(card.parentNode)card.parentNode.removeChild(card);'
'if(cards){var left=cards.querySelectorAll(\".thumb\").length;'
'var ps=document.querySelectorAll(\"#shots-app p\");'
'for(var k=0;k<ps.length;k++){var t=ps[k].textContent||\"\";'
'if(/^\\d+ frames/.test(t))'
'ps[k].textContent=t.replace(/^\\d+/,String(left));}'
'if(left===0){var em=document.createElement(\"p\");'
'em.className=\"shots-empty\";'
'em.textContent=\"no frames yet \u2014 upload a frame above\";'
'cards.parentNode.appendChild(em);}}};'
'var reduce=window.matchMedia&&window.matchMedia(\"(prefers-reduced-motion: reduce)\").matches;'
'var h=card.offsetHeight||0;'
'if(reduce||!h||!window.setTimeout){rm();return;}'
'card.style.maxHeight=h+\"px\";'
'void card.offsetWidth;'
'card.classList.add(\"leaving\");'
'window.setTimeout(rm,200);};'
'var up=document.querySelector(\"form[action=\\\"/shots/upload\\\"]\");'
'if(up&&!up.__wired){up.__wired=1;'
'up.addEventListener(\"submit\",function(ev){'
'if(!window.fetch||!window.FormData)return;'
'ev.preventDefault();'
'fetch(up.action,{method:\"POST\",body:new FormData(up),'
'headers:{\"Accept\":\"application/json\"}})'
'.then(function(r){return r.json();}).then(function(d){'
'if(d&&d.img){var href=\"/shots/view?img=\"+encodeURIComponent(d.img);'
'if(window.__shotsGo)window.__shotsGo(href);else location.href=href;}'
'else up.submit();}).catch(function(){up.submit();});});}'
 'var cg=document.querySelector(\"div.cards\");var cs=document.getElementById?document.getElementById(\"shots-cols\"):null;'
                 'var cn=document.getElementById?document.getElementById(\"shots-cols-n\"):null;'
                 'function colsApply(v){v=Math.max(1,Math.min(4,parseInt(v,10)||1));'
                 'if(cg)cg.style.gridTemplateColumns=\"repeat(\"+v+\",minmax(0,1fr))\";'
                  'if(cg&&cg.classList)cg.classList.toggle(\"cols-1\",v===1);'
                 'if(cs)cs.value=v;if(cn)cn.textContent=v;'
                 'try{if(window.localStorage)window.localStorage.setItem(\"__shotsCols\",String(v));}catch(_){}return v;}'
                 'var cv=1;try{if(window.localStorage)cv=parseInt(window.localStorage.getItem(\"__shotsCols\"),10)||1;}catch(_){cv=1;}'
                 'colsApply(cv);'
                 'if(cs&&cs.addEventListener)cs.addEventListener(\"input\",function(){colsApply(cs.value);});'
                 'var ti=document.querySelectorAll(\"span.shot-thumb img\");'
                 'for(var k=0;k<ti.length;k++){(function(im){'
                 'function done(){if(im.parentNode&&im.parentNode.classList)im.parentNode.classList.add(\"is-loaded\");}'
                 'if(im.complete&&im.naturalWidth>0){done();}'
                 'else if(im.addEventListener){im.addEventListener(\"load\",done);}})(ti[k]);}'
                 '})();</script>') % (
                    len(items), "\n".join(cards) if cards else "<p class=shots-empty><i>no frames yet — upload a frame above</i></p>", opts)
        self._shots_page("shots", body, cls="shots-gallery")

    def _shots_view(self, img, edit=None):
        p = os.path.join(SHOTS_IMG_DIR, img)
        if not os.path.isfile(p):
            return self._json(404, {"error": "unknown shot: " + img})
        w, h = image_dims(p)
        if w <= 0:
            return self._json(500, {"error": "unreadable image"})
        dw = min(w, SHOTS_DISPLAY_W)
        s = dw / w  # display px per natural px (e.g. w=1920, dw=960 -> s=0.5);
        # drag math inverts it: nat = round(disp / s), clamped to the frame
        # (e.g. a 100 display-px drag at s=0.5 -> round(100/0.5) = 200 nat px).
        # Rects smaller than 2 natural px are rejected server-side.
        notes = read_shot_notes(img)
        try:
            edit_id = int(edit)
        except (TypeError, ValueError):
            edit_id = None
        if edit_id not in set(n.get("id") for n in notes):
            edit_id = None
        enote = next((n for n in notes if n.get("id") == edit_id), None)
        sheet_open = " class=open" if edit_id is not None else ""
        sheet_aria = "true" if edit_id is not None else "false"
        overlay, cards = [], []
        for n in notes:
            if n.get("kind") == "rect":
                x0, y0 = n["x0"] * s, n["y0"] * s
                rw, rh = max(1, (n["x1"] - n["x0"]) * s), max(1, (n["y1"] - n["y0"]) * s)
                # CLAIM-1023: the rect body drag-moves; one grip per entry in
                # SHOTS_HANDLES drag-reshapes (corners pull two axes).
                grips = "".join(
                    '<span class=handle data-h="%s" data-id="%d"></span>' % (hd, n.get("id", 0))
                    for hd in SHOTS_HANDLES)
                xmark = (('<form class=mark-x action="/shots/annotate" method="post"'
                          ' style="left:%.1fpx;top:%.1fpx">'
                          '<input type=hidden name=img value="%s">'
                          '<input type=hidden name=kind value=delete>'
                          '<input type=hidden name=id value="%d">'
                          '<button type=button data-del aria-label="delete mark #%d">' + SHOTS_TRASH_SVG + '</button></form>') % (
                             max(0, x0 + rw - 14), y0 + 2, html.escape(img, quote=True),
                             n.get("id", 0), n.get("id", 0)))
                overlay.append('<div class=rect data-id="%d" style="left:%.1fpx;top:%.1fpx;width:%.1fpx;height:%.1fpx">%s</div>'
                               '<div class=lbl data-lbl="%d"'
                               ' style="left:%.1fpx;top:%.1fpx">#%d</div>%s' % (
                                   n.get("id", 0), x0, y0, rw, rh, grips, n.get("id", 0),
                                   x0 + 2, y0 + 2, n.get("id", 0), xmark))
                cards.append(self._shots_card(img, n, w, h))
            else:
                cards.append(self._shots_card(img, n, w, h))
        # CLAIM-1023: the capture date is gallery-only now (BROKEN-1131
        # drops the view head date + name; identity lives in the panel).
        # CLAIM-1087: the latest update date (image mtime vs notes sidecar
        # mtime) renders as the sheet panel first line so a glance proves
        # the deploy is live. CLAIM-1098: the toolbar crumb is the short
        # shared "review" title (gallery shows "shots") — one _shots_page
        # shell, same row. CLAIM-1130: no top details block; the review
        # side keeps only the sr-only h1, hint + JSON ride in the panel.
        latest = os.path.getmtime(p)
        try:
            latest = max(latest, os.path.getmtime(os.path.join(SHOTS_NOTES_DIR, img + ".json")))
        except OSError:
            pass
        upd = shot_stamp_label("", latest)
        sheet_upd = ('<p class=sheet-updated>updated %s</p>' % html.escape(upd)) if upd else ''
        sheet_file = ('<p class=sheet-file>%s</p>' % html.escape(img))
        hint_html = ('<p class=shots-hint>Tap the Marks bar below to slide up the notes. Drag a rectangle on the picture (tap Lock in the Marks bar first to unlock on touch screens); tap ? for help.</p>')
        json_html = ('<p>JSON: <a href="/api/shots/notes?img=%s">/api/shots/notes</a></p>' % html.escape(img, quote=True))
        crumb = "review"
        body = ('<dialog id=shots-help-dlg><h2>Frame help</h2>'
                '<p>natural %dx%d px, shown up to %d px wide (fits screen; scale %.4f). '
                'Rectangle coordinates below are natural pixels. '
                'JSON: <a href="/api/shots/notes?img=%s">/api/shots/notes</a></p>'
                '<p>Drag a rectangle around the spot on the picture, then write its note in the card below -- tap the Marks bar to slide the list up; notes save as you type. '
                'drag a body to move it or its 8 edge and corner grips to reshape; '
                'changes save on release, instantly, with no page reload. '
                 'On touch screens the picture is locked -- tap Lock in the Marks bar below the picture to unlock and annotate, tap it again to lock. '
                'Tap Delete twice on its card to delete it. Tapping a rectangle selects it and opens its note for editing. '
                'The frame id is the image filename shown at the top of the Marks panel — use it in ?img= links.</p>'
                '<button type=button id=shots-help-close>Close</button></dialog>'
                '<div class=review-grid><section class=review-frame>'
                '<div class=frame id="shot-frame" data-s="%.4f" data-w="%d" data-h="%d" style="width:%dpx">'
                '<img id="shot-img" src="/tools/shots/img/%s" width="%d" alt="%s">%s</div>'
                '</section><section class=review-side>'
                '<h1 tabindex=-1 id=shots-heading>%s</h1>'
                '<form id=draw-form action="/shots/annotate" method="post">'
                '<input type=hidden name=img value="%s">'
                '<input type=hidden name=kind value=rectbox>'
                '<input type=hidden name=x0 id=draw-x0>'
                '<input type=hidden name=y0 id=draw-y0>'
                '<input type=hidden name=x1 id=draw-x1>'
                '<input type=hidden name=y1 id=draw-y1>'
                '<input type=hidden name=text id=draw-text>'
                '</form>'
                '<script>(function(){'
                'var btn=document.getElementById("shots-help");'
                'if(btn&&!btn.__helpWired){btn.__helpWired=1;'
                'btn.addEventListener("click",function(){'
                'var d0=document.getElementById("shots-help-dlg");if(!d0)return;'
                'if(d0.showModal){try{d0.showModal();}catch(_){d0.setAttribute("open","");}}'
                'else{d0.setAttribute("open","");}});}'
                'var dlg=document.getElementById("shots-help-dlg");'
                'if(dlg&&!dlg.__wired){dlg.__wired=1;'
                'var c=dlg.querySelector("#shots-help-close");'
                'if(c){c.addEventListener("click",function(){'
                'if(dlg.close)dlg.close();else dlg.removeAttribute("open");});}'
                'dlg.addEventListener("click",function(e){'
                'if(e.target===dlg){if(dlg.close)dlg.close();else dlg.removeAttribute("open");}});}'
                '})();</script>'
                '<script>(function(){'
'if(window.__shotsErrLog)return;window.__shotsErrLog=1;'
'window.addEventListener("error",function(e){'
'try{var o={page:"shots-view",'
'msg:String((e&&e.message)||((e&&e.error&&e.error.message)||"err")).slice(0,300),'
'file:String((e&&e.filename)||"").slice(-160),'
'line:(e&&e.lineno)||0,col:(e&&e.colno)||0};'
'if(window.fetch)fetch("/api/log",{method:"POST",'
'headers:{"Content-Type":"application/json"},body:JSON.stringify(o)});'
'}catch(_){}});'
'window.addEventListener("unhandledrejection",function(e){'
'try{var r=(e&&e.reason)||"rejection";'
'var o2={page:"shots-view",'
'msg:String((r&&r.message)||r).slice(0,300),'
'file:"promise",line:0,col:0};'
'if(window.fetch)fetch("/api/log",{method:"POST",'
'headers:{"Content-Type":"application/json"},body:JSON.stringify(o2)});'
'}catch(_){}});'
'})();</script>'
'<script>(function(){'
'if(window.__shotsLive)return;window.__shotsLive=1;'
'function frm(){return document.getElementById("shot-frame");}'
'function scale(){var fr=frm();if(!fr)return 1;'
'var W=parseInt(fr.getAttribute("data-w"),10)||0;'
'var r=(fr.getBoundingClientRect&&fr.getBoundingClientRect())||null;'
'if(r&&r.width&&W>0)return r.width/W;'
'return parseFloat(fr.getAttribute("data-s"))||1;}'
'function el(tag,cls,txt){var e=document.createElement(tag);if(cls)e.className=cls;'
'if(txt!==undefined&&txt!==null)e.textContent=txt;return e;}'
'function hidden(f,n,v){var i=document.createElement("input");i.type="hidden";'
'i.name=n;i.value=v;f.appendChild(i);return i;}'
'function postLive(form,ok){'
'if(!window.fetch){form.submit();return;}'
'fetch(form.action,{method:"POST",body:new FormData(form),'
'headers:{"X-Requested-With":"fetch"}})'
'.then(function(r){return r.json();}).then(function(d){ok(d);})'
'.catch(function(){ok(null);});}'
'function shotsH(){var hs=document.querySelectorAll("h2");'
'for(var k=0;k<hs.length;k++){var t=hs[k].textContent||"";'
'if(t.indexOf("Marks (")===0)return hs[k];}return null;}'
'window.__shotsCount=function(){var h=shotsH();'
'var n=document.querySelectorAll("form[data-edit]").length;'
'if(h)h.textContent="Marks ("+n+")";'
'var lb=document.getElementById("marks-sheet-label");if(lb)lb.textContent="Marks ("+n+")";'
'var mc=document.querySelector(".mark-cards");if(!mc)return;'
'var emp=mc.querySelector("p.shots-empty");'
'if(n===0&&!emp){var p=el("p","shots-empty");p.appendChild(el("i",null,"none yet"));mc.appendChild(p);}};'
'window.__shotsOverlay=function(img,d){'
'var fr=frm();if(!fr)return null;var s=scale();'
'var x0=d.x0*s,y0=d.y0*s,rw=Math.max(1,(d.x1-d.x0)*s),rh=Math.max(1,(d.y1-d.y0)*s);'
'var rc=el("div","rect");rc.setAttribute("data-id",d.id);'
'rc.style.left=x0+"px";rc.style.top=y0+"px";'
'rc.style.width=rw+"px";rc.style.height=rh+"px";'
'var hs=["nw","n","ne","e","se","s","sw","w"];'
'for(var k=0;k<hs.length;k++){var g=el("span","handle");'
'g.setAttribute("data-h",hs[k]);g.setAttribute("data-id",d.id);rc.appendChild(g);}'
'var lb=el("div","lbl","#"+d.id);lb.setAttribute("data-lbl",d.id);'
'lb.style.left=(x0+2)+"px";lb.style.top=(y0+2)+"px";'
'var xf=document.createElement("form");xf.className="mark-x";'
'xf.action="/shots/annotate";xf.method="post";'
'xf.style.left=Math.max(0,x0+rw-14)+"px";xf.style.top=(y0+2)+"px";'
'hidden(xf,"img",img);hidden(xf,"kind","delete");hidden(xf,"id",d.id);'
'var xb=document.createElement("button");xb.type="button";'
'xb.setAttribute("data-del","");xb.setAttribute("aria-label","delete mark #"+d.id);'
'xb.innerHTML="<svg viewBox=\'0 0 16 16\' width=\'9\' height=\'9\' aria-hidden=\'true\'><path d=\'M2.5 4h11M6.5 4V2.5h3V4M4 4l.8 9.2a1 1 0 0 0 1 .8h4.4a1 1 0 0 0 1-.8L12 4M6.8 6.8v3.6M9.2 6.8v3.6\' fill=\'none\' stroke=\'currentColor\' stroke-width=\'1.5\' stroke-linecap=\'round\' stroke-linejoin=\'round\'/></svg>";xf.appendChild(xb);'
'fr.appendChild(rc);fr.appendChild(lb);fr.appendChild(xf);return rc;};'
'window.__shotsPrevSync=function(card){'
'if(!card)return;'
'var W=parseInt(card.getAttribute("data-w"),10)||0;'
'var H=parseInt(card.getAttribute("data-h"),10)||0;'
'if(W<=0)W=1;if(H<=0)H=1;'
'var f=card.querySelector("form[data-edit]");'
'var q=function(n){return f?f.querySelector("input[name="+n+"]"):null;};'
'var e0=q("x0"),hasGeom=!!(e0&&f);'
'var g0=q("y0"),g1=q("x1"),g2=q("y1");'
'var px0=hasGeom?(parseInt(e0.value,10)||0):0;'
'var py0=hasGeom?(parseInt((g0||{}).value,10)||0):0;'
'var px1=hasGeom?(parseInt((g1||{}).value,10)||0):W;'
'var py1=hasGeom?(parseInt((g2||{}).value,10)||0):H;'
'var prw=Math.max(1,px1-px0),prh=Math.max(1,py1-py0);'
'var sc=Math.min(120/prw,88/prh);'
'var pv=card.querySelector(".mark-preview");'
'if(pv){pv.style.width=(prw*sc)+"px";pv.style.height=(prh*sc)+"px";'
'var im=pv.querySelector("img");'
'if(im){im.style.width=(W*sc)+"px";im.style.height=(H*sc)+"px";'
'im.style.left=(-px0*sc)+"px";im.style.top=(-py0*sc)+"px";}}};'
'window.__shotsAddRow=function(img,d){'
'var mc=document.querySelector(".mark-cards");if(!mc)return null;'
'var emp=mc.querySelector("p.shots-empty");if(emp&&emp.parentNode)emp.parentNode.removeChild(emp);'
'var fr0=document.getElementById("shot-frame");'
'var W=fr0?(parseInt(fr0.getAttribute("data-w"),10)||0):0;'
'var H=fr0?(parseInt(fr0.getAttribute("data-h"),10)||0):0;'
'if(W<=0)W=1;if(H<=0)H=1;'
'var rect=d.kind==="rect";'
'var card=document.createElement("article");card.className="mark-card";'
'card.setAttribute("id","mark-"+d.id);card.setAttribute("data-id",d.id);'
'card.setAttribute("data-w",W);card.setAttribute("data-h",H);'
'var main=el("div","mark-card-main");'
'main.appendChild(el("span","mark-id","#"+d.id+(rect?" rect":" note")));'
'var px0=rect?d.x0:0,py0=rect?d.y0:0;'
'var prw=rect?Math.max(1,d.x1-d.x0):W,prh=rect?Math.max(1,d.y1-d.y0):H;'
'var sc=Math.min(120/prw,88/prh);'
'var pv=el("span","mark-preview");'
'pv.style.width=(prw*sc)+"px";pv.style.height=(prh*sc)+"px";'
'var pim=document.createElement("img");pim.setAttribute("alt","");'
'pim.src="/tools/shots/img/"+encodeURIComponent(img);'
'pim.style.width=(W*sc)+"px";pim.style.height=(H*sc)+"px";'
'pim.style.left=(-px0*sc)+"px";pim.style.top=(-py0*sc)+"px";'
'pv.appendChild(pim);main.appendChild(pv);'
'if(rect)main.appendChild(el("span","mark-geom","("+d.x0+","+d.y0+")-("+d.x1+","+d.y1+") px"));'
'else main.appendChild(el("span","mark-geom",""));'
'card.appendChild(main);'
'var side=el("div","mark-card-side");'
'var df=document.createElement("form");df.className="mark-del";df.action="/shots/annotate";df.method="post";df.style.margin="0";'
'hidden(df,"img",img);hidden(df,"kind","delete");hidden(df,"id",d.id);'
'var db=document.createElement("button");db.type="button";db.setAttribute("data-del","");'
'db.setAttribute("aria-label","delete mark #"+d.id);db.textContent="Delete";df.appendChild(db);side.appendChild(df);'
'var ef=document.createElement("form");ef.className="mark-edit";ef.action="/shots/annotate";ef.method="post";ef.setAttribute("data-edit",d.id);ef.style.margin="0";'
'hidden(ef,"img",img);hidden(ef,"kind","update");hidden(ef,"id",d.id);'
'if(rect){hidden(ef,"x0",d.x0);hidden(ef,"y0",d.y0);hidden(ef,"x1",d.x1);hidden(ef,"y1",d.y1);}'
'var ta=document.createElement("textarea");ta.name="text";ta.setAttribute("rows","2");'
'ta.setAttribute("aria-label","note for mark #"+d.id);ta.value=d.text||"";ef.appendChild(ta);side.appendChild(ef);'
'card.appendChild(side);mc.appendChild(card);return card;};'
'window.__shotsClearMarks=function(){'
'var fr=frm();'
'if(fr){var parts=[".rect[data-id]",".lbl[data-lbl]","form.mark-x"];'
'for(var k=0;k<parts.length;k++){var rs=fr.querySelectorAll(parts[k]);'
'for(var i=rs.length-1;i>=0;i--)rs[i].parentNode.removeChild(rs[i]);}}'
'var es=document.querySelectorAll("form[data-edit]");'
'for(var j=es.length-1;j>=0;j--){var card=es[j].closest?es[j].closest("article.mark-card"):null;'
'var dead=card||es[j];if(dead.parentNode)dead.parentNode.removeChild(dead);}};'
'window.__shotsShowAll=function(img){'
'if(!window.fetch){location.reload();return null;}'
'return fetch("/api/shots/notes?img="+encodeURIComponent(img),'
'{headers:{"X-Requested-With":"fetch"}})'
'.then(function(r){return r.json();}).then(function(d){'
'__shotsClearMarks();'
'var ns=(d&&d.notes)||[];'
'for(var k=0;k<ns.length;k++){var n=ns[k];'
'var rect=n.kind==="rect";'
'var rec={id:n.id,kind:n.kind,x0:n.x0,y0:n.y0,x1:n.x1,y1:n.y1,text:n.text||""};'
'if(rect)__shotsOverlay(img,n);'
'__shotsAddRow(img,rec);}'
'__shotsCount();}).catch(function(){var fr=frm();if(fr)fr.setAttribute("data-sync","stale");});};'
'function editF(id){return document.querySelector(\'form[data-edit="\'+id+\'"]\');}'
'window.__shotsUpsertOne=function(img,d){'
'var id=d.id;var g=(d.geom!==undefined&&d.geom!==null)?d.geom:null;'
'var gx=g?g.x0:((d.x0!==undefined)?d.x0:0);'
'var gy=g?g.y0:((d.y0!==undefined)?d.y0:0);'
'var gx1=g?g.x1:((d.x1!==undefined)?d.x1:0);'
'var gy1=g?g.y1:((d.y1!==undefined)?d.y1:0);'
'var txt=(d.text!==undefined&&d.text!==null)?d.text:"";'
'var rect=(g!==null)||(d.x0!==undefined);'
'var fr=frm();var sc=scale();'
'if(rect&&fr){'
'var ex=fr.querySelector(\'.rect[data-id="\'+id+\'"]\');'
'if(ex){ex.style.left=(gx*sc)+"px";ex.style.top=(gy*sc)+"px";'
'ex.style.width=Math.max(1,(gx1-gx)*sc)+"px";'
'ex.style.height=Math.max(1,(gy1-gy)*sc)+"px";}'
'else{__shotsOverlay(img,{id:id,kind:"rect",x0:gx,y0:gy,x1:gx1,y1:gy1});}'
'var lb=fr.querySelector(\'.lbl[data-lbl="\'+id+\'"]\');'
'if(lb){lb.style.left=(gx*sc+2)+"px";lb.style.top=(gy*sc+2)+"px";}'
'var xfs=fr.querySelectorAll("form.mark-x");'
'for(var xi=0;xi<xfs.length;xi++){var xq=xfs[xi].querySelector("input[name=id]");'
'if(xq&&String(xq.value)===String(id)){xfs[xi].style.left=Math.max(0,gx*sc+Math.max(1,(gx1-gx)*sc)-14)+"px";'
'xfs[xi].style.top=(gy*sc+2)+"px";}}}'
'if(0){}'
'var f=editF(id);'
'if(f){var ti=f.querySelector("textarea[name=text]");if(ti&&document.activeElement!==ti)ti.value=txt;'
'var qx=function(n){return f.querySelector("input[name="+n+"]");};'
'var ax=qx("x0");if(ax&&rect)ax.value=gx;'
'var ay=qx("y0");if(ay&&rect)ay.value=gy;'
'var bx=qx("x1");if(bx&&rect)bx.value=gx1;'
'var by=qx("y1");if(by&&rect)by.value=gy1;'
'var card=f.closest?f.closest("article.mark-card"):null;'
'if(card){var gm=card.querySelector(".mark-geom");if(gm&&rect)gm.textContent="("+gx+","+gy+")-("+gx1+","+gy1+") px";'
'if(window.__shotsPrevSync)window.__shotsPrevSync(card);}}'
'else{var rec={id:id,kind:rect?"rect":"note",'
'x0:gx,y0:gy,x1:gx1,y1:gy1,text:txt};__shotsAddRow(img,rec);}'
'__shotsCount();};'
'window.__shotsDropOne=function(id){'
'var fr=frm();var parts=[];'
'if(fr){var r=fr.querySelector(\'.rect[data-id="\'+id+\'"]\');if(r)parts.push(r);'
'var lb=fr.querySelector(\'.lbl[data-lbl="\'+id+\'"]\');if(lb)parts.push(lb);'
'var xfs=fr.querySelectorAll("form.mark-x");'
'for(var k=0;k<xfs.length;k++){var q=xfs[k].querySelector("input[name=id]");'
'if(q&&String(q.value)===String(id))parts.push(xfs[k]);}}'
'if(0){}'
'var f=editF(id);var card=(f&&f.closest)?f.closest("article.mark-card"):null;'
'if(card)parts.push(card);else if(f)parts.push(f);'
''
'var red=window.matchMedia&&window.matchMedia("(prefers-reduced-motion: reduce)").matches;'
'var done=function(){for(var i=0;i<parts.length;i++){var n=parts[i];'
'if(n.parentNode)n.parentNode.removeChild(n);}__shotsCount();};'
'if(red){done();return;}'
'for(var j=0;j<parts.length;j++){if(parts[j].classList)parts[j].classList.add("leaving");}'
'setTimeout(done,180);};'
'window.__shotsLiveSave=function(f,done){'
'var sig="";var els=f.querySelectorAll("input,textarea");for(var sg=0;sg<els.length;sg++)sig+=els[sg].name+"="+els[sg].value+";";'
'var same=(f._lastSig!==undefined&&sig===f._lastSig);if(same)return;f._lastSig=sig;'
'var im=f.querySelector("input[name=img]");var img=im?im.value:"";'
'var ie=f.querySelector("input[name=id]");var fid=ie?ie.value:"";'
'postLive(f,function(d){'
'if(d&&d.ok===false){f._lastSig=null;}'
'if(d&&d.ok){var g=d.geom||null;'
'var rec={id:(d.id!==undefined?d.id:fid)};'
'if(g){rec.geom=g;rec.x0=g.x0;rec.y0=g.y0;rec.x1=g.x1;rec.y1=g.y1;'
'rec.text=(d.text!==undefined?d.text:"");}'
'else{var ti=f.querySelector("textarea[name=text]");'
'rec.text=(d.text!==undefined?d.text:(ti?ti.value:""));}'
'__shotsUpsertOne(img,rec);}else if(d&&d.ok===false){}'
'else{__shotsShowAll(img);}if(done)done(d);});};'
'window.__shotsLiveDel=function(f){'
'var im=f.querySelector("input[name=img]");var img=im?im.value:"";'
'var ie=f.querySelector("input[name=id]");var fid=ie?ie.value:"";'
'postLive(f,function(d){'
'if(d&&d.ok){__shotsDropOne(fid);if(window.__shotsSheetSet)window.__shotsSheetSet(true);}else __shotsShowAll(img);});};'
'window.__shotsFrameDel=function(f){'
'var go=function(){if(window.__shotsGo)window.__shotsGo("/shots/");'
'else location.href="/shots/";};'
'if(!window.fetch){f.submit();return;}'
'fetch(f.action,{method:"POST",body:new FormData(f),'
'headers:{"X-Requested-With":"fetch"}})'
'.then(function(r){return r.json();}).then(function(d){go();})'
'.catch(function(){go();});};'
'window.__shotsLiveCreate=function(){'
'var f=document.getElementById("draw-form");if(!f)return;'
'var im=f.querySelector("input[name=img]");var img=im?im.value:"";'
'postLive(f,function(d){'
'var cmt=document.getElementById("cmt-text");'
'if(d&&d.ok&&d.id!==undefined){__shotsUpsertOne(img,d);if(cmt)cmt.value="";'
'if(window.__shotsSheetSet)window.__shotsSheetSet(true);'
'var nc=document.getElementById("mark-"+d.id);'
'var nta=nc?nc.querySelector("textarea[name=text]"):null;if(nta&&nta.focus)nta.focus();}'
'else if(!d||d.ok!==false)__shotsShowAll(img);});};'
'document.addEventListener("submit",function(e){'
'var f=e.target;if(!f||f.tagName!=="FORM")return;'
''
'var a=f.getAttribute("action")||"";'
'if(a.indexOf("/shots/annotate")<0)return;'
'var k=f.querySelector("input[name=kind]");var kind=k?k.value:"";'
'var idEl=f.querySelector("input[name=id]");'
'if(kind==="update"&&idEl){e.preventDefault();window.__shotsLiveSave(f);return;}'
'if(kind==="delete"&&idEl){e.preventDefault();window.__shotsLiveDel(f);return;}'
'if(kind==="rectbox"){e.preventDefault();window.__shotsLiveCreate();return;}});'
'})();</script>'

                 '<script>(function(){'
                 'if(window.__shotsAutoText)return;window.__shotsAutoText=1;'
                 'window.__shotsAutosave=function(f){'
                 'if(window.__shotsLiveSave)window.__shotsLiveSave(f);else f.submit();};'
                 'window.__shotsCaptionSave=function(){'
                 'var c=document.getElementById("frame-caption");if(!c)return;'
                 'var im=document.querySelector("#caption-form input[name=img]");'
                 'var img=im?im.value:"";c.setAttribute("data-sync","saving");'
                 'var fd=new FormData();fd.append("img",img);'
                 'fd.append("kind","caption");fd.append("text",c.value);'
                 'fetch("/shots/annotate",{method:"POST",body:fd,'
                 'headers:{"X-Requested-With":"fetch"}})'
                 '.then(function(r){return r.json();})'
                 '.then(function(d){c.setAttribute("data-sync",(d&&d.ok)?"saved":"error");})'
                 '.catch(function(){c.setAttribute("data-sync","error");});};'
                 'document.addEventListener("input",function(e){'
                 'var t=e.target;if(!t||!t.tagName)return;'
                 'if(t.id==="frame-caption"){'
                 'if(window.__capT)clearTimeout(window.__capT);'
                 't.setAttribute("data-sync","saving");'
                 'window.__capT=setTimeout(function(){window.__shotsCaptionSave();},800);return;}'
                 ''
                 'if(!((t.tagName==="INPUT"&&t.getAttribute("name")==="text")||(t.tagName==="TEXTAREA"&&t.getAttribute("name")==="text")))return;'
                 'var f=t.closest?t.closest("form[data-edit]"):null;if(!f)return;'
                 'if(f.__autoT)clearTimeout(f.__autoT);'
                 't.setAttribute("data-sync","saving");'
                 'f.__autoT=setTimeout(function(){f.__autoT=null;window.__shotsAutosave(f);},700);});'
                 'document.addEventListener("change",function(e){'
                 'var t=e.target;if(!t||!t.tagName)return;'
                 'if(t.id==="frame-caption"){window.__shotsCaptionSave();return;}'
                 ''
                 'if(!((t.tagName==="INPUT"&&t.getAttribute("name")==="text")||(t.tagName==="TEXTAREA"&&t.getAttribute("name")==="text")))return;'
                 'var f=t.closest?t.closest("form[data-edit]"):null;if(!f)return;'
                 'if(f.__autoT){clearTimeout(f.__autoT);f.__autoT=null;}'
                 'window.__shotsAutosave(f);});'
                 '})();</script>'
                 '<script>(function(){'
                 'if(window.__shotsMarks){if(window.__shotsBindFrame)window.__shotsBindFrame();if(window.__shotsFit)window.__shotsFit();return;}'
                  'window.__shotsMarks=1;'
                  '/*__FIT_BEGIN__*/'
                  'window.__shotsFitSize=function(dw,dh,aw,ah){'
                  'if(!(aw>0)||!(ah>0))return dw;'
                  'var sc=Math.min(aw/dw,ah/dh);'
                  'if(!(sc>0))return dw;'
                  'var w=Math.floor(dw*sc);'
                  'if(w<120)w=120;'
                  'if(w>dw)w=dw;'
                  'return w;};'
                  'window.__shotsFit=function(){'
                  'var fr=document.getElementById("shot-frame");if(!fr)return 0;'
                  'var dw=parseInt(fr.getAttribute("data-w"),10)||0;'
                  'var dh=parseInt(fr.getAttribute("data-h"),10)||0;'
                  'if(dw<=0||dh<=0)return 0;'
                  'var vw=(window.visualViewport&&window.visualViewport.width)||window.innerWidth||0;'
                  'var vh=(window.visualViewport&&window.visualViewport.height)||window.innerHeight||0;'
                  'var par=fr.parentNode;'
                  'var pw=(par&&par.clientWidth)||vw||0;'
                  'if(vw>0&&pw>vw-8)pw=vw-8;'
                  'if(pw>12)pw-=8;'
                  'var r=((par&&par.getBoundingClientRect)?par.getBoundingClientRect():(fr.getBoundingClientRect?fr.getBoundingClientRect():null));'
                  'var top=r?Math.max(0,r.top):0;'
                  'var foot=document.getElementById("marks-sheet")?82:0;'
                  'var ah=vh-top-foot-12;'
                  'var w=window.__shotsFitSize(dw,dh,pw||dw,ah);'
                  'fr.style.width=w+"px";'
                  'fr.style.height=Math.max(1,Math.round(w*dh/dw))+"px";'
                  'if(window.__shotsRepaintAll)window.__shotsRepaintAll();'
                  'return w;};'
                  'window.__shotsRepaintAll=function(){'
                  'var fr=document.getElementById("shot-frame");if(!fr)return;'
                  'var W=parseInt(fr.getAttribute("data-w"),10)||0;'
                  'var r=(fr.getBoundingClientRect&&fr.getBoundingClientRect())||null;'
                  'var sc=(r&&r.width&&W>0)?r.width/W:(parseFloat(fr.getAttribute("data-s"))||1);'
                  'var forms=(document.querySelectorAll&&document.querySelectorAll("form[data-edit]"))||[];'
                  'for(var k=0;k<forms.length;k++){var f=forms[k];'
                  'var q0=f.querySelector("input[name=id]");var id=q0?q0.value:"";'
                  'var e0=f.querySelector("input[name=x0]");var x0=e0?parseInt(e0.value,10)||0:0;'
                  'var e1=f.querySelector("input[name=y0]");var y0=e1?parseInt(e1.value,10)||0:0;'
                  'var e2=f.querySelector("input[name=x1]");var x1=e2?parseInt(e2.value,10)||0:0;'
                  'var e3=f.querySelector("input[name=y1]");var y1=e3?parseInt(e3.value,10)||0:0;'
                  'var rel=fr.querySelector(\'.rect[data-id="\'+id+\'"]\');'
                  'if(rel){rel.style.left=(x0*sc)+"px";rel.style.top=(y0*sc)+"px";'
                  'rel.style.width=Math.max(1,(x1-x0)*sc)+"px";'
                  'rel.style.height=Math.max(1,(y1-y0)*sc)+"px";}'
                  'var lb=fr.querySelector(\'.lbl[data-lbl="\'+id+\'"]\');'
                  'if(lb){lb.style.left=(x0*sc+2)+"px";lb.style.top=(y0*sc+2)+"px";}'
                  'var xfs=fr.querySelectorAll("form.mark-x");'
                  'for(var j=0;j<xfs.length;j++){var q=xfs[j].querySelector("input[name=id]");'
                  'if(q&&String(q.value)===String(id)){'
                  'xfs[j].style.left=Math.max(0,x0*sc+Math.max(1,(x1-x0)*sc)-14)+"px";'
                  'xfs[j].style.top=(y0*sc+2)+"px";}'
'}}};'
                  '/*__FIT_END__*/'
                 'var MIN_NAT=2;'
                 'function frm(){return document.getElementById("shot-frame");}'
                 'function pic(){return document.getElementById("shot-img");}'
                 'function cmt(){return document.getElementById("cmt-text");}'
                 'function liveSc(fr){var W=parseInt(fr.getAttribute("data-w"),10)||0;'
                 'var r=(fr.getBoundingClientRect&&fr.getBoundingClientRect())||null;'
                 'if(r&&r.width&&W>0)return r.width/W;'
                 'return parseFloat(fr.getAttribute("data-s"))||1;}'
                 'function natD(d,sc,vmax){return Math.max(0,Math.min(vmax,Math.round(d/sc)));}'
                 'function editForm(id){return document.querySelector(\'form[data-edit="\'+id+\'"]\');}'
                 'function setN(f,n,v){if(!f)return;var el=f.querySelector("input[name="+n+"]");if(el)el.value=v;}'
                 'function getN(f,n){var el=f.querySelector("input[name="+n+"]");return el?parseInt(el.value,10)||0:0;}'
                 'function rowGeom(id,g){var f=editForm(id);if(!f)return;'
'var card=f.closest?f.closest("article.mark-card"):null;if(!card)return;'
'var gm=card.querySelector(".mark-geom");'
'if(gm)gm.textContent="("+g.x0+","+g.y0+")-("+g.x1+","+g.y1+") px";'
'if(window.__shotsPrevSync)window.__shotsPrevSync(card);}'
                 'function fpt(e,fr){var r=fr.getBoundingClientRect();'
                 'var t=(e.touches&&e.touches[0])?e.touches[0]:e;return [t.clientX-r.left,t.clientY-r.top];}'
                 'function ghostGeom(d,q){var ax=Math.min(d.sx,q[0]),ay=Math.min(d.sy,q[1]);'
                 'return {dx:ax,dy:ay,dw:Math.abs(q[0]-d.sx),dh:Math.abs(q[1]-d.sy),'
                 'x0:natD(ax,d.sc,d.W),y0:natD(ay,d.sc,d.H),'
                 'x1:natD(Math.max(d.sx,q[0]),d.sc,d.W),y1:natD(Math.max(d.sy,q[1]),d.sc,d.H)};}'
                 'function paintMark(fr,id,g){var sc=liveSc(fr);'
                 'var rel=fr.querySelector(\'.rect[data-id="\'+id+\'"]\');'
                 'if(rel){rel.style.left=(g.x0*sc)+"px";rel.style.top=(g.y0*sc)+"px";'
                 'rel.style.width=Math.max(1,(g.x1-g.x0)*sc)+"px";'
                 'rel.style.height=Math.max(1,(g.y1-g.y0)*sc)+"px";}'
                 'var lb=fr.querySelector(\'.lbl[data-lbl="\'+id+\'"]\');'
                 'if(lb){lb.style.left=(g.x0*sc+2)+"px";lb.style.top=(g.y0*sc+2)+"px";}'
                 'var xfs=fr.querySelectorAll("form.mark-x");'
                 'for(var k=0;k<xfs.length;k++){var q=xfs[k].querySelector("input[name=id]");'
                 'if(q&&String(q.value)===String(id)){'
                 'xfs[k].style.left=Math.max(0,g.x0*sc+Math.max(1,(g.x1-g.x0)*sc)-14)+"px";'
                 'xfs[k].style.top=(g.y0*sc+2)+"px";}}'
                 '}'
                 'var drag=null;'
                 'window.__shotsBindFrame=function(){var fb=frm();if(!fb||fb.__markBound)return;fb.__markBound=1;'
                 'window.__shotsLockSet=function(on){'
                 'var fb2=frm();if(!fb2)return on;'
                 'if(fb2.classList){if(on)fb2.classList.add("locked");else fb2.classList.remove("locked");}'
                 'var t=document.getElementById("lock-toggle");'
                 'if(t){t.setAttribute("aria-pressed",on?"true":"false");t.textContent=on?"Lock: on":"Lock: off";}'
                 'return on;};'
                 'window.__shotsLocked=function(){'
                 'var fb3=frm();return !!(fb3&&fb3.classList&&fb3.classList.contains("locked"));};'
                 'var coarse=false,fine=true;'
                 'try{if(window.matchMedia){coarse=window.matchMedia("(pointer:coarse)").matches;fine=window.matchMedia("(pointer:fine)").matches;}}catch(_){}'
                 'window.__shotsLockSet(coarse&&!fine);'
                 'document.addEventListener("click",function(e){'
                 'var tg=e.target&&e.target.closest?e.target.closest("#lock-toggle"):null;'
                 'if(tg&&window.__shotsLockSet){window.__shotsLockSet(!window.__shotsLocked());'
'if(tg.blur)tg.blur();}});'
                 'function shotsLockSync(){if(window.__shotsLocked&&window.__shotsLockSet)window.__shotsLockSet(window.__shotsLocked());}'
                 'if(document.readyState==="loading")document.addEventListener("DOMContentLoaded",shotsLockSync);'
                 'else shotsLockSync();'
                 'fb.addEventListener("pointerdown",function(e){'
                 'if(e.button>0)return;' 'if(window.__shotsLocked&&window.__shotsLocked())return;'
                 'var t=e.target;'
                 'if(t&&t.closest&&t.closest("input,textarea,button,form.mark-x,.lbl[data-lbl]"))return;'
                 'var fr=frm();if(!fr)return;'
                 'var sc=liveSc(fr);'
                 'var W=parseInt(fr.getAttribute("data-w"),10)||0,Hg=parseInt(fr.getAttribute("data-h"),10)||0;'
                 'var q=fpt(e,fr);'
                 'var h=t&&t.closest?t.closest(".handle[data-h]"):null;'
                 'var rc=t&&t.closest?t.closest(".rect[data-id]"):null;'
                 'var kind=null,dir=null,id=null,f=null,sx=q[0],sy=q[1];'
                 'if(h){kind="rs";dir=h.getAttribute("data-h");id=h.getAttribute("data-id");'
                 'f=editForm(id);if(!f)return;}'
                 'else if(rc){kind="mv";id=rc.getAttribute("data-id");f=editForm(id);if(!f)return;}'
                 'else{if(t!==fr&&t!==pic())return;kind="new";}'
                 'if(kind==="new"){e.preventDefault();'
                 'var ghost=document.createElement("div");ghost.className="rect";'
                 'ghost.style.left=sx+"px";ghost.style.top=sy+"px";fr.appendChild(ghost);'
                 'try{if(e.pointerId!==undefined&&fr.setPointerCapture)fr.setPointerCapture(e.pointerId);}catch(_){}'
                 'drag={kind:"new",id:null,dir:null,sc:sc,W:W,H:Hg,f:null,px:sx,py:sy,'
                 'sx:sx,sy:sy,ghost:ghost,moved:false};return;}'
                 'drag={kind:kind,id:id,dir:dir,sc:sc,W:W,H:Hg,f:f,px:q[0],py:q[1],moved:false,'
                 'g:{x0:getN(f,"x0"),y0:getN(f,"y0"),x1:getN(f,"x1"),y1:getN(f,"y1")}};'
                 'e.preventDefault();'
                 'try{if(e.pointerId!==undefined&&fr.setPointerCapture)fr.setPointerCapture(e.pointerId);}catch(_){}});};'
                  'if(window.__shotsReconcile)window.__shotsReconcile();'
                  'window.__shotsBindFrame();' 'if(window.__shotsFit)window.__shotsFit();'
                 'document.addEventListener("pointermove",function(e){'
                 'if(!drag)return;var fr=frm();if(!fr)return;var q=fpt(e,fr),d=drag;'
                 'if(d.kind==="new"){var gg=ghostGeom(d,q);'
                 'd.ghost.style.left=gg.dx+"px";d.ghost.style.top=gg.dy+"px";'
                 'd.ghost.style.width=gg.dw+"px";d.ghost.style.height=gg.dh+"px";'
                 'd.g=gg;d.moved=true;return;}'
                 'var g={x0:d.g.x0,y0:d.g.y0,x1:d.g.x1,y1:d.g.y1};'
                 'if(d.kind==="mv"){var dxn=Math.round((q[0]-d.px)/d.sc),dyn=Math.round((q[1]-d.py)/d.sc);'
                 'var wdt=g.x1-g.x0,hgt=g.y1-g.y0;'
                 'g.x0=Math.max(0,Math.min(d.W-wdt,g.x0+dxn));g.y0=Math.max(0,Math.min(d.H-hgt,g.y0+dyn));'
                 'g.x1=g.x0+wdt;g.y1=g.y0+hgt;d.px=q[0];d.py=q[1];}'
                 'else{var mx=natD(q[0],d.sc,d.W),my=natD(q[1],d.sc,d.H);'
                 'if(d.dir.indexOf("w")>=0)g.x0=Math.min(mx,g.x1-MIN_NAT);'
                 'if(d.dir.indexOf("e")>=0)g.x1=Math.max(mx,g.x0+MIN_NAT);'
                 'if(d.dir.indexOf("n")>=0)g.y0=Math.min(my,g.y1-MIN_NAT);'
                 'if(d.dir.indexOf("s")>=0)g.y1=Math.max(my,g.y0+MIN_NAT);}'
                 'd.g=g;d.moved=true;'
                 'setN(d.f,"x0",g.x0);setN(d.f,"y0",g.y0);setN(d.f,"x1",g.x1);setN(d.f,"y1",g.y1);'
                 'paintMark(fr,d.id,g);rowGeom(d.id,g);});'
                 'document.addEventListener("pointerup",function(e){'
                 'if(!drag)return;var d=drag;drag=null;'
                 'if(d.kind!=="new"){if(d.f){if(window.__shotsLiveSave)window.__shotsLiveSave(d.f);else d.f.submit();}return;}'
                 'var g2=d.ghost;if(g2&&g2.parentNode)g2.parentNode.removeChild(g2);'
                 'var sx=d.sx,sy=d.sy;var fr2=frm();var q=fr2?fpt(e,fr2):[sx,sy];'
                 'if(Math.abs(q[0]-sx)<6||Math.abs(q[1]-sy)<6)return;'
                 'var sc2=d.sc;'
                 'document.getElementById("draw-x0").value=Math.max(0,Math.min(d.W,Math.round(Math.min(sx,q[0])/sc2)));'
                 'document.getElementById("draw-y0").value=Math.max(0,Math.min(d.H,Math.round(Math.min(sy,q[1])/sc2)));'
                 'document.getElementById("draw-x1").value=Math.max(0,Math.min(d.W,Math.round(Math.max(sx,q[0])/sc2)));'
                 'document.getElementById("draw-y1").value=Math.max(0,Math.min(d.H,Math.round(Math.max(sy,q[1])/sc2)));'
                 'document.getElementById("draw-text").value=(cmt()&&cmt().value)||"";'
                 'if(window.__shotsLiveCreate)window.__shotsLiveCreate();});'
                 'document.addEventListener("pointercancel",function(){'
                 'if(!drag)return;var d=drag;drag=null;'
                 'if(d.kind==="new"){if(d.ghost&&d.ghost.parentNode)d.ghost.parentNode.removeChild(d.ghost);return;}'
                 'if(d.moved&&d.f&&window.__shotsLiveSave)window.__shotsLiveSave(d.f);});' 'if(!window.__shotsFitResize&&window.addEventListener){window.__shotsFitResize=1;window.__shotsFitT=null;var refit=function(){if(window.__shotsFitT)clearTimeout(window.__shotsFitT);window.__shotsFitT=setTimeout(function(){window.__shotsFitT=null;if(window.__shotsFit)window.__shotsFit();if(window.__shotsRepaintAll)window.__shotsRepaintAll();},120);};window.addEventListener("resize",refit);window.addEventListener("orientationchange",function(){refit();setTimeout(refit,260);});if(window.visualViewport&&window.visualViewport.addEventListener){window.visualViewport.addEventListener("resize",refit);}}'
                 'window.__shotsReconcile=function(){var fr=frm();if(!fr)return;'
                 'var nom=parseFloat(fr.getAttribute("data-s"))||1;'
                 'if(Math.abs(liveSc(fr)-nom)<1e-6)return;'
                 'var df=document.getElementById("draw-form");'
                 'var im=df?df.querySelector("input[name=img]"):null;'
                 'if(im&&im.value&&window.__shotsShowAll)window.__shotsShowAll(im.value);};'
                  'window.__shotsReconcile();'
                 '})();</script>'
                '<script>(function(){'
                'if(window.__shotsDel)return;window.__shotsDel=1;'
                'document.addEventListener("click",function(e){'
                'var b=e.target&&e.target.closest?e.target.closest("[data-copy]"):null;'
                'if(b){var t=(window.__shotsCopyText?window.__shotsCopyText(b.getAttribute("data-copy")):b.getAttribute("data-copy"));'
                'function done(){b.textContent="Copied";'
                'setTimeout(function(){b.textContent="Copy id";},1200);}'
                'function fb(){var ta=document.createElement("textarea");ta.value=t;'
                'document.body.appendChild(ta);ta.select();'
                'try{document.execCommand("copy");done();}catch(_){}'
                'if(ta.parentNode)ta.parentNode.removeChild(ta);}'
                'if(navigator.clipboard&&navigator.clipboard.writeText){'
                'navigator.clipboard.writeText(t).then(done,function(){fb();});}'
                'else{fb();}return;}'
                'var d=e.target&&e.target.closest?e.target.closest("[data-del]"):null;'
                'if(!d)return;'
                'if(d.classList.contains("del-armed")){'
                'var f=d.closest?d.closest("form"):null;'
'if(f){if(f.querySelector("input[name=id]")){'
'if(window.__shotsLiveDel)window.__shotsLiveDel(f);else f.submit();}'
'else if(window.__shotsFrameDel)window.__shotsFrameDel(f);'
'else f.submit();}}else{'
                'var o=document.querySelectorAll("[data-del].del-armed");'
                'for(var k=0;k<o.length;k++){var t=o[k].getAttribute("data-t")||"Delete";'
                'o[k].classList.remove("del-armed");o[k].innerHTML=t;}'
                'if(!d.getAttribute("data-t"))d.setAttribute("data-t",d.innerHTML);'
                'd.classList.add("del-armed");d.innerHTML="Sure?";'
                'setTimeout(function(){d.classList.remove("del-armed");'
                'd.innerHTML=d.getAttribute("data-t")||"Delete";},3000);}});'
                '})();</script>'
                '<script>(function(){'
                'if(window.__shotsSelect)return;window.__shotsSelect=1;'
                'if(document.body)document.body.classList.add("selon");'
                'function clearSel(){var ss=document.querySelectorAll(".rect.selected,.lbl.selected");'
                'for(var k=0;k<ss.length;k++)ss[k].classList.remove("selected");'
                'var fr0=document.getElementById("shot-frame");if(fr0){'
                'var xs=fr0.querySelectorAll(".mark-x.show");'
                'for(var j=0;j<xs.length;j++)xs[j].classList.remove("show");}}'
                'document.addEventListener("click",function(e){'
                'if(e.target&&e.target.closest&&e.target.closest(".handle[data-h]"))return;'
                'if(e.target&&e.target.closest&&e.target.closest("input,textarea"))return;'
                'var rc=e.target&&e.target.closest?e.target.closest(".rect[data-id]"):null;'
                'var lb=e.target&&e.target.closest?e.target.closest(".lbl[data-lbl]"):null;'
                'var t=rc||lb;if(!t)return;'
                'var id=t.getAttribute("data-id")||t.getAttribute("data-lbl");'
                'var was=t.classList.contains("selected");clearSel();'
                'var __dbl=window.__shotsLastTap&&window.__shotsLastTap.id===id&&'
                'Date.now()-window.__shotsLastTap.t<400;'
                'window.__shotsLastTap={id:id,t:Date.now()};'
                'if(was&&!__dbl)return;'
                'var fr=document.getElementById("shot-frame");if(!fr)return;'
                'var o=fr.querySelector(\'.rect[data-id="\'+id+\'"]\');if(o)o.classList.add("selected");'
                'var l=fr.querySelector(\'.lbl[data-lbl="\'+id+\'"]\');if(l)l.classList.add("selected");'
                'var xfs=fr.querySelectorAll("form.mark-x");'
                'for(var k=0;k<xfs.length;k++){var q=xfs[k].querySelector("input[name=id]");'
                'if(q&&String(q.value)===String(id)&&!(window.__shotsLocked&&window.__shotsLocked()))xfs[k].classList.add("show");}'
                 'if(window.__shotsSheetSet)window.__shotsSheetSet(true);'
                 'var card=document.getElementById("mark-"+id);'
                 'if(card){if(card.scrollIntoView)try{card.scrollIntoView({block:"nearest"});}catch(_){}'
                 'var ta=card.querySelector("textarea[name=text]");if(ta&&ta.focus)ta.focus();}'
                '});'
                '})();</script>'
                '<script>(function(){'
                'if(window.__shotsCardFocus)return;window.__shotsCardFocus=1;'
                 'document.addEventListener("click",function(e){'
                 'var card=e.target&&e.target.closest?e.target.closest("article.mark-card"):null;if(!card)return;'
                 'if(e.target&&e.target.closest&&e.target.closest("input,textarea,button,select,a"))return;'
                 'var ta=card.querySelector("textarea[name=text]");if(ta&&ta.focus)ta.focus();});'
                 '})();</script>'
                 '<script>(function(){'
                 'if(window.__shotsSheet)return;window.__shotsSheet=1;'
'window.__shotsSheetSet=function(open){'
'var sh=document.getElementById("marks-sheet");if(!sh)return open;'
'var want=(open===undefined)?!sh.classList.contains("open"):!!open;'
'if(want)sh.classList.add("open");else sh.classList.remove("open");'
'var tg=document.getElementById("marks-sheet-toggle");'
'if(tg)tg.setAttribute("aria-expanded",want?"true":"false");return want;};'
'document.addEventListener("click",function(e){'
'var tg=e.target&&e.target.closest?e.target.closest("#marks-sheet-toggle"):null;'
'if(tg){window.__shotsSheetSet();return;}});'
'})();</script>'
                '</section></div>'
                '<footer id=marks-sheet%s>'
                '<button type=button id=marks-sheet-toggle aria-expanded="%s" aria-controls=marks-sheet-panel>'
                '<span class=sheet-grip aria-hidden=true></span>'
                '<span id=marks-sheet-label>Marks (%d)</span>'
                '<span class=sheet-chev aria-hidden=true>\u25b2</span></button>'
                '<div id=marks-sheet-head>'
                '<button type=button data-copy="%s" title="copies the frame filename id">Copy id</button> ' '<button type=button id=lock-toggle aria-pressed="false">Lock: off</button> ' '<form class=frame-del action="/shots/delete" method="post">' '<input type=hidden name=img value="%s">' '<button type=button data-del>Delete this frame</button></form></div>'
                '<div id=marks-sheet-panel>' + sheet_upd + sheet_file + '<h2 id=marks-list>Marks (%d)</h2>'
                '<div class=mark-cards>%s</div>' + hint_html + json_html + '</div></footer>') % (
                    w, h, dw, s,
                    html.escape(img, quote=True),
                    s, w, h, dw,
                    html.escape(img, quote=True), dw, html.escape(img),
                    "".join(overlay),
                    html.escape(img),
                    html.escape(img, quote=True),
                    sheet_open, sheet_aria, len(notes),
                    html.escape(img, quote=True),
                    html.escape(img, quote=True),
                    len(notes),
                    "\n".join(cards) if cards else "<p class=shots-empty><i>none yet</i></p>")
        self._shots_page(img, body, crumb, cls="shots-view")

    def _shots_del(self, img, nid):
        return ('<form class=mark-del action="/shots/annotate" method="post" style="margin:0">'
                '<input type=hidden name=img value="%s">'
                '<input type=hidden name=kind value=delete>'
                '<input type=hidden name=id value="%d">'
                '<input type=submit value=delete></form>') % (
                    html.escape(img, quote=True), nid)

    def _shots_card(self, img, n, W, H):
        # CLAIM-1120: one card per mark -- id + cropped range preview on
        # the left, delete + inline note on the right. No Edit button and
        # no bottom editor: the textarea live-saves into the kind=update
        # form, whose hidden geometry inputs keep drag/resize/count working
        # exactly as the old row forms did.
        nid, kind = n.get("id", 0), n.get("kind", "comment")
        txt = html.escape(str(n.get("text", "")))
        esc = html.escape(img, quote=True)
        if kind == "rect":
            px0, py0 = n.get("x0", 0), n.get("y0", 0)
            px1, py1 = n.get("x1", 0), n.get("y1", 0)
            prw, prh = max(1, px1 - px0), max(1, py1 - py0)
            label = "#%d rect" % nid
            gl = "(%d,%d)-(%d,%d) px" % (px0, py0, px1, py1)
            geom = ('<input type=hidden name=x0 value="%d">'
                    '<input type=hidden name=y0 value="%d">'
                    '<input type=hidden name=x1 value="%d">'
                    '<input type=hidden name=y1 value="%d">') % (px0, py0, px1, py1)
        else:
            px0, py0, prw, prh = 0, 0, max(1, W), max(1, H)
            label = "#%d note" % nid
            gl, geom = "", ""
        sc = min(120.0 / prw, 88.0 / prh)
        prev = ('<span class=mark-preview style="width:%.1fpx;height:%.1fpx">'
                '<img src="/tools/shots/img/%s" alt="" loading=lazy style="width:%.1fpx;'
                'height:%.1fpx;left:%.1fpx;top:%.1fpx"></span>') % (
                    prw * sc, prh * sc, esc, W * sc, H * sc, -px0 * sc, -py0 * sc)
        return ('<article class=mark-card id="mark-%d" data-id="%d" data-w="%d" data-h="%d">'
                '<div class=mark-card-main><span class=mark-id>%s</span>%s'
                '<span class=mark-geom>%s</span></div>'
                '<div class=mark-card-side>'
                '<form class=mark-del action="/shots/annotate" method=post style="margin:0">'
                '<input type=hidden name=img value="%s">'
                '<input type=hidden name=kind value=delete>'
                '<input type=hidden name=id value="%d">'
                '<button type=button data-del aria-label="delete mark #%d">Delete</button></form>'
                '<form class=mark-edit action="/shots/annotate" method=post data-edit="%d" style="margin:0">'
                '<input type=hidden name=img value="%s">'
                '<input type=hidden name=kind value=update>'
                '<input type=hidden name=id value="%d">%s'
                '<textarea name=text rows=2 aria-label="note for mark #%d">%s</textarea>'
                '</form></div></article>') % (
                    nid, nid, W, H, label, prev, gl, esc, nid, nid,
                    nid, esc, nid, geom, nid, txt)


    def _shots_redirect(self, img, edit=None):
        q = ("&edit=" + str(edit)) if edit else ""
        qh = ("&amp;edit=" + str(edit)) if edit else ""
        url = "/shots/view?img=" + img + q
        ue = html.escape(img, quote=True) + qh
        doc = ("<!DOCTYPE html><html><head><meta http-equiv=refresh content=\"0;url="
               "/shots/view?img=%s\"></head><body><a href=\"/shots/view?img=%s\">"
               "saved &mdash; back to the frame</a></body></html>") % (
                   ue, ue)
        raw = doc.encode()
        self.send_response(303)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Location", url)
        self.end_headers()
        self.wfile.write(raw)

    def _handle_shots_upload(self):
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            return self._json(400, {"error": "bad Content-Length"})
        if length <= 0 or length > SHOTS_MAX_UPLOAD + 65536:
            return self._json(413 if length > 0 else 400,
                               {"error": "empty body" if length <= 0 else "upload too large (>32 MiB)"})
        body = self.rfile.read(length)
        if len(body) != length:
            return self._json(400, {"error": "truncated body"})
        fname, data = parse_multipart_file(body, self.headers.get("Content-Type"))
        if not data:
            return self._json(400, {"error": "no file field named 'shot'"})
        ext = shot_ext_for(data)
        if ext is None or len(data) > SHOTS_MAX_UPLOAD:
            return self._json(415, {"error": "not a PNG/JPEG, or over 32 MiB"})
        base = sanitize_shot(os.path.basename(fname or "upload")) or "upload"
        base = base.rsplit(".", 1)[0][:64] or "upload"
        os.makedirs(SHOTS_IMG_DIR, exist_ok=True)
        cand, i = base + ext, 1
        while os.path.exists(os.path.join(SHOTS_IMG_DIR, cand)):
            i += 1
            cand = "%s-%d%s" % (base, i, ext)
        with open(os.path.join(SHOTS_IMG_DIR, cand), "wb") as fh:
            fh.write(data)
        log("shot uploaded: %s (%d bytes)" % (cand, len(data)))
        # CLAIM-1010: fetch() snapshot hook needs the saved name as JSON;
        # plain HTML form posts keep the 303 redirect path unchanged.
        if "application/json" in (self.headers.get("Accept") or ""):
            return self._json(200, {"img": cand})
        self._shots_redirect(cand)

    def _handle_shots_delete(self):
        # CLAIM-1012: whole-frame delete (image + sidecar). The per-note
        # delete buttons only remove pins/comments; bad captures had no
        # removal path short of shell rm. POST-only, img is sanitized, and
        # success lands back on the gallery.
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            return self._json(400, {"error": "bad Content-Length"})
        if length <= 0 or length > 8 * 1024:
            return self._json(400, {"error": "bad form body"})
        body = self.rfile.read(length)
        if len(body) != length:
            return self._json(400, {"error": "truncated body"})
        f = parse_form_fields(body, self.headers.get("Content-Type"))
        img = sanitize_shot((f.get("img") or [None])[0])
        if img is None:
            return self._json(400, {"error": "missing img"})
        p = os.path.join(SHOTS_IMG_DIR, img)
        if not os.path.isfile(p):
            return self._json(404, {"error": "unknown shot"})
        os.remove(p)
        sidecar = os.path.join(SHOTS_NOTES_DIR, img + ".json")
        try:
            if os.path.isfile(sidecar):
                os.remove(sidecar)
        except OSError:
            pass
        log("shot deleted: %s" % img)
        if self._shots_wants_json():
            return self._json(200, {"ok": True})
        raw = b'<a href="/shots/">deleted &mdash; back to frames</a>'
        self.send_response(303)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Location", "/shots/")
        self.end_headers()
        self.wfile.write(raw)

    def _shots_wants_json(self):
        # CLAIM-1034: no-reload review posts fetch with
        # X-Requested-With so the server answers JSON instead of 303.
        return (self.headers.get("X-Requested-With") or "") == "fetch"

    def _handle_shots_annotate(self):
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            return self._json(400, {"error": "bad Content-Length"})
        if length <= 0 or length > 256 * 1024:
            return self._json(400, {"error": "bad form body"})
        body = self.rfile.read(length)
        if len(body) != length:
            return self._json(400, {"error": "truncated body"})
        f = parse_form_fields(body, self.headers.get("Content-Type"))
        img = sanitize_shot((f.get("img") or [None])[0])
        if img is None or not os.path.isfile(os.path.join(SHOTS_IMG_DIR, img)):
            return self._json(404, {"error": "unknown shot"})
        kind = (f.get("kind") or ["comment"])[0]
        text = (f.get("text") or [""])[0].strip()[:2000]
        w, h = image_dims(os.path.join(SHOTS_IMG_DIR, img))

        if kind == "caption":
            # CLAIM-1049: frame-level caption, autosaved from the review page.
            # Text-only sidecar next to the notes JSON; image bytes untouched.
            write_shot_caption(img, text)
            if self._shots_wants_json():
                return self._json(200, {"ok": True, "caption": read_shot_caption(img)})
            return self._shots_redirect(img)
        if kind == "delete":
            try:
                nid = int((f.get("id") or ["0"])[0])
            except ValueError:
                nid = 0
            delete_shot_note(img, nid)
            first = [m.get("id") for m in read_shot_notes(img)]
            if self._shots_wants_json():
                return self._json(200, {"ok": True, "id": nid})
            return self._shots_redirect(img, edit=first[0] if first else None)
        if kind == "update":
            # CLAIM-1014/1015: edit one mark's text and/or geometry in
            # place. Geometry arrives in natural px (the row form shows
            # natural px); unknown ids and kind-mismatched geometry are
            # 400 so a stale page fails loudly instead of forking state.
            try:
                nid = int((f.get("id") or ["0"])[0])
            except ValueError:
                return self._json(400, {"error": "bad id"})
            cur = {m.get("id"): m for m in read_shot_notes(img)}.get(nid)
            if cur is None:
                return self._json(400, {"error": "unknown id"})

            def nat(v, vmax):
                try:
                    return max(0, min(vmax, int(float(v))))
                except (ValueError, TypeError):
                    return None

            geom = None
            if cur.get("kind") == "rect" and (
                    f.get("x0") is not None or f.get("y0") is not None
                    or f.get("x1") is not None or f.get("y1") is not None):
                qx = [nat((f.get(k) or [None])[0], vmax)
                      for k, vmax in (("x0", w), ("y0", h), ("x1", w), ("y1", h))]
                if any(v is None for v in qx):
                    return self._json(400, {"error": "bad rect coords"})
                x0, y0, x1, y1 = qx
                x0, x1, y0, y1 = min(x0, x1), max(x0, x1), min(y0, y1), max(y0, y1)
                if x1 - x0 < 2 or y1 - y0 < 2:
                    return self._json(400, {"error": "rect too small"})
                geom = {"x0": x0, "y0": y0, "x1": x1, "y1": y1}
            ok, why = update_shot_note(img, nid, text, geom)
            if not ok:
                return self._json(400, {"error": why})
            if self._shots_wants_json():
                cur = {m.get("id"): m for m in read_shot_notes(img)}.get(nid, {})
                return self._json(200, {"ok": True, "id": nid,
                                        "text": cur.get("text", ""),
                                        "geom": {k: cur.get(k) for k in ("x0", "y0", "x1", "y1")}
                                        if cur.get("kind") == "rect" else None})
            return self._shots_redirect(img)
        if kind == "pin":
            # CLAIM-1031/1032: pin + plain-comment creation retired — every
            # new mark needs a rectangle (kind=rectbox). Legacy note rows
            # below still update and delete.
            return self._json(400, {"error": "pins retired; drag a rectangle"})
        if kind == "rectbox":
            # CLAIM-1012: drag-to-draw posts natural-px corners directly
            # (draw mode divides display px by the page scale first).
            try:
                qx = [int(float((f.get(k) or [None])[0]))
                      for k in ("x0", "y0", "x1", "y1")]
            except (ValueError, TypeError):
                return self._json(400, {"error": "bad rectbox coords"})
            x0, y0, x1, y1 = (max(0, min(v, vmax))
                              for v, vmax in zip(qx, (w, h, w, h)))
            x0, x1 = min(x0, x1), max(x0, x1)
            y0, y1 = min(y0, y1), max(y0, y1)
            if x1 - x0 < 2 or y1 - y0 < 2:
                if self._shots_wants_json():
                    return self._json(200, {"ok": False, "error": "rect too small"})
                return self._shots_redirect(img)
            note = append_shot_note(img, {"kind": "rect", "x0": x0, "y0": y0,
                                          "x1": x1, "y1": y1, "text": text})
            if self._shots_wants_json():
                return self._json(200, {"ok": True, "id": note["id"],
                                        "x0": x0, "y0": y0,
                                        "x1": x1, "y1": y1, "text": text})
            return self._shots_redirect(img)
        # CLAIM-1031: plain notes retired — every new mark needs a rectangle.
        if kind == "comment":
            return self._json(400, {"error": "plain notes retired; drag a rectangle"})
        return self._json(400, {"error": "unknown kind"})

    def _json(self, code, obj):
        body = json.dumps(obj).encode()
        # CLAIM-1152: gzip JSON bodies >= 1 KB when accepted (level 1 is
        # sub-ms at API sizes; small errors stay raw, zero overhead).
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        if len(body) >= 1024 and _accepts_gzip(self.headers):
            body = _gzip_result_payload(body)
            self.send_header("Content-Encoding", "gzip")
            self.send_header("Vary", "Accept-Encoding")
        self.send_header("Content-Length", str(len(body)))
        if code >= 400 and getattr(self, "command", "") == "POST":
            self.send_header("Connection", "close")
            self.close_connection = True
        self.end_headers()
        self.wfile.write(body)


def _watch_and_reload():
    # --reload: re-exec this process when serve.py itself changes, so edits
    # go live without a manual restart (same PID under exec, so the watchdog
    # keeps tracking it). Static viewer files need no reload — they are read
    # from disk per request. Stdlib only, no new dependency.
    me = os.path.abspath(__file__)
    try:
        last = os.path.getmtime(me)
    except OSError:
        return
    while True:
        time.sleep(0.5)
        try:
            cur = os.path.getmtime(me)
        except OSError:
            continue
        if cur != last:
            log("reloading: %s changed — re-executing" % os.path.relpath(me, REPO))
            sys.stdout.flush()
            os.execv(sys.executable, [sys.executable, me] + sys.argv[1:])


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=8081)
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--reload", action="store_true",
                    help="re-exec on serve.py change (dev: edits go live without restart)")
    args = ap.parse_args()
    os.makedirs(os.path.join(REPO, "target", "tmp"), exist_ok=True)
    if args.reload:
        threading.Thread(target=_watch_and_reload, daemon=True).start()
    srv = ThreadingHTTPServer((args.host, args.port), Handler)
    log("serving %s on http://%s:%d/  (viewer: /viewer/, slice API: /api/slice/*)%s" % (REPO, args.host, args.port, " [reload]" if args.reload else ""))
    if not os.path.isfile(CLI):
        log("WARN: %s missing — build it (cargo build --release -p vectra-cli) for slicing to work" % os.path.relpath(CLI, REPO))
    try:
        # CLAIM-1146: serve.py reads viewer/pkg/ from disk, so a stale wasm pkg
        # is a stale deploy — warn at startup (never break startup: the dev
        # server must come up even when the freshness probe itself errors).
        sys.path.insert(0, os.path.join(REPO, "tools"))
        try:
            import check_fresh as _check_fresh
            _, _report = _check_fresh.check()
            for _r in _report.get("web_reasons", []):
                log("WARN: web pkg stale — %s (rebuild: sh scripts/build-layer-viz-wasm.sh)" % _r)
        finally:
            try:
                sys.path.remove(os.path.join(REPO, "tools"))
            except ValueError:
                pass
    except Exception as _fresh_err:
        log("WARN: web freshness probe failed (%s)" % _fresh_err)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
