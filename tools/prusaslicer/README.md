# PrusaSlicer reference binaries (`tools/prusaslicer/`)

This directory holds the **external reference slicer binaries** used by the
Prusa-comparison e2e tests (`tests/test_benchy_prusa_comparison.rs`,
`tests/test_geometry_comparison.rs`) and by `scripts/bench_vs_prusa.py`.
Everything here is **ARM64 (aarch64)** — this host is Debian 13 trixie on
aarch64 (Raspberry Pi-class); x86_64 artifacts will not run.

## What is here (verified 2026-11-14)

| Entry | Size | What it is |
|---|---|---|
| `prusa-slicer` | 481 B | POSIX sh **wrapper** for PrusaSlicer **2.9.2** (arm64). Sets `LD_LIBRARY_PATH` to the bundled libs in `root/usr/lib/aarch64-linux-gnu` and `HOME` to `./home`, then execs `root/usr/bin/prusa-slicer` |
| `prusa-slicer-3x` | 1,272 B | POSIX sh **wrapper** for PrusaSlicer **3.0.0-alpha12** (flathub-beta, aarch64). Runs the flatpak app via the GNOME 50 runtime's `ld-linux-aarch64.so.1` directly — no flatpak/bwrap/PRoot needed |
| `root/` | 580 MB | Extracted Debian arm64 package tree for 2.9.2: `usr/bin/prusa-slicer` (32,949,144 B ELF AArch64), 412 bundled libs, `usr/share/PrusaSlicer/` resources |
| `flatpak-data/` | 2.0 GB | flathub-beta OSTree export: app `com.prusa3d.PrusaSlicer` aarch64/beta (commit `180de98e…`, `active` symlink) + runtime `org.gnome.Platform` aarch64/50 (commit `19752ffa…`) |
| `flatpak-cache/` | 92 KB | flatpak session state (`.flatpak/com.prusa3d.PrusaSlicer/...`) |
| `config/` | 8.6 MB | PrusaSlicer 3.x config/preset tree (`shared_runtime/PrusaSlicer.json` has `"version": "3.0.0-alpha12"`) |
| `home/` | 228 KB | wrapper `HOME`, incl. `.config/PrusaSlicer3-dev/` runtime log |
| `cache/` | 28 KB | reference slice configs (`ref_cube_default.json`, `ref_cube_3x.json`) + STL |

Note on git: `.gitignore` line 47 ignores `tools/prusaslicer/` — only
`prusa-slicer-3x` is force-tracked. `root/`, `flatpak-data/`, and the
`prusa-slicer` wrapper are **local provisioning artifacts**; a fresh clone
must re-acquire them (below).

## How the tests locate the binary

`tests/common/mod.rs::prusa_slicer_bin()` resolves in this order (first
usable hit wins; a candidate must be a file with an executable bit, and the
result is canonicalized so symlinks resolve):

1. `$PRUSA_BIN` — env override, authoritative when set;
2. `<repo>/tools/prusaslicer/prusa-slicer` (repo-local wrapper; resolved from
   `CARGO_MANIFEST_DIR`, so it is independent of the test's cwd and survives
   `/tmp` being wiped on reboot);
3. `<repo>/tools/prusaslicer/root/usr/bin/prusa-slicer` (raw deb-tree binary;
   the test harness sets `LD_LIBRARY_PATH` to that tree's bundled libs);
4. legacy `/tmp/opencode/prusa/usr/bin/prusa-slicer` (pre-reboot layout, kept
   as a fallback).

When none is usable, the tests print every candidate tried plus this README's
path on stderr and SKIP (justified skip, not a failure).

## Where the binaries are published, and which variant to choose

Target platform for this repo's reference runs: **ARM64 Debian 13 (trixie)**.

| Source | Artifact | Variant to choose | Notes |
|---|---|---|---|
| Debian package archive (deb.debian.org), trixie pool `pool/main/p/prusa-slicer/` | `prusa-slicer_2.9.2+dfsg-1_arm64.deb` | **arm64** `.deb` | what `root/` contains. Upstream GitHub releases (github.com/prusa3d/PrusaSlicer, `releases`) publish an **x86_64 AppImage only** — wrong arch here (`Exec format error`) |
| Flathub **beta** remote (flathub.org), app `com.prusa3d.PrusaSlicer` | flatpak, branch `beta`, arch **aarch64** | aarch64 flatpak → **3.0.0-alpha12** | what `flatpak-data/` contains; runtime `org.gnome.Platform/aarch64/50` |

Dependency `.deb`s for the 2.9 tree (the ~100 arm64 packages: boost, OCCT,
wxWidgets, gtk3, webkit2gtk, etc.) are cached outside the repo at
`/home/fff/pw/debs/` on this host, including the slicer package itself:
`/home/fff/pw/debs/prusa-slicer_2.9.2+dfsg-1_arm64.deb` (39,821,076 B) —
extract it with `dpkg-deb -x` into `tools/prusaslicer/root/` on a fresh clone.

## How to download and verify

2.9.2 (Debian package) on an arm64 Debian 13 host:

```sh
# download without installing (uses the configured apt repos):
apt download prusa-slicer            # -> prusa-slicer_2.9.2+dfsg-1_arm64.deb
# verify package metadata BEFORE extracting:
dpkg-deb -I prusa-slicer_*_arm64.deb | grep -E 'Package|Version|Architecture'   # Version: 2.9.2+dfsg-1, Architecture: arm64
dpkg-deb -c prusa-slicer_*_arm64.deb | grep 'usr/bin'                            # file list
# verify archive integrity / arch of the payload binary after extraction:
dpkg-deb -x prusa-slicer_*_arm64.deb tools/prusaslicer/root
file tools/prusaslicer/root/usr/bin/prusa-slicer        # ELF 64-bit, ARM aarch64
readelf -h tools/prusaslicer/root/usr/bin/prusa-slicer | grep Machine   # AArch64
# dependency libs: dpkg-deb -x each deb from the deps list into the same root/
# checksum: compare sha256sum against the value in the repo's Packages index
# (apt-cache show prusa-slicer / the pool's SHA256 file for the exact version)
```

3.0.0-alpha12 (flathub-beta flatpak):

```sh
flatpak remote-add --user --if-not-exists flathub-beta   # see flathub.org for the repo file
flatpak install --user flathub-beta com.prusa3d.PrusaSlicer//beta   # aarch64 branch on this host
# export into the layout the wrapper expects (tools/prusaslicer/flatpak-data/flatpak),
# or point PRUSA_BIN at the installed app's launcher
```

The 2.9 wrapper script (recreate on a fresh clone — it is not tracked):

```sh
#!/bin/sh
# Repo-local PrusaSlicer 2.9.2 (arm64) CLI wrapper — runs the self-contained
# extraction in ./root with its bundled libs. Never installed system-wide.
DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export LD_LIBRARY_PATH="$DIR/root/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export HOME="$DIR/home"
mkdir -p "$HOME"
exec "$DIR/root/usr/bin/prusa-slicer" "$@"
```

Place it at `tools/prusaslicer/prusa-slicer` and `chmod +x` it.

## Where to place files, and how to point the tests at them

- Default (no config needed): `<repo>/tools/prusaslicer/prusa-slicer` — the
  resolver finds it relative to the repo, not your cwd.
- Custom location: `export PRUSA_BIN=/path/to/prusa-slicer` — wins over all
  defaults. Do **not** set `LD_LIBRARY_PATH` when using a wrapper (it sets its
  own); only set it when pointing `PRUSA_BIN` at a raw binary inside a deb
  tree (`<tree>/usr/lib/aarch64-linux-gnu:<tree>/usr/lib/aarch64-linux-gnu/PrusaSlicer`).

## How to confirm successful installation

```sh
tools/prusaslicer/prusa-slicer --version     # prints "PrusaSlicer-2.9.2+UNKNOWN based on Slic3r (with GUI support)"
                                             # (2.9.2 also prints "Unknown option --version" + usage and exits 1 — the banner is the success signal)
tools/prusaslicer/prusa-slicer-3x --version  # prints "3.0.0-alpha12", exit 0
cargo test -p vectra-e2e-tests --test test_benchy_prusa_comparison -- --nocapture
#   -> no "SKIP: prusa-slicer" lines; comparison assertions actually execute
```

## Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| `Exec format error` when running the binary | x86_64 artifact on this aarch64 host (e.g. upstream AppImage) | use the **arm64** deb or **aarch64** flatpak; check `file`/`readelf -h` → AArch64 |
| `error while loading shared libraries: libqhullcpp.so.8.0 …` | raw deb-tree binary run without its bundled libs | use the wrapper `tools/prusaslicer/prusa-slicer`, or set `LD_LIBRARY_PATH` to `<tree>/usr/lib/aarch64-linux-gnu` |
| `Permission denied` | missing executable bit | `chmod +x` the wrapper/binary |
| tests print `SKIP: no usable prusa-slicer binary; tried: …` | none of the 4 candidates exists/executable (fresh clone, or `/tmp` wiped on reboot and `root/` not provisioned) | follow "How to download and verify" above; the SKIP line lists exactly which paths were tried |
| `/tmp/opencode/prusa` gone after reboot | `/tmp` is wiped on every reboot — expected | repo-local `tools/prusaslicer/` is now the default; the legacy `/tmp` path is only a fallback |
| `PRUSA_BIN` set but tests still skip | env path missing/not executable | check the path printed in the SKIP line; `chmod +x` or re-download |
| wrong config/presets loaded | wrapper pins `HOME`/`--datadir` | use the wrappers; they point at `./home` and `./config` |
