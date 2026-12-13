#!/usr/bin/env bash
# tools/test_claim_sh.sh — hermetic self-tests for tools/claim.sh
#
# Covers the workflow used on cloud/CI hosts:
#   * CLAIM_PUSH_MODE=none commits the entry and exits 4 without pushing
#   * the stale-registry guard refuses unverified stakes and records (none
#     mode, and git mode when the fetch failed), rejects malformed refs, and
#     YIELDs when the verified ref already holds the ID
#   * record demands evidence (--gate must exit 0 / --pending), refuses a
#     byte-identical repeat, and stamps **Verified-against** on the addendum
#   * pre-append integrity: a corrupt JSONL chain or a duplicated entry ID
#     refuses the append, and a failed append restores both stores
#   * release hands ground back (RELEASED addendum, SUPERSEDED status)
#   * prospect reports stale ground, --files contests, and --json is parseable
#   * the fast repo gate runs before a record commits (CLAIM_GATE=off skips)
#   * a YIELD after a rejected push drops only our registry commit (dirty
#     work survives) — the old `git reset --hard` is gone
#   * push_needs_credentials recognises credential failures
#   * the protocol doc stays in sync with claim.sh's env vars and exit codes
#   * next_free_id counts entry headings only (prose mentions do not allocate)
#   * the default git mode still pushes to a writable remote
#   * BROKEN- defect ids stake and record through both mirrors (the md side
#     used to reject the prefix while jadd accepted it, wedging the mirrors)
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
expect_unchanged() { # expect_unchanged <file> <sha> <label>
  if [ "$(git hash-object "$1")" = "$2" ]; then ok "$3"; else bad "$3 (file changed)"; fi
}

RUSTC="$(command -v rustc || true)"
RUSTUP_HOME_REAL="${RUSTUP_HOME:-}"
CARGO_HOME_REAL="${CARGO_HOME:-}"
if [ -z "$RUSTC" ] && [ -x "$ROOT/tools/rust/cargo/bin/rustc" ]; then
  RUSTC="$ROOT/tools/rust/cargo/bin/rustc"
  RUSTUP_HOME_REAL="${RUSTUP_HOME_REAL:-$ROOT/tools/rust/rustup}"
  CARGO_HOME_REAL="${CARGO_HOME_REAL:-$ROOT/tools/rust/cargo}"
fi
# A system rustc is usually a rustup shim too: it resolves its toolchain via
# RUSTUP_HOME/CARGO_HOME (defaulting to $HOME/.rustup and $HOME/.cargo), but
# run_claim wipes the env (env -i HOME=$TMP/home), so the wrapper it generates
# must carry the REAL dirs captured here — otherwise the shim finds no
# toolchain and every claim.sh op needing claims_cli exits 1 (56 hermetic
# FAILs on hosts without the repo-local toolchain). Resolve rustup's own
# defaults in this (full-env) shell; explicit RUSTUP_HOME/CARGO_HOME win.
if [ -n "$RUSTC" ] && [ "$RUSTC" != "$ROOT/tools/rust/cargo/bin/rustc" ]; then
  RUSTUP_HOME_REAL="${RUSTUP_HOME_REAL:-${RUSTUP_HOME:-$HOME/.rustup}}"
  CARGO_HOME_REAL="${CARGO_HOME_REAL:-${CARGO_HOME:-$HOME/.cargo}}"
fi
# The repo-local "rustc" is a rustup shim: it needs its own RUSTUP_HOME /
# CARGO_HOME even when the caller already put it on PATH.
if [ -n "$RUSTC" ] && [ "$RUSTC" = "$ROOT/tools/rust/cargo/bin/rustc" ]; then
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

*End of Claims Ledger - Append new claims sequentially. Never modify existing entries.*
MD
: > "$JSONL"

git -C "$REPO" init -q -b main
git -C "$REPO" config user.email test@example.com
git -C "$REPO" config user.name Test
printf 'keep me\n' > "$REPO/keep.txt"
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
run_claim_env() { # run_claim_env <extra-env-assignment> <mode> <ref> <args...>
  local extra="$1" mode="$2" ref="$3"
  shift 3
  ( cd "$REPO" && env -i PATH=/usr/bin:/bin HOME="$TMP/home" \
      GIT_TERMINAL_PROMPT=0 CLAIM_PUSH_MODE="$mode" CLAIM_UPSTREAM_REF="$ref" \
      "$extra" bash tools/claim.sh "$@" ) 2>&1
}


# Parallel shards: the suite splits into five functions with disjoint mutable
# state (shard_a owns $REPO/$BARE; the rest own per-shard $TMP trees and read
# $ROOT read-only, except shard_c which is the sole writer of the real manifest
# re-pin and the release stamp sidecar). The two `fixtures.sh audit` runs are
# read-only and deterministic, so shard_e runs the audit once and emits both
# verdicts. A driver replays per-shard logs in a,b,c,d,e order and aggregates
# `ok   `/`FAIL ` lines, so verdict counts match the old serial run exactly.
# CLAIM_SH_JOBS: unset/auto/parallel = parallel, 1/serial = serial fallback,
# anything else exits 1 (fail-closed). No new tools or languages.

mkmanifest() {
  printf '%s\n' "$@" > "$TMP/fixtures.md5"
}

shard_a() {
[ "${SHARD_BG:-0}" = 1 ] && trap - EXIT
echo "--- fallback: commit locally, no push ---"
out="$(run_claim none "" stake CLAIM-002 "Fallback entry" --files a)"; rc=$?
expect_rc 4 "$rc" "none-mode stake exits 4"
expect_file "$LEDGER" "### CLAIM-002" "none-mode stake appends the entry"
if [ "$(git -C "$BARE" rev-list --count main)" = 1 ]; then
  ok "none-mode stake leaves the remote untouched"
else
  bad "none-mode stake pushed unexpectedly"
fi

echo "--- evidence is mandatory ---"
head_before="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "" record CLAIM-002 --note "no evidence")"; rc=$?
expect_rc 1 "$rc" "record without --gate/--pending is refused"
expect_contains "$out" "requires evidence" "refusal names the evidence requirement"
expect_file_absent "$LEDGER" "no evidence" "refused record appends nothing"
if [ "$(git -C "$REPO" rev-parse HEAD)" = "$head_before" ]; then
  ok "refused record creates no commit"
else
  bad "refused record committed anyway"
fi

echo "--- evidence: a passing gate is embedded ---"
out="$(run_claim none "" record CLAIM-002 --date 2026-11-15 --note "test note" --gate 'true')"; rc=$?
expect_rc 4 "$rc" "record with a passing --gate exits 4"
expect_file "$LEDGER" "### VERIFICATION: CLAIM-002" "record appends the addendum"
expect_file "$LEDGER" "Gate: [true] -> exit 0" "the addendum carries the gate command and verdict"
expect_file "$LEDGER" "**Verified-against**: " "the addendum records the verified ref"
expect_count "$JSONL" 2 "JSONL has stake + record revisions"
note_hash="$(git -C "$REPO" hash-object "$LEDGER")"

echo "--- broken ids: stake writes both mirrors, record verifies ---"
out="$(run_claim none "" stake BROKEN-100 "Defect entry" --files a)"; rc=$?
expect_rc 4 "$rc" "none-mode BROKEN stake exits 4"
expect_file "$LEDGER" "### BROKEN-100" "BROKEN stake appends the md heading"
out="$(run_claim none "" record BROKEN-100 --note "fixed" --gate 'true')"; rc=$?
expect_rc 4 "$rc" "BROKEN record with a passing --gate exits 4"
expect_file "$LEDGER" "### VERIFICATION: BROKEN-100" "BROKEN record appends the addendum"

echo "--- evidence: a failing gate records nothing ---"
before_hash="$(git hash-object "$LEDGER")"
out="$(run_claim none "" record CLAIM-002 --note "must not land" --gate 'exit 3')"; rc=$?
expect_rc 1 "$rc" "record with a failing --gate is refused"
expect_contains "$out" "gate command failed (exit 3)" "the failing gate exit code is reported"
expect_unchanged "$LEDGER" "$before_hash" "failed gate leaves the ledger byte-identical"

echo "--- evidence: --pending keeps the claim open ---"
out="$(run_claim none "" record CLAIM-002 --date 2026-11-16 --note "work in progress" --pending)"; rc=$?
expect_rc 4 "$rc" "record --pending exits 4"
expect_file "$LEDGER" "PENDING — work in progress" "the pending addendum is marked PENDING"

echo "--- idempotence: an identical addendum is refused, --force allows it ---"
same="$(run_claim none "" record CLAIM-002 --date 2026-11-16 --note "work in progress" --pending)"; rc=$?
expect_rc 1 "$rc" "a byte-identical re-record is refused"
expect_contains "$same" "byte-identical" "the duplicate refusal explains itself"
out="$(run_claim none "" record CLAIM-002 --date 2026-11-16 --note "work in progress" --pending --force)"; rc=$?
expect_rc 4 "$rc" "--force allows the deliberate repeat"

echo "--- ledger end marker: entries land above it ---"
marker_last() { # line number of the last non-empty line
  grep -nv '^[[:space:]]*$' "$LEDGER" | tail -1 | cut -d: -f1
}
marker_line() { grep -n '^\*End of Claims Ledger' "$LEDGER" | cut -d: -f1; }
if [ "$(grep -c '^\*End of Claims Ledger' "$LEDGER")" = 1 ]; then
  ok "exactly one end marker after repeated appends"
else
  bad "end marker duplicated or lost"
fi
if [ "$(marker_line)" = "$(marker_last)" ]; then
  ok "the end marker is still the last non-empty line"
else
  bad "an entry landed below the end marker"
fi
if [ "$(grep -n '^### CLAIM-002' "$LEDGER" | cut -d: -f1)" -lt "$(marker_line)" ]; then
  ok "the entry was inserted before the marker, not below it"
else
  bad "the entry was appended below the marker"
fi

echo "--- json: one machine-readable object ---"
out="$(run_claim none "" prospect --json)"; rc=$?
expect_rc 0 "$rc" "prospect --json exits 0"
expect_contains "$out" '"next_free"' "prospect --json carries next_free"
out="$(run_claim none "" stake CLAIM-010 "JSON entry" --files b --json)"; rc=$?
expect_rc 4 "$rc" "stake --json still exits 4 in none mode"
expect_contains "$out" '"action":"stake"' "stake --json reports the action"
expect_contains "$out" '"next_free":"CLAIM-' "stake --json reports the next free ID"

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
out="$(run_claim none "" record CLAIM-002 --note "unverified findings" --pending)"; rc=$?
expect_rc 1 "$rc" "record without CLAIM_UPSTREAM_REF is refused"
expect_contains "$out" "unverified registry" "record refusal names the unverified registry"
expect_contains "$out" "CLAIM_UPSTREAM_REF" "record refusal names the required variable"
expect_file_absent "$LEDGER" "unverified findings" "refused record appends no findings"
if [ "$(git -C "$REPO" rev-parse HEAD)" = "$head_before" ]; then
  ok "refused record creates no commit"
else
  bad "refused record committed anyway"
fi

out="$(run_claim none nope record CLAIM-002 --note "malformed findings" --pending)"; rc=$?
expect_rc 1 "$rc" "malformed CLAIM_UPSTREAM_REF refuses a record"
expect_contains "$out" "is not a commit" "record refusal explains the malformed ref"
expect_file_absent "$LEDGER" "malformed findings" "malformed ref appends no findings"

echo "--- guard: a caller-verified ref still permits a record ---"
verified_ref="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "$verified_ref" record CLAIM-002 --date 2026-11-17 --note "verified findings" --pending)"; rc=$?
expect_rc 4 "$rc" "record with CLAIM_UPSTREAM_REF exits 4"
expect_file "$LEDGER" "verified findings" "verified record appends the addendum"

echo "--- integrity: a corrupt JSONL chain is refused ---"
ledger_hash="$(git hash-object "$LEDGER")"
jsonl_hash="$(git hash-object "$JSONL")"
python3 - "$JSONL" <<'TAMPER'
import json, sys
p = sys.argv[1]
lines = open(p).read().splitlines()
row = json.loads(lines[-1])
row["hash"] = "deadbeef"
lines[-1] = json.dumps(row, separators=(",", ":"))
open(p, "w").write("\n".join(lines) + "\n")
TAMPER
out="$(run_claim none "$verified_ref" record CLAIM-002 --note "onto a broken chain" --pending)"; rc=$?
expect_rc 1 "$rc" "record refuses a corrupt chain"
expect_contains "$out" "chain is corrupt" "the refusal names the corrupt chain"
expect_unchanged "$LEDGER" "$ledger_hash" "corrupt chain leaves the ledger untouched"
git -C "$REPO" checkout -q -- claims/claims.jsonl

echo "--- integrity: an ambiguous ID is refused ---"
printf '\n### CLAIM-065: first\n**Status**: CLAIMED\n**Date**: 2026-11-15\n\n### CLAIM-065: second\n**Status**: CLAIMED\n**Date**: 2026-11-15\n' >> "$LEDGER"
git -C "$REPO" commit -qam "simulate duplicated heading"
dupes_ref="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "$dupes_ref" record CLAIM-065 --note "ambiguous" --pending)"; rc=$?
expect_rc 1 "$rc" "record refuses an ID with two headings"
expect_contains "$out" "share that ID" "the ambiguity refusal explains itself"
git -C "$REPO" reset -q --hard HEAD~1

echo "--- integrity: a failed append restores both stores ---"
real_cli="$REPO/tools/claims_cli"
[ -x "$real_cli" ] || ( cd "$REPO/tools" && PATH="$REPO/tools/rust/cargo/bin:$PATH" rustc claims_cli.rs -o claims_cli --edition 2021 )
cp "$real_cli" "$TMP/real_cli"
cat > "$real_cli" <<STUB
#!/bin/sh
case "\$1" in
  add|verify) echo "stub: \$1 refused" >&2; exit 1 ;;
esac
exec "$TMP/real_cli" "\$@"
STUB
chmod +x "$real_cli"
ledger_hash="$(git hash-object "$LEDGER")"
jsonl_lines="$(wc -l < "$JSONL" | tr -d ' ')"
out="$(run_claim none "$verified_ref" record CLAIM-002 --note "append should fail" --pending)"; rc=$?
expect_rc 1 "$rc" "a failed ledger append exits 1"
expect_contains "$out" "both stores restored" "the failure reports the rollback"
expect_unchanged "$LEDGER" "$ledger_hash" "rollback restores the ledger"
if [ "$(wc -l < "$JSONL" | tr -d ' ')" = "$jsonl_lines" ]; then
  ok "rollback restores the JSONL store"
else
  bad "JSONL store left half-written"
fi
cp "$TMP/real_cli" "$real_cli"

echo "--- release: ground handed back ---"
out="$(run_claim none "$verified_ref" release CLAIM-010 --reason "abandoned for the test")"; rc=$?
expect_rc 4 "$rc" "release exits 4 in none mode"
expect_file "$LEDGER" "RELEASED — abandoned for the test" "release appends a RELEASED addendum"
expect_file "$JSONL" '"SUPERSEDED"' "release marks the JSONL row SUPERSEDED"
out="$(run_claim none "$verified_ref" record CLAIM-010 --note "after release" --pending)"; rc=$?
expect_rc 1 "$rc" "record on released ground is refused"
expect_contains "$out" "RELEASED" "the refusal names the release"
out="$(run_claim none "$verified_ref" record CLAIM-010 --note "after release" --pending --force)"; rc=$?
expect_rc 4 "$rc" "--force records on released ground"

echo "--- prospect: stale ground and --files contests ---"
# A recorded claim is VERIFIED ground and must not contest; a still-open one
# must. (CLAIM-002 above is recorded, so the fixture is a separate open claim.)
printf '\n### CLAIM-008: open contest fixture\n**Status**: CLAIMED\n**Date**: 2026-11-20\n**Files**: contestme.txt\n' >> "$LEDGER"
out="$(run_claim none "$verified_ref" prospect --files contestme.txt)"; rc=$?
expect_rc 5 "$rc" "prospect --files contests an open claim on that file"
expect_contains "$out" "CONTESTED" "the contest is announced"
expect_contains "$out" "stale ground" "prospect reports stale ground"
out="$(run_claim none "$verified_ref" prospect --files nothing-here.txt)"; rc=$?
expect_rc 0 "$rc" "prospect --files with no overlap exits 0"
expect_contains "$out" "no CLAIMED entry touches" "the clean result is announced"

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
expect_contains "$out" "next free claim ID: CLAIM-11" "prose mentions do not inflate the next free ID"
printf '\n### CLAIM-009: title mentions CLAIM-500 and CLAIM-501\n**Status**: CLAIMED\n' >> "$LEDGER"
git -C "$REPO" commit -qam "heading title mentions other IDs"
out="$(run_claim none "" prospect)"
expect_contains "$out" "next free claim ID: CLAIM-11" "IDs in a heading title do not allocate"

echo "--- ledger end marker: a drifted marker is moved back to EOF ---"
python3 - "$LEDGER" <<'DRIFT'
import sys
p = sys.argv[1]
lines = open(p).read().split("\n")
marker = [l for l in lines if l.startswith("*End of Claims Ledger")][0]
lines = [l for l in lines if not l.startswith("*End of Claims Ledger")]
while lines and not lines[-1].strip():
    lines.pop()
seed = next(i for i, l in enumerate(lines) if l.startswith("### CLAIM-001"))
lines = lines[:seed + 5] + ["", marker] + lines[seed + 5:]
open(p, "w").write("\n".join(lines) + "\n")
DRIFT
if [ "$(marker_line)" != "$(marker_last)" ]; then
  ok "the fixture reproduces the drift (marker mid-file)"
else
  bad "could not reproduce the drift"
fi
drift_ref="$(git -C "$REPO" rev-parse HEAD)"
out="$(run_claim none "$drift_ref" stake CLAIM-060 "Marker repair" --files d)"; rc=$?
expect_rc 4 "$rc" "a stake onto a drifted ledger succeeds"
if [ "$(grep -c '^\*End of Claims Ledger' "$LEDGER")" = 1 ]; then
  ok "the repair leaves exactly one marker"
else
  bad "the repair duplicated or lost the marker"
fi
if [ "$(marker_line)" = "$(marker_last)" ]; then
  ok "the drifted marker is back at EOF"
else
  bad "the marker is still mid-file"
fi
if [ "$(grep -n '^### CLAIM-060' "$LEDGER" | cut -d: -f1)" -lt "$(marker_line)" ]; then
  ok "the new entry landed above the repaired marker"
else
  bad "the new entry landed below the marker"
fi
out="$( cd "$REPO" && env -i PATH=/usr/bin:/bin HOME="$TMP/home" \
    "$REPO/tools/claims_cli" check 2>&1 )"
case "$out" in
  *"end marker is not the last"*) bad "check still warns about marker drift" ;;
  *) ok "check no longer warns about marker drift" ;;
esac

echo "--- corrections clear historical defects without editing entries ---"
fix="$TMP/corrections.md"
cat > "$fix" <<'MD'
# L

### CLAIM-001: seed
**Status**: VERIFIED
**Date**: 2026-11-14

### CLAIM-002: first use of the ID
**Status**: CLAIMED
**Date**: 2026-11-20

### CLAIM-002: collided second use
**Status**: CLAIMED
**Date**: 2026-11-20

### CLAIM-003 VERIFIED addendum (2026-11-20): legacy heading shape
**Status**: VERIFIED

*End of Claims Ledger - Append new claims sequentially.*
MD
out="$(CLAIMS_LEDGER="$fix" "$real_cli" check 2>&1)"; rc=$?
expect_rc 1 "$rc" "a duplicate ID and a dateless legacy heading fail check"
case "$out" in
  *"Duplicate ID CLAIM-002"*) ok "check names the duplicate ID" ;;
  *) bad "check did not name the duplicate ID" ;;
esac
case "$out" in
  *"Bad date  for CLAIM-003 VERIFIED addendum (2026-11-20)"*) ok "check names the dateless legacy heading" ;;
  *) bad "check did not name the dateless legacy heading" ;;
esac
CLAIMS_LEDGER="$fix" "$real_cli" correct CLAIM-999 --date 2026-12-02 --resolves date > /dev/null 2>&1; rc=$?
expect_rc 1 "$rc" "correct refuses a target that has no heading"
CLAIMS_LEDGER="$fix" "$real_cli" correct CLAIM-002 --date 2026-12-02 --resolves bogus > /dev/null 2>&1; rc=$?
expect_rc 1 "$rc" "correct refuses an unknown --resolves kind"
claims_before="$(CLAIMS_LEDGER="$fix" "$real_cli" list | grep -c '^CLAIM-')"
CLAIMS_LEDGER="$fix" "$real_cli" correct CLAIM-002 --date 2026-12-02 --resolves duplicate --note "historical collision" > /dev/null \
  || bad "correct failed on a duplicate ID"
CLAIMS_LEDGER="$fix" "$real_cli" correct "CLAIM-003 VERIFIED addendum (2026-11-20)" --date 2026-12-02 --resolves date --note "the **Date** lives in the heading" > /dev/null \
  || bad "correct failed on a legacy heading"
out="$(CLAIMS_LEDGER="$fix" "$real_cli" check 2>&1)"; rc=$?
expect_rc 0 "$rc" "check passes once both defects are resolved by corrections"
case "$out" in
  *"2 defect(s) resolved"*) ok "both corrections are credited, not silently ignored" ;;
  *) bad "check did not credit the corrections: $out" ;;
esac
if [ "$(CLAIMS_LEDGER="$fix" "$real_cli" list | grep -c '^CLAIM-')" = "$claims_before" ]; then
  ok "a correction adds no claim to the ledger"
else
  bad "a correction changed the parsed claim list"
fi
if [ "$(grep -n '^#### CORRECTION: CLAIM-002' "$fix" | cut -d: -f1)" -lt "$(grep -n '^\*End of Claims Ledger' "$fix" | cut -d: -f1)" ]; then
  ok "corrections land above the end marker"
else
  bad "corrections landed below the end marker"
fi
if [ -z "$(CLAIMS_LEDGER="$fix" "$real_cli" show "CLAIM-003 VERIFIED addendum (2026-11-20)" | sed -n 's/^Date: //p')" ]; then
  ok "the correction's date is not absorbed into the entry above it"
else
  bad "the correction's date leaked into the previously dateless entry"
fi
printf '\n### CLAIM-004: still no date\n**Status**: CLAIMED\n' >> "$fix"
out="$(CLAIMS_LEDGER="$fix" "$real_cli" check 2>&1)"; rc=$?
expect_rc 1 "$rc" "an uncorrected defect still fails check"

echo "--- status derivation: a recorded claim is not stale ---"
sd="$TMP/derive.md"
cat > "$sd" <<'MD'
# L

### CLAIM-001: recorded with the three-hash verification form
**Status**: CLAIMED
**Date**: 2026-11-14

### CLAIM-002: recorded with the four-hash verification form
**Status**: CLAIMED
**Date**: 2026-11-14

#### VERIFICATION: CLAIM-002 on 2026-11-14
**Verified**: true

### CLAIM-003: entry closed by a legacy addendum heading
**Status**: CLAIMED
**Date**: 2026-11-14

### CLAIM-003 VERIFIED addendum (2026-11-14): legacy heading form

### VERIFICATION: CLAIM-001 on 2026-11-14
**Verified**: true

### CLAIM-004: released after being verified
**Status**: SUPERSEDED
**Date**: 2026-11-14

### VERIFICATION: CLAIM-004 on 2026-11-14
**Verified**: true

### CLAIM-006: released through the verify path
**Status**: CLAIMED
**Date**: 2026-11-14

### VERIFICATION: CLAIM-006 on 2026-11-14
**Note**: RELEASED — handed back to the queue
**Verified**: true

### CLAIM-005: recorded pending, still open
**Status**: CLAIMED
**Date**: 2026-11-14

### VERIFICATION: CLAIM-005 on 2026-11-14
**Note**: PENDING — waiting on a release-profile benchy run
**Verified**: true
MD
out="$(CLAIMS_LEDGER="$sd" "$real_cli" list)"
case "$out" in *"CLAIM-001  VERIFIED"*) ok "a ### VERIFICATION: addendum flips the entry to VERIFIED" ;; *) bad "### VERIFICATION: did not flip the entry" ;; esac
case "$out" in *"CLAIM-002  VERIFIED"*) ok "a #### VERIFICATION: addendum flips the entry to VERIFIED" ;; *) bad "#### VERIFICATION: did not flip the entry" ;; esac
case "$out" in *"CLAIM-003  VERIFIED"*) ok "a legacy 'CLAIM-xxx VERIFIED addendum' heading flips the entry" ;; *) bad "legacy addendum heading did not flip the entry" ;; esac
case "$out" in *"CLAIM-004  SUPERSEDED"*) ok "a verification never overwrites a release" ;; *) bad "verification overwrote a released entry" ;; esac
case "$out" in *"CLAIM-005  CLAIMED"*) ok "a PENDING record leaves the claim open" ;; *) bad "a PENDING record was counted as verified" ;; esac
case "$out" in *"CLAIM-006  SUPERSEDED"*) ok "a RELEASED addendum reads as SUPERSEDED, not VERIFIED" ;; *) bad "a release was reported as verified" ;; esac
out="$(CLAIMS_LEDGER="$sd" "$real_cli" stale 0 2>/dev/null)"
case "$out" in
  *CLAIM-001*|*CLAIM-002*|*CLAIM-003*|*CLAIM-004*) bad "a recorded claim is still reported stale" ;;
  *) ok "recorded claims drop out of the stale list" ;;
esac
case "$out" in *CLAIM-005*) ok "only the pending claim stays on the stale list" ;; *) bad "the pending claim vanished from the stale list" ;; esac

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

out="$(run_claim git "" record CLAIM-005 --note "pushed findings" --gate 'true')"; rc=$?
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
out="$(run_claim git "" record CLAIM-005 --note "stale findings" --pending)"; rc=$?
expect_rc 1 "$rc" "git-mode record with a failed fetch is refused"
expect_contains "$out" "unverified registry" "git-mode refusal names the unverified registry"
expect_contains "$out" "CLAIM_UPSTREAM_REF" "git-mode refusal names the required variable"
expect_file_absent "$LEDGER" "stale findings" "refused git-mode record appends no findings"
if [ "$(git -C "$REPO" rev-parse HEAD)" = "$head_before" ]; then
  ok "refused git-mode record creates no commit"
else
  bad "refused git-mode record committed anyway"
fi

echo "--- fast repo gate: record runs it, a red gate blocks, CLAIM_GATE=off bypasses ---"
git -C "$REPO" remote set-url origin "$BARE"
cat > "$REPO/tools/validate.sh" <<'GATE'
#!/bin/sh
echo gate-ran >> "$(dirname "$0")/gate.marker"
if [ -f "$(dirname "$0")/gate.exit" ]; then exit "$(cat "$(dirname "$0")/gate.exit")"; fi
exit 0
GATE
chmod +x "$REPO/tools/validate.sh"
gate_ref="$(git -C "$REPO" rev-parse HEAD)"
rm -f "$REPO/tools/gate.marker"
out="$(run_claim none "$gate_ref" record CLAIM-005 --date 2026-11-18 --note "gate green" --pending)"; rc=$?
expect_rc 4 "$rc" "record runs the fast gate and commits"
if [ -f "$REPO/tools/gate.marker" ]; then ok "the fast gate actually ran"; else bad "the fast gate did not run"; fi
echo 1 > "$REPO/tools/gate.exit"
ledger_hash="$(git hash-object "$LEDGER")"
out="$(run_claim none "$gate_ref" record CLAIM-005 --note "red gate" --pending)"; rc=$?
expect_rc 1 "$rc" "a red fast gate blocks the record"
expect_contains "$out" "fast repo gate failed" "the red gate is named"
expect_unchanged "$LEDGER" "$ledger_hash" "a red gate writes nothing"
out="$(run_claim_env CLAIM_GATE=off none "$gate_ref" record CLAIM-005 --note "bypassed gate" --pending)"; rc=$?
expect_rc 4 "$rc" "CLAIM_GATE=off bypasses a red gate"
expect_file "$LEDGER" "bypassed gate" "the bypassed record lands"
rm -f "$REPO/tools/validate.sh" "$REPO/tools/gate.exit" "$REPO/tools/gate.marker"

echo "--- YIELD: a rejected push drops only our registry commit ---"
COMP="$TMP/comp"
git clone -q -b main "$BARE" "$COMP"
git -C "$COMP" config user.email comp@example.com
git -C "$COMP" config user.name Competitor
printf '\n### CLAIM-012: competitor got there first\n**Status**: CLAIMED\n**Date**: 2026-11-15\n' >> "$COMP/docs/development/CLAIMS_LEDGER.md"
git -C "$COMP" commit -qam "competitor stakes CLAIM-012"
comp_sha="$(git -C "$COMP" rev-parse HEAD)"
# Publish the competing commit from OUR pre-push hook: it lands upstream after
# we committed but before our push is sent, so the push is rejected non-FF and
# push_loop must fetch, spot the competitor and yield.
cat > "$REPO/.git/hooks/pre-push" <<HOOK
#!/bin/sh
git -C "$COMP" push -q origin main
exit 0
HOOK
chmod +x "$REPO/.git/hooks/pre-push"
printf 'keep me, but modified\n' > "$REPO/keep.txt"
out="$(run_claim git "" stake CLAIM-012 "Competing entry" --files c)"; rc=$?
expect_rc 2 "$rc" "a rejected push with a competitor upstream yields"
expect_contains "$out" "yielding" "the yield is announced"
if [ "$(grep -c '^### CLAIM-012' "$LEDGER")" = 0 ]; then
  ok "yield drops our CLAIM-012 entry locally (the competitor's stays upstream)"
else
  bad "yield left a CLAIM-012 heading behind"
fi
if [ "$(git -C "$BARE" show main:docs/development/CLAIMS_LEDGER.md | grep -c '^### CLAIM-012')" = 1 ]; then
  ok "the competitor's entry is the one upstream"
else
  bad "the competitor's entry did not reach upstream"
fi
if [ "$(cat "$REPO/keep.txt")" = "keep me, but modified" ]; then
  ok "yield preserves unrelated uncommitted work (no reset --hard)"
else
  bad "yield discarded uncommitted work"
fi
if git -C "$REPO" diff --quiet -- docs/development/CLAIMS_LEDGER.md claims/claims.jsonl; then
  ok "yield restores the registry files"
else
  bad "yield left the registry dirty"
fi
rm -f "$REPO/.git/hooks/pre-push"
git -C "$REPO" checkout -q -- keep.txt

echo "--- push_needs_credentials recognises credential stderr ---"
sed -n '/^push_needs_credentials()/,/^}/p' "$ROOT/tools/claim.sh" > "$TMP/creds.sh"
( . "$TMP/creds.sh"
  printf 'fatal: could not read Username for https://github.com\n' > "$TMP/e1"
  printf 'remote: Invalid username or password.\n' > "$TMP/e2"
  printf 'fatal: the remote end hung up unexpectedly\n' > "$TMP/e3"
  push_needs_credentials "$TMP/e1" && echo yes > "$TMP/c1" || echo no > "$TMP/c1"
  push_needs_credentials "$TMP/e2" && echo yes > "$TMP/c2" || echo no > "$TMP/c2"
  push_needs_credentials "$TMP/e3" && echo yes > "$TMP/c3" || echo no > "$TMP/c3"
)
if [ "$(cat "$TMP/c1")" = yes ]; then ok "username prompt counts as a credential failure"; else bad "username prompt not recognised"; fi
if [ "$(cat "$TMP/c2")" = yes ]; then ok "bad password counts as a credential failure"; else bad "bad password not recognised"; fi
if [ "$(cat "$TMP/c3")" = no ]; then ok "a network error is not a credential failure"; else bad "network error misclassified"; fi

echo "--- locking: parallel records serialize ---"
git -C "$REPO" remote set-url origin "$BARE"
lock_ref="$(git -C "$REPO" rev-parse HEAD)"
( run_claim none "$lock_ref" record CLAIM-005 --note "parallel one" --pending > "$TMP/p1.log" 2>&1 ) &
p1=$!
( run_claim none "$lock_ref" record CLAIM-005 --note "parallel two" --pending > "$TMP/p2.log" 2>&1 ) &
p2=$!
wait "$p1"; wait "$p2"
expect_file "$LEDGER" "parallel one" "the first parallel record lands"
expect_file "$LEDGER" "parallel two" "the second parallel record lands"
if "$REPO/tools/claims_cli" jcheck > /dev/null 2>&1; then
  ok "the chain survives concurrent appends"
else
  bad "concurrent appends corrupted the chain"
fi

 echo "--- net timeout: hung network ops abort instead of hanging ---"
if grep -q '^claim_net()' "$ROOT/tools/claim.sh"; then
  ok "claim_net watchdog is defined"
else
  bad "claim_net watchdog is missing"
fi
if grep -q 'CLAIM_NET_TIMEOUT:-120' "$ROOT/tools/claim.sh"; then
  ok "network timeout defaults to 120s"
else
  bad "network timeout default is missing"
fi
if [ "$(grep -c 'claim_net git fetch' "$ROOT/tools/claim.sh")" -ge 3 ]; then
  ok "all three git fetch sites go through claim_net"
else
  bad "a git fetch site bypasses claim_net"
fi
if grep -q 'claim_net git push' "$ROOT/tools/claim.sh"; then
  ok "git push goes through claim_net"
else
  bad "git push bypasses claim_net"
fi
if grep -q '^export GIT_TERMINAL_PROMPT=0' "$ROOT/tools/claim.sh"; then
  ok "credential prompts are disabled script-wide"
else
  bad "GIT_TERMINAL_PROMPT is not exported script-wide"
fi
sed -n '/^claim_net()/,/^}/p' "$ROOT/tools/claim.sh" > "$TMP/net.sh"
start="$(date +%s)"
( . "$TMP/net.sh"; CLAIM_NET_TIMEOUT=2 claim_net sleep 10 ) >/dev/null 2>&1; rc=$?
elapsed=$(( $(date +%s) - start ))
expect_rc 124 "$rc" "a hung network op aborts with 124"
if [ "$elapsed" -lt 8 ]; then
  ok "the abort fires near the timeout (${elapsed}s)"
else
  bad "the abort took too long (${elapsed}s)"
fi
( . "$TMP/net.sh"; CLAIM_NET_TIMEOUT=0 claim_net true ) >/dev/null 2>&1; rc=$?
expect_rc 0 "$rc" "CLAIM_NET_TIMEOUT=0 disables the watchdog"

echo "--- net timeout: three hung pushes abort the loop ---"
mkdir -p "$TMP/fakebin"
real_git="$(command -v git)"
printf '#!/bin/sh\nif [ "$1" = push ]; then sleep 30 </dev/null >/dev/null 2>&1; fi\nexec %s "$@"\n' "$real_git" > "$TMP/fakebin/git"
chmod +x "$TMP/fakebin/git"
# CLAIM_NET_TIMEOUT also guards the recovery `git fetch` between attempts.
# push_loop counts a fetch *timeout* (124) toward the streak, so even if a
# loaded host stalls the local fetch past the watchdog the loop still aborts
# with the streak message. 2s keeps the push unambiguously hung (30s >> 2s)
# while the <20s bound below still holds.
start="$(date +%s)"
out="$( ( cd "$REPO" && env -i PATH="$TMP/fakebin:/usr/bin:/bin" HOME="$TMP/home" \
    GIT_TERMINAL_PROMPT=0 CLAIM_PUSH_MODE=git CLAIM_NET_TIMEOUT=2 \
    bash tools/claim.sh stake CLAIM-090 "Hung remote" --files z ) 2>&1 )"; rc=$?
elapsed=$(( $(date +%s) - start ))
expect_rc 1 "$rc" "three consecutive push timeouts abort"
expect_contains "$out" "timed out 3 times" "the abort names the timeout streak"
case "$out" in *"timed out 3 times"*) ;; *) printf 'DIAG hung-push (rc=%s elapsed=%ss) output:\n%s\n' "$rc" "$elapsed" "$out" ;; esac
if [ "$elapsed" -lt 20 ]; then
  ok "the abort is bounded (${elapsed}s, not MAX_ATTEMPTS hangs)"
else
  bad "the abort took too long (${elapsed}s)"
fi
git -C "$REPO" reset -q --hard HEAD~1
echo "--- net timeout: a signal-killed push counts toward the streak, not a rejection ---"
mkdir -p "$TMP/fakebin2"
printf '#!/bin/sh\nif [ "$1" = push ]; then kill -9 $$; fi\nexec %s "$@"\n' "$real_git" > "$TMP/fakebin2/git"
chmod +x "$TMP/fakebin2/git"
start="$(date +%s)"
out="$( ( cd "$REPO" && env -i PATH="$TMP/fakebin2:/usr/bin:/bin" HOME="$TMP/home" \
    GIT_TERMINAL_PROMPT=0 CLAIM_PUSH_MODE=git CLAIM_NET_TIMEOUT=2 \
    bash tools/claim.sh stake CLAIM-091 "Killed remote" --files z ) 2>&1 )"; rc=$?
elapsed=$(( $(date +%s) - start ))
expect_rc 1 "$rc" "three consecutive signal-killed pushes abort"
expect_contains "$out" "timed out 3 times" "the abort names the timeout streak even for signal deaths"
expect_contains "$out" "push attempt 2 failed (rc=137)" "attempts run and the signal-death rc is captured"
# Load-independent pin: the streak must abort before attempt 3. A wall clock
# cannot pin this class — quiet-box MAX_ATTEMPTS burns finish in seconds
# while a loaded box stretches 3 instant attempts to ~29s (observed
# 2026-12-13, /tmp/claim_1145_green2.log:178) — so the attempt count, not the
# seconds, proves the fix. The old code printed "attempt 4".."attempt 20"
# then "still failing after"; the fixed loop dies on the streak instead.
case "$out" in
  *"attempt 3"*|*"attempt 4"*|*"attempt 5"*|*"attempt 6"*|*"attempt 7"*|*"attempt 8"*|*"attempt 9"*|*"still failing after"*)
    bad "the loop burned past the 3-streak abort (rc=$rc elapsed=${elapsed}s)"
    printf 'DIAG signal-kill-streak (rc=%s elapsed=%ss) output:\n%s\n' "$rc" "$elapsed" "$out" ;;
  *) ok "the loop aborts on the 3-streak, never reaching attempt 3" ;;
esac
if [ "$elapsed" -lt 60 ]; then
  ok "the abort stays bounded (${elapsed}s)"
else
  bad "the abort took too long (${elapsed}s)"
  printf 'DIAG signal-kill-bound (rc=%s elapsed=%ss) output:\n%s\n' "$rc" "$elapsed" "$out"
fi
git -C "$REPO" reset -q --hard HEAD~1
}

shard_b() {
[ "${SHARD_BG:-0}" = 1 ] && trap - EXIT
TMP="$SHARD_TMP"
echo "--- wiring: the gate cannot be deleted silently ---"
MANIFEST="$ROOT/tools/fixtures.md5"
vid=$(awk '$1 == "benchy" && $3 == "current" { print $2; exit }' "$MANIFEST")
sup8=$(awk '$3 == "superseded" { print substr($2, 1, 8); exit }' "$MANIFEST")
supfull=$(awk '$3 == "superseded" { print $2; exit }' "$MANIFEST")
supfull2=$(awk '$3 == "superseded" { print $2 }' "$MANIFEST" | sed -n 2p)
supcube=$(awk '$1 == "cube" && $3 == "superseded" { print $2; exit }' "$MANIFEST")
if [ -n "$vid" ] && grep -q "$vid" "$ROOT/docs/README.md"; then
  ok "the docs quote the same canonical benchy md5 the manifest pins"
else
  bad "docs/README.md and tools/fixtures.md5 disagree (or the pin is gone)"
fi
mkdir -p "$TMP/benchy-md5"
printf '# fixture\n\ncompatibility fixture md5 `%s` unchanged\n' "$supfull" > "$TMP/benchy-md5/cube.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$TMP/benchy-md5" >/dev/null 2>&1; then
  bad "a stale fixture md5 quoted without the provenance note passed the doc gate"
else
  ok "the doc gate fails a bare superseded fixture md5 quote"
fi
rm -rf "$TMP/benchy-md5"

if grep -q "fixtures.md5" "$ROOT/tools/check_fixture_md5.sh" && ! grep -qE "[0-9a-f]{32}" "$ROOT/tools/check_fixture_md5.sh"; then
  ok "the doc gate reads every pin from the manifest instead of hardcoding one"
else
  bad "tools/check_fixture_md5.sh hardcodes a hash or stopped reading tools/fixtures.md5"
fi
if ! grep -qE "VIR_MD5 = '[0-9a-f]{32}'" "$ROOT/viewer/tests/runtime_nozzle_probe.js"; then
  ok "the probe reads its pin from the manifest too (pin survives the probe)"
else
  bad "the probe still hardcodes VIR_MD5 — the rendering migration would take the pin with it"
fi

mkdir -p "$TMP/benchy-md5"
printf '# plan\n\nverify `target/benchy.vir` MD5 `%s`\n' "$supfull2" > "$TMP/benchy-md5/plan.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$TMP/benchy-md5" >/dev/null 2>&1; then
  bad "a bare superseded benchy md5 quote passed the doc gate"
else
  ok "the doc gate fails a bare superseded benchy md5 quote"
fi
rm -rf "$TMP/benchy-md5"

# Authority branch: docs/README.md is exempt from the provenance note because it
# states the whole chain, but it must keep quoting the current md5.
authtree="$TMP/benchy-md5-auth"
mkdir -p "$authtree/docs"
printf '# index\n\n| `ea0a39af\xe2\x80\xa6` | old |\n' > "$authtree/docs/README.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$authtree" >/dev/null 2>&1; then
  bad "the authority passed the doc gate without quoting the current benchy md5"
else
  ok "the doc gate fails when docs/README.md drops the current benchy md5"
fi
cubev=$(awk '$1 == "cube" && $3 == "current" { print $2; exit }' "$MANIFEST")
printf '\n| `%s` | benchy current |\n| `%s` | cube current |\n' "$vid" "$cubev" >> "$authtree/docs/README.md"
# The authority also has to carry the generated tier table verbatim.
if sh "$ROOT/tools/check_fixture_md5.sh" "$authtree" >/dev/null 2>&1; then
  bad "the authority passed the doc gate without the generated tier table"
else
  ok "the doc gate fails an authority without the generated tier table"
fi
{
  echo '<!-- fixtures-table:start -->'
  sh "$ROOT/tools/fixtures.sh" table
  echo '<!-- fixtures-table:end -->'
} >> "$authtree/docs/README.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$authtree" >/dev/null 2>&1; then
  ok "the authority passes the doc gate once it quotes the pins and carries the table"
else
  bad "the doc gate rejects an authority that quotes both current md5s and the table"
fi
# A hand-edited table is exactly the drift the generated block exists to stop.
printf '\n| fixture | pin | status | tier |\n| --- | --- | --- | --- |\n| benchy | `%s` | current | fast |\n' "$vid" \
  > "$TMP/hand-table.md"
awk '/fixtures-table:start/{f=1} f{print} /fixtures-table:end/{f=0}' "$TMP/hand-table.md" >/dev/null 2>&1
python3 - "$authtree/docs/README.md" "$TMP/hand-table.md" <<'EOF'
import sys, re
path, repl = sys.argv[1], sys.argv[2]
t = open(path).read()
block = open(repl).read().strip()
t = re.sub(r"<!-- fixtures-table:start -->.*?<!-- fixtures-table:end -->",
           "<!-- fixtures-table:start -->\n" + block + "\n<!-- fixtures-table:end -->", t, flags=re.S)
open(path, "w").write(t)
EOF
if sh "$ROOT/tools/check_fixture_md5.sh" "$authtree" >/dev/null 2>&1; then
  bad "a hand-edited tier table passed the doc gate"
else
  ok "the doc gate fails a tier table that disagrees with the manifest"
fi
rm -rf "$authtree"
if [ -x "$ROOT/tools/check_fixture_md5.sh" ] && grep -q "check_fixture_md5.sh" "$ROOT/tools/validate.sh"; then
  ok "the fast gate runs the benchy md5 doc pin gate"
else
  bad "tools/check_fixture_md5.sh is missing or not wired into validate.sh"
fi

echo "--- catalog: every model serve.py can serve is pinned ---"
cattree="$TMP/catalog"
mkdir -p "$cattree/tools" "$cattree/tests/fixtures/benchmark_models"
cat > "$cattree/tools/serve.py" <<'SERVE_STUB'
BENCHMARK_MODELS_DIR = os.path.join(REPO, "tests", "fixtures", "benchmark_models")
BENCHMARK_MODELS = {
    "real": {"id": "real", "file": "overhang_torture.stl"},
}
SERVE_STUB
cp "$ROOT/tests/fixtures/benchmark_models/overhang_torture.stl" \
   "$cattree/tests/fixtures/benchmark_models/"
if sh "$ROOT/tools/check_catalog_pins.sh" "$cattree" > /dev/null 2>&1; then
  ok "the catalog gate accepts a served model whose bytes a manifest row pins"
else
  bad "the catalog gate rejected a served model that is already pinned"
fi
printf 'not the pinned model\n' > "$cattree/tests/fixtures/benchmark_models/swap.stl"
cat > "$cattree/tools/serve.py" <<'SERVE_STUB'
BENCHMARK_MODELS_DIR = os.path.join(REPO, "tests", "fixtures", "benchmark_models")
BENCHMARK_MODELS = {
    "real": {"id": "real", "file": "overhang_torture.stl"},
    "swap": {"id": "swap", "file": "swap.stl"},
}
SERVE_STUB
if sh "$ROOT/tools/check_catalog_pins.sh" "$cattree" > /dev/null 2>&1; then
  bad "a model served by serve.py with no pin passed the catalog gate"
else
  ok "the catalog gate fails a served model the manifest does not pin"
fi
catout=$(sh "$ROOT/tools/check_catalog_pins.sh" "$cattree" 2>&1 || true)
if printf '%s' "$catout" | grep -q "swap.stl" &&
   printf '%s' "$catout" | grep -qE "verified 1 of 2 served model\\(s\\) pinned, 0 missing, 1 unpinned"; then
  ok "the catalog gate names the unpinned file and counts what it verified"
else
  bad "the catalog gate did not name/count the unpinned served model: $catout"
fi
rm -rf "$cattree"
if [ -x "$ROOT/tools/check_catalog_pins.sh" ] && grep -q "check_catalog_pins.sh" "$ROOT/tools/validate.sh"; then
  ok "the gate runs the serve.py catalog check"
else
  bad "tools/check_catalog_pins.sh is missing or not wired into validate.sh"
fi

echo "--- pin: a recorded row is re-measured in place ---"
pintree="$TMP/pin-recorded"
mkdir -p "$pintree/tools" "$pintree/tests"
cp "$ROOT/tools/fixtures.sh" "$ROOT/tools/fixtures_lib.sh" "$ROOT/tools/slice_fixture.sh" "$pintree/tools/"
printf 'solid m\nendsolid\n' > "$pintree/tests/m.stl"
printf 'solid l\nendsolid\n' > "$pintree/tests/live.stl"
printf 'live aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa current tests/live.stl full -\nmodel 00000000000000000000000000000000 recorded tests/m.stl full -\n' > "$pintree/tools/fixtures.md5"
cat > "$pintree/fake-cli" <<'SH'
#!/bin/sh
# slice <stl> <out> <intent>
printf 'vir for %s\n' "$2" > "$3"
SH
chmod +x "$pintree/fake-cli"
if ( cd "$pintree" && VECTRA_CLI_BIN="$pintree/fake-cli" FIXTURES_CARGO_SHIM="$TMP/no-shim" \
     sh tools/fixtures.sh pin model ) > "$TMP/pinrec.log" 2>&1; then
  if grep -q " recorded tests/m.stl full " "$pintree/tools/fixtures.md5" &&
     ! grep -q superseded "$pintree/tools/fixtures.md5"; then
    ok "pin re-measures a recorded row in place instead of inventing a superseded placeholder"
  else
    bad "pin changed the status of a recorded row: $(cat "$pintree/tools/fixtures.md5")"
  fi
else
  bad "pin refused a recorded row: $(tail -2 "$TMP/pinrec.log")"
fi
rm -rf "$pintree"

# Behaviour of the doc gate on a throwaway tree: a bare stale quote is red, the
# provenance note clears it, archived logs are exempt.
md5tree="$TMP/benchy-md5"
mkdir -p "$md5tree"
printf '# stale\n\nGates: benchy md5 `%s\xe2\x80\xa6` unchanged.\n' "$sup8" > "$md5tree/stale.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$md5tree" >/dev/null 2>&1; then
  bad "a stale benchy md5 quoted without the provenance note passed the doc gate"
else
  ok "the doc gate fails a bare pre-CLAIM-924 benchy md5 quote"
fi
printf '\n<!-- md5-note: benchy -->\n' >> "$md5tree/stale.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$md5tree" >/dev/null 2>&1; then
  ok "an md5-note tag for the quoted fixture clears the doc gate"
else
  bad "the doc gate rejects a doc that carries the right md5-note tag"
fi
printf '# log\n\nbenchy md5 `%s\xe2\x80\xa6`\n' "$sup8" > "$md5tree/WORK_LOG.md"
rm -f "$md5tree/stale.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$md5tree" >/dev/null 2>&1; then
  ok "the doc gate exempts archived work logs"
else
  bad "the doc gate flagged an archived work log"
fi
rm -rf "$md5tree"
if [ -x "$ROOT/tools/slice_benchy.sh" ] && grep -q "slice_benchy.sh" "$ROOT/tools/validate.sh"; then
  ok "the full gate can produce its canonical benchy slice"
else
  bad "validate.sh or tools/slice_benchy.sh lost the canonical slice step"
fi
if awk '/if test_out=/{f=1} f&&/^ *else$/{e=1} f&&/^ *rc=\$\?$/{print (e?"ok":"bad"); exit}' "$ROOT/tools/validate.sh" | grep -q ok; then
  ok "validate.sh captures a viewer-test status inside the else branch"
else
  bad "validate.sh reads \$? after fi — a failing viewer test exits the gate green"
fi

grep -q "test_claim_sh.sh" "$ROOT/tools/validate.sh" \
  && ok "validate.sh runs the claim self-tests" \
  || bad "validate.sh no longer runs tools/test_claim_sh.sh"
grep -q -- "--fast" "$ROOT/tools/validate.sh" \
  && ok "validate.sh offers the --fast tier" \
  || bad "validate.sh lost its --fast tier"
grep -q "^verified_registry_ref()" "$ROOT/tools/claim.sh" \
  && ok "claim.sh still carries the stale-registry guard" \
  || bad "claim.sh lost the stale-registry guard"
grep -q "^yield_rollback()" "$ROOT/tools/claim.sh" \
  && ok "claim.sh still rolls back a YIELD without reset --hard" \
  || bad "claim.sh lost yield_rollback"
if grep -E "git reset --hard" "$ROOT/tools/claim.sh" | grep -qvE "^[[:space:]]*#"; then
  bad "claim.sh still runs git reset --hard"
else
  ok "no git reset --hard path remains in claim.sh (comments aside)"
fi
grep -q "pre-push" "$ROOT/tools/install.sh" \
  && ok "install.sh still installs the pre-push hook" \
  || bad "install.sh lost the pre-push hook install"
grep -qx "tools/rust/" "$ROOT/.gitignore" \
  && ok ".gitignore still ignores the host-local toolchain" \
  || bad ".gitignore no longer ignores tools/rust/"

echo "--- fixtures manifest: schema, CLI, fail-closed ---"
. "$ROOT/tools/fixtures_lib.sh"

if sh "$ROOT/tools/fixtures.sh" check >/dev/null 2>&1; then
  ok "tools/fixtures.md5 validates against its own schema"
else
  bad "tools/fixtures.md5 does not validate"
fi

if [ "$(sh "$ROOT/tools/fixtures.sh" current benchy)" = "$vid" ]; then
  ok "the manifest CLI reports the benchy pin the gate uses"
else
  bad "tools/fixtures.sh current benchy disagrees with the gate"
fi


# Schema rejects what it should, without touching the real manifest.
mkmanifest "benchy 1234 current tests/fixtures/3d_benchy.stl"
if FIXTURES_MANIFEST="$TMP/fixtures.md5" sh "$ROOT/tools/fixtures.sh" check >/dev/null 2>&1; then
  bad "a 4-char md5 passed the manifest schema"
else
  ok "the manifest schema rejects a malformed md5"
fi
mkmanifest "benchy aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa current tests/fixtures/3d_benchy.stl" \
           "benchy bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb current tests/fixtures/calibration_cube.stl"
if FIXTURES_MANIFEST="$TMP/fixtures.md5" sh "$ROOT/tools/fixtures.sh" check >/dev/null 2>&1; then
  bad "two current rows for one fixture passed the schema"
else
  ok "the manifest schema rejects two current rows for one fixture"
fi
mkmanifest "benchy aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa pending tests/fixtures/3d_benchy.stl"
if FIXTURES_MANIFEST="$TMP/fixtures.md5" sh "$ROOT/tools/fixtures.sh" check >/dev/null 2>&1; then
  bad "an unknown status passed the manifest schema"
else
  ok "the manifest schema rejects an unknown status"
fi

# Fail-closed: a gate with nothing to compare against must be red, not green.
gatedir="$TMP/gate-fallback"
mkdir -p "$gatedir/tools" "$gatedir/docs"
cp "$ROOT/tools/check_fixture_md5.sh" "$ROOT/tools/fixtures_lib.sh" "$gatedir/tools/"
printf '# index\n\nno pins here\n' > "$gatedir/docs/README.md"
if sh "$gatedir/tools/check_fixture_md5.sh" "$gatedir" >/dev/null 2>&1; then
  bad "the doc gate passed with no manifest at all"
else
  ok "the doc gate fails closed when tools/fixtures.md5 is missing"
fi
printf 'benchy aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa superseded -\n' > "$gatedir/tools/fixtures.md5"
if sh "$gatedir/tools/check_fixture_md5.sh" "$gatedir" >/dev/null 2>&1; then
  bad "the doc gate passed a manifest with no current row"
else
  ok "the doc gate fails closed when the manifest has no current pin"
fi

# Tag semantics: the tag must name the fixture whose hash is quoted.
tagdir="$TMP/gate-tags"
mkdir -p "$tagdir/docs"
printf '# cube\n\ncompatibility cube md5 `%s` unchanged\n\n<!-- md5-note: benchy -->\n' "$supcube" > "$tagdir/docs/x.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$tagdir" >/dev/null 2>&1; then
  bad "a benchy tag vouched for a cube md5 quote"
else
  ok "an md5-note tag for the wrong fixture does not clear the gate"
fi
printf '# cube\n\ncompatibility cube md5 `%s` unchanged\n\n<!-- md5-note: cube -->\n' "$supcube" > "$tagdir/docs/x.md"
if sh "$ROOT/tools/check_fixture_md5.sh" "$tagdir" >/dev/null 2>&1; then
  ok "an md5-note tag naming the right fixture clears the gate"
else
  bad "the gate rejected a correctly tagged quote"
fi
rm -rf "$tagdir" "$gatedir"

# The pin verifier and the slicer are wired, and the benchy entry point stays.
if [ -f "$ROOT/tools/verify_fixture_pins.sh" ] && grep -q "verify_fixture_pins.sh" "$ROOT/tools/validate.sh"; then
  ok "the full gate re-derives the pins from a slice (tools/verify_fixture_pins.sh)"
else
  bad "tools/verify_fixture_pins.sh is missing or not wired into validate.sh"
fi
if grep -q "slice_fixture.sh" "$ROOT/tools/slice_benchy.sh" && [ -f "$ROOT/tools/slice_fixture.sh" ]; then
  ok "slice_benchy.sh delegates to the per-fixture slicer"
else
  bad "tools/slice_benchy.sh no longer delegates to tools/slice_fixture.sh"
fi

}

shard_c() {
[ "${SHARD_BG:-0}" = 1 ] && trap - EXIT
TMP="$SHARD_TMP"
MANIFEST="$ROOT/tools/fixtures.md5"
vid=$(awk '$1 == "benchy" && $3 == "current" { print $2; exit }' "$MANIFEST")
cubev=$(awk '$1 == "cube" && $3 == "current" { print $2; exit }' "$MANIFEST")
# The verifier must catch a stale pin, and the pin CLI must fix one — on a copy
# of the manifest, so a real re-pin is never a side effect of running the suite.
pinmanifest="$TMP/pin-manifest.md5"
cp "$ROOT/tools/fixtures.md5" "$pinmanifest"
sed "s/^cube [0-9a-f]\{32\} current/cube aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa current/" "$pinmanifest" > "$pinmanifest.new" && mv "$pinmanifest.new" "$pinmanifest"
if FIXTURES_MANIFEST="$pinmanifest" sh "$ROOT/tools/verify_fixture_pins.sh" cube >/dev/null 2>&1; then
  bad "the pin verifier accepted a cube md5 no slice emits"
else
  ok "the pin verifier fails a pin the slicer no longer emits"
fi
if FIXTURES_MANIFEST="$pinmanifest" sh "$ROOT/tools/fixtures.sh" pin cube >/dev/null 2>&1 &&
   grep -q "^cube $cubev current" "$pinmanifest" &&
   grep -q "^cube aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa superseded" "$pinmanifest"; then
  ok "tools/fixtures.sh pin re-pins from a slice and demotes the old row"
else
  bad "tools/fixtures.sh pin did not rewrite the manifest correctly"
fi
rm -f "$pinmanifest"

# End-to-end: a real manifest copy, a real slice, a real rewrite. The row being
# replaced holds a real hash (the benchy pin, wrong for cube), so this exercises
# the demote path with nothing faked, and the result must still schema-validate.
e2e="$TMP/pin-e2e.md5"
cp "$ROOT/tools/fixtures.md5" "$e2e"
sed "s/^cube [0-9a-f]\{32\} current/cube $vid current/" "$e2e" > "$e2e.new" && mv "$e2e.new" "$e2e"
if FIXTURES_MANIFEST="$e2e" sh "$ROOT/tools/fixtures.sh" pin cube >/dev/null 2>&1; then
  e2e_pinned=yes
else
  e2e_pinned=no
fi
if [ "$e2e_pinned" = yes ] && FIXTURES_MANIFEST="$e2e" sh "$ROOT/tools/fixtures.sh" check >/dev/null 2>&1 &&
   grep -q "^cube $cubev current" "$e2e" && grep -q "^cube $vid superseded" "$e2e"; then
  ok "pin end-to-end: real slice, real rewrite, manifest still validates"
else
  bad "pin end-to-end (pinned=$e2e_pinned) did not leave a valid manifest with the new current row"
fi
rm -f "$e2e"

# Refusal: a fixture with no row at all cannot be pinned, and the real manifest
# must be byte-identical afterwards. A recorded row is pinned in place instead
# (CLAIM-981), so the refusal case has to be a name the manifest never mentions.
before=$(md5sum "$ROOT/tools/fixtures.md5" | cut -d' ' -f1)
if sh "$ROOT/tools/fixtures.sh" pin no-such-fixture >/dev/null 2>&1; then
  bad "pin accepted a fixture that is not in the manifest at all"
else
  ok "pin refuses a fixture with no current row"
fi
after=$(md5sum "$ROOT/tools/fixtures.md5" | cut -d' ' -f1)
if [ "$before" = "$after" ]; then
  ok "a refused pin leaves the real manifest untouched"
else
  bad "a refused pin modified tools/fixtures.md5"
fi

# Fault injection: reproduce the exact bug CLAIM-970 shipped — a malformed md5
# reaching the rewrite. The command must refuse and restore the manifest.
fakebin="$TMP/fakebin"
mkdir -p "$fakebin"
printf '#!/bin/sh\necho "Slicing  $2"\n' > "$fakebin/md5sum"
chmod +x "$fakebin/md5sum"
rollback="$TMP/pin-rollback.md5"
cp "$ROOT/tools/fixtures.md5" "$rollback"
rb_before=$(md5sum "$rollback" | cut -d' ' -f1)
if PATH="$fakebin:$PATH" FIXTURES_MANIFEST="$rollback" sh "$ROOT/tools/fixtures.sh" pin cube >/dev/null 2>&1; then
  bad "pin accepted a malformed md5 from the slicer"
else
  ok "pin refuses a malformed md5 instead of writing it"
fi
rb_after=$(md5sum "$rollback" | cut -d' ' -f1)
if [ "$rb_before" = "$rb_after" ]; then
  ok "a refused rewrite restores the manifest byte-for-byte"
else
  bad "a refused rewrite left a corrupted manifest behind"
fi
rm -rf "$fakebin" "$rollback"

skipout=$(cd "$ROOT" && VECTRA_CLI_BIN="$TMP/no-such-vectra-cli" sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
skiprc=$?
if [ "$skiprc" -eq 3 ] && printf '%s' "$skipout" | grep -q "nothing was verified" &&
   printf '%s' "$skipout" | grep -qi "never builds"; then
  ok "a pin run with no release CLI is red, not a silent green (nothing verified)"
else
  bad "a pin run with no release CLI did not fail closed (rc=$skiprc)"
fi
allowout=$(cd "$ROOT" && FIXTURES_ALLOW_PIN_SKIP=1 VECTRA_CLI_BIN="$TMP/no-such-vectra-cli" \
  sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
allowrc=$?
if [ "$allowrc" -eq 0 ] && printf '%s' "$allowout" | grep -q "NOT a pass"; then
  ok "FIXTURES_ALLOW_PIN_SKIP=1 turns the skip into an explicitly flagged non-pass"
else
  bad "the documented skip override did not work (rc=$allowrc)"
fi
# A binary older than the slicer sources must never verify pins: the fast tier
# would be measuring code that is not in the tree.
if [ -x "$ROOT/target/release/vectra-cli" ]; then
  stalecli="$TMP/stale-vectra-cli"
  cp "$ROOT/target/release/vectra-cli" "$stalecli"
  touch -t 200001010000 "$stalecli"
  staleout=$(cd "$ROOT" && FIXTURES_ALLOW_PIN_SKIP=1 VECTRA_CLI_BIN="$stalecli" \
    sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
  stalerc=$?
  if [ "$stalerc" -eq 0 ] && printf '%s' "$staleout" | grep -q "older than" &&
     printf '%s' "$staleout" | grep -qi "false alarm"; then
    ok "a binary older than the sources is refused, and the skip says it may be a false alarm"
  else
    bad "the fast tier did not explain why a stale binary may be a false alarm (rc=$stalerc)"
  fi
  strictout=$(cd "$ROOT" && VECTRA_CLI_BIN="$stalecli" sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
  strictrc=$?
  if [ "$strictrc" -eq 3 ]; then
    ok "a stale binary without the opt-in fails the tier instead of skipping quietly"
  else
    bad "a stale binary still produced a green tier (rc=$strictrc)"
  fi
  rm -f "$stalecli"
  # A checkout or archive restore stamps every source with "now". The content
  # fingerprint must win over those mtimes, or the fast pin pass silently turns
  # into a SKIP for a binary that is perfectly up to date.
  cfcli="$TMP/cf-vectra-cli"
  cp "$ROOT/target/release/vectra-cli" "$cfcli"
  touch -t 200001010000 "$cfcli"
  (cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_stamp_cli "$cfcli")
  cfout=$(cd "$ROOT" && FIXTURES_FAST_BUDGET_MS=60000 VECTRA_CLI_BIN="$cfcli" sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
  cfrc=$?
  if [ "$cfrc" -eq 0 ] && printf '%s' "$cfout" | grep -q "ok   cube" &&
     ! printf '%s' "$cfout" | grep -q "SKIP"; then
    ok "a matching source fingerprint outvotes stale mtimes after a checkout"
  else
    bad "a matching fingerprint still skipped the pins (rc=$cfrc): $(printf '%s' "$cfout" | head -1)"
  fi
  stampver=$(cd "$ROOT" && . tools/fixtures_lib.sh && echo "$FIXTURES_STAMP_VERSION")
  printf '%s:deadbeefdeadbeefdeadbeefdeadbeef\n' "$stampver" > "$(cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_cli_stamp "$cfcli")"
  mmout=$(cd "$ROOT" && FIXTURES_ALLOW_PIN_SKIP=1 VECTRA_CLI_BIN="$cfcli" \
    sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
  mmrc=$?
  if [ "$mmrc" -eq 0 ] && printf '%s' "$mmout" | grep -qi "fingerprint mismatch"; then
    ok "a mismatched fingerprint is reported as genuinely stale"
  else
    bad "a mismatched source fingerprint was not reported (rc=$mmrc)"
  fi
  mmstrict=$(cd "$ROOT" && VECTRA_CLI_BIN="$cfcli" sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
  if [ "$?" -eq 3 ]; then
    ok "a fingerprint mismatch fails the tier rather than skipping quietly"
  else
    bad "a fingerprint mismatch still produced a green tier"
  fi
  rm -f "$cfcli" "$(cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_cli_stamp "$cfcli")"
  # A stale binary with no cargo must refuse rather than measure stale code —
  # reachable only when the repo shim is out of reach as well.
  mkdir -p "$TMP/empty-path" "$TMP/no-shim"
  nccli="$TMP/nocargo-vectra-cli"
  cp "$ROOT/target/release/vectra-cli" "$nccli"
  touch -t 200001010000 "$nccli"
  ncout=$(cd "$ROOT" && PATH="$TMP/empty-path:/usr/bin:/bin" FIXTURES_CARGO_SHIM="$TMP/no-shim" \
    VECTRA_CLI_BIN="$nccli" sh tools/slice_fixture.sh cube "$TMP/nocargo.vir" 2>&1)
  ncrc=$?
  if [ "$ncrc" -eq 3 ] && printf '%s' "$ncout" | grep -q "refusing to measure stale code"; then
    ok "a stale binary with no cargo refuses to slice (exit 3)"
  else
    bad "a stale binary with no cargo did not refuse (rc=$ncrc): $(printf '%s' "$ncout" | tail -1)"
  fi
  printf '%s:deadbeefdeadbeefdeadbeefdeadbeef\n' "$stampver" > "$(cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_cli_stamp "$nccli")"
  ncout2=$(cd "$ROOT" && PATH="$TMP/empty-path:/usr/bin:/bin" FIXTURES_CARGO_SHIM="$TMP/no-shim" \
    VECTRA_CLI_BIN="$nccli" sh tools/slice_fixture.sh cube "$TMP/nocargo2.vir" 2>&1)
  ncrc2=$?
  if [ "$ncrc2" -eq 3 ] && printf '%s' "$ncout2" | grep -q "different sources than this tree"; then
    ok "a fingerprint-mismatched binary with no cargo refuses to slice (exit 3)"
  else
    bad "a fingerprint-mismatched binary with no cargo did not refuse (rc=$ncrc2)"
  fi
  rm -f "$nccli" "$(cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_cli_stamp "$nccli")" "$TMP/nocargo.vir" "$TMP/nocargo2.vir"
  # ---- a green gate says how much it verified ----
  if [ -x "$ROOT/target/release/vectra-cli" ] && [ -z "${VECTRA_CLI_BIN:-}" ]; then
    sumfast=$(cd "$ROOT" && FIXTURES_FAST_BUDGET_MS=60000 sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1 | tail -1)
    if printf '%s' "$sumfast" | grep -qE "verified 1 of 1 row\(s\), 0 skipped, [0-9]+ ms \(tier fast\)"; then
      ok "the pin verifier summarises rows verified, skipped and elapsed ms"
    else
      bad "the pin verifier summary lost its counts: $sumfast"
    fi
    sumskip=$(cd "$ROOT" && VECTRA_CLI_BIN="$TMP/absent-cli" sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1 | grep "fixture-pins")
    if printf '%s' "$sumskip" | grep -qE "checked 0 of 1 row\(s\), 1 skipped"; then
      ok "the pin verifier summary shows a skip as 0 checked rather than implying work"
    else
      bad "the pin verifier skip summary is wrong: $sumskip"
    fi
  fi
  sumdoc=$(cd "$ROOT" && sh tools/check_fixture_md5.sh 2>&1 | tail -1)
  if printf '%s' "$sumdoc" | grep -qE "verified [0-9]+ of [0-9]+ row\(s\) \([0-9]+ current quoted, [0-9]+ superseded guarded\), [0-9]+ recorded not gated, [0-9]+ ms, [0-9]+ file\(s\) scanned"; then
    ok "the doc gate summarises rows verified, recorded rows, files scanned and elapsed ms"
  else
    bad "the doc gate summary is missing or malformed: $sumdoc"
  fi
  # ---- stl identity pins ----
  if [ -x "$ROOT/target/release/vectra-cli" ]; then
    badstl="$TMP/stl-mismatch.md5"
    awk -v OFS=' ' '$1 == "cube" && $3 == "current" { $6 = "00000000000000000000000000000000" } { print }' \
      "$ROOT/tools/fixtures.md5" > "$badstl"
    stlout=$(cd "$ROOT" && FIXTURES_MANIFEST="$badstl" sh tools/verify_fixture_pins.sh --tier fast --release-only cube 2>&1)
    stlrc=$?
    if [ "$stlrc" -eq 1 ] && printf '%s' "$stlout" | grep -q "the fixture file changed"; then
      ok "a swapped fixture file is reported as the fixture changing, not the slicer"
    else
      bad "a wrong stl md5 did not fail the pin (rc=$stlrc)"
    fi
    rm -f "$badstl"
  fi
  mkmanifest "cube aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa current - fast"
  if FIXTURES_MANIFEST="$TMP/fixtures.md5" sh "$ROOT/tools/fixtures.sh" check 2>&1 | grep -q "current row without an stl"; then
    ok "a current pin without an stl is a schema error (no tier could verify it)"
  else
    bad "a current pin without an stl passed the schema"
  fi
  # ---- pin keeps the row's tier and refreshes the stl identity ----
  if [ -x "$ROOT/target/release/vectra-cli" ]; then
    tmpman="$TMP/pin-tier.md5"
    awk -v OFS=' ' '$1 == "cube" && $3 == "current" { $2 = "00000000000000000000000000000000" } { print }' \
      "$ROOT/tools/fixtures.md5" > "$tmpman"
    sh "$ROOT/tools/fixtures.sh" pin cube >/dev/null 2>&1
    FIXTURES_MANIFEST="$tmpman" sh "$ROOT/tools/fixtures.sh" pin cube >/dev/null 2>&1
    row=$(awk '$1 == "cube" && $3 == "current" { print $5, $6 }' "$tmpman")
    if [ "$row" = "fast bdf88f21e0d671833ff70d805a50e88e" ]; then
      ok "pin keeps the fixture's tier and refreshes its stl md5"
    else
      bad "pin lost the tier or stl identity (row: $row)"
    fi
    rm -f "$tmpman"
  fi
  # ---- one intent for pins and the served app ----
  libintent=$(cd "$ROOT" && . tools/fixtures_lib.sh && printf '%s' "$FIXTURES_SLICE_INTENT")
  serveintent=$(sed -n 's/^INTENT = "\(.*\)"$/\1/p' "$ROOT/tools/serve.py" | head -1)
  if [ -n "$libintent" ] && [ "$libintent" = "$serveintent" ] &&
     grep -q 'INTENT="$FIXTURES_SLICE_INTENT"' "$ROOT/tools/slice_fixture.sh"; then
    ok "the slice intent has one source and tools/serve.py agrees with it"
  else
    bad "the slice intent drifted between slice_fixture.sh and serve.py"
  fi
  # ---- fast tier cost budget ----
  if [ -x "$ROOT/target/release/vectra-cli" ]; then
    budgetout=$(cd "$ROOT" && FIXTURES_FAST_BUDGET_MS=1 sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1)
    budgetrc=$?
    if [ "$budgetrc" -eq 1 ] && printf '%s' "$budgetout" | grep -q "budget"; then
      ok "the fast tier fails when it exceeds its cost budget"
    else
      bad "the fast tier ignored its cost budget (rc=$budgetrc)"
    fi
  fi
  # ---- generated tier table ----
  gentable=$(sh "$ROOT/tools/fixtures.sh" table)
  havetable=$(awk '/fixtures-table:start/{f=1;next}/fixtures-table:end/{f=0}f' "$ROOT/docs/README.md")
  if [ -n "$havetable" ] && [ "$havetable" = "$gentable" ]; then
    ok "docs/README.md carries the generated tier table verbatim"
  else
    bad "the tier table in docs/README.md is stale or missing"
  fi
  # ---- doc gate rejects an unknown 32-hex pin ----
  typotree="$TMP/typotree"
  mkdir -p "$typotree/docs"
  cp "$ROOT/docs/README.md" "$typotree/docs/README.md"
  realpin=$(cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_current cube)
  printf 'The cube pin %s is quoted here, and so is the typo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab\n' "$realpin" \
    > "$typotree/docs/typo.md"
  ( cd "$typotree" && git init -q . && git add -A >/dev/null 2>&1 )
  if sh "$ROOT/tools/check_fixture_md5.sh" "$typotree" >/dev/null 2>&1; then
    bad "the doc gate accepted a 32-hex token that matches no manifest row"
  else
    ok "the doc gate rejects a 32-hex token that matches no manifest row (typo)"
  fi
  rm -rf "$typotree"
  # ---- the renamed doc gate is the one wired into the gate ----
  if [ -x "$ROOT/tools/check_fixture_md5.sh" ] && grep -q "check_fixture_md5.sh" "$ROOT/tools/validate.sh" &&
     [ ! -e "$ROOT/tools/check_benchy_md5.sh" ]; then
    ok "the doc gate is named for what it guards and is wired into validate.sh"
  else
    bad "the doc gate rename is incomplete"
  fi
  if [ -x "$ROOT/tools/fixtures.sh" ]; then
    ok "tools/fixtures.sh is executable"
  else
    bad "tools/fixtures.sh is not executable"
  fi
  # A stamp declares "built from this tree", so it must refuse a binary the
  # sources have moved past — otherwise the stamp launders an old slicer back in.
  oldcli="$TMP/stamped-old-cli"
  cp "$ROOT/target/release/vectra-cli" "$oldcli"
  touch -t 200001010000 "$oldcli"
  if ! VECTRA_CLI_BIN="$oldcli" sh "$ROOT/tools/fixtures.sh" stamp >/dev/null 2>&1; then
    ok "fixtures.sh stamp refuses a binary older than the sources"
  else
    bad "fixtures.sh stamp vouched for an out-of-date binary"
  fi
  if VECTRA_CLI_BIN="$oldcli" sh "$ROOT/tools/fixtures.sh" stamp --force >/dev/null 2>&1 &&
     [ -f "$oldcli.sources.md5" ]; then
    ok "fixtures.sh stamp --force declares a binary the tree has moved past"
  else
    bad "fixtures.sh stamp --force did not record the fingerprint"
  fi
  rm -f "$oldcli" "$oldcli.sources.md5"
  if grep -q "\.cargo/config\.toml" "$ROOT/tools/fixtures_lib.sh" && grep -q "rust-toolchain" "$ROOT/tools/fixtures_lib.sh"; then
    ok "the source fingerprint covers cargo config and toolchain files"
  else
    bad "the source fingerprint ignores cargo config or toolchain files"
  fi
  # fixtures.sh stamp records the tree's real fingerprint.
  if [ -x "$ROOT/target/release/vectra-cli" ] && sh "$ROOT/tools/fixtures.sh" stamp >/dev/null 2>&1 &&
     [ "$(cd "$ROOT" && . tools/fixtures_lib.sh && fixtures_source_digest)" = "$(cut -d: -f2 "$ROOT/target/release/vectra-cli.sources.md5" 2>/dev/null)" ]; then
    ok "fixtures.sh stamp writes the tree's source fingerprint beside the binary"
  else
    bad "fixtures.sh stamp did not record a usable fingerprint"
  fi
  # The pin gate must slice, never consume a cached .vir: a header that promises a
# reuse shortcut is the kind of drift that hides a real re-slice later.
if grep -q "reuses target/benchy.vir" "$ROOT/tools/verify_fixture_pins.sh"; then
  bad "the pin verifier header still claims a cached .vir reuse"
elif grep -q "Every row is re-sliced from its stl" "$ROOT/tools/verify_fixture_pins.sh"; then
  ok "the pin verifier header states that every row is re-sliced"
else
  bad "the pin verifier header no longer describes what the code does"
fi
if grep -q 'sh tools/slice_fixture.sh "$fixture" "$out"' "$ROOT/tools/verify_fixture_pins.sh"; then
  ok "the pin verifier slices every row through tools/slice_fixture.sh"
else
  bad "the pin verifier no longer slices each row"
fi
if grep -q "fixtures_newer_source" "$ROOT/tools/slice_fixture.sh" && grep -q "fixtures_newer_source" "$ROOT/tools/verify_fixture_pins.sh"; then
    ok "both the slicer and the verifier refuse to trust a binary older than its sources"
  else
    bad "one of the fixture tools lost its staleness check"
  fi
else
  ok "stale-binary skip not exercised (no release binary on this host)"
fi
}

shard_d() {
[ "${SHARD_BG:-0}" = 1 ] && trap - EXIT
TMP="$SHARD_TMP"
# Tier split (CLAIM-1148): cube alone is cheap enough for the fast gate
# (~2s on a USB-backed target dir); overhang is a recorded reference-only
# row so it moved to full, where it is still re-derived every full gate.
# benchy and dragon stay full-only, and an unknown tier is a schema error.
if [ -x "$ROOT/target/release/vectra-cli" ] || command -v cargo >/dev/null 2>&1 || [ -x "$ROOT/tools/rust/cargo/bin/cargo" ]; then
  fastout=$(sh "$ROOT/tools/verify_fixture_pins.sh" --tier fast 2>&1)
  if printf '%s' "$fastout" | grep -q "cube" &&
     ! printf '%s' "$fastout" | grep -q "overhang" &&
     ! printf '%s' "$fastout" | grep -q "benchy" &&
     ! printf '%s' "$fastout" | grep -q "dragon"; then
    ok "the fast tier verifies cube only (overhang moved to full by CLAIM-1148)"
  else
    bad "the fast tier did not restrict itself to the fast fixtures"
  fi
  fullout=$(sh "$ROOT/tools/verify_fixture_pins.sh" --tier full 2>&1)
  # Exact row names, not substrings: the full tier now holds calibration_cube,
  # so a bare "cube" grep would read the catalog model as the fast one.
  if printf '%s' "$fullout" | grep -qE "^  ok +benchy " &&
     printf '%s' "$fullout" | grep -qE "^  ok +overhang " &&
     ! printf '%s' "$fullout" | grep -qE "^  ok +cube "; then
    ok "the full tier keeps benchy and overhang and excludes the fast cube"
  else
    bad "the full tier did not restrict itself to the full fixtures"
  fi
else
  ok "fast/full tier split not exercised (no slicer on this host)"
fi
}

shard_e() {
[ "${SHARD_BG:-0}" = 1 ] && trap - EXIT
TMP="$SHARD_TMP"
if sh "$ROOT/tools/fixtures.sh" audit >/dev/null 2>&1; then
  audit_rc=0
else
  audit_rc=1
fi
if [ "$audit_rc" -eq 0 ]; then
  ok "tools/fixtures.sh audit runs (age + mention counts per row)"
else
  bad "tools/fixtures.sh audit failed"
fi
if [ -x "$ROOT/target/release/vectra-cli" ]; then
  if grep -q "fixtures_scan_files" "$ROOT/tools/fixtures.sh" &&
     grep -q "fixtures_scan_files" "$ROOT/tools/check_fixture_md5.sh" &&
     [ "$audit_rc" -eq 0 ]; then
    ok "the audit and the doc gate scan the same file list"
  else
    bad "the audit and the doc gate disagree about which files to scan"
  fi
fi
}

# ---- shard driver (fail-closed) ----
CLAIM_SH_JOBS="${CLAIM_SH_JOBS:-auto}"
case "$CLAIM_SH_JOBS" in
  ""|auto|parallel) _jobs=parallel ;;
  1|serial) _jobs=serial ;;
  *) echo "test_claim_sh.sh: unknown CLAIM_SH_JOBS='$CLAIM_SH_JOBS' (want auto|parallel|1|serial)" >&2; exit 1 ;;
esac
mkdir -p "$TMP/shard_b" "$TMP/shard_c" "$TMP/shard_d" "$TMP/shard_e"
if [ "$_jobs" = parallel ]; then
  SHARD_BG=1 shard_a > "$TMP/shard_a.log" 2>&1 & pa=$!
  SHARD_TMP="$TMP/shard_b" SHARD_BG=1 shard_b > "$TMP/shard_b.log" 2>&1 & pb=$!
  SHARD_TMP="$TMP/shard_c" SHARD_BG=1 shard_c > "$TMP/shard_c.log" 2>&1 & pc=$!
  SHARD_TMP="$TMP/shard_d" SHARD_BG=1 shard_d > "$TMP/shard_d.log" 2>&1 & pd=$!
  SHARD_TMP="$TMP/shard_e" SHARD_BG=1 shard_e > "$TMP/shard_e.log" 2>&1 & pe=$!
  shard_rc=0
  for _p in "$pa" "$pb" "$pc" "$pd" "$pe"; do wait "$_p" || shard_rc=1; done
  if [ "$shard_rc" -ne 0 ]; then
    echo "FAIL a shard exited nonzero (see $TMP/shard_*.log)" >&2
  fi
else
  shard_rc=0
  ( SHARD_BG=0 shard_a > "$TMP/shard_a.log" 2>&1 ) || shard_rc=1
  ( SHARD_TMP="$TMP/shard_b" SHARD_BG=0 shard_b > "$TMP/shard_b.log" 2>&1 ) || shard_rc=1
  ( SHARD_TMP="$TMP/shard_c" SHARD_BG=0 shard_c > "$TMP/shard_c.log" 2>&1 ) || shard_rc=1
  ( SHARD_TMP="$TMP/shard_d" SHARD_BG=0 shard_d > "$TMP/shard_d.log" 2>&1 ) || shard_rc=1
  ( SHARD_TMP="$TMP/shard_e" SHARD_BG=0 shard_e > "$TMP/shard_e.log" 2>&1 ) || shard_rc=1
fi
for _s in a b c d e; do
  if [ -f "$TMP/shard_$_s.log" ]; then cat "$TMP/shard_$_s.log"; else printf 'FAIL shard %s produced no log\n' "$_s"; shard_rc=1; fi
done
if [ "$shard_rc" -ne 0 ]; then FAIL=$((FAIL + 1)); printf 'FAIL shard driver caught a shard crash\n'; fi

if grep -q -- "--tier fast --release-only" "$ROOT/tools/validate.sh"; then
  ok "validate.sh runs the fast pin pass in release-only mode"
else
  bad "validate.sh does not pass --release-only to the fast pin pass"
fi
if sh "$ROOT/tools/verify_fixture_pins.sh" --tier bogus >/dev/null 2>&1; then
  bad "the verifier accepted an unknown tier"
else
  ok "the verifier refuses an unknown tier"
fi
mkmanifest "benchy aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa current tests/fixtures/3d_benchy.stl soon"
if FIXTURES_MANIFEST="$TMP/fixtures.md5" sh "$ROOT/tools/fixtures.sh" check >/dev/null 2>&1; then
  bad "an unknown tier passed the manifest schema"
else
  ok "the manifest schema rejects an unknown tier"
fi
mkmanifest "cube aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa current tests/fixtures/calibration_cube.stl"
if [ "$(FIXTURES_MANIFEST="$TMP/fixtures.md5" sh -c '. "$1/tools/fixtures_lib.sh"; fixtures_rows' _ "$ROOT" | awk '{ print $5 }')" = full ]; then
  ok "a row without a tier column defaults to full"
else
  bad "a row without a tier column did not default to full"
fi
if grep -q -- "--tier fast" "$ROOT/tools/validate.sh" && grep -q -- "--tier all" "$ROOT/tools/validate.sh"; then
  ok "validate.sh runs the fast tier cheap and the full tier complete"
else
  bad "validate.sh lost one of the pin-verifier tiers"
fi

echo "--- docs: the automation contract stays in sync ---"
for tok in $(grep -oE 'CLAIM_[A-Z_]+' "$ROOT/tools/claim.sh" | sort -u); do
  if grep -qF -- "$tok" "$ROOT/docs/CLAIM_PROTOCOL.md"; then
    ok "docs mention $tok"
  else
    bad "docs omit $tok (claim.sh reads it)"
  fi
done
for code in $(bash "$ROOT/tools/claim.sh" help | grep -oE 'exit [0-9]' | sort -u); do
  if grep -qF -- "$code" "$ROOT/docs/CLAIM_PROTOCOL.md"; then
    ok "docs list $code"
  else
    bad "docs omit $code (claim.sh emits it)"
  fi
done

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

PASS_LOG="$(grep -h "^ok   " "$TMP"/shard_*.log | wc -l | tr -d " ")"
FAIL_LOG="$(grep -h "^FAIL " "$TMP"/shard_*.log | wc -l | tr -d " ")"
PASS=$((PASS + PASS_LOG))
FAIL=$((FAIL + FAIL_LOG))
printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
