#!/usr/bin/env python3
"""
Custom HTTP Server with JSON API error logging & reporting endpoint for VectraFW 3D Viewer.
Supports transparent gzip Content-Encoding for pre-compressed static assets (.gx.gz, .vir.gz, etc.)
Integrated with tools/serve.py slice API (/api/slice/*) for live streaming slicing.
Endpoints:
- GET  /api/slice/status: Slicer readiness + constants + cached STL geometry info.
- POST /api/slice/start: Starts streaming background slicing job.
- GET  /api/slice/progress?job=: SSE stream of live per-layer slicing events.
- GET  /api/slice/result?job=: Binary .vir download of finished slice job.
- POST /api/log: Client error and event telemetry stream.
- POST /api/log-error: Receives client-side error telemetry JSON and logs to console/file.
- GET  /api/errors: Returns recent errors as JSON.
- Static file serving with proper CORS, Accept-Encoding gzip support, and cache-control headers.
"""

import os
import sys
import json
import logging
from datetime import datetime
from http.server import HTTPServer, ThreadingHTTPServer, SimpleHTTPRequestHandler
from urllib.parse import urlparse, parse_qs

PORT = 8080
DIRECTORY = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(DIRECTORY, ".."))
LOG_FILE = os.path.join(DIRECTORY, "viewer_errors.log")

TOOLS_DIR = os.path.join(REPO, "tools")
if TOOLS_DIR not in sys.path:
    sys.path.insert(0, TOOLS_DIR)
import serve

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
MAX_RECENT_ERRORS = 100

class ErrorReportingHandler(serve.Handler):
    def __init__(self, *args, **kwargs):
        self._is_gzipped = False
        super().__init__(*args, **kwargs)

    def translate_path(self, path):
        # Strip query strings or hash
        clean_path = path.split('?')[0].split('#')[0]
        if clean_path in ("/", "/index.html"):
            return os.path.join(DIRECTORY, "index.html")
        if clean_path.startswith("/target/"):
            return os.path.join(REPO, clean_path.lstrip("/"))
        if clean_path.startswith("/tools/"):
            return os.path.join(REPO, clean_path.lstrip("/"))
        if clean_path.startswith("/viewer/"):
            rel = clean_path[len("/viewer/"):]
            return os.path.join(DIRECTORY, rel.lstrip("/")) if rel else os.path.join(DIRECTORY, "index.html")
        if clean_path == "/viewer":
            return os.path.join(DIRECTORY, "index.html")
        local_p = os.path.join(DIRECTORY, clean_path.lstrip("/"))
        if os.path.exists(local_p):
            return local_p
        return os.path.join(REPO, clean_path.lstrip("/"))

    def send_head(self):
        """Common code for GET and HEAD commands, with transparent .gz fallback."""
        path = self.translate_path(self.path)
        accept_encoding = self.headers.get("Accept-Encoding", "")

        # Check if client supports gzip and a pre-compressed .gz file exists
        if "gzip" in accept_encoding and os.path.isfile(path + ".gz") and not path.endswith(".gz"):
            gz_path = path + ".gz"
            try:
                f = open(gz_path, "rb")
            except OSError:
                self.send_error(404, "File not found")
                return None

            try:
                fs = os.fstat(f.fileno())
                content_type = self.guess_type(path)
                self.send_response(200)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Encoding", "gzip")
                self.send_header("Content-Length", str(fs[6]))
                self.send_header("Last-Modified", self.date_time_string(fs.st_mtime))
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
        self.send_header("Cache-Control", "no-store, no-cache, must-revalidate, max-age=0")
        self.send_header("Pragma", "no-cache")
        self.send_header("Expires", "0")
        self.send_header("Accept-Ranges", "bytes")
        SimpleHTTPRequestHandler.end_headers(self)

    def do_OPTIONS(self):
        self.send_response(204)
        self.end_headers()

    def do_POST(self):
        u = urlparse(self.path)
        if u.path == "/api/log-error":
            content_length = int(self.headers.get("Content-Length", 0))
            if content_length <= 0 or content_length > 64 * 1024:
                return self._json(400, {"error": "bad log body"})
            post_data = self.rfile.read(content_length)
            
            try:
                error_payload = json.loads(post_data.decode("utf-8"))
            except Exception as e:
                error_payload = {"raw": post_data.decode("utf-8", errors="replace"), "parse_error": str(e)}

            client_ip = self.client_address[0]
            timestamp = datetime.utcnow().isoformat() + "Z"
            
            record = {
                "timestamp": timestamp,
                "client_ip": client_ip,
                "data": error_payload
            }
            recent_errors.append(record)
            if len(recent_errors) > MAX_RECENT_ERRORS:
                recent_errors.pop(0)

            # Structured log output
            logger.error(f"[FRONTEND ERROR from {client_ip}] {json.dumps(error_payload, indent=2)}")
            serve.append_client_log({"level": "error", "source": "client_error", "ip": client_ip, "data": error_payload})

            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"status": "logged", "timestamp": timestamp}).encode("utf-8"))
        else:
            super().do_POST()

    def do_GET(self):
        u = urlparse(self.path)
        if u.path == "/api/errors":
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"errors": recent_errors}, indent=2).encode("utf-8"))
        elif u.path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
        else:
            super().do_GET()

    def do_HEAD(self):
        self.do_GET()

    def log_message(self, format, *args):
        logger.info(f"{self.client_address[0]} - {format % args}")

if __name__ == "__main__":
    os.chdir(DIRECTORY)
    os.makedirs(os.path.join(REPO, "target", "tmp"), exist_ok=True)
    # SECURITY (WEB-07): bind loopback by default; the error-log API has no auth.
    import os as _os
    bind_host = _os.environ.get("VIEWER_BIND", "127.0.0.1")
    server_address = (bind_host, PORT)
    httpd = ThreadingHTTPServer(server_address, ErrorReportingHandler)
    logger.info(f"VectraFW Viewer Server running on http://0.0.0.0:{PORT} (Serving: {DIRECTORY} + {REPO})")
    logger.info(f"Slice API active (/api/slice/*) with streaming background jobs")
    logger.info(f"Error logging endpoint active at POST http://0.0.0.0:{PORT}/api/log-error")
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        logger.info("Server terminated by user.")
