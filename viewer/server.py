#!/usr/bin/env python3
"""
Custom HTTP Server with JSON API error logging & reporting endpoint for VectraFW 3D Viewer.
Logs errors with timestamps, client IP, source location, stack trace, and context.
Endpoints:
- POST /api/log-error: Receives client-side error telemetry JSON and logs to console/file.
- GET  /api/errors: Returns recent errors as JSON.
- Static file serving with proper CORS and cache-control headers.
"""

import os
import sys
import json
import logging
from datetime import datetime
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
MAX_RECENT_ERRORS = 100

class ErrorReportingHandler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=DIRECTORY, **kwargs)

    def translate_path(self, path):
        # Normalize paths prefixed with /viewer/ so they resolve correctly to files in DIRECTORY
        if path.startswith("/viewer/"):
            path = "/" + path[len("/viewer/"):]
        elif path == "/viewer":
            path = "/"
        return super().translate_path(path)

    def end_headers(self):
        # Enable CORS and disable aggressive caching for dev/viewer
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.send_header("Cache-Control", "no-cache, no-store, must-revalidate")
        self.send_header("Accept-Ranges", "bytes")
        super().end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        self.end_headers()

    def do_POST(self):
        if self.path == "/api/log-error":
            content_length = int(self.headers.get("Content-Length", 0))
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

            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"status": "logged", "timestamp": timestamp}).encode("utf-8"))
        else:
            self.send_error(404, "Endpoint not found")

    def do_GET(self):
        if self.path == "/api/errors":
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"errors": recent_errors}, indent=2).encode("utf-8"))
        elif self.path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
        else:
            super().do_GET()

    def log_message(self, format, *args):
        logger.info(f"{self.client_address[0]} - {format % args}")

if __name__ == "__main__":
    os.chdir(DIRECTORY)
    server_address = ("", PORT)
    httpd = ThreadingHTTPServer(server_address, ErrorReportingHandler)
    logger.info(f"VectraFW Viewer Server running on http://0.0.0.0:{PORT} (Serving: {DIRECTORY})")
    logger.info(f"Error logging endpoint active at POST http://0.0.0.0:{PORT}/api/log-error")
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        logger.info("Server terminated by user.")
