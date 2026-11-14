#!/usr/bin/env python3
"""Fetch Chromium's native runtime libraries as Ubuntu .debs and unpack them.

The headless smoke (tools/smoke_viewer.cjs) needs libatk, libnss, libasound,
the X11 extension libraries and DejaVu fonts. `tools/install.sh` installs them
with apt-get when it runs as root. This helper covers the unprivileged case
(and containers without apt package lists): it reads the Ubuntu Packages index
over HTTPS, resolves the dependency closure of the required packages, downloads
the .debs, and unpacks them with `dpkg -x` under tools/chromium-libs/root/.

Nothing is installed system-wide, no root is needed, and no apt state (lists or
lock) is touched. Downloads are cached in tools/chromium-libs/debs/, so repeat
runs are cheap, and a run whose required sonames are already present exits
immediately. See tools/README.md.

Usage:
    python3 tools/fetch_chromium_libs.py                 # default destination
    python3 tools/fetch_chromium_libs.py --dest DIR      # custom unpack root
    python3 tools/fetch_chromium_libs.py --codename noble --arch amd64
"""

from __future__ import annotations

import argparse
import concurrent.futures
import gzip
import os
import platform
import re
import shutil
import subprocess
import sys
import time
import urllib.request

BASE = "https://archive.ubuntu.com/ubuntu"

# Packages already provided by the base system (glibc/gcc runtime). Unpacking
# our own copies under LD_LIBRARY_PATH would shadow them for no benefit.
SKIP = {
    "libc6", "libc-bin", "libgcc-s1", "libstdc++6", "zlib1g",
    "base-files", "dpkg", "debconf", "init-system-helpers",
}

# Packages Chromium's headless shell links against (Ubuntu 24.04 names) plus
# fonts, which Skia needs even to draw canvas text.
ROOTS = [
    "libatk1.0-0t64",
    "libatk-bridge2.0-0t64",
    "libatspi2.0-0t64",
    "libcups2t64",
    "libdrm2",
    "libxkbcommon0",
    "libxcomposite1",
    "libxdamage1",
    "libxfixes3",
    "libxrandr2",
    "libgbm1",
    "libpango-1.0-0",
    "libcairo2",
    "libnss3",
    "libnspr4",
    "libasound2t64",
    "fontconfig",
    "fonts-dejavu-core",
]

# Sonames that are normally absent on a minimal image. Their presence means the
# unpack root is already usable, so the network steps can be skipped.
REQUIRED_SONAMES = [
    "libatk-1.0.so.0",
    "libatk-bridge-2.0.so.0",
    "libatspi.so.0",
    "libnss3.so",
    "libnssutil3.so",
    "libnspr4.so",
    "libxkbcommon.so.0",
    "libXcomposite.so.1",
    "libXdamage.so.1",
    "libXfixes.so.3",
    "libXrandr.so.2",
    "libasound.so.2",
]


def log(msg: str) -> None:
    print(f"[libs] {msg}", flush=True)


def detect_codename() -> str:
    try:
        with open("/etc/os-release", encoding="utf-8") as fh:
            values = {}
            for line in fh:
                if "=" in line:
                    key, value = line.rstrip("\n").split("=", 1)
                    values[key] = value.strip('"')
        return values.get("VERSION_CODENAME") or values.get("UBUNTU_CODENAME") or ""
    except OSError:
        return ""


def detect_arch() -> tuple[str, str]:
    machine = platform.machine()
    if machine in ("x86_64", "amd64"):
        return "amd64", "x86_64-linux-gnu"
    if machine in ("aarch64", "arm64"):
        return "arm64", "aarch64-linux-gnu"
    raise SystemExit(f"[libs] unsupported architecture: {machine}")


def parse_fields(stanza: str) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in stanza.splitlines():
        if not line or line[0] in " \t":
            continue
        match = re.match(r"^([A-Za-z0-9-]+):\s*(.*)$", line)
        if match:
            fields[match.group(1)] = match.group(2)
    return fields


def fetch_index(arch: str, suites: list[str], components: list[str]) -> dict[str, dict[str, str]]:
    index: dict[str, dict[str, str]] = {}
    for suite in suites:
        for component in components:
            url = f"{BASE}/dists/{suite}/{component}/binary-{arch}/Packages.gz"
            try:
                raw = gzip.decompress(urllib.request.urlopen(url, timeout=240).read()).decode("utf-8", "replace")
            except Exception as exc:  # suite/component may not exist
                log(f"skip {url} ({exc})")
                continue
            added = 0
            for stanza in raw.split("\n\n"):
                fields = parse_fields(stanza)
                name, filename = fields.get("Package"), fields.get("Filename")
                if not name or not filename or name in index:
                    continue
                index[name] = {
                    "filename": filename,
                    "deps": fields.get("Depends", "") + "," + fields.get("Pre-Depends", ""),
                }
                added += 1
            log(f"index {suite}/{component}: {added} packages")
    return index


def resolve(index: dict[str, dict[str, str]], roots: list[str]) -> tuple[dict[str, dict[str, str]], set[str]]:
    want: dict[str, dict[str, str]] = {}
    missing: set[str] = set()
    queue = list(roots)
    while queue:
        raw = queue.pop().strip()
        name = raw.split(":")[0]
        if not name or name in want or name in SKIP:
            continue
        # Ubuntu 24.04 renamed several packages by appending "t64"
        # (libglib2.0-0 -> libglib2.0-0t64), so try both spellings.
        candidates = [name, name[:-3]] if name.endswith("t64") else [name, name + "t64"]
        match = next((c for c in candidates if c in index), None)
        if match is None:
            missing.add(name)
            continue
        want[match] = index[match]
        for dep in index[match]["deps"].split(","):
            alt = dep.split("|")[0].strip()
            if not alt or "${" in alt:
                continue
            dep_name = re.split(r"[\s(]", alt)[0].split(":")[0]
            if dep_name and dep_name not in SKIP:
                queue.append(dep_name)
    return want, missing


def valid_deb(path: str) -> bool:
    """A cached file is only reusable if it is a complete, readable .deb."""
    return subprocess.run(["dpkg-deb", "--info", path], capture_output=True).returncode == 0


def download(name: str, meta: dict[str, str], cache: str) -> tuple[str, str | None, str | None]:
    path = os.path.join(cache, os.path.basename(meta["filename"]))
    if os.path.exists(path) and os.path.getsize(path) > 0 and valid_deb(path):
        return name, path, None
    error = "unknown error"
    # archive.ubuntu.com occasionally stalls a connection; retry with backoff so
    # one flaky request does not fail the whole install.
    for attempt in range(3):
        try:
            data = urllib.request.urlopen(f"{BASE}/{meta['filename']}", timeout=90).read()
            with open(path, "wb") as fh:
                fh.write(data)
            if valid_deb(path):
                return name, path, None
            error = "downloaded file is not a valid .deb"
        except Exception as exc:
            error = str(exc)
        if os.path.exists(path):
            os.remove(path)
        if attempt < 2:
            time.sleep(2 * (attempt + 1))
    return name, None, error


def lib_dirs(dest: str, libdir_arch: str) -> list[str]:
    return [
        os.path.join(dest, "usr/lib", libdir_arch),
        os.path.join(dest, "usr/lib"),
        os.path.join(dest, "lib", libdir_arch),
    ]


def have_required(dest: str, libdir_arch: str) -> list[str]:
    dirs = lib_dirs(dest, libdir_arch)
    return [s for s in REQUIRED_SONAMES if not any(os.path.exists(os.path.join(d, s)) for d in dirs)]


def write_fonts_conf(dest: str) -> str:
    parent = os.path.dirname(os.path.abspath(dest))
    cache = os.path.join(parent, "fontcache")
    os.makedirs(cache, exist_ok=True)
    conf = os.path.join(parent, "fonts.conf")
    with open(conf, "w", encoding="utf-8") as fh:
        fh.write(
            '<?xml version="1.0"?>\n'
            '<!DOCTYPE fontconfig SYSTEM "fonts.dtd">\n'
            "<fontconfig>\n"
            f"  <dir>{os.path.join(os.path.abspath(dest), 'usr/share/fonts')}</dir>\n"
            f"  <cachedir>{cache}</cachedir>\n"
            "</fontconfig>\n"
        )
    return conf


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dest", default=None, help="unpack root (default: tools/chromium-libs/root)")
    parser.add_argument("--arch", default=None, help="deb architecture (default: detected)")
    parser.add_argument("--codename", default=None, help="Ubuntu suite codename (default: /etc/os-release)")
    parser.add_argument("--force", action="store_true", help="re-unpack even if the sonames already exist")
    args = parser.parse_args()

    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    dest = os.path.abspath(args.dest or os.path.join(repo, "tools/chromium-libs/root"))
    arch, libdir_arch = detect_arch()
    arch = args.arch or arch
    codename = args.codename or detect_codename()
    if not codename:
        log("ERROR: cannot detect the Ubuntu codename; pass --codename (e.g. noble)")
        return 1
    if shutil.which("dpkg") is None:
        log("ERROR: dpkg is required to unpack the .debs")
        return 1

    if not args.force:
        missing = have_required(dest, libdir_arch)
        if not missing:
            log(f"already complete: {dest}")
            return 0

    suites = [codename, f"{codename}-updates", f"{codename}-security"]
    index = fetch_index(arch, suites, ["main"])
    want, missing_roots = resolve(index, ROOTS)
    if missing_roots:
        log(f"re-resolving from universe for: {', '.join(sorted(missing_roots))}")
        index.update(fetch_index(arch, suites, ["universe"]))
        want, missing_roots = resolve(index, ROOTS)
    if missing_roots:
        log(f"ERROR: packages not found in the {codename} archive: {', '.join(sorted(missing_roots))}")
        return 1

    cache = os.path.join(os.path.dirname(dest), "debs")
    os.makedirs(cache, exist_ok=True)
    os.makedirs(dest, exist_ok=True)
    log(f"downloading {len(want)} packages into {cache}")

    failures = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        for name, path, error in pool.map(lambda item: download(item[0], item[1], cache), sorted(want.items())):
            if error:
                failures.append(f"{name}: {error}")
    if failures:
        log("ERROR: download failed:\n  " + "\n  ".join(failures))
        return 1

    for name in sorted(want):
        path = os.path.join(cache, os.path.basename(want[name]["filename"]))
        if subprocess.run(["dpkg", "-x", path, dest], capture_output=True).returncode != 0:
            log(f"ERROR: dpkg -x failed for {name}")
            return 1

    conf = write_fonts_conf(dest)
    still_missing = have_required(dest, libdir_arch)
    if still_missing:
        log(f"ERROR: unpacked but these sonames are still absent: {', '.join(still_missing)}")
        return 1
    log(f"done: {len(want)} packages unpacked into {dest} (fonts.conf: {conf})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
