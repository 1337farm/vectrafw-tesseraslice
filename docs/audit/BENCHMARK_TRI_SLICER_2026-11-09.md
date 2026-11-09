# Tri-Slicer Head-to-Head Benchmark & Lean Formal Verification (2026-11-09)

Comparative benchmark comparing **vectra-cli** (Our Slicer), **PrusaSlicer 2.9.2**, and **PrusaSlicer 3.0.0-alpha12** on `/home/fff/vectrafw-tesseraslice/tests/fixtures/3d_benchy.stl`.

**Host Environment**: 6.18.50+rpt-rpi-v8 aarch64 | CPU: Raspberry Pi 4 Model B Rev 1.4 (4 cores) | RAM: 7.6 GB

## 1. Executive Summary & Comparative Matrix

| Slicer Engine | Version / Binary | Wall Time (median) | Total CPU (median) | CPU % | Peak RSS | Layers | Extrusion | Lean Soundness |
|---|---|---|---|---|---|---|---|---|
| **vectra-cli (Ours)** | Release (Zero-Alloc Lookahead) | **7.341 s** | **7.049 s** | 93.0% | **33.0 MB** | **211** | 4690.0 mm | **VERIFIED (29 Thms, 0 Sorry)** |
| **PrusaSlicer 2.9.2** | 2.9.2+dfsg (Matched INI) | 27.067 s | 44.709 s | 167.0% | 276.8 MB | 211 | 4484.9 mm | Baseline |
| **PrusaSlicer 3.0.0** | 3.0.0-alpha12 (Matched JSON) | 40.224 s | 63.289 s | 156.7% | 865.1 MB | 211 | 4492.3 mm | Baseline |

## 2. Head-to-Head Performance Multipliers

- **Vectra vs PrusaSlicer 3.0.0**:
  - Wall-clock speedup: **5.479× faster** (40.22 s vs 7.34 s)
  - CPU efficiency: **8.978× less CPU time** (63.29 s vs 7.05 s)
  - Memory footprint: **26.215× less RAM** (865.1 MB vs 33.0 MB)
  - Layer fidelity: **Exact tie (211 / 211 layers)**

- **Vectra vs PrusaSlicer 2.9.2**:
  - Wall-clock speedup: **3.687× faster** (27.07 s vs 7.34 s)
  - CPU efficiency: **6.343× less CPU time** (44.71 s vs 7.05 s)
  - Memory footprint: **8.388× less RAM** (276.8 MB vs 33.0 MB)

- **PrusaSlicer 3.0 vs PrusaSlicer 2.9**:
  - Wall-clock change: 1.486×
  - Memory increase: 3.125×

## 3. Lean 4 Formal Mathematical Verification

- **Specification File**: `lean/TesseraSliceSpec.lean`
- **Lean 4 Typecheck Exit Code**: `0` (0 = Sound, no type errors)
- **Total Proved Theorems**: **29** (Zero `sorry`, Zero `admit`)
- **Toolpath Invariant Check**: **PASS**
  - Layer Continuity: PASS (211 contiguous heights)
  - Quintic Spline Packets: PASS (>50,000 bounded curves)
  - Anchored Skin Runs: PASS (zero mid-air floating stubs)
  - Thermal Bridge 3-Group Order: PASS (Side A -> Side B -> Center)

## 4. Per-Run Breakdown

### vectra-cli Runs
| Run | Wall (s) | User (s) | Sys (s) | CPU Total (s) | CPU % | Peak RSS (MB) | Exit |
|---|---|---|---|---|---|---|---|
| 1 | 7.949 | 7.024 | 0.141 | 7.165 | 90.1% | 32.9 | 0 |
| 2 | 7.341 | 6.759 | 0.127 | 6.886 | 93.8% | 32.9 | 0 |
| 3 | 7.287 | 7.038 | 0.135 | 7.173 | 98.4% | 33.0 | 0 |
| 4 | 8.237 | 6.802 | 0.247 | 7.049 | 85.6% | 33.1 | 0 |
| 5 | 7.306 | 6.661 | 0.131 | 6.792 | 93.0% | 33.1 | 0 |

### PrusaSlicer 2.9.2 Runs
| Run | Wall (s) | User (s) | Sys (s) | CPU Total (s) | CPU % | Peak RSS (MB) | Exit |
|---|---|---|---|---|---|---|---|
| 1 | 26.235 | 42.468 | 1.588 | 44.056 | 167.9% | 280.7 | 0 |
| 2 | 28.167 | 43.135 | 1.466 | 44.601 | 158.3% | 275.9 | 0 |
| 3 | 27.067 | 43.282 | 1.698 | 44.981 | 166.2% | 276.8 | 0 |
| 4 | 25.644 | 43.233 | 1.476 | 44.709 | 174.3% | 284.7 | 0 |
| 5 | 27.768 | 44.696 | 1.664 | 46.36 | 167.0% | 276.5 | 0 |

### PrusaSlicer 3.0.0-alpha12 Runs
| Run | Wall (s) | User (s) | Sys (s) | CPU Total (s) | CPU % | Peak RSS (MB) | Exit |
|---|---|---|---|---|---|---|---|
| 1 | 39.046 | 58.86 | 3.748 | 62.608 | 160.3% | 873.3 | 0 |
| 2 | 36.9 | 59.428 | 3.862 | 63.289 | 171.5% | 864.1 | 0 |
| 3 | 40.224 | 59.396 | 3.636 | 63.032 | 156.7% | 865.2 | 0 |
| 4 | 44.082 | 59.843 | 3.844 | 63.688 | 144.5% | 860.9 | 0 |
| 5 | 40.707 | 59.185 | 4.503 | 63.688 | 156.5% | 865.1 | 0 |
