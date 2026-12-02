#!/bin/sh
# Canonical benchy slice. Kept as a stable entry point (docs, validate.sh and
# serve.py mention it) but the work is the general per-fixture slicer, and the
# pin it must reproduce lives in tools/fixtures.md5 — never here.
#
# usage: sh tools/slice_benchy.sh [out]      (out defaults to target/benchy.vir)
exec sh "$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)/slice_fixture.sh" benchy "${1:-target/benchy.vir}"
