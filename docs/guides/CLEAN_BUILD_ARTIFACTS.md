# Cleaning Stale Build Artifacts — `tools/clean_artifacts.py`

## Purpose

The Rust workspace accumulates large build caches (`target/` was 16 GB on the dev
Pi), orphaned `*.rlib`/`rust_out`/`librust_out.*` files, and incremental caches.
This tool removes **only stale, gitignored build outputs** — never source code,
config, tracked files, or vendored assets.

## What counts as stale

- `target/**/incremental/` dirs older than `--max-age` days (default 7)
- files inside any `target/` dir older than `--max-age` days
- orphaned `*.rlib`, `*.rmeta`, `*.d`, `rust_out`, `librust_out.*` **outside**
  `target/` that are gitignored
- whole `target/` dirs whose `Cargo.toml`/`Cargo.lock` are newer than the last
  build marker (only with `--purge-target`)

## Safety guarantees

- **Never deletes tracked files** (checked against `git ls-files`)
- **Never deletes unignored files** (checked via `git check-ignore`)
- **Never touches protected paths**: `.git`, `viewer/vendor`, `tools/playwright`,
  `tools/chromium-libs`, `tools/wasm-bindgen`, `tools/binaryen`, `tools/esbuild`,
  `tools/hil`, `lean/.lake` (extend with `--protect PATH`)
- **Refuses to run while cargo/rustc is active** (lock file or running process),
  unless `--force`
- Symlinks: only the link itself is removed, never the referent
- Permission errors skip that file without aborting the run
- Idempotent: repeated runs find nothing new
- Default is **dry run** — nothing is deleted without `--force`

## Commands (run from repo root)

```bash
tools/clean_artifacts.py                          # dry run: list candidates + MB
tools/clean_artifacts.py --force                  # actually delete
tools/clean_artifacts.py --verbose                # log every action + full paths
tools/clean_artifacts.py --path crates/vectra-cli # scope to one subproject (repeatable)
tools/clean_artifacts.py --max-age 3 --force      # only artifacts older than 3 days
tools/clean_artifacts.py --purge-target --force   # also remove manifest-stale target/ dirs
```

Exit codes: `0` ok (including "nothing to do"), `1` runtime error (e.g. build
active without --force), `2` usage error (bad flags/paths).

## Expected output

```
would remove: target/debug/incremental/foo (12.40 MB) — incremental cache older than 7d
DRY RUN: 1 candidate(s), 12.40 MB total
```
With `--force` the first column reads `removing:` and the summary `APPLIED:`.

## Recovery

Deleted artifacts are rebuildable: `cargo build` / `cargo test` regenerate
`target/` content; orphaned rlibs are intermediate outputs only. Source and
tracked files are never candidates, so recovery never requires git.

## Extending

- Add protected paths: `--protect some/dir` (repeatable), or edit
  `PROTECTED_DEFAULT` in `tools/clean_artifacts.py`.
- Add orphan patterns: edit `ORPHAN_SUFFIXES` / `ORPHAN_NAMES`.
- Scheduling: run weekly via cron, e.g.
  `0 3 * * 0 cd /home/fff/vectrafw-tesseraslice && tools/clean_artifacts.py --force >> /var/log/clean_artifacts.log 2>&1`
  (safe: it refuses while builds run).
- Testing: `CLEAN_ARTIFACTS_ROOT=/tmp/some-git-repo tools/clean_artifacts.py --dry-run`
  runs the tool against any scratch git repo.
