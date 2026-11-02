# Local tooling — install & run (all repo-local, all git-ignored except scripts/docs/fixture)

Everything installs under `tools/` and never touches `/tmp` or the system.
One command does it all (idempotent — re-running skips what already exists):

```bash
bash tools/install.sh          # cargo PATH + prusaslicer + fixture
cargo test -p tessera-render   # native wgpu renderer gates (Rust-only, zero JS)
```

## What gets installed, where, and pinned versions

| Tool | Version (pinned) | Lands in | Committed |
|---|---|---|---|
| cargo | system toolchain at `/home/dan/.cargo/bin` (NOT on default PATH — `install.sh` exports it) | — | — |
| PrusaSlicer CLI | **3.0.0-alpha12** via flathub-beta flatpak (`com.prusa3d.PrusaSlicer//beta`, aarch64) — GitHub has NO 3.0 linux-aarch64 asset; fallback **2.9.2** arm64 deb | `tools/prusaslicer/` (ignored) | wrapper scripts, `config/`, README |
| Reference fixture | generated | `tests/fixtures/ref_cube.gcode` | the text fixture only |

## PrusaSlicer CLI (reference slicer for toolpath comparison)

Preferred — **3.0.0-alpha12** via the flathub **beta** remote (aarch64 build exists there;
GitHub releases ship no 3.0 linux-aarch64 asset):

```bash
# repo-local flatpak data (all under tools/prusaslicer/, git-ignored)
export XDG_DATA_HOME=$PWD/tools/prusaslicer/flatpak-data XDG_CACHE_HOME=$PWD/tools/prusaslicer/flatpak-cache
flatpak --user remote-add --if-not-exists flathub-beta https://flathub.org/beta-repo/flathub-beta.flatpakrepo
flatpak --user install -y flathub-beta com.prusa3d.PrusaSlicer//beta
tools/prusaslicer/prusa-slicer-3x --version     # -> PrusaSlicer-3.0.0-alpha12+flathub.org ...
```

The wrapper adds `--filesystem=host` (the sandbox otherwise hides `/tmp` and the repo —
that cost us one lost `--save`). No system flatpak? `tools/install.sh` extracts one
repo-locally from debs (`flatpak ostree bubblewrap xdg-dbus-proxy`) and runs it under
`dbus-run-session`.

Fallback — **2.9.2 arm64** deb (last GitHub/linux-aarch64 asset): `tools/prusaslicer/prusa-slicer`
(same wrapper pattern, `dpkg -x` into `tools/prusaslicer/root-2x`). Real version string:
`PrusaSlicer-2.9.2+UNKNOWN based on Slic3r`. Never label it 3.0.

Regenerate the reference fixture (matched profile: 0.228 mm, 4 perimeters 0.42/0.54,
20% gyroid, 4 top / 3 bottom solid, no skirt/brim/raft, no elephant-foot):

```bash
bash tools/regen_ref_cube.sh          # writes tests/fixtures/ref_cube.gcode
```

Gotchas:
- PrusaSlicer rejects binary STLs with all-zero facet normals (`calibration_cube.stl` has
  them) — `regen_ref_cube.sh` slices a normal-recomputed copy with identical vertices.
- 3.0 configs are **JSON** (`--save`/`--load`); 2.9.2 used sectioned INI (silently ignored
  by 3.0 `--load`). The regen script handles both.
- 3.0 CLI: use `--version`/`--help` freely; action subcommands (`--export-gcode`) take no `--cli`.
- Keep the model at z=0 when comparing (our slicer slices at the STL's own min-Z; Prusa drops
  to the bed — see scripts/diff_layer_toolpaths.py).

## Git hygiene

`.gitignore` covers `tools/prusaslicer/`. Committed from `tools/`:
`README.md`, `install.sh`, `regen_ref_cube.sh`,
`prusaslicer/prusa-slicer{,-3x}` wrappers + `prusaslicer/config/`.
