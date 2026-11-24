# VectraFW & TesseraSlice: Next Session Kick-Off Guide

This repository contains the bare-metal firmware (`firmware/`) and native streaming slicer (`crates/tessera-slicer`) for the Flashforge Adventurer 5M (CoreXY, 220 × 220 × 220 mm).

## Definitive Reference Documents
1. **[`ROADMAP.md`](./ROADMAP.md)**: Prioritized engineering TODO list ranked strictly from most difficult mathematical/embedded challenges (Tier 1) down to tooling and viewer features (Tier 4).
2. **[`RESEARCH_SPEC.md`](../architecture/RESEARCH_SPEC.md)**: Deep mathematical derivations and pseudocode for all 5 Pillars (Quintic $C^4$ splines, Non-Newtonian melt rheology, Spatially-varying CoreXY modal map & FIR morphing, 1D/2D transient thermal reptation healing, and 64-byte `.vir` binary stream).

---

## Workspace Quick Verification
```bash
# 1. Check workspace builds cleanly
cargo check --workspace

# 2. Run test suite
cargo test --workspace

# 3. Build all 3 bare-metal firmware binaries (Mainboard, Toolhead, Host)
bash scripts/build-bare-metal.sh
```

---

## Active Task Instruction for Incoming Agent
Begin implementing **Task 1** and **Task 2** from [`ROADMAP.md`](./ROADMAP.md):
- **Task 1**: Implement the spatially-varying CoreXY modal map $K(x,y)$ and energy-preserving glitch-free FIR shaper filter state transformation in `crates/vectra-motion`. Reference: `RESEARCH_SPEC.md` Section 3.
- **Task 2**: Implement the Carreau-Yasuda non-Newtonian shear-thinning and Barus die swell compensator, along with proactive differential flatness backpressure flow control $\Delta P(t)$ in `crates/vectra-motion/src/melt_pool_physics.rs`. Reference: `RESEARCH_SPEC.md` Section 2.
