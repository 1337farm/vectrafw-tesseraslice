#!/usr/bin/env python3
"""Repo-root static server + local slice API for the viewer (stdlib only).

Serves the repo root (so /viewer/, /target/benchy.vir, /tools/hil/ all work)
and adds:

  GET  /api/slice/status          -> {"ok": bool, "cli": ..., "default_stl": ...}
  POST /api/slice?name=foo.stl    body = raw STL bytes  -> 200 .vir bytes
  POST /api/slice?default=benchy  no body; slices tests/fixtures/3d_benchy.stl

Errors are JSON {"error": ...} with 4xx/5xx. Slicing runs the release binary
`target/release/vectra-cli slice <in.stl> <out.vir> "<intent>"` (no shell, argv
list only), in a fresh temp dir, with a timeout. Uploads are capped and the
name is sanitized to a basename of [A-Za-z0-9._-].

Usage:
  python3 tools/serve.py [--port 8081] [--host 127.0.0.1]
  # then open http://localhost:8081/viewer/

This replaces `python3 -m http.server 8081` when you want the Slice button in
the viewer to work. Without it, the viewer still loads /target/benchy.vir by
default and the Slice button reports the API is unavailable.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(REPO, "target/release/vectra-cli")
DEFAULT_STL = os.path.join(REPO, "tests/fixtures/3d_benchy.stl")
INTENT = "supportless, fast prototype, structural"
MAX_UPLOAD = 256 * 1024 * 1024  # 256 MiB
SLICE_TIMEOUT_S = 900
NAME_RE = re.compile(r"^[A-Za-z0-9._-]+$")

_print_lock = threading.Lock()


def log(msg):
    with _print_lock:
        print("[serve] " + msg, flush=True)


def sanitize_name(name):
    if not name or name != os.path.basename(name) or "/" in name or "\\" in name:
        return None  # reject anything that is not a plain basename
    if not NAME_RE.match(name) or not name.lower().endswith(".stl"):
        return None
    return name


def run_slice(stl_path, vir_path):
    return subprocess.run(
        [CLI, "slice", stl_path, vir_path, INTENT],
        cwd=REPO, capture_output=True, text=True, timeout=SLICE_TIMEOUT_S,
    )


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *a, **kw):
        super().__init__(*a, directory=REPO, **kw)

    def log_message(self, fmt, *args):  # quieter logs
        log("%s - %s" % (self.address_string(), fmt % args))

    # ------------------------------------------------------------- GET
    def do_GET(self):
        if self.path == "/api/slice/status":
            return self._json(200, {
                "ok": os.path.isfile(CLI),
                "cli": os.path.relpath(CLI, REPO),
                "default_stl": os.path.relpath(DEFAULT_STL, REPO),
                "intent": INTENT,
            })
        if self.path.startswith("/api/slice"):
            return self._json(405, {"error": "use POST /api/slice?name=x.stl (STL body) or POST /api/slice?default=benchy"})
        return super().do_GET()

    # ------------------------------------------------------------ POST
    def do_POST(self):
        if not self.path.startswith("/api/slice"):
            return self._json(404, {"error": "not found"})
        from urllib.parse import urlparse, parse_qs
        q = parse_qs(urlparse(self.path).query)

        tmpdir = tempfile.mkdtemp(prefix="slice-", dir=os.path.join(REPO, "target", "tmp")
                                  if os.path.isdir(os.path.join(REPO, "target")) else None)
        try:
            if "default" in q:
                if not os.path.isfile(DEFAULT_STL):
                    return self._json(404, {"error": "default STL missing: " + os.path.relpath(DEFAULT_STL, REPO)})
                stl_path = DEFAULT_STL
                out_name = "benchy.vir"
            else:
                name = sanitize_name(q.get("name", [None])[0])
                if not name:
                    return self._json(400, {"error": "bad or missing ?name= (must be a .stl basename)"})
                length = int(self.headers.get("Content-Length") or 0)
                if length <= 0:
                    return self._json(400, {"error": "empty body (send the STL bytes)"})
                if length > MAX_UPLOAD:
                    return self._json(413, {"error": "upload too large (>256 MiB)"})
                body = self.rfile.read(length)
                if len(body) != length:
                    return self._json(400, {"error": "truncated body"})
                stl_path = os.path.join(tmpdir, name)
                with open(stl_path, "wb") as fh:
                    fh.write(body)
                out_name = name[:-4] + ".vir"

            vir_path = os.path.join(tmpdir, out_name)
            log("slicing %s (%d bytes) -> %s" % (os.path.basename(stl_path),
                                                 os.path.getsize(stl_path), out_name))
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
            import shutil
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
    log("serving %s on http://%s:%d/  (viewer: /viewer/, slice API: POST /api/slice)" % (REPO, args.host, args.port))
    if not os.path.isfile(CLI):
        log("WARN: %s missing — build it (cargo build --release -p vectra-cli) for the Slice button to work" % os.path.relpath(CLI, REPO))
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
