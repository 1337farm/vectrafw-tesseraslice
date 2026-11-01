# Frozen Tree — Slicing-Behavior Freeze

HEAD: `956e0b627e98962c432cbdaa043a5ec8ce06f14e`
Date (UTC): `2026-11-01 22:33:21 UTC`

Method: read-only (`git rev-parse HEAD`, `git status --short`, `grep -n` + targeted `read`). No code modifications. No cargo build/run.

## git status
```
 M crates/tessera-export/src/layer_proof.rs
 M crates/tessera-slicer/src/solid_layers.rs
 M docs/development/CLAIMS_LEDGER.md
?? docs/audit/FAST_GATE_RELEASE.md
```

## Frozen behavior files
No slicing-behavior edits are allowed to the following files until nightly benchy verdict (per next-phase-freeze-plan):

- `crates/tessera-slicer/src/pipeline.rs`
- `crates/tessera-slicer/src/adhesion.rs`
- `crates/tessera-slicer/src/ironing.rs`
- `crates/tessera-slicer/src/polygon_clipper.rs`

## Behavior-guard proofs (read-only grep, one line each)
- Wall `(k+0.5)w`: `crates/tessera-slicer/src/polygon_clipper.rs:475`: `let offset = -(k as f64 + 0.5) * wall_width_mm;`
- Phase-1 drain: `crates/tessera-slicer/src/pipeline.rs:2237`: `// drain every island's phase-1 group globally first, then emit all`
- Veto guard: `crates/tessera-slicer/src/pipeline.rs:429`: `/// BROKEN-005 generating-pass whole-bead veto (design:`
- Ironing cap: `crates/tessera-slicer/src/ironing.rs:44`: `max_time_s_per_mm2: 0.15,          // 0.15 s/mm² time-budget cap`
