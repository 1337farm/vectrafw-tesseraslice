//! `.vir` → render instances: tessellate each packet's quintic, derive bead
//! width from the area polynomial, and bucket by shader line type. Separate
//! playback metadata retains packet order and tick-derived timing.
//!
//! Width math: `area_poly = [a0, ...]` is bead cross-section area in mm²
//! (`vectra_core::vectra_ir`), so `width = a0 / layer_height`, where the layer
//! height comes from consecutive layer elevations (`z_nm`). Degenerate pieces
//! are omitted from draw geometry; timed stationary pieces remain in playback.
//!
//! The contract mirrors the removed desktop parser (it cannot be depended on
//! directly); headless stats stay byte-identical for the same `.vir`.

use std::ops::Range;
use tessera_export::vir_container::{VirPrefix, VirReader};
use tessera_render::ToolpathSegmentInstance;
use vectra_core::hardware_map::toolhead_eboard::ENDSTOP_ORIGIN_MM;

const TICK_SECONDS: f32 = 0.000_250;
/// Travel speed for derived inter-packet jumps (mm/s). Derivation: typical
/// FDM travel feedrates sit in the 100-150 mm/s band (PrusaSlicer default
/// travel is 130 mm/s, Bambu/Cura defaults higher); 120 mm/s is a
/// conservative in-band value. It only sets playhead dwell of derived
/// travels, pinned numerically by the jump-derivation tests below.
const TRAVEL_SPEED_MM_S: f32 = 120.0;
/// Drawn travel hairline section (mm): identical to the gcode-path
/// `push_travel` hairline (`viz.rs`) so `.vir`-derived travels and `.gcode`
/// travels render pixel-identically (thin slate-grey `line_type` 0 tubes).
/// Inside the 0.05..=2.5 mm bead clamp by construction.
const TRAVEL_WIDTH_MM: f32 = 0.12;
/// Travel tube height (mm): matches `push_travel`, not the layer height.
const TRAVEL_HEIGHT_MM: f32 = 0.12;
/// 2D-degeneracy / contiguous-junction epsilon (mm^2): `1e-4` mm² (`0.01 mm` =
/// 10 µm). At bed coordinates around 110 mm, 1 ULP of `f32` is ~7.6e-6 mm, so
/// power-basis spline endpoints `p(1) = sum(poly)` routinely differ from the
/// next contiguous packet's `p(0)` by ~1e-5 mm. The old `1e-12` (1 nm) cutoff
/// turned every rounded spline junction into a fake 0.12 mm grey travel stub.
/// 10 µm sits >1000x above `f32` ULP noise and 40x below any real travel hop;
/// mirrors `push_travel` in `viz.rs`.
const TRAVEL_DEGEN_EPS_SQ: f32 = 1e-4;
/// Midpoint-chord deviation in mm below which a curved span is accepted as
/// straight. Derivation: the fixed-16 probe on benchy showed 90.7% of pieces
/// are visually straight at 0.02 mm (12.0% kept at 0.01 mm, 9.3% at 0.02 mm,
/// 7.0% at 0.05 mm); 0.02 mm sits far below the 0.4 mm bead and the finest
/// FDM step, so accepted spans are pixel-identical at phone zoom.
const SUBDIV_EPS_MM: f32 = 0.02;
/// Hard cap on pieces per packet: 2^5 bisection depth. Tight corners that
/// never fall below eps still terminate; straight packets exit after 1.
const SUBDIV_MAX_PIECES: usize = 32;

/// One tessellated segment in original packet order. Draw instances remain
/// role-bucketed; a timed stationary packet has no instance but retains its
/// position, role, and duration for model playback.
///
/// Heat fields carry the per-span bead-physics result (see
/// `viz::bead_physics`) so model records and baked instances never rerun
/// the simulation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlaybackSegment {
    pub instance_index: Option<usize>,
    /// False for jump-derived travels (dwell- or hairline-geometry): the
    /// viz travel branches (`prefix_instances`, `panel_for` suffix, HUD,
    /// heat ambient/zero contract) key off this, never off `line_type`.
    pub extrude: bool,
    pub start_pos: [f32; 3],
    pub end_pos: [f32; 3],
    pub role: u32,
    pub duration_secs: f32,
    /// Bead temperature °C (mid-span, decay-simulated).
    pub temp_c: f32,
    /// Part-fan duty 0..1 (from the packet PWM byte).
    pub fan_01: f32,
    /// De Gennes weld-healing index 0..1.
    pub heal_dh: f32,
    /// Carreau-Yasuda-Bagley backpressure MPa.
    pub pressure_mpa: f32,
    /// Span bead width mm (area/h at tessellation).
    pub width_mm: f32,
    /// Layer height mm used for the width derivation.
    pub height_mm: f32,
    /// Retraction distance (mm) observed prior to this travel segment.
    pub retract_mm: f32,
    /// True when the preceding packet flagged `GUILLOTINE_SHEAR_WIPE`.
    pub wiped: bool,
    /// True when the source stream explicitly recorded a negative-E retraction.
    pub has_retract: bool,
}

/// One printable layer's worth of instances plus its world-space bounds.
#[derive(Clone, Debug, Default)]
pub struct FlatLayer {
    /// Layer elevation in mm.
    pub z_mm: f32,
    /// Instances in 4 contiguous buckets (outer, inner, infill, bridge).
    pub instances: Vec<ToolpathSegmentInstance>,
    /// `ranges[b]` indexes `instances` for line-type bucket `b`.
    pub ranges: [Range<usize>; 4],
    /// Jump-derived travel hairlines (5th lane, outside the 4 role buckets
    /// so `ranges`/`build_layer_instances` and LOD/hero routing never
    /// misbucket them). Thin `line_type` 0 tubes, same section as the
    /// gcode-path `push_travel` hairlines.
    pub travels: Vec<ToolpathSegmentInstance>,
    /// Packet-ordered playback, independent of the draw buckets above.
    pub playback: Vec<PlaybackSegment>,
    /// World-space bounds over all segments (for camera fit + culling).
    pub bbox_min: [f32; 3],
    /// World-space bounds over all segments (for camera fit + culling).
    pub bbox_max: [f32; 3],
}

impl FlatLayer {
    pub fn is_empty(&self) -> bool {
        // Beads AND travels both empty: a travel-only layer (sparse beads
        // linked by derived jumps, or stationary packets joined by jumps)
        // is non-empty wherever emptiness gates rendering, so layer-87-style
        // layers reach the bead pipeline instead of blanking. Truly-empty
        // layers (no beads, no travels) still read empty so `union_bbox`
        // keeps skipping them.
        self.instances.is_empty() && self.travels.is_empty()
    }
}

/// Fixed-capacity stack buffer of `[0, 1]` parameter spans for one packet.
/// Eliminates per-packet heap allocations in [`adaptive_spans`].
#[derive(Clone, Copy, Debug)]
struct SpanArray {
    spans: [(f32, f32); SUBDIV_MAX_PIECES],
    len: usize,
}

impl SpanArray {
    #[inline]
    fn new() -> Self {
        Self {
            spans: [(0.0, 0.0); SUBDIV_MAX_PIECES],
            len: 0,
        }
    }

    #[inline]
    fn push(&mut self, span: (f32, f32)) {
        debug_assert!(self.len < SUBDIV_MAX_PIECES);
        self.spans[self.len] = span;
        self.len += 1;
    }

    #[inline]
    fn as_slice(&self) -> &[(f32, f32)] {
        &self.spans[..self.len]
    }
}

impl std::ops::Deref for SpanArray {
    type Target = [(f32, f32)];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

/// Tessellation spans for one packet: intervals tiling [0,1] in order.
/// Straight packets yield exactly one span; curved packets bisect until the
/// midpoint-chord deviation falls below [`SUBDIV_EPS_MM`], capped at
/// [`SUBDIV_MAX_PIECES`] spans (tight corners terminate at the cap).
/// Shared endpoints are re-evaluated deterministically by the caller, so
/// adjacent spans always meet exactly; durations stay proportional to span
/// width. Non-finite evaluations terminate subdivision (never split).
fn adaptive_spans(pkt: &vectra_core::vectra_ir::VectraIrQuinticSplinePacket) -> SpanArray {
    let curved = pkt.poly_x[2..]
        .iter()
        .chain(&pkt.poly_y[2..])
        .chain(&pkt.poly_z[2..])
        .any(|c| *c != 0.0);
    let mut out = SpanArray::new();
    if !curved {
        out.push((0.0, 1.0));
        return out;
    }
    let mut stack = [(0.0f32, 0.0f32); SUBDIV_MAX_PIECES];
    let mut stack_len = 1usize;
    stack[0] = (0.0, 1.0);
    while stack_len > 0 {
        stack_len -= 1;
        let (a, b) = stack[stack_len];
        let m = (a + b) * 0.5;
        let s = pkt.eval_position(a);
        let e = pkt.eval_position(b);
        let mid = pkt.eval_position(m);
        let chord = [
            (s[0] + e[0]) * 0.5,
            (s[1] + e[1]) * 0.5,
            (s[2] + e[2]) * 0.5,
        ];
        let dx = mid[0] - chord[0];
        let dy = mid[1] - chord[1];
        let dz = mid[2] - chord[2];
        let dev = (dx * dx + dy * dy + dz * dz).sqrt();
        let finite = dev.is_finite()
            && s.iter().chain(e.iter()).chain(mid.iter()).all(|v| v.is_finite());
        // +1 for the two children replacing this span; cap counts final spans.
        if finite && dev > SUBDIV_EPS_MM && out.len + stack_len + 2 <= SUBDIV_MAX_PIECES {
            stack[stack_len] = (m, b);
            stack[stack_len + 1] = (a, m);
            stack_len += 2;
        } else {
            out.push((a, b));
        }
    }
    out
}

/// Flatten every layer of a `.vir` container into render instances.
/// `Err` on truncated/invalid containers (message only — no panics).
pub fn flatten_vir(bytes: &[u8]) -> Result<Vec<FlatLayer>, String> {
    let reader = VirReader::open(bytes).map_err(|e| format!("vir open: {e:?}"))?;
    let n = reader.layer_count();
    let (mut layers, _) = flatten_layer_range(&reader, 0, n, None)?;
    // Render-order contract: index 0 = bottom layer (bed first). The slicer
    // writes layers in print order, but sort by elevation so the invariant
    // holds even for a container whose entries were not stored in order —
    // anything that renders layers one at a time iterates bottom-to-top.
    layers.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(layers)
}

/// Parse one layer range `[start, start+count)` of a `.vir` container, in
/// file order with NO z-sort. Chunked loaders call this per range, concat
/// the ranges in file order, and z-sort once at the end — identical to
/// [`flatten_vir`] when the ranges tile `[0, n)`. Ranges are clamped; an
/// empty range yields no layers. The elevation delta of the first layer
/// is seeded from entry `start - 1` (first layer of the file keeps the
/// historical own-z rule).
pub fn flatten_vir_range(
    bytes: &[u8],
    start: u32,
    count: u32,
) -> Result<Vec<FlatLayer>, String> {
    let reader = VirReader::open(bytes).map_err(|e| format!("vir open: {e:?}"))?;
    let n = reader.layer_count();
    let start = start.min(n);
    let count = count.min(n - start);
    let prev = if start == 0 {
        None
    } else {
        reader.layer_entry(start - 1).map(|e| e.z_nm as f32 / 1e6)
    };
    let (layers, _) = flatten_layer_range(&reader, start, count, prev)?;
    Ok(layers)
}

/// Parse ONE layer from a partially-downloaded container for the streaming
/// loader: same [`flatten_one_layer`] worker as the range path, so streamed
/// layers render identically to the atomic parse once the download finishes.
/// `prev_z_mm` is the running elevation from previously streamed layers
/// (0.0 before layer 0); returns the layer plus the new running elevation.
pub fn flatten_prefix_layer(
    prefix: &VirPrefix,
    layer: u32,
    prev_z_mm: f32,
) -> Result<(FlatLayer, f32), String> {
    let entry = prefix
        .layer_entry(layer)
        .ok_or_else(|| format!("vir: no entry for layer {layer}"))?;
    let z_mm = entry.z_nm as f32 / 1e6;
    let packets = prefix
        .packets_for(layer)
        .map_err(|e| format!("vir layer {layer}: {e:?}"))?;
    // Entry-hop seed resolved from the same container: end (+ fan) of the
    // immediately preceding layer. Streaming arrives in file order, so
    // layer-1 is complete whenever layer is requested; unavailable (or
    // empty predecessor) -> None, identical to the range path. No caller
    // changes: web.rs keeps threading only `prev_z_mm`.
    let prev_end: Option<([f32; 3], f32)> = if layer == 0 {
        None
    } else {
        prefix.packets_for(layer - 1).ok().and_then(|pkts| {
            pkts.last()
                .map(|p| (p.eval_position(1.0), p.part_fan_pwm as f32 / 255.0))
        })
    };
    let (layer_out, next_prev, _) = flatten_one_layer(layer, z_mm, prev_z_mm, prev_end, &packets);
    Ok((layer_out, next_prev))
}

/// What one intra-layer jump `a -> b` emits. Zero-length jumps (continuous
/// extrusion path) emit nothing at all; 2D-degenerate Z-hops and non-finite
/// jumps keep playback dwell without draw geometry (the nozzle still
/// animates through them, mirroring `push_travel` + the stationary-packet
/// dwell rule).
#[derive(Clone, Copy, Debug)]
enum TravelEmit {
    /// Fully degenerate jump: no geometry, no dwell.
    Skip,
    /// Drawn hairline instance plus its timed playback.
    Draw(ToolpathSegmentInstance, f32),
    /// Dwell-only playback (duration, no geometry).
    Dwell(f32),
}

/// Derive one strictly intra-layer travel hop `a -> b` (packet `k` end to
/// packet `k+1` start, or the previous layer's end to this layer's first
/// packet start). Duration is span length over [`TRAVEL_SPEED_MM_S`] on the
/// same seconds basis as packet tick durations, so layer `dur` = beads +
/// travels. Width/height are the fixed hairline section (inside the bead
/// clamp); heat fields are ambient/zero per the viz travel contract and
/// baked downstream from the emitted `Seg`.
fn derive_travel(a: [f32; 3], b: [f32; 3]) -> TravelEmit {
    if !(a.iter().chain(&b).all(|v| v.is_finite())) {
        // Non-finite jump (mirrors the `adaptive_spans` non-finite guard):
        // no instance; minimal single-tick dwell keeps `locate` well-defined.
        return TravelEmit::Dwell(TICK_SECONDS);
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let len_sq = dx * dx + dy * dy + dz * dz;
    if len_sq <= TRAVEL_DEGEN_EPS_SQ {
        // Zero-gap / f32-rounding-noise junction (<= 0.01 mm): continuous path,
        // nothing emitted (not even dwell).
        return TravelEmit::Skip;
    }
    let dur = len_sq.sqrt() / TRAVEL_SPEED_MM_S;
    if dx * dx + dy * dy < TRAVEL_DEGEN_EPS_SQ {
        // Pure Z-hop lift/drop collapses to a 2D point: dwell duration
        // preserved, geometry skipped (viz `push_travel` agrees).
        return TravelEmit::Dwell(dur);
    }
    TravelEmit::Draw(
        ToolpathSegmentInstance::new(
            a,
            b,
            0,
            TRAVEL_WIDTH_MM,
            TRAVEL_WIDTH_MM,
            TRAVEL_HEIGHT_MM,
            TRAVEL_HEIGHT_MM,
        ),
        dur,
    )
}

/// Single-layer tessellation worker shared by [`flatten_layer_range`]
/// (full-container reads) and [`flatten_prefix_layer`] (streaming reads
/// from a [`VirPrefix`]): identical bytes in give identical layers out, so
/// a streamed model converges exactly on the atomic parse.
fn flatten_one_layer(
    li: u32,
    z_mm: f32,
    prev_z_mm: f32,
    prev_end: Option<([f32; 3], f32)>,
    packets: &[vectra_core::vectra_ir::VectraIrQuinticSplinePacket],
) -> (FlatLayer, f32, Option<([f32; 3], f32)>) {
    // Layer height from elevation delta; first layer uses its own z.
    let mut h_mm = if li == 0 { z_mm } else { z_mm - prev_z_mm };
    let prev_z_mm = z_mm;
    if !(h_mm > 0.05) {
        h_mm = 0.2; // degenerate elevation: fall back to nominal
    }
    let mut typed: [Vec<ToolpathSegmentInstance>; 4] =
        [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    // Jump-derived travel hairlines (5th lane, outside the role buckets).
    let mut travels: Vec<ToolpathSegmentInstance> = Vec::new();
    // Playback segments stored directly in packet order alongside a `u8`
    // bucket side-list (`u8::MAX` sentinel for `None` / travel / dwell items),
    // avoiding 32-bit `usize` bit-packing issues on `wasm32`.
    let mut playback: Vec<PlaybackSegment> = Vec::with_capacity(packets.len());
    let mut playback_buckets: Vec<u8> = Vec::with_capacity(packets.len());
    let mut bbox_min = [f32::INFINITY; 3];
    let mut bbox_max = [f32::NEG_INFINITY; 3];
    // Previous packet end + fan state: seeded from the previous layer's
    // last packet (`prev_end`), then chained packet-to-packet. The hop from
    // the previous layer belongs to the entering layer. Empty layers return
    // `None` below so the chain breaks there and every derived travel
    // stays strictly intra-layer (adjacent file-order layers only; never
    // synthesized across the post-flatten z-sort).
    // Layer 0 has no previous layer, so seed machine home instead: XY =
    // bed center (`ENDSTOP_ORIGIN_MM` = 110 mm per
    // `vectra_core::hardware_map::toolhead_eboard`, sampled from the
    // physical 110 mm mid-travel endstop mark; `homing_coordinator`
    // documents the origin there), Z collapsed to this layer's elevation
    // so the entry hop draws as the flat layer-0 travel hairline, and
    // part fan off (0.0) at print start. Exact-home starts Skip via the
    // existing zero-gap epsilon; empty layer 0 emits nothing; `li > 0`
    // with a broken chain stays `None` (no synthesized hops mid-print).
    let mut prev_state: Option<([f32; 3], f32)> = prev_end.or(if li == 0 {
        Some(([ENDSTOP_ORIGIN_MM, ENDSTOP_ORIGIN_MM, z_mm], 0.0))
    } else {
        None
    });
    // Set once per packet below; returned so the range loop can thread the
    // chain without re-evaluating endpoints.
    let mut cur_end: Option<([f32; 3], f32)> = None;
    let mut prev_e: Option<f32> = None;
    let mut prev_retract_mm = 0.0f32;
    let mut prev_wiped = false;
    let mut saw_retract = false;
    use tessera_render::line_type_for_role_code;
    for pkt in packets {
        // Adaptive spans tile [0,1] exactly: straight packets yield one
        // span, curved packets bisect until the midpoint-chord deviation
        // falls below SUBDIV_EPS_MM (cap SUBDIV_MAX_PIECES). Durations
        // stay proportional to param span so playback speed is unchanged.
        let spans = adaptive_spans(pkt);
        let packet_duration = pkt.duration_ticks as f32 * TICK_SECONDS;
        let mut elapsed_duration = 0.0;
        let line_type = pkt.reserved_pad; // raw role code 0..12, not bucketed
        let width = (pkt.area_poly[0] / h_mm).clamp(0.05, 2.5);
        let fan_01 = pkt.part_fan_pwm as f32 / 255.0;
        let bucket = line_type_for_role_code(pkt.reserved_pad) as usize;
        let mut s = pkt.eval_position(0.0);
        // Inter-packet jump (or entry hop): previous end -> this start,
        // emitted into playback in packet order with travel geometry in
        // the 5th lane. Dwell endpoints join the bbox (the nozzle travels
        // there during this layer); non-finite jumps cannot.
        if let Some((a, fan)) = prev_state {
            match derive_travel(a, s) {
                TravelEmit::Skip => {
                    // Snap contiguous f32-rounded junction bit-exactly to `a`
                    // so downstream swept-tube stitching shares the exact vertex.
                    if a.iter().all(|v| v.is_finite()) {
                        s = a;
                    }
                }
                TravelEmit::Dwell(dur) => {
                    for p in [a, s] {
                        for ax in 0..3 {
                            if p[ax] < bbox_min[ax] {
                                bbox_min[ax] = p[ax];
                            }
                            if p[ax] > bbox_max[ax] {
                                bbox_max[ax] = p[ax];
                            }
                        }
                    }
                    playback_buckets.push(u8::MAX);
                    playback.push(PlaybackSegment {
                        instance_index: None,
                        extrude: false,
                        start_pos: a,
                        end_pos: s,
                        role: 0,
                        duration_secs: dur,
                        temp_c: 25.0,
                        fan_01: fan,
                        heal_dh: 0.0,
                        pressure_mpa: 0.0,
                        width_mm: TRAVEL_WIDTH_MM,
                        height_mm: TRAVEL_HEIGHT_MM,
                        retract_mm: prev_retract_mm,
                        wiped: prev_wiped,
                        has_retract: saw_retract,
                    });
                }
                TravelEmit::Draw(inst, dur) => {
                    for p in [a, s] {
                        for ax in 0..3 {
                            if p[ax] < bbox_min[ax] {
                                bbox_min[ax] = p[ax];
                            }
                            if p[ax] > bbox_max[ax] {
                                bbox_max[ax] = p[ax];
                            }
                        }
                    }
                    travels.push(inst);
                    playback_buckets.push(u8::MAX);
                    playback.push(PlaybackSegment {
                        instance_index: None,
                        extrude: false,
                        start_pos: a,
                        end_pos: s,
                        role: 0,
                        duration_secs: dur,
                        temp_c: 25.0,
                        fan_01: fan,
                        heal_dh: 0.0,
                        pressure_mpa: 0.0,
                        width_mm: TRAVEL_WIDTH_MM,
                        height_mm: TRAVEL_HEIGHT_MM,
                        retract_mm: prev_retract_mm,
                        wiped: prev_wiped,
                        has_retract: saw_retract,
                    });
                }
            }
        }
        let piece_count = spans.len();
        for (piece, (u0, u1)) in spans.iter().enumerate() {
            let e = pkt.eval_position(*u1);
            // Span widths sum to 1 in exact arithmetic; the final
            // remainder absorbs f32 rounding so the sequential sum is
            // exactly the packet's tick-derived duration.
            let duration = if piece + 1 == piece_count {
                packet_duration - elapsed_duration
            } else {
                packet_duration * (u1 - u0)
            };
            elapsed_duration += duration;
            // Evaluate area_poly(u) = a0 + a1*u + a2*u^2 + a3*u^3 across the span
            // so variable-width swell (e.g. gyroid pinch flow bulge) tapers smoothly.
            let area_at = |u: f32| {
                pkt.area_poly[0]
                    + u * (pkt.area_poly[1] + u * (pkt.area_poly[2] + u * pkt.area_poly[3]))
            };
            let w0 = (area_at(*u0) / h_mm).clamp(0.05, 2.5);
            let w1 = (area_at(*u1) / h_mm).clamp(0.05, 2.5);
            let span_width = 0.5 * (w0 + w1);
            let inst =
                ToolpathSegmentInstance::new(s, e, line_type as u32, w0, w1, h_mm, h_mm);
            let len_sq = inst.len_sq();
            if len_sq > 1e-12 {
                for p in [s, e] {
                    for a in 0..3 {
                        if p[a] < bbox_min[a] {
                            bbox_min[a] = p[a];
                        }
                        if p[a] > bbox_max[a] {
                            bbox_max[a] = p[a];
                        }
                    }
                }
                // Per-span bead physics (legacy `simulateThermalProfile`
                // port): 3D span speed + packet fan/nozzle + layer Z give
                // the decayed bead temp, reptation healing and melt
                // backpressure stored on the playback record.
                let span_len = len_sq.sqrt();
                let span_speed = if duration > 1e-9 { span_len / duration } else { 0.0 };
                let (span_temp, span_heal, span_press) = crate::viz::bead_physics(
                    span_speed,
                    span_width,
                    h_mm,
                    duration,
                    fan_01,
                    pkt.target_hotend_temp_c,
                    z_mm,
                );
                let bucket_index = typed[bucket].len();
                typed[bucket].push(inst);
                playback_buckets.push(bucket as u8);
                playback.push(PlaybackSegment {
                    instance_index: Some(bucket_index),
                    extrude: true,
                    start_pos: s,
                    end_pos: e,
                    role: line_type as u32,
                    duration_secs: duration,
                    temp_c: span_temp,
                    fan_01,
                    heal_dh: span_heal,
                    pressure_mpa: span_press,
                    width_mm: width,
                    height_mm: h_mm,
                    retract_mm: 0.0,
                    wiped: false,
                    has_retract: false,
                });
            } else if duration > 0.0 {
                // A stationary timed packet is playback dwell, not draw
                // geometry. Keep it without emitting a degenerate tube.
                // Dwell carries ambient temps and no healing/pressure.
                playback_buckets.push(u8::MAX);
                playback.push(PlaybackSegment {
                    instance_index: None,
                    extrude: true,
                    start_pos: s,
                    end_pos: e,
                    role: line_type as u32,
                    duration_secs: duration,
                    temp_c: 25.0,
                    fan_01,
                    heal_dh: 0.0,
                    pressure_mpa: 0.0,
                    width_mm: width,
                    height_mm: h_mm,
                    retract_mm: 0.0,
                    wiped: false,
                    has_retract: false,
                });
            }
            s = e;
        }
        // `s` is now eval(1.0): spans tile [0,1] exactly, so the next
        // packet's jump starts here. Advance the in-layer hop source AND
        // the returned chain end (the outer loop threads the latter across
        // layers); without the former only entry-hops would ever derive.
        cur_end = Some((s, fan_01));
        prev_state = cur_end;
        prev_wiped = pkt.feedforward_flags.contains(
            vectra_core::vectra_ir::FeedforwardEventFlags::GUILLOTINE_SHEAR_WIPE,
        );
        if pkt.target_extruder_mm.is_finite() {
            if let Some(pe) = prev_e {
                let de = pkt.target_extruder_mm - pe;
                if de < -1e-4 {
                    prev_retract_mm = (prev_retract_mm - de).min(40.0);
                    saw_retract = true;
                } else if de > 1e-4 {
                    prev_retract_mm = 0.0;
                }
            }
            prev_e = Some(pkt.target_extruder_mm);
        }
    }
    let total_instances: usize = typed.iter().map(Vec::len).sum();
    let mut instances = Vec::with_capacity(total_instances);
    let mut ranges = [0..0, 0..0, 0..0, 0..0];
    for (b, bucket) in typed.into_iter().enumerate() {
        let start = instances.len();
        instances.extend(bucket);
        ranges[b] = start..instances.len();
    }
    for (seg, &bucket) in playback.iter_mut().zip(playback_buckets.iter()) {
        if bucket != u8::MAX {
            if let Some(idx) = &mut seg.instance_index {
                *idx += ranges[bucket as usize].start;
            }
        }
    }
    if bbox_min[0] == f32::INFINITY {
        bbox_min = [0.0; 3];
        bbox_max = [0.0; 3];
    }
    let layer = FlatLayer {
        z_mm,
        instances,
        ranges,
        travels,
        playback,
        bbox_min,
        bbox_max,
    };
    (layer, prev_z_mm, cur_end)
}

/// Shared per-layer packet loop behind [`flatten_vir`] and
/// [`flatten_vir_range`]. Returns the layers plus the running `prev_z_mm`.
fn flatten_layer_range(
    reader: &VirReader,
    start: u32,
    count: u32,
    prev_z_in: Option<f32>,
) -> Result<(Vec<FlatLayer>, f32), String> {
    let mut layers = Vec::with_capacity(count as usize);
    let mut prev_z_mm = prev_z_in.unwrap_or(0.0f32);
    // Entry-hop seed: end (+ fan) of the immediately preceding file-order
    // layer. None at file start or when it holds no packets: empty layers
    // break the chain (flatten_one_layer returns None for them) so every
    // derived travel stays strictly intra-layer, and any tiling of
    // [0, n) derives byte-identical entry hops to the atomic parse.
    let mut prev_end: Option<([f32; 3], f32)> = if start == 0 {
        None
    } else {
        reader.packets_from(start - 1).ok().and_then(|pkts| {
            pkts.last()
                .map(|p| (p.eval_position(1.0), p.part_fan_pwm as f32 / 255.0))
        })
    };
    for li in start..start + count {
        let entry = reader
            .layer_entry(li)
            .ok_or_else(|| format!("vir: no entry for layer {li}"))?;
        let z_mm = entry.z_nm as f32 / 1e6;
        let packets = reader
            .packets_from(li)
            .map_err(|e| format!("vir layer {li}: {e:?}"))?;
        let (layer, next_prev, next_end) = flatten_one_layer(li, z_mm, prev_z_mm, prev_end, &packets);
        prev_z_mm = next_prev;
        prev_end = next_end;
        layers.push(layer);
    }
    Ok((layers, prev_z_mm))
}

/// Union bounds over a layer slice (for camera fit).
pub fn union_bbox(layers: &[FlatLayer]) -> Option<([f32; 3], [f32; 3])> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for l in layers {
        if l.is_empty() {
            continue;
        }
        any = true;
        for a in 0..3 {
            lo[a] = lo[a].min(l.bbox_min[a]);
            hi[a] = hi[a].max(l.bbox_max[a]);
        }
    }
    any.then_some((lo, hi))
}

/// Headless summary for the `--check`-style gate and the WASM `stats()` call:
/// `(layers, instances, Option<(bbox_min, bbox_max)>)`.
pub fn stats(bytes: &[u8]) -> Result<(u32, usize, Option<([f32; 3], [f32; 3])>), String> {
    let layers = flatten_vir(bytes)?;
    let n = layers.len() as u32;
    let inst = layers.iter().map(|l| l.instances.len()).sum();
    Ok((n, inst, union_bbox(&layers)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_export::vir_container::VirWriter;
    use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

    fn straight_packet(x0: f32, x1: f32, role: u8, area: f32) -> VectraIrQuinticSplinePacket {
        // Power-basis: p(u) = c0 + c1*u; start = c0, end = c0 + c1.
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [x0, x1 - x0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0; 6],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [area, 0.0, 0.0, 0.0],
            duration_ticks: 4,
            target_extruder_mm: 1.0,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 0,
            reserved_pad: role,
            feedforward_flags: vectra_core::vectra_ir::FeedforwardEventFlags(0),
            crc32c: 0,
        };
        pkt.seal();
        pkt
    }

    fn container_with_layers(specs: &[(u64, Vec<VectraIrQuinticSplinePacket>)]) -> Vec<u8> {
        let mut w = VirWriter::new();
        for (z_nm, pkts) in specs {
            w.push_layer(*z_nm, 0, pkts);
        }
        w.finish()
    }

    #[test]
    fn flatten_straight_packet_endpoints_role_width() {
        let bytes = container_with_layers(&[(228000, vec![straight_packet(0.0, 10.0, 1, 0.084)])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].instances.len(), 1);
        let inst = &layers[0].instances[0];
        // role 1 (outer wall) → bucket 0; width = 0.084/0.228 ≈ 0.368.
        assert_eq!(layers[0].ranges[0].len(), 1);
        let w = 0.084 / 0.228;
        assert!(
            (inst.extrusion_width - w).abs() < 1e-4,
            "width = area/h, got {}",
            inst.extrusion_width
        );
    }

    #[test]
    fn flatten_curved_packet_preserves_interior_bounds_and_tick_duration() {
        let mut curved = straight_packet(0.0, 0.0, 1, 0.084);
        curved.poly_x = [0.0, 0.0, 4.0, -4.0, 0.0, 0.0];
        curved.duration_ticks = 4_001;
        curved.seal();
        let bytes = container_with_layers(&[(200000, vec![curved])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        let layer = &layers[0];

        // Adaptive: bows 1.0 mm off-chord, so it subdivides — but far fewer
        // than the old fixed 16, and spans still tile [0,1] exactly.
        // Layer 0 also gains the machine-home entry hop: [110,110,0.2] ->
        // packet start [0,0,0.2], length sqrt(110^2+110^2) at 120 mm/s.
        assert!(layer.instances.len() >= 2, "bows subdivide");
        assert!(layer.instances.len() <= SUBDIV_MAX_PIECES);
        assert_eq!(layer.playback.len(), layer.instances.len() + 1);
        let home = layer.playback[0];
        assert!(!home.extrude);
        assert_eq!(home.instance_index, None);
        assert_eq!(home.start_pos, [110.0, 110.0, 0.2]);
        assert_eq!(home.end_pos, [0.0, 0.0, 0.2]);
        let home_hop = (110.0f32.hypot(110.0)) / TRAVEL_SPEED_MM_S;
        assert!((home.duration_secs - home_hop).abs() < 1e-4);
        assert!(layer.bbox_max[0] >= 0.5);
        assert!(
            (layer
                .playback
                .iter()
                .map(|segment| segment.duration_secs)
                .sum::<f32>()
                - (4_001.0 * TICK_SECONDS + home_hop))
            .abs()
                < 1e-3
        );
        for (index, segment) in layer.playback[1..].iter().enumerate() {
            assert_eq!(segment.instance_index, Some(index));
        }
        // Spans are contiguous: each piece starts where the last ended.
        for w in layer.playback.windows(2) {
            assert_eq!(w[0].end_pos, w[1].start_pos);
        }
    }

    #[test]
    fn adaptive_gentle_arc_needs_few_pieces() {
        // 0.05 mm bow over 10 mm: midpoint deviation 0.025 mm, one bisection
        // drops children to ~0.006 mm, so 2 spans suffice.
        let mut gentle = straight_packet(0.0, 10.0, 1, 0.084);
        gentle.poly_y = [0.0, 0.0, 0.2, -0.2, 0.0, 0.0]; // bow 0.05 at u=0.5
        gentle.duration_ticks = 100;
        gentle.seal();
        let spans = adaptive_spans(&gentle);
        assert!(spans.len() <= 4, "gentle arc: {} spans", spans.len());
        // Tiles [0,1] exactly in order.
        assert!((spans[0].0 - 0.0).abs() < 1e-6);
        assert!((spans.last().unwrap().1 - 1.0).abs() < 1e-6);
        for w in spans.windows(2) {
            assert!((w[0].1 - w[1].0).abs() < 1e-6);
        }
    }

    #[test]
    fn adaptive_near_straight_packet_with_noise_coeffs_stays_single() {
        // Tiny nonzero high-order coeffs (slicer noise) must not force
        // subdivision: deviation sits far below eps.
        let mut noisy = straight_packet(0.0, 10.0, 1, 0.084);
        noisy.poly_x[2] = 1e-7;
        noisy.poly_y[3] = -1e-7;
        noisy.seal();
        assert_eq!(adaptive_spans(&noisy).as_slice(), &[(0.0, 1.0)]);
    }

    #[test]
    fn adaptive_tight_corner_hits_cap_gracefully() {
        // Hairpin bow (4 mm off-chord): bisection subdivides deeply but must
        // terminate bounded with exact tiling and no panic, wherever the
        // cap or eps stops it.
        let mut hairpin = straight_packet(0.0, 0.0, 1, 0.084);
        hairpin.poly_x = [0.0, 0.0, 32.0, -32.0, 0.0, 0.0];
        hairpin.seal();
        let spans = adaptive_spans(&hairpin);
        assert!(
            spans.len() >= 8 && spans.len() <= SUBDIV_MAX_PIECES,
            "deep but bounded: {} spans",
            spans.len()
        );
        assert!((spans[0].0 - 0.0).abs() < 1e-6);
        assert!((spans.last().unwrap().1 - 1.0).abs() < 1e-6);
        for w in spans.windows(2) {
            assert!((w[0].1 - w[1].0).abs() < 1e-6);
        }
    }

    #[test]
    fn flatten_timed_stationary_packet_retains_playback_without_draw_geometry() {
        let stationary = straight_packet(5.0, 5.0, 4, 0.084);
        let bytes = container_with_layers(&[(200000, vec![stationary])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert!(layers[0].instances.is_empty());
        // Layer-0 home entry hop first: [110,110,0.2] -> [5,0,0.2] draws
        // (2D length ~152.4 mm), then the stationary dwell as before.
        assert_eq!(layers[0].playback.len(), 2);
        let hop = layers[0].playback[0];
        assert!(!hop.extrude);
        assert_eq!(hop.start_pos, [110.0, 110.0, 0.2]);
        assert_eq!(hop.end_pos, [5.0, 0.0, 0.2]);
        assert_eq!(layers[0].travels.len(), 1);
        let playback = layers[0].playback[1];
        assert_eq!(playback.instance_index, None);
        assert_eq!(playback.start_pos, [5.0, 0.0, 0.2]);
        assert_eq!(playback.end_pos, playback.start_pos);
        assert_eq!(playback.duration_secs, 4.0 * TICK_SECONDS);
    }

    #[test]
    fn flatten_drops_degenerate_and_clamps_width() {
        let bytes = container_with_layers(&[(
            200000,
            vec![
                straight_packet(5.0, 5.0, 4, 0.084),  // zero-length: dropped
                straight_packet(0.0, 10.0, 4, 100.0), // huge area: clamped to 2.5
            ],
        )]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers[0].instances.len(), 1);
        assert!(layers[0].instances[0].extrusion_width <= 2.5 + 1e-6);
    }

    #[test]
    fn flatten_rejects_truncated() {
        assert!(flatten_vir(&[0u8; 10]).is_err());
        assert!(flatten_vir(&[]).is_err());
    }

    #[test]
    fn union_bbox_skips_empty_layers() {
        let bytes = container_with_layers(&[
            (200000, vec![]),
            (400000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&bytes).expect("flatten");
        let (lo, hi) = union_bbox(&layers).expect("bbox");
        assert!(lo[0] <= 0.0 && hi[0] >= 10.0);
    }

    #[test]
    fn flatten_layers_are_bottom_to_top() {
        // Layers rendered one at a time must go bottom-to-top: index 0 = bed
        // layer (lowest z), strictly ascending z afterwards. The slicer writes
        // in print order; the sort in flatten_vir also covers out-of-order
        // container entries.
        let bytes = container_with_layers(&[
            (228000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (456000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (684000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers.len(), 3);
        assert!(
            (layers[0].z_mm - 0.228).abs() < 1e-6,
            "layer 0 is the 0.228 mm bed layer"
        );
        for w in layers.windows(2) {
            assert!(w[0].z_mm < w[1].z_mm, "z strictly ascending bottom-to-top");
        }

        // Out-of-order container entries are still flattened bottom-to-top.
        let shuffled = container_with_layers(&[
            (684000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (228000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (456000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&shuffled).expect("flatten shuffled");
        let zs: Vec<f32> = layers.iter().map(|l| l.z_mm).collect();
        assert_eq!(zs, vec![0.228, 0.456, 0.684]);
    }

    #[test]
    fn flatten_range_tiles_atomic_when_chunked() {
        // CLAIM-1128: chunked loader parity — ranges tile [0, n), concat in
        // file order, z-sort once == atomic flatten_vir.
        let bytes = container_with_layers(&[
            (200000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (400000, vec![straight_packet(0.0, 12.0, 4, 0.084)]),
            (600000, vec![straight_packet(0.0, 14.0, 1, 0.084)]),
            (800000, vec![straight_packet(0.0, 16.0, 1, 0.084)]),
            (1000000, vec![straight_packet(0.0, 18.0, 1, 0.084)]),
        ]);
        let atomic = flatten_vir(&bytes).expect("atomic");
        let mut tiled = Vec::new();
        for start in [0u32, 2, 4] {
            let count = if start == 4 { 1 } else { 2 };
            tiled.extend(flatten_vir_range(&bytes, start, count).expect("range"));
        }
        assert_eq!(tiled.len(), atomic.len());
        tiled.sort_by(|a, b| {
            a.z_mm
                .partial_cmp(&b.z_mm)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (t, a) in tiled.iter().zip(atomic.iter()) {
            assert!((t.z_mm - a.z_mm).abs() < 1e-6);
            assert_eq!(t.instances.len(), a.instances.len());
            assert_eq!(t.playback.len(), a.playback.len());
        }
        // Clamp: start/count past the end yield no layers, never a panic.
        assert!(flatten_vir_range(&bytes, 99, 10).expect("clamp").is_empty());
        assert!(flatten_vir_range(&bytes, 5, 10).expect("clamp-end").is_empty());
    }

    #[test]
    fn flatten_layer0_home_travel_starts_at_bed_center() {
        // CLAIM-1151: layer 0 shows the travel from machine home (bed
        // center [110,110], `ENDSTOP_ORIGIN_MM`) to the first bead start,
        // flat at the layer elevation with the fan off.
        let bytes = container_with_layers(&[(200000, vec![straight_packet(0.0, 10.0, 1, 0.084)])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        let layer = &layers[0];
        assert_eq!(layer.travels.len(), 1);
        let hop = layer.playback[0];
        assert!(!hop.extrude);
        assert_eq!(hop.instance_index, None);
        assert_eq!(hop.start_pos, [110.0, 110.0, 0.2]);
        assert_eq!(hop.end_pos, [0.0, 0.0, 0.2]);
        assert_eq!(hop.fan_01, 0.0);
        let expect = (110.0f32.hypot(110.0)) / TRAVEL_SPEED_MM_S;
        assert!((hop.duration_secs - expect).abs() < 1e-4);
        // Nozzle path is contiguous: home hop ends where bead 1 starts.
        assert_eq!(layer.playback[1].start_pos, hop.end_pos);
        assert!(layer.playback[1].extrude);
    }

    #[test]
    fn flatten_broken_chain_above_layer0_stays_hop_free() {
        // CLAIM-1151: `li > 0` with no predecessor (empty layer 0 breaks
        // the chain) must NOT synthesize a home hop mid-print.
        let bytes = container_with_layers(&[
            (200000, vec![]),
            (400000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers.len(), 2);
        assert!(layers[1].travels.is_empty());
        assert!(!layers[1].playback.is_empty());
        assert!(layers[1].playback[0].extrude);
    }

    #[test]
    fn flatten_packet_starting_at_home_emits_no_hop() {
        // CLAIM-1151: a first bead starting exactly at home hits the
        // existing zero-gap epsilon -> Skip, no phantom travel.
        let mut at_home = straight_packet(110.0, 120.0, 1, 0.084);
        at_home.poly_y = [110.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        at_home.seal();
        let bytes = container_with_layers(&[(200000, vec![at_home])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert!(layers[0].travels.is_empty());
        assert_eq!(layers[0].playback.len(), layers[0].instances.len());
    }

    #[test]
    fn flatten_prefix_matches_range_and_tracks_partial() {
        // CLAIM-1136: streaming parity — layer-by-layer prefix parse equals
        // the range path (empty layers included), and a cut buffer exposes
        // only the leading complete run instead of erroring.
        use tessera_export::vir_container::{open_prefix, VirError};
        let bytes = container_with_layers(&[
            (200000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (400000, vec![]),
            (600000, vec![straight_packet(0.0, 14.0, 4, 0.084)]),
        ]);
        let prefix = open_prefix(&bytes).expect("full prefix");
        assert_eq!(prefix.layer_count(), 3);
        assert_eq!(prefix.available_layers(), 3);
        assert!(prefix.packets_for(1).expect("empty layer").is_empty());
        let mut prev = 0.0f32;
        for li in 0..3u32 {
            let (layer, next) = flatten_prefix_layer(&prefix, li, prev).expect("prefix layer");
            prev = next;
            let range = flatten_vir_range(&bytes, li, 1).expect("range");
            assert_eq!(range.len(), 1);
            assert!((layer.z_mm - range[0].z_mm).abs() < 1e-6);
            assert_eq!(layer.instances.len(), range[0].instances.len());
            assert_eq!(layer.ranges, range[0].ranges);
            assert_eq!(layer.playback, range[0].playback);
            assert_eq!(layer.bbox_min, range[0].bbox_min);
            assert_eq!(layer.bbox_max, range[0].bbox_max);
        }
        // Header + table + first block header only: table parses, no layer
        // is complete, and a shorter cut is Truncated — never garbage.
        let table_end = 24 + 3 * 32;
        let cut = open_prefix(&bytes[..table_end + 16]).expect("table prefix");
        assert_eq!(cut.layer_count(), 3);
        assert_eq!(cut.available_layers(), 0);
        assert!(matches!(open_prefix(&bytes[..10]), Err(VirError::Truncated)));
    }

    fn reference_adaptive_spans(pkt: &VectraIrQuinticSplinePacket) -> Vec<(f32, f32)> {
        let curved = pkt.poly_x[2..]
            .iter()
            .chain(&pkt.poly_y[2..])
            .chain(&pkt.poly_z[2..])
            .any(|c| *c != 0.0);
        if !curved {
            return vec![(0.0, 1.0)];
        }
        let mut out = Vec::new();
        let mut stack = vec![(0.0f32, 1.0f32)];
        while let Some((a, b)) = stack.pop() {
            let m = (a + b) * 0.5;
            let s = pkt.eval_position(a);
            let e = pkt.eval_position(b);
            let mid = pkt.eval_position(m);
            let chord = [
                (s[0] + e[0]) * 0.5,
                (s[1] + e[1]) * 0.5,
                (s[2] + e[2]) * 0.5,
            ];
            let dx = mid[0] - chord[0];
            let dy = mid[1] - chord[1];
            let dz = mid[2] - chord[2];
            let dev = (dx * dx + dy * dy + dz * dz).sqrt();
            let finite = dev.is_finite()
                && s.iter().chain(e.iter()).chain(mid.iter()).all(|v| v.is_finite());
            if finite && dev > SUBDIV_EPS_MM && out.len() + stack.len() + 2 <= SUBDIV_MAX_PIECES {
                stack.push((m, b));
                stack.push((a, m));
            } else {
                out.push((a, b));
            }
        }
        out
    }

    #[test]
    fn adaptive_spans_stack_matches_reference_across_curves_and_edges() {
        // Straight
        let straight = straight_packet(0.0, 10.0, 1, 0.084);
        assert_eq!(
            adaptive_spans(&straight).as_slice(),
            reference_adaptive_spans(&straight).as_slice()
        );

        // Cubic
        let mut cubic = straight_packet(0.0, 10.0, 1, 0.084);
        cubic.poly_y = [0.0, 0.0, 1.5, -1.5, 0.0, 0.0];
        cubic.seal();
        assert_eq!(
            adaptive_spans(&cubic).as_slice(),
            reference_adaptive_spans(&cubic).as_slice()
        );

        // Quintic
        let mut quintic = straight_packet(0.0, 15.0, 2, 0.084);
        quintic.poly_x = [1.0, 8.0, 3.0, -2.0, 1.5, -0.8];
        quintic.poly_y = [2.0, 4.0, -5.0, 6.0, -2.5, 1.2];
        quintic.poly_z = [0.2, 0.0, 0.1, -0.2, 0.15, -0.05];
        quintic.seal();
        let q_spans = adaptive_spans(&quintic);
        assert_eq!(q_spans.as_slice(), reference_adaptive_spans(&quintic).as_slice());
        assert!(q_spans.len() > 1 && q_spans.len() <= SUBDIV_MAX_PIECES);

        // Tightly curved hitting SUBDIV_MAX_PIECES = 32 cap
        let mut tight = straight_packet(0.0, 0.0, 1, 0.084);
        tight.poly_x = [0.0, 0.0, 128.0, -128.0, 0.0, 0.0];
        tight.poly_y = [0.0, 0.0, 64.0, -64.0, 32.0, -32.0];
        tight.seal();
        let t_spans = adaptive_spans(&tight);
        assert_eq!(t_spans.len(), SUBDIV_MAX_PIECES);
        assert_eq!(t_spans.as_slice(), reference_adaptive_spans(&tight).as_slice());

        // Non-finite packets (NaN, +Inf, -Inf)
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut non_finite = straight_packet(0.0, 10.0, 1, 0.084);
            non_finite.poly_x[3] = bad;
            non_finite.seal();
            let nf_spans = adaptive_spans(&non_finite);
            assert_eq!(nf_spans.as_slice(), reference_adaptive_spans(&non_finite).as_slice());
            assert_eq!(nf_spans.as_slice(), &[(0.0, 1.0)]);
        }
    }

    #[test]
    fn flatten_one_layer_edge_cases() {
        // 1. Empty packets on layer 0 and layer > 0
        let (l0, pz0, end0) = flatten_one_layer(0, 0.2, 0.0, None, &[]);
        assert!(l0.is_empty());
        assert!(l0.playback.is_empty());
        assert_eq!(l0.bbox_min, [0.0; 3]);
        assert_eq!(l0.bbox_max, [0.0; 3]);
        assert!((pz0 - 0.2).abs() < 1e-6);
        assert!(end0.is_none());

        let (l1, pz1, end1) = flatten_one_layer(1, 0.4, 0.2, None, &[]);
        assert!(l1.is_empty());
        assert!(l1.playback.is_empty());
        assert!((pz1 - 0.4).abs() < 1e-6);
        assert!(end1.is_none());

        // 2. Stationary dwell packet (len_sq <= 1e-12) with duration > 0 vs duration == 0
        let dwell_pkt = straight_packet(110.0, 110.0, 4, 0.084);
        let mut dwell_at_home = dwell_pkt;
        dwell_at_home.poly_y = [110.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        dwell_at_home.poly_z[0] = 0.4;
        dwell_at_home.duration_ticks = 8;
        dwell_at_home.seal();
        let mut zero_dur = dwell_at_home;
        zero_dur.poly_z[0] = 0.4;
        zero_dur.duration_ticks = 0;
        zero_dur.seal();
        let (ld, _, _) = flatten_one_layer(1, 0.4, 0.2, Some(([110.0, 110.0, 0.2], 0.5)), &[dwell_at_home, zero_dur]);
        assert!(ld.instances.is_empty());
        // Only the Z-hop dwell from 0.2->0.4 plus the stationary timed bead dwell (zero_dur skipped).
        assert_eq!(ld.playback.len(), 2);
        assert!(!ld.playback[0].extrude);
        assert_eq!(ld.playback[1].instance_index, None);
        assert!(ld.playback[1].extrude);
        assert!((ld.playback[1].duration_secs - 8.0 * TICK_SECONDS).abs() < 1e-7);
        assert_eq!(ld.playback[1].temp_c, 25.0);

        // 3. Non-finite packet endpoints do not panic
        let mut nan_pkt = straight_packet(0.0, 10.0, 1, 0.084);
        nan_pkt.poly_x[0] = f32::NAN;
        nan_pkt.seal();
        let (lnan, _, _) = flatten_one_layer(1, 0.4, 0.2, Some(([0.0, 0.0, 0.2], 0.0)), &[nan_pkt]);
        assert!(lnan.instances.is_empty());
        assert!(!lnan.playback.is_empty());

        // 4. prev_z_mm fallback when elevation delta <= 0.05 mm
        let pkt = straight_packet(0.0, 10.0, 1, 0.084);
        let (l_fb, _, _) = flatten_one_layer(1, 0.21, 0.20, None, &[pkt]);
        let expected_width = 0.084 / 0.2;
        assert!(
            (l_fb.instances[0].extrusion_width - expected_width).abs() < 1e-5,
            "degenerate delta must fall back to h_mm=0.2: got {}",
            l_fb.instances[0].extrusion_width
        );
    }

    #[test]
    fn bench_flatten_vir_multilayer() {
        let mut specs = Vec::with_capacity(50);
        for li in 0..50u64 {
            let mut pkts = Vec::with_capacity(100);
            for pi in 0..100usize {
                let x0 = (pi % 10) as f32 * 10.0;
                let mut pkt = straight_packet(x0, x0 + 8.0, (1 + (pi % 4)) as u8, 0.084);
                if pi % 5 == 0 {
                    pkt.poly_y = [0.0, 0.0, 0.8, -0.8, 0.0, 0.0];
                    pkt.duration_ticks = 200;
                    pkt.seal();
                }
                pkts.push(pkt);
            }
            specs.push(((li + 1) * 200_000, pkts));
        }
        let bytes = container_with_layers(&specs);
        let start = std::time::Instant::now();
        let layers = flatten_vir(&bytes).expect("flatten bench");
        let elapsed = start.elapsed();
        let total_inst: usize = layers.iter().map(|l| l.instances.len()).sum();
        assert_eq!(layers.len(), 50);
        assert!(total_inst >= 50 * 100);
        eprintln!(
            "bench_flatten_vir_multilayer: {} layers, {} instances in {:?}",
            layers.len(),
            total_inst,
            elapsed
        );
    }

    #[test]
    fn f32_rounding_junction_emits_no_micro_travel_and_snaps_contiguous() {
        // Two consecutive infill packets near bed center (110 mm) whose endpoints
        // differ by 0.002 mm (typical f32 power-basis rounding noise) must NOT
        // emit a fake micro-travel, and packet 2's start must snap bit-exactly to
        // packet 1's end for watertight swept-tube stitching. A real 0.5 mm jump
        // to packet 3 must still emit a travel move.
        let mut p1 = straight_packet(110.0, 115.0, 4, 0.084);
        p1.poly_y = [110.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        p1.seal();
        let mut p2 = straight_packet(115.002, 120.0, 4, 0.084);
        p2.poly_y = [110.001, 0.0, 0.0, 0.0, 0.0, 0.0];
        p2.seal();
        let mut p3 = straight_packet(120.5, 125.0, 4, 0.084);
        p3.poly_y = [110.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        p3.seal();
        let bytes = container_with_layers(&[(200_000, vec![p1, p2, p3])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        let layer = &layers[0];
        // Only the real 0.5 mm jump between p2 and p3 should emit a travel.
        assert_eq!(
            layer.travels.len(),
            1,
            "expected exactly 1 real travel (no f32-rounding micro-travel), got {}",
            layer.travels.len()
        );
        // p2's start must have snapped bit-exactly to p1's end [115.0, 110.0, 0.2].
        assert_eq!(layer.instances[0].end_pos, layer.instances[1].start_pos);
    }
}
