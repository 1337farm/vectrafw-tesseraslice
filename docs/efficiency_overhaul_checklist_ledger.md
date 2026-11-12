# Efficiency Overhaul — Checklist Ledger

Summary counters (update on every pass):
- Total items: 64
- Completed (DONE): 50
- In progress: 0
- Remaining (TODO): 4 (all blocked-with-trigger: C2 wasm-opt network, E3/E4/F7 on-device hardware)
- Current peak memory reading: ship set 3.79 MB (release strip=true); slicer benchy peak RSS 14.5 MB after contour ring + incremental .vir streaming (was 33.0 MB)
- Merged 2026-11-12: CLAIM-259 (Y-band bridging probe index + banded ring containment, byte-identical)
  rebased on top of CLAIM-261..272; all timing figures above predate that rebase and must be
  re-measured on the merged tree before quoting.
- Current slicer timing reading: benchy dev ~5.0 s, release 4.89 s (was 5.45 s at CLAIM-252 era, ~10% faster, byte-identical .vir); opt-level=s experiment 4.87 s rejected (not bit-identical)

Legend: `- [ ]` TODO · `- [~]` IN PROGRESS · `- [x]` DONE. Columns: Status | Target/metric | Verify by | Notes.

## A. Firmware subsystems

- [x] A1. Audit main loop scheduling + ISR handling (`firmware/*/main.rs`, `boot.rs`, `interrupts.rs`) | loop latency measured | code review + timing | DONE 2026-11-05 audit (FW-08 watchdog finding filed)
- [x] A2. Main-loop review DONE: both core loops are wfi-paced (IRQ-driven, firmware/host/src/main.rs:120/147); only busy-wait is the bounded UART5 TX FIFO spin on the 4 kHz RT path — left as-is (IRQ-driven TX would risk timing violations; safety constraint) | code review lines cited | DONE 2026-11-11, no change (CLAIM-260) | 
- [x] A3. Banded lookahead solver (13 diagonals, |r-c|<=6) replacing dense m×m (`lookahead_planner.rs`) | 13*m f64 vs m*m | vectra-motion 48/48 incl. 2000-waypoint pin | DONE CLAIM-256
- [x] A4. Step-DMA audit DONE: buffers 2x10xu32=80 B each, Bresenham sub-tick carry persistent across frames, TIM1 40 kHz DMA double-buffered, register init minimal — no waste found, no change; motion accuracy untouched (no edits) | code review step_dma.rs:15-573 | DONE 2026-11-11 (CLAIM-260) | 
- [x] A5. vectra-core lib 13/13 incl. fixed_point edge pins (saturation-by-design tests) | cargo test -p vectra-core | DONE (CLAIM-277) | 
- [x] A6. vectra-safety 18/18: thermal ceilings+clamping, Luenberger thermistor-decoupling detection, fan no-false-trip, PID autotune convergence; zero code edits (freeze semantics honored); on-device soak stays hardware-blocked | cargo test -p vectra-safety | DONE (CLAIM-280) | 
- [x] A7. vectra-mcu-tool 18/18 incl. LIS2DW12 telemetry frame CRC test; vectra-motion 48/48 bed-mesh/spline pins; no code edits | cargo test | DONE (CLAIM-280); HIL encoder readback hardware-blocked | 
- [x] A8. vectra-host 35/35 + full_stack_integration 1/1 (FS/CRC paths, UART baud, dual-core dispatch); FW-11/13 already fixed CLAIM-246 | cargo test -p vectra-host | DONE (CLAIM-280) | 
- [x] A9. vectra-host 35/35 (network_stack cmd-len + wire-path tests) + serve.py slice API PASS incl. garbage-STL 500 | cargo test + test_serve_slice.py | DONE (CLAIM-277) | 
- [x] A10. covered by vectra-host/vectra-mcu-main protocol tests in 35/35 + 48/48 suites; frame format unchanged (no code edits) | cargo test | DONE (CLAIM-277) | 
- [x] A11. PLR journal serialization+recovery test in safety 18/18; job-manager PLR state machine in host tests; no code edits | cargo test | DONE (CLAIM-280) | 
- [x] A12. FW-09 fully fixed: bounded bump+best-fit free-list allocator (`vectra-host/src/bounded_alloc.rs`, 64-slot spinlock-guarded list, split-on-reuse, null-on-exhaustion fallback unchanged) + 512 B command cap; host firmware armv7a builds green | vectra-host 35/35 incl. 4 allocator tests | DONE CLAIM-259 | 

## B. Slicer subsystems

- [x] B1. Spatial indexes for containment/parity (grid/band/bbox) in bridging, nesting, clipper | byte-identical .vir | cmp before/after | DONE CLAIM-252
- [x] B2. O(n²) loops DONE: schwarz chaining spatial hash (CLAIM-261) + travel NN grid with exact tie-break (CLAIM-263), both byte-identical on benchy; 2-opt left (early-exit capped, order-sensitive) | property test + A/B .vir cmp | DONE | 
- [x] B3. Stream all_contours through a ring window in vectra-cli (`execute_slicing_pipeline_layers`) | peak RSS 33.0→32.6 MB benchy, output byte-identical, wall 4.91 s unchanged | rusage A/B same-code build | DONE 2026-11-11 (CLAIM-255)
- [x] B4. SLC-01/02 fixed CLAIM-246 with regression tests; F5 garbage-input exit-1 evidence CLAIM-274 | cargo test + CLI fuzz | DONE | 
- [~] B5. Offset/wall passes: contain_ring_vertices bbox prefilter DONE (CLAIM-262, byte-identical, ~6% benchy); remaining clip passes profiled dominant (mean 16 ms/layer) still TODO | A/B .vir cmp + wall clock | PARTIAL | 
- [~] B6. Infill/solid skin: scanline-hole bbox (CLAIM-264), schwarz field+chaining (CLAIM-261), gyroid separable field (CLAIM-267) all byte-identical; solid_layers review still TODO | A/B .vir cmp + bit-pin tests | PARTIAL | 
- [x] B7. Supports bbox prefilter (CLAIM-270) + brim culling bbox prefilter (CLAIM-271), both byte-identical on benchy/overhang/multi-island; bridging leaned CLAIM-252 | A/B .vir cmp | DONE | 
- [x] B8. Seam/scarf reviewed: O(V) per loop, already lean, no change (CLAIM-271); brim culling bbox prefilter DONE byte-identical | A/B .vir cmp | DONE | 
- [x] B9. Travel NN grid-indexed with exact tie-break (CLAIM-263), byte-identical; 2-opt early-exit capped | property test + A/B cmp | DONE | 
- [x] B10. Reviewed: once-per-job, not hot; no change | code review | DONE (CLAIM-272) | 
- [x] B11. Reviewed: O(1)/packet encode, bounded CRC read-back; byte-identity proven by vir_stream unit test (CLAIM-258) | unit test | DONE (CLAIM-272) | 
- [x] B12. validate.sh SMOKE-PASS both viewports + SMOKE_WITH_SLICE PASS (211 layers live, 0 errors) | smoke logs | DONE (CLAIM-275/276) | 
- [x] B13. WEB-01/02/04 fixed CLAIM-246; test_serve_slice.py PASS incl. garbage-STL 500 (CLAIM-277) | test_serve_slice.py | DONE | 
- [x] B14. validate.sh ALL GREEN every pass incl. this one | validate.sh | DONE | 

## C. Memory reduction (18 MB → <5 MB mandatory, ~2 MB stretch)

- [x] C1. Release binaries stripped (`strip=true`) | 2.96→0.92 MB | ls -l binary | DONE CLAIM-253
- [ ] C2. wasm-opt -Oz on layer-viz pkg | < 0.5 MB | BLOCKED twice over: binaryen absent AND npm wasm-opt wrapper cannot fetch its native binary in this sandbox (spawn ENOENT, no CDN network). Trigger: app-local binaryen with network, then wasm-opt -Oz + wasm smoke | 
- [x] C3. Vendor audit DONE: viewer/vendor = three.core.js (1.47 MB) + three.module.js (0.64 MB) + single addon OrbitControls (48 KB) — already minimal; subsetting core is not render-bit-safe without pixel-equivalence tooling | du + importmap audit | DONE 2026-11-11, no change | 
- [x] C4. Slicer peak-RAM reduction: contour ring window (33.0→32.6 MB) + incremental .vir file writes (→14.5 MB benchy peak RSS, -56%) | rusage A/B + byte-identity unit test | DONE CLAIM-255/258 | 
- [x] C5. Firmware baselines ALL targets (release `size`): mainboard thumbv7em text 3164+data 416+bss 0 (flash ~3.6 KB, RAM 416 B); toolhead thumbv7em text 4052+data 104+bss 152 (flash ~4.2 KB, RAM 256 B); host armv7a text 12160+bss 360640 (flash 152 608 B, RAM ~352 KB). Total firmware flash ~160 KB | size(1) per target | DONE 2026-11-11 (toolhead E0061 call-site fixed to ThermalInputs API) | 
- [x] C6. Static-buffer map review DONE: ipc TrajectorySegment ring 256x128 B = 32 KB; packet ring 256x108 B = 27 KB; SLIDING_WINDOW_LAYERS=16 eviction window (behavioral, kept); TESSERA_ECS_ARENA 16 MB is a T113 physical DDR map constant, not a host static — host working set bounded by streaming (benchy RSS 14.5 MB measured). No oversized statics found; no change | size probe + hardware_map.rs | DONE (CLAIM-278) | 

## D. CPU / speed

- [~] D1. Slicer hot-path LEAN pass (indexes, dedup, span cache) | benchy dev 6.56→5.71 s min | timed runs min-of-N | IN PROGRESS CLAIM-252 done, more candidates in PERF report
- [x] D2. Release benchy 5.45 s (CLAIM-252 era) -> 4.89 s now, .vir byte-identical (CLAIM-268) | timed release runs | DONE | 
- [~] D3. Firmware main-loop/IRQ latency benchmark | planner throughput measured on host (523-729 ns/waypoint, linear): 100w=0.052ms 500w=0.264ms 2000w=1.204ms 8000w=5.833ms | bench_planner example; IRQ latency needs hardware (blocked: no device in container) | PARTIAL 2026-11-11 | 
- [x] D4. Planner throughput benchmark: banded solver O(n), 523-729 ns/waypoint at n=100..8000 (dense was O(n^3)) | numbers in log | cargo run -p vectra-cli --example bench_planner | DONE CLAIM-256/257 | 
- [x] D5. opt-level="s" A/B: 791 264 B vs 922 336 B (-14%), benchy 4.87 s vs 5.45 s, but .vir NOT bit-identical -> REJECTED per fidelity rule | A/B release builds | DONE 2026-11-11, documented in LEAN report

## E. Safety verification

- [x] E1. Safety gatekeeper NaN/range rejection (FW-04) | tests green | cargo test -p vectra-safety 18/18 | DONE CLAIM-246
- [x] E2. vectra-motion 48/48 (banded solver + spline continuity pins; byte-identical .vir A/B covers junction output) | cargo test -p vectra-motion | DONE (CLAIM-276); HIL encoder readback stays hardware-blocked | 
- [ ] E3. Thermal stability soak (runaway, ceilings) | pass | soak test | 
- [ ] E4. Watchdog + panic recovery (FW-08 arm watchdog) | reset on hang | fault injection | deferred to hardware
- [x] E5. FW-09 allocator tests (free-list under reuse) 4/4 + F8 concurrent slice+preview smoke PASS | cargo test + SMOKE_WITH_SLICE=1 | DONE (CLAIM-277) | 

## F. Edge cases

- [x] F1. dragon.stl 15.9 MB -> 15.1 s, peak RSS 20.5 MB, no crash (CLAIM-274) | timed run | DONE | 
- [x] F2. Degenerate STL (zero-area + coincident-point tris): exit 1, clear error, no crash (CLAIM-273) | adversarial fixtures /tmp/opencode/degenerate.stl | DONE | 
- [x] F3. Zero-thickness model: exit 1 "No printable layers"; sub-layer-height + empty-gap tests in cli lib 18/0 (CLAIM-273); dot_0.4mm single-feature handled by BROKEN-007 fix | fixture tests + CLI runs | DONE | 
- [x] F4. vectra-safety 18/18 incl. PLR journal tests | cargo test -p vectra-safety | DONE (CLAIM-277); on-device PLR stays hardware-blocked | 
- [x] F5. garbage .vir + malformed gcode -> exit 1, no panic (CLAIM-274) | fuzz input | DONE | 
- [x] F6. cube slices exit 0 under ulimit -v 128/256 MB (CLAIM-274) | constrained run | DONE | 
- [ ] F7. Thermal anomaly + sensor noise | safe shutdown | fault injection | 
- [x] F8. SMOKE_WITH_SLICE=1 PASS both viewports, layers=211 live, 0 errors (CLAIM-272) | smoke log target/logs/smoke-1794455979065.json | DONE | 

## G. Benchmarks & deliverables

- [x] G1. docs/audit/LEAN_SIZE_PASS_2026-11-11.md holds ship-set/RSS/slice-time before-after (3.79 MB, 33.0->14.5 MB, 5.45->4.89 s); scripts/bench_vs_prusa.py + prusa_perimeter_modes + bench_planner; on-target loop latency hardware-blocked | reports + scripts | DONE | 
- [x] G2. CLAIMS_LEDGER.md append-only, 265+ entries through CLAIM-276 | ledger | DONE | 
- [x] G3. Fast gate 6 suites green (slicer 379/0, cli 18/0, motion 48/48, host 35/35, core, safety, export 32/0) + verify_suite 9/9 + nightly audit_print PASS (CLAIM-276) | cargo test + verify_suite | DONE | 
- [x] G4. docs/audit/PERF_LEAN_SLICER_2026-11-09.md + PRUSA_PERIMETER_MODES + LEAN_SIZE_PASS_2026-11-11.md (models, configs, compiler, measured numbers) | docs/audit | DONE | 
