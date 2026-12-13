#!/usr/bin/env bash
# claim.sh — automated claim staking for the CLAIMS_LEDGER work queue.
#
# Implements the staking ritual from docs/CLAIM_PROTOCOL.md end-to-end:
#   prospect -> stake -> record at the recorder's office (commit + push)
# with iterative conflict resolution and automatic yielding to a
# competitor who staked the same claim first.
#
# Commands:
#   claim.sh stake   <CLAIM-ID> "<TITLE>" [--files f1,f2] [--author A] [--json]
#   claim.sh record  <CLAIM-ID> --note "..." (--gate "<cmd>" ... | --pending)
#                    [--date YYYY-MM-DD] [--force] [--json]        (alias: assay)
#   claim.sh release <CLAIM-ID> --reason "..." [--date YYYY-MM-DD] [--json]
#   claim.sh prospect [--files a,b] [--json]        (next free ID + open ground)
#   claim.sh help
#
# Exit codes: 0 ok | 1 usage/env/guard/gate/integrity error
#             2 YIELDED (claim jumped — prospect again) | 3 unrecoverable sync failure
#             4 committed locally, push pending
#             (CLAIM_PUSH_MODE=none, or the remote refused credentials)
#             5 CONTESTED (prospect --files found open claims on those files)
set -euo pipefail

MAX_ATTEMPTS="${CLAIM_SYNC_ATTEMPTS:-20}"
# Per-clone append lock ("off" disables it on hosts without flock) and the
# fast repo gate run before a record commits ("off" skips it deliberately).
LOCK_MODE="${CLAIM_LOCK:-on}"
GATE_MODE="${CLAIM_GATE:-on}"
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
# Fail-closed I/O: never prompt for credentials (a prompt would hang a
# headless agent forever) and bound every network git op. macOS ships no
# GNU timeout/gtimeout, so claim_net is a portable shell watchdog.
export GIT_TERMINAL_PROMPT=0

# claim_net — run a network git op with a portable timeout (integer seconds
# in CLAIM_NET_TIMEOUT, default 120, 0 disables). Aborts with 124 like GNU
# timeout. The watchdog's fds sit on /dev/null: an orphaned sleeper must
# never hold the caller's stdout/stderr open, or under $(...) the capture
# would block on EOF until the sleeper dies. An EXIT trap makes the watchdog
# kill its own sleep, so no lingerer survives the call either. Only the
# watchdog creates the .timedout flag, so a command that exits 137/143 on
# its own is never misreported as a timeout (a sub-millisecond kill race
# against a recycled PID is inherent to shell timeouts and accepted).
claim_net() {
  local to="${CLAIM_NET_TIMEOUT:-120}"
  case "$to" in
    ""|0) "$@"; return $? ;;
    *[!0-9]*) to=120 ;;
  esac
  local pid wpid rc=0 flag timedout=0
  flag="$(mktemp /tmp/claim_net.XXXXXX)" || { echo "claim_net: mktemp /tmp/claim_net.XXXXXX failed" >&2; return 1; }
  rm -f "$flag" "$flag.timedout"
  "$@" & pid=$!
  ( sleep "$to" & sp=$!
    trap 'kill -9 $sp 2>/dev/null' EXIT
    wait "$sp" 2>/dev/null
    [ -e "$flag" ] || { kill -9 "$pid" 2>/dev/null; : > "$flag.timedout"; }
  ) </dev/null >/dev/null 2>&1 & wpid=$!
  wait "$pid" 2>/dev/null || rc=$?
  : > "$flag"
  kill "$wpid" 2>/dev/null || true
  wait "$wpid" 2>/dev/null || true
  if [ -e "$flag.timedout" ]; then timedout=1; fi
  rm -f "$flag" "$flag.timedout"
  if [ "$timedout" = 1 ]; then return 124; fi
  return "$rc"
}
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

# --- output helpers -------------------------------------------------------
# Human prose goes to stderr (info/die); --json puts one object on stdout.
json_escape() { printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'; }

# json_result <action> <CLAIM-ID> [extra-json] — one machine-readable line.
json_result() {
  local action="$1" id="$2" extra="${3:-}" commit next
  commit="$(git rev-parse --short HEAD 2>/dev/null || echo '')"
  next="$(next_free_id 2>/dev/null || echo '')"
  printf '{"action":"%s","id":"%s","commit":"%s","next_free":"%s"%s}\n' \
    "$action" "$id" "$commit" "$next" "$extra"
}

# --- registry preconditions ----------------------------------------------
# need_chain_ok — never append onto a corrupt JSONL chain: the append would
# compound exactly the damage the chain exists to detect.
need_chain_ok() {
  local root cli
  root="$(git rev-parse --show-toplevel)"
  [ -s "$root/$JSONL_REL" ] || return 0
  cli="$(need_cli)"
  "$cli" jcheck >/dev/null 2>&1 \
    || die "refusing to append: the JSONL chain is corrupt — run tools/claims_cli jcheck and repair before recording"
}

# need_mirror_row <CLAIM-ID> — the Markdown ledger and the JSONL store must
# describe the same claim: recording onto an ID the store has never seen would
# silently diverge the two registries (jupdate no-ops on an unknown ID).
need_mirror_row() {
  local id="$1" root cli
  root="$(git rev-parse --show-toplevel)"
  [ -s "$root/$JSONL_REL" ] || return 0
  cli="$(need_cli)"
  local listing
  listing="$("$cli" jlist 2>/dev/null || true)"
  case "$listing" in
    *"$id "*) return 0 ;;
  esac
  die "the JSONL mirror has no row for $id — run tools/claims_cli jimport $LEDGER_REL first"
}

# single_heading <CLAIM-ID> — refuse to append to ground that resolves to more
# than one entry heading (renumbering collisions): an addendum there is
# ambiguous, and the claim it lands on cannot be proven.
single_heading() {
  local id="$1" root n
  root="$(git rev-parse --show-toplevel)"
  n="$(grep -cE "^### ${id}([: .]|$)" "$root/$LEDGER_REL" || true)"
  [ "${n:-0}" -le 1 ] \
    || die "refusing to append to $id: $n entry headings share that ID — resolve the collision first"
}

# last_addendum_note <CLAIM-ID> — the **Note** of the newest VERIFICATION
# addendum for the claim, used to refuse a byte-identical re-record.
last_addendum_note() {
  local id="$1" root
  root="$(git rev-parse --show-toplevel)"
  awk -v want="### VERIFICATION: $id on " '
    index($0, want) == 1 { inside = 1; next }
    inside && /^### /           { inside = 0 }
    inside && /^\*\*Note\*\*: /  { last = substr($0, 11) }
    END { if (last != "") print last }
  ' "$root/$LEDGER_REL"
}

# --- append machinery -----------------------------------------------------
# acquire_lock — serialize registry appends within one clone (parallel agents
# share the git index). Pairs with release_lock, which the caller MUST invoke
# after the critical section (a global EXIT trap would fire in the subshell that
# first acquires the lock and free it while the parent still holds it).
acquire_lock() {
  local gitdir lockdir attempts holder
  [ "$LOCK_MODE" = off ] && return 0
  gitdir="$(git rev-parse --git-dir)"
  # Linux: flock on an open fd. macOS/BSD have no flock, so fall back to an
  # atomic mkdir lock — without it parallel records race the hash chain and
  # append_atomically rolls BOTH back (the parallel-records-serialize test).
  if command -v flock >/dev/null 2>&1; then
    exec 9>"$gitdir/claims.lock" || die "cannot open $gitdir/claims.lock"
    flock 9 || die "cannot lock $gitdir/claims.lock"
    return 0
  fi
  lockdir="$gitdir/claims.lock.d"
  attempts=0
  while ! mkdir "$lockdir" 2>/dev/null; do
    attempts=$((attempts + 1))
    if [ "$attempts" -ge 5000 ]; then
      die "cannot acquire $lockdir in time (stale lock from a crashed process?)"
    fi
    # A crashed holder leaves the directory behind forever. Break it only when
    # the recorded owner PID is dead (kill -0), so a live parallel append keeps
    # its lock; a killed run's orphan is reclaimed on the next attempt.
    if [ -f "$lockdir/pid" ]; then
      holder="$(cat "$lockdir/pid" 2>/dev/null || true)"
      if [ -n "$holder" ] && ! kill -0 "$holder" 2>/dev/null; then
        rm -rf "$lockdir" 2>/dev/null || true
      fi
    fi
    sleep 0.05
  done
  printf '%s\n' "$$" > "$lockdir/pid" 2>/dev/null || true
}

# release_lock — free the mkdir fallback lock (no-op under flock / LOCK_MODE=off).
release_lock() {
  local gitdir
  [ "$LOCK_MODE" = off ] && return 0
  command -v flock >/dev/null 2>&1 && return 0
  gitdir="$(git rev-parse --git-dir)"
  rm -rf "$gitdir/claims.lock.d" 2>/dev/null || true
}

# append_atomically — run append_entry, then prove both stores still agree.
# Any failure restores the snapshots, so a half-written registry cannot ship.
append_atomically() {
  local root cli ledger_bak jsonl_bak rc=0
  root="$(git rev-parse --show-toplevel)"
  cli="$(need_cli)"
  ledger_bak="$(mktemp /tmp/claim_ledger.XXXXXX)"
  jsonl_bak="$(mktemp /tmp/claim_jsonl.XXXXXX)"
  cp "$root/$LEDGER_REL" "$ledger_bak"
  [ -f "$root/$JSONL_REL" ] && cp "$root/$JSONL_REL" "$jsonl_bak"
  if ! append_entry; then
    rc=1
  elif [ -s "$root/$JSONL_REL" ] && ! "$cli" jcheck >/dev/null 2>&1; then
    rc=1
  fi
  if [ "$rc" != 0 ]; then
    cp "$ledger_bak" "$root/$LEDGER_REL"
    [ -f "$root/$JSONL_REL" ] && cp "$jsonl_bak" "$root/$JSONL_REL"
    rm -f "$ledger_bak" "$jsonl_bak"
    die "registry append failed — both stores restored, nothing was written"
  fi
  rm -f "$ledger_bak" "$jsonl_bak"
}

# run_repo_gate — the fast repo gate before a record commits. Repos without
# tools/validate.sh (throwaway claim repos) have nothing to run.
run_repo_gate() {
  local root
  root="$(git rev-parse --show-toplevel)"
  if [ "$GATE_MODE" = off ]; then
    info "CLAIM_GATE=off — skipping the fast repo gate"
    return 0
  fi
  [ -f "$root/tools/validate.sh" ] || return 0
  info "running the fast repo gate: sh tools/validate.sh --fast"
  if ! ( cd "$root" && sh ./tools/validate.sh --fast ); then
    die "the fast repo gate failed — findings NOT recorded (fix the gate, or set CLAIM_GATE=off to bypass deliberately)"
  fi
}

# yield_rollback — drop OUR registry commit after a YIELD without touching any
# other work. Never `git reset --hard`: that discards uncommitted work, and
# when an upstream-wins rebase dropped our commit it rewinds a foreign commit.
yield_rollback() {
  local subject
  if ! git rev-parse --verify -q HEAD~1 >/dev/null; then
    git update-ref -d HEAD
    return 0
  fi
  subject="$(git log -1 --format=%s)"
  case "$subject" in
    "claim: stake "*|"claim: assay "*|"claim: release "*|"claim: re-append "*)
      git reset --soft HEAD~1 ;;
    *)
      info "HEAD is not our claim commit (a rebase kept upstream's) — leaving history alone" ;;
  esac
  # Restore the registry paths only; every other file is left untouched.
  git checkout -q HEAD -- "$LEDGER_REL" 2>/dev/null || true
  git checkout -q HEAD -- "$JSONL_REL" 2>/dev/null || true
}

ledger_id_taken() {
  local id="$1" root
  root="$(git rev-parse --show-toplevel)"
  grep -Eq "^### ${id}([: .]|$)" "$root/$LEDGER_REL"
}

# heading_count <ledger-text> <CLAIM-ID> — how many entry headings for the ID.
# Uses `grep -c` (reads to EOF) rather than `grep -q`: with `set -o pipefail`,
# grep -q closing the pipe early makes the producer die of SIGPIPE, turning a
# MATCH into a failure — which would silently disable competitor detection.
heading_count() {
  printf '%s\n' "$1" | grep -cE "^### ${2}([: .]|$)" || true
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
    elif claim_net git fetch origin "$branch" 2>/dev/null; then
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
  if claim_net git fetch origin "$branch" 2>/dev/null; then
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
  local branch root attempt check_fn err_file push_rc timeouts=0 timed_out=0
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
    push_rc=0
    claim_net git push -u origin HEAD 2>"$err_file" || push_rc=$?
    if [ "$push_rc" = 0 ]; then
      info "push clean on attempt $attempt — claim recorded at the recorder's office"
      return 0
    fi
    # A hung remote must not burn MAX_ATTEMPTS slow retries: three timeouts in
    # a row abort the loop, while a lone timeout falls through to the normal
    # fetch/rebase recovery below (the no-divergence refusal is skipped — a
    # timeout is not a rejection, so origin still being an ancestor is normal).
    # A push killed by an external signal (137 SIGKILL / 143 SIGTERM, e.g. the
    # OOM killer under parallel-shard load) dies silently with empty stderr,
    # which the old code misread as a rejection and misdiagnosed as
    # "no upstream divergence" (CLAIM-1145): count them with the timeouts.
    if [ "$push_rc" = 124 ] || [ "$push_rc" = 137 ] || [ "$push_rc" = 143 ]; then
      timeouts=$((timeouts + 1))
      timed_out=1
      if [ "$timeouts" -ge 3 ]; then
        cat "$err_file" >&2
        die "push timed out 3 times in a row (${CLAIM_NET_TIMEOUT:-120}s each) — the network or remote is down, resolve manually"
      fi
      info "push attempt $attempt failed (rc=$push_rc) — syncing with origin and retrying"
    else
      timeouts=0
      timed_out=0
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
    if [ "$timed_out" = 0 ]; then
      info "push rejected (attempt $attempt) — syncing with origin and retrying"
    fi
    # A fetch that only times out (or is signal-killed like a push above) is
    # the same outage as a hung push, not a new failure: count it toward the
    # streak so a loaded host (or a dead network) still aborts with the
    # streak diagnosis instead of masking it as
    # "git fetch failed mid-push-loop". A fast fetch failure is still fatal.
    fetch_rc=0
    claim_net git fetch origin "$branch" || fetch_rc=$?
    if [ "$fetch_rc" = 124 ] || [ "$fetch_rc" = 137 ] || [ "$fetch_rc" = 143 ]; then
      timeouts=$((timeouts + 1))
      if [ "$timeouts" -ge 3 ]; then
        cat "$err_file" >&2
        die "push timed out 3 times in a row (${CLAIM_NET_TIMEOUT:-120}s each) — the network or remote is down, resolve manually"
      fi
      info "fetch attempt $attempt failed (rc=$fetch_rc) — retrying push"
      continue
    elif [ "$fetch_rc" != 0 ]; then
      die "git fetch failed mid-push-loop"
    fi
    if ! git rev-parse --verify -q "origin/$branch" >/dev/null; then
      cat "$err_file" >&2; die "origin/$branch missing — push error is not a sync conflict"
    fi
    if "$check_fn"; then
      info "competitor staked this claim upstream first — yielding"
      yield_rollback
      return 2
    fi
    if [ "$timed_out" = 0 ] && git merge-base --is-ancestor "origin/$branch" HEAD; then
      cat "$err_file" >&2
      die "push rejected but no upstream divergence (push_rc=$push_rc timeouts=$timeouts) — inspect $err_file"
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
  local root cli files="" json=0 stale contested="" cid f
  while [ $# -gt 0 ]; do
    case "$1" in
      --files) files="$2"; shift 2 ;;
      --json)  json=1; shift ;;
      *) die "unknown prospect option: $1" ;;
    esac
  done
  need_repo
  root="$(git rev-parse --show-toplevel)"
  [ -f "$root/$LEDGER_REL" ] || die "ledger not found at $LEDGER_REL"
  cli="$(need_cli)"
  stale="$("$cli" stale 3 2>/dev/null || true)"
  if [ -n "$files" ]; then
    # Contest check: open CLAIMED claims whose **Files** overlap the ones this
    # agent is about to touch — the cheapest antidote to claim jumping.
    local want=",${files// /},"
    for cid in $("$cli" list --status=CLAIMED 2>/dev/null | awk 'NF { print $1 }' || true); do
      for f in $("$cli" show "$cid" 2>/dev/null | sed -n 's/^Files: //p' | tr ',' ' ' || true); do
        case "$want" in
          *",$f,"*) contested="${contested}${cid} ${f}"$'\n'; break ;;
        esac
      done
    done
    contested="${contested%$'\n'}"
  fi
  if [ "$json" = 1 ]; then
    local stale_json="" first=1
    while IFS= read -r cid; do
      [ -n "$cid" ] || continue
      [ "$first" = 1 ] || stale_json="$stale_json,"
      first=0
      stale_json="$stale_json\"$(json_escape "$cid")\""
    done < <(printf '%s\n' "$stale" | awk 'NF { print $1 }')
    printf '{"action":"prospect","next_free":"%s","stale":[%s],"contested":%s}\n' \
      "$(next_free_id)" "$stale_json" "$([ -n "$contested" ] && echo true || echo false)"
  else
    echo "next free claim ID: $(next_free_id)"
    if [ "$PUSH_MODE" = none ]; then
      print_upstream_status
    fi
    echo "--- stale ground (CLAIMED 3+ days — re-stakeable if the prospector is gone) ---"
    if [ -n "$stale" ]; then printf '%s\n' "$stale"; else echo "  (none)"; fi
    if [ -n "$files" ]; then
      if [ -n "$contested" ]; then
        echo "--- CONTESTED: open claims touching $files ---"
        printf '%s\n' "$contested"
      else
        echo "--- open ground: no CLAIMED entry touches $files ---"
      fi
    fi
    echo "--- open ground (CLAIMED / BROKEN, tail of the registry) ---"
    grep -nE "^### (CLAIM|BROKEN)-" "$root/$LEDGER_REL" | tail -20 || true
  fi
  [ -z "$contested" ] || exit 5
}

cmd_stake() {
  local id="$1"; shift
  local title="$1"; shift
  local root cli branch date author="AUTO" files="" json=0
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
      --json)   json=1; shift ;;
      *) die "unknown stake option: $1" ;;
    esac
  done

  info "prospecting: pulling the latest registry from origin"
  sync_branch || true
  if [ "$PUSH_MODE" = none ]; then
    local upstream_ref
    upstream_ref="$(verified_registry_ref stake)" || exit 1
    if [ "$(heading_count "$(git show "$upstream_ref:$LEDGER_REL" 2>/dev/null || true)" "$id")" -gt 0 ]; then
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
  acquire_lock
  need_chain_ok
  append_entry() {
    "$cli" jadd "$id" "$title" --status CLAIMED --date "$date" --author "$author" ${files:+--files "$files"}
    "$cli" add "$id" "$title" --status CLAIMED --date "$date" --author "$author" ${files:+--files "$files"}
  }
  append_atomically
  git add -- "$root/$LEDGER_REL"
  [ -f "$root/claims/claims.jsonl" ] && git add -- "$root/claims/claims.jsonl"
  git commit -m "claim: stake $id — $title (CLAIMED)"
  release_lock
  if [ "$json" = 1 ]; then json_result stake "$id" ",\"status\":\"CLAIMED\""; fi
  if [ "$PUSH_MODE" = none ]; then
    info "$id committed locally — push this branch with an authenticated transport (CLAIM_PUSH_MODE=none)"
    exit 4
  fi

  # Competitor check MUST run against the upstream registry (origin/$branch),
  # never the working tree: after our own append the local ledger always
  # contains $id, so a local grep would false-YIELD on ANY push rejection
  # (network blip, unrelated upstream divergence) and roll back the stake.
  check_competitor() {
    [ "$(heading_count "$(git show "origin/$branch:$LEDGER_REL" 2>/dev/null || true)" "$id")" -gt 0 ]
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
  local root cli branch date note="" json=0 pending=0 force=0 gates=()
  need_repo
  root="$(git rev-parse --show-toplevel)"
  [ -f "$root/$LEDGER_REL" ] || die "ledger not found at $LEDGER_REL"
  cli="$(need_cli)"
  branch="$(git rev-parse --abbrev-ref HEAD)"
  date="$(date +%F)"
  while [ $# -gt 0 ]; do
    case "$1" in
      --note)    note="$2"; shift 2 ;;
      --date)    date="$2"; shift 2 ;;
      --gate)    gates+=("$2"); shift 2 ;;
      --pending) pending=1; shift ;;
      --force)   force=1; shift ;;
      --json)    json=1; shift ;;
      *) die "unknown record option: $1" ;;
    esac
  done
  [ -n "$note" ] || die "record requires --note \"...\" (the assay report: commands, counts, exit codes)"
  # No evidence, no stamp: the protocol's "no fool's gold" rule made mechanical.
  { [ "${#gates[@]}" -gt 0 ] || [ "$pending" = 1 ]; } \
    || die "record requires evidence: pass --gate \"<command>\" (repeatable, must exit 0) or --pending when no gate can run yet"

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
  single_heading "$id"

  # Evidence: every --gate command must pass; its command line, exit code and
  # output tail ride in the addendum, so the ledger carries the proof itself.
  local g out grc tail_one last
  for g in ${gates[@]+"${gates[@]}"}; do
    # `if` (not `cmd; rc=$?`) so set -e cannot turn a red gate into exit 3
    # before the refusal below runs.
    if out="$(bash -c "$g" 2>&1)"; then grc=0; else grc=$?; fi
    if [ "$grc" != 0 ]; then
      printf '%s\n' "$out" | tail -5 >&2
      die "gate command failed (exit $grc): $g — findings NOT recorded"
    fi
    # `|| true`: pipefail would otherwise fail the assignment when a gate
    # prints nothing (grep exits 1) and kill the script silently under set -e.
    tail_one="$(printf '%s\n' "$out" | grep -v '^[[:space:]]*$' | tail -1 | cut -c1-200 || true)"
    note="$note | Gate: [$g] -> exit 0${tail_one:+ ($tail_one)}"
  done
  [ "$pending" = 1 ] && note="PENDING — $note"

  # Idempotence and hand-back guards.
  last="$(last_addendum_note "$id")"
  case "$last" in
    RELEASED*)
      [ "$force" = 1 ] || die "$id was RELEASED (ground handed back) — stake fresh ground, or pass --force" ;;
  esac
  if [ -n "$last" ] && [ "$note" = "$last" ] && [ "$force" != 1 ]; then
    die "refusing a byte-identical re-record of $id — pass --force if you really mean it"
  fi
  if [ -n "$last" ]; then
    info "note: $id already has an addendum — recording another one"
  fi

  run_repo_gate
  acquire_lock
  need_chain_ok
  need_mirror_row "$id"

  # JSONL rev first: same ordering rule as cmd_stake.
  append_entry() {
    local status=VERIFIED ref
    [ "$pending" = 1 ] && status=CLAIMED
    "$cli" jupdate "$id" --status "$status" --note "$note" --date "$date"
    # Provenance: which upstream commit the guard accepted for this addendum.
    if [ "$UPSTREAM_FETCH_OK" = 1 ]; then ref="origin/$branch"; else ref="${CLAIM_UPSTREAM_REF:-unverified}"; fi
    "$cli" verify "$id" --date "$date" --note "$note" --ref "$ref ($(git rev-parse --short "${CLAIM_UPSTREAM_REF:-$ref}" 2>/dev/null || echo unknown))"
  }
  append_atomically
  git add -- "$root/$LEDGER_REL"
  [ -f "$root/claims/claims.jsonl" ] && git add -- "$root/claims/claims.jsonl"
  git commit -m "claim: assay $id — findings addendum"
  release_lock
  if [ "$json" = 1 ]; then
    if [ "$pending" = 1 ]; then json_result record "$id" ',"status":"CLAIMED"'; else json_result record "$id" ',"status":"VERIFIED"'; fi
  fi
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
  info "$id findings recorded and pushed."
}

# release — hand abandoned ground back to the goldfield: append-only RELEASED
# addendum + SUPERSEDED status, same guard/lock/exit rules as record.
cmd_release() {
  local id="$1"; shift
  local root cli date reason="" json=0
  need_repo
  root="$(git rev-parse --show-toplevel)"
  [ -f "$root/$LEDGER_REL" ] || die "ledger not found at $LEDGER_REL"
  cli="$(need_cli)"
  date="$(date +%F)"
  while [ $# -gt 0 ]; do
    case "$1" in
      --reason) reason="$2"; shift 2 ;;
      --date)   date="$2"; shift 2 ;;
      --json)   json=1; shift ;;
      *) die "unknown release option: $1" ;;
    esac
  done
  [ -n "$reason" ] || die "release requires --reason \"...\" (why the ground is handed back)"

  info "prospecting: pulling the latest registry from origin"
  sync_branch || true
  if [ "$UPSTREAM_FETCH_OK" != 1 ]; then
    verified_registry_ref release >/dev/null || exit 1
  fi
  if ! grep -q "^### ${id}" "$root/$LEDGER_REL"; then
    die "$id is not in the registry"
  fi
  single_heading "$id"
  acquire_lock
  need_chain_ok
  need_mirror_row "$id"

  append_entry() {
    "$cli" jupdate "$id" --status SUPERSEDED --note "RELEASED — $reason" --date "$date"
    "$cli" verify "$id" --date "$date" --note "RELEASED — $reason"
  }
  append_atomically
  git add -- "$root/$LEDGER_REL"
  [ -f "$root/claims/claims.jsonl" ] && git add -- "$root/claims/claims.jsonl"
  git commit -m "claim: release $id — $reason"
  release_lock
  if [ "$json" = 1 ]; then json_result release "$id" ',"status":"SUPERSEDED"'; fi
  if [ "$PUSH_MODE" = none ]; then
    info "$id released locally — push this branch with an authenticated transport (CLAIM_PUSH_MODE=none)"
    exit 4
  fi

  check_competitor() { return 1; }
  set +e
  push_loop check_competitor
  local rc=$?
  set -e
  [ "$rc" = 0 ] || exit "$rc"
  info "$id released — ground handed back to the goldfield."
}

usage() {
  cat <<'EOF'
claim.sh — stake and record claims in the CLAIMS_LEDGER work queue (docs/CLAIM_PROTOCOL.md)

Usage:
  claim.sh stake  <CLAIM-ID> "<TITLE>" [--files f1,f2] [--author A] [--json]
      Full staking ritual: fetch the latest registry, verify the ground is
      unclaimed, append the CLAIMED entry, commit, and push — resolving
      conflicts iteratively until the push is clean. If a competitor staked
      the same claim first, you YIELD (exit 2): prospect again and stake
      elsewhere. Never start work before this succeeds.

  claim.sh record <CLAIM-ID> --note "..." (--gate "<cmd>" ... | --pending)
                  [--date YYYY-MM-DD] [--force] [--json]
  claim.sh assay  <CLAIM-ID> ...                (alias)
      Record findings. Evidence is mandatory: each --gate command is run (it
      must exit 0) and its command line, exit code and output tail go into the
      addendum; --pending records without gates and leaves the claim CLAIMED.
      Runs `sh tools/validate.sh --fast` first when the repo ships it, refuses
      a byte-identical repeat unless --force, and refuses ground that resolves
      to more than one entry heading. When the fetch failed (either mode) the
      addendum is refused unless CLAIM_UPSTREAM_REF names the upstream commit
      you verified — findings never land on an unverified ledger.

  claim.sh release <CLAIM-ID> --reason "..." [--date YYYY-MM-DD] [--json]
      Hand abandoned ground back: an append-only RELEASED addendum plus
      SUPERSEDED status, so another prospector can stake it.

  claim.sh prospect [--files a,b] [--json]
      Show the next free claim ID, stale CLAIMED ground, and the tail of open
      ground (CLAIMED / BROKEN entries). With --files, list open CLAIMED claims
      whose **Files** overlap and exit 5 (CONTESTED) when any do. With
      CLAIM_PUSH_MODE=none, also prints the credential-less handshake: the
      upstream ref to pass as CLAIM_UPSTREAM_REF, whether local HEAD contains
      it (or is behind), the next free ID there, and the stake command.

  claim.sh help
      This help.

Exit codes: 0 ok | 1 usage/env/guard/gate/integrity error
            2 YIELDED (claim jumped — prospect again) | 3 unrecoverable sync failure
            4 committed locally, push pending | 5 CONTESTED (prospect --files)
Environment: CLAIM_SYNC_ATTEMPTS (default 20) bounds the push/rebase loop.
             CLAIM_PUSH_MODE=git|none — "none" commits the stake/record/release
             locally and skips the push when this host has no Git credentials
             (exit 4); sync with an authenticated transport, then push.
             CLAIM_UPSTREAM_REF=<ref> — the upstream commit you verified
             (e.g. FETCH_HEAD): required when the fetch failed, in either mode.
             A stake checks the claim ID against it; a record refuses to append
             without it.
             CLAIM_GATE=off — skip the fast repo gate before a record commits.
             CLAIM_LOCK=off — skip the per-clone append lock.
             CLAIM_NET_TIMEOUT=<secs> — bound every network git op
             (fetch/push, default 120, 0 disables); a hung op aborts with
             124, and three consecutive push timeouts abort the push loop.
EOF
}

case "${1:-help}" in
  stake)    shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_stake "$@" ;;
  record)   shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_record "$@" ;;
  assay)    shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_record "$@" ;;
  release)  shift; [ $# -ge 2 ] || { usage >&2; exit 1; }; cmd_release "$@" ;;
  prospect) shift; cmd_prospect "$@" ;;
  help|-h|--help) usage ;;
  *) usage >&2; exit 1 ;;
esac
