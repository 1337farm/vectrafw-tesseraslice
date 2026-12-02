#!/bin/sh
# Canonical benchy slice. Every viewer golden and the headless smoke expect the
# .vir this produces (viewer/tests/runtime_nozzle_probe.js pins its md5), so
# slices made another way are rejected rather than silently compared against a
# golden that belongs to different geometry.
#
#   sh tools/slice_benchy.sh            # -> target/benchy.vir
#
# Uses target/release/vectra-cli when it exists, else `cargo run` (debug output
# is byte-identical, the pin lives in tools/fixtures.md5). Intent + argv match tools/serve.py
# so the viewer's own Slice button and this script agree.
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
INTENT="supportless, fast prototype, structural"
mkdir -p target
if [ -x target/release/vectra-cli ]; then
  target/release/vectra-cli slice tests/fixtures/3d_benchy.stl target/benchy.vir "$INTENT"
else
  cargo run -q -p vectra-cli -- slice tests/fixtures/3d_benchy.stl target/benchy.vir "$INTENT"
fi
echo "canonical slice: $(md5sum target/benchy.vir)"
