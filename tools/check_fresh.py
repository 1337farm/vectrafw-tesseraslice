#!/usr/bin/env python3
"""One-shot freshness check: release CLI + benchy.vir AND wasm viewer pkg.

- CLI side: is target/release/vectra-cli (and target/benchy.vir) newer than
  every Rust source that feeds it (all crates EXCEPT vectra-layer-viz)?
- Web side: are the wasm artifact + viewer/pkg/vectra_layer_viz.js
  newer than the vectra-layer-viz sources?

Web edits must not mark the CLI stale (release LTO is minutes; the wasm dev
build is seconds), so the two sides track separate source sets.

Usage:
    python3 tools/check_fresh.py [--json] [--web-only]

Exit 0 when fresh, 1 when stale. --web-only checks just the wasm viewer
side (used by the push gate's self-healing web-pkg step, CLAIM-1146).
No building, no network — pure mtime comparison. The auto-rebuild loop
lives in tools/watch_rebuild.py; this script is the gate/manual probe for it.
"""
import json
import os
import shutil
import subprocess
import sys

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CARGO_BIN = "/home/dan/.cargo/bin"


def source_files():
    """Yield every build-input path: crate sources + manifests."""
    roots = []
    crates_dir = os.path.join(REPO, "crates")
    if os.path.isdir(crates_dir):
        for name in sorted(os.listdir(crates_dir)):
            src = os.path.join(crates_dir, name, "src")
            if os.path.isdir(src):
                roots.append(src)
            manifest = os.path.join(crates_dir, name, "Cargo.toml")
            if os.path.isfile(manifest):
                yield manifest
    for f in ("Cargo.toml", "Cargo.lock"):
        p = os.path.join(REPO, f)
        if os.path.isfile(p):
            yield p
    for root in roots:
        for dirpath, dirnames, filenames in os.walk(root):
            # Never descend into build output or vendored blobs.
            dirnames[:] = [d for d in dirnames if d not in ("target", ".git")]
            for fn in filenames:
                if fn.endswith(".rs"):
                    yield os.path.join(dirpath, fn)


WEB_CRATE = "vectra-layer-viz"


def target_dirs():
    """Candidate cargo target dirs, best first, repo target/ always last.

    The build recipe (scripts/build-layer-viz-wasm.sh) resolves Cargo's real
    target directory via `cargo metadata` (honors CARGO_TARGET_DIR and
    .cargo/config.toml target-dir); the freshness probe must agree with it —
    a hardcoded REPO/target misses builds that went elsewhere (CLAIM-1146:
    /tmp/cargo-target via ~/.cargo/config.toml, then the 29G build drive).
    Every artifact lookup below takes the newest file across all candidates,
    so a legacy copy in repo target/ never reads stale either. `cargo
    metadata --no-deps` takes no build lock and runs in ~1s."""
    dirs = []
    env_td = os.environ.get("CARGO_TARGET_DIR")
    if env_td:
        dirs.append(env_td)
    else:
        search = CARGO_BIN + os.pathsep + os.environ.get("PATH", "")
        cargo = shutil.which("cargo", path=search)
        if cargo:
            try:
                out = subprocess.check_output(
                    [cargo, "metadata", "--no-deps", "--format-version", "1"],
                    cwd=REPO, stderr=subprocess.DEVNULL, timeout=120)
                dirs.append(json.loads(out.decode())["target_directory"])
            except Exception:
                pass
    dirs.append(os.path.join(REPO, "target"))
    seen, uniq = set(), []
    for d in dirs:
        if d and d not in seen:
            seen.add(d)
            uniq.append(d)
    return uniq


def newest_artifact_mtime(relpath):
    """Newest mtime of relpath across every candidate target dir (0.0 if absent)."""
    best = 0.0
    for d in target_dirs():
        try:
            mt = os.path.getmtime(os.path.join(d, relpath))
        except OSError:
            continue
        if mt > best:
            best = mt
    return best


def cli_source_files():
    """Build inputs for target/release/vectra-cli: everything EXCEPT the
    web viewer crate. Editing the wasm-viewer files must not mark the CLI stale — the
    release LTO build is minutes, the wasm dev build is seconds."""
    web_prefix = os.path.join("crates", WEB_CRATE) + os.sep
    web_manifest = os.path.join("crates", WEB_CRATE, "Cargo.toml")
    for p in source_files():
        rel = os.path.relpath(p, REPO)
        if rel == web_manifest or rel.startswith(web_prefix):
            continue
        yield p


def web_source_files():
    """Build inputs for the wasm viewer: vectra-layer-viz sources + manifest + page."""
    crate = os.path.join(REPO, "crates", WEB_CRATE)
    for extra in ("Cargo.toml", "index.html"):
        p = os.path.join(crate, extra)
        if os.path.isfile(p):
            yield p
    src = os.path.join(crate, "src")
    for dirpath, dirnames, filenames in os.walk(src):
        dirnames[:] = [d for d in dirnames if d not in ("target", ".git")]
        for fn in filenames:
            if fn.endswith(".rs"):
                yield os.path.join(dirpath, fn)


def newest_source(paths=None):
    """(path, mtime) of the newest build input, or (None, 0.0).

    `paths`: iterable of files to consider (default: all crate sources).
    Pass `cli_source_files()` / `web_source_files()` for per-side checks.
    """
    best_path, best_mtime = None, 0.0
    for p in source_files() if paths is None else paths:
        try:
            mt = os.path.getmtime(p)
        except OSError:
            continue
        if mt > best_mtime:
            best_path, best_mtime = p, mt
    return best_path, best_mtime


def check():
    """Return (fresh_bool, report_dict). Both sides must be fresh."""
    cli_bin_mtime = newest_artifact_mtime(os.path.join("release", "vectra-cli"))
    vir_mtime = newest_artifact_mtime("benchy.vir")
    wasm_mtime = newest_artifact_mtime(
        os.path.join("wasm32-unknown-unknown", "debug", "vectra_layer_viz.wasm"))
    pkg_js = os.path.join(REPO, "viewer", "pkg", "vectra_layer_viz.js")
    cli_src_path, cli_src_mtime = newest_source(cli_source_files())
    web_src_path, web_src_mtime = newest_source(web_source_files())
    bin_mtime = cli_bin_mtime
    try:
        pkg_mtime = os.path.getmtime(pkg_js)
    except OSError:
        pkg_mtime = 0.0
    cli_reasons = []
    if bin_mtime == 0.0:
        cli_reasons.append("missing target/release/vectra-cli")
    elif cli_src_mtime > bin_mtime:
        cli_reasons.append("source newer than binary: %s" % os.path.relpath(cli_src_path or "?", REPO))
    if vir_mtime == 0.0:
        cli_reasons.append("missing target/benchy.vir")
    elif bin_mtime > 0.0 and vir_mtime < bin_mtime:
        cli_reasons.append("benchy.vir older than vectra-cli binary")
    web_reasons = []
    if wasm_mtime == 0.0:
        web_reasons.append("missing wasm target/wasm32-unknown-unknown/debug/vectra_layer_viz.wasm")
    elif web_src_mtime > wasm_mtime:
        web_reasons.append("web source newer than wasm: %s" % os.path.relpath(web_src_path or "?", REPO))
    if pkg_mtime == 0.0:
        web_reasons.append("missing viewer/pkg/vectra_layer_viz.js (run the watcher or tools/install.sh step 6 + pkg recipe)")
    elif wasm_mtime > 0.0 and pkg_mtime < wasm_mtime:
        web_reasons.append("web pkg older than wasm (re-run wasm-bindgen)")
    reasons = cli_reasons + web_reasons
    src_path, src_mtime = newest_source()
    report = {
        "fresh": not reasons,
        "reasons": reasons,
        "cli_reasons": cli_reasons,
        "web_reasons": web_reasons,
        "newest_source": (os.path.relpath(src_path, REPO) if src_path else None),
        "newest_cli_source": (os.path.relpath(cli_src_path, REPO) if cli_src_path else None),
        "newest_web_source": (os.path.relpath(web_src_path, REPO) if web_src_path else None),
        "cli_built_at": bin_mtime or None,
        "vir_built_at": vir_mtime or None,
        "wasm_built_at": wasm_mtime or None,
        "pkg_built_at": pkg_mtime or None,
    }
    return not reasons, report


def main(argv):
    if "--web-only" in argv:
        # CLAIM-1146: push-gate self-healing step checks the web side alone —
        # CLI-side mtime drift (release LTO is minutes) must never block it.
        _, report = check()
        if report["web_reasons"]:
            print("STALE (web):")
            for r in report["web_reasons"]:
                print("  -", r)
            return 1
        print("FRESH (web): wasm + viewer/pkg newer than vectra-layer-viz sources.")
        return 0
    fresh, report = check()
    if "--json" in argv:
        print(json.dumps(report, indent=1))
    else:
        if fresh:
            print("FRESH: vectra-cli + benchy.vir AND wasm + web pkg are newer than their sources.")
        else:
            print("STALE:")
            for r in report["reasons"]:
                print("  -", r)
            print("Run: python3 tools/watch_rebuild.py --once   (builds, refreshes .vir)")
            print("  or: python3 tools/watch_rebuild.py &          (watch loop, no server needed)")
            print("  web pkg: cargo build -p vectra-layer-viz --target wasm32-unknown-unknown &&")
            print("    tools/wasm-bindgen/bin/wasm-bindgen --target web --out-dir viewer/pkg \\")
            print("      target/wasm32-unknown-unknown/debug/vectra_layer_viz.wasm")
    return 0 if fresh else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
