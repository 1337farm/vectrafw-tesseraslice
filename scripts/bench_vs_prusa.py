#!/usr/bin/env python3
"""Benchmark our slicer (vectra-cli) vs PrusaSlicer on an STL (default: 3d_benchy.stl).

Runs each slicer N times (default 5, after 1 uncounted warmup each) and records,
per run, from per-child rusage (os.wait4) + a monotonic wall clock:
  wall_s        wall clock seconds
  user_s/sys_s  CPU time used (user / system); cpu_s = user+sys = total CPU used
  cpu_pct_of_wall  cpu_s / wall_s * 100 (100% = single-threaded)
  maxrss_mb     peak resident set size (ru_maxrss = VmHWM, KiB on Linux)
  exit          exit code
plus output metrics parsed from each slicer's own output (layers, filament,
travel, output bytes, print-time estimate).

Outputs results.json + results.csv + per-run logs into --out (default
/tmp/opencode/bench_vs_prusa — never write into the repo root).

Usage:
  python3 scripts/bench_vs_prusa.py [--runs 5] [--stl tests/fixtures/3d_benchy.stl]
      [--out /tmp/opencode/bench_vs_prusa]

Requires: built release binary at target/release/vectra-cli and the repo-local
PrusaSlicer wrapper at tools/prusaslicer/prusa-slicer (2.9.2; the 3.x flatpak
wrapper needs flatpak installed). PrusaSlicer profile:
scripts/benchy_matched_prusa.ini (same intent-matched profile as
tests/test_benchy_prusa_comparison.rs).
"""
import argparse
import csv
import json
import math
import os
import re
import subprocess
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def run_once(cmd, cwd, log_path):
    """Run cmd once; return metrics from per-child rusage (os.wait4)."""
    t0 = time.monotonic()
    with open(log_path, "wb") as log:
        p = subprocess.Popen(cmd, cwd=cwd, stdout=log, stderr=subprocess.STDOUT)
        _, status, ru = os.wait4(p.pid, 0)
        p.returncode = os.waitstatus_to_exitcode(status)
    wall = time.monotonic() - t0
    return {
        "wall_s": round(wall, 3),
        "user_s": round(ru.ru_utime, 3),
        "sys_s": round(ru.ru_stime, 3),
        "cpu_s": round(ru.ru_utime + ru.ru_stime, 3),
        "cpu_pct_of_wall": round(100.0 * (ru.ru_utime + ru.ru_stime) / wall, 1) if wall > 0 else 0.0,
        "maxrss_mb": round(ru.ru_maxrss / 1024.0, 1),  # Linux: ru_maxrss in KiB
        "exit": p.returncode,
    }


def parse_our_stdout(path, vir_path):
    txt = open(path, errors="replace").read()

    def num(pat):
        m = re.search(pat, txt)
        return float(m.group(1)) if m else None

    return {
        "triangles": int(num(r"Triangles:\s+(\d+)")) if re.search(r"Triangles:\s+(\d+)", txt) else None,
        "layers": int(num(r"Layers:\s+(\d+)")) if re.search(r"Layers:\s+(\d+)", txt) else None,
        "spline_packets": int(num(r"Spline Packets:\s+(\d+)")) if re.search(r"Spline Packets:\s+(\d+)", txt) else None,
        "total_time_s": num(r"Total Time:\s+([\d.]+) s"),
        "filament_m": num(r"Filament Length:\s+([\d.]+) m"),
        "filament_g": num(r"Filament Mass:\s+([\d.]+) g"),
        "vir_bytes": os.path.getsize(vir_path) if os.path.exists(vir_path) else None,
    }


def parse_prusa_gcode(path):
    """Layers (;LAYER_CHANGE / ;LAYER:N), extrusion mm (abs-E deltas), travel mm,
    extrusion path mm, filament mm + time estimate from Prusa's own comments."""
    layers = set()
    cur_layer = -1
    ext_mm = 0.0
    travel_mm = 0.0
    ext_path_mm = 0.0
    last_x = last_y = last_z = 0.0
    last_e = None
    time_est = None
    filament_comment = None
    with open(path, errors="replace") as fh:
        for line in fh:
            if line.startswith(";LAYER_CHANGE"):
                cur_layer += 1
                layers.add(cur_layer)
            elif line.startswith(";LAYER:"):
                cur_layer = int(line[7:])
                layers.add(cur_layer)
            elif line.startswith("; estimated printing time (normal mode)"):
                time_est = line.split("=", 1)[1].strip() if "=" in line else None
            elif line.startswith("; filament used [mm]"):
                filament_comment = float(line.split("=")[1].strip())
            elif line.startswith(("G0 ", "G1 ")):
                x = y = z = e = None
                for tok in line.split()[1:]:
                    try:
                        v = float(tok[1:])
                    except ValueError:
                        continue
                    c = tok[0]
                    if c == "X":
                        x = v
                    elif c == "Y":
                        y = v
                    elif c == "Z":
                        z = v
                    elif c == "E":
                        e = v
                nx = x if x is not None else last_x
                ny = y if y is not None else last_y
                nz = z if z is not None else last_z
                dist = math.sqrt((nx - last_x) ** 2 + (ny - last_y) ** 2 + (nz - last_z) ** 2)
                if e is not None:
                    de = e - (last_e if last_e is not None else e)
                    if de > 0:
                        ext_mm += de
                        ext_path_mm += dist
                    elif dist > 0:
                        travel_mm += dist
                    last_e = e
                else:
                    travel_mm += dist
                last_x, last_y, last_z = nx, ny, nz
    return {
        "layers": len(layers),
        "ext_filament_mm": round(ext_mm, 1),
        "extrusion_path_mm": round(ext_path_mm, 1),
        "travel_mm": round(travel_mm, 1),
        "filament_mm_comment": filament_comment,
        "time_est_str": time_est,
        "gcode_bytes": os.path.getsize(path),
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--stl", default="tests/fixtures/3d_benchy.stl")
    ap.add_argument("--out", default="/tmp/opencode/bench_vs_prusa")
    ap.add_argument("--intent", default="supportless, fast prototype, structural")
    args = ap.parse_args()

    out = args.out
    os.makedirs(out, exist_ok=True)
    stl = os.path.join(REPO, args.stl)
    vectra = os.path.join(REPO, "target/release/vectra-cli")
    prusa = os.path.join(REPO, "tools/prusaslicer/prusa-slicer")
    prusa_ini = os.path.join(REPO, "scripts/benchy_matched_prusa.ini")

    cpuinfo = open("/proc/cpuinfo").read()
    env = {
        "uname": os.uname().release + " " + os.uname().machine,
        "cpu": cpuinfo.split("Model\t\t:", 1)[1].splitlines()[0].strip() if "Model\t\t:" in cpuinfo else "n/a",
        "cores": os.cpu_count(),
        "mem_total_gb": round(int([l for l in open("/proc/meminfo") if l.startswith("MemTotal")][0].split()[1]) / 1024 / 1024, 1),
        "vectra_bin": vectra + " (release, " + time.strftime("%Y-%m-%d %H:%M", time.localtime(os.path.getmtime(vectra))) + ")",
        "prusa": prusa + " (PrusaSlicer-2.9.2+UNKNOWN, repo-local aarch64)",
        "stl": stl + f" ({os.path.getsize(stl)} bytes)",
        "intent": args.intent,
        "prusa_ini": prusa_ini,
        "runs_per_slicer": args.runs,
    }
    results = {"env": env, "ours": [], "prusa": []}

    print("warmup: vectra-cli slice ...", flush=True)
    run_once([vectra, "slice", stl, os.path.join(out, "warmup.vir"), args.intent], REPO, os.path.join(out, "warmup_ours.log"))
    print("warmup: prusa-slicer ...", flush=True)
    run_once([prusa, "--export-gcode", "--load", prusa_ini, "-o", os.path.join(out, "warmup.gcode"), stl], REPO, os.path.join(out, "warmup_prusa.log"))

    for i in range(1, args.runs + 1):
        vir = os.path.join(out, f"ours_run{i}.vir")
        log = os.path.join(out, f"ours_run{i}.log")
        print(f"[ours {i}/{args.runs}] ...", flush=True)
        r = run_once([vectra, "slice", stl, vir, args.intent], REPO, log)
        r["run"] = i
        r.update(parse_our_stdout(log, vir))
        results["ours"].append(r)
        print(f"  wall={r['wall_s']}s cpu={r['cpu_s']}s ({r['cpu_pct_of_wall']}%) maxrss={r['maxrss_mb']}MB exit={r['exit']}", flush=True)

    for i in range(1, args.runs + 1):
        gc = os.path.join(out, f"prusa_run{i}.gcode")
        log = os.path.join(out, f"prusa_run{i}.log")
        print(f"[prusa {i}/{args.runs}] ...", flush=True)
        r = run_once([prusa, "--export-gcode", "--load", prusa_ini, "-o", gc, stl], REPO, log)
        r["run"] = i
        r.update(parse_prusa_gcode(gc))
        results["prusa"].append(r)
        print(f"  wall={r['wall_s']}s cpu={r['cpu_s']}s ({r['cpu_pct_of_wall']}%) maxrss={r['maxrss_mb']}MB exit={r['exit']}", flush=True)

    with open(os.path.join(out, "results.json"), "w") as fh:
        json.dump(results, fh, indent=2)

    keys = ["run", "wall_s", "user_s", "sys_s", "cpu_s", "cpu_pct_of_wall", "maxrss_mb", "exit"]
    with open(os.path.join(out, "results.csv"), "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["slicer"] + keys + ["layers", "filament_mm", "travel_mm", "out_bytes", "print_time"])
        for r in results["ours"]:
            w.writerow(["vectra-cli"] + [r.get(k) for k in keys] +
                       [r.get("layers"), round(r["filament_m"] * 1000, 1) if r.get("filament_m") else None,
                        None, r.get("vir_bytes"), r.get("total_time_s")])
        for r in results["prusa"]:
            w.writerow(["prusaslicer-2.9.2"] + [r.get(k) for k in keys] +
                       [r.get("layers"), r.get("ext_filament_mm"), r.get("travel_mm"),
                        r.get("gcode_bytes"), r.get("time_est_str")])
    print("DONE -> " + os.path.join(out, "results.csv"), flush=True)


if __name__ == "__main__":
    main()
