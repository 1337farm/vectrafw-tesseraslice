# Lean end-to-end gap analysis — why the contract is model-level + bridge-pinned, not a proved implementation

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy -->

**CLAIM-307** (2026-11-14). Trigger: the owner asked for the root reason the
slicer's Lean verification is not a full end-to-end proof of the
implementation. This document is the standing, honest answer; it also records
what WAS closed (the composed span bounds, same claim) and what a full e2e
proof would actually require.

## The current architecture in one paragraph

Every feature is authored twice: as a Lean 4 model (core-only, milli-mm
`Int`, kernel-decidable statements) and as hand-written `no_std` Rust (the
shipped artifact). The two are tied by the **executable contract bridge**:
`lean/ContractDump.lean` imports the real Lean modules and prints
`key=value` pins; `contract_pins.golden.txt` freezes the Lean side;
`crates/vectra-cli/tests/lean_contract_bridge.rs` re-derives every pin from
the real Rust code (formula mirrors or, better, real call-level seams) and
fails on drift in either direction. That is a **test-time equivalence
enforcement**, not a proof of the implementation.

## Root causes (why not end-to-end)

### (a) There is no Lean→Rust extraction path — and the deliverable is the Rust

Lean 4 compiles to its own runtime (and C via `leanc`), not to idiomatic
`no_std` Rust. The project's deliverable is bare-metal Rust whose performance
is the point (the project instruction justifies Rust *by* proof correctness,
but the artifact is still Rust). With no verified compiler from Lean defs to
the Rust subset in use (alloc, slices, f64, iterators), the implementation is
necessarily hand-written, and equivalence can only be *checked*, not
*inherited*. A proof of equivalence would need either a deep-embedding of the
Rust subset in Lean plus a refinement proof per function, or an extraction
pipeline that does not exist in the ecosystem today.

### (b) Core-only toolchain (deliberate) removes real analysis

The project runs Mathlib-free (fast bootstrap, small audit surface — CLAIM-271
installs plain Lean 4.35.0 from GitHub releases). Core Lean has `omega`,
`decide`, and integer lemmas, but no analysis, no measure theory, no float
theory. Consequences, all worked around by modeling discipline:

- Everything is lifted to **milli-mm `Int`** so statements kernel-decide
  (e.g. `chordDs`, `deflectPt`, the slab pins). The price: the model proves
  facts about the *model*, and the bridge carries the model→implementation
  load.
- Missing core lemmas must be hand-derived (`Int.ediv_mul_le` +
  `Int.ediv_nonneg` + `Int.mul_le_mul_of_nonneg_right` chains in
  `SlicerBridging.chord_ds_mul_bound`; the local `mul4` helper in
  `SlicerAdhesion` because core has no `Int.mul_mul_mul_comm`).

### (c) The f64 gap

The Rust ground truth computes in IEEE-754 doubles, including documented
deterministic quirks (e.g. `cos_f32(0)` = 1.0000036 scaling chord lattices,
CLAIM-288). Core Lean's `Float` has no usable equational theory; proving
"the f64 program implements the Int model within ε" requires a formalization
of float rounding plus a per-operation error analysis — Mathlib-scale work.
Today this gap is closed **empirically**: exact-formula mirrors plus
truncation-agreement pins (e.g. `(10.0/23.0*1000.0) as i64 == 434` vs the Int
floor) in the bridge test.

### (d) The epsilon/degeneracy gap

The parity predicate bails on near-degenerate contact (`+1e-12` denominator
guard, `+1e-9` boundary z tolerance, edge-inclusive barycentric
containment). These guards are *extra-logical* with respect to the clean
mathematical predicate: formalizing them means proving the implemented
predicate is total and agrees with the mathematical even-odd predicate except
on measure-zero degeneracies — a real-analysis statement core Lean cannot
state comfortably. The CLAIM-294 boundary convention (boundary z counts as
air, matching the half-open slab `[6,8)`) was reconciled by **convention
pinning**, not by a degeneracy theorem.

### (e) The pipeline-composition gap

Each stage has a Lean model + bridge pins (16 modules, 198 golden lines), but
a whole-slice theorem ("STL bytes in → `.vir` bytes out, with properties")
would need a deep embedding of the ~30-stage pipeline and its alloc-heavy
data structures, plus all of (a)–(d) at once. The per-stage contract approach
is the tractable approximation: composition is currently witnessed by
end-to-end gates (`LEAN-ALGO-AUDIT` invariant checks over the real slice,
property tests, byte-level md5 pins on fixture outputs) rather than a
composed proof.

### (f) Why the bridge is the right substitute under the autopilot protocol

The bridge converts "proof of implementation" into a **drift alarm** with
CI-time cost (~3 s warm): any semantic edit on either side fails a test. The
residual risk is precisely the case where both sides drift *identically*
(the same wrong formula mirrored on both sides). Mitigations:

1. **Ground-truth rule**: Lean defs are authored by *reading* the Rust, and
   Rust stitches call real functions (CLAIM-289's seam-extraction precedent)
   rather than re-implementing formulas wherever possible.
2. **Independent semantic gates**: `LEAN-ALGO-AUDIT` invariant checks run on
   real slices; property tests (e.g. the one that caught PR #46's
   line-vs-segment bail bug) test the Rust against itself.
3. **Byte-level output pins**: fixture md5s catch any output-visible change
   and force it to be documented (CLAIM-304: +132 B, filament identical).

## What this claim closed

The composed span-level bound for the bridge lattice existed only as prose
("a span overestimates its void crossing by < 2·ds"). On restatement that is
**loose and imprecise**: both detected span edges land within one cell to the
RIGHT of the true boundaries, so the emitted span is a rightward *shift* of
the true void — length error ≤ `ds` upward, < `ds` downward (it can
*underestimate*). Now proved in `lean/SlicerBridging.lean`, core-only,
sorry-free:

- `spanDetectedEdgesWithinOneCell`: leading edge late by `[0, ds)`, trailing
  edge late by `(0, ds]` (omega).
- `spanLengthErrorBounded`: `(detected − true) ≤ ds ∧ (true − detected) < ds`
  (omega).

The module docstring was corrected accordingly (the "≤ 2·ds" prose bound was
replaced by the precise statement + theorem references).

## What full e2e would take (ranked)

1. **Mathlib (or a float formalization)** — unlocks (c) and most of (d).
   Cost: toolchain weight, build time; contradicts the current core-only
   posture, so it should be an isolated module set if ever.
2. **A refinement layer**: embed the used Rust subset in Lean, prove
   `bridging.rs`-style functions refine their Lean defs. Cost: high per
   function; would start with the highest-risk stages (parity, winding).
3. **Extraction**: generate the hot loops from Lean (Lean→C via `leanc` is
   real; Lean→no_std Rust is not). Only worth revisiting if the project ever
   accepts C FFI for proven kernels.
4. **Composed pipeline theorem**: needs 1–3 plus a pipeline embedding;
   the per-stage bridge + e2e audit gates remain the pragmatic substitute.

## Ledger-hygiene side note (verified during this claim)

CLAIM-305's addendum states "benchy md5 `24ca14d8…` byte-identical on HEAD".
That run's A/B control was a `de58666` trial clone — i.e. a baseline that
*predates* CLAIM-304's documented output change (new md5 `ea0a39af…`,
+132 B, filament identical). The doubled sample step is present on current
master (`bridging.rs` line 621), so `24ca14d8…` cannot be byte-identical on
current master for the same command; the claim's byte-identity evidence is
valid only against its own pre-CLAIM-304 baseline. Not a code regression — a
stale cross-reference between agents' ledger entries.

## Verification (CLAIM-307 gates)

- `lake build` (full, 17 roots): exit 0; `SlicerBridging` zero `sorry`/`admit`.
- Golden unchanged (the new theorems are quantified; no new executable pins).
- No Rust code touched → benchy md5 `ea0a39af…` (release `optimize`) holds by
  construction; suite spot-checked 6/6.
