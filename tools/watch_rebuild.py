#!/usr/bin/env python3
"""Watch Rust sources and auto-rebuild stale artifacts (CLI + benchy.vir + web pkg).

The stale-binary incident (a pre-skin-fix .vir was served for a day
because target/release/vectra-cli predated the sources) must not recur:
this loop polls crate mtimes every few seconds and, after a quiescence
window with no further edits, rebuilds whatever is stale:

- CLI side (non-web sources changed): `cargo build --release -p vectra-cli`
  and regenerate `target/benchy.vir` (ex-`viewer/benchy.vir`; the legacy
  viewer is deleted — the smoke harness loads the .vir by local path).
- Web side (crates/vectra-layer-viz/** changed): `cargo build -p vectra-layer-viz
  --target wasm32-unknown-unknown` (dev profile, seconds) + `wasm-bindgen
  --target web` into `viewer/pkg/`. Web edits never trigger the
  release CLI build.

Freshness split lives in tools/check_fresh.py (`cli_reasons` / `web_reasons`).

Usage:
    python3 tools/watch_rebuild.py [--once] [--dry-run] [--interval S] [--quiet-period S]
    tools/watch_rebuild.py --once        # build-if-stale once, then exit
    tools/watch_rebuild.py --once --dry-run  # report what WOULD happen, change nothing

    python3 tools/watch_rebuild.py &       # watcher in background (no server needed)

State: in-memory only (a restart rebuilds if stale — safe default).
Logs to stdout and tools/watch_rebuild.log (git-ignored).
"""
import os
import importlib
import subprocess
import threading
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOG_FILE = os.path.join(REPO, "tools", "watch_rebuild.log")
CARGO_BIN = "/home/dan/.cargo/bin"

sys.path.insert(0, os.path.join(REPO, "tools"))
_check_fresh = importlib.import_module("check_fresh")
check, source_files = _check_fresh.check, _check_fresh.source_files


def log(msg):
    line = "%s [watch] %s" % (time.strftime("%Y-%m-%d %H:%M:%S"), msg)
    print(line, flush=True)
    try:
        with open(LOG_FILE, "a", encoding="utf-8") as f:
            f.write(line + "\n")
    except OSError:
        pass


def run(cmd, **kw):
    env = dict(os.environ)
    env["PATH"] = CARGO_BIN + os.pathsep + env.get("PATH", "")
    return subprocess.run(cmd, cwd=REPO, env=env, capture_output=True, text=True, **kw)


def rebuild_once(dry=False):
    """cargo build + benchy.vir regen. Returns True when both are fresh."""
    if dry:
        log("dry-run: would run `cargo build --release -p vectra-cli` + vir regen")
        return False
    log("sources changed -> cargo build --release -p vectra-cli ...")
    t0 = time.time()
    res = run([os.path.join(CARGO_BIN, "cargo"), "build", "--release", "-p", "vectra-cli"])
    if res.returncode != 0:
        tail = (res.stderr or "")[-2000:]
        log("BUILD FAILED (exit %d), keeping old binary:\n%s" % (res.returncode, tail))
        return False
    log("build ok in %.0fs; regenerating target/benchy.vir ..." % (time.time() - t0))
    cli = os.path.join(REPO, "target", "release", "vectra-cli")
    stl = os.path.join(REPO, "tests", "fixtures", "3d_benchy.stl")
    vir = os.path.join(REPO, "target", "benchy.vir")
    res = run([cli, "optimize", stl, vir, "fast prototype, structural", "--stream"])
    if res.returncode != 0:
        log("vir regen FAILED (exit %d): %s" % (res.returncode, (res.stderr or "")[-1000:]))
        return False
    log("benchy.vir refreshed")
    return True


def rebuild_web(dry=False):
    """wasm dev build + wasm-bindgen pkg. Returns True when pkg is fresh."""
    wbg = os.path.join(REPO, "tools", "wasm-bindgen", "bin", "wasm-bindgen")
    if dry:
        log("dry-run: would run cargo build -p vectra-layer-viz --target wasm32-unknown-unknown + wasm-bindgen pkg")
        return False
    if not os.path.isfile(wbg):
        log("web: wasm-bindgen missing — run bash tools/install.sh (step 6); skipping web pkg (CLI refresh unaffected)")
        return False
    log("web sources changed -> cargo build -p vectra-layer-viz --target wasm32-unknown-unknown ...")
    t0 = time.time()
    res = run([os.path.join(CARGO_BIN, "cargo"), "build", "-p", "vectra-layer-viz",
               "--target", "wasm32-unknown-unknown"])
    if res.returncode != 0:
        tail = (res.stderr or "")[-2000:]
        log("WEB BUILD FAILED (exit %d), keeping old pkg:\n%s" % (res.returncode, tail))
        return False
    log("web build ok in %.0fs; running wasm-bindgen ..." % (time.time() - t0))
    wasm = os.path.join(REPO, "target", "wasm32-unknown-unknown", "debug", "vectra_layer_viz.wasm")
    pkgdir = os.path.join(REPO, "viewer", "pkg")
    res = run([wbg, "--target", "web", "--out-dir", pkgdir, wasm])
    if res.returncode != 0:
        log("wasm-bindgen FAILED (exit %d): %s" % (res.returncode, (res.stderr or "")[-1000:]))
        return False
    log("web pkg refreshed")
    return True


def refresh(report, dry=False):
    """Rebuild each stale side (CLI+vir, web pkg). Returns True when all fresh."""
    ok = True
    if report.get("cli_reasons"):
        log("stale: %s" % "; ".join(report["cli_reasons"]))
        ok = rebuild_once(dry=dry) and ok
    if report.get("web_reasons"):
        log("stale: %s" % "; ".join(report["web_reasons"]))
        ok = rebuild_web(dry=dry) and ok
    return ok


def snapshot():
    """mtime snapshot dict path->mtime for change detection."""
    snap = {}
    for p in source_files():
        try:
            snap[p] = os.path.getmtime(p)
        except OSError:
            pass
    return snap


def changed_since(snap):
    """True if any watched file is new, modified, or deleted vs snapshot."""
    cur = snapshot()
    if set(cur) != set(snap):
        return True
    return any(cur[p] != snap[p] for p in cur)


def main(argv):
    once = "--once" in argv
    dry = "--dry-run" in argv
    interval = 2.0
    quiet = 5.0
    for a in argv:
        if a.startswith("--interval="):
            interval = max(1.0, float(a.split("=", 1)[1]))
        if a.startswith("--quiet-period="):
            quiet = max(1.0, float(a.split("=", 1)[1]))

    fresh, report = check()
    if fresh:
        log("tree fresh at startup (binaries + .vir + web pkg newer than their sources)")
    else:
        log("stale at startup: %s" % "; ".join(report["reasons"]))
        if refresh(report, dry=dry):
            log("startup refresh complete")
        elif dry:
            pass
        else:
            log("startup refresh FAILED (see above); will retry on next change")
        if once:
            return 0 if dry else 1

    if once:
        return 0

    snap = snapshot()
    last_change = 0.0
    log("watching %d source files (poll %.0fs, quiet %.0fs)" % (len(snap), interval, quiet))
    stop_ev = threading.Event()
    while not stop_ev.wait(interval):
        if changed_since(snap):
            snap = snapshot()
            last_change = time.time()
            continue
        if last_change and time.time() - last_change >= quiet:
            last_change = 0.0
            log("edit quiescence reached; checking freshness ...")
            _, report = check()
            if refresh(report, dry=dry):
                log("refresh complete; resuming watch")
            else:
                log("refresh failed or nothing stale; resuming watch (will retry on next change)")
            snap = snapshot()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
