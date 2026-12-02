#!/usr/bin/env bash
# claim.sh — automated claim staking for the CLAIMS_LEDGER work queue.
#
# Implements the staking ritual from docs/CLAIM_PROTOCOL.md end-to-end:
#   prospect -> stake -> record at the recorder's office (commit + push)
# with iterative conflict resolution and automatic yielding to a
# competitor who staked the same claim first.
#
# Commands:
#   claim.sh stake  <CLAIM-ID> "<TITLE>" [--files f1,f2] [--author A]
#   claim.sh record <CLAIM-ID> --note "..." [--date YYYY-MM-DD]   (alias: assay)
#   claim.sh prospect                                            (next free ID + open ground)
#   claim.sh help
#
# Exit codes: 0 ok | 1 usage/env error | 2 YIELDED (claim jumped — prospect again)
#             3 unrecoverable sync failure | 4 committed locally, push pending
#             (CLAIM_PUSH_MODE=none, or the remote refused credentials)
set -euo pipefail

MAX_ATTEMPTS="${CLAIM_SYNC_ATTEMPTS:-20}"
# Push transport: "git" (default) pushes to origin; "none" commits the entry
# locally and leaves the push to an authenticated transport (credential-less
# cloud sandboxes, CI). Exit 4 distinguishes "recorded" from "push pending".
PUSH_MODE="${CLAIM_PUSH_MODE:-git}"
# Set by sync_branch when a plain (unauthenticated) fetch actually succeeded.
UPSTREAM_FETCH_OK=0
case "$PUSH_MODE" in
  git|none) ;;
  *) echo "claim.sh: CLAIM_PUSH_MODE must be 'git' or 'none' (got '$PUSH_MODE')" >&2; exit 1 ;;
esac
LEDGER_REL="docs/development/CLAIMS_LEDGER.md"
JSONL_REL="claims/claims.jsonl"

# Both stores are append-only registries: on a rebase conflict the upstream
# version always wins and the caller re-appends its entry as a new commit.
is_registry_file() { [ "$1" = "$LEDGER_REL" ] || [ "$1" = "$JSONL_REL" ]; }

die()  { echo "claim.sh: $*" >&2; exit 1; }
info() { echo "claim.sh: $*" >&2; }

need_repo() {
  git rev-parse --show-toplevel >/dev/null 2>&1 || die "not inside a git repository"
}

need_cli() {
  local root cli
  root="$(git rev-parse --show-toplevel)"
  cli="$root/tools/claims_cli"
  # Rebuild when missing, older than the source, or built for another
  # architecture (a binary pulled from a different host fails to exec — the
  # binary is host-local; git carries only the source).
  if ! command -v rustc >/dev/null 2>&1 && [ -x "$root/tools/rust/cargo/bin/rustc" ]; then
    # Repo-local toolchain from tools/install-rust.sh — works without system Rust.
    export PATH="$root/tools/rust/cargo/bin:$PATH"
    export RUSTUP_HOME="${RUSTUP_HOME:-$root/tools/rust/rustup}"
    export CARGO_HOME="${CARGO_HOME:-$root/tools/rust/cargo}"
  fi
  if [ ! -x "$cli" ] || [ "$root/tools/claims_cli.rs" -nt "$cli" ] || ! "$cli" help >/dev/null 2>&1; then
    info "building claims_cli (rustc, std-only)"
    (cd "$root/tools" && rustc claims_cli.rs -o claims_cli --edition 2021) || die "failed to build tools/claims_cli"
  fi
  echo "$cli"
}

ledger_id_taken() {
  local id="$1" root
  root="$(git rev-parse --show-toplevel)"
  grep -Eq "^### ${id}([: .]|$)" "$root/$LEDGER_REL"
}

# next_free_id [git-ref] — next free ID from the working-tree ledger, or from
# <git-ref>:LEDGER_REL when a ref is given (used after a fetch, when the
# working tree may be stale relative to origin).
next_free_id() {
  local root last n src="${1:-}"
  root="$(git rev-parse --show-toplevel)"
  # Only the ID in an entry heading allocates the next one. Notes/evidence —
  # and even heading titles — routinely mention other CLAIM numbers; extract
  # just the token after "### ", never every CLAIM-[0-9]+ on the line.
  if [ -n "$src" ]; then
    last=$(git show "$src:$LEDGER_REL" 2>/dev/null | grep -oE '^### CLAIM-[0-9]+' | sed 's/^### //' | sort -V | tail -1 || true)
  else
    last=$(grep -oE '^### CLAIM-[0-9]+' "$root/$LEDGER_REL" | sed 's/^### //' | sort -V | tail -1 || true)
  fi
  n=1
  # 10# forces decimal: bare 009 in arithmetic is invalid octal.
  [ -n "$last" ] && n=$(( 10#${last#CLAIM-} + 1 ))
  echo "CLAIM-$n"
}

# upstream_registry_ref — the ref whose ledger represents the latest upstream
# registry. In CLAIM_PUSH_MODE=none the working tree may not have been synced,
# so a failed fetch is only acceptable when the caller explicitly names the
# upstream commit they checked via CLAIM_UPSTREAM_REF (a ref or full SHA).
upstream_registry_ref() {
  local branch ref
  branch="$(git rev-parse --abbrev-ref HEAD)"
  if [ "$UPSTREAM_FETCH_OK" = 1 ] && git rev-parse --verify -q "origin/$branch" >/dev/null; then
    echo "origin/$branch"
    return 0
  fi
  ref="${CLAIM_UPSTREAM_REF:-}"
  [ -n "$ref" ] || return 1
  if ! git rev-parse --verify -q "$ref^{commit}" >/dev/null; then
    echo "claim.sh: CLAIM_UPSTREAM_REF=$ref is not a commit in this repository" >&2
    return 2
  fi
  if ! git cat-file -e "$ref:$LEDGER_REL" 2>/dev/null; then
    echo "claim.sh: CLAIM_UPSTREAM_REF=$ref does not contain $LEDGER_REL" >&2
    return 2
  fi
  echo "$ref"
}

# verified_registry_ref <action> — the upstream ref a CLAIM_PUSH_MODE=none
# append may be verified against. Refuse (exit 1) when the registry cannot be
# verified: a failed unauthenticated fetch plus no CLAIM_UPSTREAM_REF means the
# working tree may be stale, and an entry appended to a stale registry
# duplicates or clobbers the upstream one.
verified_registry_ref() {
  local action="$1" ref
  if ! ref="$(upstream_registry_ref)"; then
    die "refusing to $action from an unverified registry: the fetch failed, so CLAIM_UPSTREAM_REF must name the upstream commit you checked (e.g. FETCH_HEAD or a fetched SHA)."
  fi
  if ! git merge-base --is-ancestor "$ref" HEAD 2>/dev/null; then
    info "warning: local HEAD does not contain $ref — the local registry is behind upstream; merge it before appending the $action entry"
  fi
  echo "$ref"
}

# fetch upstream and rebase the local branch onto it, resolving ledger-only
# conflicts by always taking the upstream registry (the caller re-appends).
sync_branch() {
  local branch root conflicts f reappended=0
  root="$(git rev-parse --show-toplevel)"
  branch="$(git rev-parse --abbrev-ref HEAD)"
  [ "$branch" != "HEAD" ] || die "detached HEAD — checkout a branch before staking claims"
  if [ "$PUSH_MODE" = none ]; then
    if [ -n "${CLAIM_UPSTREAM_REF:-}" ]; then
      # Never fetch when the caller supplied the ref to verify: a failed
      # fetch rewrites FETCH_HEAD, which would destroy the very commit the
      # caller pointed at (the managed-transport workflow passes FETCH_HEAD).
      info "CLAIM_PUSH_MODE=none — verifying against CLAIM_UPSTREAM_REF=$CLAIM_UPSTREAM_REF (no fetch)"
    elif GIT_TERMINAL_PROMPT=0 git fetch origin "$branch" 2>/dev/null; then
      UPSTREAM_FETCH_OK=1
    else
      info "CLAIM_PUSH_MODE=none — no authenticated fetch; staking requires CLAIM_UPSTREAM_REF"
    fi
    return 0
  fi
  # A missing upstream branch is fine (staking on a brand-new task branch);
  # a genuine network failure surfaces at the push, which push_loop handles.
  # The verification outcome is recorded either way: a failed fetch leaves
  # origin/$branch unverified, and a record must not append against it.
  if git fetch origin "$branch" 2>/dev/null; then
    UPSTREAM_FETCH_OK=1
  elif git rev-parse --verify -q "origin/$branch" >/dev/null; then
    info "fetch failed (no credentials?) — origin/$branch may be stale"
  else
    info "no upstream branch origin/$branch yet — nothing to sync"
  fi

  if git rev-parse --verify -q "origin/$branch" >/dev/null; then
    if ! git merge-base --is-ancestor "origin/$branch" HEAD; then
      if git merge-base --is-ancestor HEAD "origin/$branch"; then
        git merge --ff-only "origin/$branch" || die "fast-forward to origin/$branch failed"
      else
        info "local branch diverged from origin/$branch — rebasing"
        if ! git rebase "origin/$branch"; then
          conflicts=$(git diff --name-only --diff-filter=U || true)
          [ -n "$conflicts" ] || die "rebase failed without conflicts — resolve manually"
          for f in $conflicts; do
            if is_registry_file "$f"; then
              # ours = upstream during rebase; the registry always wins
              git checkout --ours -- "$f"
              git add -- "$f"
              reappended=1
            else
              git rebase --abort || true
              die "rebase conflict outside the registry ($f) — resolve manually, then re-run"
            fi
          done
          GIT_EDITOR=true git rebase --continue || die "git rebase --continue failed"
          if [ "$reappended" = 1 ]; then
            info "upstream registry won the ledger conflict — caller must re-append"
            return 10
          fi
        fi
      fi
    fi
  fi
  return 0
}

# push_needs_credentials <stderr-file> — true when Git could not obtain a
# username/password/token. Retrying cannot fix this: rebasing and re-pushing
# would repeat the same failure MAX_ATTEMPTS times.
push_needs_credentials() {
  grep -Eqi 'could not read Username|could not read Password|Authentication failed|terminal prompts disabled|Invalid username or password|Permission to .* denied' "$1" 2>/dev/null
}

# push loop: push, and on failure fetch/rebase/resolve iteratively until clean.
# Before every retry, check_competitor is run; a non-zero return means YIELD.
push_loop() {
  local branch root attempt check_fn err_file
  check_fn="$1"
  root="$(git rev-parse --show-toplevel)"
  branch="$(git rev-parse --abbrev-ref HEAD)"
  # mktemp, not a fixed /tmp path — concurrent agents on one host must not
  # clobber each other's diagnostics.
  err_file="$(mktemp /tmp/claim_push_err.XXXXXX)"
  # expand the path NOW: at RETURN time the local is out of scope and set -u
  # would abort with "err_file: unbound variable"
  trap "rm -f '$err_file'" RETURN
  for attempt in $(seq 1 "$MAX_ATTEMPTS"); do
    if git push -u origin HEAD 2>"$err_file"; then
      info "push clean on attempt $attempt — claim recorded at the recorder's office"
      return 0
    fi
    if push_needs_credentials "$err_file"; then
      cat "$err_file" >&2
      info "push needs credentials this shell does not have — the entry is committed locally"
      info "push this branch with an authenticated transport, or re-run with CLAIM_PUSH_MODE=none"
      return 4
    fi
    if [ "$attempt" = "$MAX_ATTEMPTS" ]; then
      cat "$err_file" >&2
      die "push still failing after $MAX_ATTEMPTS attempts — resolve manually"
    fi
    info "push rejected (attempt $attempt) — syncing with origin and retrying"
    git fetch origin "$branch" || die "git fetch failed mid-push-loop"
    if ! git rev-parse --verify -q "origin/$branch" >/dev/null; then
      cat "$err_file" >&2; die "origin/$branch missing — push error is not a sync conflict"
    fi
    if "$check_fn"; then
      info "competitor staked this claim upstream first — yielding"
      if git rev-parse --verify -q HEAD~1 >/dev/null; then
        git reset --hard HEAD~1
      else
        git update-ref -d HEAD
      fi
      return 2
    fi
    if git merge-base --is-ancestor "origin/$branch" HEAD; then
      cat "$err_file" >&2
      die "push rejected but no upstream divergence — inspect $err_file"
    fi
    if ! git rebase "origin/$branch"; then
      local conflicts f reappended=0
      conflicts=$(git diff --name-only --diff-filter=U || true)
      [ -n "$conflicts" ] || { cat "$err_file" >&2; die "rebase failed without conflicts"; }
      for f in $conflicts; do
        if is_registry_file "$f"; then
          git checkout --ours -- "$f"
          git add -- "$f"
          reappended=1
        else
          git rebase --abort || true
          cat "$err_file" >&2
          die "rebase conflict outside the registry ($f) — resolve manually, then re-run"
        fi
      done
      GIT_EDITOR=true git rebase --continue || die "git rebase --continue failed"
      if [ "$reappended" = 1 ]; then
        info "re-appending our entry on top of the upstream registry"
        append_entry
        git add -- "$root/$LEDGER_REL"
        [ -f "$root/$JSONL_REL" ] && git add -- "$root/$JSONL_REL"
        # NEW commit, never --amend: the upstream-wins resolution can make our
        # own commit empty, in which case the rebase DROPS it and HEAD is the
        # competitor's upstream commit — amending would rewrite a foreign
        # commit, diverge from origin permanently, and livelock the loop.
        git commit -m "claim: re-append ledger entry after upstream-wins conflict resolution"
      fi
    fi
  done
}

# print_upstream_status — for credential-less agents (CLAIM_PUSH_MODE=none):
# show which upstream ref the registry can be checked against, whether local
# HEAD contains it, and the exact handshake to stake with.
print_upstream_status() {
  local branch ref head
  branch="$(git rev-parse --abbrev-ref HEAD)"
  head="$(git rev-parse --short HEAD)"
  echo "--- credential-less handshake (CLAIM_PUSH_MODE=none) ---"
  if [ -n "${CLAIM_UPSTREAM_REF:-}" ]; then
    ref="$CLAIM_UPSTREAM_REF"
    if ! git rev-parse --verify -q "$ref^{commit}" >/dev/null; then
      echo "  upstream ref:   $ref (UNRESOLVED — not a commit in this repository)"
      echo "  next:           re-sync with your managed transport, then pass its SHA"
      return 0
    fi
    echo "  upstream ref:   $ref ($(git rev-parse --short "$ref")) — next free there: $(next_free_id "$ref")"
    if git merge-base --is-ancestor "$ref" HEAD; then
      echo "  local registry: current (HEAD $head contains $ref)"
    else
      echo "  local registry: BEHIND upstream (HEAD $head does not contain $ref)"
    fi
    echo "  stake with:     CLAIM_UPSTREAM_REF=$ref bash tools/claim.sh stake <ID> \"...\""
  elif git rev-parse --verify -q "origin/$branch" >/dev/null; then
    ref="origin/$branch"
    echo "  upstream ref:   $ref ($(git rev-parse --short "$ref")) — next free there: $(next_free_id "$ref")"
    if git merge-base --is-ancestor "$ref" HEAD; then
      echo "  local registry: current (HEAD $head contains $ref)"
    else
      echo "  local registry: BEHIND upstream (HEAD $head does not contain $ref)"
    fi
    echo "  stake with:     CLAIM_PUSH_MODE=none bash tools/claim.sh stake <ID> \"...\""
    echo "                  (or CLAIM_UPSTREAM_REF=$ref to skip the fetch attempt)"
  else
    echo "  upstream ref:   unverified — no origin/$branch and no CLAIM_UPSTREAM_REF"
    echo "  next:           sync with your managed transport, then run:"
    echo "                  CLAIM_UPSTREAM_REF=FETCH_HEAD bash tools/claim.sh prospect"
  fi
}

cmd_prospect() {
  local root cli
  need_repo
  root="$(git rev-parse --show-toplevel)"
  [ -f "$root/$LEDGER_REL" ] || die "ledger not found at $LEDGER_REL"
  echo "next free claim ID: $(next_free_id)"
  if [ "$PUSH_MODE" = none ]; then
    print_upstream_status
  fi
  echo "--- open ground (CLAIMED / BROKEN, tail of the registry) ---"
  grep -nE "^### (CLAIM|BROKEN)-" "$root/$LEDGER_REL" | tail -20 || true
}

cmd_stake() {
  local id="$1"; shift
  local title="$1"; shift
  local root cli branch date author="AUTO" files=""
  need_repo
  root="$(git rev-parse --show-toplevel)"
  [ -f "$root/$LEDGER_REL" ] || die "ledger not found at $LEDGER_REL"
  cli="$(need_cli)"
  branch="$(git rev-parse --abbrev-ref HEAD)"
  date="$(date +%F)"
  while [ $# -gt 0 ]; do
    case "$1" in
      --files)  files="$2"; shift 2 ;;
      --author) author="$2"; shift 2 ;;
      *) die "unknown stake option: $1" ;;
    esac
  done

  info "prospecting: pulling the latest registry from origin"
  sync_branch || true
  if [ "$PUSH_MODE" = none ]; then
    local upstream_ref
    upstream_ref="$(verified_registry_ref stake)" || exit 1
    if git show "$upstream_ref:$LEDGER_REL" 2>/dev/null | grep -Eq "^### ${id}([: .]|$)"; then
      echo "claim.sh: YIELD — $id is already staked in $upstream_ref. Prospect again; next free ID: $(next_free_id "$upstream_ref")" >&2
      exit 2
    fi
  fi
  if ledger_id_taken "$id"; then
    echo "claim.sh: YIELD — $id is already staked upstream. Prospect again; next free ID: $(next_free_id)" >&2
    exit 2
  fi

  # JSONL row first: jadd can fail (fresh store, bad env) and must not leave
  # a half-staked ledger entry behind.
  append_entry() {
    "$cli" jadd "$id" "$title" --status CLAIMED --date "$date" --author "$author" ${files:+--files "$files"}
    "$cli" add "$id" "$title" --status CLAIMED --date "$date" --author "$author" ${files:+--files "$files"}
  }
  append_entry
  git add -- "$root/$LEDGER_REL"
  [ -f "$root/claims/claims.jsonl" ] && git add -- "$root/claims/claims.jsonl"
  git commit -m "claim: stake $id — $title (CLAIMED)"
  if [ "$PUSH_MODE" = none ]; then
    info "$id committed locally — push this branch with an authenticated transport (CLAIM_PUSH_MODE=none)"
    exit 4
  fi

  # Competitor check MUST run against the upstream registry (origin/$branch),
  # never the working tree: after our own append the local ledger always
  # contains $id, so a local grep would false-YIELD on ANY push rejection
  # (network blip, unrelated upstream divergence) and roll back the stake.
  check_competitor() {
    git show "origin/$branch:$LEDGER_REL" 2>/dev/null | grep -Eq "^### ${id}([: .]|$)"
  }
  set +e
  push_loop check_competitor
  local rc=$?
  set -e
  if [ "$rc" = 2 ]; then
    echo "claim.sh: YIELD — $id was staked by a competitor mid-push. Prospect again; next free ID: $(next_free_id "origin/$branch")" >&2
    exit 2
  fi
  [ "$rc" = 0 ] || exit "$rc"
  info "$id staked, pushed, and yours to work. Sink the first shovel."
}

cmd_record() {
  local id="$1"; shift
  local root cli branch date note=""
  need_repo
  root="$(git rev-parse --show-toplevel)"
  [ -f "$root/$LEDGER_REL" ] || die "ledger not found at $LEDGER_REL"
  cli="$(need_cli)"
  branch="$(git rev-parse --abbrev-ref HEAD)"
  date="$(date +%F)"
  while [ $# -gt 0 ]; do
    case "$1" in
      --note) note="$2"; shift 2 ;;
      --date) date="$2"; shift 2 ;;
      *) die "unknown record option: $1" ;;
    esac
  done
  [ -n "$note" ] || die "record requires --note \"...\" (the assay report: commands, counts, exit codes)"

  info "prospecting: pulling the latest registry from origin"
  sync_branch || true
  if [ "$UPSTREAM_FETCH_OK" != 1 ]; then
    # Findings land in the local registry, so verify that registry against
    # upstream first: an addendum appended to a stale ledger duplicates or
    # clobbers an entry the verified registry already holds. A failed fetch
    # leaves origin/$branch unverified in EVERY mode, so git mode refuses too
    # instead of appending now and discovering the staleness at the push.
    verified_registry_ref record >/dev/null || exit 1
  fi
  if ! grep -q "^### ${id}" "$root/$LEDGER_REL"; then
    die "$id is not in the registry — stake it first (claim.sh stake)"
  fi

  # JSONL rev first: same ordering rule as cmd_stake.
  append_entry() {
    "$cli" jupdate "$id" --status VERIFIED --note "$note" --date "$date"
    "$cli" verify "$id" --date "$date" --note "$note"
  }
  append_entry
  git add -- "$root/$LEDGER_REL"
  [ -f "$root/claims/claims.jsonl" ] && git add -- "$root/claims/claims.jsonl"
  git commit -m "claim: assay $id — findings addendum"
  if [ "$PUSH_MODE" = none ]; then
    info "$id findings committed locally — push this branch with an authenticated transport (CLAIM_PUSH_MODE=none)"
    exit 4
  fi

  check_competitor() { return 1; }
  set +e
  push_loop check_competitor
  local rc=$?
  set -e
  [ "$rc" = 0 ] || exit "$rc"
  info "$id findings recorded and pushed. The claim stays open until the assay (gates) says VERIFIED."
}

usage() {
  cat <<'EOF'
claim.sh — stake and record claims in the CLAIMS_LEDGER work queue (docs/CLAIM_PROTOCOL.md)

Usage:
  claim.sh stake  <CLAIM-ID> "<TITLE>" [--files f1,f2] [--author A]
      Full staking ritual: fetch the latest registry, verify the ground is
      unclaimed, append the CLAIMED entry, commit, and push — resolving
      conflicts iteratively until the push is clean. If a competitor staked
      the same claim first, you YIELD (exit 2): prospect again and stake
      elsewhere. Never start work before this succeeds.

  claim.sh record <CLAIM-ID> --note "..." [--date YYYY-MM-DD]
  claim.sh assay  <CLAIM-ID> --note "..."     (alias)
      Same ritual for fresh findings / assay reports: fetch latest, append
      the addendum, commit, push until clean. A task is not finished until
      this push succeeds. When the fetch failed (either mode) the addendum
      is refused unless CLAIM_UPSTREAM_REF names the upstream commit you
      verified — findings never land on an unverified ledger.

  claim.sh prospect
      Show the next free claim ID and the tail of open ground
      (CLAIMED / BROKEN entries). With CLAIM_PUSH_MODE=none, also prints the
      credential-less handshake: the upstream ref to pass as
      CLAIM_UPSTREAM_REF, whether local HEAD contains it (or is behind), the
      next free ID there, and the exact stake command.

  claim.sh help
      This help.

Exit codes: 0 ok | 1 usage/env error | 2 YIELDED (claim jumped — prospect again)
            3 unrecoverable sync failure | 4 committed locally, push pending
Environment: CLAIM_SYNC_ATTEMPTS (default 20) bounds the push/rebase loop.
             CLAIM_PUSH_MODE=git|none — "none" commits the stake/record locally
             and skips the push when this host has no Git credentials (exit 4);
             sync with an authenticated transport first, then push the branch.
             CLAIM_UPSTREAM_REF=<ref> — the upstream commit you verified
             (e.g. FETCH_HEAD): required for a none-mode stake, and for any
             record whose fetch failed. A stake checks the claim ID against
             it; a record refuses to append without it.
EOF
}

case "${1:-help}" in
  stake)    shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_stake "$@" ;;
  record)   shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_record "$@" ;;
  assay)    shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_record "$@" ;;
  prospect) cmd_prospect ;;
  help|-h|--help) usage ;;
  *) usage >&2; exit 1 ;;
esac
