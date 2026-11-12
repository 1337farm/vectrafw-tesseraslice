#!/usr/bin/env python3
"""Host fingerprint for benchmark data collected across machines.

The point is to know, for every measurement, *which machine* produced it, so a
number from the RPi 3B and a number from a KVM guest never get compared as if
they were the same thing. A fingerprint is:

  * a stable id  -- `"<slug>-<hash12>"` derived only from fields that survive a
    reboot and a re-image (arch, CPU identity, core count, RAM, board model);
  * the raw evidence -- every field the id is derived from, plus kernel, OS,
    rustc/cargo, storage and thermal/turbo state, so a diff between two runs on
    "the same" machine is explainable.

Usage:
    python3 scripts/bench_fingerprint.py                       # print the JSON
    python3 scripts/bench_fingerprint.py --out fp.json         # write it
    python3 scripts/bench_fingerprint.py --label "rpi3b-8gb" \
        --registry docs/audit/benchmarks/hosts.json            # upsert by id
    python3 scripts/bench_fingerprint.py \
        --registry docs/audit/benchmarks/hosts.json \
        --results /tmp/bench_vs_prusa/summary.json             # attach numbers
    python3 scripts/bench_fingerprint.py --compare             # what is comparable

No third-party dependencies, no network, no writes outside the paths you pass.
Any probe that does not exist on the host (e.g. no cpufreq on a VM) records
`null` rather than failing, so the same script runs on a Pi and on CI.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCHEMA = "tessera-bench-host/1"
DEFAULT_REGISTRY = os.path.join(REPO, "docs/audit/benchmarks/hosts.json")


# --------------------------------------------------------------------------- #
# probes
# --------------------------------------------------------------------------- #
def _read(path, binary=False):
    try:
        with open(path, "rb" if binary else "r", errors="replace") as fh:
            return fh.read() if binary else fh.read().strip()
    except OSError:
        return None


def _run(cmd, timeout=20):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    except (OSError, subprocess.SubprocessError):
        return None
    return (p.stdout or p.stderr).strip() or None


def _cpuinfo_fields():
    """First-processor key/value pairs from /proc/cpuinfo (x86 and arm shapes)."""
    text = _read("/proc/cpuinfo") or ""
    blocks = text.split("\n\n")
    fields = {}
    for line in (blocks[0] if blocks else "").splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            fields[k.strip()] = v.strip()
    return fields


def _lscpu():
    out = _run(["lscpu"], timeout=20)
    table = {}
    for line in (out or "").splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            table[k.strip()] = v.strip()
    return table


def _cpu_mhz():
    """Current/max clock. Falls back to cpuinfo 'cpu MHz', then to lscpu."""
    for path in ("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
                 "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq"):
        raw = _read(path)
        if raw and raw.isdigit():
            return {"scaling_mhz": int(raw) // 1000 if "scaling_cur" in path else None,
                    "max_mhz": int(raw) // 1000 if "cpuinfo_max" in path else None}
    fields = _cpuinfo_fields()
    mhz = None
    for key in ("cpu MHz", "clock"):
        if fields.get(key):
            m = re.search(r"[0-9.]+", fields[key])
            if m:
                mhz = int(float(m.group(0)))
                break
    return {"scaling_mhz": mhz, "max_mhz": mhz}


def _governor():
    gov = _read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
    return gov


def _thermal():
    """Hottest readable thermal zone, in degrees C (Pi and x86 both expose these)."""
    base = "/sys/class/thermal"
    try:
        zones = sorted(z for z in os.listdir(base) if z.startswith("thermal_zone"))
    except OSError:
        return None
    temps = []
    for z in zones:
        raw = _read(os.path.join(base, z, "temp"))
        if raw and re.fullmatch(r"-?[0-9]+", raw):
            temps.append(int(raw) / 1000.0)
    if not temps:
        return None
    return {"max_c": round(max(temps), 1), "zones": len(temps)}


def _board():
    """Single-board-computer identity (Raspberry Pi et al), else null."""
    model = _read("/proc/device-tree/model")
    if model:
        return {"device_tree_model": model.replace("\x00", "").strip()}
    # x86: dmidecode needs root; /sys/class/dmi is world-readable on most kernels.
    vendor = _read("/sys/class/dmi/id/sys_vendor")
    product = _read("/sys/class/dmi/id/product_name")
    if vendor or product:
        return {"sys_vendor": vendor, "product_name": product}
    return None


def _storage():
    """Root filesystem device + whether it is rotational (SD card vs NVMe/SSD)."""
    mounts = _read("/proc/mounts") or ""
    dev = None
    for line in mounts.splitlines():
        parts = line.split()
        if len(parts) > 1 and parts[1] == "/":
            dev = parts[0]
            break
    if not dev:
        return None
    name = os.path.basename(dev)
    base = re.sub(r"p?\d+$", "", name) or name
    rota = _read(f"/sys/block/{base}/queue/rotational")
    model = _read(f"/sys/block/{base}/device/model")
    return {
        "device": dev,
        "rotational": None if rota is None else rota == "1",
        "model": model,
    }


def _tool_version(cmd):
    out = _run(cmd, timeout=30)
    return out.splitlines()[0].strip() if out else None


def _mem_total_bytes():
    for line in (_read("/proc/meminfo") or "").splitlines():
        if line.startswith("MemTotal:"):
            return int(line.split()[1]) * 1024
    return None


def _glibc():
    try:
        out = os.confstr("CS_GNU_LIBC_VERSION")
    except (AttributeError, ValueError):
        out = None
    return out


def _os_release():
    text = _read("/etc/os-release") or ""
    fields = {}
    for line in text.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            fields[k] = v.strip().strip('"')
    return {"pretty": fields.get("PRETTY_NAME"), "id": fields.get("ID"),
            "version_id": fields.get("VERSION_ID")}


# --------------------------------------------------------------------------- #
# fingerprint
# --------------------------------------------------------------------------- #
def collect(label=None):
    """Build the fingerprint record for this host."""
    lscpu = _lscpu()
    fields = _cpuinfo_fields()
    arch = platform.machine()
    vendor = lscpu.get("Vendor ID") or fields.get("vendor_id") or fields.get("CPU implementer")
    model_name = lscpu.get("Model name") or fields.get("model name") or fields.get("Model") or fields.get("Hardware")
    cores = int(lscpu.get("CPU(s)") or fields.get("processor count") or os.cpu_count() or 0)
    board = _board()
    mem = _mem_total_bytes()

    rec = {
        "schema": SCHEMA,
        "collected_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "label": label,
        "os": _os_release(),
        "kernel": platform.release(),
        "libc": _glibc(),
        "arch": arch,
        "cpu": {
            "vendor": vendor,
            "model_name": model_name,
            "family": lscpu.get("CPU family") or fields.get("CPU part"),
            "model": lscpu.get("Model"),
            "stepping": lscpu.get("Stepping"),
            "cores": cores,
            "threads_per_core": lscpu.get("Thread(s) per core"),
            "sockets": lscpu.get("Socket(s)"),
            "bogo_mips": lscpu.get("BogoMIPS"),
            "flags_sample": (lscpu.get("Flags") or "").split()[:24],
            "l1d": lscpu.get("L1d cache"),
            "l2": lscpu.get("L2 cache"),
            "l3": lscpu.get("L3 cache"),
        },
        "clock": _cpu_mhz(),
        "governor": _governor(),
        "ram_total_bytes": mem,
        "ram_total_gib": None if mem is None else round(mem / 1024 ** 3, 2),
        "board": board,
        "storage": _storage(),
        "thermal": _thermal(),
        "virtualization": {
            "hypervisor_vendor": lscpu.get("Hypervisor vendor"),
            "type": lscpu.get("Virtualization type"),
            "detect": _run(["systemd-detect-virt"]),
        },
        "toolchain": {
            "rustc": _tool_version(["rustc", "--version"])
                     or _tool_version([os.path.expanduser("~/.cargo/bin/rustc"), "--version"]),
            "cargo": _tool_version(["cargo", "--version"]),
            "python": platform.python_version(),
        },
    }
    model_name = rec["cpu"].get("model_name") or ""
    if re.fullmatch(r"[0-9]+/[0-9]+", model_name):
        rec["cpu"]["identity_note"] = (
            "model name is masked by the hypervisor (family/model digits only); "
            "compare same-fingerprint hosts, not by chip name")
    rec["fingerprint_id"] = fingerprint_id(rec)
    return rec


def stable_fields(rec):
    """Only fields that survive a reboot, a re-image and a kernel update."""
    cpu = rec["cpu"]
    board = rec.get("board") or {}
    return {
        "arch": rec["arch"],
        "cpu_vendor": cpu.get("vendor"),
        "cpu_family": cpu.get("family"),
        "cpu_model": cpu.get("model"),
        "cpu_stepping": cpu.get("stepping"),
        "cpu_model_name": cpu.get("model_name"),
        "cpu_cores": cpu.get("cores"),
        "ram_total_bytes": rec.get("ram_total_bytes"),
        "board": board.get("device_tree_model") or board.get("product_name"),
    }


def fingerprint_id(rec):
    """`<arch>-<slug>-<hash12>`: readable, and stable across reboots."""
    stable = stable_fields(rec)
    blob = json.dumps(stable, sort_keys=True, separators=(",", ":")).encode()
    digest = hashlib.sha256(blob).hexdigest()[:12]
    vendor = (stable["cpu_vendor"] or "cpu").split()[0].lower()
    name = (stable["cpu_model_name"] or "unknown")
    slug = re.sub(r"[^a-z0-9]+", "", name.lower())[:18] or "unknown"
    virt = "vm" if ((rec.get("virtualization") or {}).get("detect") or "").strip() in ("kvm", "qemu", "vmware", "xen", "microsoft", "oracle") else ""
    parts = [stable["arch"], vendor, slug, f"{stable['cpu_cores']}c", virt]
    return "-".join(p for p in parts if p) + "-" + digest


def comparability(rec, other):
    """How safely two hosts' absolute timings may be compared.

    `identical` -> same machine class (compare ratios freely, e.g. ours-vs-Prusa).
    `class`     -> same arch and core count, different chip (trends only).
    `none`      -> different class; only per-host *ratios* are meaningful.
    """
    a, b = stable_fields(rec), stable_fields(other)
    if a == b:
        return "identical"
    if a["arch"] == b["arch"] and a["cpu_cores"] == b["cpu_cores"]:
        return "class"
    return "none"


# --------------------------------------------------------------------------- #
# registry
# --------------------------------------------------------------------------- #
def load_registry(path):
    if not os.path.exists(path):
        return {"schema": "tessera-bench-registry/1", "hosts": []}
    with open(path) as fh:
        data = json.load(fh)
    data.setdefault("hosts", [])
    return data


def save_registry(path, data):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w") as fh:
        json.dump(data, fh, indent=2, sort_keys=False)
        fh.write("\n")
    os.replace(tmp, path)


def upsert(data, rec, measurements=None):
    """Insert or update the entry for this fingerprint id. Returns (entry, created)."""
    for entry in data["hosts"]:
        if entry["fingerprint_id"] == rec["fingerprint_id"]:
            entry["last_seen"] = rec.pop("collected_at", None)
            rec.pop("fingerprint_id", None)
            entry.update(rec)          # refresh volatile facts (kernel, clocks, toolchain)
            entry["fingerprint_id"] = fingerprint_id(entry)
            break
    else:
        entry = dict(rec)
        entry["first_seen"] = rec.get("collected_at")
        entry["measurements"] = []
        data["hosts"].append(entry)
    entry.setdefault("measurements", [])
    for m in measurements or []:
        key = (m.get("stl"), m.get("slicer"), m.get("version"), m.get("binary"),
               m.get("metric"), m.get("runs"))
        existing = [x for x in entry["measurements"]
                    if (x.get("stl"), x.get("slicer"), x.get("version"),
                        x.get("binary"), x.get("metric"), x.get("runs")) == key]
        if existing:
            existing[0].update(m)
        else:
            entry["measurements"].append(m)
    return entry, len(data["hosts"])


def measurements_from_summary(path):
    """Turn a bench_vs_prusa.py summary.json into registry measurements."""
    with open(path) as fh:
        s = json.load(fh)
    stl = os.path.basename(s.get("stl") or s.get("env", {}).get("stl", "")).split(" ")[0]
    runs = s.get("runs_per_slicer")
    out = []
    for slicer, stats in (("vectra-cli", s.get("stats", {}).get("ours")),
                          ("prusaslicer", s.get("stats", {}).get("prusa"))):
        if not stats:
            continue
        prusa_display = s.get("env", {}).get("prusa_display", "")
        if slicer == "prusaslicer":
            version = prusa_display.replace("PrusaSlicer ", "") or None
            binary = s.get("env", {}).get("prusa")
        else:
            version = None
            binary = s.get("env", {}).get("vectra_bin")
        out.append({
            "metric": "slicer",
            "stl": stl,
            "slicer": slicer,
            "version": version,
            "binary": binary,
            "runs": runs,
            "wall_s_median": stats.get("wall_s", {}).get("median"),
            "cpu_s_median": stats.get("cpu_s", {}).get("median"),
            "maxrss_mb_median": stats.get("maxrss_mb", {}).get("median"),
            "cpu_pct_of_wall": stats.get("cpu_pct_of_wall", {}).get("median"),
            "layers": (s.get("ours_output" if slicer == "vectra-cli" else "prusa_output") or {}).get("layers"),
            "source": os.path.relpath(path, REPO) if path.startswith(REPO) else path,
            "recorded_at": time.strftime("%Y-%m-%d"),
        })
    return out


def print_comparison(data, rec=None):
    """Group registered hosts by how comparable their absolute numbers are."""
    if rec is not None:
        matches = [(comparability(rec, h), h) for h in data["hosts"]
                   if h["fingerprint_id"] != rec["fingerprint_id"]]
        print(f"this host: {rec['fingerprint_id']}")
        for kind, h in matches:
            print(f"  {kind:9s}  {h['fingerprint_id']}  {h.get('label') or ''}")
        if not matches:
            print("  no other registered host yet — register the RPi with --registry")
    print(f"\nregistered hosts ({len(data['hosts'])}):")
    for h in data["hosts"]:
        cpu = h.get("cpu", {})
        board = (h.get("board") or {})
        name = board.get("device_tree_model") or board.get("product_name") or cpu.get("model_name")
        print(f"  {h['fingerprint_id']}")
        print(f"    {h.get('label') or '(unlabeled)'} | {name} | {cpu.get('cores')} cores "
              f"| {h.get('ram_total_gib')} GiB | {h.get('kernel')}")
        for m in h.get("measurements", []):
            print(f"    - {m.get('stl')} {m.get('slicer')} {m.get('version') or ''} "
                  f"wall {m.get('wall_s_median')}s cpu {m.get('cpu_s_median')}s "
                  f"rss {m.get('maxrss_mb_median')}MB runs {m.get('runs')}")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--label", default=None, help="human name for this host, e.g. 'rpi3b-8gb'")
    ap.add_argument("--out", default=None, help="write the fingerprint JSON here")
    ap.add_argument("--registry", nargs="?", const=DEFAULT_REGISTRY, default=None,
                    help=f"upsert into this registry (default {os.path.relpath(DEFAULT_REGISTRY, REPO)})")
    ap.add_argument("--results", action="append", default=[],
                    help="bench_vs_prusa.py summary.json to attach as measurements (repeatable)")
    ap.add_argument("--compare", action="store_true",
                    help="print comparability against every registered host")
    args = ap.parse_args(argv)

    rec = collect(label=args.label)
    measurements = []
    for path in args.results:
        if not os.path.exists(path):
            print(f"error: summary not found: {path}", file=sys.stderr)
            return 2
        measurements.extend(measurements_from_summary(path))

    if args.out:
        os.makedirs(os.path.dirname(args.out) or ".", exist_ok=True)
        with open(args.out, "w") as fh:
            json.dump(rec, fh, indent=2)
            fh.write("\n")
        print(f"wrote: {args.out}")

    if args.registry:
        data = load_registry(args.registry)
        entry, count = upsert(data, dict(rec), measurements)
        save_registry(args.registry, data)
        print(f"registry: {args.registry} -> {entry['fingerprint_id']} "
              f"({len(entry['measurements'])} measurements, {count} hosts)")
        if args.compare:
            print()
            print_comparison(data, rec)
        return 0

    if args.compare:
        print_comparison(load_registry(DEFAULT_REGISTRY), rec)
        return 0

    if not args.out:
        print(json.dumps(rec, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
