#!/usr/bin/env python3
"""One-shot freshness check: is target/release/vectra-cli (and viewer/benchy.vir)
newer than every Rust source that feeds it?

Usage:
    python3 tools/check_fresh.py [--json]

Exit 0 when fresh, 1 when stale (missing binary, older binary, or older .vir).
No building, no network — pure mtime comparison. The auto-rebuild loop lives
in tools/watch_rebuild.py; this script is the gate/manual probe for it.
"""
import json
import os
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


def newest_source():
    """(path, mtime) of the newest build input, or (None, 0.0)."""
    best_path, best_mtime = None, 0.0
    for p in source_files():
        try:
            mt = os.path.getmtime(p)
        except OSError:
            continue
        if mt > best_mtime:
            best_path, best_mtime = p, mt
    return best_path, best_mtime


def check():
    """Return (fresh_bool, report_dict)."""
    cli_bin = os.path.join(REPO, "target", "release", "vectra-cli")
    vir_file = os.path.join(REPO, "viewer", "benchy.vir")
    src_path, src_mtime = newest_source()
    try:
        bin_mtime = os.path.getmtime(cli_bin)
    except OSError:
        bin_mtime = 0.0
    try:
        vir_mtime = os.path.getmtime(vir_file)
    except OSError:
        vir_mtime = 0.0
    reasons = []
    if bin_mtime == 0.0:
        reasons.append("missing target/release/vectra-cli")
    elif src_mtime > bin_mtime:
        reasons.append("source newer than binary: %s" % os.path.relpath(src_path or "?", REPO))
    if vir_mtime == 0.0:
        reasons.append("missing viewer/benchy.vir")
    elif bin_mtime > 0.0 and vir_mtime < bin_mtime:
        reasons.append("benchy.vir older than vectra-cli binary")
    report = {
        "fresh": not reasons,
        "reasons": reasons,
        "newest_source": (os.path.relpath(src_path, REPO) if src_path else None),
        "cli_built_at": bin_mtime or None,
        "vir_built_at": vir_mtime or None,
    }
    return not reasons, report


def main(argv):
    fresh, report = check()
    if "--json" in argv:
        print(json.dumps(report, indent=1))
    else:
        if fresh:
            print("FRESH: vectra-cli + benchy.vir are newer than all crate sources.")
        else:
            print("STALE:")
            for r in report["reasons"]:
                print("  -", r)
            print("Run: bash tools/serve.sh   (builds, refreshes .vir, serves)")
            print("  or: python3 tools/watch_rebuild.py --once")
    return 0 if fresh else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
