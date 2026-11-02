#!/usr/bin/env python3
"""
Custom HTTP Server with JSON API error logging & reporting endpoint for VectraFW 3D Viewer.
Supports transparent gzip Content-Encoding for pre-compressed static assets (.vir.gz, etc.)
Endpoints:
- POST /api/log-error: Receives client-side error telemetry JSON and logs to console/file.
- GET  /api/errors: Returns recent errors as JSON.
- Static file serving with proper CORS, Accept-Encoding gzip support, and cache-control headers.
"""

import os
import sys
import json
import html
import gzip
import shutil
import logging
import threading
from datetime import datetime, timezone
from http.server import HTTPServer, ThreadingHTTPServer, SimpleHTTPRequestHandler

PORT = 8080
DIRECTORY = os.path.dirname(os.path.abspath(__file__))
LOG_FILE = os.path.join(DIRECTORY, "viewer_errors.log")

# Rotate log file if > 5 MB
if os.path.exists(LOG_FILE) and os.path.getsize(LOG_FILE) > 5 * 1024 * 1024:
    try:
        os.rename(LOG_FILE, LOG_FILE + ".old")
    except Exception:
        pass

# Setup logging
logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [%(levelname)s] %(message)s",
    handlers=[
        logging.StreamHandler(sys.stdout),
        logging.FileHandler(LOG_FILE, encoding="utf-8")
    ]
)
logger = logging.getLogger("ViewerServer")

recent_errors = []
MAX_RECENT_ERRORS = 50

# Guarded, freshness-checked gzip transcode cache. A stale .gz next to a
# regenerated .vir used to be served silently, which made the browser render an
# entirely different slice than the file on disk.
_gzip_lock = threading.Lock()
GZIP_MIN_BYTES = 4096
GZIP_LEVEL = 6


def ensure_gzip(path):
    """Return a .gz path newer than `path`, building it atomically if needed."""
    gz_path = path + ".gz"
    try:
        src = os.stat(path)
        if os.path.isfile(gz_path):
            dst = os.stat(gz_path)
            if dst.st_size > 0 and dst.st_mtime >= src.st_mtime:
                return gz_path

        with _gzip_lock:
            src = os.stat(path)
            if os.path.isfile(gz_path):
                dst = os.stat(gz_path)
                if dst.st_size > 0 and dst.st_mtime >= src.st_mtime:
                    return gz_path

            tmp = "%s.tmp%d" % (gz_path, os.getpid())
            with open(path, "rb") as src_f, gzip.open(tmp, "wb", compresslevel=GZIP_LEVEL) as dst_f:
                shutil.copyfileobj(src_f, dst_f, 1 << 20)
            if os.path.getsize(path) != src.st_size:
                os.unlink(tmp)
                return None
            os.replace(tmp, gz_path)
        return gz_path
    except OSError as exc:
        logger.warning("gzip transcode failed for %s: %s", path, exc)
        return None


REPO_DIR = os.path.dirname(DIRECTORY)
# Files the auto-reload poller watches. Change = browser reloads.
WATCH_FILES = (
    "index.html",
    "bead_material.js",
    "bead_physics.js",
    "spline_tess.js",
    "arch_visualizer.js",
    "viz_util.js",
)


def git_head():
    import subprocess
    try:
        out = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=REPO_DIR,
            capture_output=True,
            text=True,
            timeout=5,
        )
        return out.stdout.strip() if out.returncode == 0 else None
    except Exception:
        return None


def source_signature():
    sig = {}
    for name in WATCH_FILES:
        p = os.path.join(DIRECTORY, name)
        try:
            st = os.stat(p)
            sig[name] = "%d-%d" % (int(st.st_mtime), st.st_size)
        except OSError:
            sig[name] = None
    return sig


def version_info():
    return {
        "head": git_head(),
        "files": source_signature(),
        "time": datetime.now(timezone.utc).isoformat(),
    }


def auto_pull_loop(interval_s=60):
    """Background: keep local main at latest origin/master (fast-forward only)."""
    import subprocess
    import time
    while True:
        try:
            time.sleep(interval_s)
            if os.environ.get("VIEWER_AUTO_PULL", "1") != "1":
                continue
            r = subprocess.run(
                ["git", "pull", "--ff-only", "origin", "master"],
                cwd=REPO_DIR,
                capture_output=True,
                text=True,
                timeout=60,
            )
            if "Already up to date" not in (r.stdout + r.stderr):
                logger.info("auto-pull: %s", (r.stdout + r.stderr).strip()[:300])
        except Exception as exc:
            logger.warning("auto-pull failed: %s", exc)


class ErrorReportingHandler(SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def __init__(self, *args, **kwargs):
        self._is_gzipped = False
        super().__init__(*args, directory=DIRECTORY, **kwargs)

    def translate_path(self, path):
        # Strip query strings or hash
        clean_path = path.split('?')[0].split('#')[0]
        if clean_path.startswith("/viewer/"):
            clean_path = "/" + clean_path[len("/viewer/"):]
        elif clean_path == "/viewer":
            clean_path = "/"
        return super().translate_path(clean_path)

    def send_head(self):
        """Common code for GET and HEAD commands, with transparent gzip."""
        path = self.translate_path(self.path)
        accept_encoding = self.headers.get("Accept-Encoding", "")

        # Serve (and if needed rebuild) a gzip copy for large static assets.
        # Revalidation via ETag keeps reloads free while never serving stale data.
        if ("gzip" in accept_encoding
                and not path.endswith(".gz")
                and os.path.isfile(path)
                and os.path.getsize(path) >= GZIP_MIN_BYTES):
            gz_path = ensure_gzip(path)
            if gz_path:
                try:
                    f = open(gz_path, "rb")
                except OSError:
                    f = None
                if f:
                    try:
                        fs = os.fstat(f.fileno())
                        etag = '"%x-%x"' % (int(fs.st_mtime), fs.st_size)
                        if self.headers.get("If-None-Match") == etag:
                            self.send_response(304)
                            self.send_header("ETag", etag)
                            self.send_header("Vary", "Accept-Encoding")
                            f.close()
                            self.end_headers()
                            return None
                        self.send_response(200)
                        self.send_header("Content-Type", self.guess_type(path))
                        self.send_header("Content-Encoding", "gzip")
                        self.send_header("Content-Length", str(fs[6]))
                        self.send_header("Last-Modified", self.date_time_string(fs.st_mtime))
                        self.send_header("ETag", etag)
                        self.send_header("Vary", "Accept-Encoding")
                        self.end_headers()
                        return f
                    except Exception:
                        f.close()
                        raise

        return super().send_head()

    def end_headers(self):
        # Enable CORS and disable aggressive caching for dev/viewer
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type, Accept-Encoding, Range")
        # Store, but always revalidate: full .vir reloads become 304s.
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Accept-Ranges", "bytes")
        super().end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        self.end_headers()

    def do_POST(self):
        if self.path == "/api/log-error":
            content_length = int(self.headers.get("Content-Length", 0))
            if content_length > 65536:
                self.send_error(413, "Request entity too large")
                return
            post_data = self.rfile.read(content_length)
            
            try:
                error_payload = json.loads(post_data.decode("utf-8"))
            except Exception as e:
                error_payload = {"raw": post_data.decode("utf-8", errors="replace"), "parse_error": str(e)}

            client_ip = self.client_address[0]
            timestamp = datetime.now(timezone.utc).isoformat()
            
            def truncate_strings(obj, max_len=2048):
                if isinstance(obj, str):
                    escaped = html.escape(obj)
                    return escaped[:max_len] + "..." if len(escaped) > max_len else escaped
                elif isinstance(obj, dict):
                    return {k: truncate_strings(v, max_len) for k, v in obj.items()}
                elif isinstance(obj, list):
                    return [truncate_strings(i, max_len) for i in obj]
                return obj
            error_payload = truncate_strings(error_payload)

            record = {
                "timestamp": timestamp,
                "client_ip": client_ip,
                "data": error_payload
            }
            recent_errors.append(record)
            if len(recent_errors) > MAX_RECENT_ERRORS:
                recent_errors.pop(0)

            # Extract line, column and filename for clean location prefix
            line = error_payload.get("line") or (isinstance(error_payload.get("details"), dict) and error_payload["details"].get("lineno"))
            col = error_payload.get("column") or (isinstance(error_payload.get("details"), dict) and error_payload["details"].get("colno"))
            filename = error_payload.get("filename") or (isinstance(error_payload.get("details"), dict) and error_payload["details"].get("filename"))
            loc_str = ""
            if line is not None:
                loc_str = f" at {filename or 'script'}:{line}" + (f":{col}" if col else "")

            # Structured log output
            logger.error(f"[FRONTEND ERROR from {client_ip}{loc_str}] {json.dumps(error_payload, indent=2)}")

            resp_bytes = json.dumps({"status": "logged", "timestamp": timestamp}).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(resp_bytes)))
            self.end_headers()
            self.wfile.write(resp_bytes)
        elif self.path.startswith("/api/slice-stream") or self.path.startswith("/api/optimize-stream"):
            self.handle_slice_stream()
        elif self.path == "/api/slice":
            import subprocess
            logger.info("Executing live slice job: vectra-cli slice 3d_benchy.stl benchy.vir...")
            root_dir = os.path.dirname(DIRECTORY)
            cli_bin = os.path.join(root_dir, "target", "release", "vectra-cli")
            stl_file = os.path.join(root_dir, "tests", "fixtures", "3d_benchy.stl")
            vir_file = os.path.join(DIRECTORY, "benchy.vir")

            t0 = datetime.utcnow()
            try:
                res = subprocess.run([cli_bin, "slice", stl_file, vir_file], capture_output=True, text=True, check=True)
                duration = (datetime.utcnow() - t0).total_seconds()
                logger.info(f"Live slice completed in {duration:.2f}s")
                resp_bytes = json.dumps({
                    "status": "ok",
                    "duration_s": duration,
                    "stdout": res.stdout,
                    "layers": 211,
                    "file": "benchy.vir"
                }).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(resp_bytes)))
                self.end_headers()
                self.wfile.write(resp_bytes)
            except Exception as e:
                logger.error(f"Live slice failed: {e}")
                err_bytes = json.dumps({"status": "error", "message": str(e)}).encode("utf-8")
                self.send_response(500)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(err_bytes)))
                self.end_headers()
                self.wfile.write(err_bytes)
        else:
            self.send_error(404, "Endpoint not found")

    def handle_slice_stream(self):
        """Streams real-time raw slicing & optimization stages and individual layer toolpaths via Server-Sent Events (SSE)."""
        import subprocess
        is_optimize = "/api/optimize-stream" in self.path or "optimize" in self.path
        cmd_name = "optimize" if is_optimize else "slice"
        logger.info(f"Executing pure raw process & stage streaming {cmd_name} job: vectra-cli {cmd_name} ... --stream")
        root_dir = os.path.dirname(DIRECTORY)
        cli_bin = os.path.join(root_dir, "target", "release", "vectra-cli")
        stl_file = os.path.join(root_dir, "tests", "fixtures", "3d_benchy.stl")
        vir_file = os.path.join(DIRECTORY, "benchy.vir")

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-cache, no-transform")
        self.send_header("Connection", "close")
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("X-Accel-Buffering", "no")
        self.end_headers()

        proc = None
        try:
            cmd_args = [cli_bin, cmd_name, stl_file, vir_file, "fast prototype, structural", "--stream"]
            proc = subprocess.Popen(
                cmd_args,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                bufsize=1
            )

            while True:
                line = proc.stdout.readline()
                if not line:
                    break
                clean = line.strip()
                if clean:
                    chunk = f"data: {clean}\n\n".encode("utf-8")
                    self.wfile.write(chunk)
                    self.wfile.flush()

            proc.wait()

        except Exception as e:
            logger.error(f"Streaming {cmd_name} execution failed: {e}")
            try:
                err_chunk = f"data: {{\"event\":\"error\",\"message\":\"{str(e)}\"}}\n\n".encode("utf-8")
                self.wfile.write(err_chunk)
                self.wfile.flush()
            except Exception:
                pass
        finally:
            # Always reap/terminate the child slicer process so a client
            # disconnect (broken pipe / connection reset) cannot leave it
            # orphaned and consuming CPU/file descriptors.
            if proc is not None and proc.poll() is None:
                try:
                    proc.terminate()
                    proc.wait(timeout=3)
                except Exception:
                    try:
                        proc.kill()
                    except Exception:
                        pass
            self.close_connection = True

    def do_GET(self):
        if self.path.startswith("/api/slice-stream") or self.path.startswith("/api/optimize-stream"):
            self.handle_slice_stream()
        elif self.path.split('?')[0].split('#')[0] == "/api/model.stl":
            # Original sliced mesh (binary STL) for the model-ghost overlay.
            # Served raw (no gzip transcode): the hand-rolled parser in
            # index.html reads the exact binary STL byte layout.
            root_dir = os.path.dirname(DIRECTORY)
            stl_path = os.path.join(root_dir, "tests", "fixtures", "3d_benchy.stl")
            try:
                size = os.path.getsize(stl_path)
                with open(stl_path, "rb") as f:
                    body = f.read()
                if len(body) != size:
                    raise OSError("size changed during read")
                self.send_response(200)
                self.send_header("Content-Type", "model/stl")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Accept-Ranges", "bytes")
                self.end_headers()
                self.wfile.write(body)
            except OSError as exc:
                logger.error("model.stl unavailable: %s", exc)
                self.send_error(404, "model STL not found")
        elif self.path.startswith("/api/version"):
            resp_bytes = json.dumps(version_info()).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(resp_bytes)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(resp_bytes)
        elif self.path == "/api/errors":
            resp_bytes = json.dumps({"errors": recent_errors}, indent=2).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(resp_bytes)))
            self.end_headers()
            self.wfile.write(resp_bytes)
        elif self.path == "/api/slice":
            self.do_POST()
        elif self.path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
        else:
            super().do_GET()

    def log_message(self, format, *args):
        logger.info(f"{self.client_address[0]} - {format % args}")

if __name__ == "__main__":
    os.chdir(DIRECTORY)
    logger.info("viewer HEAD: %s (auto-pull=%s)", git_head(), os.environ.get("VIEWER_AUTO_PULL", "1"))
    _puller = threading.Thread(target=auto_pull_loop, daemon=True)
    _puller.start()
    server_address = ("", PORT)
    httpd = ThreadingHTTPServer(server_address, ErrorReportingHandler)
    logger.info(f"VectraFW Viewer Server running on http://0.0.0.0:{PORT} (Serving: {DIRECTORY})")
    logger.info(f"Error logging endpoint active at POST http://0.0.0.0:{PORT}/api/log-error")
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        logger.info("Server terminated by user.")
