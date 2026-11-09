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

Slicing runs `target/release/vectra-cli slice <in.stl> <out.vir> "<intent>" --stream`
(argv list only, no shell) in a fresh temp dir, streaming its per-layer JSON
events to /progress. Uploads capped at 256 MiB, names sanitized to basenames.

Layer-count math (mirrors vectra-cli/src/lib.rs:1169):
  layers = max(1, ceil(max(z_max - z_min, h) / h)),  h = 0.228 mm for the
  "supportless, fast prototype, structural" intent (profile pinned by
  tests/test_benchy_prusa_comparison.rs; calibrated on benchy: z 0..48.0 mm ->
  ceil(48.0/0.228) = 211 = actual .vir layer count).

Usage:
  python3 tools/serve.py [--port 8081] [--host 127.0.0.1]
  # then open http://localhost:8081/viewer/
"""
import argparse
import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOG_DIR = os.path.join(REPO, "target", "logs")
CLIENT_LOG = os.path.join(LOG_DIR, "client.log")  # JSONL, rotated at 5 MiB
LOG_MAX_BYTES = 5 * 1024 * 1024
CLI = os.path.join(REPO, "target/release/vectra-cli")
DEFAULT_STL = os.path.join(REPO, "tests/fixtures/3d_benchy.stl")
INTENT = "supportless, fast prototype, structural"
LAYER_HEIGHT_MM = 0.228  # see module docstring for provenance/calibration
MAX_UPLOAD = 256 * 1024 * 1024
SLICE_TIMEOUT_S = 900
NAME_RE = re.compile(r"^[A-Za-z0-9._-]+$")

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
        stale = [jid for jid, j in _jobs.items()
                 if j["status"] != "running" and now - j["created"] > JOB_TTL_S]
    for jid in stale:
        with _jobs_lock:
            job = _jobs.pop(jid, None)
        if job:
            shutil.rmtree(job["tmpdir"], ignore_errors=True)
            JOB_SEMAPHORE.release()  # free the slot of the reaped job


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


def run_slice(stl_path, vir_path, stream=False):
    cmd = [CLI, "slice", stl_path, vir_path, INTENT] + (["--stream"] if stream else [])
    return subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, timeout=SLICE_TIMEOUT_S)


def _run_job(job):
    """Background thread: run vectra-cli --stream, collect JSON line events."""
    try:
        # SECURITY (WEB-02): stderr goes to a temp file, not a pipe — a full
        # 64 KiB stderr pipe would deadlock `for line in proc.stdout` forever.
        err_fh = tempfile.TemporaryFile(mode="w+")
        proc = subprocess.Popen(
            [CLI, "slice", job["stl_path"], job["vir_path"], INTENT, "--stream"],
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
        with _jobs_lock:
            if rc == 0 and os.path.isfile(job["vir_path"]):
                job["status"] = "done"
                job["events"].append({"event": "complete", "name": job["out_name"],
                                      "vir_bytes": os.path.getsize(job["vir_path"])})
            else:
                job["status"] = "error"
                job["error"] = "vectra-cli exited %d: %s" % (rc, err_tail)
                job["events"].append({"event": "error", "error": job["error"]})
    except subprocess.TimeoutExpired:
        with _jobs_lock:
            job["status"] = "error"
            job["error"] = "slice timed out after %ds" % SLICE_TIMEOUT_S
            job["events"].append({"event": "error", "error": job["error"]})
    except Exception as e:  # noqa: BLE001
        with _jobs_lock:
            job["status"] = "error"
            job["error"] = str(e)
            job["events"].append({"event": "error", "error": str(e)})


def start_job(stl_path, name):
    tmpdir = tempfile.mkdtemp(prefix="slice-", dir=os.path.join(REPO, "target", "tmp")
                              if os.path.isdir(os.path.join(REPO, "target")) else None)
    out_name = (name[:-4] + ".vir") if name.lower().endswith(".stl") else name + ".vir"
    # Copy the input STL into the job's own tmpdir so the caller may free its
    # temp dir immediately; the job cleans everything up on terminal result fetch.
    job_stl = os.path.join(tmpdir, os.path.basename(name))
    if os.path.abspath(stl_path) != os.path.abspath(job_stl):
        shutil.copyfile(stl_path, job_stl)
    job = {"id": uuid.uuid4().hex[:12], "name": name, "out_name": out_name, "status": "running",
           "events": [], "stl_path": job_stl, "vir_path": os.path.join(tmpdir, out_name),
           "tmpdir": tmpdir, "error": None, "created": time.time()}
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
            }
        except Exception:
            pass
    return _cached_default_stl_info


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *a, **kw):
        super().__init__(*a, directory=REPO, **kw)

    def end_headers(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type, Accept-Encoding, Range")
        self.send_header("Cache-Control", "no-store, no-cache, must-revalidate, max-age=0")
        self.send_header("Accept-Ranges", "bytes")
        super().end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        self.end_headers()

    def log_message(self, fmt, *args):
        log("%s - %s" % (self.address_string(), fmt % args))

    # ------------------------------------------------------------- GET
    def do_GET(self):
        u = urlparse(self.path)
        q = parse_qs(u.query)
        if u.path in ("/", "/index.html"):
            self.send_response(302)
            self.send_header("Location", "/viewer/")
            self.end_headers()
            return
        if u.path == "/api/logs":
            try:
                tail = int(q.get("tail", ["200"])[0] or 200)
            except ValueError:
                tail = 200
            return self._json(200, {"log": os.path.relpath(CLIENT_LOG, REPO), "entries": read_client_log(tail)})
        if u.path == "/api/slice/status":
            info = {"ok": os.path.isfile(CLI), "cli": os.path.relpath(CLI, REPO),
                    "default_stl": os.path.relpath(DEFAULT_STL, REPO), "intent": INTENT,
                    "layer_height_mm": LAYER_HEIGHT_MM}
            stl_info = get_default_stl_info()
            if stl_info:
                info["default_stl_info"] = stl_info
            return self._json(200, info)
        if u.path == "/api/slice/progress":
            return self._sse_progress(q.get("job", [None])[0])
        if u.path == "/api/slice/result":
            return self._result(q.get("job", [None])[0])
        if u.path.startswith("/api/slice"):
            return self._json(405, {"error": "unknown /api/slice GET; use /status, /progress?job=, /result?job="})
        return super().do_GET()

    def do_HEAD(self):
        self.do_GET()

    def _sse_progress(self, job_id):
        with _jobs_lock:
            job = _jobs.get(job_id)
        if not job:
            return self._json(404, {"error": "unknown job"})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        sent = 0
        deadline = time.time() + SLICE_TIMEOUT_S + 60
        try:
            while time.time() < deadline:
                with _jobs_lock:
                    evs = job["events"][sent:]
                    terminal = job["status"] != "running"
                for ev in evs:
                    self.wfile.write(("data: " + json.dumps(ev) + "\n\n").encode())
                    self.wfile.flush()
                    sent += 1
                if terminal:
                    break
                time.sleep(0.2)
            if not terminal:
                self.wfile.write(b'data: {"event":"error","error":"progress timeout"}\n\n')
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
            data = open(job["vir_path"], "rb").read()
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("X-Slice-Name", job["out_name"])
            self.end_headers()
            self.wfile.write(data)
            log("job %s done: %s (%d bytes vir)" % (job_id, job["out_name"], len(data)))
        finally:
            shutil.rmtree(job["tmpdir"], ignore_errors=True)  # only reached on terminal jobs
            JOB_SEMAPHORE.release()  # WEB-01: free the concurrency slot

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
            append_client_log(entry)
            self.send_response(204)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if not u.path.startswith("/api/slice"):
            return self._json(404, {"error": "not found"})
        q = parse_qs(u.query)
        streaming = u.path == "/api/slice/start"

        tmpdir = None
        try:
            if "default" in q:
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
            out_name = name[:-4] + ".vir"

            if streaming:
                _reap_stale_jobs()
                if not JOB_SEMAPHORE.acquire(blocking=False):
                    return self._json(429, {"error": "too many concurrent slice jobs (max 2)"})
                try:
                    job = start_job(stl_path, name)  # copies the STL into the job's own tmpdir
                except Exception:
                    JOB_SEMAPHORE.release()
                    raise
                if tmpdir is not None:
                    shutil.rmtree(tmpdir, ignore_errors=True)
                    tmpdir = None
                log("job %s started: %s (%d bytes)" % (job["id"], name, os.path.getsize(stl_path)))
                return self._json(200, {"job": job["id"], "name": name, "out_name": out_name})

            if tmpdir is None:
                tmpdir = tempfile.mkdtemp(prefix="slice-", dir=os.path.join(REPO, "target", "tmp")
                                          if os.path.isdir(os.path.join(REPO, "target")) else None)
            vir_path = os.path.join(tmpdir, out_name)
            log("slicing %s (%d bytes) -> %s" % (name, os.path.getsize(stl_path), out_name))
            try:
                res = run_slice(stl_path, vir_path)
            except subprocess.TimeoutExpired:
                return self._json(504, {"error": "slice timed out after %ds" % SLICE_TIMEOUT_S})
            if res.returncode != 0 or not os.path.isfile(vir_path):
                tail = (res.stderr or res.stdout or "")[-1500:]
                return self._json(500, {"error": "vectra-cli slice failed (exit %d): %s" % (res.returncode, tail)})
            data = open(vir_path, "rb").read()
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("X-Slice-Name", out_name)
            self.end_headers()
            self.wfile.write(data)
            log("sliced ok: %s (%d bytes vir)" % (out_name, len(data)))
        finally:
            # WEB-03: tmpdir is None on early error returns — guard the cleanup.
            if not streaming and tmpdir is not None:
                shutil.rmtree(tmpdir, ignore_errors=True)

    def _json(self, code, obj):
        body = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=8081)
    ap.add_argument("--host", default="127.0.0.1")
    args = ap.parse_args()
    os.makedirs(os.path.join(REPO, "target", "tmp"), exist_ok=True)
    srv = ThreadingHTTPServer((args.host, args.port), Handler)
    log("serving %s on http://%s:%d/  (viewer: /viewer/, slice API: /api/slice/*)" % (REPO, args.host, args.port))
    if not os.path.isfile(CLI):
        log("WARN: %s missing — build it (cargo build --release -p vectra-cli) for slicing to work" % os.path.relpath(CLI, REPO))
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
