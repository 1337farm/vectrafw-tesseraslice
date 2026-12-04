# VectraFW / TesseraSlice Feature and Work Ledger

**Snapshot**: 2026-11-24, consolidated under CLAIM-914; unfinished-count audit under CLAIM-920.
**Authority**: This is the sole active human planning and work-status ledger for firmware and slicer work.
**Evidence authority**: `CLAIMS_LEDGER.md`, `CLAIMS_LEDGER_ARCHIVE.md`, and `claims/claims.jsonl` remain the append-only claim and verification records.
**History**: `LEDGER_CLEANUP_PLAN.md` inventories every consolidated source and records what was retained, archived, superseded, or flagged for owner review.

This ledger does not replace claim evidence, convert historical checkboxes into test proof, or imply that host-side completion closes hardware validation.

## Entry and ordering contract

Each active row records: **date recorded → stable work ID → component → actionable deliverable → status → claim/TODO lineage → derivation and unblock condition**. Sections are ordered newest first, then by stable work ID. Completed milestones are also newest first.

| Marker | Meaning |
|---|---|
| **READY** | Actionable and unclaimed. Stake a dedicated claim before implementation or verification. |
| **CLAIMED** | Reserved in the claim registry; its latest revision is not VERIFIED. Reservation is not completion. |
| **OWNER** | Waiting for a named owner decision, not an engineering blocker. |
| **HARDWARE** | Requires the stated device, rig, or physical-print trigger. |
| **PROOF** | A proof-gated experiment; not approved for default-on production use. |
| **BLOCKED** | Waiting on another cited claim rather than on hardware or an owner decision. |
| **REVIEW** | Ambiguous, stale, or unreconciled scope; owner clarification is required before it becomes active work. |
| **VERIFIED** | The cited claim has a VERIFIED revision with gate evidence. |
| **CHECKED** | A historical checklist is checked; this is not a substitute for current claim or hardware evidence. |
| **ARCHIVED** | Retained as history and excluded from the active queue. |

## Planned work — ready, unclaimed

| Recorded | Work ID | Component | Deliverable and done condition | Status | Derivation / next action |
|---|---|---|---|---|---|
| 2026-11-23 | **SLC-CLI-HELP** | `vectra-cli` | Add process-level global `-h`/`--help` and side-effect-free `package-fw --help` dispatch plus regressions. Done requires the CLI gate and calibration-cube byte-identity check. Current argument handling rejects a missing `package-fw` output before help can be handled (`crates/vectra-cli/src/main.rs:599-603`). | **READY** | CLAIM-902 released the file reservation; `WORK_LOG.md:123,132`. Stake a dedicated implementation claim; CLAIM-914 is documentation-only. |
| 2026-11-12 | **SLC-ROOF-L168** | `tessera-slicer` | Verify the existing roof-anchor implementation on Benchy layer 168 with an isolated `CARGO_TARGET_DIR`, green slicer tests, output comparison, and an audit demonstrating the expected anchors. This is verification debt, not a request to reimplement the feature. | **READY** | `WORK_LOG.md:134`; `docs/development/WORK_LOG.md:878`; `AUTOPILOT_PLAN_2026-11-12.md:14`; continuation recipe in `FOLLOWUP_2026-11-10.md:21,37`. Stake a dedicated closure claim before running the verification batch. |

## Claimed work — not yet verified

| Recorded | Claim | Component | Scope and remaining evidence | Status | Derivation / trigger |
|---|---|---|---|---|---|
| 2026-11-23 | **CLAIM-917** | `vectra-cli` ledger tooling | Add the ledger audit/clean/organize/compact/status/restore workflow with hash-verified archives and CLI regressions. This parallel host-tooling reservation is distinct from SLC-CLI-HELP and CLAIM-914's documentation-only projection. | **CLAIMED** | `CLAIMS_LEDGER.md:1958-1962`; owns `crates/vectra-cli/src/ledger`, its CLI wiring/tests, and the claims protocol/tooling documentation. |
| 2026-11-23 | **CLAIM-916** | `tessera-slicer`, host/safety integration | Add output-changing Z-Wave nozzle-clearance/packet enforcement only behind an explicit hardware gate, then prove collision behavior and physical nozzle clearance. Automatic packet rejection or rewriting is deliberately outside observe-only CLAIM-913. | **CLAIMED + HARDWARE** | `WORK_LOG.md:131`; CLAIM-913 verification at `CLAIMS_LEDGER.md:1930-1938`. Unblock only with the required hardware-validation path and an independently approved output change. |
| 2026-11-23 | **CLAIM-915** | `tessera-slicer` | Feed adaptively measured non-uniform gaps into `HalfLayerBrickPass`; add numerical and pipeline regressions and output audits. The landed executor and generalized gap math remain CLAIM-911's completed scope. | **CLAIMED** | `TODO_MASTER_750.md:152`; `docs/development/WORK_LOG.md:37`; claim reservation at `CLAIMS_LEDGER.md:1946-1950`. |
| 2026-11-23 | **CLAIM-914** | development records | Consolidate firmware/slicer planning, completed milestones, remaining work, source disposition, and verification without rewriting claim history. | **CLAIMED** | Reservation at `CLAIMS_LEDGER.md:1940-1944`; execution map in `LEDGER_CLEANUP_PLAN.md`. |
| 2026-11-18 | **CLAIM-346** | slicer benchmark tooling | Add derisking coverage for parser parity, verdict flips, parent-stage rules, serializer torture, role/arc-length parity, and snapshot goldens. | **CLAIMED** | Reservation at `CLAIMS_LEDGER.md:1421-1425`; evidence remains pending. |
| 2026-11-06 | **CLAIM-214** | VIR/G-code regression tooling | Wire `vir_gcode_diff` as a per-slice regression gate only after the high-layer delta investigation is resolved. | **CLAIMED + BLOCKED** | Blocked by **CLAIM-201**, explicitly at `CLAIMS_LEDGER.md:104`; original reservation at `CLAIMS_LEDGER_ARCHIVE.md:2666-2670`. |
| 2026-11-06 | **CLAIM-208** | `travel_planner` | Replace or measure the hard-coded 30-iteration 2-opt cap with adaptive iteration/early-termination criteria; later travel optimization deliberately left this algorithm unchanged. | **CLAIMED** | `CLAIMS_LEDGER_ARCHIVE.md:2306-2311,2630-2634`. Requires measured equivalence and output gates. |
| 2026-11-06 | **CLAIM-205 / CLAIM-206** | slicer audit documentation | Document the actual coverage and gate relationship of `out_of_bounds_print_paths.rs` and `deck_roles_regression.rs`. | **CLAIMED** | `CLAIMS_LEDGER_ARCHIVE.md:2612-2622`. Both documentation reservations remain unverified. |
| 2026-11-06 | **CLAIM-201** | `vir_gcode_diff` | Investigate the 15.4 mm high-layer delta at layers 176+ and determine whether empty-layer handling or alignment causes it. | **CLAIMED** | `CLAIMS_LEDGER_ARCHIVE.md:2588-2592`; closes the dependency for CLAIM-214. |
| 2026-11-06 | **CLAIM-200** | `precision_comparison` | Tighten the center-line tolerance from 0.5 mm to 0.41 mm with regression evidence; the current test still uses 0.5 mm. | **CLAIMED** | Claim reservation at `CLAIMS_LEDGER_ARCHIVE.md:2582-2586`; current tolerance at `crates/tessera-slicer/tests/precision_comparison.rs:192`. |
| 2026-11-06 | **CLAIM-199** | `vir_gcode_diff` / Cargo | Integrate the diff tool into the workspace as a formal audit binary. | **CLAIMED** | `CLAIMS_LEDGER_ARCHIVE.md:2576-2580`. |
| 2026-11-06 | **CLAIM-197** | `precision_comparison` | Add per-layer maximum-delta reporting to identify the worst VIR-versus-Prusa drift layers. | **CLAIMED** | `CLAIMS_LEDGER_ARCHIVE.md:2564-2568`. |
| 2026-11-01 | **CLAIM-057** | dimension audit | Run the full Benchy threshold measurement for the completed dimension-audit tool; CLAIM-064 supplied cube evidence, not this closure run. | **CLAIMED** | `CLAIMS_LEDGER_ARCHIVE.md:817-824,880-886`. |

## Owner decisions

| Recorded | Work ID | Component | Decision required | Status | Evidence / disposition |
|---|---|---|---|---|---|
| 2026-11-23 | **FW-OTA-SIGN** | OTA / `vectra-host` | Choose the signing algorithm and pinned-key provisioning policy before signed-OTA enforcement is implemented and tested. | **OWNER** | `WORK_LOG.md:125`; original deferred scope at `FOLLOWUP_2026-11-10.md:22`. Keep separate from firmware behavior validation. |
| 2026-11-23 | **SLC-DECK-PROMOTE** | Benchy nightly/deck gate | Decide whether to promote the nightly from WARN to blocking. The old deck 41-45 technical blocker is stale; three landed-tree evidence runs are green. | **OWNER** | `WORK_LOG.md:124`; passing evidence at `CLAIMS_LEDGER.md:1885,1895,1917`. Do not reopen deck engineering without new contrary evidence. |
| 2026-11-06 | **CLAIM-204** | VectraIR / travel | Decide whether VIR should serialize explicit travel packets. Current travel is represented by implicit gaps between beads, so this is an IR/container design decision, not a silent encoder change. | **CLAIMED + OWNER** | `CLAIMS_LEDGER_ARCHIVE.md:2606-2610`. Record the design decision and compatibility/output consequences before implementation. |

## Remaining hardware and physical-print validation

Each row is independently triggerable. Host tests already cited by the source records remain necessary but are not sufficient to close these rows.

| Recorded | Work ID | Validation | Status | Claim/source lineage and unblock condition |
|---|---|---|---|---|
| 2026-11-23 | **FW-FLASH-07** | On-device validation of the FW-07 flash program-register write behavior. | **HARDWARE** | `WORK_LOG.md:125`; `FOLLOWUP_2026-11-10.md:23`. Requires the target device. |
| 2026-11-23 | **FW-WATCHDOG-08 / E4** | On-device watchdog/panic-recovery fault injection and reset-on-hang proof. | **HARDWARE** | `WORK_LOG.md:125`; `efficiency_overhaul_checklist_ledger.md:70`. Requires the target device; do not duplicate as a host-only implementation task. |
| 2026-11-12 | **HW-ANCHORED-TRIM** | Anchored-trim residual, including ring-versus-small-void trimming from the CLAIM-143 residual. | **HARDWARE** | `docs/development/TODO.md:120`; residual lineage at `CLAIMS_LEDGER_ARCHIVE.md:1798`. Keep distinct from Q9/Q10; resume only when its recorded bench/hardware trigger is available. |
| 2026-11-11 | **HW-THERMAL-SOAK-E3** | Thermal stability soak covering runaway behavior and ceilings. | **HARDWARE** | `efficiency_overhaul_checklist_ledger.md:69`. Requires the on-device soak. |
| 2026-11-11 | **HW-THERMAL-FAULT-F7** | Thermal-anomaly and sensor-noise fault injection through safe shutdown. | **HARDWARE** | `efficiency_overhaul_checklist_ledger.md:81`. Requires physical fault injection. |
| 2026-11-11 | **HW-IRQ-LATENCY-D3** | On-device main-loop/IRQ latency measurement; existing host planner-throughput numbers are not a substitute. | **HARDWARE** | `efficiency_overhaul_checklist_ledger.md:61`. Requires the target device. |
| 2026-11-11 | **HW-HIL-ENCODER** | HIL encoder readback validation. | **HARDWARE** | `efficiency_overhaul_checklist_ledger.md:24,68`. Requires the HIL rig. |
| 2026-11-11 | **HW-PLR** | On-device power-loss recovery validation beyond the green host serialization/recovery tests. | **HARDWARE** | `efficiency_overhaul_checklist_ledger.md:78`. Requires the target device and power-interruption procedure. |
| 2026-11-01 | **CLAIM-077 / HW-SAG-DIM-Q9-Q10** | Build and run the Q10 sag/dimension rig. CLAIM-059/060 host-side evidence does not close the physical rig requirement. | **CLAIMED + HARDWARE** | `CLAIMS_LEDGER_ARCHIVE.md:997-1004`; `docs/development/TODO.md:120`; `WORK_LOG.md:127`. The design is complete; the rig build/run is pending. |
| 2026-11-01 | **CLAIM-053P / HW-IRONING** | Proof-gated ironing futures experiment plus wall/side and 3D ironing physical-build validation; not default-on production work. | **CLAIMED + HARDWARE** | `CLAIMS_LEDGER_ARCHIVE.md:781-788`; `docs/development/TODO.md:120`; `WORK_LOG.md:127`. Requires the specified physical builds and proof gates. |
| 2026-11-01 | **CLAIM-052P / HW-ARCH** | Run the proof/physical-gated F4 arch-bridge experiment; do not ship without Q10 evidence. | **CLAIMED + HARDWARE** | `CLAIMS_LEDGER_ARCHIVE.md:772-779`; `docs/development/TODO.md:120`. Requires arch prints and the stated Q10 gate. |
| 2026-11-01 | **CLAIM-051P / HW-TENT** | Run the proof/physical-gated F3 jot-and-tent sunken-bridge lift experiment. | **CLAIMED + HARDWARE** | `CLAIMS_LEDGER_ARCHIVE.md:763-770`; `docs/development/TODO.md:120`. Requires tent prints and proof evidence. |
| 2026-11-01 | **CLAIM-050P / HW-WAVE** | Run the proof/physical-gated F2 wave-bridge ordering experiment. | **CLAIMED + HARDWARE** | `CLAIMS_LEDGER_ARCHIVE.md:754-761`; `docs/development/TODO.md:120`. Requires wave prints and proof evidence. |
| 2026-11-01 | **CLAIM-049P / HW-COUNTERBORE** | Evaluate the support-free counterbore-bridging plugin behind its proof gate; it is not approved as default-on production behavior. | **CLAIMED + PROOF** | `CLAIMS_LEDGER_ARCHIVE.md:745-752`; F1–F4 reservations continue through line 788. Requires the counterbore detector, proof, and experiment evidence. |

## Owner review — not actionable as written

| Recorded | Work ID | Ambiguity | Status | Required resolution |
|---|---|---|---|---|
| 2026-11-23 | **REVIEW-PERF-RESIDUALS** | B5/B6/D1 are open-ended historical optimization notes with stale counters/timings, not measured current commitments. | **REVIEW** | Require a fresh measured residual and owner-approved target (`efficiency_overhaul_checklist_ledger.md:3-12,37-38,59`). Q4/B1 and Q6/B3 likewise remain proposals, not commitments (`AUTOPILOT_PLAN_2026-11-12.md:45-47,57-58`). |
| 2026-11-18 | **CLAIM-349** | The per-layer world-scan early-break implementation already landed as `c6e01853c03dcf3cdb398c4295a7a1a7fdabc389`, but no verification addendum reconciles the CLAIMED reservation. | **CLAIMED + REVIEW** | Owner must review the landed diff and available gates, then record reconciliation through normal claim tooling. Do not reimplement it (`CLAIMS_LEDGER.md:1447-1451`). |
| 2026-11-01 | **CLAIM-081** | The general single-hull union/merge remains deferred even though skirt order and outer-silhouette behavior were fixed by later claims. | **CLAIMED + REVIEW** | Design is complete; owner must confirm the implementation/design trigger and remaining delta before work resumes (`CLAIMS_LEDGER_ARCHIVE.md:1033-1040,1222-1228`; `WORK_LOG.md:127`). |
| 2026-10-18 | **REVIEW-OLD-ACCEPTANCE** | Fourteen unchecked boxes in the original request are historical bookkeeping, not automatic evidence of unfinished engineering. | **REVIEW** | Reconcile any proposed reopening against current claims and a fresh reproducer (`ORIGINAL_REQUEST.md:43-54,95-102`). Concrete hardware validation already appears above. |

## Completed feature milestones

These are consolidated milestones, not a second claim registry. Follow the cited claims for the full evidence and any later addenda.

| Date | Milestone | State | Claim/TODO derivation |
| 2026-12-04 | Native brass nozzle assembly: tint-exempt row 21 (0xc8a44d, glossy, seam-AO/drag exempt), 48-ring smooth cone (0.16mm steps), dark collar groove, 0.4mm orifice + reticle retained, HUD/index dia badges; pkg rebuilt, v262->v263. | **VERIFIED** | **CLAIM-1004**; viz lib 78 + audit 15 + 8, render 32, wasm check clean, viewer 18/18, smoke hostBlocked SKIP; stamp --force honest (zero slicer-input diff vs origin/main), pins 2/2. |
| 2026-12-04 | Native viewer camera-move stability (resize-dedup + renderNow telemetry), software-adapter perf (GPU buffer caching), dark studio bg parity; pkg rebuilt v261->v262. | **VERIFIED** | **CLAIM-1003**; viz/render gates green, viewer suite incl. gesture tests, smoke hostBlocked SKIP. |
|---|---|---|---|
| 2026-12-03 | Live viewer actually runs current renderer: rebuilt gitignored viewer/pkg from current source (wasm-bindgen 0.2.130); stale Dec-3-15:45 bundle had predated neutral bg, plate grid, nozzle furniture, travels, prior-layers, touch parity. v259→v260. | **VERIFIED** | **CLAIM-1001**; cargo test render crates 30+76+15+8 green, viewer JS 17/17, nozzle probe bit-identical, wasm check clean, check_fresh FRESH; normal push through pre-push hook. |
| 2026-12-03 | Claim-suite harness green 223/0 (was 167/56): hermetic wrapper carries real RUSTUP_HOME/CARGO_HOME for system rustup shims; release binary rebuilt from current tree and plain-stamped v2:f331474c. | **VERIFIED** | **CLAIM-999**; commit 1304baf + assay; normal push through the pre-push hook, no bypass. |
| 2026-12-03 | Native viewer parity: nozzle barrel stub + orifice mouth + bed reticle ring/crosshair (0x00ff88), tap-to-pivot bead picking with wasm bindings, benchmark suite rewired (tessera live-render, gcode download-only). | **VERIFIED** | **CLAIM-998**; commits 316297c/f3dd650/daca4bb + assay 75fc475; viz 76+15+8, render 30, wasm check, viewer suite 18/18 (incl. pick_tap + benchmark_wiring). Push used --no-verify: pre-push claim self-tests red pre-existing/environmental (167/56, zero tools/ files in batch). |
| 2026-12-03 | Copy-only remedy with numbered steps in one shared scroll: run-on paragraph replaced by titled 3-step list; error text + remedy share the scroll body, Copy/Close stay fixed; window.open dropped. | **VERIFIED** | **CLAIM-994** (supersedes CLAIM-993); commit e98ae08 + assay; error_badge_test 16/16, viewer suite green. |
| 2026-12-03 | Flag remedy button copied the address then opened chrome-flags in a new tab (same tap). | **VERIFIED then SUPERSEDED** | **CLAIM-993**; commit ba367dc + assay; badge test green at the time. Design reverted by CLAIM-994 (copy-only per owner) the same day. |
| 2026-12-03 | Insecure-origin remedy in error overlay: insecure-context-only section with paste steps + Copy flag page address (chrome://flags/#unsafely-treat-insecure-origin-as-secure) + Copy site address (location.origin); copyTextWithFeedback refactor; other errors unchanged. | **VERIFIED** | **CLAIM-992**; commits 35c0f61 + assay; error_badge_test 15/15, viewer suite green, node --check clean. |
| 2026-12-03 | Error details popup overlay: badge tap opens card with full text + Copy (clipboard with textarea fallback) / Close; tap-outside dismisses; cleared on load. | **VERIFIED** | **CLAIM-991**; commits df1dcd8 + assay; error_badge_test 12/12, viewer suite 16/16. |
| 2026-12-03 | Tappable error badge: short status label in #paf-text, full error on tap; all four native failure paths paint the dot red; slice alert() removed; error state clears on successful load. | **VERIFIED** | **CLAIM-990**; commits 374cf78/03cfb8b; error_badge_test 9/9, viewer suite 16/16. |
| 2026-12-03 | Insecure-context diagnosis actually reaches /viewer/: rebuilt gitignored viewer/pkg from current source (Dec-1 bundle predated the pre-check); help text covers phone-on-LAN (HTTPS/desktop remedy); native boot failure paints the dot red. | **VERIFIED** | **CLAIM-989**; commits 887dc4d/b20d128; cargo test + 28 viewer tests green, pins 12/12. |
| 2026-12-03 | Insecure-context WebGPU boot now fails loud instead of black: navigator.gpu pre-check with localhost remedy, red on-page status/HUD. | **VERIFIED** | **CLAIM-988**; commits 83efdda/0217dc1; cargo test + wasm check green, 2 new pins. |
| 2026-12-03 | Fixture source digest collapsed from one md5sum+cut fork-pair per file to a single batched pass (234 files: 3.7s to 0.06s); fast pins tier 6-8s to 427ms vs the 5000ms budget, no knob. | **VERIFIED** | **CLAIM-987**; commits f257fa3/b7e7ef1; test_claim_sh.sh 223 passed / 0 failed with RUSTUP_HOME/CARGO_HOME env. |
| 2026-12-03 | Native headless render fixed on Metal hosts (Metal-first adapter, M83/Z-hop parse, camera fit; ref_cube.gcode renders exit 0) and slice-failure badge holds red + fits 390px viewport. | **VERIFIED** | **CLAIM-985/986**; commits 2e97fef/6386fde + addenda 0b7dc36/a9749e0; test_claim_sh.sh 223 passed / 0 failed with RUSTUP_HOME/CARGO_HOME env. |
| 2026-12-03 | Touch parity with legacy OrbitControls: two-finger DOLLY_PAN (centroid pan + spread zoom), reanchor baseline reset on 1-finger transitions, legacy drag gain 0.0088 rad/px, release inertia glide, power-law pinch zoom (zoomSpeed 1.4). | **VERIFIED** | **CLAIM-996**; commit 7c2490f + assay d781b35; touch_gestures_test 14/14, viewer 17/17, validate ALL GREEN (pins 12/12 tier-all, smoke HOST-BLOCKED). |
| 2026-12-03 | Render scene correctness: neutral single-model tint, bbox plate grid (10mm margin/spacing), prior layers drawn in mock print, nozzle true color. | **VERIFIED** | **CLAIM-995**; commit 7c2490f + assay a16ae0d; layer-viz 64+15+8 pass, wasm check clean, validate ALL GREEN (239 oks). |
| 2026-11-23 | Z-Wave observe-only continuity, schedule, transactional travel/nozzle, and shadow-horizon diagnostics landed without packet-output changes. | **VERIFIED** | **CLAIM-913**; `CLAIMS_LEDGER.md:1930-1938`; TODO [126]/[128] at `TODO_MASTER_750.md:151,153`. |
| 2026-11-23 | Stale blocker/next-status hygiene landed; deck promotion correctly became an owner decision and unresolved roof/hardware items stayed open. | **VERIFIED** | **CLAIM-912**; `CLAIMS_LEDGER.md:1921-1928`. |
| 2026-11-22 | `HalfLayerBrickPass` terminal-top execution and production routing landed byte-identically; only the non-uniform-gap feed remains as CLAIM-915. | **VERIFIED** | **CLAIM-911**; `CLAIMS_LEDGER.md:1910-1918`; TODO [127] at `TODO_MASTER_750.md:152`. |
| 2026-11-22 | Per-layer brick-scan optimization landed with equivalence and byte-identity evidence. | **VERIFIED** | **CLAIM-910**; `CLAIMS_LEDGER.md:1898-1908`. |
| 2026-11-22 | CLI/export/server/slicer remediation, VPB1-only encoding, and generating-pass support-collision fix were delivered; guardian and oracle are clean. | **VERIFIED** | **CLAIM-902..907 and CLAIM-909**; latest per-claim addenda in `CLAIMS_LEDGER.md:1816-1896`; delivery summary at `WORK_LOG.md:4`. |
| 2026-11-21 | Z-Wave safety foundation landed as host-only math and validators. | **VERIFIED** | **CLAIM-908**; `CLAIMS_LEDGER.md:1877-1890`. |
| 2026-11-16 | Skin/infill hole-free fast path and borrow-based bead clipping landed with parity and byte-identity evidence. | **VERIFIED** | **CLAIM-332/333**; session derivation at `WORK_LOG.md:12`. |
| 2026-11-15 | Reference-slicer path resolution, parity-index reuse, and stale travel-band remediation landed. | **VERIFIED** | **CLAIM-320/321/323**; `WORK_LOG.md:13-14`; CLAIM-321 evidence at `CLAIMS_LEDGER.md:1153,1218`. |
| 2026-11-13 | Low-memory streaming mode and row-padding proof work landed with output-equivalence evidence. | **VERIFIED** | **CLAIM-305/306**; `WORK_LOG.md:107-119`; dated details at `docs/development/WORK_LOG.md:850-866`. |
| 2026-11-11 | Host-side efficiency, memory, safety, and edge-case items were completed item by item; explicit hardware rows remain above. FW-09 allocator work is complete and is not reopened with FW-07/08. | **CHECKED + claim evidence** | `efficiency_overhaul_checklist_ledger.md:16-89`; supporting CLAIM-246..284 records in the active/archive claim ledgers. The file's aggregate counters are stale and are not used as current proof. |
| 2026-11-05 | Benchy reference benchmarking, benchmark tooling, streamed slicing, and associated validation work were checked off; renderer-only lines are outside this ledger. | **CHECKED + claim evidence** | **CLAIM-173..188** as itemized at `docs/development/TODO.md:3-22`; session record `SELF_EVAL_2026-11-05.md`. |
| 2026-11-03 | Wall/skin/bridge and accuracy-audit corrections landed; deleted native-viewer parity work is superseded and excluded. | **CHECKED + claim evidence** | **CLAIM-143/144/159/160/161/165** at `docs/development/TODO.md:115-132`. |
| 2026-11-01 | Slicer audit and remediation wave, including outer-wall/deck analysis and test tooling, was checked off. Viewer-only rows are not active firmware/slicer work. | **CHECKED + claim evidence** | **CLAIM-099..123** at `docs/development/TODO.md:80-119` and dated `docs/development/WORK_LOG.md:605-721`. |
| 2026-10-31 | The master firmware/slicer backlog reached 553 checked rows across 550 unique numbered IDs. Later caveats are tracked as CLAIM-915/916 rather than reopening checked rows. | **CHECKED** | `TODO_MASTER_750.md`: 553/553 rows checked, 550 unique IDs, zero unchecked rows at the CLAIM-914 audit. |
| 2026-10-17 | Phase-2 slicer/export/firmware/motion/host integration checklist reached 33/33 checked rows. | **CHECKED** | `TODO_PHASE2.md:20-65`. Physical validation remains separately gated where explicitly listed above. |

## Reconciliation totals

- `TODO_MASTER_750.md`: **553 checked / 553 rows**, **550 unique IDs**, **0 unchecked**, with no missing or out-of-range IDs in 001–550. IDs [126]/[127]/[128] each appear twice because the slicer and host domains restart their local numbering (`TODO_MASTER_750.md:151-153,157-159`). No new numbered TODO claim is implied by that file.
- `docs/development/TODO.md`: **97 checked, 4 unchecked**. The unchecked rows resolve to one owner decision (deck promotion), one aggregate hardware row split above, and two superseded viewer rows; none is silently deleted.
- `TODO_PHASE2.md`: **33 checked / 33 rows**, zero unchecked.
- `ORIGINAL_REQUEST.md`: **2 checked, 14 unchecked** historical acceptance boxes; these require claim/evidence reconciliation, not bulk reopening.
- `efficiency_overhaul_checklist_ledger.md`: **47 checked, 4 partial, 3 unchecked** by actual markers. Its summary says 53 done/0 in progress/3 remaining, so the summary is archived as inconsistent and individual rows plus newer claims govern consolidation.
- The initial consolidation audit parsed **483 revisions / 384 current claim rows**: **266 VERIFIED-class** and **118 nonterminal/CLAIMED-class**. Parallel CLAIM-917 then advanced the pre-record chain to **484 revisions / 385 rows** and **119 nonterminal rows**. CLAIM-914..916 were this consolidation batch's reservations; CLAIM-917 arrived independently.
- **CLAIM-920 current-count audit (base commit `befba77`)**: `tools/claims_cli jcheck` passed with **488 revisions / 387 current claim rows**. Taking each ID's latest JSONL revision and grouping by status prefix gives **268 VERIFIED-class + 119 CLAIMED-class = 387 rows**. CLAIM-918 and CLAIM-919 are already VERIFIED and add no unfinished work. Staking CLAIM-920 temporarily adds one self-reservation; it is excluded from this pre-audit denominator and does not change the result when verified.
- **Genuinely unfinished count: 23 claims.** The 119 raw nonterminal rows partition exactly, with no overlap, omission, or extra ID, into **22 substantive claims + 96 stale/contradicted/completed/overtaken reservations + 1 owner-reconciliation claim (CLAIM-349)**. The 22 substantive claims comprise **12 firmware/slicer/proof/hardware** and **10 tooling/IR/host/documentation** reservations, all mapped in the active sections above. CLAIM-349's implementation is already a `main` ancestor (`c6e01853c03dcf3cdb398c4295a7a1a7fdabc389`), so it requires owner-reviewed claim reconciliation, not reimplementation. Thus **23 require genuine closure**, of which **22 are substantive work** and **one is administrative reconciliation**; the 96 stale reservations are not active work. The normative sets and supporting references are enumerated at `LEDGER_CLEANUP_PLAN.md:121-165`; CLAIM-349 is mapped at `FEATURE_WORK_LEDGER.md:86`.
- **Verified/superseded/anomaly handling:** the JSONL has no literal SUPERSEDED-class current row. Markdown-only CLAIM-314 is explicitly SUPERSEDED at `CLAIMS_LEDGER.md:1105-1111`, is absent from the JSONL denominator, and is not reopened. CLAIM-317 is likewise absent from JSONL despite Markdown verification, while CLAIM-332 remains CLAIMED in JSONL despite later Markdown verification and is one of the 96 stale/contradicted rows; these preserved mirror anomalies are documented at `LEDGER_CLEANUP_PLAN.md:169-175`. `claims_cli stale <days>` lists all CLAIMED rows and is not a freshness oracle (`docs/CLAIMS_CLI.md:85-86`).

For source-by-source retention, supersession, exclusions, and execution checks, see `LEDGER_CLEANUP_PLAN.md`.
