#!/usr/bin/env python3
"""Auto-updating self-host builder and static server for TesseraSlice `dist/`.

Keeps a self-hosted static `dist/` bundle automatically up to date without a
backend slicer server:
  1. Optional `--git-pull`: polls `origin/<branch>` every `--pull-interval` s
     and fast-forwards cleanly whenever new commits land (when working tree is clean).
  2. File watcher: polls Rust/viewer/STL source mtimes and atomically rebuilds
     `dist/` via `scripts/build-gh-pages.sh` after a short quiet window.
  3. Optional `--serve PORT`: serves `dist/` directly with `application/wasm`
     MIME support, optional HTTPS (`--tls-cert`/`--tls-key`) for WebGPU + Service
     Workers on LAN/Tailscale IPs, and `Cache-Control: no-cache` on `version.json` / `sw.js`.

Usage:
  python3 tools/watch_dist.py --serve 8080 --git-pull
  python3 tools/watch_dist.py --serve 8443 --git-pull --tls-cert cert.pem --tls-key key.pem
  python3 tools/watch_dist.py --serve 8080 --dev          # fast dev WASM rebuilds
  python3 tools/watch_dist.py --git-pull                  # pair with Caddy/Nginx/Tailscale Serve
  python3 tools/watch_dist.py --once                      # build if stale and exit
  python3 tools/watch_dist.py --once --dry-run            # check staleness only
"""
import argparse
import functools
import http.server
import json
import mimetypes
import os
import socketserver
import ssl
import subprocess
import sys
import threading
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BUILD_SCRIPT = os.path.join(REPO, "scripts", "build-gh-pages.sh")
LOG_FILE = os.path.join(REPO, "tools", "watch_dist.log")

WATCH_DIRS = [
    os.path.join(REPO, "crates", "vectra-layer-viz", "src"),
    os.path.join(REPO, "crates", "tessera-render", "src"),
    os.path.join(REPO, "crates", "tessera-slicer", "src"),
    os.path.join(REPO, "crates", "tessera-export", "src"),
    os.path.join(REPO, "crates", "vectra-core", "src"),
    os.path.join(REPO, "crates", "vectra-cli", "src"),
    os.path.join(REPO, "viewer"),
]
WATCH_FILES = [
    os.path.join(REPO, "Cargo.toml"),
    os.path.join(REPO, "Cargo.lock"),
    BUILD_SCRIPT,
    os.path.join(REPO, "tests", "fixtures", "3d_benchy.stl"),
    os.path.join(REPO, "tests", "fixtures", "calibration_cube.stl"),
]
WATCH_EXTS = {".rs", ".wgsl", ".toml", ".html", ".js", ".css", ".json", ".svg", ".stl", ".sh"}
SKIP_DIR_NAMES = {"pkg", "tests", "target", ".git", "node_modules", "__pycache__"}


def log(msg):
    line = "%s [watch-dist] %s" % (time.strftime("%Y-%m-%d %H:%M:%S"), msg)
    print(line, flush=True)
    try:
        with open(LOG_FILE, "a", encoding="utf-8") as fh:
            fh.write(line + "\n")
    except OSError:
        pass


def run_cmd(cmd, cwd=REPO):
    env = dict(os.environ)
    cargo_bin = os.path.expanduser("~/.cargo/bin")
    if os.path.isdir(cargo_bin):
        env["PATH"] = cargo_bin + os.pathsep + env.get("PATH", "")
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)


def iter_watched_files():
    out = []
    for f in WATCH_FILES:
        if os.path.isfile(f):
            out.append(f)
    for root_dir in WATCH_DIRS:
        if not os.path.isdir(root_dir):
            continue
        for dp, dnames, fnames in os.walk(root_dir):
            dnames[:] = [d for d in dnames if d not in SKIP_DIR_NAMES]
            for fn in fnames:
                _, ext = os.path.splitext(fn)
                if ext.lower() in WATCH_EXTS:
                    out.append(os.path.join(dp, fn))
    return out


def take_snapshot():
    snap = {}
    for p in iter_watched_files():
        try:
            snap[p] = os.path.getmtime(p)
        except OSError:
            pass
    return snap


def newest_source_mtime(snap):
    return max(snap.values()) if snap else 0.0


def dist_is_stale(out_dir, snap):
    ver_path = os.path.join(out_dir, "version.json")
    wasm_path = os.path.join(out_dir, "pkg", "vectra_layer_viz_bg.wasm")
    if not (os.path.isfile(ver_path) and os.path.isfile(wasm_path)):
        return True, "missing dist/version.json or dist/pkg/vectra_layer_viz_bg.wasm"
    try:
        dist_mtime = min(os.path.getmtime(ver_path), os.path.getmtime(wasm_path))
    except OSError:
        return True, "cannot stat dist artifacts"
    src_mtime = newest_source_mtime(snap)
    if src_mtime > dist_mtime + 0.5:
        return True, "source files newer than dist/"
    try:
        with open(ver_path, "r", encoding="utf-8") as fh:
            ver = json.load(fh)
        res = run_cmd(["git", "rev-parse", "--short", "HEAD"])
        head = (res.stdout or "").strip()
        if head and ver.get("commit") and ver.get("commit") != head:
            return True, "HEAD %s != dist %s" % (head, ver.get("commit"))
    except Exception:
        pass
    return False, "fresh"


def try_git_pull(branch, dry=False):
    """Fetch origin/<branch> and fast-forward if clean and behind. Returns True if updated."""
    res = run_cmd(["git", "fetch", "origin", branch, "--quiet"])
    if res.returncode != 0:
        log("git fetch origin %s failed: %s" % (branch, (res.stderr or "").strip()[-240:]))
        return False
    local_sha = (run_cmd(["git", "rev-parse", "HEAD"]).stdout or "").strip()
    remote_sha = (run_cmd(["git", "rev-parse", "origin/" + branch]).stdout or "").strip()
    if not local_sha or not remote_sha or local_sha == remote_sha:
        return False
    dirty = (run_cmd(["git", "status", "--porcelain", "--untracked-files=no"]).stdout or "").strip()
    if dirty:
        files = [line.strip() for line in dirty.splitlines() if line.strip()]
        summary = ", ".join(files[:8]) + (" (+%d more)" % (len(files) - 8) if len(files) > 8 else "")
        log("origin/%s has new commit %s, skipping auto-pull (dirty tracked files: %s)" % (branch, remote_sha[:7], summary))
        return False
    if dry:
        log("dry-run: would fast-forward %s -> %s" % (local_sha[:7], remote_sha[:7]))
        return True
    log("new commit on origin/%s (%s -> %s); pulling..." % (branch, local_sha[:7], remote_sha[:7]))
    pull = run_cmd(["git", "pull", "--ff-only", "origin", branch])
    if pull.returncode != 0:
        log("git pull --ff-only failed: %s" % (pull.stderr or "").strip()[-300:])
        return False
    log("fast-forwarded to %s" % remote_sha[:7])
    return True


def rebuild_dist(out_dir, profile, dry=False):
    flag = "--dev" if profile == "dev" else "--release"
    if dry:
        log("dry-run: would run bash scripts/build-gh-pages.sh %s %s" % (out_dir, flag))
        return True
    log("rebuilding %s (%s)..." % (out_dir, profile))
    t0 = time.time()
    res = run_cmd(["bash", BUILD_SCRIPT, out_dir, flag])
    if res.returncode != 0:
        tail = ((res.stderr or "") + "\n" + (res.stdout or "")).strip()[-2000:]
        log("BUILD FAILED (exit %d), previous dist/ kept live:\n%s" % (res.returncode, tail))
        return False
    log("dist/ atomically updated in %.1fs" % (time.time() - t0))
    return True


class StaticDistHandler(http.server.SimpleHTTPRequestHandler):
    extensions_map = {
        **http.server.SimpleHTTPRequestHandler.extensions_map,
        ".wasm": "application/wasm",
        ".js": "application/javascript; charset=utf-8",
        ".mjs": "application/javascript; charset=utf-8",
        ".stl": "model/stl",
        ".vir": "application/octet-stream",
    }

    def __init__(self, *args, directory=None, coi=False, **kwargs):
        self._coi = coi
        super().__init__(*args, directory=directory, **kwargs)

    def end_headers(self):
        path = (self.path or "").split("?", 1)[0]
        if path.endswith("/version.json") or path.endswith("/sw.js") or path in ("/", "/index.html"):
            self.send_header("Cache-Control", "no-cache")
        if self._coi:
            self.send_header("Cross-Origin-Opener-Policy", "same-origin")
            self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        super().end_headers()

    def log_message(self, fmt, *args):
        pass


class ThreadingHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def start_static_server(out_dir, host, port, coi=False, tls_cert=None, tls_key=None):
    os.makedirs(out_dir, exist_ok=True)
    mimetypes.add_type("application/wasm", ".wasm")
    handler = functools.partial(StaticDistHandler, directory=out_dir, coi=coi)
    srv = ThreadingHTTPServer((host, port), handler)
    scheme = "http"
    if tls_cert and tls_key:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(certfile=tls_cert, keyfile=tls_key)
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
        scheme = "https"
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    log("serving %s on %s://%s:%d (coi=%s)" % (out_dir, scheme, host, port, coi))
    if scheme == "http" and host not in ("127.0.0.1", "localhost"):
        log("tip: WebGPU + Service Workers require HTTPS on remote IPs -> run `tailscale serve --bg %d` or pass --tls-cert/--tls-key" % port)
    return srv


def main(argv=None):
    ap = argparse.ArgumentParser(description="Auto-update & rebuild self-hosted TesseraSlice dist/")
    ap.add_argument("--out", default=os.path.join(REPO, "dist"), help="Output dist directory")
    ap.add_argument("--dev", action="store_true", help="Fast dev-profile WASM build (opt-level=3 crates)")
    ap.add_argument("--git-pull", action="store_true", help="Poll origin/<branch> and auto fast-forward")
    ap.add_argument("--branch", default="main", help="Git branch to track with --git-pull (default: main)")
    ap.add_argument("--pull-interval", type=float, default=30.0, help="Seconds between git fetch checks")
    ap.add_argument("--interval", type=float, default=2.0, help="Seconds between local mtime polls")
    ap.add_argument("--quiet-period", type=float, default=3.0, help="Debounce window after last file change")
    ap.add_argument("--serve", type=int, default=0, help="Serve dist/ on this port (0 = disabled)")
    ap.add_argument("--host", default="0.0.0.0", help="Bind address when --serve is enabled")
    ap.add_argument("--tls-cert", default=None, help="Optional PEM certificate for native HTTPS")
    ap.add_argument("--tls-key", default=None, help="Optional PEM private key for native HTTPS")
    ap.add_argument("--coi", action="store_true", help="Send COOP/COEP headers for SharedArrayBuffer")
    ap.add_argument("--once", action="store_true", help="Check/build once and exit")
    ap.add_argument("--dry-run", action="store_true", help="Report actions without mutating git or dist/")
    args = ap.parse_args(argv)

    out_dir = os.path.abspath(args.out)
    profile = "dev" if args.dev else "release"

    if args.serve > 0 and not args.once:
        start_static_server(
            out_dir, args.host, args.serve, coi=args.coi,
            tls_cert=args.tls_cert, tls_key=args.tls_key,
        )

    if args.git_pull:
        try_git_pull(args.branch, dry=args.dry_run)

    snap = take_snapshot()
    stale, reason = dist_is_stale(out_dir, snap)
    if stale:
        log("startup build needed (%s)" % reason)
        rebuild_dist(out_dir, profile, dry=args.dry_run)
        snap = take_snapshot()
    else:
        log("dist/ is fresh at startup")

    if args.once:
        return 0

    last_pull = time.time()
    dirty_since = None
    try:
        while True:  # rattle:allow-unbounded
            time.sleep(max(0.5, args.interval))
            now = time.time()
            if args.git_pull and (now - last_pull) >= max(5.0, args.pull_interval):
                last_pull = now
                if try_git_pull(args.branch, dry=args.dry_run):
                    snap = take_snapshot()
                    rebuild_dist(out_dir, profile, dry=args.dry_run)
                    snap = take_snapshot()
                    dirty_since = None
                    continue

            cur = take_snapshot()
            if cur != snap:
                snap = cur
                dirty_since = now
            elif dirty_since is not None and (now - dirty_since) >= max(0.5, args.quiet_period):
                dirty_since = None
                rebuild_dist(out_dir, profile, dry=args.dry_run)
                snap = take_snapshot()
    except KeyboardInterrupt:
        log("stopping watch_dist")
        return 0


if __name__ == "__main__":
    sys.exit(main())
