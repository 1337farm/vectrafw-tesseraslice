# Native Renderer Audit — `tessera-render` (wgpu + WGSL, zero JS)

Date: 2026-11-02. Scope: `crates/tessera-render` only (struct, buffers,
pipeline, both shaders, tube LODs, frustum, batching). No code changed by
this audit except a `Globals` layout doc-pin (comment-only).

## 1. Layout triple-match (struct ↔ buffer layout ↔ WGSL) — PASS

| Field | Rust offset | Layout loc/off/fmt | WGSL loc/type |
|---|---|---|---|
| `start_pos` | 0 | 3 / 0 / f32x3 | `@3 vec3<f32>` |
| `line_type` | 12 | 4 / 12 / uint | `@4 u32` |
| `end_pos` | 16 | 5 / 16 / f32x3 | `@5 vec3<f32>` |
| `extrusion_width` | 28 | 6 / 28 / f32 | `@6 f32` |
| `layer_height` | 32 | 7 / 32 / f32 | `@7 f32` |
| stride | 48 | 48 | — (implicit) |

Pinned by `instance_layout_is_48_bytes_16_aligned_with_shader_offsets` and
`buffer_layouts_match_instance_and_vertex_strides`. Vertex triple
(pos/nrm/profile arrays → loc 0/1/2 → `VertexInput`) matches the same way.

## 2. Vertex shader math — PASS with one note

- Orthonormal basis: `right = normalize(cross(forward, up_ref))`,
  `up = normalize(cross(right, forward))`. Right-handed, unit length.
- Pole guard: `up_ref` flips to +X when `|forward.z| > 0.99` — no degenerate
  cross product on vertical moves (Z-hops).
- Zero-length guard `max(len, 0.0001)` + CPU degenerate-drop in the builder
  (`len_sq > 1e-12`): defense in depth, both sides tested.
- Normal rescale (`n.x/w`, `n.y/h`, normalize) is the correct inverse-transpose
  for the non-uniform ellipse scale.
- NOTE (no change): `line_type == 1` (inner walls) has no roughness branch and
  falls through to base 0.35 — same as the brief's spec. If inner walls ever
  look identical to outers under grazing light, pin an explicit `1.0` arm.

## 3. Fragment shader — one real finding (F1), rest PASS

- ACES coefficients are the standard Narkowicz fit; output clamped [0,1].
- Aniso spec (`TdotH`, `spec_power` 64→8 by roughness) is Kajiya-Kay-shaped
  and can never NaN (`max(0,...)`, roughness clamped).
- SSS wrap/rim/ambient are bounded; `seam_ao` in [0.35, 1].
- **F1 (FIXED 2026-11-02): symmetric seam AO over-darkened crowns.**
  Was `mix(0.35, 1.0, 1 - |p|^2.5)`, darkening both poles to 35%. Now
  asymmetric: `ao_bot = mix(0.35, 1.0, ...min(p,0)...)` (deep contact groove)
  times `ao_top = mix(0.80, 1.0, ...max(p,0)...)` (shallow crown groove).
  Pinned by `seam_ao_is_asymmetric_deep_bottom_shallow_crown` (formula text
  + absence of the old line). Visual A/B on a solid top still wants the
  preview binary on GPU hardware.

## 4. Pipeline configuration — PASS

- `RenderConfig::default()` = MSAA 4x + HDR. Override `TONEMAP_DIRECT`
  correctly inverts `hdr` (HDR emits linear for the resolve pass).
- Depth `Depth24Plus` + `Less` + write: opaque tubes sort correctly.
- Cull off by design (a flipped joint never punches a hole) — correct for
  closed swept tubes.
- Risk noted: an HDR caller that skips the tonemap pass gets washed-out linear
  output. The resolve pass is one call (`create_tonemap_pipeline`); wire it in
  the preview binary, not here.

## 5. Gaps (all tracked, none blocking the crate)

1. **No preview binary yet** — the crate is headless. `vectra-preview`
   (winit + surface + `.vir` via `tessera-export` + this pipeline) is the next
   build; until it exists, no pixel has ever passed through this shader.
2. **No depth/MSAA-resolve/sampler constructor helpers** — ~25 lines total;
   add with the preview binary against the real surface formats.
3. **No LOD→bucket binding** — `TUBE_SIDES_INFILL/HERO` exist and are tested,
   but the per-bucket mesh choice lives with the future caller.
4. **`Globals.view_proj` must be column-major** (`m[col][row]`, matching WGSL
   `mat4x4`); now pinned in the `Globals` doc comment.

## 6. Test evidence

`cargo test -p tessera-render`: 12 → 18 passing across this batch (layout,
Pod roundtrip, role tags ×25, role codes 0–12/13/255 + tag/code agreement,
builder averaging/degenerates/closed-loop, batch bucketing, tube counts/
normals/winding/LOD profiles, naga parse of both shaders + entry points,
layout strides, Globals 96B, frustum unit/normalization/inside/outside/
straddle/degenerate/translated, config mapping). `cargo clippy
-p tessera-render --all-targets`: 0 warnings.
