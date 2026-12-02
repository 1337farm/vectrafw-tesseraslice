#!/usr/bin/env bash
# tools/test_claim_sh.sh — hermetic self-tests for tools/claim.sh
#
# Covers the credential-less workflow used on cloud/CI hosts:
#   * CLAIM_PUSH_MODE=none commits the entry and exits 4 without pushing
#   * the stale-registry guard refuses unverified stakes and records (none
#     mode, and git mode when the fetch failed), rejects malformed refs, and
#     YIELDs when the verified ref already holds the ID
#   * prospect prints the credential-less handshake
#   * next_free_id counts entry headings only (prose mentions do not allocate)
#   * the default git mode still pushes to a writable remote
#
# Everything runs in a throwaway repo with no system rustc on PATH (claim.sh
# must discover the repo-local wrapper) and no network, except the optional
# authentication-failure case: set CLAIM_SH_TEST_NETWORK=1 to include it.
#
# Usage: bash tools/test_claim_sh.sh
set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PASS=0
FAIL=0

ok() { PASS=$((PASS + 1)); printf 'ok   %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'FAIL %s\n' "$1"; }

expect_rc() {
  if [ "$2" = "$1" ]; then ok "$3 (rc=$2)"; else bad "$3 (want rc=$1, got $2)"; fi
}
expect_contains() {
  case "$1" in *"$2"*) ok "$3" ;; *) bad "$3 (missing: $2)" ;; esac
}
expect_file() {
  if grep -qF -- "$2" "$1"; then ok "$3"; else bad "$3 (missing in $1: $2)"; fi
}
expect_file_absent() {
  if grep -qF -- "$2" "$1"; then bad "$3 (unexpected: $2)"; else ok "$3"; fi
}
expect_count() {
  local got
  got="$(wc -l < "$1" | tr -d ' ')"
  if [ "$got" = "$2" ]; then ok "$3 ($got lines)"; else bad "$3 (want $2 lines, got $got)"; fi
}

RUSTC="$(command -v rustc || true)"
RUSTUP_HOME_REAL="${RUSTUP_HOME:-}"
CARGO_HOME_REAL="${CARGO_HOME:-}"
if [ -z "$RUSTC" ] && [ -x "$ROOT/tools/rust/cargo/bin/rustc" ]; then
  RUSTC="$ROOT/tools/rust/cargo/bin/rustc"
  RUSTUP_HOME_REAL="${RUSTUP_HOME_REAL:-$ROOT/tools/rust/rustup}"
  CARGO_HOME_REAL="${CARGO_HOME_REAL:-$ROOT/tools/rust/cargo}"
fi
if [ -z "$RUSTC" ]; then
  echo "SKIP claim.sh self-tests: rustc not found (run bash tools/install.sh first)" >&2
  exit 0
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/claim_sh_test.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

REPO="$TMP/repo"
BARE="$TMP/remote.git"
LEDGER="$REPO/docs/development/CLAIMS_LEDGER.md"
JSONL="$REPO/claims/claims.jsonl"
mkdir -p "$REPO/tools/rust/cargo/bin" "$REPO/docs/development" "$REPO/claims" "$TMP/home"
cp "$ROOT/tools/claim.sh" "$ROOT/tools/claims_cli.rs" "$REPO/tools/"

# Wrapper proving need_cli() falls back to the repo-local toolchain.
cat > "$REPO/tools/rust/cargo/bin/rustc" <<WRAP
#!/bin/sh
[ -n "$RUSTUP_HOME_REAL" ] && export RUSTUP_HOME="$RUSTUP_HOME_REAL"
[ -n "$CARGO_HOME_REAL" ] && export CARGO_HOME="$CARGO_HOME_REAL"
exec "$RUSTC" "\$@"
WRAP
chmod +x "$REPO/tools/rust/cargo/bin/rustc"

cat > "$LEDGER" <<'MD'
# Claims Ledger

### CLAIM-001: seed entry
**Status**: VERIFIED
**Date**: 2026-11-14
**Author**: TEST
**Files**: none
MD
: > "$JSONL"

git -C "$REPO" init -q -b main
git -C "$REPO" config user.email test@example.com
git -C "$REPO" config user.name Test
git -C "$REPO" add -A
git -C "$REPO" commit -qm init
git init -q --bare "$BARE"
git -C "$REPO" remote add origin "$BARE"
git -C "$REPO" push -q -u origin main

# Run claim.sh with no credentials, no user git config and no rustc on PATH.
run_claim() { # run_claim <mode> <upstream-ref-or-empty> <claim args...>
  local mode="$1" ref="$2"
  shift 2
  if [ -n "$ref" ]; then
    ( cd "$REPO" && env -i PATH=/usr/bin:/bin HOME="$TMP/home" \
        GIT_TERMINAL_PROMPT=0 CLAIM_PUSH_MODE="$mode" CLAIM_UPSTREAM_REF="$ref" \
        bash tools/claim.sh "$@" ) 2>&1
  else
    ( cd "$REPO" && env -i PATH=/usr/bin:/bin HOME="$TMP/home" \
        GIT_TERMINAL_PROMPT=0 CLAIM_PUSH_MODE="$mode" \
        bash tools/claim.sh "$@" ) 2>&1
  fi
}

echo "--- fallback: commit locally, no push ---"
out="$(run_claim none "" stake CLAIM-002 "Fallback entry" --files a)"; rc=$?
expect_rc 4 "$rc" "none-mode stake exits 4"
expect_file "$LEDGER" "### CLAIM-002" "none-mode stake appends the entry"
if [ "$(git -C "$BARE" rev-list --count main)" = 1 ]; then
  ok "none-mode stake leaves the remote untouched"
else
  bad "none-mode stake pushed unexpectedly"
fi

out="$(run_claim none "" record CLAIM-002 --date 2026-11-15 --note "test note")"; rc=$?
expect_rc 4 "$rc" "none-mode record exits 4"
expect_file "$LEDGER" "### VERIFICATION: CLAIM-002" "none-mode record appends the addendum"
expect_count "$JSONL" 2 "JSONL has stake + record revisions"

echo "--- guard: unverified registry is refused ---"
git -C "$REPO" remote set-url origin "$TMP/missing.git"
out="$(run_claim none "" stake CLAIM-003 "No ref" --files a)"; rc=$?
expect_rc 1 "$rc" "stake without CLAIM_UPSTREAM_REF is refused"
expect_contains "$out" "CLAIM_UPSTREAM_REF" "refusal names the required variable"
expect_file_absent "$LEDGER" "### CLAIM-003" "refused stake appends nothing"

out="$(run_claim none nope stake CLAIM-004 "Bad ref" --files a)"; rc=$?
expect_rc 1 "$rc" "malformed CLAIM_UPSTREAM_REF is refused"
expect_contains "$out" "is not a commit" "malformed ref is explained"
expect_file_absent "$LEDGER" "### CLAIM-004" "malformed ref appends nothing"

echo "--- guard: unverified registry refuses a record ---"
head_before="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "" record CLAIM-002 --note "unverified findings")"; rc=$?
expect_rc 1 "$rc" "record without CLAIM_UPSTREAM_REF is refused"
expect_contains "$out" "unverified registry" "record refusal names the unverified registry"
expect_contains "$out" "CLAIM_UPSTREAM_REF" "record refusal names the required variable"
expect_file_absent "$LEDGER" "unverified findings" "refused record appends no findings"
if [ "$(git -C "$REPO" rev-parse HEAD)" = "$head_before" ]; then
  ok "refused record creates no commit"
else
  bad "refused record committed anyway"
fi

out="$(run_claim none nope record CLAIM-002 --note "malformed findings")"; rc=$?
expect_rc 1 "$rc" "malformed CLAIM_UPSTREAM_REF refuses a record"
expect_contains "$out" "is not a commit" "record refusal explains the malformed ref"
expect_file_absent "$LEDGER" "malformed findings" "malformed ref appends no findings"

echo "--- guard: a caller-verified ref still permits a record ---"
verified_ref="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "$verified_ref" record CLAIM-002 --date 2026-11-16 --note "verified findings")"; rc=$?
expect_rc 4 "$rc" "record with CLAIM_UPSTREAM_REF exits 4"
expect_file "$LEDGER" "verified findings" "verified record appends the addendum"

echo "--- guard: competitor in the verified ref yields ---"
git -C "$REPO" checkout -q -b upstream-sim
printf '\n### CLAIM-777: taken upstream\n**Status**: CLAIMED\n**Date**: 2026-11-15\n' >> "$LEDGER"
git -C "$REPO" commit -qam "simulate upstream claim"
git -C "$REPO" checkout -q main
out="$(run_claim none upstream-sim stake CLAIM-777 "Yield" --files a)"; rc=$?
expect_rc 2 "$rc" "ID taken in the verified ref yields"
expect_contains "$out" "CLAIM-778" "yield reports the next free upstream ID"
expect_file_absent "$LEDGER" "### CLAIM-777" "yield appends nothing locally"

echo "--- prospect handshake ---"
sha="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "$sha" prospect)"; rc=$?
expect_rc 0 "$rc" "prospect exits 0"
expect_contains "$out" "credential-less handshake" "handshake header is printed"
expect_contains "$out" "upstream ref:" "handshake names the upstream ref"
expect_contains "$out" "current (HEAD" "handshake reports the registry as current"
expect_contains "$out" "stake with:" "handshake prints the stake command"

echo "--- allocator: headings only ---"
printf '\n**Note**: see CLAIM-900 and CLAIM-901 for context.\n' >> "$LEDGER"
git -C "$REPO" add -A
git -C "$REPO" commit -qm "prose mentions CLAIM-900/901"
out="$(run_claim none "" prospect)"
expect_contains "$out" "next free claim ID: CLAIM-3" "prose mentions do not inflate the next free ID"
printf '\n### CLAIM-009: title mentions CLAIM-500 and CLAIM-501\n**Status**: CLAIMED\n' >> "$LEDGER"
git -C "$REPO" commit -qam "heading title mentions other IDs"
out="$(run_claim none "" prospect)"
expect_contains "$out" "next free claim ID: CLAIM-10" "IDs in a heading title do not allocate"

echo "--- default git mode still pushes ---"
git -C "$REPO" remote set-url origin "$BARE"
git -C "$REPO" reset -q --hard origin/main
out="$(run_claim git "" stake CLAIM-005 "Push entry" --files a)"; rc=$?
expect_rc 0 "$rc" "git-mode stake exits 0"
if [ "$(git -C "$BARE" rev-list --count main)" = 2 ]; then
  ok "git-mode stake reached the remote"
else
  bad "git-mode stake did not reach the remote"
fi

out="$(run_claim git "" record CLAIM-005 --note "pushed findings")"; rc=$?
expect_rc 0 "$rc" "git-mode record exits 0"
if [ "$(git -C "$BARE" rev-list --count main)" = 3 ]; then
  ok "git-mode record reached the remote (guard does not block git mode)"
else
  bad "git-mode record did not reach the remote"
fi

echo "--- guard: git mode refuses a record when the fetch failed ---"
# origin/main still resolves (stale) after the remote breaks; a git-mode record
# must not append findings against it and wait for the push to fail.
git -C "$REPO" remote set-url origin "$TMP/missing.git"
head_before="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim git "" record CLAIM-005 --note "stale findings")"; rc=$?
expect_rc 1 "$rc" "git-mode record with a failed fetch is refused"
expect_contains "$out" "unverified registry" "git-mode refusal names the unverified registry"
expect_contains "$out" "CLAIM_UPSTREAM_REF" "git-mode refusal names the required variable"
expect_file_absent "$LEDGER" "stale findings" "refused git-mode record appends no findings"
if [ "$(git -C "$REPO" rev-parse HEAD)" = "$head_before" ]; then
  ok "refused git-mode record creates no commit"
else
  bad "refused git-mode record committed anyway"
fi

if [ "${CLAIM_SH_TEST_NETWORK:-0}" = 1 ]; then
  echo "--- authentication failure is fast ---"
  git -C "$REPO" reset -q --hard origin/main
  git -C "$REPO" remote set-url origin https://github.com/example-org/definitely-not-a-real-repo-xyz.git
  start="$(date +%s)"
  out="$(run_claim git "" stake CLAIM-006 "Auth failure" --files a)"; rc=$?
  elapsed=$(( $(date +%s) - start ))
  expect_rc 4 "$rc" "credential failure exits 4"
  expect_contains "$out" "needs credentials" "credential failure is explained"
  if [ "$elapsed" -lt 30 ]; then ok "credential failure is not retried ($elapsed s)"; else bad "credential failure took ${elapsed}s"; fi
else
  echo "SKIP credential-failure fast path (set CLAIM_SH_TEST_NETWORK=1 to run)"
fi

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
