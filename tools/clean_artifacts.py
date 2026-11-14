#!/usr/bin/env python3
"""Stale build-artifact cleanup planner for git workspaces.

Phases, in order:
  1. Disk inspection first (os.statvfs, no temp inflation).
  2. Fast parallel repo crawl with early pruning.
  3. Per-repo benefit analysis split safe vs review.
  4. Two-layer compact output: top summary, then per-repo + final plan.

Never deletes without --force. Default is dry-run planning only.
Idempotent: repeated runs find nothing new.
"""
import argparse
import concurrent.futures
import os
import shutil
import subprocess
import sys
import time

REPO = os.environ.get("CLEAN_ARTIFACTS_ROOT") or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

PROTECTED_DEFAULT = [
    ".git",
    "viewer/vendor", "tools/playwright", "tools/chromium-libs", "tools/wasm-bindgen",
    "tools/binaryen", "tools/esbuild", "tools/hil", "lean/.lake",
]
ORPHAN_SUFFIXES = (".rlib", ".rmeta", ".d", ".pdb")
ORPHAN_NAMES = ("rust_out", "librust_out.rlib", "librust_out.so")

# Fast-crawl pruning: heavy non-source dirs never contain nested git repos
# we care about, and skipping them saves most syscalls on large trees.
PRUNE_DIRS = {
    "node_modules", "target", ".cache", "vendor", ".git", "__pycache__",
    ".venv", ".llm-test", "flatpak", "browsers", "dist", "build", ".lake",
    "pkg", ".cargo", ".rustup",
}
# Volatile OS temp locations: never counted toward savings, never crawled
# for candidates, so concurrent temp writes cannot inflate the baseline.
TEMP_EXCLUDE = ("/tmp", "/var/tmp", "/dev/shm")
LARGE_UNTRACKED_MB = 5


def fmt_size(n):
    if n >= 1024 ** 3:
        return "%.2fGB" % (n / 1024 ** 3)
    return "%.2fMB" % (n / 1024 ** 2)


def trunc(path, width=70):
    if len(path) <= width:
        return path
    return "..." + path[-(width - 3):]


def disk_baseline(path):
    """statvfs-based baseline. OS reserved = (bfree-bavail)*frsize.

    Uses os.statvfs so the reserved-block gap (root-only blocks on ext4)
    is measured, not guessed. Temp dirs are excluded from the *scan* (see
    TEMP_EXCLUDE), so transient /tmp writes cannot inflate candidate totals;
    the filesystem counters themselves are read once up front for stability.
    """
    st = os.statvfs(path)
    fr = st.f_frsize
    total = st.f_blocks * fr
    free = st.f_bfree * fr
    avail = st.f_bavail * fr
    reserved = free - avail
    if reserved < 0:
        reserved = 0
    used = total - free
    return {"total": total, "used": used, "free": free,
            "reserved": reserved, "base": avail}


def is_temp_excluded(path):
    ap = os.path.abspath(path)
    for t in TEMP_EXCLUDE:
        if ap == t or ap.startswith(t + os.sep):
            return True
    return False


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


def find_git_repos(root, max_workers=8):
    """Parallel repo discovery with early pruning and minimal syscalls.

    One scandir per dir, is_dir(follow_symlinks=False) only, never descends
    into PRUNE_DIRS / TEMP_EXCLUDE / protected paths. Returns sorted repo
    roots (dirs containing a .git subdir). A repo root itself is still
    reported even though .git is pruned from descent.
    """
    root = os.path.abspath(root)
    repos = set()
    stack = [root]
    if is_temp_excluded(root):
        return []
    with concurrent.futures.ThreadPoolExecutor(max_workers=max_workers) as ex:
        while stack:
            batch, stack = stack[:256], stack[256:]
            if not batch:
                break

            def scan(d):
                found_repo = False
                subs = []
                try:
                    with os.scandir(d) as it:
                        for e in it:
                            try:
                                if e.name == ".git":
                                    try:
                                        if e.is_dir(follow_symlinks=False):
                                            found_repo = True
                                    except OSError:
                                        pass
                                    continue
                                if e.name in PRUNE_DIRS:
                                    continue
                                try:
                                    if not e.is_dir(follow_symlinks=False):
                                        continue
                                except OSError:
                                    continue
                                p = e.path
                                if is_temp_excluded(p):
                                    continue
                                subs.append(p)
                            except OSError:
                                continue
                except OSError:
                    return (None, [])
                return (d if found_repo else None, subs)

            futs = [ex.submit(scan, d) for d in batch]
            for f in concurrent.futures.as_completed(futs):
                repo, subs = f.result()
                if repo:
                    repos.add(repo)
                stack.extend(subs)
    # The start dir itself may be a repo even if pruned from descent above.
    if os.path.isdir(os.path.join(root, ".git")):
        repos.add(root)
    return sorted(repos)


def du_bytes(path):
    try:
        out = subprocess.run(["du", "-sb", path], capture_output=True,
                             text=True, timeout=120).stdout
        return int(out.split()[0])
    except Exception:
        total = 0
        for dp, _, fs in os.walk(path):
            for f in fs:
                try:
                    total += os.path.getsize(os.path.join(dp, f))
                except OSError:
                    pass
        return total


def analyze_repo(repo, max_age, purge_target, protect):
    """Return (safe_items, review_items, cat_totals).

    Each item is (path, size, cat). Categories:
      incr: target/**/incremental older than max-age -> safe
      stale: files inside target/ older than max-age -> safe
      orphan: gitignored rlib/rmeta/d/rust_out outside target/ -> safe
      purge: whole target/ manifest-stale (only --purge-target) -> review
      untracked: non-ignored files >LARGE_UNTRACKED_MB outside target -> review
      logs: *.log outside target/ (evidence risk) -> review
      branch: stale-branch count is info only (0 bytes) -> review
    """
    try:
        tracked = git_tracked(repo)
    except Exception:
        tracked = set()
    cutoff = time.time() - max_age * 86400
    safe, review = [], []

    def consider(path, reason, cat, is_safe):
        if path in tracked or os.path.realpath(path) in tracked:
            return
        if cat in ("incr", "stale", "orphan", "purge"):
            if not git_ignored(repo, path):
                return
        for p in protect:
            if path == p or path.startswith(p + os.sep):
                return
        try:
            sz = os.path.getsize(path) if os.path.isfile(path) and not os.path.islink(path) else (
                sum(os.path.getsize(os.path.join(dp, f)) for dp, _, fs in os.walk(path) for f in fs)
                if os.path.isdir(path) and not os.path.islink(path) else 0)
        except OSError:
            sz = 0
        (safe if is_safe else review).append((path, sz, cat, reason))

    for dirpath, dirnames, filenames in os.walk(repo):
        if any(dirpath == p or dirpath.startswith(p + os.sep) for p in protect):
            dirnames[:] = []
            continue
        if is_temp_excluded(dirpath):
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
                consider(dirpath, "incremental cache older than %dd" % max_age, "incr", True)
            dirnames[:] = []
            continue
        for f in filenames:
            p = os.path.join(dirpath, f)
            if in_target:
                try:
                    if os.path.getmtime(p) < cutoff and os.path.isfile(p) and not os.path.islink(p):
                        consider(p, "stale build file older than %dd" % max_age, "stale", True)
                except OSError:
                    continue
            else:
                if f in ORPHAN_NAMES or f.endswith(ORPHAN_SUFFIXES):
                    consider(p, "orphaned build output (ignored, outside target/)", "orphan", True)
                elif f.endswith(".log"):
                    try:
                        consider(p, "log file outside target (evidence risk)", "logs", False)
                    except OSError:
                        pass
                else:
                    try:
                        if p not in tracked and os.path.isfile(p) and not os.path.islink(p):
                            sz = os.path.getsize(p)
                            if sz >= LARGE_UNTRACKED_MB * 1024 * 1024 and not git_ignored(repo, p):
                                consider(p, "untracked large file >=%dMB" % LARGE_UNTRACKED_MB,
                                         "untracked", False)
                    except OSError:
                        pass
    if purge_target:
        for dirpath, dirnames, _ in os.walk(repo):
            if os.path.basename(dirpath) != "target":
                continue
            manifests = [os.path.join(dirpath, "..", m) for m in ("Cargo.toml", "Cargo.lock")]
            mtime = max((os.path.getmtime(m) for m in manifests if os.path.exists(m)), default=0)
            bmarker = os.path.join(dirpath, ".rustc_info.json")
            bage = os.path.getmtime(bmarker) if os.path.exists(bmarker) else (
                os.path.getmtime(dirpath) if os.path.exists(dirpath) else 0)
            if mtime > bage:
                consider(dirpath, "Cargo.toml/lock newer than last build (manifest-stale target/)",
                         "purge", False)
            dirnames[:] = []
    return safe, review


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--force", action="store_true")
    ap.add_argument("--safe-only", action="store_true",
                    help="with --force, delete safe items only (first-run pass)")
    ap.add_argument("--verbose", "-v", action="store_true")
    ap.add_argument("--path", action="append", default=[])
    ap.add_argument("--root", default=None, help="crawl root for git repos (default: REPO)")
    ap.add_argument("--max-age", type=int, default=7, metavar="DAYS")
    ap.add_argument("--purge-target", action="store_true")
    ap.add_argument("--protect", action="append", default=[])
    args = ap.parse_args()
    if not args.force:
        args.dry_run = True

    # Phase 1: disk inspection first, before any scanning or planning.
    anchor = os.path.abspath(args.root or REPO)
    if not os.path.isdir(anchor):
        print("error: --root %s is not a directory" % anchor, file=sys.stderr)
        return 2
    try:
        disk = disk_baseline(anchor)
    except OSError as e:
        print("error: disk inspection failed: %s" % e, file=sys.stderr)
        return 1
    print("DISK total:%s used:%s free:%s os_rsv:%s base:%s tmp_excl:/tmp,/var/tmp,/dev/shm" % (
        fmt_size(disk["total"]), fmt_size(disk["used"]), fmt_size(disk["free"]),
        fmt_size(disk["reserved"]), fmt_size(disk["base"])))

    # Phase 2: fast parallel crawl. Scoped paths win; otherwise discover.
    if args.path:
        scopes = [os.path.normpath(os.path.join(REPO, p)) for p in args.path]
        for s in scopes:
            if not os.path.isdir(s):
                print("error: --path %s is not a directory" % s, file=sys.stderr)
                return 2
            if is_temp_excluded(s):
                print("error: --path %s is a volatile temp location" % s, file=sys.stderr)
                return 2
        repos = []
        for s in scopes:
            if os.path.isdir(os.path.join(s, ".git")):
                repos.append(s)
            else:
                repos.extend(find_git_repos(s))
        repos = sorted(set(repos)) or scopes
    else:
        repos = find_git_repos(anchor)
        if not repos and os.path.isdir(os.path.join(anchor, ".git")):
            repos = [anchor]
        if not repos:
            repos = [anchor]

    locked = any(os.path.exists(os.path.join(r, "target", ".cargo-lock")) for r in repos
                 if os.path.isdir(r))
    running = build_running()
    if (locked or running) and not args.force:
        print("refusing: a cargo/rustc build appears active "
              "(locked=%s, running=%s); use --force only if sure" % (locked, running),
              file=sys.stderr)
        return 1

    # Phase 3: per-repo benefit analysis.
    per_repo = []
    for repo in repos:
        protect = [os.path.normpath(os.path.join(repo, p)) for p in
                   PROTECTED_DEFAULT + args.protect]
        if os.path.isdir(repo) and os.path.isdir(os.path.join(repo, ".git")):
            safe, review = analyze_repo(repo, args.max_age, args.purge_target, protect)
        else:
            safe, review = [], []
        try:
            cur = du_bytes(repo)
        except OSError:
            cur = 0
        s_sum = sum(s for _, s, _, _ in safe)
        r_sum = sum(s for _, s, _, _ in review)
        if s_sum + r_sum > 0:
            cats = {}
            for _, s, c, _ in safe + review:
                cats[c] = cats.get(c, 0) + s
            per_repo.append((repo, cur, s_sum + r_sum, s_sum, r_sum, cats, safe, review))
    per_repo.sort(key=lambda t: t[2], reverse=True)

    total_rec = sum(t[2] for t in per_repo)
    total_safe = sum(t[3] for t in per_repo)
    total_rev = sum(t[4] for t in per_repo)
    print("SCAN repos:%d benefit:%d" % (len(repos), len(per_repo)))
    print("RECLAIM total:%s safe:%s review:%s" % (
        fmt_size(total_rec), fmt_size(total_safe), fmt_size(total_rev)))

    # Phase 4a: per-repo breakdown, descending by savings.
    for repo, cur, rec, s_sum, r_sum, cats, _, _ in per_repo:
        rel = os.path.relpath(repo, anchor)
        cat_str = " ".join("%s:%s" % (k, fmt_size(cats[k])) for k in sorted(cats))
        print("REPO %s size:%s rec:%s safe:%s rev:%s | %s" % (
            trunc(rel), fmt_size(cur), fmt_size(rec), fmt_size(s_sum),
            fmt_size(r_sum), cat_str))

    # Phase 4b: final consolidated removal plan, every file/dir, S/R class.
    plan = []
    for repo, _, _, _, _, _, safe, review in per_repo:
        for p, s, c, r in safe:
            plan.append((p, s, "S", c, r, repo))
        for p, s, c, r in review:
            plan.append((p, s, "R", c, r, repo))
    plan.sort(key=lambda t: t[1], reverse=True)
    for p, s, cls, cat, reason, repo in plan:
        rel = os.path.relpath(p, anchor)
        if args.verbose:
            print("PLAN [%s] %s %s %s -- %s\n    full: %s" % (
                cls, trunc(rel), fmt_size(s), cat, reason, p))
        else:
            print("PLAN [%s] %s %s %s" % (cls, trunc(rel), fmt_size(s), cat))

    mode = "DRY RUN" if args.dry_run else "APPLIED"
    print("%s: %d repos, %d candidates, %s total (%s safe)" % (
        mode, len(per_repo), len(plan), fmt_size(total_rec), fmt_size(total_safe)))

    if not args.dry_run:
        do_safe_only = args.safe_only
        for p, s, cls, cat, reason, repo in plan:
            if do_safe_only and cls != "S":
                continue
            protect = [os.path.normpath(os.path.join(repo, x)) for x in
                       PROTECTED_DEFAULT + args.protect]
            if p in protect or any(p.startswith(x + os.sep) for x in protect):
                continue
            try:
                if os.path.islink(p) or os.path.isfile(p):
                    os.remove(p)
                else:
                    import shutil as _sh
                    _sh.rmtree(p)
            except PermissionError as e:
                print("    skipped (permission): %s" % e, file=sys.stderr)
            except FileNotFoundError:
                pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
