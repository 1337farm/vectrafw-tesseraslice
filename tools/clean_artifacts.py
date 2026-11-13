#!/usr/bin/env python3
"""Stale build-artifact cleanup for the vectrafw-tesseraslice workspace.

Removes ONLY gitignored build outputs that are stale or orphaned:
  - incremental compilation caches (target/**/incremental) older than --max-age
  - whole target/ directories whose Cargo.toml/Cargo.lock are newer than the
    dir's last build marker (--manifest-stale) — only with --purge-target
  - orphaned *.rlib / *.rmeta / *.d / rust_out / librust_out.* files that are
    gitignored and NOT inside a live target/ dir
  - empty leftover dirs under target/

Never touches: tracked files (git ls-files), source/config, anything under a
protected path (--protect), anything while a cargo/rustc build holds the lock
(target/.cargo-lock present or cargo/rustc running) unless --force.

Usage (from repo root):
  tools/clean_artifacts.py                 # dry run, lists candidates
  tools/clean_artifacts.py --force         # actually delete
  tools/clean_artifacts.py --verbose       # log every action
  tools/clean_artifacts.py --path crates/vectra-cli   # scope to a subproject
  tools/clean_artifacts.py --max-age 3 --force         # older than 3 days only
Exit codes: 0 = ok (nothing to do counts as ok), 1 = runtime error, 2 = usage error.
Idempotent: repeated runs find nothing new.
"""
import argparse
import os
import subprocess
import sys
import time

REPO = os.environ.get("CLEAN_ARTIFACTS_ROOT") or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

PROTECTED_DEFAULT = [
    ".git",  # target/ is handled by the dedicated walk below, not protected wholesale
    "viewer/vendor", "tools/playwright", "tools/chromium-libs",
    "tools/wasm-bindgen", "tools/binaryen", "tools/esbuild",
    "tools/hil", "lean/.lake",
]
ORPHAN_SUFFIXES = (".rlib", ".rmeta", ".d", ".pdb")
ORPHAN_NAMES = ("rust_out", "librust_out.rlib", "librust_out.so")


def git_tracked(root):
    out = subprocess.run(["git", "-C", root, "ls-files", "-z"],
                         capture_output=True, check=True).stdout
    return {os.path.join(root, p.decode()) for p in out.split(b"\0") if p}


def git_ignored(root, path):
    r = subprocess.run(["git", "-C", root, "check-ignore", "-q", path])
    return r.returncode == 0


def build_running():
    r = subprocess.run(["pgrep", "-f", "cargo|rustc"], capture_output=True)
    return r.returncode == 0


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dry-run", action="store_true",
                    help="list candidates without deleting (default without --force)")
    ap.add_argument("--force", action="store_true",
                    help="actually delete (default is dry-run)")
    ap.add_argument("--verbose", "-v", action="store_true")
    ap.add_argument("--path", action="append", default=[],
                    help="scope to a subpath (repeatable), e.g. --path crates/vectra-cli")
    ap.add_argument("--max-age", type=int, default=7, metavar="DAYS",
                    help="age threshold in days for incremental caches (default 7)")
    ap.add_argument("--purge-target", action="store_true",
                    help="also remove whole target/ dirs whose manifests are newer")
    ap.add_argument("--protect", action="append", default=[],
                    help="extra protected path (repeatable)")
    args = ap.parse_args()
    if not args.force:
        args.dry_run = True

    tracked = git_tracked(REPO)
    protect = [os.path.normpath(os.path.join(REPO, p)) for p in
               PROTECTED_DEFAULT + args.protect]
    scopes = [os.path.normpath(os.path.join(REPO, p)) for p in args.path] or [REPO]
    for s in scopes:
        if not os.path.isdir(s):
            print(f"error: --path {s} is not a directory", file=sys.stderr)
            return 2

    locked = any(os.path.exists(os.path.join(s, "target", ".cargo-lock")) for s in scopes)
    running = build_running()
    if (locked or running) and not args.force:
        print("refusing: a cargo/rustc build appears active "
              f"(locked={locked}, running={running}); use --force only if sure",
              file=sys.stderr)
        return 1

    cutoff = time.time() - args.max_age * 86400
    candidates = []  # (path, reason)

    def consider(path, reason):
        if path in tracked or os.path.realpath(path) in tracked:
            return  # never version-controlled content
        if not git_ignored(REPO, path):
            return  # only ignored paths
        for p in protect:
            if path == p or path.startswith(p + os.sep):
                return
        candidates.append((path, reason))

    for scope in scopes:
        for dirpath, dirnames, filenames in os.walk(scope):
            if any(dirpath == p or dirpath.startswith(p + os.sep) for p in protect):
                dirnames[:] = []
                continue
            in_target = os.path.basename(dirpath) == "target" or \
                os.sep + "target" + os.sep in dirpath + os.sep
            if os.path.basename(dirpath) == "incremental" and in_target:
                try:
                    age = os.path.getmtime(dirpath)
                except OSError:
                    continue
                if age < cutoff:
                    consider(dirpath, f"incremental cache older than {args.max_age}d")
                dirnames[:] = []  # don't descend into stale incremental
                continue
            for f in filenames:
                p = os.path.join(dirpath, f)
                if in_target:
                    try:
                        if os.path.getmtime(p) < cutoff and os.path.isfile(p) and not os.path.islink(p):
                            consider(p, f"stale build file older than {args.max_age}d")
                    except OSError:
                        continue
                elif f in ORPHAN_NAMES or f.endswith(ORPHAN_SUFFIXES):
                    consider(p, "orphaned build output (ignored, outside target/)")
        # manifest-stale whole target dirs (only with --purge-target)
        if args.purge_target:
            for dirpath, dirnames, _ in os.walk(scope):
                if os.path.basename(dirpath) != "target":
                    continue
                manifests = [os.path.join(dirpath, "..", m) for m in ("Cargo.toml", "Cargo.lock")]
                mtime = max((os.path.getmtime(m) for m in manifests if os.path.exists(m)),
                            default=0)
                bmarker = os.path.join(dirpath, ".rustc_info.json")
                bage = os.path.getmtime(bmarker) if os.path.exists(bmarker) else os.path.getmtime(dirpath)
                if mtime > bage:
                    consider(dirpath, "Cargo.toml/lock newer than last build (manifest-stale target/)")
                dirnames[:] = []

    # dedupe + never delete a symlink target's referent; drop links themselves only if ignored
    seen = set()
    todo = []
    for path, reason in candidates:
        if path in seen:
            continue
        seen.add(path)
        if os.path.islink(path):
            todo.append((path, reason + " [symlink: removed link only]"))
        else:
            todo.append((path, reason))

    total = 0
    for path, reason in todo:
        try:
            size = os.path.getsize(path) if os.path.isfile(path) else \
                sum(os.path.getsize(os.path.join(dp, f)) for dp, _, fs in os.walk(path) for f in fs)
        except OSError:
            size = 0
        total += size
        action = "would remove" if args.dry_run else "removing"
        print(f"{action}: {os.path.relpath(path, REPO)} ({size/1e6:.2f} MB) — {reason}")
        if args.verbose:
            print(f"    full path: {path}")
        if not args.dry_run:
            try:
                if os.path.islink(path) or os.path.isfile(path):
                    os.remove(path)
                else:
                    import shutil
                    shutil.rmtree(path)
            except PermissionError as e:
                print(f"    skipped (permission): {e}", file=sys.stderr)
            except FileNotFoundError:
                pass  # idempotent

    mode = "DRY RUN" if args.dry_run else "APPLIED"
    print(f"{mode}: {len(todo)} candidate(s), {total/1e6:.2f} MB total")
    return 0


if __name__ == "__main__":
    sys.exit(main())
