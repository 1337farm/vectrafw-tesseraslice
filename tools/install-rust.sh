#!/bin/sh
# tools/install-rust.sh — repo-local, pinned Rust toolchain for the push gate.
#
# tools/validate.sh builds two std-only audit tools with rustc
# (tools/print_guardian.rs, tools/differential_oracle.rs). On a machine without
# a system Rust this step provides one under tools/rust/ (git-ignored), without
# touching PATH globally or the user's ~/.cargo.
#
# Pinned to 1.100.0: the release the full gate (py_compile + viewer tests + HIL
# refs + both audits + headless smoke) was verified green against on 2026-11-14.
# Override with RUST_TOOLCHAIN=<version> if the workspace moves to a newer MSRV.
#
# Source: the Rust project does NOT publish rustup-init or toolchain binaries on
# GitHub -- rust-lang/rustup and rust-lang/rust releases contain source archives
# only (verified: github.com/rust-lang/rustup/releases/download/1.28.2/rustup-init
# is 404). Binaries live on static.rust-lang.org. To source them from a
# GitHub-hosted mirror instead, set:
#   RUSTUP_INIT_URL      full URL of a rustup-init binary (e.g. a GitHub release asset)
#   RUSTUP_INIT_SHA256   expected sha256 of that file (strongly recommended)
#   RUSTUP_DIST_SERVER   toolchain mirror root passed through to rustup, if the
#                        mirror also serves the toolchain tarballs
#
# Idempotent: skips when the pinned rustc is already installed.
set -eu

REPO="$(cd "$(dirname "$0")/.." && pwd)"
RUST_ROOT="${RUST_INSTALL_ROOT:-$REPO/tools/rust}"
TOOLCHAIN="${RUST_TOOLCHAIN:-1.100.0}"

export RUSTUP_HOME="$RUST_ROOT/rustup"
export CARGO_HOME="$RUST_ROOT/cargo"
BIN="$CARGO_HOME/bin"

log() { echo "[rust] $*"; }

if [ -x "$BIN/rustc" ] && "$BIN/rustc" --version 2>/dev/null | grep -q "^rustc $TOOLCHAIN "; then
  log "already installed: $("$BIN/rustc" --version)"
  exit 0
fi

command -v curl >/dev/null 2>&1 || { log "ERROR: curl is required to fetch rustup"; exit 1; }

ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|aarch64) ;;
  *) log "ERROR: unsupported architecture '$ARCH' (need x86_64 or aarch64)"; exit 1 ;;
esac

mkdir -p "$RUST_ROOT"
RUSTUP_INIT_URL="${RUSTUP_INIT_URL:-https://static.rust-lang.org/rustup/dist/${ARCH}-unknown-linux-gnu/rustup-init}"
log "installing Rust $TOOLCHAIN into $RUST_ROOT (app-local, minimal profile)"
log "rustup-init source: $RUSTUP_INIT_URL"
curl -sSfL -m 300 -o "$RUST_ROOT/rustup-init" "$RUSTUP_INIT_URL"
if [ -n "${RUSTUP_INIT_SHA256:-}" ]; then
  ACTUAL_SHA="$(sha256sum "$RUST_ROOT/rustup-init" | awk '{print $1}')"
  if [ "$ACTUAL_SHA" != "$RUSTUP_INIT_SHA256" ]; then
    rm -f "$RUST_ROOT/rustup-init"
    log "ERROR: rustup-init sha256 mismatch (expected $RUSTUP_INIT_SHA256, got $ACTUAL_SHA)"
    exit 1
  fi
  log "rustup-init sha256 verified"
fi
chmod +x "$RUST_ROOT/rustup-init"
# Pass mirror settings through to rustup if the caller supplied them.
if [ -n "${RUSTUP_DIST_SERVER:-}" ]; then export RUSTUP_DIST_SERVER; fi
if [ -n "${RUSTUP_UPDATE_ROOT:-}" ]; then export RUSTUP_UPDATE_ROOT; fi
"$RUST_ROOT/rustup-init" -y -q --profile minimal --default-toolchain "$TOOLCHAIN" --no-modify-path
rm -f "$RUST_ROOT/rustup-init"

"$BIN/rustc" --version
log "done — tools/validate.sh picks this up automatically"
