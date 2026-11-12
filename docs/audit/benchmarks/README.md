# Benchmark hosts (fingerprints + measurements)

Absolute slice times are only meaningful on the machine that produced them. A Pi 3B and a
KVM guest differ by an order of magnitude in both directions (memory bandwidth, cache, clock),
so "1.2 s vs 4.8 s" across two hosts proves nothing. This directory keeps the *identity* of
every machine we benchmark on next to the numbers it produced, so any comparison can be
reduced to one of three safe kinds:

| comparability | meaning | what you may compare |
| --- | --- | --- |
| `identical` | same `fingerprint_id` (same arch, CPU identity, cores, RAM, board) | absolute wall/CPU/RSS times, across runs and dates |
| `class` | same arch and core count, different chip | trends only (did it get faster?) |
| `none` | anything else | only per-host **ratios** (ours ÷ PrusaSlicer measured on the same host) |

The PrusaSlicer ratio is the one number that survives a host change, because both sides are
measured on the same box in the same run. Use absolute times to catch regressions on a known
host; use ratios to reason across hosts.

## Files

| file | what it is |
| --- | --- |
| `hosts.json` | the registry: one entry per `fingerprint_id`, with the raw probe evidence and every measurement recorded on that host |
| `../../scripts/bench_fingerprint.py` | the collector/upsert tool (no deps, no network) |
| `../bench_*/…` | the full per-host reports the measurements point back to |

`scripts/bench_vs_prusa.py` embeds the same fingerprint in every `summary.json`
(`env.host_fingerprint`, `env.fingerprint_id`) and writes `fingerprint.json` into the run
directory, so a report can never drift away from the machine that produced it.

## Recording a host (including the Raspberry Pi)

Copy the repo to the machine, build, then:

```bash
python3 scripts/bench_fingerprint.py --label "rpi3b-8gb"          # what is this machine, really?
python3 scripts/bench_vs_prusa.py --runs 5                        # or --ours-only --ours-binary PATH
python3 scripts/bench_fingerprint.py --label "rpi3b-8gb" \
    --registry docs/audit/benchmarks/hosts.json \
    --results /tmp/opencode/bench_vs_prusa/summary.json --compare
```

Then commit `hosts.json` (it is the shared artifact) and the report it references. `--compare`
prints how each already-registered host relates to this one.

Name the label after what the probe reports, not after the box's sticker: `/proc/device-tree/model`
is the authority on a Pi (a "3B" is 1 GiB — an 8 GiB board is a 4B/5 and will say so). The tool
records `board.device_tree_model` verbatim, so a mislabeled label is visible immediately.

## What is fingerprinted

* **Stable** (these form the id): `arch`, CPU vendor/family/model/stepping, model name, core
  count, `ram_total_bytes`, board model.
* **Volatile** (recorded, refreshed on every collection, never part of the id): kernel, OS,
  glibc, rustc/cargo, current/max clock, cpufreq governor, thermal zones, root-filesystem
  device + rotational flag, hypervisor vendor and detection.

`fingerprint_id` is `<arch>-<vendor>-<model>-<n>c[-vm]-<sha256[:12]>`. It is stable across
reboots, kernel upgrades and re-images, and changes when the hardware class changes.

Anything a probe cannot read (no `cpufreq` on a VM, no `DMI` without root, no thermal zone)
is `null` rather than an error, so the same script runs on a Pi Zero and on a CI runner.

## Current registry

Only one host so far — this Freebuff cloud VM:

```
x86_64-authenticamd-1901-2c-vm-757939d5e9fe   freebuff-cloud-kvm
  2 vCPU KVM guest, 3.82 GiB RAM, Ubuntu 24.04.5, kernel 6.1.102, glibc 2.39, rustc 1.99.1
  CPU model is masked by the hypervisor ("19/01" = family 25 / model 1, Zen3-class),
  L3 32 MiB shared, no cpufreq, no thermal zones
  3d_benchy.stl  vectra-cli (pre-tuning)     1.860 s / 1.859 s CPU / 15.3 MB
  3d_benchy.stl  vectra-cli (pre-tuning, A/B) 1.897 s
  3d_benchy.stl  vectra-cli (post-tuning)    1.199 s / 1.198 s CPU / 15.2 MB
  3d_benchy.stl  vectra-cli (post-tuning, A/B) 1.237 s
  3d_benchy.stl  PrusaSlicer 2.7.2           4.824 s / 8.596 s CPU / 133.4 MB
  dragon.stl     vectra-cli (post-tuning)    3.562 s / 3.561 s CPU / 21.4 MB
  dragon.stl     PrusaSlicer 2.7.2           6.607 s / 12.228 s CPU / 174.4 MB
```

Reports: `../bench_2026-11-12/`. Analysis: `../LEAN_ALGO_AUDIT_2026-11-12.md`.

Add one row per machine as it is measured; never average numbers from different
`fingerprint_id`s into a single figure.
