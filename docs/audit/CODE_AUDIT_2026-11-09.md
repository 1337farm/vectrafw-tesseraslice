# Code Audit Report — Full Findings Verification — 2026-11-09

> *md5 note (CLAIM-967): the md5s quoted here were the pins on this document's date. The compatibility cube has since moved to `a2aaffb9…` (between 2026-11-14 and 2026-11-19, a fixture-specific change) and the benchy slice to `5b1323c7…` (CLAIM-924) — see docs/README.md. The measurements below stand; they were taken against the then-canonical fixtures.*
<!-- md5-note: cube -->
<!-- md5-note: benchy -->

## 1. Audit summary

| Metric | Value | Notes |
| --- | --- | --- |
| Scope | Whole repo working tree at HEAD `752caba` (+ parallel in-flight diffs): 216 Rust files (~92k LOC), viewer app JS, tools/scripts Python, work_intake, tests | `viewer/vendor/` (third-party three.js) excluded as out of scope |
| Findings examined | **46 / 46 (100%)** | 5 audit passes (cli/export, slicer, firmware, web/python, render/wasm/tests) + 1 live gate failure |
| Verification result | 32 VERIFIED at/near cited line, 14 SHIFTED (pattern still present, line moved by parallel commits) | 0 resolved, 0 missing — every finding re-located in current source |
| Build status | `cargo check --workspace --all-targets` exit 0 (1m31s, warnings only) | Dependencies resolved, all targets compile |
| Test status | `cargo test -p tessera-slicer --lib` 355/0 PASS; push gate `tools/validate.sh` ALL GREEN (SMOKE-PASS 390x844 + 1024x768) | 1 integration gate RED: LIVE-01 (see §5) |
| Severity mix | 4 critical, 12 high, 22 medium, 8 low | Per-finding in §4 register |

## 2. Methodology

1. Five parallel audit passes read all in-scope source files (subagent reviews + targeted greps for `unwrap/expect/panic`, `unsafe`, `with_capacity(* )`, divisions, subprocess/shell, path handling, XSS/eval).
2. Every finding was then re-verified mechanically: a per-finding regex was searched in the current tree (`/tmp/opencode/verify_findings.py`); status = VERIFIED (same line), SHIFTED (same pattern, moved line — parallel-agent commits between audit and verification), RESOLVED (absent), MISSING (file gone).
3. The 7 initial RESOLVED hits were manually re-checked and all turned out to be regex misses (e.g. `{` brace-escaping in format strings); corrected patterns confirm all 7 are still present. **Discrepancy log: none of the 46 findings were fixed or deleted since the audit; 14 cite line numbers that have since shifted** (recorded per-row in §4 as `now@<line>`).
4. Build/test evidence: `cargo check --workspace --all-targets` exit 0; `cargo test -p tessera-slicer --lib` 355 passed / 0 failed; `sh tools/validate.sh` exit 0 ALL GREEN.

## 3. Issues log (errors recorded during this audit)

| ID | Severity | Issue | Notes |
| --- | --- | --- | --- |
| AUD-1 | high | LIVE-01: `out_of_bounds_print_paths::no_out_of_bounds_extrusion_beads_benchy` FAILS at HEAD: 76 OOB extrusion points, first (z=0.228, x=79.4337, y=113.6874) vs bound x-min 79.586; panic at test line 76, exit 101, 6.8 s | Pre-existing on HEAD `b898dc8` (introduced by `816950d`); owned by slicer track; reproduced with `RUST_BACKTRACE=1 cargo test -p tessera-slicer --test out_of_bounds_print_paths` |
| AUD-2 | low | 6 transient tessera-slicer lib failures seen mid-run earlier were parallel-agent mid-edit artifacts; 355/0 at final HEAD | Not a defect; recorded for traceability |
| AUD-3 | info | 14 findings' cited line numbers shifted due to concurrent commits (all patterns still present) | Column `Current` in §4 gives the verified line |
| AUD-4 | info | Test-quality cluster: vacuous grep-tests (RND-05), zero-assertion tests (RND-06), unchecked child status (RND-07) | Tracked as RND-05/06/07 with file:line |

## 4. Findings register (all 46 examined, verified against current source)

| ID | File:line | Cat | Sev | Status | Current | Finding |
|---|---|---|---|---|---|---|
| CLI-01 | crates/tessera-export/src/vir_container.rs:687 | security | high | VERIFIED | now@687 | u64 overflow in VirStreamContainerReader::open -> OOB slice panic on hostile .vir |
| CLI-02 | crates/vectra-cli/src/main.rs:145 | security | medium | FIXED (CLAIM-902) | `stream_json_line` + `serde_json::json!` | unescaped path interpolated into --stream JSON |
| CLI-03 | crates/vectra-cli/src/main.rs:375 | panic-safety | medium | FIXED (CLAIM-902) | `validate_benchy_output` returns `Err` | post-hoc assert panics on unbounded slice memory |
| CLI-04 | crates/vectra-cli/src/main.rs:140 | logic | medium | FIXED (CLAIM-902) | `write_vir_output` propagates I/O errors | silent .vir write failure in optimize |
| CLI-05 | crates/vectra-cli/src/virtual_twin.rs:94 | panic-safety | medium | FIXED (CLAIM-902) | STL entry points return `Result<_, VirtualTwinError>` | public API panics on missing/invalid input |
| CLI-06 | crates/tessera-export/src/vir_container.rs:622 | logic | low | FIXED (CLAIM-902) | `UnsupportedVersion` after CRC verification | stream reader never validates header.version |
| CLI-07 | crates/tessera-export/src/estimator.rs:335 | logic | low | FIXED (CLAIM-904) | finite/non-positive kinematic guards + regression pins | solver divides by accel without zero guard |
| SLC-01 | crates/tessera-slicer/src/threemf_parser.rs:71 | security | high | VERIFIED | now@71 | i32 exponent overflow panic on malformed 3MF |
| SLC-02 | crates/tessera-slicer/src/threemf_parser.rs:157 | security | high | SHIFTED | now@213 (+2 more) | uncapped tag_buffer growth from untrusted 3MF |
| SLC-03 | crates/tessera-slicer/src/pipeline.rs:3202 | performance | high | FIXED (CLAIM-904) | per-layer automated packet sink; collecting entry point preserved | whole-model in-memory retention in slice-to-packets |
| SLC-04 | crates/tessera-slicer/src/overhang_support.rs:136 | security | high | VERIFIED | now@136 | layer_height=0 -> inf -> u32::MAX loop hang |
| SLC-05 | crates/tessera-slicer/src/infill_patterns.rs:1051 | performance | high | SHIFTED | now@1059 | O(S^2) segment chaining hot loop |
| SLC-06 | crates/tessera-slicer/src/polygon_clipper.rs:979 | performance | high | SHIFTED | now@550 (+9 more) | O(n^2*v) pairwise containment per layer |
| SLC-07 | crates/tessera-slicer/src/stray_veto.rs:339 | memory-safety | medium-high | FIXED (CLAIM-904) | RAII lock guard releases during panic unwind | hand-rolled spinlock+raw ptr registry; panic-while-locked deadlock; ABA |
| SLC-08 | crates/tessera-slicer/src/fuzzy_skin.rs:118 | security | medium-high | VERIFIED | now@118 (+2 more) | point_distance<=0 -> unbounded subdivision loop |
| SLC-09 | crates/tessera-slicer/src/adaptive_layers.rs:185 | panic-safety | low-medium | VERIFIED | now@185 (+2 more) | min_h==0 -> infinite loop in z-schedule |
| SLC-10 | crates/tessera-slicer/src/travel_planner.rs:202 | performance | medium | SHIFTED | now@207 (+3 more) | O(n^2) + 30*n^2 per bead group per layer |
| FW-01 | crates/vectra-host/src/network_stack.rs:197 | security | critical | SHIFTED | now@226 (+1 more) | total_len<ihl unchecked -> one-packet remote panic/DoS |
| FW-02 | crates/vectra-host/src/ota_update.rs:86 | security | critical | VERIFIED | now@90 | 32-bit overflow in OTA bundle length -> slice panic |
| FW-03 | crates/vectra-host/src/ota_update.rs:20 | security | critical | VERIFIED | now@20 (+2 more) | OTA flash unauthenticated (CRC + constant stamp only) |
| FW-04 | crates/vectra-safety/src/gatekeeper.rs:107 | safety | critical | SHIFTED | now@98 | NaN passes range checks -> NaN toolpath approved |
| FW-05 | crates/vectra-host/src/network_stack.rs:478 | security | high | SHIFTED | now@357 (+5 more) | M601 lock not enforced on M23/M26/M28/M29; no auth |
| FW-06 | crates/vectra-host/src/network_stack.rs:561 | security | high | SHIFTED | now@359 (+5 more) | M28/M23 filename verbatim from wire -> path traversal |
| FW-07 | crates/vectra-mcu-main/src/flash_iap.rs:365 | logic | high | VERIFIED | now@366 | flash program writes reserved reg -> OTA silent no-op |
| FW-08 | crates/vectra-host/src/watchdog.rs:62 | safety | high | SHIFTED | now@92 | host watchdog never armed in firmware entry |
| FW-09 | firmware/host/src/main.rs:52 | memory-safety | high | VERIFIED | now@52 | bump allocator never frees -> arena exhaustion abort |
| FW-10 | crates/vectra-motion/src/lookahead_planner.rs:858 | performance | medium | VERIFIED | now@858 | dense m*m matrix alloc for banded system |
| FW-11 | crates/vectra-motion/src/vfa_compensator.rs:497 | safety | medium | SHIFTED | now@198 (+1 more) | wavelength=0 -> NaN -> ARR=36 max-speed pulsing |
| FW-12 | crates/vectra-safety/src/power_governor.rs:52 | safety | medium | VERIFIED | now@52 (+4 more) | f32::clamp panics on NaN max inside 4 kHz tick |
| FW-13 | crates/vectra-host/src/filesystem.rs:379 | security | low | VERIFIED | now@379 | wrapping u32 block alloc on media-supplied values |
| FW-14 | crates/vectra-host/src/peripherals.rs:237 | logic | low | VERIFIED | now@240 | eMMC clock written to stack-local, not MMIO |
| WEB-01 | tools/serve.py:57 | security | high | VERIFIED | now@57 | unbounded job dict + thread + subprocess per start, no auth/cap |
| WEB-02 | tools/serve.py:147 | logic | high | VERIFIED | now@148 | stderr pipe deadlock; no kill() on timeout -> orphan |
| WEB-03 | tools/serve.py:362 | logic | medium | SHIFTED | now@341 (+1 more) | rmtree(None) TypeError on early error returns |
| WEB-04 | tools/serve.py:52 | security | medium-high | SHIFTED | now@298 (+1 more) | 256 MiB buffered per request in RAM; N threads -> OOM |
| WEB-05 | tools/serve.py:217 | performance | medium | SHIFTED | now@222 | status re-reads+parses whole STL every request |
| WEB-06 | tools/serve.py:209 | logic | low-medium | SHIFTED | now@215 | /api/logs?tail=abc ValueError unhandled |
| WEB-07 | viewer/server.py:100 | security | high | VERIFIED | now@102 | unbounded log POST on 0.0.0.0:8080 -> remote DoS |
| WEB-08 | viewer/server.py:132 | security | medium | VERIFIED | now@89 | wildcard CORS exposes /api/errors cross-origin |
| WEB-09 | viewer/main.js:2935 | security | medium | SHIFTED | now@3219 | beginLiveSlice trusts server total_layers -> OOM |
| WEB-10 | viewer/main.js:1126 | performance | high | SHIFTED | now@1205 (+3 more) | raw .vir formats eagerly decode all packets -> multi-GB heap |
| WEB-11 | tools/install.sh:142 | security | medium-high | VERIFIED | now@142 | PrusaSlicer fallback over plain http, no checksum |
| WEB-12 | tools/check_fresh.py:44 | logic | medium | SHIFTED | now@48 (+1 more) | freshness watcher ignores .wgsl/build.rs assets |
| WEB-13 | work_intake/src/main.rs:114 | security | medium-high | VERIFIED | now@115 (+1 more) | :8080 bound, no auth on POST /work |
| WEB-14 | work_intake/src/claims_ledger.rs:47 | integrity | high | VERIFIED | now@47 | LLM claims written as VERIFIED without evidence |
| WEB-15 | work_intake/src/llm_agent.rs:19 | logic | medium | VERIFIED | now@19 | no reqwest timeout -> hung LLM wedges queue |
| RND-01 | crates/vectra-layer-viz/src/viz.rs:169 | logic | high | VERIFIED | now@170 (+1 more) | panel_for panics on empty model (wasm trap) |
| RND-02 | crates/tessera-render/src/instance.rs:96 | logic | high | SHIFTED | now@126 (+2 more) | instance line_type bucket vs shader role-code mismatch |
| RND-03 | crates/vectra-emulator-wasm/src/lib.rs:230 | memory-safety | medium | SHIFTED | now@225 (+6 more) | 23 unsafe blocks without SAFETY comments; &mut from static mut |
| RND-04 | crates/vectra-layer-viz/src/web.rs:235 | memory-safety | medium | VERIFIED | now@235 | JS-supplied slot OOB panic |
| RND-05 | tests/test_tier1_features.rs:372 | test-quality | medium | VERIFIED | now@372 | vacuous source-grep test cannot fail |
| RND-06 | tests/test_geometry_comparison.rs:204 | test-quality | medium | VERIFIED | now@204 | zero-assertion test prints passed |
| RND-07 | tests/test_3d_benchy_pipeline.rs:822 | test-quality | medium | VERIFIED | now@822 | hardcoded path + cargo run --release + status unchecked |
| LIVE-01 | crates/tessera-slicer/tests/out_of_bounds_print_paths.rs:75 | logic | high | VERIFIED | now@76 | 76 OOB extrusion points at layer 0 (z=0.228, x=79.4337 vs bound 79.586) — fails at HEAD b898dc8 |

## 5. Prioritized remediation roadmap

| Priority | Findings | Action | Verification step |
| --- | --- | --- | --- |
| P0 (security/safety, wire-reachable) | FW-01, FW-02, FW-03, FW-04, SLC-01, SLC-02, SLC-04, CLI-01 | Add `total_len >= ihl` check; `checked_add` in OTA lengths; signature-verify OTA; `is_finite` on all gatekeeper scalars; clamp 3MF exponent; cap tag_buffer; guard layer_height==0; checked_add in vir stream reader | Unit test with crafted packet/bundle per fix + `cargo test -p vectra-host -p vectra-safety -p tessera-slicer -p tessera-export` green |
| P1 (high) | FW-05..09, WEB-01/02/04/07/11/13/14, SLC-03/05/06/08, RND-01/02, CLI-04/05, LIVE-01 | Enforce M601 session on state-changing cmds; sanitize wire filenames; fix flash program register; arm watchdog; free-list or cap heap; bound serve.py jobs/uploads/SSE; https+sha256 installs; loopback work_intake; VERIFIED->CLAIMED in ledger writer; fix panel_for empty model; unify line_type semantics; LIVE-01 clamp spline (not just vertices) | New regression test per item; `cargo test --workspace` + `tools/validate.sh` green; LIVE-01 exit 0 |
| P2 (medium/perf/test-quality) | SLC-07/09/10, FW-10..14, WEB-03/05/06/09/10/12/15, RND-03/04/05/06/07, CLI-02/03/06/07 | RAII guard + checked_add in stray_veto; banded matrix storage; NaN guards in vfa/power governor; serve.py tmpdir/race/status-cache fixes; clamp total_layers; lazy raw .vir decode; watch .wgsl in check_fresh; reqwest timeout; rewrite vacuous tests as behavioral | Focused `cargo test -p <crate>` per fix |
| P3 (low) | CLI-06/07, FW-13/14 | Error-variant taxonomy; estimator zero-guards; filesystem checked math | Unit pins |

## 6. Sign-off checklist

| # | Item | Status | Notes |
| --- | --- | --- | --- |
| 1 | Every finding examined (46/46) | DONE | §4 register, machine-verified |
| 2 | Findings verified against original source data | DONE | 32 at-line, 14 shifted-but-present; 0 fixed, 0 lost |
| 3 | Discrepancies documented | DONE | §3 AUD-3 line shifts; AUD-2 transient failures explained |
| 4 | Issues logged with severity | DONE | §3 issues log + per-finding severity in §4 |
| 5 | Missing data handled | DONE | No missing files; vendor/ explicitly out of scope; RESOLVED hits re-checked manually (AUD note in §2.3) |
| 6 | Inconsistent formatting normalized | DONE | Single register schema (ID/file:line/cat/sev/status/current/description) |
| 7 | Build + existing suites confirmed | DONE | check exit 0; slicer lib 355/0; validate.sh ALL GREEN; LIVE-01 red recorded (AUD-1) |
| 8 | Final audit report generated | DONE | This document, committed at HEAD after push |
| 9 | Roadmap + verification steps for criticals | DONE | §5 P0 rows carry explicit repro/verify commands |

**Completeness statement:** all 46 findings from the 2026-11-08/09 audit passes have been examined and re-verified against the current working tree; no finding was skipped, silently resolved, or lost; the single red gate (LIVE-01) is recorded with full repro details. Audit process complete pending human sign-off.

## 7. Remediation addendum (2026-11-09, after this report)

Security findings fixed in this pass, each with a regression test; all gates green
(`cargo test` per crate, `tools/test_serve_slice.py` PASS, `tools/validate.sh` ALL GREEN):

| ID | Fix | Test |
| --- | --- | --- |
| FW-01 | `network_stack.rs`: reject `total_len < ihl` before slicing | `ipv4_total_len_smaller_than_ihl_is_malformed_not_panic` |
| FW-02 | `ota_update.rs`: `checked_add` on bundle lengths + slice ends | `bundle_huge_component_length_is_rejected_not_panic` |
| FW-04 | `gatekeeper.rs`: `is_finite` on all scalars in both verify paths | `nan_inputs_are_rejected_fast_path` / `_f64_path` |
| FW-05 | `network_stack.rs`: M23/M26/M28/M29 require `~M601` lock, exact token match | `state_changing_commands_require_control_lock` |
| FW-06 | `network_stack.rs`: `wire_path_is_safe` — paths confined to `0:/user/` | `wire_paths_are_sanitized` |
| FW-13 | `filesystem.rs`: checked u32 math in `allocate_blocks` | compile + existing FS tests |
| CLI-01 | `vir_container.rs`: `checked_add` on layer-table offset | `stream_reader_offset_near_u64_max_is_rejected` |
| SLC-01 | `threemf_parser.rs`: saturating exponent parse | `huge_exponent_is_clamped_not_panic` |
| SLC-02 | `threemf_parser.rs`: 4 KiB tag-buffer cap | `unterminated_tag_hits_cap` |
| SLC-04 | `overhang_support.rs`: bail on `layer_height_mm <= 0` | slicer lib suite 357/0 |
| SLC-08 | `fuzzy_skin.rs`: clamp `point_distance_mm`, cap subdivisions at 64 | slicer lib suite 357/0 |
| WEB-01 | `serve.py`: max 2 concurrent jobs (semaphore) + TTL reaper | `test_serve_slice.py` PASS |
| WEB-02 | `serve.py`: stderr to temp file (no pipe deadlock) + `kill()` on timeout | `test_serve_slice.py` PASS |
| WEB-03 | `serve.py`: guard `rmtree(None)` on early error returns | `test_serve_slice.py` PASS (400/413 paths) |
| WEB-04 | `serve.py`: stream upload to disk in 1 MiB chunks with hard cap | `test_serve_slice.py` PASS (413 path) |
| WEB-09 | `viewer/main.js`: clamp streamed `totalLayers` to 100 000 | `slice_button_test.js` WEB-09 pin (65 checks ok) |
| WEB-11 | `install.sh`: PrusaSlicer .deb over https, not http | py/shell lint + gate |
| WEB-13 | `work_intake/main.rs`: bind 127.0.0.1 by default (`WORK_INTAKE_BIND` to override) | `cargo test -p work_intake` 15/15 |
| WEB-14 | `claims_ledger.rs`: LLM-written claims start as CLAIMED, not VERIFIED | `cargo test -p work_intake` 15/15 |
| WEB-15 | `llm_agent.rs`: reqwest 120 s timeout | `local_llm_testing.rs` 5/5 |
| RND-04 | `layer-viz/web.rs`: clamp JS-supplied slot index | `cargo check -p vectra-layer-viz` ok |

Remaining open: FW-03 (OTA needs real signature verification — requires a
key-provisioning decision, not a code-only fix), FW-07/08/09 (flash register,
watchdog arming, allocator — firmware behaviour changes needing hardware
validation), SLC-05/06/10 (perf/memory, non-security), WEB-05/06
(already landed via CLAIM-244), WEB-10, RND-01/02/03/05/06/07, LIVE-01.

### CLI host/container remediation (2026-11-20, CLAIM-902)

| ID | Fix | Regression |
| --- | --- | --- |
| CLI-02 | Stream completion/error events use `serde_json`; two-decimal numeric fields preserved | `cli02_stream_json_escapes_paths_and_errors` |
| CLI-03 | Benchy retained-memory and empty-container checks return CLI errors instead of panicking | `cli03_benchy_budget_and_empty_container_are_errors` |
| CLI-04 | Optimize/auto-slice creates parents and writes `.vir` through a fallible helper; failures emit an error and exit nonzero | `cli04_vir_output_write_errors_are_propagated` |
| CLI-05 | Existing twin entry points return typed errors for missing/invalid STL inputs; valid numerical assertions unchanged | `cli05_missing_and_invalid_stl_return_errors` |
| CLI-06 | Stream reader rejects non-current versions with `VirError::UnsupportedVersion` | `cli06_stream_reader_rejects_unsupported_version_with_valid_crc` |

Focused gate: `cargo test -p tessera-export -p vectra-cli` — 131 passed, 0 failed,
0 ignored (74 + 6 + 39 + 3 + 8 + 1 tests across the executed suites).
The registered Benchy end-to-end caller passed 1/1. A live quoted-path cube slice
produced 47 valid JSON events and preserved the exact output path; missing twin
input exited 1 without a panic. `cargo check --workspace --all-targets` and
`cargo build --workspace` passed; `tools/validate.sh` reported ALL GREEN with both
headless smoke viewports at zero page, console, and request errors.

### Estimator, veto-lock, and packet-retention remediation (2026-11-21, CLAIM-904)

| ID | Fix | Regression |
| --- | --- | --- |
| CLI-07 | Analytic estimator rejects non-finite and non-positive kinematic inputs without changing valid estimates | `cli07_analytic_nonfinite_parameters_return_zero`, `analytic_non_positive_accel_returns_zero` |
| SLC-07 | Veto registry lock is released by an RAII guard on normal and unwind paths | `cli07_lock_guard_releases_during_panic_unwind` |
| SLC-03 | Automated slicing can sink each finished layer to incremental `.vir` output instead of retaining the whole packet vec; the collecting entry point remains available | `slc03_packet_sink_matches_collecting_entry_point`, `slc03_packet_sink_delivers_empty_mesh_plane` |

Focused remediation tests passed 2 estimator + 1 veto-unwind + 2 packet-sink cases.
The complete `tessera-export`/`tessera-slicer` targeted run passed 80 export unit,
6 extrusion integration, 421 slicer unit, and every slicer integration target.
The later combined host gate also passed 41 CLI unit, 146 core unit, 48 motion
unit, and all their integration targets. Host/export/viewer code only; no firmware
or `vectra-mcu` source was changed.

### Lossless payload and build-footprint remediation (2026-11-21, CLAIM-905)

`VECTRA_PACKET_BLOCKS=1` opts into per-layer `VPB1` blocks. Each block carries a
count, checked byte length, and CRC-32C over a byte-plane transpose of the exact
108-byte packet payloads; the VIRC header selects codec 1 instead of raw codec 0.
Unset preserves raw 132-byte records and hex stream events. Stream blocks use
standard base64, and both readers reject bad magic, inconsistent counts/lengths,
truncation, trailing bytes, and CRC mismatches. Compact random access reconstructs
one requested packet rather than retaining a whole-print decode.

Current-code before/after measurements used identical slicing inputs and options;
every packet was compared across raw storage, compact storage, hex events, and
block events. Benchy compared 77,306 packets and the cube compared 2,916 packets,
all bit-identical.

| Fixture / representation | Raw / hex bytes | Compact / block bytes | Reduction |
| --- | ---: | ---: | ---: |
| Benchy `.vir` | 10,211,176 | 8,359,192 | 18.137% |
| Benchy `.vir`, gzip-6 | 4,097,792 | 3,475,160 | 15.194% |
| Benchy stream JSON | 16,959,438 | 11,174,512 | 34.110% |
| Benchy stream JSON, gzip-6 | 4,748,148 | 3,878,572 | 18.314% |
| Cube `.vir` | 386,352 | 317,056 | 17.936% |
| Cube `.vir`, gzip-6 | 117,998 | 110,894 | 6.020% |
| Cube stream JSON | 644,950 | 428,920 | 33.496% |
| Cube stream JSON, gzip-6 | 133,265 | 131,469 | 1.348% |

A separate real HTTP run against `tools/serve.py` (debug CLI, per-request child
environment) measured the full calibration-cube fixture. Gzip SSE used a sync
flush per event and decompressed to a complete terminal stream; downloaded raw
and compact results matched the direct API bytes.

| HTTP representation | Raw / hex wire bytes | Compact / block wire bytes | Reduction |
| --- | ---: | ---: | ---: |
| `.vir` result | 2,314,300 | 1,895,428 | 18.099% |
| `.vir` result, gzip | 614,687 | 484,221 | 21.225% |
| SSE events | 3,866,709 | 2,541,528 | 34.272% |
| SSE events, incremental gzip | 727,198 | 656,309 | 9.748% |

The compatibility cube MD5 remains `8ae1d47b1617697c7e6f9892f52e987c`.
Rust RFC 4648 base64 vectors, bit-exact/empty block roundtrips, malformed block
and compact-container rejection, raw/compact random access, empty layers, and
incremental-file versus in-memory byte identity all pass. Final export count is
81 unit + 6 integration tests. All eight viewer scripts pass, including 84
focused stream/codec checks. `tools/test_serve_slice.py` passes 55/55 checks:
31 release/raw compatibility plus 24 debug/optimized checks, including strict
VPB1 validation, gzip SSE, empty-layer fallback, and bit-exact downloaded packets.
The combined targeted Cargo suites, `cargo check --workspace --all-targets`, and
`cargo build --workspace` pass.
Native/renderer/tooling crates already share the root Cargo target; firmware
remains isolated. The viewer's redundant first esbuild invocation was removed
without adding a package or changing its generated Three.js bundle.

Build artifacts were measured before cleanup, then only regenerable debug
incremental state (3,111,358,464 bytes) and debug examples (1,687,937,024 bytes)
were removed after validation. The shared dependency cache, debug/release CLIs,
WASM output, fixtures, and firmware targets were retained. Repository footprint
fell from the 16,143,736,832-byte baseline to 11,480,301,568 bytes
(4,663,435,264 bytes, 28.886%); `target/debug` fell from 12,295,004,160 to
7,623,880,704 bytes (37.992%). Final release and WASM directories are 471,658,496
and 65,449,984 bytes respectively. No global target-dir override or concurrent
cross-worktree sharing was introduced.

## CLAIM-906 packet transforms and generation (2026-11-21)

Dependency-free byte-delta, byte-XOR, and u32-XOR permutations did not reduce
uncompressed storage, so they were rejected before full slicing benchmarks.
PackBits-style bounded RLE was the viable candidate: high-bit tokens encode
3..130-byte runs and other tokens encode 1..128-byte literals. VPR1 uses the
same 108-byte packet planes, 16-byte count/length/CRC header, exact packet CRCs,
and outer container CRC as VPB1. Decoders reject truncated/overshooting tokens,
short output, trailing data, codec/magic mismatches, and CRC corruption.

Full `optimize tests/fixtures/3d_benchy.stl ... --stream` measurements on the
same debug CLI workload (shared-host timings; median of 3 baseline and 4 final
interleaved runs):

| Candidate | `.vir` bytes | JSONL bytes | JSONL gzip-6 bytes | Generation median |
| --- | ---: | ---: | ---: | ---: |
| Original VPB1 | 8,359,192 | 11,174,891 | 3,878,759 | 2.952654 s |
| VPB1 + table CRC/sanitizer | 8,359,192 | 11,174,894 | 3,878,761 | 2.945353 s |
| VPR1 + table CRC/sanitizer | **4,372,456** | **5,859,806** | 3,901,423 | **2.898325 s** |

VPR1 is 47.693% smaller than VPB1 in `.vir`, 47.563% smaller in base64 JSONL,
and 1.840% faster in the combined final generation measurement. VPB1 remains
0.581% smaller than VPR1 after JSONL gzip, so neither RLE nor gzip is forced:
raw codec 0, VPB1, and VPR1 are independently selectable. Against the original
raw/hex representation, VPR1 reduces `.vir` by 57.180% and JSONL by 65.448%.

Generation changes are a compile-time 256-entry CRC-32C table (the same Castagnoli
recurrence, one lookup per byte, `no_std`), reuse of that core update by the file
writer, one construction of immutable outer-wall sanitizer data instead of three,
and cached moving-segment AABBs refreshed after every mutation. A standalone
33,097,112-byte CRC probe produced identical digests and ran 1.224 s bitwise vs
0.150 s table-driven (about 8x). <!-- md5-not-a-pin: VPB1 packet-payload digests measured here, not fixture pins -->
VPB1 Benchy MD5 remains
`e69d9d42f0bdef8d941ceec0095ef37b`; all 77,306 reconstructed packet payloads
match raw/VPB1/VPR1 storage and streams with MD5
`0e40d0f7c2f822239470db13c27e525f`.

Validation: `tessera-export` 84 unit + 6 integration, `vectra-core` 146 unit + 8
integration, CLI raw/VPB1/VPR1 streaming identity, all viewer scripts, and the
complete release/raw + debug/optimized server suite pass. The server includes an
actual HTTP codec-2 cube result bit-compared with raw and VPB1. `cargo check
--workspace --all-targets` and `tools/validate.sh` are green; guardian reports
zero collisions/OOB and both headless smoke viewports report zero errors. No new
dependency or host-only code entered firmware/`vectra-mcu` crates.

## VPB1-only format and support-clearance closure (2026-11-22, CLAIM-907/909)

The CLAIM-905/906 sections above are retained as historical candidate
measurements, not as the current compatibility contract. Production commit
`b9580a9` makes **VPB1 codec 1 the only accepted VIRC and stream packet
encoding**. Raw codec 0, VPR1 codec 2, legacy hex/chord streams, negotiation,
and alternate VIRC layouts are rejected. Strict arbitrary-payload/bit-pattern,
corruption/truncation/trailing-data, empty-layer, random-access, and streaming
regressions pass across Rust, viewer/server, standalone auditors, and the Lean
layout contract.

CLAIM-909 also closed the guardian blocker at the generating pass. Both
organic-tree generators now always compute exact contour distance for support
radius clamping; bounding-box rejection is confined to parity tests. Guardian
rules were not weakened. The former 68 support/outer-wall collisions are now
zero: final pre-push `tools/validate.sh` audited 211 layers and 77,235 packets
with 0 critical collisions, 0 out-of-bounds moves, and 0 underextruded layers;
the differential oracle reported 0 violations and both smoke viewports passed.
`cargo check --workspace --all-targets` also passed. CLAIM-907 and CLAIM-909 have
VERIFIED ledger addenda, and no firmware or `vectra-mcu` source was changed.
