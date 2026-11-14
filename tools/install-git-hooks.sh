#!/bin/sh
# tools/install-git-hooks.sh — activate the repository's tracked Git hooks.
#
# Points this checkout at the committed .githooks/ directory via
# `core.hooksPath`, so hooks are shared through Git instead of living in the
# untracked .git/hooks. Idempotent; safe to re-run.
#
# Skips cleanly when there is no Git worktree (CI jobs and Docker builds that
# export sources without .git), so it can be called unconditionally from the
# project's install lifecycle: `bash tools/install.sh` runs it as step 7.
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"

log() { echo "[hooks] $*"; }

if [ "${GIT_HOOKS_SKIP:-0}" = "1" ]; then
  log "skipped (GIT_HOOKS_SKIP=1)"
  exit 0
fi

if ! command -v git >/dev/null 2>&1; then
  log "git not available — skipping hook install"
  exit 0
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  log "not inside a Git worktree (CI/Docker source build) — skipping hook install"
  exit 0
fi

HOOK="$ROOT/.githooks/pre-push"
if [ ! -f "$HOOK" ]; then
  echo "[hooks] ERROR: $HOOK is missing; cannot install hooks" >&2
  exit 1
fi
chmod +x "$HOOK" 2>/dev/null || true

# Repo-local setting; applies to every worktree of this repository, which is
# what we want because .githooks/ is committed alongside the code.
git config --local core.hooksPath .githooks

log "core.hooksPath = $(git config --get core.hooksPath)"
log "active: .githooks/pre-push (protected branch: ${PROTECTED_BRANCH:-main}, linear history required)"
