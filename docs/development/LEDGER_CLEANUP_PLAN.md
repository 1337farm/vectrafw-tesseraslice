# Feature/Work Ledger Cleanup and Source Disposition

> *md5 note (CLAIM-968): the benchy md5s quoted here were the pins on this document's date. Today's canonical pin is read from the probe's `VIR_MD5`; the 2026-11-23-era `20a9bb6f…` below is not reproducible from either the 11-22 or the 11-23 tree under the canonical slice, so it was never a then-canonical pin; treat it as a local artifact, not a gate — see docs/README.md.*
<!-- md5-note: benchy -->

**Execution claim**: CLAIM-914
**Snapshot**: 2026-11-23
**Active result**: `FEATURE_WORK_LEDGER.md` is the sole active human planning/work ledger for firmware and slicer work.

## 1. Cleanup rules

1. **Do not rewrite claim history.** `CLAIMS_LEDGER.md`, `CLAIMS_LEDGER_ARCHIVE.md`, and `claims/claims.jsonl` remain authoritative append-only evidence. Only `tools/claim.sh` may mutate the active registry and mirror.
2. **Archive in place.** Historical documents keep their paths and bodies so existing claim references and line citations remain usable. “Archived” below means removal from active navigation and status authority, not deletion.
3. **Migrate material work once.** Duplicate status narratives collapse into curated rows with claim/TODO derivation. Full evidence remains in the cited source.
4. **Preserve partial work.** A partial or unchecked historical row is migrated only when current evidence confirms a concrete remaining deliverable. Otherwise it is marked **REVIEW**, not deleted silently and not reopened automatically.
5. **Exclude unrelated material from active status.** Host-session narration, model routing, renderer-only/superseded probes, generated runtime logs, and helper-area orchestration records remain available as history but do not become firmware/slicer work.
6. **Keep boundaries intact.** No firmware behavior, device-crate source, pinned artifact, host workspace configuration, prompt-expander project, or archived renderer implementation is changed by this cleanup.
7. **Evidence is dated.** Benchmarks, audits, run logs, and checkboxes do not supersede a later claim revision or provide physical-validation closure by themselves.

## 2. Authority model after consolidation

| Role | After location | Authority |
|---|---|---|
| Active human plan/status | `docs/development/FEATURE_WORK_LEDGER.md` | Sole curated queue: ready, claimed, owner, hardware, review, and completed milestones. |
| Claim ownership and verification | `docs/development/CLAIMS_LEDGER.md` | Append-only current claim registry; no existing entry edited by cleanup. |
| Frozen claim history | `docs/development/CLAIMS_LEDGER_ARCHIVE.md` | CLAIM-001..275 and resolved BROKEN-001..007; unchanged. |
| Machine claim mirror | `claims/claims.jsonl` | Hash-chained full-snapshot revisions; integrity checked, but not treated as proof of semantic freshness. |
| Retention/removal derivation | `docs/development/LEDGER_CLEANUP_PLAN.md` | This inventory and before→after map. |
| Historical delivery/engineering narrative | `WORK_LOG.md`, `docs/development/WORK_LOG.md` | Archived in place; no independent Active/Blocked/Next authority. |
| Requirements and feature matrices | `TODO_MASTER_750.md`, `TODO_PHASE2.md`, `ROADMAP.md`, `ORIGINAL_REQUEST.md` | Historical derivation only; not live queues. |
| Audits, benchmarks, plans, and run records | Existing `docs/audit/`, `docs/testing/`, dated plan, and helper paths | Evidence or provenance only, with dates/host/commit limitations retained. |

## 3. Principal before → after map

Line references below identify the pre-cleanup source. Because historical bodies stay in place, those citations remain stable.

| Before source | Finding | After location and disposition |
|---|---|---|
| `WORK_LOG.md` | Recent deliveries mixed with stale Active/Blocked/Next queues. Lines 5-10 say “uncommitted” although line 4 records delivery; lines 15-17 retain superseded CLAIM-313/315 pending states; lines 56-119 are dated 2026-11-12 status; resolved LIVE-01 remains at line 133. | Same path, **archived delivery/session narrative**. Live rows moved to `FEATURE_WORK_LEDGER.md`; resolved and duplicate lines are not migrated. Root navigation no longer treats this file as the active queue. |
| `docs/development/WORK_LOG.md` | Detailed engineering history through 2026-11-23, duplicate current header/status, obsolete onboarding at lines 586-601, and host/session/Git-fetch runoff at lines 880-904. | Same path, **archived engineering log**. Migrate L168 and concrete blockers only; exclude host/session material from feature planning. |
| `docs/development/TODO.md` | 97 checked and four unchecked rows. Line 118 is a stale deck blocker; line 120 bundles independent hardware work; lines 121/132 are explicitly superseded viewer work. | Same path, **archived session burndown**. Deck becomes an owner row; hardware is split into triggerable rows; superseded viewer rows are excluded. |
| `docs/development/TODO_MASTER_750.md` | Title/file name says 550/750, but actual matrix has 553 checked rows across 550 unique IDs and zero unchecked rows. Items 126-128 contain landed-as caveats. | Same path, **completed feature matrix**. No numbered item is reopened. Only the explicit non-uniform-gap and separate enforcement caveats map to CLAIM-915/916. |
| `docs/development/TODO_PHASE2.md` | All 33 checkboxes checked; opening text describes the historical post-Phase-1 gap, not current missing features. | Same path, **archived Phase-2 checklist**. Migrate nothing without a fresh regression claim. |
| `docs/development/ROADMAP.md` | Fourteen architecture tasks marked Complete; this is not physical-validation evidence. The layer count and other measurements are dated. | Same path, **archived architecture roadmap**. No task becomes an active queue row. Its research-spec link is corrected without changing the roadmap content. |
| `docs/development/IMPLEMENTATION_PLAN.md` | Original ten-phase slicer plan; line 267 still says to begin Phase 1. | Same path, **archived original plan**. The operative instruction is superseded by the feature ledger. |
| `docs/development/IMPLEMENTATION_SUMMARY.md` | Point-in-time completion report with obsolete test counts and known issues at lines 147-162. | Same path, **archived completion report**. Old issues require a fresh reproducer and claim before reopening. |
| `docs/development/KICKOFF.md` | Lines 25-28 still direct an incoming agent to implement completed Tasks 1/2. | Same path, **archived bootstrap note**. Removed from active onboarding; research-spec link corrected. |
| `docs/development/ORIGINAL_REQUEST.md` | Requirements provenance with two checked and 14 unchecked acceptance boxes. Lines 105-131 contain obsolete model-routing/orchestrator/session instructions. | Same path, **archived original requirements**. Unchecked boxes are not bulk-imported; model-routing and session material is excluded from engineering status. |
| `docs/efficiency_overhaul_checklist_ledger.md` | Actual markers are 47 checked + 4 partial + 3 unchecked = 54, contradicting the 64/53/0/3 summary at lines 3-12. Timings require remeasurement. | Same path, **archived specialist campaign**. Migrate concrete on-device validation only; B5/B6/D1 and stale counters/timings become REVIEW/history. |
| `docs/efficiency_overhaul_goal_info.md` | Efficiency charter and scope, not a status record. | Same path, **retained reference charter**. |
| `FOLLOWUP_2026-11-10.md` | Historical resume/drain prompt; most open tasks are resolved or superseded. Roof-anchor and firmware triggers remain visible. | Same path, **archived follow-up**. Only SLC-ROOF-L168 and still-valid hardware derivations are linked into the active ledger. |
| `AUDIT_RESOLUTION_SUMMARY.md` | October closeout duplicating implementation/audit reports and old test totals. | Same path, **archived audit closeout**. No active rows. |
| `docs/development/SELF_EVAL_2026-11-05.md` | Durable session accountability record with traceability links at lines 3-15. | Same path, **retained dated evidence**. Its measurements are not current status. |
| `docs/development/AUTOPILOT_PLAN_2026-11-12.md` | Dated queue. Roof-anchor and old deck blocker remain at line 14; several performance items are proposals or closed/dropped. | Same path, **archived executed plan**. Migrate roof verification and updated deck state only; Q4/B1 and Q6/B3 are REVIEW, Q1 deprioritized, Q7 dropped. |
| `docs/development/AUTOPILOT_DESIGNS_2026-11-12.md` | Dated design exploration. | Same path, **archived design record**. No independent queue authority. |
| `docs/development/TRACK5_THREEJS_REMOVAL_PLAN.md` | Step A still says IN PROGRESS; its proposed new-JS bridge conflicts with the current zero-new-JS constraint. | Same path, **archived superseded plan**. Do not revive without a fresh owner decision and architecture claim. |
| `docs/development/LEAN_E2E_GAP_ANALYSIS.md` | Durable model-level versus end-to-end proof analysis. | Same path, **retained standing technical analysis**, not a queue. |
| `docs/development/PLAN_2026-11-14_CLAIMS_STORAGE_ARCHITECTURE.md` | Historical options analysis; parts of the JSONL design have landed. | Same path, **archived architecture/options record**. Current mirror contract is `docs/CLAIMS_CLI.md`. |
| `docs/development/PLAN_*.md` (other dated plans) | Executed design/implementation records, including old CLAIMED headings. | Same paths, **archived dated evidence**. Headings are not interpreted as current ownership; no bodies rewritten. |

## 4. Testing, audit, benchmark, and generated-log inventory

| Source class | After disposition |
|---|---|
| `docs/testing/TEST_INFRA.md` | Retain methodology as a historical reference; `/root/code` paths are old and are not current run instructions. |
| `docs/testing/TEST_READY.md` | Archived old baseline (219 pass/41 fail at lines 20-28); never current status. |
| `docs/testing/LOCAL_LLM_TESTING_2026-11-09.md` | Archived dated `work_intake`/Ollama run record; unrelated to active firmware/slicer status. |
| Reusable audit methods/registries: `LAYER_AUDIT_VS_SLICERS.md`, `AUDIT_AND_OPTIMIZATIONS.md`, `AUDIT_TOOLING_FLAWS.md`, `LEAN_ALGO_AUDIT_2026-11-12.md`, the AD5M hardware reference, `docs/audit/benchmarks/README.md`, and `hosts.json` | Retain as technical references. Measurements remain dated and host/commit-specific. |
| Dated audit closeouts, resolved-defect triage, deck investigations, render probes, and Q-run reports under `docs/audit/` | Archive in place as claim evidence. Do not copy resolved defects or renderer probes into the active queue. |
| Generated benchmark Markdown/CSV/JSON, root `benchmark_summary.csv`, and `docs/audit/bench_2026-11-12/` | Retain reproducible evidence only. Check host, commit, fixture, and run date before citation. Ours-only A/B reports with `None`/`n/a` comparison fields are not head-to-head Prusa results. |
| `target/logs/client.log` and `target/logs/smoke-*.json` | Generated, ignored runtime evidence. Never consolidate as feature status or commit as documentation. A clean old smoke record does not prove the current tree. |
| `/home/fff/pw` citations in claims/audits/TODOs | External/session-local helper run-log provenance only. The cleanup does not read or depend on files outside the repository. Preserve old citations, but new active rows cite committed reports or pasted command output. |
| `.agents/teamwork/` progress, handoff, and orchestration records | Historical orchestration state, not current status. The corrected `docs/audit/GAP_AUDIT_REPORT.md` supersedes the older orchestrator copy. Proposed code patches in that tree require separate provenance review and are not deleted here. |

## 5. Retained-work derivation

| Retained active row | Before location(s) | After location | Reason |
|---|---|---|---|
| SLC-CLI-HELP | `WORK_LOG.md:123,132`; `crates/vectra-cli/src/main.rs:599-603` | `FEATURE_WORK_LEDGER.md` → Planned work | Concrete, unblocked, still-visible dispatch defect. Intentionally unclaimed until a dedicated implementation claim is staked. |
| SLC-ROOF-L168 | `WORK_LOG.md:134`; `docs/development/WORK_LOG.md:878`; `AUTOPILOT_PLAN_2026-11-12.md:14`; `FOLLOWUP_2026-11-10.md:21,37` | Planned work | Existing implementation still lacks its recorded closure evidence. |
| CLAIM-915 | `TODO_MASTER_750.md:152`; `docs/development/WORK_LOG.md:37` | Claimed work | General non-uniform-gap feed explicitly remains after CLAIM-911. |
| CLAIM-916 | `WORK_LOG.md:131`; CLAIM-913 verification | Claimed work | Output-changing enforcement and physical validation are separate from completed observe-only diagnostics. |
| CLAIM-917 | `CLAIMS_LEDGER.md:1958-1962` | Claimed work | Parallel ledger-CLI workflow is distinct from CLAIM-914 and SLC-CLI-HELP; its source and protocol documentation stay with that claim. |
| CLAIM-346 | `CLAIMS_LEDGER.md:1421-1425` | Claimed work | Benchmark-tool derisking tests remain an unverified reservation. |
| CLAIM-214 and CLAIM-201 | `CLAIMS_LEDGER.md:104`; `CLAIMS_LEDGER_ARCHIVE.md:2588-2592,2666-2670` | Claimed work | High-layer delta investigation blocks promotion of the diff tool to a regression gate. |
| CLAIM-208 | `CLAIMS_LEDGER_ARCHIVE.md:2306-2311,2630-2634` | Claimed work | The specific adaptive/early-termination 2-opt proposal was not closed by later travel work. |
| CLAIM-205 / CLAIM-206 | `CLAIMS_LEDGER_ARCHIVE.md:2612-2622` | Claimed work | Audit coverage/gate documentation remains unverified. |
| CLAIM-197/199/200 | `CLAIMS_LEDGER_ARCHIVE.md:2564-2568,2576-2586` | Claimed work | Precision reporting, formal tool integration, and tolerance tightening remain separate reservations. |
| CLAIM-057 | `CLAIMS_LEDGER_ARCHIVE.md:817-824,880-886` | Claimed work | Cube evidence does not close the full Benchy dimension-threshold run. |
| CLAIM-204 | `CLAIMS_LEDGER_ARCHIVE.md:2606-2610` | Owner decisions | Explicit VIR travel serialization changes the IR contract and needs a design decision. |
| CLAIM-049P–053P and CLAIM-077 | `CLAIMS_LEDGER_ARCHIVE.md:745-788,997-1004` | Separate proof/hardware rows | Proof-gated experiments and physical rigs remain; later scaffolds do not close them. |
| CLAIM-081 | `CLAIMS_LEDGER_ARCHIVE.md:1033-1040,1222-1228`; `WORK_LOG.md:127` | Owner review | General single-hull union/merge remains deferred despite narrower skirt/silhouette fixes. |
| CLAIM-349 | `CLAIMS_LEDGER.md:1447-1451`; landed commit `c6e01853c03dcf3cdb398c4295a7a1a7fdabc389` | Owner review | Landed implementation needs owner-reviewed claim reconciliation, not reimplementation. |
| SLC-DECK-PROMOTE | `docs/development/TODO.md:118`; `WORK_LOG.md:124`; `CLAIMS_LEDGER.md:1885,1895,1917` | Owner decisions | Technical blocker superseded by three green evidence runs; promotion remains an owner choice. |
| FW-OTA-SIGN | `WORK_LOG.md:125`; `FOLLOWUP_2026-11-10.md:22` | Owner decisions | Key-provisioning policy is unresolved. |
| FW-FLASH-07 and FW-WATCHDOG-08/E4 | `WORK_LOG.md:125`; `FOLLOWUP_2026-11-10.md:23`; efficiency E4 | Hardware validation | On-device behavior remains unproven. FW-09 is not reopened because later evidence marks it complete. |
| Q9/Q10, wave/tent/arch, ironing, anchored trim | `docs/development/TODO.md:120`; `WORK_LOG.md:127`; CLAIM-059/060 and CLAIM-143 lineage | Separate hardware rows | The aggregate checkbox hid independent triggers and residuals. |
| E3, E4, F7, D3, HIL encoder, on-device PLR | `efficiency_overhaul_checklist_ledger.md:24,61,68-70,78,81` | Separate hardware rows | Physical validation remains after host-side completion. |
| REVIEW-PERF-RESIDUALS | efficiency B5/B6/D1/D3; autopilot Q4/B1 and Q6/B3 | Owner review + hardware D3 row | Open-ended proposals need fresh measurements; D3's concrete hardware measurement is retained separately. |

## 6. Removed or excluded from active status

“Removed” here means omitted from the consolidated active ledger. The original source remains archived and traceable.

| Removed/excluded content | Disposition and reason |
|---|---|
| Duplicate delivery and claim-status narratives in root `WORK_LOG.md:3-42` and the detailed development log | Retain only dated completed milestones with claim links. The registry owns per-claim evidence. |
| Superseded CLAIM-313/315 pending lines at `WORK_LOG.md:15-17` | Not migrated; later claim evidence supersedes them. No historical line is edited. |
| Resolved LIVE-01 at `WORK_LOG.md:133`, old BROKEN backlog, and old deck engineering blocker | Not migrated. Current audits/claims close them; only deck's owner-promotion decision remains. |
| Host/session/Git-fetch audit at `docs/development/WORK_LOG.md:880-904` | Excluded as machine/session-specific runoff unrelated to a firmware/slicer deliverable. |
| Model routing, load-balancer, orchestrator revival, and session-resumption narration at `ORIGINAL_REQUEST.md:105-131` | Excluded as obsolete host/orchestration configuration, not engineering work. |
| Native-viewer parity rows at `docs/development/TODO.md:121,132` and archived renderer references/probes | Excluded as explicitly superseded or outside firmware/slicer scope. Existing archived renderer files are untouched. |
| `TRACK5_THREEJS_REMOVAL_PLAN.md` as an active plan | Excluded because its new-JS strategy conflicts with current architecture and lacks a fresh owner decision. |
| Old `ROADMAP.md` measurements, `IMPLEMENTATION_SUMMARY.md` known issues/test totals, `TEST_READY.md` failure baseline, and unchecked original acceptance boxes | Not used as current status. Reopening requires current claim evidence or a fresh reproducer. |
| Efficiency summary counters/timings and open-ended B5/B6/D1 residuals | Counters are internally inconsistent and timings explicitly require remeasurement. Retained as history/REVIEW, not commitments. |
| Autopilot Q1 and Q7 | Q1 is deprioritized and Q7 was explicitly dropped; neither becomes active work. |
| `/home/fff/pw`, `.agents/teamwork`, `target/logs`, generated benchmark output, and work_intake/Ollama run records | Supporting provenance/generated evidence only; never active source of truth. |
| The 96 demonstrably stale/contradicted/overtaken claim reservations listed below | Not duplicated into new claims or the curated feature queue. Their registry revisions remain intact for owner reconciliation; semantic staleness is not rewritten as a fake SUPERSEDED status. |

## 7. Claim-chain reconciliation

Latest `(rev, seq)` per ID initially gave **118 nonterminal/CLAIMED-class rows**. Parallel CLAIM-917 added one substantive tooling row before finalization, giving **119**. They are not all active work:

| Disposition | Count | Consolidation action |
|---|---:|---|
| Substantive firmware/slicer/proof/hardware | 12 | CLAIM-049P–053P, 057, 077, 081, 204, 208, 915, 916 are each mapped in the feature ledger. |
| Substantive tooling/IR/host/documentation | 10 | CLAIM-197, 199, 200, 201, 205, 206, 214, 346, 914, 917 are each mapped in the feature ledger. |
| Stale, contradicted, completed, or overtaken | 96 | Excluded from active work and enumerated below; history retained. |
| Owner review/reconciliation | 1 | CLAIM-349 is landed but lacks a verification/reconciliation addendum. |
| **Total** | **119** | No substantive reservation is silently discarded or duplicated. |

The **96 stale/overtaken reservations** partition as follows. These are semantic dispositions derived from later evidence; the JSONL currently has zero literal SUPERSEDED-class rows.

1. **Resolved legacy defects, viewer work, and audit overhaul — 20.** The archive index resolves BROKEN-001..007, the 2026-11-01 addendum verifies the viewer/audit wave, and later addenda close the defect work (`CLAIMS_LEDGER_ARCHIVE.md:9-13,605-630,1387-1419`). CLAIM-026 is included because its acceptance evidence is green even though one summary omitted it.

   `BROKEN-001 BROKEN-002 BROKEN-003 BROKEN-004 BROKEN-005`
   `CLAIM-022 CLAIM-023 CLAIM-024 CLAIM-025 CLAIM-026`
   `CLAIM-027 CLAIM-028 CLAIM-029 CLAIM-030 CLAIM-031`
   `CLAIM-032 CLAIM-033 CLAIM-034 CLAIM-035 CLAIM-036`

2. **Completed proof-matrix umbrellas and Q-task reservations — 12.** Their child work landed through the later proof/implementation claims; the umbrellas are not twelve new research assignments (`CLAIMS_LEDGER_ARCHIVE.md:637-742,790-950,1006-1013,1051-1058,1069-1076,1159-1166,1177-1184,1213-1220,1270-1277,1288-1295,1804-1810`).

   `CLAIM-037 CLAIM-038 CLAIM-039 CLAIM-040`
   `CLAIM-041P CLAIM-042P CLAIM-043P CLAIM-044P`
   `CLAIM-045P CLAIM-046P CLAIM-047P CLAIM-048P`

3. **Superseded early triage/tooling/render reservations — 20.** Later support, proof, skirt/deck, ironing, and viewer claims contradict or close these reservations. CLAIM-140 and CLAIM-162 also have their own verification addenda (`CLAIMS_LEDGER_ARCHIVE.md:1141-1148,1387-1419,1472-1478,1752-1762,1904-1906`).

   `CLAIM-062 CLAIM-066 CLAIM-072 CLAIM-073 CLAIM-074`
   `CLAIM-075 CLAIM-079 CLAIM-082 CLAIM-084 CLAIM-088`
   `CLAIM-089 CLAIM-096 CLAIM-098 CLAIM-108 CLAIM-111`
   `CLAIM-113 CLAIM-114 CLAIM-115 CLAIM-140 CLAIM-162`

4. **Reconciled slicer backlog and duplicate investigations — 13.** Explicit regression/gate decisions close the travel, clamp, offset, and EFC topics. CLAIM-195/202/217 are the same layer-9 topic; CLAIM-196/207 are overtaken performance umbrellas (`CLAIMS_LEDGER.md:100-107`; `CLAIMS_LEDGER_ARCHIVE.md:1882-1887,2179-2185,2335-2340`).

   `CLAIM-195 CLAIM-196 CLAIM-198 CLAIM-202 CLAIM-203`
   `CLAIM-207 CLAIM-209 CLAIM-210 CLAIM-211 CLAIM-212`
   `CLAIM-213 CLAIM-216 CLAIM-217`

5. **Later Lean, profiling, protocol, and performance reservations with closure evidence — 31.** Later addenda and claims close or overtake these rows. CLAIM-383 is an unverified duplicate of verified CLAIM-384; CLAIM-277/278 are published/overtaken planning umbrellas, not broad active ownership (`CLAIMS_LEDGER.md:76-84,257,330-423,501-652,678-1050,1278-1279,1762-1810`).

   `CLAIM-271 CLAIM-276 CLAIM-277 CLAIM-278`
   `CLAIM-286 CLAIM-287 CLAIM-288 CLAIM-289 CLAIM-290`
   `CLAIM-293 CLAIM-294 CLAIM-295 CLAIM-296 CLAIM-297`
   `CLAIM-298 CLAIM-299 CLAIM-300 CLAIM-301 CLAIM-302`
   `CLAIM-303 CLAIM-304 CLAIM-305 CLAIM-307 CLAIM-308`
   `CLAIM-332`
   `CLAIM-380 CLAIM-381 CLAIM-382 CLAIM-383 CLAIM-384 CLAIM-385`

## 8. Ledger integrity findings and stop conditions

- `tools/claims_cli jcheck` passed at the initial consolidation audit: **483 records, 384 current claim rows**. Parallel CLAIM-917 advanced the pre-record chain to **484 records, 385 claim rows**, also green. This proves hash-chain parse/integrity, not that every old CLAIMED state is semantically fresh.
- The older Markdown checker reports preserved historical anomalies: duplicate CLAIM-293 headings and malformed VERIFIED addendum dates for CLAIM-317/332 (ledger headings at `CLAIMS_LEDGER.md:471,491,1199,1278`). These are **owner-review/parser-compatibility issues**. Cleanup does not silently rewrite append-only entries.
- **CLAIM-317 is absent from the JSONL mirror** even though its Markdown verification exists at `CLAIMS_LEDGER.md:1199-1200`. It is not migrated or used for new registry mutation until the owner reconciles that missing record through the claim tooling.
- **CLAIM-332 remains CLAIMED in JSONL but has Markdown verification** at `CLAIMS_LEDGER.md:1278-1279`; it is classified as stale/contradicted, not reopened. CLAIM-293's latest JSONL revision governs its duplicate administrative identity.
- JSONL status and later Markdown addenda must agree before either is used to infer active work. A hash-valid but stale CLAIMED snapshot is not reopened automatically.
- If a chain parse/hash failure, missing revision, or unresolved status contradiction affects a row being migrated, stop registry mutation for that row and flag it for owner review. Do not repair history by hand.
- Known `claims_cli stale <days>` semantics are not a freshness oracle; the tool documentation says the date comparison is not applied. No active row is derived from that command alone.

## 9. Execution and verification procedure

1. Add the consolidated feature ledger and this disposition map.
2. Point `docs/README.md` and repository `AGENTS.md` at the feature ledger and identify historical logs as archives. CLAIM-917 separately owns `docs/CLAIM_PROTOCOL.md` and `docs/CLAIMS_CLI.md`; this cleanup leaves those files to that parallel claim.
3. Correct only the two broken research-spec links in the archived roadmap/kickoff documents. Do not rewrite their queues or claim history.
4. Confirm every active row has a claim, explicit READY-next-claim action, owner decision, hardware trigger, or REVIEW disposition.
5. Recompute checklist totals and compare them with the migrated rows.
6. Run `tools/claims_cli jcheck`; run the legacy Markdown checker read-only and report its known historical anomalies rather than editing the registry.
7. Run repository-local documentation/link checks and `tools/validate.sh`; verify a documentation-only diff and zero firmware source changes.
8. Verify `origin/main...HEAD`, working-tree state, the four foreign stashes, and `target/benchy.vir` MD5 `20a9bb6f5e3ca65ef524802bb6c54d60` before recording CLAIM-914.

No claim-registry completion is asserted until those checks and the mandatory `tools/claim.sh record CLAIM-914` push succeed.
