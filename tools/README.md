# tools/ — app-local tooling (installed, never committed)

All external assets live under `tools/` and are git-ignored (see the marked
block at the end of `.gitignore`). Only manifests, lockfiles, run scripts,
docs, and small text fixtures are committed.

## UI gate (Playwright, app-local)

Playwright and its chromium browser are installed app-locally in
`tools/playwright/` — never `/tmp`, never system-wide:

```bash
# from repo root
npm --prefix tools/playwright install
PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
  npx --prefix tools/playwright playwright install chromium
NODE_PATH=$PWD/tools/playwright/node_modules node viewer/tests/ui_automation.js
```

`tools/run_ui_gate.sh` wraps these env vars (`NODE_PATH`,
`PLAYWRIGHT_BROWSERS_PATH`, `npm_config_cache=tools/npm-cache`) so the gate is
reproducible:

```bash
tools/run_ui_gate.sh
```

System deps for the chromium build (Debian/Ubuntu t64 names):

```bash
sudo apt-get install -y \
  libatk1.0-0t64 libatk-bridge2.0-0t64 libatspi2.0-0t64 libcups2t64 \
  libdrm2 libxkbcommon0 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 \
  libgbm1 libpango-1.0-0 libcairo2 libnss3 libnspr4 fontconfig fonts-dejavu-core
```

## PrusaSlicer CLI (internal reference-slicer artifact)

Installed self-contained under `tools/prusaslicer/` (git-ignored), invoked
only via the wrapper `tools/prusaslicer/prusa-slicer` (sets `LD_LIBRARY_PATH`
to the bundled libs and a contained `HOME`).

**Recorded version: `PrusaSlicer-2.9.2+UNKNOWN based on Slic3r (with GUI support)`**
(aarch64). Verified with:

```bash
tools/prusaslicer/prusa-slicer --version
# -> "Unknown option --version" + banner "PrusaSlicer-2.9.2+UNKNOWN based on Slic3r (with GUI support)"
```

Availability check (2026-11-01, GitHub API on prusa3d/PrusaSlicer releases):
**no PrusaSlicer 3.0 aarch64 asset exists.** Linux arm64/aarch64 tarballs were
only published up to `version_2.7.5-rc1`
(`PrusaSlicer-2.7.5-rc1+linux-arm64-GTK3-202406070503.tar.bz2`); from 2.8.0 on
only linux-x64 AppImages, and 2.9.x / 3.0.0-alphas ship no Linux assets at
all (win64 zip / macOS dmg only). The latest aarch64-available build is
therefore the Debian arm64 package:

- Asset: `prusa-slicer_2.9.2+dfsg-1_arm64.deb` (Debian, arm64)
- Extracted with `dpkg-deb -x` into `tools/prusaslicer/root/`, plus the
  bundled runtime libs it needs (libocct 7.8, libfreeimage3, libraw20,
  libopenexr 3.1, libimath 3.1, libjxr, libopenjp2-7 — all arm64 debs from
  deb.debian.org, merged into `tools/prusaslicer/root/usr/lib/aarch64-linux-gnu/`).
- Real version recorded above; **not** labeled 3.0.

### Regenerate the reference fixture

`tests/fixtures/ref_cube.gcode` (committed text fixture) is generated from
`tests/fixtures/calibration_cube.stl` with the matched profile in
`tools/prusaslicer/config/ref_cube.ini` (0.228 mm layers, 4 perimeters at
0.42 outer / 0.54 inner, 20% gyroid infill, 4 top / 3 bottom solid layers,
no skirt/brim/raft, model resting at z=0):

```bash
tools/prusaslicer/prusa-slicer --export-gcode \
  --load tools/prusaslicer/config/ref_cube.ini \
  -o tests/fixtures/ref_cube.gcode <model.stl>
```

Gotcha: PrusaSlicer 2.9.2 refuses binary STLs with all-zero facet normals,
which `calibration_cube.stl` has. Slice a normal-recomputed copy (identical
vertices, e.g. `/tmp/calibration_cube_fixednorm.stl`) — the geometry, and
therefore the gcode, is unchanged.

Fixture stats (2026-11-01): 94,049 bytes, 44 `;LAYER_CHANGE` / 44 `;Z:` lines
(z 0.228 … 10.032), `;TYPE:` coverage: External perimeter 44, Perimeter 44,
Internal infill 37, Solid infill 6, Top solid infill 1, Bridge infill 1,
Custom 2. Parses with the viewer's `parseGcodeReference` (45 layer entries
incl. header, roles outerWall/innerWall/solidSkin/infill/bridge + travel).
