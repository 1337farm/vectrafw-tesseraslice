# Fast Gate — Release Certification (method references, no re-runs)

**Status:** RELEASE CANDIDATE
**Method:** Certification by reference to existing ledger evidence only. No new
`cargo` runs were executed for this document. All counts and measurements below
are cited from `docs/development/CLAIMS_LEDGER.md` entries listed per line.
**Scope:** Fast gate (dev-lib + focused proof tests + cube audits). Benchy nightly
is WARN-only and does not block this release.

## 1. Test evidence (by reference)

| Suite / test | Result (cited) | Ledger source |
|---|---|---|
| `tessera-slicer --lib` | 312 passed / 0 failed | CLAIM-099 |
| `tessera-export` | 26 passed / 0 failed | CLAIM-099 |
| `test_slice_viz` | 10 passed / 0 failed | CLAIM-097 (via CLAIM-099/095 chain) |
| `test_half_plane` | 4 passed / 0 failed | CLAIM-071 (via CLAIM-095) |
| `test_layer_proof_golden` | 5 passed / 0 failed | CLAIM-078 (via CLAIM-095) |
| `test_support_minvoid` | 4 passed / 0 failed | CLAIM-085 (via CLAIM-095) |

Notes:
- CLAIM-099 records the final full dev gate green (wall+skirt+veto+ironing
  coexist) covering the `tessera-slicer --lib` 312/0 and `tessera-export` 26/0
  counts.
- CLAIM-095 records the fast gate green (support_minvoid + golden + half_plane,
  13/13) covering `test_support_minvoid` 4/0, `test_layer_proof_golden` 5/0, and
  `test_half_plane` 4/0.
- CLAIM-097 records the slice-viz fuzz fix (10/10) covering `test_slice_viz`
  10/0.
- CLAIM-085 records the support min-void regression test lock-in.
- CLAIM-078 records the layer proof golden test (Q7 regen).
- CLAIM-071 records the half-plane conformance proof (Q8 foundation).

## 2. Cube audit evidence (by reference)

| Audit | Result (cited) | Ledger source |
|---|---|---|
| `dimension_audit` (calibration cube) | PASS, mean −0.0142 | CLAIM-064 |
| `support_audit` (cube) | inside == 0 | CLAIM-065 / CLAIM-083 |
| `layer_proof_audit` (cube Q4-GATE) | PASS, solid miss 0.0896 | CLAIM-094 / CLAIM-101 |
| `audit_print` (cube) | Outer Wall 6/6 + Double-Sided 7 ok / 0 FAIL | CLAIM-086 |
| `census_audit` (cube) | mode = W | CLAIM-054 |

Notes:
- CLAIM-064: Q1 dimension measured + wall-path divergence proven (cube PASS).
- CLAIM-065: Q5 bleed sweep measured (cube PASS, overhang WARN, no inside-solid).
- CLAIM-083: Support min-void filter implemented (Q5 close-out).
- CLAIM-094: Solid-only Q4 scoring (sparse n/a, solid miss 0.09; exact cited
  value 0.0896 per CLAIM-101 chain).
- CLAIM-101: Q4 cube proof addendum in the CLAIM-094 chain.
- CLAIM-086: DS n/a rule fixed — sparse n3==0 now n/a (cube PASS: OW 6/6, DS 7
  ok / 0 FAIL).
- CLAIM-054: Census streaming module implemented (cube mode=W).

## 3. Thresholds table

| Check | Threshold |
|---|---|
| Q4 solid miss | < 0.12 |
| Q4 double | < 0.25 |
| Q4 phantom | == 0 |
| DS role4 | < 0.02 |
| Dimension \|mean\| | ≤ 0.08 |
| Dimension \|p95\| | ≤ 0.15 |
| Support inside | == 0 |

Cited cube results satisfy these thresholds: solid miss 0.0896 < 0.12
(CLAIM-094/101), dimension mean −0.0142 within \|mean\| ≤ 0.08 (CLAIM-064),
support inside == 0 (CLAIM-065/083), `audit_print` cube OW 6/6 + DS 7 ok / 0
FAIL (CLAIM-086).

## 4. Release disposition

- **Fast gate: RELEASE CANDIDATE.** All fast-gate suites and cube audits listed
  above are cited PASS at their thresholds per the ledger entries referenced.
- **Benchy nightly: WARN-only.** Benchy `audit_print` / `audit_segments_vs_mesh`
  nightly findings do not gate this release; track as warnings only.
- **No re-runs performed.** This document certifies by method reference to the
  ledger evidence cited; no `cargo test` or `cargo run` commands were executed
  to produce it.
