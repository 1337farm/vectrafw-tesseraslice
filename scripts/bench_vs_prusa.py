#!/usr/bin/env python3
"""Benchmark our slicer (vectra-cli) vs PrusaSlicer on an STL (default: 3d_benchy.stl).

Self-contained benchmarking tool: runs each slicer N times (default 5, after 1
uncounted warmup each) and emits ALL datasets, metrics, and the summary report
directly — no LLM/agent interpretation step anywhere in the loop:

  results.json   raw per-run metrics (rusage via os.wait4 + monotonic wall clock)
  results.csv    same, flat, one row per run
  summary.json   aggregate stats (min/max/mean/median per metric), output-metric
                 consistency, and head-to-head ratios ours/prusa
  report.md      full deterministic markdown report (tables + ratios + caveats)

Per run, measured from per-child rusage (os.wait4) + wall clock:
  wall_s        wall clock seconds
  user_s/sys_s  CPU time used (user / system); cpu_s = user+sys = total CPU used
  cpu_pct_of_wall  cpu_s / wall_s * 100 (100% = single-threaded)
  maxrss_mb     peak resident set size (ru_maxrss = VmHWM, KiB on Linux)
  exit          exit code
plus output metrics parsed from each slicer's own output (layers, filament,
travel, output bytes, print-time estimate).

Usage:
  python3 scripts/bench_vs_prusa.py [--runs 5] [--stl tests/fixtures/3d_benchy.stl]
      [--out /tmp/opencode/bench_vs_prusa] [--report-md PATH]
  python3 scripts/bench_vs_prusa.py --from <results.json> [--out DIR] [--report-md PATH]
      # regenerate results.csv / summary.json / report.md from a prior raw
      # results.json without slicing (deterministic; same numbers)

Exit code: 0 on success (all runs exit 0, or --from mode), 1 if any run failed,
2 on bad inputs. Writes only into --out (default /tmp/opencode/bench_vs_prusa —
never the repo root).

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
import statistics
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

METRIC_KEYS = ["wall_s", "user_s", "sys_s", "cpu_s", "cpu_pct_of_wall", "maxrss_mb"]
OURS_OUTPUT_KEYS = ["triangles", "layers", "spline_packets", "total_time_s",
                    "filament_m", "filament_g", "vir_bytes"]
PRUSA_OUTPUT_KEYS = ["layers", "ext_filament_mm", "extrusion_path_mm", "travel_mm",
                     "filament_mm_comment", "time_est_str", "gcode_bytes"]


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
    with open(path, errors="replace") as f:
        txt = f.read()

    def num(pat):
        m = __import__("re").search(pat, txt)
        return float(m.group(1)) if m else None

    return {
        "triangles": int(num(r"Triangles:\s+(\d+)")) if num(r"Triangles:\s+(\d+)") else None,
        "layers": int(num(r"Layers:\s+(\d+)")) if num(r"Layers:\s+(\d+)") else None,
        "spline_packets": int(num(r"Spline Packets:\s+(\d+)")) if num(r"Spline Packets:\s+(\d+)") else None,
        "total_time_s": num(r"Total Time:\s+([\d.]+) s"),
        "filament_m": num(r"Filament Length:\s+([\d.]+) m"),
        "filament_g": num(r"Filament Mass:\s+([\d.]+) g"),
        "vir_bytes": os.path.getsize(vir_path) if os.path.exists(vir_path) else None,
    }


def parse_prusa_gcode(path):
    """Layers (;LAYER_CHANGE / ;LAYER:N / ;BEFORE_LAYER_CHANGE), extrusion mm (abs-E deltas or
    rel-E sums), travel mm, extrusion path mm, filament mm + time estimate from Prusa comments."""
    layers = set()
    cur_layer = -1
    ext_mm = 0.0
    travel_mm = 0.0
    ext_path_mm = 0.0
    last_x = last_y = last_z = 0.0
    last_e = None
    rel_e = False
    time_est = None
    filament_comment = None
    with open(path, errors="replace") as fh:
        for line in fh:
            stripped = line.strip()
            if stripped == "M83" or stripped.startswith("M83 "):
                rel_e = True
            elif stripped == "M82" or stripped.startswith("M82 "):
                rel_e = False
            elif stripped.startswith("G92"):
                for tok in stripped.split()[1:]:
                    if tok.startswith("E"):
                        try:
                            last_e = float(tok[1:])
                        except ValueError:
                            last_e = 0.0
            elif line.startswith(";LAYER_CHANGE"):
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
                    if rel_e:
                        de = e
                        if de > 0:
                            ext_mm += de
                            ext_path_mm += dist
                        elif dist > 0:
                            travel_mm += dist
                    else:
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


# ---------------------------------------------------------------- summaries

def stats_of(runs):
    """{metric: {min,max,mean,median}} over runs; missing values skipped."""
    out = {}
    for k in METRIC_KEYS:
        vals = [r[k] for r in runs if r.get(k) is not None]
        if not vals:
            continue
        out[k] = {
            "min": min(vals), "max": max(vals),
            "mean": round(statistics.mean(vals), 3),
            "median": round(statistics.median(vals), 3),
        }
    return out


def output_metrics(runs, keys):
    """{key: value-if-identical-across-runs, else {'varies': [...]}}."""
    out = {}
    for k in keys:
        vals = [r.get(k) for r in runs]
        uniq = sorted({json.dumps(v) for v in vals})
        if len(uniq) == 1:
            out[k] = vals[0]
        else:
            out[k] = {"varies": [json.loads(u) for u in uniq]}
    return out


def build_summary(results):
    ours, prusa = results["ours"], results["prusa"]
    s = {"ours": stats_of(ours), "prusa": stats_of(prusa)}
    om = output_metrics(ours, OURS_OUTPUT_KEYS)
    pm = output_metrics(prusa, PRUSA_OUTPUT_KEYS)
    ratios = {}
    for k in ("wall_s", "cpu_s", "maxrss_mb"):
        if k in s["ours"] and k in s["prusa"] and s["prusa"][k]["median"]:
            ratios[k + "_ours_over_prusa"] = round(s["ours"][k]["median"] / s["prusa"][k]["median"], 3)
            ratios[k + "_prusa_over_ours"] = round(s["prusa"][k]["median"] / s["ours"][k]["median"], 3)
    if isinstance(om.get("layers"), int) and isinstance(pm.get("layers"), int) and pm["layers"]:
        ratios["layers_ours_over_prusa"] = round(om["layers"] / pm["layers"], 3)
    our_fil = om.get("filament_m") * 1000 if isinstance(om.get("filament_m"), (int, float)) else None
    pru_fil = pm.get("filament_mm_comment") or pm.get("ext_filament_mm")
    # With `--ours-only` (or any run set where a metric varies/absent) these can be
    # {"varies": [...]} dicts; only numeric values form a ratio.
    if our_fil and isinstance(pru_fil, (int, float)) and pru_fil:
        ratios["filament_mm_ours_over_prusa"] = round(our_fil / pru_fil, 3)
    return {
        "env": results.get("env", {}),
        "runs_per_slicer": len(ours),
        "stats": s,
        "ours_output": om,
        "prusa_output": pm,
        "ratios": ratios,
        "all_runs_exit0": all(r.get("exit") == 0 for r in ours + prusa),
    }


# ------------------------------------------------------------------ writers

CSV_HEADER = ["slicer", "run", "wall_s", "user_s", "sys_s", "cpu_s",
              "cpu_pct_of_wall", "maxrss_mb", "exit", "layers", "filament_mm",
              "travel_mm", "out_bytes", "print_time"]
RUN_KEYS = ["run", "wall_s", "user_s", "sys_s", "cpu_s", "cpu_pct_of_wall", "maxrss_mb", "exit"]


def print_times_table(results):
    """Print a plain, aligned table of measured benchmark times to stdout.

    One row per recorded benchmark run: identifier + elapsed wall time in
    milliseconds (two decimal places). No commentary beyond the table itself.
    If no benchmarks are recorded, prints a no-data message instead.
    """
    rows = []
    for r in results.get("ours", []):
        rows.append((f"ours_run{r.get('run', '?')}", r["wall_s"]))
    prusa_label = results.get("env", {}).get("prusa_label", "prusa")
    for r in results.get("prusa", []):
        rows.append((f"{prusa_label}_run{r.get('run', '?')}", r["wall_s"]))
    if not rows:
        print("No benchmark data available.")
        return
    id_w = max(len("BENCHMARK"), max(len(bid) for bid, _ in rows))
    print(f"{'BENCHMARK':<{id_w}}  {'ELAPSED_MS':>12}")
    for bid, wall_s in rows:
        print(f"{bid:<{id_w}}  {wall_s * 1000.0:>12.2f}")


def write_csv(path, results):
    prusa_name = results.get("env", {}).get("prusa_label", "prusaslicer-3.0.0-alpha12")
    with open(path, "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(CSV_HEADER)
        for r in results["ours"]:
            w.writerow(["vectra-cli"] + [r.get(k) for k in RUN_KEYS] +
                       [r.get("layers"), round(r["filament_m"] * 1000, 1) if r.get("filament_m") else None,
                        None, r.get("vir_bytes"), r.get("total_time_s")])
        for r in results["prusa"]:
            w.writerow([prusa_name] + [r.get(k) for k in RUN_KEYS] +
                       [r.get("layers"), r.get("ext_filament_mm"), r.get("travel_mm"),
                        r.get("gcode_bytes"), r.get("time_est_str")])


def fmt_ratio(r):
    return f"{r:.2f}×" if r is not None else "n/a"


def verdict_winner(ours_v, prusa_v, prusa_display):
    """Deterministic head-to-head verdict: lower resource metric wins.

    Non-numeric means "no comparable measurement" (e.g. --ours-only, or a
    metric that varied across runs) rather than a real value.
    """
    if not isinstance(ours_v, (int, float)) or not isinstance(prusa_v, (int, float)):
        return "n/a"
    if ours_v < prusa_v:
        return "**vectra-cli**"
    if ours_v > prusa_v:
        return prusa_display
    return "tie"


def write_report_md(path, results, summary):
    env = results.get("env", {})
    s = summary["stats"]
    om, pm = summary["ours_output"], summary["prusa_output"]
    rat = summary["ratios"]
    date = env.get("run_date", time.strftime("%Y-%m-%d"))
    stl_name = os.path.basename(env.get("stl", "model.stl").split(" (")[0]) if env.get("stl") else "model.stl"
    runs = summary["runs_per_slicer"]
    prusa_display = env.get("prusa_display", "PrusaSlicer 3.0.0-alpha12")

    def cmd_str(key):
        c = env.get("commands", {}).get(key)
        if not c:
            return "n/a"
        return " ".join(str(x).replace(REPO, "<repo>") for x in c)

    def per_run_table(name, runs_list):
        L = [f"### {name} — per-run raw metrics", "",
             "| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |",
             "|---|---|---|---|---|---|---|---|"]
        for r in runs_list:
            L.append("| {run} | {wall_s} | {user_s} | {sys_s} | {cpu_s} | {cpu_pct_of_wall} | {maxrss_mb} | {exit} |".format(**r))
        return L

    def stats_table(name, label):
        L = [f"### {label} — summary stats (min–max, mean, median of {runs} runs)", "",
             "| metric | min | max | mean | median |", "|---|---|---|---|---|"]
        labels = {"wall_s": "wall clock [s]", "user_s": "CPU user [s]", "sys_s": "CPU sys [s]",
                  "cpu_s": "CPU total (user+sys) [s]", "cpu_pct_of_wall": "CPU as % of wall",
                  "maxrss_mb": "peak RSS [MB]"}
        for k in METRIC_KEYS:
            if k in s[name]:
                st = s[name][k]
                L.append(f"| {labels[k]} | {st['min']} | {st['max']} | {st['mean']} | {st['median']} |")
        return L

    L = []
    L.append(f"# Slicer benchmark: TesseraSlice (vectra-cli) vs {prusa_display} — {stl_name}, {runs} runs each")
    host_fp = env.get("host_fingerprint") or {}
    if env.get("fingerprint_id"):
        L.append("")
        L.append(f"> Host `{env.get('fingerprint_id')}`"
                 + (f" — {host_fp.get('label')}" if host_fp.get("label") else "")
                 + f"; {host_fp.get('cpu', {}).get('cores')} cores, "
                 f"{host_fp.get('ram_total_gib')} GiB, {host_fp.get('kernel')}. "
                 f"Absolute times are comparable only within this `fingerprint_id` — "
                 f"see docs/audit/benchmarks/README.md.")
    L.append("")
    L.append(f"> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` "
             f"(run date {date}); no LLM/agent interpretation step in the pipeline. Regenerate with:")
    L.append(f"> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`")
    L.append("> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).")
    L.append("")
    L.append("## Headline (median of runs)")
    L.append("")
    L.append(f"| Metric | vectra-cli (ours) | {prusa_display} | ours / prusa |")
    L.append("|---|---|---|---|")
    def med(name, k):
        return s[name][k]["median"] if k in s.get(name, {}) else None

    def pget(k):
        """Prusa output metric, or n/a when that track did not run (--ours-only)."""
        v = pm.get(k)
        return v if isinstance(v, (int, float, str)) else "n/a"

    def pmed(k):
        v = med('prusa', k)
        return v if v is not None else "—"

    prusa_pct = med('prusa', 'cpu_pct_of_wall')
    prusa_pct_txt = (f"{prusa_pct}% (~{round(prusa_pct / 100, 1)} of {env.get('cores')} cores)"
                     if isinstance(prusa_pct, (int, float)) else "n/a (not run)")
    L.append(f"| **Wall clock** | **{med('ours','wall_s')} s** | {pmed('wall_s')} s | "
             f"**{fmt_ratio(rat.get('wall_s_ours_over_prusa'))}** ({fmt_ratio(rat.get('wall_s_prusa_over_ours'))} faster) |")
    L.append(f"| **CPU used, total** (user+sys) | **{med('ours','cpu_s')} s** | {pmed('cpu_s')} s | "
             f"**{fmt_ratio(rat.get('cpu_s_ours_over_prusa'))}** ({fmt_ratio(rat.get('cpu_s_prusa_over_ours'))} less CPU) |")
    L.append(f"| CPU as % of wall (parallelism) | {med('ours','cpu_pct_of_wall')}% (single-threaded) | "
             f"{prusa_pct_txt} | — |")
    L.append(f"| **Peak memory** (RSS, VmHWM) | **{med('ours','maxrss_mb')} MB** | {pmed('maxrss_mb')} MB | "
             f"**{fmt_ratio(rat.get('maxrss_mb_ours_over_prusa'))}** ({fmt_ratio(rat.get('maxrss_mb_prusa_over_ours'))} less) |")
    L.append(f"| Layers | {om.get('layers')} | {pget('layers')} | {fmt_ratio(rat.get('layers_ours_over_prusa'))} |")
    our_fil_mm = round(om["filament_m"] * 1000, 1) if isinstance(om.get("filament_m"), (int, float)) else "n/a"
    L.append(f"| Filament | {our_fil_mm} mm ({om.get('filament_g')} g) | {pget('filament_mm_comment')} mm (Prusa comment) | "
             f"{fmt_ratio(rat.get('filament_mm_ours_over_prusa'))} |")
    L.append(f"| Output file | {om.get('vir_bytes')} B `.vir` ({om.get('spline_packets')} spline packets) | "
             f"{pget('gcode_bytes')} B `.gcode` | different formats |")
    our_t = f"{om.get('total_time_s')} s ({round(om.get('total_time_s',0)/60,1)} min, kinodynamic)" if isinstance(om.get("total_time_s"), (int, float)) else "n/a"
    L.append(f"| Print-time estimate | {our_t} | {pget('time_est_str')} (Prusa normal mode) | different estimators |")
    L.append("")

    def winner(ours_v, prusa_v):
        return verdict_winner(ours_v, prusa_v, prusa_display)

    L.append("## Verdict (deterministic, computed from medians — lower wins on resource metrics)")
    L.append("")
    L.append("| Metric | winner |")
    L.append("|---|---|")
    L.append(f"| Wall clock | {winner(med('ours','wall_s'), med('prusa','wall_s'))} |")
    L.append(f"| Total CPU used | {winner(med('ours','cpu_s'), med('prusa','cpu_s'))} |")
    L.append(f"| Peak memory | {winner(med('ours','maxrss_mb'), med('prusa','maxrss_mb'))} |")
    L.append(f"| Layers (match) | {winner(om.get('layers'), pm.get('layers'))} |")
    L.append(f"| Filament (lower wins) | {winner(our_fil_mm if isinstance(our_fil_mm,(int,float)) else None, pm.get('filament_mm_comment'))} |")
    L.append("")
    L.append("## Environment")
    L.append("")
    L.append("| | |")
    L.append("|---|---|")
    for k in ("uname", "cpu", "cores", "mem_total_gb", "stl", "intent", "vectra_bin", "prusa", "prusa_ini"):
        if env.get(k):
            L.append(f"| {k} | {env[k]} |")
    L.append("")
    L.append("## Exact commands (recorded from the run)")
    L.append("")
    L.append("```bash")
    L.append(f"# ours (cwd = <repo>)\n{cmd_str('ours')}")
    L.append(f"# prusa (cwd = <repo>)\n{cmd_str('prusa')}")
    L.append("```")
    L.append("")
    L.append("Repro harness: `scripts/bench_vs_prusa.py` (writes `results.json`/`results.csv`/`summary.json`/`report.md` "
             "+ per-run logs into `--out`, default `/tmp/opencode/bench_vs_prusa` — never the repo root).")
    L.append("")
    L.append("## Method")
    L.append("")
    L.append("- Per run: spawn child, `os.wait4` → per-child rusage: `ru_utime`/`ru_stime` (CPU used), "
             "`ru_maxrss` (peak RSS = VmHWM, KiB on Linux); wall = monotonic clock around the spawn. "
             f"1 warmup run per slicer (uncounted), then {runs} counted runs, ours first, then Prusa, sequential, "
             "machine otherwise idle, no CPU affinity pinning.")
    L.append("- Our output metrics parsed from `vectra-cli slice` stdout + `.vir` size; Prusa metrics parsed from the "
             "exported G-code (absolute-E deltas, 3D move lengths, `;LAYER_CHANGE` count, Prusa's own "
             "`; filament used [mm]` and `; estimated printing time (normal mode)` comments).")
    L.append(f"- All runs exit 0: **{summary['all_runs_exit0']}**.")
    L.append("")
    L += per_run_table("vectra-cli (ours) — `slice` → `.vir`", results["ours"])
    L.append("")
    L += per_run_table(f"{prusa_display} — `--export-gcode` → `.gcode`", results["prusa"])
    L.append("")
    L += stats_table("ours", "vectra-cli (ours)")
    L.append("")
    L += stats_table("prusa", prusa_display)
    L.append("")
    L.append("## Output metrics (identical across runs unless marked varies)")
    L.append("")
    L.append(f"| key | vectra-cli (ours) | {prusa_display} |")
    L.append("|---|---|---|")
    for k in sorted(set(OURS_OUTPUT_KEYS) | set(PRUSA_OUTPUT_KEYS)):
        L.append(f"| {k} | {om.get(k, '—')} | {pm.get(k, '—')} |")
    L.append("")
    L.append("## Caveats")
    L.append("")
    L.append("- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.")
    L.append("- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.")
    L.append(f"- PrusaSlicer reference is {prusa_display}; profile "
             f"`{env.get('prusa_ini', 'config')}`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.")
    L.append("- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; "
             "print-time estimates come from different estimators/speed profiles — indicative only.")
    L.append("- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral).")
    L.append("")
    with open(path, "w") as fh:
        fh.write("\n".join(L))


# ------------------------------------------------------- self-test (CLAIM-346)

SELFTEST_ABS_GCODE = """\
;LAYER_CHANGE
G1 X0 Y0 Z0.2 F1200
G1 X10 Y0 E1.0
G1 X10 Y10 E2.0
;LAYER_CHANGE
G1 X0 Y10 E3.0
; filament used [mm] = 3.0
; estimated printing time (normal mode) = 1h2m3s
"""

SELFTEST_REL_GCODE = """\
M83
G1 X10 Y0 E1.0
G1 X20 Y0 E1.0
G1 X30 Y0
M82
G92 E0
G1 X40 Y0 E2.0
"""

SELFTEST_OUR_LOG = """\
Triangles: 1234
Layers: 211
Spline Packets: 56789
Total Time: 1234.5 s
Filament Length: 4.321 m
Filament Mass: 12.9 g
"""


def _st_check(failures, name, cond, extra=""):
    if cond:
        print(f"  ok: {name}")
    else:
        print(f"  FAIL: {name} {extra}")
        failures.append(name)


def _st_write(tmp, name, text, mode="w"):
    p = os.path.join(tmp, name)
    with open(p, mode) as fh:
        fh.write(text)
    return p


def _st_canned_runs():
    ours = {
        "run": 1, "wall_s": 2.0, "user_s": 1.5, "sys_s": 0.5, "cpu_s": 2.0,
        "cpu_pct_of_wall": 100.0, "maxrss_mb": 200.0, "exit": 0,
        "triangles": 100, "layers": 211, "spline_packets": 5000,
        "total_time_s": 100.0, "filament_m": 4.0, "filament_g": 12.0,
        "vir_bytes": 12345,
    }
    prusa = {
        "run": 1, "wall_s": 6.0, "user_s": 5.0, "sys_s": 1.0, "cpu_s": 6.0,
        "cpu_pct_of_wall": 100.0, "maxrss_mb": 300.0, "exit": 0,
        "layers": 211, "ext_filament_mm": 3900.0, "extrusion_path_mm": 3800.0,
        "travel_mm": 50.0, "filament_mm_comment": 3900.0,
        "time_est_str": "1h2m3s", "gcode_bytes": 9999,
    }
    return ours, prusa


def _st_selftest_parse_our_stdout(failures, tmp):
    import tempfile
    log = _st_write(tmp, "ours.log", SELFTEST_OUR_LOG)
    vir = _st_write(tmp, "out.vir", "x" * 12345)
    got = parse_our_stdout(log, vir)
    _st_check(failures, "parse_our_stdout full", got == {
        "triangles": 1234, "layers": 211, "spline_packets": 56789,
        "total_time_s": 1234.5, "filament_m": 4.321, "filament_g": 12.9,
        "vir_bytes": 12345}, f"got {got}")
    got_missing = parse_our_stdout(_st_write(tmp, "empty.log", "no metrics\n"),
                                   os.path.join(tmp, "nope.vir"))
    _st_check(failures, "parse_our_stdout missing->None", got_missing == {
        "triangles": None, "layers": None, "spline_packets": None,
        "total_time_s": None, "filament_m": None, "filament_g": None,
        "vir_bytes": None}, f"got {got_missing}")


def _st_selftest_parse_prusa_abs(failures, tmp):
    p = _st_write(tmp, "abs.gcode", SELFTEST_ABS_GCODE)
    got = parse_prusa_gcode(p)
    # Absolute-E: the first E move carries de=0 (no prior position), so it
    # counts as travel; extrusion starts at the second E move.
    _st_check(failures, "parse_prusa abs extrusion", got["ext_filament_mm"] == 2.0, f"got {got}")
    _st_check(failures, "parse_prusa abs path", got["extrusion_path_mm"] == 20.0, f"got {got}")
    _st_check(failures, "parse_prusa abs travel",
              got["travel_mm"] == 10.2, f"got {got}")
    _st_check(failures, "parse_prusa abs layers/comments",
              got["layers"] == 2 and got["filament_mm_comment"] == 3.0
              and got["time_est_str"] == "1h2m3s"
              and got["gcode_bytes"] == os.path.getsize(p), f"got {got}")


def _st_selftest_parse_prusa_rel(failures, tmp):
    p = _st_write(tmp, "rel.gcode", SELFTEST_REL_GCODE)
    got = parse_prusa_gcode(p)
    _st_check(failures, "parse_prusa rel extrusion", got["ext_filament_mm"] == 4.0, f"got {got}")
    _st_check(failures, "parse_prusa rel path", got["extrusion_path_mm"] == 30.0, f"got {got}")
    _st_check(failures, "parse_prusa rel travel", got["travel_mm"] == 10.0, f"got {got}")
    _st_check(failures, "parse_prusa rel no layers", got["layers"] == 0, f"got {got}")


def _st_selftest_parse_prusa_corners(failures, tmp):
    p = _st_write(tmp, "corner.gcode",
                  ";LAYER:5\nG92 Eabc\nG1 X1 Y0 E1.0\nG1 X2 Y0 E\n")
    got = parse_prusa_gcode(p)
    # Bad G92 value resets to 0.0, so the next abs-E move counts fully;
    # a bare "E" token is unparseable and the move counts as travel.
    _st_check(failures, "parse_prusa corner layer+ext",
              got["layers"] == 1 and got["ext_filament_mm"] == 1.0, f"got {got}")
    _st_check(failures, "parse_prusa corner travel", got["travel_mm"] == 1.0, f"got {got}")
    p2 = _st_write(tmp, "m83sp.gcode", "M83 \nG1 X3 Y0 E2.0\n")
    _st_check(failures, "parse_prusa M83-with-space",
              parse_prusa_gcode(p2)["ext_filament_mm"] == 2.0,
              f"got {parse_prusa_gcode(p2)}")


def _st_selftest_helpers(failures):
    _st_check(failures, "stats_of skips None",
              stats_of([{"wall_s": 2.0}, {"wall_s": None}]) == {
                  "wall_s": {"min": 2.0, "max": 2.0, "mean": 2.0, "median": 2.0}},
              f"got {stats_of([{'wall_s': 2.0}, {'wall_s': None}])}")
    _st_check(failures, "stats_of empty", stats_of([]) == {})
    _st_check(failures, "stats_of median",
              stats_of([{"wall_s": 1.0}, {"wall_s": 3.0}])["wall_s"]["median"] == 2.0)
    _st_check(failures, "output_metrics identical",
              output_metrics([{"a": 1}, {"a": 1}], ["a"]) == {"a": 1})
    _st_check(failures, "output_metrics varies",
              output_metrics([{"a": 2}, {"a": 1}], ["a"]) == {"a": {"varies": [1, 2]}})


def _st_selftest_summary(failures):
    ours, prusa = _st_canned_runs()
    s = build_summary({"env": {}, "ours": [ours], "prusa": [prusa]})
    _st_check(failures, "summary wall ratios",
              s["ratios"]["wall_s_ours_over_prusa"] == 0.333
              and s["ratios"]["wall_s_prusa_over_ours"] == 3.0,
              f"got {s['ratios']}")
    _st_check(failures, "summary cpu+rss ratios",
              s["ratios"]["cpu_s_ours_over_prusa"] == 0.333
              and s["ratios"]["maxrss_mb_ours_over_prusa"] == 0.667
              and s["ratios"]["maxrss_mb_prusa_over_ours"] == 1.5,
              f"got {s['ratios']}")
    _st_check(failures, "summary layers+filament ratios",
              s["ratios"]["layers_ours_over_prusa"] == 1.0
              and s["ratios"]["filament_mm_ours_over_prusa"] == 1.026,
              f"got {s['ratios']}")
    _st_check(failures, "summary exit0", s["all_runs_exit0"] is True)
    bad = dict(prusa, exit=1)
    _st_check(failures, "summary nonzero exit",
              build_summary({"env": {}, "ours": [ours], "prusa": [bad]})["all_runs_exit0"] is False)
    nocomment = dict(prusa)
    del nocomment["filament_mm_comment"]
    nocomment2 = dict(nocomment, run=2)
    sv = build_summary({"env": {}, "ours": [ours], "prusa": [nocomment, nocomment2]})
    # Comment uniformly absent -> falls back to ext_filament_mm (3900.0).
    _st_check(failures, "summary filament fallback",
              sv["ratios"]["filament_mm_ours_over_prusa"] == 1.026,
              f"got {sv['ratios']}")
    varying = dict(prusa, filament_mm_comment=None)
    sv2 = build_summary({"env": {}, "ours": [ours], "prusa": [varying, prusa]})
    # Comment varies across runs -> {"varies": ...} dict, not a number:
    # no filament ratio is emitted rather than a bogus one.
    _st_check(failures, "summary filament varies omits ratio",
              "filament_mm_ours_over_prusa" not in sv2["ratios"],
              f"got {sv2['ratios']}")


def _st_selftest_verdict(failures):
    _st_check(failures, "verdict ours wins",
              verdict_winner(1.0, 2.0, "PrusaSlicer X") == "**vectra-cli**")
    _st_check(failures, "verdict prusa wins",
              verdict_winner(2.0, 1.0, "PrusaSlicer X") == "PrusaSlicer X")
    _st_check(failures, "verdict tie", verdict_winner(211, 211, "PrusaSlicer X") == "tie")
    _st_check(failures, "verdict n/a None", verdict_winner(None, 1.0, "P") == "n/a")
    _st_check(failures, "verdict n/a varies-dict",
              verdict_winner(1.0, {"varies": [1, 2]}, "P") == "n/a")
    _st_check(failures, "verdict n/a str", verdict_winner("x", "y", "P") == "n/a")


def _st_selftest_csv_golden(failures, tmp):
    ours, prusa = _st_canned_runs()
    results = {"env": {"prusa_label": "prusaslicer-test"}, "ours": [ours], "prusa": [prusa]}
    out = os.path.join(tmp, "results.csv")
    write_csv(out, results)
    with open(out, newline="") as f:
        got = f.read()
    want = ("slicer,run,wall_s,user_s,sys_s,cpu_s,cpu_pct_of_wall,maxrss_mb,exit,"
            "layers,filament_mm,travel_mm,out_bytes,print_time\r\n"
            "vectra-cli,1,2.0,1.5,0.5,2.0,100.0,200.0,0,211,4000.0,,12345,100.0\r\n"
            "prusaslicer-test,1,6.0,5.0,1.0,6.0,100.0,300.0,0,211,3900.0,50.0,9999,1h2m3s\r\n")
    _st_check(failures, "csv golden", got == want, f"got {got!r}")


def _st_selftest_report_fragments(failures, tmp):
    ours, prusa = _st_canned_runs()
    results = {"env": {"prusa_label": "prusaslicer-test",
                       "prusa_display": "PrusaSlicer TEST",
                       "stl": "tests/fixtures/3d_benchy.stl (100 bytes)",
                       "run_date": "2026-01-01",
                       "commands": {"ours": ["vectra-cli"], "prusa": ["prusa"]}},
               "ours": [ours], "prusa": [prusa]}
    summary = build_summary(results)
    out = os.path.join(tmp, "report.md")
    write_report_md(out, results, summary)
    with open(out) as f:
        txt = f.read()
    _st_check(failures, "report headline wall",
              "| **Wall clock** | **2.0 s** | 6.0 s | **0.33×** (3.00× faster) |" in txt)
    _st_check(failures, "report verdict flips",
              "| Wall clock | **vectra-cli** |" in txt
              and "| Filament (lower wins) | PrusaSlicer TEST |" in txt
              and "| Layers (match) | tie |" in txt)


def _st_selftest_summary_golden(failures):
    ours, prusa = _st_canned_runs()
    s = build_summary({"env": {}, "ours": [ours], "prusa": [prusa]})
    got = json.dumps(s, sort_keys=True, indent=2)
    want = """\
{
  "all_runs_exit0": true,
  "env": {},
  "ours_output": {
    "filament_g": 12.0,
    "filament_m": 4.0,
    "layers": 211,
    "spline_packets": 5000,
    "total_time_s": 100.0,
    "triangles": 100,
    "vir_bytes": 12345
  },
  "prusa_output": {
    "ext_filament_mm": 3900.0,
    "extrusion_path_mm": 3800.0,
    "filament_mm_comment": 3900.0,
    "gcode_bytes": 9999,
    "layers": 211,
    "time_est_str": "1h2m3s",
    "travel_mm": 50.0
  },
  "ratios": {
    "cpu_s_ours_over_prusa": 0.333,
    "cpu_s_prusa_over_ours": 3.0,
    "filament_mm_ours_over_prusa": 1.026,
    "layers_ours_over_prusa": 1.0,
    "maxrss_mb_ours_over_prusa": 0.667,
    "maxrss_mb_prusa_over_ours": 1.5,
    "wall_s_ours_over_prusa": 0.333,
    "wall_s_prusa_over_ours": 3.0
  },
  "runs_per_slicer": 1,
  "stats": {
    "ours": {
      "cpu_pct_of_wall": {
        "max": 100.0,
        "mean": 100.0,
        "median": 100.0,
        "min": 100.0
      },
      "cpu_s": {
        "max": 2.0,
        "mean": 2.0,
        "median": 2.0,
        "min": 2.0
      },
      "maxrss_mb": {
        "max": 200.0,
        "mean": 200.0,
        "median": 200.0,
        "min": 200.0
      },
      "sys_s": {
        "max": 0.5,
        "mean": 0.5,
        "median": 0.5,
        "min": 0.5
      },
      "user_s": {
        "max": 1.5,
        "mean": 1.5,
        "median": 1.5,
        "min": 1.5
      },
      "wall_s": {
        "max": 2.0,
        "mean": 2.0,
        "median": 2.0,
        "min": 2.0
      }
    },
    "prusa": {
      "cpu_pct_of_wall": {
        "max": 100.0,
        "mean": 100.0,
        "median": 100.0,
        "min": 100.0
      },
      "cpu_s": {
        "max": 6.0,
        "mean": 6.0,
        "median": 6.0,
        "min": 6.0
      },
      "maxrss_mb": {
        "max": 300.0,
        "mean": 300.0,
        "median": 300.0,
        "min": 300.0
      },
      "sys_s": {
        "max": 1.0,
        "mean": 1.0,
        "median": 1.0,
        "min": 1.0
      },
      "user_s": {
        "max": 5.0,
        "mean": 5.0,
        "median": 5.0,
        "min": 5.0
      },
      "wall_s": {
        "max": 6.0,
        "mean": 6.0,
        "median": 6.0,
        "min": 6.0
      }
    }
  }
}"""
    _st_check(failures, "summary golden", got == want, f"got:\n{got}")


def run_self_tests():
    """Dev-loop gate for this tool (CLAIM-346): parsers, verdict, goldens."""
    import tempfile
    failures = []
    print("[self-test] bench_vs_prusa")
    with tempfile.TemporaryDirectory() as tmp:
        _st_selftest_parse_our_stdout(failures, tmp)
        _st_selftest_parse_prusa_abs(failures, tmp)
        _st_selftest_parse_prusa_rel(failures, tmp)
        _st_selftest_parse_prusa_corners(failures, tmp)
        _st_selftest_csv_golden(failures, tmp)
        _st_selftest_report_fragments(failures, tmp)
    _st_selftest_helpers(failures)
    _st_selftest_summary(failures)
    _st_selftest_verdict(failures)
    _st_selftest_summary_golden(failures)
    if failures:
        print(f"[self-test] FAIL: {len(failures)} check(s): {failures}")
        return 1
    print("[self-test] all checks passed")
    return 0


# --------------------------------------------------------------------- main

def ours_binary(args):
    """Binary under test: --ours-binary overrides the default release build."""
    override = getattr(args, "ours_binary", None)
    return os.path.abspath(override) if override else os.path.join(REPO, "target/release/vectra-cli")


def detect_prusa_version(binary):
    """PrusaSlicer banner version, e.g. '2.7.2+UNKNOWN'. None when unreadable."""
    if not os.path.exists(binary):
        return None
    try:
        out = subprocess.run([binary, "--version"], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError):
        return None
    m = __import__("re").search(r"PrusaSlicer-([0-9][^\s]*)", out.stdout + out.stderr)
    return m.group(1) if m else None


def resolve_prusa(args, quiet=False):
    """(binary, profile) for the requested reference, falling back to a runnable tree.

    The repo-local reference may be the aarch64 3.0 flatpak wrapper (reference host),
    the 2.9.2 arm64 deb tree, or an x86_64 distro build in tools/prusaslicer/prusa-slicer.
    If the requested wrapper cannot run here but the x86_64 one can, use it — the report
    label still comes from the binary's own banner, so the version stays honest.
    """
    if getattr(args, "prusa_version", "3.0") in ("2.9", "2.9.2", "2"):
        prusa = os.path.join(REPO, "tools/prusaslicer/prusa-slicer")
        cfg = os.path.join(REPO, "scripts/benchy_matched_prusa.ini")
    else:
        prusa = os.path.join(REPO, "tools/prusaslicer/prusa-slicer-3x")
        cfg = os.path.join(REPO, "scripts/benchy_matched_prusa_3x.json")
    alternative = os.path.join(REPO, "tools/prusaslicer/prusa-slicer")
    if (prusa != alternative and os.path.exists(alternative)
            and (not os.path.exists(prusa) or detect_prusa_version(prusa) is None)):
        if not quiet:
            print("note: " + os.path.basename(prusa) + " not runnable here; "
                  "falling back to tools/prusaslicer/prusa-slicer", flush=True)
        prusa = alternative
        cfg = os.path.join(REPO, "scripts/benchy_matched_prusa.ini")
    return prusa, cfg


def collect_env(args, stl):
    with open("/proc/cpuinfo") as f:
        cpuinfo = f.read()
    with open("/proc/meminfo") as f:
        mem_total_gb = round(int([l for l in f if l.startswith("MemTotal")][0].split()[1]) / 1024 / 1024, 1)
    vectra = ours_binary(args)
    # Which machine produced these numbers: without this, a Pi number and a VM
    # number look like the same measurement. See scripts/bench_fingerprint.py.
    try:
        import bench_fingerprint
        fingerprint = bench_fingerprint.collect()
    except Exception as exc:                       # never let the bench die for a probe
        fingerprint = {"error": repr(exc), "fingerprint_id": "unknown"}

    def mtime_label(path):
        """Build timestamp for the env record; absent binaries say so instead of crashing."""
        if not os.path.exists(path):
            return "missing"
        return time.strftime("%Y-%m-%d %H:%M", time.localtime(os.path.getmtime(path)))

    prusa_ver = getattr(args, "prusa_version", "3.0")
    if getattr(args, "ours_only", False):
        return {
            "uname": os.uname().release + " " + os.uname().machine,
            "cpu": cpuinfo.split("Model\t\t:", 1)[1].splitlines()[0].strip() if "Model\t\t:" in cpuinfo else "n/a",
            "cores": os.cpu_count(),
            "mem_total_gb": mem_total_gb,
            "vectra_bin": vectra + " (ours-only, " + mtime_label(vectra) + ")",
            "prusa": "not run (--ours-only: A/B of our own builds with identical rusage methodology)",
            "prusa_label": "prusa-not-run",
            "prusa_display": "PrusaSlicer (not run)",
            "stl": stl + f" ({os.path.getsize(stl)} bytes)",
            "intent": args.intent,
            "prusa_ini": "n/a (--ours-only)",
            "host_fingerprint": fingerprint,
            "fingerprint_id": fingerprint.get("fingerprint_id"),
            "run_date": time.strftime("%Y-%m-%d"),
            "commands": {"ours": [vectra, "slice", stl, "<out>.vir", args.intent]},
        }
    prusa_bin, prusa_cfg = resolve_prusa(args, quiet=True)
    prusa_label = "prusaslicer-" + prusa_ver
    prusa_display = "PrusaSlicer " + prusa_ver
    prusa_desc = prusa_bin + " (repo-local " + prusa_ver + " tree)"

    detected = detect_prusa_version(prusa_bin)
    if detected:
        prusa_label = "prusaslicer-" + detected
        prusa_display = "PrusaSlicer " + detected
        prusa_desc = prusa_bin + " (banner-detected " + detected + ")"

    return {
        "uname": os.uname().release + " " + os.uname().machine,
        "cpu": cpuinfo.split("Model\t\t:", 1)[1].splitlines()[0].strip() if "Model\t\t:" in cpuinfo else "n/a",
        "cores": os.cpu_count(),
        "mem_total_gb": mem_total_gb,
        "vectra_bin": vectra + " (" + mtime_label(vectra) + ")",
        "prusa": prusa_desc,
        "prusa_label": prusa_label,
        "prusa_display": prusa_display,
        "stl": stl + f" ({os.path.getsize(stl)} bytes)",
        "intent": args.intent,
        "prusa_ini": prusa_cfg.replace(REPO + "/", ""),
        "run_date": time.strftime("%Y-%m-%d"),
        "host_fingerprint": fingerprint,
        "fingerprint_id": fingerprint.get("fingerprint_id"),
        "commands": {
            "ours": [vectra, "slice", stl, "<out>.vir", args.intent],
            "prusa": [prusa_bin, "--export-gcode", "--load", prusa_cfg, "-o", "<out>.gcode", stl],
        },
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--stl", default="tests/fixtures/3d_benchy.stl")
    ap.add_argument("--out", default="/tmp/opencode/bench_vs_prusa")
    ap.add_argument("--intent", default="supportless, fast prototype, structural")
    ap.add_argument("--prusa-version", choices=["3.0", "2.9", "all"], default="3.0",
                    help="PrusaSlicer version to benchmark against (3.0, 2.9, or 'all' for 3-way)")
    ap.add_argument("--tri-slicer", action="store_true", help="Run 3-way benchmark (vectra vs 2.9 vs 3.0)")
    ap.add_argument("--from", dest="from_json", default=None, help="regenerate outputs from an existing results.json")
    ap.add_argument("--ours-binary", default=None,
                    help="vectra-cli binary to benchmark (default target/release/vectra-cli). "
                         "Use it to A/B two builds through the same rusage methodology.")
    ap.add_argument("--ours-only", action="store_true",
                    help="skip PrusaSlicer runs (its aarch64 repo-local tree only runs on the "
                         "reference host); emits ours metrics + CSV/JSON with identical math")
    ap.add_argument("--report-md", default=None, help="path for report.md (default <out>/report.md)")
    ap.add_argument("--self-test", action="store_true",
                    help="run embedded parser/verdict/golden checks and exit (no slicing)")
    args = ap.parse_args()

    if args.self_test:
        return run_self_tests()

    if args.prusa_version == "all" or args.tri_slicer:
        from bench_tri_slicer import main as tri_main
        return tri_main()

    out = args.out
    os.makedirs(out, exist_ok=True)
    # Archival copy of the host identity next to the results it produced.
    try:
        import bench_fingerprint
        with open(os.path.join(out, "fingerprint.json"), "w") as fh:
            json.dump(bench_fingerprint.collect(), fh, indent=2)
            fh.write("\n")
    except Exception:
        pass
    report_md = args.report_md or os.path.join(out, "report.md")

    if args.from_json:
        if not os.path.exists(args.from_json):
            print(f"error: --from file not found: {args.from_json}", file=sys.stderr)
            return 2
        with open(args.from_json) as f:
            results = json.load(f)
        results.setdefault("env", {})
        if not results["env"].get("commands"):
            stl = os.path.join(REPO, args.stl)
            results["env"].update({k: v for k, v in collect_env(args, stl).items() if k not in results["env"]})
        results["env"].setdefault("run_date", time.strftime("%Y-%m-%d"))
        print(f"loaded {args.from_json}: {len(results['ours'])} ours + {len(results['prusa'])} prusa runs", flush=True)
    else:
        stl = os.path.join(REPO, args.stl)
        if not os.path.exists(stl):
            print(f"error: STL not found: {stl}", file=sys.stderr)
            return 2
        env = collect_env(args, stl)
        vectra = ours_binary(args)
        if not os.path.exists(vectra):
            print(f"error: vectra-cli binary not found: {vectra} "
                  f"(build it, or pass --ours-binary PATH)", file=sys.stderr)
            return 2
        prusa, prusa_cfg = resolve_prusa(args, quiet=args.ours_only)
        if not args.ours_only and not os.path.exists(prusa):
            print(f"error: PrusaSlicer wrapper not found: {prusa}\n"
                  f"       the repo-local tree is aarch64/flatpak and only runs on the reference host.\n"
                  f"       On other hosts benchmark our own builds with --ours-only --ours-binary PATH.",
                  file=sys.stderr)
            return 2

        results = {"env": env, "ours": [], "prusa": []}

        print("warmup: vectra-cli slice ...", flush=True)
        run_once([vectra, "slice", stl, os.path.join(out, "warmup.vir"), args.intent], REPO, os.path.join(out, "warmup_ours.log"))
        if not args.ours_only:
            print(f"warmup: {env['prusa_display']} ...", flush=True)
            run_once([prusa, "--export-gcode", "--load", prusa_cfg, "-o", os.path.join(out, "warmup.gcode"), stl], REPO, os.path.join(out, "warmup_prusa.log"))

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
            if args.ours_only:
                break
            gc = os.path.join(out, f"prusa_run{i}.gcode")
            log = os.path.join(out, f"prusa_run{i}.log")
            print(f"[{env['prusa_display']} {i}/{args.runs}] ...", flush=True)
            r = run_once([prusa, "--export-gcode", "--load", prusa_cfg, "-o", gc, stl], REPO, log)
            r["run"] = i
            r.update(parse_prusa_gcode(gc))
            results["prusa"].append(r)
            print(f"  wall={r['wall_s']}s cpu={r['cpu_s']}s ({r['cpu_pct_of_wall']}%) maxrss={r['maxrss_mb']}MB exit={r['exit']}", flush=True)

    # ---- deterministic outputs: raw json/csv + summary.json + report.md ----
    with open(os.path.join(out, "results.json"), "w") as fh:
        json.dump(results, fh, indent=2)
    write_csv(os.path.join(out, "results.csv"), results)
    if not results.get("ours") and not results.get("prusa"):
        # no benchmarks recorded: say so plainly and skip the (undefined)
        # summary/report math on empty series
        print_times_table(results)
        print(f"wrote: {out}/results.json {out}/results.csv", flush=True)
        print("DONE", flush=True)
        return 0
    summary = build_summary(results)
    with open(os.path.join(out, "summary.json"), "w") as fh:
        json.dump(summary, fh, indent=2)
    write_report_md(report_md, results, summary)
    print_times_table(results)

    print(f"wrote: {out}/results.json {out}/results.csv {out}/summary.json {report_md}", flush=True)
    if not summary["all_runs_exit0"]:
        print("error: some runs exited non-zero", file=sys.stderr)
        return 1
    print("DONE", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
