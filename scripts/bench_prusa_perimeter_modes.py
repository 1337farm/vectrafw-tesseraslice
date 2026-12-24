#!/usr/bin/env python3
"""PrusaSlicer perimeter-mode performance comparison (Arachne vs classic).

Runs the repo-local PrusaSlicer 2.9.2 (tools/prusaslicer/prusa-slicer) on the
same model (tests/fixtures/3d_benchy.stl) with the same matched profile
(scripts/benchy_matched_prusa.ini: 0.228 mm layers, 215 C PLA, bed 60, 4
perimeters, 20% gyroid), changing ONLY:

  A "arachne"          : perimeter_generator = arachne
  B "classic"          : perimeter_generator = classic (matched baseline)
  C "classic+speed"    : classic + faster slicing knobs known to speed up
                         slicing: layer_height 0.30 mm, travel_speed 300,
                         travel_acceleration 8000, perimeter_acceleration 4000,
                         avoid_crossing_perimeters = 1 (fewer travel moves)

Each config: 1 uncounted warmup + N timed runs; wall time + rusage captured per
run; exit codes and stderr tails recorded (errors/crashes documented).
Outputs: results.json / results.csv / report.md in --out (default
/tmp/opencode/prusa_perf).

Usage: python3 scripts/bench_prusa_perimeter_modes.py [--runs 5] [--out DIR]
"""
import argparse, csv, json, os, statistics, subprocess, sys, time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PRUSA = os.path.join(REPO, "tools/prusaslicer/prusa-slicer")
BASE_INI = os.path.join(REPO, "scripts/benchy_matched_prusa.ini")
STL = os.path.join(REPO, "tests/fixtures/3d_benchy.stl")

CONFIGS = {
    "arachne": {"perimeter_generator": "arachne"},
    "classic": {"perimeter_generator": "classic"},
    "classic+speed": {
        "perimeter_generator": "classic",
        "layer_height": "0.30",
        "first_layer_height": "0.30",
        "travel_speed": "300",
        "travel_acceleration": "8000",
        "perimeter_acceleration": "4000",
        "external_perimeter_acceleration": "4000",
        "infill_acceleration": "4000",
        "first_layer_acceleration": "2000",
        "avoid_crossing_perimeters": "1",
    },
}


def make_ini(out_dir, name, overrides):
    with open(BASE_INI) as f:
        base = f.read().splitlines()
    seen = set()
    lines = []
    for l in base:
        key = l.split("=", 1)[0].strip() if "=" in l else None
        if key in overrides:
            lines.append(f"{key} = {overrides[key]}")
            seen.add(key)
        else:
            lines.append(l)
    for k, v in overrides.items():
        if k not in seen:
            lines.append(f"{k} = {v}")
    path = os.path.join(out_dir, f"prusa_{name}.ini")
    with open(path, "w") as f:
        f.write("\n".join(lines) + "\n")
    return path


def run_once(cmd, log_path):
    t0 = time.monotonic()
    with open(log_path, "w") as log:
        p = subprocess.Popen(cmd, cwd=REPO, stdout=log, stderr=subprocess.STDOUT)
        _, status, ru = os.wait4(p.pid, 0)
    wall = time.monotonic() - t0
    return {
        "wall_s": round(wall, 3),
        "exit": os.waitstatus_to_exitcode(status),
        "maxrss_mb": round(ru.ru_maxrss / 1024.0, 1),
        "user_s": round(ru.ru_utime, 3),
        "sys_s": round(ru.ru_stime, 3),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--out", default="/tmp/opencode/prusa_perf")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)

    results = {}
    for name, overrides in CONFIGS.items():
        ini = make_ini(args.out, name, overrides)
        out_gcode = os.path.join(args.out, f"{name}.gcode")
        cmd = [PRUSA, "--export-gcode", "--load", ini, "-o", out_gcode, STL]
        # warmup (uncounted)
        w = run_once(cmd, os.path.join(args.out, f"warmup_{name}.log"))
        runs = []
        for i in range(args.runs):
            r = run_once(cmd, os.path.join(args.out, f"run_{name}_{i}.log"))
            r["run"] = i + 1
            runs.append(r)
        walls = [r["wall_s"] for r in runs if r["exit"] == 0]
        results[name] = {
            "config": overrides,
            "warmup": w,
            "runs": runs,
            "ok_runs": len(walls),
            "errors": [r for r in runs if r["exit"] != 0],
            "wall_min_s": min(walls) if walls else None,
            "wall_median_s": round(statistics.median(walls), 3) if walls else None,
            "wall_mean_s": round(statistics.mean(walls), 3) if walls else None,
            "maxrss_mb": max(r["maxrss_mb"] for r in runs),
            "gcode_bytes": os.path.getsize(out_gcode) if os.path.isfile(out_gcode) else None,
        }
        print(f"{name}: ok={len(walls)}/{args.runs} min={results[name]['wall_min_s']}s "
              f"median={results[name]['wall_median_s']}s errors={len(results[name]['errors'])}", flush=True)

    # summary
    ok = {k: v for k, v in results.items() if v["wall_min_s"]}
    best = min(ok, key=lambda k: ok[k]["wall_min_s"]) if ok else None
    summary = {
        "model": os.path.relpath(STL, REPO),
        "slicer": "PrusaSlicer 2.9.2 (repo-local tools/prusaslicer)",
        "base_profile": os.path.relpath(BASE_INI, REPO),
        "runs_per_config": args.runs,
        "results": results,
        "best_config": best,
        "best_wall_min_s": ok[best]["wall_min_s"] if best else None,
        "classic_vs_arachne_ratio_min": (
            round(ok["classic"]["wall_min_s"] / ok["arachne"]["wall_min_s"], 3)
            if "classic" in ok and "arachne" in ok else None),
        "speed_gain_vs_classic_min_pct": (
            round(100 * (1 - ok["classic+speed"]["wall_min_s"] / ok["classic"]["wall_min_s"]), 1)
            if "classic+speed" in ok and "classic" in ok else None),
    }
    with open(os.path.join(args.out, "results.json"), "w") as f:
        json.dump(summary, f, indent=1)
    with open(os.path.join(args.out, "results.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["config", "run", "wall_s", "exit", "maxrss_mb", "user_s", "sys_s"])
        for name, r in results.items():
            for run in r["runs"]:
                w.writerow([name, run["run"], run["wall_s"], run["exit"], run["maxrss_mb"], run["user_s"], run["sys_s"]])

    lines = [
        "# PrusaSlicer perimeter-mode comparison — " + time.strftime("%Y-%m-%d %H:%M:%S"),
        "",
        f"Model: `{os.path.relpath(STL, REPO)}` · Slicer: PrusaSlicer 2.9.2 repo-local · Profile: matched benchy ini · Runs/config: {args.runs} (+1 warmup) · Same host/material/params except listed overrides",
        "",
        "| Config | Overrides | ok runs | wall min (s) | wall median (s) | maxrss MB | errors | gcode bytes |",
        "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for name, r in results.items():
        ov = ", ".join(f"{k}={v}" for k, v in r["config"].items())
        lines.append(f"| {name} | {ov} | {r['ok_runs']}/{args.runs} | {r['wall_min_s']} | {r['wall_median_s']} | {r['maxrss_mb']} | {len(r['errors'])} | {r['gcode_bytes']} |")
    lines += [
        "",
        f"**Best: `{best}` at {summary['best_wall_min_s']} s (min).**",
        f"classic/arachne min ratio: {summary['classic_vs_arachne_ratio_min']} ( <1 means classic faster)",
        f"classic+speed vs classic: {summary['speed_gain_vs_classic_min_pct']}% faster (min-of-N)",
        "",
        "Errors/crashes: " + (json.dumps({k: [e['exit'] for e in v['errors']] for k, v in results.items() if v['errors']}) if any(v['errors'] for v in results.values()) else "none"),
    ]
    with open(os.path.join(args.out, "report.md"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print("REPORT:", os.path.join(args.out, "report.md"), flush=True)
    print(json.dumps({k: v["wall_min_s"] for k, v in results.items()}, indent=1), flush=True)


if __name__ == "__main__":
    sys.exit(main())
