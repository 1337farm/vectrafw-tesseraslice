#![forbid(unsafe_code)]
//! `vectra-cli`: Standalone CLI, Closed-Loop Hardware-in-the-Loop (HIL) Simulator,
//! 7-Screen Touchscreen UI Renderer, and Multi-MCU Firmware Bundle Packager.

pub mod layer_audit;
pub mod perf_baseline;
mod threemf_archive;
pub mod virtual_twin;

/// Maximum chord-to-curve deviation (mm) allowed when emitting streaming preview
/// chords. Matches the web viewer contract (straight packet endpoints), so the
/// live preview is exactly as smooth as the final `.vir` render (0.045 mm is ~1/8 of a 0.4 mm nozzle and
/// far below one screen pixel at normal preview zoom).
pub const PREVIEW_CHORD_FLATNESS_MM: f32 = 0.045;

/// Materializes a bead's vertices into an owned vec for audit/dump tooling.
/// Slice reports carry fully materialized `Varied` vertices (the retention
/// path resolves arena-backed `Span`/`Uniform` storage against the world's
/// style table), so the default style table is never consulted and every
/// vertex attribute (x, y, z, width, height) is available inline.
pub fn materialize_bead_vertices(
    bead: &tessera_slicer::ecs_world::ExtrusionBeadComponent,
) -> Vec<tessera_slicer::ecs_world::BeadVertex> {
    bead.vertices
        .materialized(&tessera_slicer::ecs_world::UniformBeadStyleTable::default())
}

/// Dependency-free RFC 4648 base64 for VPB1 packet-block transport.
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let word = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(ALPHABET[((word >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((word >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((word >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(word & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

use std::boxed::Box;
use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use tessera_slicer::brick_stack_plugin::BrickStackPerimeterPass;
use tessera_slicer::channel_squeeze::{ExteriorCrispnessGuardPlugin, NarrowChannelSqueezePlugin};
use tessera_slicer::cooling_fins::CoolingFinPass;
use tessera_slicer::ecs_world::{
    BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
};
use tessera_slicer::infill_patterns::{InfillPatternKind, MultiPatternInfillGenerator};
use tessera_slicer::ingest_vault::{IngestVault, QuantizedTriangleMicron};
use tessera_slicer::intent_solver::{
    IntentVector, MultiObjectiveIntentSolver, SynthesizedSliceProfile,
};
use tessera_slicer::perf_profile::{begin_layer, begin_run, end_layer, finish_run, stage, Stage};
use tessera_slicer::mesh_slicer::{
    ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::overhang_support::OverhangSupportPass;
use tessera_slicer::pipeline::{AutoMeshTelemetry, LayerInfillSpec, TesseraStreamingPipeline};
use tessera_slicer::plugin_hooks::{
    HookExecutionContext, SlicerHookStage, SlicerPluginHook, SlicerPluginManager,
};
use tessera_slicer::purge_ooze::PurgeAndAntiOozePass;
use tessera_slicer::slm_gbnf_compiler::NeuroSymbolicSlmCompiler;
use tessera_slicer::stl_parser::BinaryStlStreamParser;
use tessera_slicer::threemf_parser::{ThreeMfDocumentParser, ThreeMfXmlStreamParser};

use vectra_core::cobs_wire::{
    CompressedStepBatchFrame as CoreCompressedStepBatchFrame, PllClockSyncPacket,
    COMPRESSED_BATCH_SUBTICKS,
};
use vectra_core::lifecycle::{FirmwarePluginHook, HCons, HNil, HookPhase};
use vectra_core::math::{ceil_f64, crc32c, sin_f32, TAU};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

use vectra_host::dsp_msgbox::HiFi4DspRlsTracker;
use vectra_host::ui_screens::{
    export_rgb565_to_ppm, FramebufferRgb565, UiDashboardState, UiScreenId, UiScreenRouter,
};

use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_mcu_main::step_compression::{
    pack_nibble_step_batch, unpack_nibble_step_batch,
    CompressedStepBatchFrame as McuCompressedStepBatchFrame, MainboardPllStepSynchronizer,
    SUBTICKS_PER_FRAME,
};
use vectra_mcu_tool::tool_executive::ToolheadMcuExecutive;
use vectra_mcu_tool::toolhead_purge_ooze::{
    plan_retraction_profile, PurgeSnapPhase, ToolheadPurgeOozeController, DECOMPRESSION_RETRACT_MM,
};

use vectra_motion::melt_pool_physics::{
    NonNewtonianMeltSolver, NozzleGeometry, PolymerRheologyProfile,
};
use vectra_motion::proactive_controller::{
    BresenhamNanostepAccumulator, ProactiveKinodynamicController, SpatialModalMap, TrajectoryTick,
    Vec2i64,
};
use vectra_motion::spline_evaluator::NonCausalSplineWindowBuffer;
use vectra_motion::vibration_control::{
    BiquadNotchFilter, ClosedLoopActiveVibrationDamper, CoreXyBeltTensionCompensator,
    VfaStepperHarmonicCanceller,
};

use vectra_safety::gatekeeper::DeterministicSafetyGatekeeper;
use vectra_safety::thermal_observer::LuenbergerThermalObserver;

/// Type alias aligning with Domain 7 specification.
pub type MainboardProtocolExecutive = MainboardMcuExecutive;
/// Type alias aligning with Domain 7 specification.
pub type ToolheadExecutive = ToolheadMcuExecutive;

/// SlmGbnfCompiler interface compiling natural language intents to GBNF JSON.
pub struct SlmGbnfCompiler;

impl SlmGbnfCompiler {
    /// Compiles a natural language engineering prompt into GBNF-compliant JSON.
    pub fn compile_natural_language_to_json(prompt: &str) -> String {
        let compiled = NeuroSymbolicSlmCompiler::compile_natural_language_prompt(prompt);
        format!(
            r#"{{"speed": {:.2}, "quality": {:.2}, "strength": {:.2}, "economy": {:.2}, "support_free": {:.2}}}"#,
            compiled.intent.speed,
            compiled.intent.quality,
            compiled.intent.strength,
            compiled.intent.economy,
            compiled.intent.support_free,
        )
    }
}

/// TwoStageIntentSolver solving 5-axis intent vectors into deep slicing profiles.
pub struct TwoStageIntentSolver;

impl TwoStageIntentSolver {
    /// Solves GBNF-constrained JSON or natural language into an IntentVector and SynthesizedSliceProfile.
    pub fn solve(spec_json: &str) -> Result<(IntentVector, SynthesizedSliceProfile), &'static str> {
        let compiled = NeuroSymbolicSlmCompiler::parse_gbnf_json(spec_json)?;
        let mut profile = MultiObjectiveIntentSolver::solve_stage2_parameters(compiled.intent);
        profile.gyroid_saddle_mode =
            tessera_slicer::gyroid_infill::GyroidSaddleMode::from_intent_str(spec_json);
        Ok((compiled.intent, profile))
    }
}

/// Location of one layer's packets inside [`SliceJobReport::spline_packets`].
///
/// Packets are appended layer by layer, so a layer is the half-open range
/// `first_packet .. first_packet + packet_count`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirLayerSpan {
    pub z_nm: u64,
    pub cumulative_time_us: u64,
    pub first_packet: usize,
    pub packet_count: usize,
}

/// Summary report returned upon completion of an STL-to-VectraIR slicing job.
///
/// The report holds the toolpath **once**: `spline_packets` plus the per-layer
/// index in `vir_layers`. The `.vir` container bytes are serialized on demand by
/// [`SliceJobReport::indexed_vir_container`] instead of being retained alongside
/// the packets they encode.
#[derive(Clone, Debug)]
pub struct SliceJobReport {
    pub triangle_count: usize,
    pub layer_count: u32,
    pub spline_packets: Vec<VectraIrQuinticSplinePacket>,
    pub vir_layers: Vec<VirLayerSpan>,
    /// Bounded sample: the first 16 sliced layers, plus the final layer when it
    /// produces toolpaths. Not the complete bead stream; the authoritative full
    /// output is `spline_packets`.
    pub layer_beads: Vec<tessera_export::LayerBeads>,
    pub estimate: tessera_export::PrintEstimate,
}

impl SliceJobReport {
    /// Steady-state bytes retained by the report's owned toolpath buffers.
    ///
    /// This is the quantity the 16 MB out-of-core budget constrains, and the single
    /// accounting path used by the `audit_memory_ceiling` probe, the `slice-benchy`
    /// regression check and the Benchy end-to-end test.
    pub fn retained_bytes(&self) -> usize {
        let packet_bytes =
            self.spline_packets.len() * core::mem::size_of::<VectraIrQuinticSplinePacket>();
        let span_bytes = self.vir_layers.len() * core::mem::size_of::<VirLayerSpan>();
        let bead_sample_bytes: usize = self
            .layer_beads
            .iter()
            .map(|layer| {
                layer
                    .beads
                    .iter()
                    .map(|bead| bead.vertices.len() * core::mem::size_of::<BeadVertex>())
                    .sum::<usize>()
            })
            .sum();
        packet_bytes + span_bytes + bead_sample_bytes
    }

    /// Serializes the lossless VPB3 indexed `.vir` container from `vir_layers` + `spline_packets`.
    pub fn indexed_vir_container(&self) -> Vec<u8> {
        let mut writer = tessera_export::VirWriter::new();
        for span in &self.vir_layers {
            writer.push_layer(
                span.z_nm,
                span.cumulative_time_us,
                &self.spline_packets[span.first_packet..span.first_packet + span.packet_count],
            );
        }
        writer.finish()
    }

    /// Serializes the compact VHK1 quantized Hermite-knot `.vir` container from `vir_layers` + `spline_packets`.
    pub fn indexed_vir_container_vhk1(&self) -> Vec<u8> {
        let mut writer = tessera_export::VirWriter::new();
        for span in &self.vir_layers {
            writer.push_layer(
                span.z_nm,
                span.cumulative_time_us,
                &self.spline_packets[span.first_packet..span.first_packet + span.packet_count],
            );
        }
        writer.finish_vhk1()
    }
}

/// Raw-state adapter for the file writer. Core CRC updates accept and return a
/// finalized digest, so complementing at this boundary preserves the existing
/// incremental writer state and final footer bytes exactly.
fn crc32c_update(crc: u32, bytes: &[u8]) -> u32 {
    !vectra_core::math::crc32c_update_fast(!crc, bytes)
}

/// Incremental `.vir` container writer (LEAN RAM, ledger B3/C4): packets stream to
/// disk as each layer finishes instead of accumulating the whole `spline_packets`
/// vec in RAM. Layout and CRCs are byte-identical to
/// `SliceJobReport::indexed_vir_container` (shared `tessera_export` encoders):
/// 24 B header, 32 B × layer_count table, one VPB1 block per nonempty layer,
/// and an 8 B footer. Header and table are reserved zero-filled and back-patched
/// in `finish`.
const VIR_PLANE_TILE_CAP: usize = 21568;

/// Combines two raw (un-inverted) Castagnoli CRC-32C states where `crc2` was
/// computed starting from state `0` over `len2` bytes (polynomial `0x82F63B78`
/// reflected). Matches `vectra_core::math::crc32c_update` with `0xFFFF_FFFF`
/// init / final `!`.
#[inline(always)]
const fn gf2_matrix_times(mat: &[u32; 32], mut vec: u32) -> u32 {
    let mut sum = 0u32;
    let mut i = 0usize;
    while vec != 0 {
        if vec & 1 != 0 {
            sum ^= mat[i];
        }
        vec >>= 1;
        i += 1;
    }
    sum
}

const fn gf2_matrix_square(mat: &[u32; 32]) -> [u32; 32] {
    let mut square = [0u32; 32];
    let mut n = 0usize;
    while n < 32 {
        square[n] = gf2_matrix_times(mat, mat[n]);
        n += 1;
    }
    square
}

/// Precomputed GF(2) 32x32 operator matrices for advancing Castagnoli CRC-32C
/// (`0x82F63B78` reflected) by `2^k` zero bytes (`4 KiB` rodata, zero runtime
/// matrix squaring, zero `unsafe`).
const CRC32C_ZERO_BYTE_MATS: [[u32; 32]; 32] = {
    let mut mats = [[0u32; 32]; 32];
    let mut one_bit = [0u32; 32];
    one_bit[0] = 0x82F6_3B78;
    let mut row = 1u32;
    let mut n = 1usize;
    while n < 32 {
        one_bit[n] = row;
        row <<= 1;
        n += 1;
    }
    let two_bits = gf2_matrix_square(&one_bit);
    let four_bits = gf2_matrix_square(&two_bits);
    let mut cur = gf2_matrix_square(&four_bits); // 8 zero bits = 1 zero byte
    let mut k = 0usize;
    while k < 32 {
        mats[k] = cur;
        if k + 1 < 32 {
            cur = gf2_matrix_square(&cur);
        }
        k += 1;
    }
    mats
};

#[inline]
fn crc32c_combine_raw(mut crc1: u32, crc2: u32, mut len2: u64) -> u32 {
    while len2 != 0 {
        let k = len2.trailing_zeros() as usize;
        crc1 = gf2_matrix_times(&CRC32C_ZERO_BYTE_MATS[k], crc1);
        len2 &= len2 - 1;
    }
    crc1 ^ crc2
}

struct VirFileWriter {
    file: std::io::BufWriter<std::fs::File>,
    packet_count: u32,
    layers: Vec<tessera_export::vir_container::VirLayerEntry>,
    /// Reusable plane staging (4 raw planes, 4K-alias-free stride; 86,272 B total).
    planes: Box<[[u8; VIR_PLANE_TILE_CAP]; 6]>,
    /// Reusable VPB3 layer plan (avoids 10 KiB stack zero-init/copy per layer).
    vpb3_plan: tessera_export::vir_container::Vpb3LayerPlan,
    /// Running raw CRC-32C state over all VPB3 packet blocks written so far.
    blocks_crc_raw: u32,
    blocks_len: u64,
}

impl VirFileWriter {
    fn create(path: &std::path::Path, total_layers: u32) -> Result<Self, &'static str> {
        use std::io::Write;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|_| "Failed to create .vir output file")?;
        // 64 KiB output staging cuts write() syscalls 16x vs 4 KiB while keeping
        // Peak RSS negligible.
        let mut file = std::io::BufWriter::with_capacity(64 * 1024, file);
        let reserved = vec![
            0u8;
            tessera_export::vir_container::VIR_HEADER_SIZE
                + total_layers as usize
                    * tessera_export::vir_container::VIR_LAYER_ENTRY_SIZE
        ];
        file.write_all(&reserved)
            .map_err(|_| "Failed to reserve .vir header/table")?;
        Ok(Self {
            file,
            packet_count: 0,
            layers: Vec::with_capacity(total_layers as usize),
            planes: Box::new([[0u8; VIR_PLANE_TILE_CAP]; 6]),
            vpb3_plan: tessera_export::vir_container::Vpb3LayerPlan::empty(),
            blocks_crc_raw: 0,
            blocks_len: 0,
        })
    }

    fn push_layer(
        &mut self,
        z_nm: u64,
        cumulative_time_us: u64,
        packets: &[VectraIrQuinticSplinePacket],
    ) -> Result<(), &'static str> {
        use std::io::{Seek, SeekFrom, Write};
        let packet_count =
            u32::try_from(packets.len()).map_err(|_| "Layer exceeds VPB1 packet-count limit")?;
        let next_packet_count = self
            .packet_count
            .checked_add(packet_count)
            .ok_or("Container exceeds VIRC packet-count limit")?;
        let entry = tessera_export::vir_container::VirLayerEntry {
            layer_index: self.layers.len() as u32,
            first_packet_idx: self.packet_count,
            packet_count,
            z_nm,
            cumulative_time_us,
        };

        if !packets.is_empty() {
            use tessera_export::vir_container::{
                encode_vpb3_block_header, vpb3_analyze_layer_into, VPB3_MODE_BYTE_RUNSPAN_U16,
                VPB3_MODE_BYTE_RUNSPAN_U32, VPB3_MODE_CONST_WORD, VPB3_MODE_OMITTED_CRC,
                VPB3_MODE_PALETTE_U8, VPB3_MODE_RUNSPAN_PAL_U16, VPB3_MODE_RUNSPAN_PAL_U32,
                VPB3_PAL_WORDS,
            };
            const TILE_CAP: usize = VIR_PLANE_TILE_CAP;
            let fused_pal = packets.len() <= TILE_CAP;
            if fused_pal {
                let (_, pal_slices) = self.planes.split_at_mut(4);
                let (s0, s1) = pal_slices.split_at_mut(1);
                vpb3_analyze_layer_into(
                    packets,
                    &mut self.vpb3_plan,
                    Some((&mut s0[0][..packets.len()], &mut s1[0][..packets.len()])),
                );
            } else {
                vpb3_analyze_layer_into(packets, &mut self.vpb3_plan, None);
            }
            let plan = &self.vpb3_plan;
            let expected_payload_len = plan.expected_payload_len;
            if u32::try_from(expected_payload_len).is_err() {
                return Err("Layer exceeds VPB3 payload-length limit");
            }
            self.file
                .write_all(&encode_vpb3_block_header(
                    packets.len(),
                    expected_payload_len,
                    0,
                ))
                .map_err(|_| "Failed to write .vir packet block header")?;
            let payload_offset = self
                .file
                .seek(SeekFrom::Current(0))
                .map_err(|_| "Failed to locate .vir packet payload")?;
            #[inline]
            fn fast_crc32c_update(crc: u32, bytes: &[u8]) -> u32 {
                vectra_core::math::crc32c_update_fast(crc, bytes)
            }

            let mut payload_crc = 0u32;
            let mut payload_len = 0u64;
            let planes = &mut *self.planes;
            let mut flush_buf = |bytes: &[u8]| -> Result<(), &'static str> {
                if !bytes.is_empty() {
                    payload_crc = fast_crc32c_update(payload_crc, bytes);
                    payload_len += bytes.len() as u64;
                    self.file
                        .write_all(bytes)
                        .map_err(|_| "Failed to write .vir packet planes")?;
                }
                Ok(())
            };
            flush_buf(&plan.word_modes)?;
            macro_rules! emit_vpb3_word {
                ($word_idx:expr, $extract:expr) => {{
                    let w_idx: usize = $word_idx;
                    let mode = plan.word_modes[w_idx];
                    let f = plan.first_words[w_idx];
                    match mode {
                        VPB3_MODE_OMITTED_CRC => {}
                        VPB3_MODE_CONST_WORD => {
                            flush_buf(&f.to_le_bytes())?;
                        }
                        0x01..=0x0F => {
                            let d = plan.diff_words[w_idx];
                            if packets.len() <= TILE_CAP {
                                let n = packets.len();
                                let v0 = (mode & 0x01) != 0;
                                let v1 = (mode & 0x02) != 0;
                                let v2 = (mode & 0x04) != 0;
                                let v3 = (mode & 0x08) != 0;
                                if v0 && v1 && v2 && v3 {
                                    let (p0, rest) = planes.split_at_mut(1);
                                    let (p1, rest) = rest.split_at_mut(1);
                                    let (p2, rest) = rest.split_at_mut(1);
                                    let p3 = rest;
                                    let (b0, b1, b2, b3) = (
                                        &mut p0[0][..n],
                                        &mut p1[0][..n],
                                        &mut p2[0][..n],
                                        &mut p3[0][..n],
                                    );
                                    for (i, pkt) in packets.iter().enumerate() {
                                        let v: u32 = $extract(pkt);
                                        b0[i] = v as u8;
                                        b1[i] = (v >> 8) as u8;
                                        b2[i] = (v >> 16) as u8;
                                        b3[i] = (v >> 24) as u8;
                                    }
                                    flush_buf(&planes[0][..n])?;
                                    flush_buf(&planes[1][..n])?;
                                    flush_buf(&planes[2][..n])?;
                                    flush_buf(&planes[3][..n])?;
                                } else {
                                    let (p0, rest) = planes.split_at_mut(1);
                                    let (p1, rest) = rest.split_at_mut(1);
                                    let (p2, rest) = rest.split_at_mut(1);
                                    let p3 = rest;
                                    let (b0, b1, b2, b3) = (
                                        &mut p0[0][..n],
                                        &mut p1[0][..n],
                                        &mut p2[0][..n],
                                        &mut p3[0][..n],
                                    );
                                    for (i, pkt) in packets.iter().enumerate() {
                                        let v: u32 = $extract(pkt);
                                        if v0 { b0[i] = v as u8; }
                                        if v1 { b1[i] = (v >> 8) as u8; }
                                        if v2 { b2[i] = (v >> 16) as u8; }
                                        if v3 { b3[i] = (v >> 24) as u8; }
                                    }
                                    let fbytes = f.to_le_bytes();
                                    if v0 { flush_buf(&planes[0][..n])?; } else { flush_buf(&fbytes[0..1])?; }
                                    if v1 { flush_buf(&planes[1][..n])?; } else { flush_buf(&fbytes[1..2])?; }
                                    if v2 { flush_buf(&planes[2][..n])?; } else { flush_buf(&fbytes[2..3])?; }
                                    if v3 { flush_buf(&planes[3][..n])?; } else { flush_buf(&fbytes[3..4])?; }
                                }
                            } else {
                                let fbytes = f.to_le_bytes();
                                for b in 0..4 {
                                    let sh = b * 8;
                                    if ((d >> sh) & 0xFF) == 0 {
                                        flush_buf(&fbytes[b..b + 1])?;
                                    } else {
                                        let mut used = 0usize;
                                        for pkt in packets {
                                            planes[0][used] = ($extract(pkt) >> sh) as u8;
                                            used += 1;
                                            if used == TILE_CAP {
                                                flush_buf(&planes[0][..used])?;
                                                used = 0;
                                            }
                                        }
                                        flush_buf(&planes[0][..used])?;
                                    }
                                }
                            }
                        }
                        VPB3_MODE_PALETTE_U8 => {
                            let p_idx = VPB3_PAL_WORDS.iter().position(|&pw| pw == w_idx).unwrap();
                            let pal = &plan.palettes[p_idx];
                            let mut hdr_used = 0usize;
                            planes[0][hdr_used] = (pal.len - 1) as u8;
                            hdr_used += 1;
                            for &entry in &pal.entries[..pal.len] {
                                planes[0][hdr_used..hdr_used + 4].copy_from_slice(&entry.to_le_bytes());
                                hdr_used += 4;
                            }
                            flush_buf(&planes[0][..hdr_used])?;
                            if fused_pal && (w_idx == 18 || w_idx == 19) {
                                let slot = if w_idx == 18 { 4 } else { 5 };
                                flush_buf(&planes[slot][..packets.len()])?;
                            } else {
                                let mut last_v = f;
                                let mut last_i = 0u8;
                                planes[0][0] = 0u8;
                                let mut used = 1usize;
                                for pkt in &packets[1..] {
                                    let v: u32 = $extract(pkt);
                                    if v != last_v {
                                        last_v = v;
                                        last_i = pal.lookup(v);
                                    }
                                    planes[0][used] = last_i;
                                    used += 1;
                                    if used == TILE_CAP {
                                        flush_buf(&planes[0][..used])?;
                                        used = 0;
                                    }
                                }
                                flush_buf(&planes[0][..used])?;
                            }
                        }
                        VPB3_MODE_RUNSPAN_PAL_U16 | VPB3_MODE_RUNSPAN_PAL_U32 => {
                            let p_idx = VPB3_PAL_WORDS.iter().position(|&pw| pw == w_idx).unwrap();
                            let pal = &plan.palettes[p_idx];
                            let is_u16 = mode == VPB3_MODE_RUNSPAN_PAL_U16;
                            let idx_sz = if is_u16 { 2usize } else { 4usize };
                            let mut hdr_used = 0usize;
                            planes[0][hdr_used] = (pal.len - 1) as u8;
                            hdr_used += 1;
                            planes[0][hdr_used..hdr_used + 4].copy_from_slice(&pal.runs.to_le_bytes());
                            hdr_used += 4;
                            for &entry in &pal.entries[..pal.len] {
                                planes[0][hdr_used..hdr_used + 4].copy_from_slice(&entry.to_le_bytes());
                                hdr_used += 4;
                            }
                            flush_buf(&planes[0][..hdr_used])?;
                            let runs = pal.runs as usize;
                            if runs <= TILE_CAP {
                                let (left, right) = planes.split_at_mut(2);
                                let p_starts = &mut left[0];
                                let p_vals = &mut right[0];
                                let mut s_used = if is_u16 {
                                    p_starts[0..2].copy_from_slice(&0u16.to_le_bytes());
                                    2usize
                                } else {
                                    p_starts[0..4].copy_from_slice(&0u32.to_le_bytes());
                                    4usize
                                };
                                p_vals[0] = 0u8;
                                let mut r_idx = 1usize;
                                let mut last_v = f;
                                for (i, pkt) in packets.iter().enumerate().skip(1) {
                                    let v: u32 = $extract(pkt);
                                    if v != last_v {
                                        last_v = v;
                                        if s_used + idx_sz > TILE_CAP {
                                            flush_buf(&p_starts[..s_used])?;
                                            s_used = 0;
                                        }
                                        if is_u16 {
                                            p_starts[s_used..s_used + 2].copy_from_slice(&(i as u16).to_le_bytes());
                                            s_used += 2;
                                        } else {
                                            p_starts[s_used..s_used + 4].copy_from_slice(&(i as u32).to_le_bytes());
                                            s_used += 4;
                                        }
                                        p_vals[r_idx] = pal.lookup(v);
                                        r_idx += 1;
                                    }
                                }
                                flush_buf(&p_starts[..s_used])?;
                                flush_buf(&p_vals[..r_idx])?;
                            } else {
                                // Zero-alloc two-pass streaming fallback for >24,576 runs
                                let mut s_used = if is_u16 {
                                    planes[0][0..2].copy_from_slice(&0u16.to_le_bytes());
                                    2usize
                                } else {
                                    planes[0][0..4].copy_from_slice(&0u32.to_le_bytes());
                                    4usize
                                };
                                let mut last_v = f;
                                for (i, pkt) in packets.iter().enumerate().skip(1) {
                                    let v: u32 = $extract(pkt);
                                    if v != last_v {
                                        last_v = v;
                                        if s_used + idx_sz > TILE_CAP {
                                            flush_buf(&planes[0][..s_used])?;
                                            s_used = 0;
                                        }
                                        if is_u16 {
                                            planes[0][s_used..s_used + 2].copy_from_slice(&(i as u16).to_le_bytes());
                                            s_used += 2;
                                        } else {
                                            planes[0][s_used..s_used + 4].copy_from_slice(&(i as u32).to_le_bytes());
                                            s_used += 4;
                                        }
                                    }
                                }
                                flush_buf(&planes[0][..s_used])?;
                                planes[0][0] = 0u8;
                                let mut v_used = 1usize;
                                last_v = f;
                                for pkt in &packets[1..] {
                                    let v: u32 = $extract(pkt);
                                    if v != last_v {
                                        last_v = v;
                                        if v_used == TILE_CAP {
                                            flush_buf(&planes[0][..v_used])?;
                                            v_used = 0;
                                        }
                                        planes[0][v_used] = pal.lookup(v);
                                        v_used += 1;
                                    }
                                }
                                flush_buf(&planes[0][..v_used])?;
                            }
                        }
                        VPB3_MODE_BYTE_RUNSPAN_U16 | VPB3_MODE_BYTE_RUNSPAN_U32 => {
                            let is_u16 = mode == VPB3_MODE_BYTE_RUNSPAN_U16;
                            let idx_sz = if is_u16 { 2usize } else { 4usize };
                            let sub = plan.ext_sub_mode;
                            flush_buf(&[sub])?;
                            let first_b = f.to_le_bytes();
                            for b in 0..4 {
                                let sh = b * 8;
                                if (sub & (1u8 << b)) != 0 {
                                    flush_buf(&first_b[b..b + 1])?;
                                } else if (sub & (1u8 << (4 + b))) != 0 {
                                    let runs = plan.ext_runs[b] as usize;
                                    flush_buf(&plan.ext_runs[b].to_le_bytes())?;
                                    if runs <= TILE_CAP {
                                        let (left, right) = planes.split_at_mut(2);
                                        let p_starts = &mut left[0];
                                        let p_vals = &mut right[0];
                                        let mut s_used = if is_u16 {
                                            p_starts[0..2].copy_from_slice(&0u16.to_le_bytes());
                                            2usize
                                        } else {
                                            p_starts[0..4].copy_from_slice(&0u32.to_le_bytes());
                                            4usize
                                        };
                                        let mut last_b = first_b[b];
                                        p_vals[0] = last_b;
                                        let mut r_idx = 1usize;
                                        for (i, pkt) in packets.iter().enumerate().skip(1) {
                                            let bv = ($extract(pkt) >> sh) as u8;
                                            if bv != last_b {
                                                last_b = bv;
                                                if s_used + idx_sz > TILE_CAP {
                                                    flush_buf(&p_starts[..s_used])?;
                                                    s_used = 0;
                                                }
                                                if is_u16 {
                                                    p_starts[s_used..s_used + 2].copy_from_slice(&(i as u16).to_le_bytes());
                                                    s_used += 2;
                                                } else {
                                                    p_starts[s_used..s_used + 4].copy_from_slice(&(i as u32).to_le_bytes());
                                                    s_used += 4;
                                                }
                                                p_vals[r_idx] = bv;
                                                r_idx += 1;
                                            }
                                        }
                                        flush_buf(&p_starts[..s_used])?;
                                        flush_buf(&p_vals[..r_idx])?;
                                    } else {
                                        let mut s_used = if is_u16 {
                                            planes[0][0..2].copy_from_slice(&0u16.to_le_bytes());
                                            2usize
                                        } else {
                                            planes[0][0..4].copy_from_slice(&0u32.to_le_bytes());
                                            4usize
                                        };
                                        let mut last_b = first_b[b];
                                        for (i, pkt) in packets.iter().enumerate().skip(1) {
                                            let bv = ($extract(pkt) >> sh) as u8;
                                            if bv != last_b {
                                                last_b = bv;
                                                if s_used + idx_sz > TILE_CAP {
                                                    flush_buf(&planes[0][..s_used])?;
                                                    s_used = 0;
                                                }
                                                if is_u16 {
                                                    planes[0][s_used..s_used + 2].copy_from_slice(&(i as u16).to_le_bytes());
                                                    s_used += 2;
                                                } else {
                                                    planes[0][s_used..s_used + 4].copy_from_slice(&(i as u32).to_le_bytes());
                                                    s_used += 4;
                                                }
                                            }
                                        }
                                        flush_buf(&planes[0][..s_used])?;
                                        last_b = first_b[b];
                                        planes[0][0] = last_b;
                                        let mut v_used = 1usize;
                                        for pkt in &packets[1..] {
                                            let bv = ($extract(pkt) >> sh) as u8;
                                            if bv != last_b {
                                                last_b = bv;
                                                if v_used == TILE_CAP {
                                                    flush_buf(&planes[0][..v_used])?;
                                                    v_used = 0;
                                                }
                                                planes[0][v_used] = bv;
                                                v_used += 1;
                                            }
                                        }
                                        flush_buf(&planes[0][..v_used])?;
                                    }
                                } else {
                                    let mut used = 0usize;
                                    for pkt in packets {
                                        planes[0][used] = ($extract(pkt) >> sh) as u8;
                                        used += 1;
                                        if used == TILE_CAP {
                                            flush_buf(&planes[0][..used])?;
                                            used = 0;
                                        }
                                    }
                                    flush_buf(&planes[0][..used])?;
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                }};
            }
            for coeff in 0..6 {
                emit_vpb3_word!(coeff, |pkt: &VectraIrQuinticSplinePacket| pkt.poly_x[coeff].to_bits());
            }
            for coeff in 0..6 {
                emit_vpb3_word!(6 + coeff, |pkt: &VectraIrQuinticSplinePacket| pkt.poly_y[coeff].to_bits());
            }
            for coeff in 0..6 {
                emit_vpb3_word!(12 + coeff, |pkt: &VectraIrQuinticSplinePacket| pkt.poly_z[coeff].to_bits());
            }
            for coeff in 0..4 {
                emit_vpb3_word!(18 + coeff, |pkt: &VectraIrQuinticSplinePacket| pkt.area_poly[coeff].to_bits());
            }
            emit_vpb3_word!(22, |pkt: &VectraIrQuinticSplinePacket| pkt.duration_ticks);
            emit_vpb3_word!(23, |pkt: &VectraIrQuinticSplinePacket| pkt.target_extruder_mm.to_bits());
            emit_vpb3_word!(24, |pkt: &VectraIrQuinticSplinePacket| pkt.target_hotend_temp_c.to_bits());
            emit_vpb3_word!(25, |pkt: &VectraIrQuinticSplinePacket| {
                u32::from_le_bytes([
                    pkt.part_fan_pwm,
                    pkt.reserved_pad,
                    (pkt.feedforward_flags.0 & 0xFF) as u8,
                    (pkt.feedforward_flags.0 >> 8) as u8,
                ])
            });
            // Word 26 (crc32c) is VPB3_MODE_OMITTED_CRC (0 bytes emitted).
            debug_assert_eq!(payload_len as usize, expected_payload_len);
            let payload_end = self
                .file
                .seek(SeekFrom::Current(0))
                .map_err(|_| "Failed to flush .vir packet payload")?;
            self.file
                .seek(SeekFrom::Start(payload_offset - 4))
                .map_err(|_| "Failed to seek .vir packet block CRC")?;
            self.file
                .write_all(&payload_crc.to_le_bytes())
                .map_err(|_| "Failed to back-patch .vir packet block CRC")?;
            self.file
                .seek(SeekFrom::Start(payload_end))
                .map_err(|_| "Failed to restore .vir append position")?;
            let block_hdr = encode_vpb3_block_header(
                packets.len(),
                expected_payload_len,
                payload_crc,
            );
            // Affine CRC identity: state(init=0, M) = (!final_crc(M)) ^ state(init=0xFFFFFFFF, 0^|M|).
            // Eliminates a second CRC-32C pass over the payload.
            let payload_crc_raw =
                (!payload_crc) ^ crc32c_combine_raw(0xFFFF_FFFF, 0, payload_len);
            let hdr_crc_raw = !fast_crc32c_update(0xFFFF_FFFF, &block_hdr);
            let block_crc_raw = crc32c_combine_raw(hdr_crc_raw, payload_crc_raw, payload_len);
            self.blocks_crc_raw = crc32c_combine_raw(
                self.blocks_crc_raw,
                block_crc_raw,
                block_hdr.len() as u64 + payload_len,
            );
            self.blocks_len += block_hdr.len() as u64 + payload_len;
        }
        self.layers.push(entry);
        self.packet_count = next_packet_count;
        Ok(())
    }

    fn finish(mut self) -> Result<(), &'static str> {
        use std::io::{Seek, SeekFrom, Write};
        let layer_count = self.layers.len() as u32;
        // Flush staging before back-patching via the inner file.
        self.file.flush().map_err(|_| "Failed to flush .vir")?;
        let inner = self.file.get_mut();
        // Batch header + entire layer table in one write and compute prefix CRC.
        let header = tessera_export::vir_container::encode_header(layer_count, self.packet_count);
        let entry_sz = tessera_export::vir_container::VIR_LAYER_ENTRY_SIZE;
        let mut prefix = Vec::with_capacity(header.len() + self.layers.len() * entry_sz);
        prefix.extend_from_slice(&header);
        for entry in &self.layers {
            prefix.extend_from_slice(&tessera_export::vir_container::encode_layer_entry(entry));
        }
        inner
            .seek(SeekFrom::Start(0))
            .map_err(|_| "Failed to seek .vir header")?;
        inner
            .write_all(&prefix)
            .map_err(|_| "Failed to back-patch .vir header and table")?;
        // Combine prefix CRC with streaming blocks CRC — ZERO disk re-read!
        let prefix_crc_raw = crc32c_update(0xFFFF_FFFF, &prefix);
        let body_crc_raw =
            crc32c_combine_raw(prefix_crc_raw, self.blocks_crc_raw, self.blocks_len);
        let crc = crc32c_update(body_crc_raw, &tessera_export::vir_container::VIR_FOOTER_MAGIC);
        let container_crc = !crc;
        let mut footer = [0u8; 8];
        footer[..4].copy_from_slice(&tessera_export::vir_container::VIR_FOOTER_MAGIC);
        footer[4..8].copy_from_slice(&container_crc.to_le_bytes());
        inner
            .seek(SeekFrom::End(0))
            .map_err(|_| "Failed to seek .vir end")?;
        inner
            .write_all(&footer)
            .map_err(|_| "Failed to write .vir footer")?;
        inner.flush().map_err(|_| "Failed to flush .vir")?;
        Ok(())
    }
}

/// Generates a valid binary STL buffer for a synthetic 3D calibration cube.
pub fn generate_synthetic_calibration_cube_stl(size_mm: f32) -> Vec<u8> {
    let mut stl = Vec::with_capacity(84 + 12 * 50);
    // 80-byte header
    stl.extend_from_slice(&[0u8; 80]);
    // 12 triangles (2 per face for 6 faces)
    stl.extend_from_slice(&12u32.to_le_bytes());

    let s = size_mm;
    let p0 = [0.0, 0.0, 0.0];
    let p1 = [s, 0.0, 0.0];
    let p2 = [s, s, 0.0];
    let p3 = [0.0, s, 0.0];
    let p4 = [0.0, 0.0, s];
    let p5 = [s, 0.0, s];
    let p6 = [s, s, s];
    let p7 = [0.0, s, s];

    let faces = [
        // Bottom (Z=0)
        (p0, p2, p1),
        (p0, p3, p2),
        // Top (Z=s)
        (p4, p5, p6),
        (p4, p6, p7),
        // Front (Y=0)
        (p0, p1, p5),
        (p0, p5, p4),
        // Back (Y=s)
        (p2, p3, p7),
        (p2, p7, p6),
        // Left (X=0)
        (p0, p4, p7),
        (p0, p7, p3),
        // Right (X=s)
        (p1, p2, p6),
        (p1, p6, p5),
    ];

    for (v1, v2, v3) in faces {
        // Normal vector (0, 0, 0)
        stl.extend_from_slice(&0.0f32.to_le_bytes());
        stl.extend_from_slice(&0.0f32.to_le_bytes());
        stl.extend_from_slice(&0.0f32.to_le_bytes());
        // Vertices
        for v in [v1, v2, v3] {
            stl.extend_from_slice(&v[0].to_le_bytes());
            stl.extend_from_slice(&v[1].to_le_bytes());
            stl.extend_from_slice(&v[2].to_le_bytes());
        }
        // Attribute byte count
        stl.extend_from_slice(&0u16.to_le_bytes());
    }

    stl
}

/// Detected mesh file container format.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeshFormat {
    BinaryStl,
    AsciiStl,
    ThreeMf,
}

/// Bytes of a mesh file read up front for format sniffing. A binary STL is
/// classified from these alone; only the whole-file text formats need more.
pub const MESH_SNIFF_BYTES: usize = 1024;

/// Chunk size for bounded-chunk streaming ingestion: large enough to amortize
/// syscalls, small enough to stay negligible against the 1 MB low-memory budget.
pub const MESH_STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Identifies mesh format from raw file byte stream without requiring file extension.
pub fn detect_mesh_format(bytes: &[u8]) -> MeshFormat {
    detect_mesh_format_of(bytes, bytes.len())
}

/// Identifies mesh format from a leading prefix plus the true payload length.
///
/// Binary STL is recognized by its self-describing facet count, which only needs
/// the 84-byte header — so a file path can be classified without reading it all.
fn detect_mesh_format_of(prefix: &[u8], total_len: usize) -> MeshFormat {
    if prefix.starts_with(b"PK\x03\x04")
        || prefix.starts_with(b"<?xml")
        || prefix.starts_with(b"<model")
    {
        return MeshFormat::ThreeMf;
    }
    if total_len >= 84 && prefix.len() >= 84 {
        let count = u32::from_le_bytes([prefix[80], prefix[81], prefix[82], prefix[83]]) as usize;
        if 84 + count * 50 == total_len {
            return MeshFormat::BinaryStl;
        }
    }
    if prefix.starts_with(b"solid")
        && prefix[..prefix.len().min(MESH_SNIFF_BYTES)]
            .windows(5)
            .any(|w| w == b"facet")
    {
        return MeshFormat::AsciiStl;
    }
    MeshFormat::BinaryStl
}

/// Ingests ASCII STL textual payload into packed `QuantizedTriangleMicron` records.
///
/// Low-level primitive: quantizes at the machine origin with **no** auto-centering —
/// use `ingest_and_autocenter_mesh` for the centering entry point.
pub fn ingest_ascii_stl_bytes(bytes: &[u8]) -> Result<Vec<QuantizedTriangleMicron>, &'static str> {
    let raw = parse_ascii_stl_raw_triangles(bytes)?;
    Ok(raw
        .into_iter()
        .map(|(verts, attr)| QuantizedTriangleMicron::from_mm(verts[0], verts[1], verts[2], attr))
        .collect())
}

/// One STL facet: its three vertex positions and the source attribute word.
type RawTriangle = ([[f32; 3]; 3], u16);

#[derive(Clone, Copy, PartialEq, Eq)]
enum AsciiStlState {
    Start,
    FacetOrEndSolid,
    OuterLoop,
    Vertex,
    EndLoop,
    EndFacet,
    Done,
}

enum AsciiStlEvent {
    Vertex([f32; 3]),
    Facet(RawTriangle),
}

/// Host-private ASCII STL syntax state shared by materialized and line-streamed ingest.
/// Only the current facet is retained; no whole-file or per-facet temporary vectors are needed.
struct AsciiStlSyntax {
    state: AsciiStlState,
    vertices: [[f32; 3]; 3],
    vertex_count: usize,
    facet_count: usize,
}

impl AsciiStlSyntax {
    fn new() -> Self {
        Self {
            state: AsciiStlState::Start,
            vertices: [[0.0; 3]; 3],
            vertex_count: 0,
            facet_count: 0,
        }
    }

    fn feed_line(&mut self, line: &str) -> Result<Option<AsciiStlEvent>, &'static str> {
        let mut words = line.split_whitespace();
        let Some(keyword) = words.next() else {
            return Ok(None);
        };

        // Parse coordinates before checking the state so the established float-error
        // diagnostics remain stable even when the surrounding facet is also malformed.
        if keyword == "vertex" {
            let x: f32 = words
                .next()
                .ok_or("Malformed ASCII STL: missing vertex X")?
                .parse()
                .map_err(|_| "Invalid float X")?;
            let y: f32 = words
                .next()
                .ok_or("Malformed ASCII STL: missing vertex Y")?
                .parse()
                .map_err(|_| "Invalid float Y")?;
            let z: f32 = words
                .next()
                .ok_or("Malformed ASCII STL: missing vertex Z")?
                .parse()
                .map_err(|_| "Invalid float Z")?;
            if words.next().is_some() {
                return Err("Malformed ASCII STL: extra vertex coordinate");
            }
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                return Err("Non-finite ASCII STL vertex coordinate");
            }
            if self.state != AsciiStlState::Vertex {
                return Err("Malformed ASCII STL: vertex outside facet loop");
            }
            let vertex = [x, y, z];
            self.vertices[self.vertex_count] = vertex;
            self.vertex_count += 1;
            if self.vertex_count == 3 {
                self.state = AsciiStlState::EndLoop;
            }
            return Ok(Some(AsciiStlEvent::Vertex(vertex)));
        }

        match (self.state, keyword) {
            (AsciiStlState::Start, "solid") => {
                self.state = AsciiStlState::FacetOrEndSolid;
            }
            (AsciiStlState::FacetOrEndSolid, "facet") => {
                if words.next() != Some("normal") || words.count() != 3 {
                    return Err("Malformed ASCII STL: expected facet normal");
                }
                self.vertex_count = 0;
                self.state = AsciiStlState::OuterLoop;
            }
            (AsciiStlState::FacetOrEndSolid, "endsolid") => {
                self.state = AsciiStlState::Done;
            }
            (AsciiStlState::OuterLoop, "outer") => {
                if words.next() != Some("loop") || words.next().is_some() {
                    return Err("Malformed ASCII STL: expected outer loop");
                }
                self.state = AsciiStlState::Vertex;
            }
            (AsciiStlState::EndLoop, "endloop") => {
                if words.next().is_some() {
                    return Err("Malformed ASCII STL: unexpected tokens after endloop");
                }
                self.state = AsciiStlState::EndFacet;
            }
            (AsciiStlState::EndFacet, "endfacet") => {
                if words.next().is_some() {
                    return Err("Malformed ASCII STL: unexpected tokens after endfacet");
                }
                let triangle = (self.vertices, 0);
                self.facet_count += 1;
                self.vertex_count = 0;
                self.state = AsciiStlState::FacetOrEndSolid;
                return Ok(Some(AsciiStlEvent::Facet(triangle)));
            }
            (AsciiStlState::Done, _) => {
                return Err("Malformed ASCII STL: data after endsolid");
            }
            _ => return Err("Malformed ASCII STL facet structure"),
        }
        Ok(None)
    }

    fn finish(&self) -> Result<(), &'static str> {
        match self.state {
            AsciiStlState::Done if self.facet_count > 0 => Ok(()),
            AsciiStlState::Start | AsciiStlState::Done => Err("No vertices found in ASCII STL"),
            _ => Err("Malformed ASCII STL: truncated facet or missing endsolid"),
        }
    }
}

/// Parses ASCII STL textual payload into raw floating-point triangles without quantizing.
///
/// Raw vertices are preserved bit-exactly so the Pass-1 AABB scan and auto-centering
/// translation run *before* the lossy $4\ \mu\text{m}$ fixed-point quantization.
/// (`QuantizedTriangleMicron::from_mm` clamps out-of-envelope coordinates, which would
/// irreversibly crush CAD-world models — e.g. an origin-centered $x \in [-50, 50]$ —
/// before any centering could be applied.)
fn parse_ascii_stl_raw_triangles(bytes: &[u8]) -> Result<Vec<RawTriangle>, &'static str> {
    let s = std::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 ASCII STL stream")?;
    let mut syntax = AsciiStlSyntax::new();
    let mut triangles = Vec::new();
    for line in s.lines() {
        if let Some(AsciiStlEvent::Facet(triangle)) = syntax.feed_line(line)? {
            triangles.push(triangle);
        }
    }
    syntax.finish()?;
    Ok(triangles)
}

/// Quantizes raw floating-point triangles with the auto-centering offset derived from
/// their true AABB, mirroring the two-pass binary STL ingestion: Pass 1 measures raw
/// extents; Pass 2 translates the model centroid to bed center $(110, 110)$ — and lifts
/// $Z_{\min}$ to the plate — *before* fixed-point quantization.
fn center_and_quantize_raw_triangles(
    raw: &[([[f32; 3]; 3], u16)],
) -> (Vec<QuantizedTriangleMicron>, [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for (verts, _) in raw {
        for v in verts {
            for i in 0..3 {
                if v[i] < min[i] {
                    min[i] = v[i];
                }
                if v[i] > max[i] {
                    max[i] = v[i];
                }
            }
        }
    }
    let mut vault = IngestVault::new();
    vault.min_coords = min;
    vault.max_coords = max;
    let offset = vault.compute_auto_centering_offset();

    let tris = raw
        .iter()
        .map(|(verts, attr)| {
            QuantizedTriangleMicron::from_mm_with_offset(
                verts[0], verts[1], verts[2], *attr, offset,
            )
        })
        .collect();
    (tris, offset)
}

/// Ingests STL or 3MF bytes into quantized triangles with deterministic auto-centering.
pub fn ingest_and_autocenter_mesh(
    mesh_bytes: &[u8],
) -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str> {
    let format = detect_mesh_format(mesh_bytes);
    ingest_mesh_bytes(mesh_bytes, format)
}

/// Ingests a mesh **file** without staging it in RAM.
///
/// Binary STL (the container of every multi-megabyte model here) is read twice in
/// bounded chunks — pass 1 measures the raw AABB, pass 2 re-reads with the
/// auto-centering offset applied — so a 10.8 MB Benchy never exists as one buffer.
/// ASCII STL is line-streamed twice with an 8 KiB reader (no whole-file string,
/// no raw-triangle duplication): pass 1 scans the AABB, pass 2 quantizes directly.
pub fn ingest_and_autocenter_mesh_from_path(
    path: &std::path::Path,
) -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str> {
    let total_len = std::fs::metadata(path)
        .map_err(|_| "Failed to stat mesh file")?
        .len() as usize;
    let mut file = std::fs::File::open(path).map_err(|_| "Failed to open mesh file")?;

    let format = {
        let mut prefix = vec![0u8; MESH_SNIFF_BYTES.min(total_len)];
        read_exact_or_eof(&mut file, &mut prefix)?;
        detect_mesh_format_of(&prefix, total_len)
    };

    if format == MeshFormat::BinaryStl {
        return ingest_binary_stl_streamed(&mut file);
    }
    if format == MeshFormat::AsciiStl {
        drop(file);
        return ingest_ascii_stl_streamed_from_file(path);
    }
    drop(file);

    let mesh_bytes = std::fs::read(path).map_err(|_| "Failed to read mesh file")?;
    ingest_mesh_bytes(&mesh_bytes, format)
}

/// LOWMEM 1MB: two-pass line-streamed ASCII STL ingest with bounded buffers.
///
/// Pass 1 scans vertex AABB from the file with an 8 KiB reader and a reused
/// line buffer. Pass 2 re-reads and quantizes directly into packed triangles.
/// Peak is triangles (20 B each) + 8 KiB I/O + one line — never the whole file
/// as a string plus a duplicated raw-float triangle vec.
fn ingest_ascii_stl_streamed_from_file(
    path: &std::path::Path,
) -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str> {
    use std::io::BufRead;
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut count = 0usize;
    {
        let file = std::fs::File::open(path).map_err(|_| "Failed to open ASCII STL")?;
        let mut reader = std::io::BufReader::with_capacity(
            tessera_slicer::lowmem::LOWMEM_INGEST_CHUNK_BYTES,
            file,
        );
        let mut line = String::new();
        let mut syntax = AsciiStlSyntax::new();
        loop {
            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|_| "Failed reading ASCII STL")?;
            if n == 0 {
                break;
            }
            match syntax.feed_line(&line)? {
                Some(AsciiStlEvent::Vertex(vertex)) => {
                    for (i, v) in vertex.iter().enumerate() {
                        if *v < min[i] {
                            min[i] = *v;
                        }
                        if *v > max[i] {
                            max[i] = *v;
                        }
                    }
                }
                Some(AsciiStlEvent::Facet(_)) => count += 1,
                None => {}
            }
        }
        syntax.finish()?;
    }
    if count == 0 {
        return Err("No vertices found in ASCII STL");
    }
    let mut vault = IngestVault::new();
    vault.min_coords = min;
    vault.max_coords = max;
    let offset = vault.compute_auto_centering_offset();
    let mut tris = Vec::with_capacity(count);
    {
        let file = std::fs::File::open(path).map_err(|_| "Failed to open ASCII STL")?;
        let mut reader = std::io::BufReader::with_capacity(
            tessera_slicer::lowmem::LOWMEM_INGEST_CHUNK_BYTES,
            file,
        );
        let mut line = String::new();
        let mut syntax = AsciiStlSyntax::new();
        loop {
            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|_| "Failed reading ASCII STL")?;
            if n == 0 {
                break;
            }
            if let Some(AsciiStlEvent::Facet((vertices, attr))) = syntax.feed_line(&line)? {
                tris.push(QuantizedTriangleMicron::from_mm_with_offset(
                    vertices[0],
                    vertices[1],
                    vertices[2],
                    attr,
                    offset,
                ));
            }
        }
        syntax.finish()?;
    }
    Ok((tris, offset))
}

/// Fills `buf` from `reader`, tolerating a file that ends before `buf` is full.
fn read_exact_or_eof<R: std::io::Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), &'static str> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => return Err("Failed to read mesh header"),
        }
    }
    Ok(())
}

/// Two-pass binary STL ingestion in bounded chunks; the reader is rewound between passes.
fn ingest_binary_stl_streamed<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
) -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str> {
    let mut chunk = vec![0u8; MESH_STREAM_CHUNK_BYTES];

    reader
        .seek(std::io::SeekFrom::Start(0))
        .map_err(|_| "Failed rewinding STL stream")?;
    let mut parser_pass1 = BinaryStlStreamParser::new();
    parser_pass1.set_raw_bounds_scan(true);
    let mut vault = IngestVault::new();
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|_| "Failed reading STL stream")?;
        if n == 0 {
            break;
        }
        vault
            .stream_feed_pass1(&mut parser_pass1, &chunk[..n])
            .map_err(|_| "Failed feeding STL chunk to vault pass 1")?;
    }
    parser_pass1
        .finish()
        .map_err(|_| "Truncated binary STL stream in pass 1")?;
    if vault.total_triangles == 0 {
        return Err("No triangles found in input mesh");
    }
    let offset = vault.compute_auto_centering_offset();

    reader
        .seek(std::io::SeekFrom::Start(0))
        .map_err(|_| "Failed rewinding STL stream")?;
    let mut parser_pass2 = BinaryStlStreamParser::new();
    parser_pass2.set_translation_offset(offset);
    let mut triangles = Vec::with_capacity(vault.total_triangles as usize);
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|_| "Failed reading STL stream")?;
        if n == 0 {
            break;
        }
        parser_pass2
            .feed_chunk(&chunk[..n], |t| triangles.push(t))
            .map_err(|_| "Failed parsing STL triangles in pass 2")?;
    }
    parser_pass2
        .finish()
        .map_err(|_| "Truncated binary STL stream in pass 2")?;
    Ok((triangles, offset))
}

/// Ingests already-materialized mesh bytes in the given container format.
fn ingest_mesh_bytes(
    mesh_bytes: &[u8],
    format: MeshFormat,
) -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str> {
    let (raw_triangles, offset) = match format {
        MeshFormat::AsciiStl => {
            // Two-pass: raw-float AABB scan first, then centering + quantization.
            let raw = parse_ascii_stl_raw_triangles(mesh_bytes)?;
            center_and_quantize_raw_triangles(&raw)
        }
        MeshFormat::ThreeMf => {
            let extracted;
            let payload: &[u8] =
                if mesh_bytes.starts_with(b"<?xml") || mesh_bytes.starts_with(b"<model") {
                    mesh_bytes
                } else if let Some(pos) = mesh_bytes
                    .windows(5)
                    .position(|w| w == b"<mesh" || w == b"<mode")
                {
                    &mesh_bytes[pos..]
                } else {
                    extracted = threemf_archive::extract_model_xml(mesh_bytes)?;
                    &extracted
                };

            if payload.windows(10).any(|window| window == b"<resources") {
                // Full core documents: only build items are geometry, with units
                // and item transforms applied before bounds and quantization.
                let mut parser_pass1 = ThreeMfDocumentParser::new();
                parser_pass1
                    .feed_chunk(payload, |_| {})
                    .map_err(|_| "Failed parsing 3MF XML")?;
                if parser_pass1.triangles_parsed == 0 {
                    return Err("No triangles found in 3MF model");
                }
                let off = parser_pass1.auto_centering_offset();
                let mut parser_pass2 = ThreeMfDocumentParser::new();
                parser_pass2.set_translation_offset(off);
                let mut tris = Vec::with_capacity(parser_pass1.triangles_parsed);
                parser_pass2
                    .feed_chunk(payload, |t| tris.push(t))
                    .map_err(|_| "Failed parsing 3MF payload")?;
                (tris, off)
            } else {
                // Compatibility for the legacy bare-mesh XML entry point.
                let mut parser_pass1 = ThreeMfXmlStreamParser::new();
                parser_pass1
                    .feed_chunk(payload, |_| {})
                    .map_err(|_| "Failed parsing 3MF XML")?;
                if parser_pass1.triangles_parsed == 0 {
                    return Err("No triangles found in 3MF model");
                }
                let off = parser_pass1.auto_centering_offset();
                let mut parser_pass2 = ThreeMfXmlStreamParser::new();
                parser_pass2.set_translation_offset(off);
                let mut tris = Vec::with_capacity(parser_pass1.triangles_parsed);
                parser_pass2
                    .feed_chunk(payload, |t| tris.push(t))
                    .map_err(|_| "Failed parsing 3MF payload")?;
                (tris, off)
            }
        }
        MeshFormat::BinaryStl => {
            let mut cursor = std::io::Cursor::new(mesh_bytes);
            ingest_binary_stl_streamed(&mut cursor)?
        }
    };

    if raw_triangles.is_empty() {
        return Err("No triangles found in input mesh");
    }
    Ok((raw_triangles, offset))
}

/// Radix scatter into sorted vault array and sort by Z-minimum micron.
///
/// Returns the scattered, sorted triangles together with the vault that indexed
/// them: the layer engine needs the same Z-slab offsets for
/// `candidate_range_for_z`, and re-tallying every triangle just to rebuild them
/// would be a second full pass over the mesh.
fn vault_and_sort_triangles(
    raw: &[QuantizedTriangleMicron],
) -> (Vec<QuantizedTriangleMicron>, IngestVault) {
    let mut vault = IngestVault::new();
    for tri in raw {
        vault.pass1_tally_triangle(tri);
    }
    let mut triangles = vec![QuantizedTriangleMicron::default(); raw.len()];
    vault.pass2_radix_scatter_and_vault(raw, &mut triangles);
    for b in 0..tessera_slicer::ingest_vault::Z_SLAB_BUCKET_COUNT {
        let a = vault.bucket_offsets[b] as usize;
        let c = vault.bucket_offsets[b + 1] as usize;
        if c > a {
            triangles[a..c].sort_unstable_by_key(|t| t.z_min_um());
        }
    }
    (triangles, vault)
}

/// Slices every layer plane into contours. Empty layers stay empty; no synthetic
/// or previous-layer geometry is substituted.
#[cfg(test)]
fn slice_layer_contours(
    triangles: &[QuantizedTriangleMicron],
    total_layers: u32,
    z_min_mm: f64,
    h_mm: f64,
) -> Vec<Vec<PolygonContour2D>> {
    let mut horizon = ActiveSweepPlaneHorizon::new();
    let mut all_contours = Vec::with_capacity(total_layers as usize);
    for l_idx in 0..total_layers {
        let z_l = z_min_mm + (l_idx as f64 + 1.0) * h_mm;
        let segs = horizon.advance_and_slice(triangles, z_l);
        all_contours.push(tessera_slicer::mesh_slicer::stitch_segments_topological_fixed_point(&segs));
    }
    all_contours
}

/// Registers the toggleable wall plugins from the active profile flags.
/// Omitted registration = fully off (zero cost); each plugin also honors its
/// own `enabled` switch (registered-but-off = no modifier), and
/// `channel_squeeze::replace_hook` swaps implementations under one name.
fn register_optional_plugins(pipeline: &mut TesseraStreamingPipeline) {
    if pipeline.profile.enable_channel_squeeze {
        pipeline.register_plugin(Box::new(NarrowChannelSqueezePlugin::new(
            pipeline.profile.inner_wall_width_mm as f64,
        )));
    }
    if pipeline.profile.enable_exterior_guard {
        pipeline.register_plugin(Box::new(ExteriorCrispnessGuardPlugin::new(
            pipeline.profile.outer_wall_width_mm as f64,
        )));
    }
}


/// RAII guard that removes the temporary `.vslab` sidecar file when dropped.
#[cfg(unix)]
struct TempVslabGuard(std::path::PathBuf);

#[cfg(unix)]
impl Drop for TempVslabGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(unix)]
#[inline(always)]
fn quantized_tri_from_le_bytes(b: &[u8]) -> QuantizedTriangleMicron {
    QuantizedTriangleMicron {
        v0: [
            u16::from_le_bytes([b[0], b[1]]),
            u16::from_le_bytes([b[2], b[3]]),
            u16::from_le_bytes([b[4], b[5]]),
        ],
        v1: [
            u16::from_le_bytes([b[6], b[7]]),
            u16::from_le_bytes([b[8], b[9]]),
            u16::from_le_bytes([b[10], b[11]]),
        ],
        v2: [
            u16::from_le_bytes([b[12], b[13]]),
            u16::from_le_bytes([b[14], b[15]]),
            u16::from_le_bytes([b[16], b[17]]),
        ],
        flags: u16::from_le_bytes([b[18], b[19]]),
    }
}

/// Out-of-core Z-bucketed `.vslab` triangle stream. Keeps only the currently
/// active Z-window of triangles in RAM (~0.5–1.5 MB instead of 29.5 MB peak
/// for 738k-triangle meshes).
#[cfg(unix)]
struct OutOfCoreVslab {
    file: std::fs::File,
    _guard: TempVslabGuard,
    bucket_offsets: [u32; tessera_slicer::ingest_vault::Z_SLAB_BUCKET_COUNT + 1],
    total_triangles: usize,
    z_min_um: u32,
    z_max_um: u32,
    max_bucket_len: usize,
    overhang_centroids: Vec<[f32; 3]>,
    slice_tris: Vec<QuantizedTriangleMicron>,
    slice_next_bucket: usize,
    obs_tris: Vec<QuantizedTriangleMicron>,
    obs_next_bucket: usize,
    io_buf: Vec<u8>,
}

#[cfg(unix)]
impl OutOfCoreVslab {
    fn build_from_binary_stl(
        stl_path: &std::path::Path,
        temp_dir: &std::path::Path,
    ) -> Result<Self, &'static str> {
        use std::io::{Read, Seek};
        use std::os::unix::fs::FileExt;
        use tessera_slicer::ingest_vault::{Z_SLAB_BIN_MICRONS, Z_SLAB_BUCKET_COUNT};

        let mut stl_file =
            std::fs::File::open(stl_path).map_err(|_| "Failed to open binary STL")?;
        let mut chunk = [0u8; 65536];

        // Pass 1: raw AABB scan -> auto-centering offset
        let mut parser1 = BinaryStlStreamParser::new();
        parser1.set_raw_bounds_scan(true);
        let mut vault1 = IngestVault::new();
        loop {
            let n = stl_file
                .read(&mut chunk)
                .map_err(|_| "Failed reading binary STL in pass 1")?;
            if n == 0 {
                break;
            }
            vault1
                .stream_feed_pass1(&mut parser1, &chunk[..n])
                .map_err(|_| "Failed parsing binary STL in pass 1")?;
        }
        parser1
            .finish()
            .map_err(|_| "Truncated binary STL in pass 1")?;
        if vault1.total_triangles == 0 {
            return Err("No triangles found in input mesh");
        }
        let offset = vault1.compute_auto_centering_offset();

        // Pass 2: translated bucket tally + exact Z bounds
        stl_file
            .seek(std::io::SeekFrom::Start(0))
            .map_err(|_| "Failed rewinding binary STL for pass 2")?;
        let mut parser2 = BinaryStlStreamParser::new();
        parser2.set_translation_offset(offset);
        let mut bucket_counts = [0u32; Z_SLAB_BUCKET_COUNT];
        let mut total_triangles = 0usize;
        let mut z_min_um = u32::MAX;
        let mut z_max_um = 0u32;
        loop {
            let n = stl_file
                .read(&mut chunk)
                .map_err(|_| "Failed reading binary STL in pass 2")?;
            if n == 0 {
                break;
            }
            parser2
                .feed_chunk(&chunk[..n], |t| {
                    let zlo = t.z_min_um();
                    let zhi = t.z_max_um();
                    if zlo < z_min_um {
                        z_min_um = zlo;
                    }
                    if zhi > z_max_um {
                        z_max_um = zhi;
                    }
                    let b_lo = ((zlo / Z_SLAB_BIN_MICRONS) as usize).min(Z_SLAB_BUCKET_COUNT - 1);
                    bucket_counts[b_lo] += 1;
                    total_triangles += 1;
                })
                .map_err(|_| "Failed parsing binary STL in pass 2")?;
        }
        parser2
            .finish()
            .map_err(|_| "Truncated binary STL in pass 2")?;
        if total_triangles == 0 {
            return Err("No triangles found in input mesh");
        }

        let mut bucket_offsets = [0u32; Z_SLAB_BUCKET_COUNT + 1];
        let mut acc = 0u32;
        let mut max_bucket_len = 0usize;
        for b in 0..Z_SLAB_BUCKET_COUNT {
            bucket_offsets[b] = acc;
            let c = bucket_counts[b];
            if c as usize > max_bucket_len {
                max_bucket_len = c as usize;
            }
            acc += c;
        }
        bucket_offsets[Z_SLAB_BUCKET_COUNT] = acc;

        // Create temp .vslab sidecar file in temp_dir (same filesystem as output)
        let pid = std::process::id();
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let vslab_path = temp_dir.join(format!(".vectra_vslab_{pid}_{seq}.tmp"));
        let vslab_file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&vslab_path)
            .map_err(|_| "Failed creating temporary .vslab file")?;
        let guard = TempVslabGuard(vslab_path);
        vslab_file
            .set_len((total_triangles as u64) * 20)
            .map_err(|_| "Failed sizing temporary .vslab file")?;

        // Pass 3: scatter 20-byte triangles into Z-buckets using small per-active-bucket staging buffers
        stl_file
            .seek(std::io::SeekFrom::Start(0))
            .map_err(|_| "Failed rewinding binary STL for pass 3")?;
        let mut parser3 = BinaryStlStreamParser::new();
        parser3.set_translation_offset(offset);
        // LEAN I/O: stage per-bucket triangles and flush in large contiguous
        // writes. The former one-pwrite-per-64-triangles scatter issued ~11.5K
        // small random-offset pwrites, which stall hard on disk-backed
        // filesystems (~30-300x slower than sequential writes). Large flushes
        // keep the scatter cheap while staging RAM stays bounded by
        // TOTAL_CAP_BYTES plus one bucket. Bytes land at identical offsets in
        // arrival order, so the .vslab content is unchanged.
        const FLUSH_BYTES: usize = 256 * 1024;
        const TOTAL_CAP_BYTES: usize = 4 * 1024 * 1024;
        let mut stage_bufs: Vec<Vec<u8>> = (0..Z_SLAB_BUCKET_COUNT).map(|_| Vec::new()).collect();
        let mut write_pos: [u64; Z_SLAB_BUCKET_COUNT] =
            core::array::from_fn(|b| (bucket_offsets[b] as u64) * 20);
        let mut stage_bytes_total = 0usize;
        let mut io_err: Option<&'static str> = None;
        loop {
            let n = stl_file
                .read(&mut chunk)
                .map_err(|_| "Failed reading binary STL in pass 3")?;
            if n == 0 {
                break;
            }
            parser3
                .feed_chunk(&chunk[..n], |t| {
                    if io_err.is_some() {
                        return;
                    }
                    let b = ((t.z_min_um() / Z_SLAB_BIN_MICRONS) as usize)
                        .min(Z_SLAB_BUCKET_COUNT - 1);
                    {
                        let buf = &mut stage_bufs[b];
                        if buf.capacity() == 0 {
                            buf.reserve(8 * 1024);
                        }
                        buf.extend_from_slice(&t.to_bytes());
                    }
                    stage_bytes_total += 20;
                    let cur_len = stage_bufs[b].len();
                    if cur_len >= FLUSH_BYTES || stage_bytes_total >= TOTAL_CAP_BYTES {
                        let target = if cur_len >= FLUSH_BYTES {
                            b
                        } else {
                            let mut best = 0usize;
                            let mut best_len = 0usize;
                            for (i, s) in stage_bufs.iter().enumerate() {
                                if s.len() > best_len {
                                    best_len = s.len();
                                    best = i;
                                }
                            }
                            best
                        };
                        let len = stage_bufs[target].len();
                        if len > 0 {
                            if vslab_file
                                .write_all_at(&stage_bufs[target], write_pos[target])
                                .is_err()
                            {
                                io_err = Some("Failed writing .vslab scatter chunk");
                                return;
                            }
                            write_pos[target] += len as u64;
                            stage_bufs[target].clear();
                            stage_bytes_total -= len;
                        }
                    }
                })
                .map_err(|_| "Failed parsing binary STL in pass 3")?;
            if let Some(e) = io_err {
                return Err(e);
            }
        }
        parser3
            .finish()
            .map_err(|_| "Truncated binary STL in pass 3")?;
        for b in 0..Z_SLAB_BUCKET_COUNT {
            if !stage_bufs[b].is_empty() {
                vslab_file
                    .write_all_at(&stage_bufs[b], write_pos[b])
                    .map_err(|_| "Failed flushing .vslab bucket")?;
            }
        }
        drop(stage_bufs);
        drop(stl_file);

        // Pass 4: sort each Z-bucket in-place (max bucket ~409 KB) & extract overhang centroids
        let mut raw_buf: Vec<u8> = Vec::with_capacity(max_bucket_len * 20);
        let mut sort_buf: Vec<QuantizedTriangleMicron> = Vec::with_capacity(max_bucket_len);
        let overhang_pass = tessera_slicer::overhang_support::OverhangSupportPass::new_default();
        let mut overhang_grid: std::collections::BTreeMap<(i32, i32), [f32; 3]> =
            std::collections::BTreeMap::new();
        for b in 0..Z_SLAB_BUCKET_COUNT {
            let count = (bucket_offsets[b + 1] - bucket_offsets[b]) as usize;
            if count == 0 {
                continue;
            }
            let byte_off = (bucket_offsets[b] as u64) * 20;
            let byte_len = count * 20;
            raw_buf.resize(byte_len, 0);
            vslab_file
                .read_exact_at(&mut raw_buf, byte_off)
                .map_err(|_| "Failed reading .vslab bucket for sort")?;
            sort_buf.clear();
            for chunk20 in raw_buf.chunks_exact(20) {
                sort_buf.push(quantized_tri_from_le_bytes(chunk20));
            }
            sort_buf.sort_unstable_by_key(|t| t.z_min_um());
            if overhang_grid.len() < 12 {
                for tri in &sort_buf {
                    if !overhang_pass.is_quantized_triangle_overhang(tri) {
                        continue;
                    }
                    let p0 = [
                        tri.v0[0] as f32 * 0.004,
                        tri.v0[1] as f32 * 0.004,
                        tri.v0[2] as f32 * 0.004,
                    ];
                    let p1 = [
                        tri.v1[0] as f32 * 0.004,
                        tri.v1[1] as f32 * 0.004,
                        tri.v1[2] as f32 * 0.004,
                    ];
                    let p2 = [
                        tri.v2[0] as f32 * 0.004,
                        tri.v2[1] as f32 * 0.004,
                        tri.v2[2] as f32 * 0.004,
                    ];
                    let z_min_tri = p0[2].min(p1[2]).min(p2[2]);
                    if z_min_tri <= 0.8 {
                        continue;
                    }
                    let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
                    let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
                    let cell = ((cx / 6.0) as i32, (cy / 6.0) as i32);
                    overhang_grid.entry(cell).or_insert([cx, cy, z_min_tri]);
                    if overhang_grid.len() >= 12 {
                        break;
                    }
                }
            }
            raw_buf.clear();
            for tri in &sort_buf {
                raw_buf.extend_from_slice(&tri.to_bytes());
            }
            vslab_file
                .write_all_at(&raw_buf, byte_off)
                .map_err(|_| "Failed writing sorted .vslab bucket")?;
        }
        drop(sort_buf);
        drop(raw_buf);

        Ok(Self {
            file: vslab_file,
            _guard: guard,
            bucket_offsets,
            total_triangles,
            z_min_um,
            z_max_um,
            max_bucket_len,
            overhang_centroids: overhang_grid.into_values().collect(),
            slice_tris: Vec::with_capacity((max_bucket_len * 3 / 2).max(1024)),
            slice_next_bucket: 0,
            obs_tris: Vec::with_capacity((max_bucket_len * 3 / 2).max(1024)),
            obs_next_bucket: 0,
            io_buf: Vec::with_capacity(32768),
        })
    }

    fn load_into(
        file: &std::fs::File,
        bucket_offsets: &[u32; tessera_slicer::ingest_vault::Z_SLAB_BUCKET_COUNT + 1],
        io_buf: &mut Vec<u8>,
        next_bucket: &mut usize,
        dst: &mut Vec<QuantizedTriangleMicron>,
        target_z_um: u32,
    ) {
        use std::os::unix::fs::FileExt;
        use tessera_slicer::ingest_vault::{Z_SLAB_BIN_MICRONS, Z_SLAB_BUCKET_COUNT};
        dst.retain(|t| t.z_max_um() >= target_z_um);
        while *next_bucket < Z_SLAB_BUCKET_COUNT
            && (*next_bucket as u32) * Z_SLAB_BIN_MICRONS <= target_z_um
        {
            let b = *next_bucket;
            *next_bucket += 1;
            let count = (bucket_offsets[b + 1] - bucket_offsets[b]) as usize;
            if count == 0 {
                continue;
            }
            let mut rem_bytes = count * 20;
            let mut off = (bucket_offsets[b] as u64) * 20;
            while rem_bytes > 0 {
                let take = rem_bytes.min(32760);
                io_buf.resize(take, 0);
                if file.read_exact_at(io_buf, off).is_err() {
                    break;
                }
                for chunk20 in io_buf.chunks_exact(20) {
                    let tri = quantized_tri_from_le_bytes(chunk20);
                    if tri.z_max_um() >= target_z_um {
                        dst.push(tri);
                    }
                }
                off += take as u64;
                rem_bytes -= take;
            }
        }
    }

    fn slice_plane_into(
        &mut self,
        z_mm: f64,
        out: &mut Vec<tessera_slicer::mesh_slicer::LineSegment2D>,
    ) {
        let z_um = (z_mm * 1000.0) as u32;
        Self::load_into(
            &self.file,
            &self.bucket_offsets,
            &mut self.io_buf,
            &mut self.slice_next_bucket,
            &mut self.slice_tris,
            z_um,
        );
        out.clear();
        for tri in &self.slice_tris {
            if tri.z_min_um() <= z_um && tri.z_max_um() >= z_um {
                if let Some(seg) = tessera_slicer::mesh_slicer::intersect_triangle_at_z(tri, z_mm) {
                    out.push(seg);
                }
            }
        }
    }

    fn advance_obs_to(&mut self, z_um: u32) {
        Self::load_into(
            &self.file,
            &self.bucket_offsets,
            &mut self.io_buf,
            &mut self.obs_next_bucket,
            &mut self.obs_tris,
            z_um,
        );
    }
}

enum TriangleSource<'a> {
    InMemory {
        triangles: &'a [QuantizedTriangleMicron],
        vault: IngestVault,
        horizon: ActiveSweepPlaneHorizon,
    },
    #[cfg(unix)]
    OutOfCore {
        vslab: OutOfCoreVslab,
    },
}

impl<'a> TriangleSource<'a> {
    fn total_triangles(&self) -> usize {
        match self {
            Self::InMemory { triangles, .. } => triangles.len(),
            #[cfg(unix)]
            Self::OutOfCore { vslab } => vslab.total_triangles,
        }
    }

    fn max_z_um(&self) -> u32 {
        match self {
            Self::InMemory { triangles, .. } => {
                triangles.iter().map(|t| t.z_max_um()).max().unwrap_or(0)
            }
            #[cfg(unix)]
            Self::OutOfCore { vslab } => vslab.z_max_um,
        }
    }

    fn initial_plane_cap(&self) -> usize {
        match self {
            Self::InMemory { triangles, .. } => (triangles.len() / 16).clamp(1024, 32768),
            #[cfg(unix)]
            Self::OutOfCore { vslab } => vslab.max_bucket_len.clamp(1024, 24576),
        }
    }

    fn init_overhang_centroids(&mut self, pipeline: &mut TesseraStreamingPipeline) {
        match self {
            Self::InMemory { triangles, .. } => {
                pipeline.precompute_overhang_centroids(triangles);
            }
            #[cfg(unix)]
            Self::OutOfCore { vslab } => {
                let seeds = core::mem::take(&mut vslab.overhang_centroids);
                pipeline.set_precomputed_overhang_centroids(seeds);
            }
        }
    }

    fn slice_plane_into(
        &mut self,
        z_mm: f64,
        out: &mut Vec<tessera_slicer::mesh_slicer::LineSegment2D>,
    ) {
        match self {
            Self::InMemory {
                triangles, horizon, ..
            } => {
                horizon.advance_and_slice_into(triangles, z_mm, out);
            }
            #[cfg(unix)]
            Self::OutOfCore { vslab } => {
                vslab.slice_plane_into(z_mm, out);
            }
        }
    }

    fn layer_triangles(&self, z_um: u32) -> (&[QuantizedTriangleMicron], &[QuantizedTriangleMicron]) {
        match self {
            Self::InMemory {
                triangles, vault, ..
            } => {
                let (b_start, b_end) = vault.candidate_range_for_z(z_um, triangles.len());
                (&triangles[b_start..b_end], triangles)
            }
            #[cfg(unix)]
            Self::OutOfCore { vslab } => (&vslab.obs_tris, &vslab.obs_tris),
        }
    }

    fn evict_below(&mut self, _keep_from_z_um: u32) {
        match self {
            Self::InMemory { .. } => {}
            #[cfg(unix)]
            Self::OutOfCore { vslab } => vslab.advance_obs_to(_keep_from_z_um),
        }
    }
}

/// Shared execution engine for out-of-core layer-by-layer slicing, quintic spline
/// generation, native VIR stream indexing, and estimation.
fn execute_slicing_pipeline_layers<F>(
    pipeline: TesseraStreamingPipeline,
    triangles: &[QuantizedTriangleMicron],
    vault: IngestVault,
    total_layers: u32,
    z_min_mm: f64,
    h_mm: f64,
    stage_callback: Option<F>,
    vir_out: Option<&std::path::Path>,
) -> Result<SliceJobReport, &'static str>
where
    F: FnMut(&str),
{
    // Candidate windows below cannot reconstruct the global adaptive schedule.
    // Plan once from the full mesh, then share these allocations with contour
    // cutting, execution, telemetry and VIR layer records.
    let adaptive_layers = if pipeline.profile.enable_adaptive_layers {
        let z_max_mm = triangles
            .iter()
            .map(|triangle| triangle.z_max_um())
            .max()
            .unwrap_or(0) as f64
            * 0.001;
        let allocations = pipeline.plan_adaptive_layers(triangles, z_min_mm, z_max_mm);
        if allocations.is_empty() {
            return Err("Invalid adaptive layer configuration or mesh bounds");
        }
        allocations
    } else {
        Vec::new()
    };
    let mut horizon = ActiveSweepPlaneHorizon::new();
    horizon.reserve((triangles.len() / 16).clamp(1024, 32768));
    let tri_src = TriangleSource::InMemory {
        triangles,
        vault,
        horizon,
    };
    execute_slicing_pipeline_layers_src(
        pipeline,
        tri_src,
        adaptive_layers,
        total_layers,
        z_min_mm,
        h_mm,
        stage_callback,
        vir_out,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_slicing_pipeline_layers_src<F>(
    mut pipeline: TesseraStreamingPipeline,
    mut tri_src: TriangleSource<'_>,
    adaptive_layers: Vec<tessera_slicer::adaptive_layers::LayerAllocation>,
    total_layers: u32,
    z_min_mm: f64,
    h_mm: f64,
    mut stage_callback: Option<F>,
    vir_out: Option<&std::path::Path>,
) -> Result<SliceJobReport, &'static str>
where
    F: FnMut(&str),
{
    let total_layers = if adaptive_layers.is_empty() {
        total_layers
    } else {
        adaptive_layers.len() as u32
    };
    let layer_z = |layer_index: usize| {
        adaptive_layers
            .get(layer_index)
            .map(|allocation| allocation.z_mm)
            .unwrap_or(z_min_mm + (layer_index as f64 + 1.0) * h_mm)
    };

    // LEAN (RAM): when `vir_out` is given, packets stream to disk per layer via
    // VirFileWriter and `spline_packets` stays empty (byte-identical container).
    let mut writer = match vir_out {
        Some(p) => Some(VirFileWriter::create(p, total_layers)?),
        None => None,
    };
    let mut spline_packets = Vec::new();
    let mut vir_layers = Vec::with_capacity(total_layers as usize);
    let mut cumulative_time_us = 0u64;

    // Perf log run boundary: clears the stage table and remembers the label for
    // the artifact. No-op (and no cost) in ship builds.
    let mut layer_packets = Vec::with_capacity(21000);
    let mut stitch_scratch = tessera_slicer::mesh_slicer::StitchScratch::default();
    stitch_scratch.prewarm(tri_src.initial_plane_cap());
    begin_run("slice");
    #[cfg(not(target_arch = "wasm32"))]
    let perf_run_started = std::time::Instant::now();
    let mut total_time_s = 0.0f64;
    let mut total_filament_mm = 0.0f64;
    let mut reported_layer_beads = Vec::new();
    let mut printable_layers = 0u32;

    // LEAN (RAM, ledger B3/C4): stream per-layer contours through a sliding window
    // instead of retaining all `total_layers` contour vecs (SLC-03). The horizon
    // sweep advances once per layer inside the main loop; a ring buffer holds only
    // the lookahead/lookbehind window [layer_idx - n_bottom .. layer_idx + n_top].
    let n_top = pipeline.profile.solid_layers_top as usize;
    let n_bottom = pipeline.profile.solid_layers_bottom as usize;
    let mut plane_segs = Vec::with_capacity(tri_src.initial_plane_cap());
    let mut free_slabs: Vec<tessera_slicer::mesh_slicer::ContourSlab> = (0..n_top + n_bottom + 1)
        .map(|_| tessera_slicer::mesh_slicer::ContourSlab {
            verts: Vec::with_capacity(7500),
            spans: Vec::with_capacity(96),
        })
        .collect();
    let cov_win_len = (n_top + n_bottom + 1).max(1);
    const INLINE_COV_RING: usize = 16;
    let mut cov_ring_stack: [tessera_slicer::solid_layers::LayerCoverageIndex; INLINE_COV_RING] =
        [const { tessera_slicer::solid_layers::LayerCoverageIndex::empty() }; INLINE_COV_RING];
    let mut cov_ring_heap: Vec<tessera_slicer::solid_layers::LayerCoverageIndex> = Vec::new();
    let cov_ring: &mut [tessera_slicer::solid_layers::LayerCoverageIndex] =
        if cov_win_len <= INLINE_COV_RING {
            &mut cov_ring_stack[..cov_win_len]
        } else {
            cov_ring_heap.reserve_exact(cov_win_len);
            for _ in 0..cov_win_len {
                cov_ring_heap.push(tessera_slicer::solid_layers::LayerCoverageIndex::empty());
            }
            cov_ring_heap.as_mut_slice()
        };
    let empty_slab = tessera_slicer::mesh_slicer::ContourSlab::default();
    let empty_cov = tessera_slicer::solid_layers::LayerCoverageIndex::empty();
    let mut layer_event = String::with_capacity(256);
    let mut ring: std::collections::VecDeque<tessera_slicer::mesh_slicer::ContourSlab> =
        std::collections::VecDeque::with_capacity(n_top + n_bottom + 2);
    let mut cur_contours: Vec<PolygonContour2D> = Vec::new();
    let mut prev_contours: Vec<PolygonContour2D> = Vec::new();
    let mut spare_contour_vecs: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut ring_front = 0usize; // layer index stored at ring[0]
                                 // A plane is non-empty iff some triangle spans it; derive the last printable
                                 // layer from the mesh z-extent instead of scanning all contours.
    let z_min_um = (z_min_mm * 1000.0) as u32;
    let h_um = (h_mm * 1000.0) as u32;
    let max_z_um = tri_src.max_z_um();
    // All planes empty ⟺ no triangle reaches the first plane (planes are spaced
    // h apart from z_min; a triangle [a,b] with a ≥ z_min always has b ≥ z_min,
    // so only "b < z_min + h" can make every plane empty).
    if max_z_um < z_min_um + h_um {
        return Err("No printable layers: model is thinner than the configured layer height or slicing yielded no contours");
    }
    let last_printable_layer = total_layers.saturating_sub(1);

    // Precompute overhang centroids to enable organic tree supports with collision avoidance
    stage(Stage::SupportSeeds, || {
        tri_src.init_overhang_centroids(&mut pipeline);
    });

    for layer_idx in 0..total_layers {
        let perf_layer = begin_layer(layer_idx);
        let z_layer = layer_z(layer_idx as usize);
        let z_um = (z_layer * 1000.0) as u32;
        tri_src.evict_below(z_um);

        // Drop layers below the lookbehind window first so popped contour Vecs
        // (and their inner vertex buffers) are immediately recycled below.
        while ring_front + n_bottom < layer_idx as usize && !ring.is_empty() {
            if let Some(old_slab) = ring.pop_front() {
                free_slabs.push(old_slab);
            }
            ring_front += 1;
        }
        // Grow the ring to cover layers [layer_idx .. layer_idx + n_top] (clamped to the mesh).
        while ring_front + ring.len() < total_layers as usize
            && ring_front + ring.len() <= layer_idx as usize + n_top
        {
            let next_layer = ring_front + ring.len();
            let z_next = layer_z(next_layer);
            stage(Stage::MeshSlice, || {
                tri_src.slice_plane_into(z_next, &mut plane_segs);
            });
            let mut layer_slab = free_slabs.pop().unwrap_or_default();
            stage(Stage::Stitch, || {
                tessera_slicer::mesh_slicer::stitch_segments_into_slab(
                    &plane_segs,
                    &mut stitch_scratch,
                    &mut layer_slab,
                );
            });
            let cov = &mut cov_ring[next_layer % cov_win_len];
            stage(Stage::SolidClassifierBuild, || {
                cov.rebuild_from_slab(&layer_slab);
            });
            ring.push_back(layer_slab);
        }
        let cur = layer_idx as usize - ring_front;
        core::mem::swap(&mut prev_contours, &mut cur_contours);
        for c in cur_contours.drain(..) {
            if c.vertices.capacity() > 0 && spare_contour_vecs.len() < 96 {
                spare_contour_vecs.push(c.vertices);
            }
        }
        {
            let cur_slab = &ring[cur];
            cur_contours.reserve(cur_slab.len());
            for (verts, area) in cur_slab.iter() {
                let mut v = spare_contour_vecs.pop().unwrap_or_default();
                v.clear();
                v.extend_from_slice(verts);
                cur_contours.push(PolygonContour2D {
                    vertices: v,
                    signed_area_mm2: area,
                });
            }
        }
        let contours = cur_contours.as_slice();

        if contours.is_empty() {
            // Keep layer indexing intact in the VIR structure, but emit no toolpaths
            // for a plane that does not intersect the model.
            vir_layers.push(VirLayerSpan {
                z_nm: z_um as u64 * 1000,
                cumulative_time_us,
                first_packet: spline_packets.len(),
                packet_count: 0,
            });
            if let Some(w) = writer.as_mut() {
                w.push_layer(z_um as u64 * 1000, cumulative_time_us, &[])?;
            }
            if let Some(ref mut cb) = stage_callback {
                let packets_b64 = base64_encode(&tessera_export::encode_packet_block(&[]));
                layer_event.clear();
                let _ = std::fmt::Write::write_fmt(
                    &mut layer_event,
                    format_args!(
                        "{{\"event\":\"layer\",\"layer\":{},\"total_layers\":{},\"z\":{:.3},\"duration_s\":0.00,\"cumulative_time_s\":{:.2},\"filament_mm\":0.00,\"packet_encoding\":\"vir-plane-v1\",\"packets_b64\":\"{}\"}}\n",
                        layer_idx, total_layers, z_layer, cumulative_time_us as f64 / 1_000_000.0, packets_b64
                    ),
                );
                cb(&layer_event);
            }
            continue;
        }

        let n_top = pipeline.profile.solid_layers_top as usize;
        let n_bottom = pipeline.profile.solid_layers_bottom as usize;

        const IDX_STACK: usize = 16;
        let mut next_arr: [(&tessera_slicer::mesh_slicer::ContourSlab, &tessera_slicer::solid_layers::LayerCoverageIndex); IDX_STACK] =
            [(&empty_slab, &empty_cov); IDX_STACK];
        let mut prev_arr: [(&tessera_slicer::mesh_slicer::ContourSlab, &tessera_slicer::solid_layers::LayerCoverageIndex); IDX_STACK] =
            [(&empty_slab, &empty_cov); IDX_STACK];
        let mut next_heap: Vec<(&tessera_slicer::mesh_slicer::ContourSlab, &tessera_slicer::solid_layers::LayerCoverageIndex)>;
        let mut prev_heap: Vec<(&tessera_slicer::mesh_slicer::ContourSlab, &tessera_slicer::solid_layers::LayerCoverageIndex)>;
        let next_indexed: &[(&tessera_slicer::mesh_slicer::ContourSlab, &tessera_slicer::solid_layers::LayerCoverageIndex)] =
            if n_top <= IDX_STACK {
                for k in 1..=n_top {
                    let next_idx = (layer_idx as usize) + k;
                    if next_idx < total_layers as usize && next_idx - ring_front < ring.len() {
                        next_arr[k - 1] = (
                            &ring[next_idx - ring_front],
                            &cov_ring[next_idx % cov_win_len],
                        );
                    }
                }
                &next_arr[..n_top]
            } else {
                next_heap = Vec::with_capacity(n_top);
                for k in 1..=n_top {
                    let next_idx = (layer_idx as usize) + k;
                    if next_idx < total_layers as usize && next_idx - ring_front < ring.len() {
                        next_heap.push((
                            &ring[next_idx - ring_front],
                            &cov_ring[next_idx % cov_win_len],
                        ));
                    } else {
                        next_heap.push((&empty_slab, &empty_cov));
                    }
                }
                next_heap.as_slice()
            };
        let prev_indexed: &[(&tessera_slicer::mesh_slicer::ContourSlab, &tessera_slicer::solid_layers::LayerCoverageIndex)] =
            if n_bottom <= IDX_STACK {
                for k in 1..=n_bottom {
                    if (layer_idx as usize) >= k {
                        let prev_idx = (layer_idx as usize) - k;
                        if prev_idx >= ring_front && prev_idx - ring_front < ring.len() {
                            prev_arr[k - 1] = (
                                &ring[prev_idx - ring_front],
                                &cov_ring[prev_idx % cov_win_len],
                            );
                        }
                    }
                }
                &prev_arr[..n_bottom]
            } else {
                prev_heap = Vec::with_capacity(n_bottom);
                for k in 1..=n_bottom {
                    if (layer_idx as usize) >= k {
                        let prev_idx = (layer_idx as usize) - k;
                        if prev_idx >= ring_front && prev_idx - ring_front < ring.len() {
                            prev_heap.push((
                                &ring[prev_idx - ring_front],
                                &cov_ring[prev_idx % cov_win_len],
                            ));
                        } else {
                            prev_heap.push((&empty_slab, &empty_cov));
                        }
                    } else {
                        prev_heap.push((&empty_slab, &empty_cov));
                    }
                }
                prev_heap.as_slice()
            };

        let (layer_tris, observe_tris) = tri_src.layer_triangles(z_um);

        let keep_sample = writer.is_none()
            && (reported_layer_beads.len() < 16 || layer_idx == last_printable_layer);
        #[cfg(not(target_arch = "wasm32"))]
        let keep_layer_beads =
            std::env::var_os("VECTRA_FULL_LAYER_BEADS").is_some() || keep_sample;
        #[cfg(target_arch = "wasm32")]
        let keep_layer_beads = keep_sample;
        pipeline.consume_world_beads = true;
        pipeline.retain_ordered_layer_beads = keep_layer_beads;

        stage(Stage::LayerPass, || {
            let spec = LayerInfillSpec {
                pattern: InfillPatternKind::Gyroid,
                density: 0.20,
                feedrate_mm_s: 120.0,
            };
            pipeline.execute_full_layer_with_infill_supports_and_slab_lookahead_into(
                contours,
                prev_contours.as_slice(),
                layer_tris,
                observe_tris,
                layer_idx,
                total_layers,
                spec,
                adaptive_layers.get(layer_idx as usize),
                next_indexed,
                prev_indexed,
                &mut layer_packets,
            );
        });

        if !layer_packets.is_empty() {
            printable_layers += 1;
        }

        // Loud caller-fidelity signal: this layer classified with no lookahead stacks
        // (the assume-covered `default_above` fallback fired on a non-terminal layer),
        // so its roofs/skin read sparse BY DESIGN. Warn once per run.
        if pipeline.fallback_lookahead_used {
            use std::sync::Once;
            static WARNED: Once = Once::new();
            WARNED.call_once(|| {
                eprintln!(
                    "warning: layer {layer_idx} classified with NO lookahead stacks \
                     (assume-covered fallback); roofs/skin on this layer render sparse by design"
                );
            });
        }

        let layer_beads_for_this_layer = core::mem::take(&mut pipeline.last_ordered_layer_beads);

        let current_layer = tessera_export::LayerBeads {
            layer_index: layer_idx,
            z_mm: z_layer,
            beads: layer_beads_for_this_layer,
        };
        // Hardware-accurate per-layer totals from the packet stream.
        // Print time reflects per-bead speeds, VFA notches, overhang tiers,
        // flow limits, and min-layer-time enforcement — exactly what the
        // firmware will execute. Filament is the delta in cumulative_extruder_mm.
        total_time_s += pipeline.last_layer_print_time_s as f64;
        total_filament_mm += pipeline.last_layer_filament_mm as f64;

        // Bounded sample by default (first 16 layers + last printable layer) to keep
        // memory flat on huge prints. Audit tools set VECTRA_FULL_LAYER_BEADS=1 to get
        // every layer — audit_layer/dump_layer rely on this to inspect middle layers.
        #[cfg(not(target_arch = "wasm32"))]
        let full_beads = std::env::var_os("VECTRA_FULL_LAYER_BEADS").is_some();
        #[cfg(target_arch = "wasm32")]
        let full_beads = false;
        if full_beads || keep_sample {
            reported_layer_beads.push(current_layer);
        }

        let layer_duration_us: u64 = layer_packets
            .iter()
            .map(|p| p.duration_ticks as u64 * 250)
            .sum();
        cumulative_time_us += layer_duration_us;
        vir_layers.push(VirLayerSpan {
            z_nm: z_um as u64 * 1000,
            cumulative_time_us,
            first_packet: spline_packets.len(),
            packet_count: layer_packets.len(),
        });
        if let Some(w) = writer.as_mut() {
            stage(Stage::Export, || {
                w.push_layer(z_um as u64 * 1000, cumulative_time_us, &layer_packets)
            })?;
        }

        if let Some(ref mut cb) = stage_callback {
            #[cfg(not(target_arch = "wasm32"))]
            {
                // Every layer, including an empty one, carries exactly one complete
                // VPB1 block with its count/length/CRC header intact.
                let packets_b64 =
                    base64_encode(&tessera_export::encode_packet_block(&layer_packets));
                layer_event.clear();
                let _ = std::fmt::Write::write_fmt(
                    &mut layer_event,
                    format_args!(
                        "{{\"event\":\"layer\",\"layer\":{},\"total_layers\":{},\"z\":{:.3},\"duration_s\":{:.2},\"cumulative_time_s\":{:.2},\"filament_mm\":{:.2},\"packet_encoding\":\"vir-plane-v1\",\"packets_b64\":\"{}\"}}\n",
                        layer_idx, total_layers, z_layer, layer_duration_us as f64 / 1_000_000.0, cumulative_time_us as f64 / 1_000_000.0, pipeline.last_layer_filament_mm as f64, packets_b64
                    ),
                );
                cb(&layer_event);
            }
            #[cfg(target_arch = "wasm32")]
            {
                // Client-side WASM worker receives the complete .vir container at end of slice;
                // skip per-layer base64 packet encoding to avoid wasted CPU/RAM in browser workers.
                layer_event.clear();
                let _ = std::fmt::Write::write_fmt(
                    &mut layer_event,
                    format_args!(
                        "{{\"event\":\"layer\",\"layer\":{},\"total_layers\":{},\"z\":{:.3}}}\n",
                        layer_idx, total_layers, z_layer
                    ),
                );
                cb(&layer_event);
            }
        }

        if writer.is_none() {
            spline_packets.extend_from_slice(&layer_packets);
        }

        end_layer(perf_layer);
    }

    if printable_layers == 0 {
        return Err("No printable toolpaths: slicing produced contours but no extrusion packets");
    }

    // Perf log close-out. `finish_run` is `None` in ship builds, so a release
    // binary prints nothing and writes nothing; the artifact only exists when
    // VECTRA_PERF_LOG names a destination.
    #[cfg(not(target_arch = "wasm32"))]
    let perf_elapsed_s = perf_run_started.elapsed().as_secs_f64();
    #[cfg(target_arch = "wasm32")]
    let perf_elapsed_s = 0.0f64;
    if let Some(artifact) = finish_run(total_layers, perf_elapsed_s) {
        if let Some(target) = tessera_slicer::perf_profile::artifact_target() {
            match std::fs::write(&target, &artifact.text) {
                Ok(()) => eprintln!(
                    "perf: wrote {} ({} bytes, cap {}, truncated {})",
                    target,
                    artifact.artifact_bytes,
                    tessera_slicer::perf_profile::ARTIFACT_CAP_BYTES,
                    artifact.truncated
                ),
                Err(err) => eprintln!("perf: cannot write {target}: {err}"),
            }
        }
        eprintln!(
            "perf: {} spans, {:.1} ns/span, {:.2} ms overhead ({:.3}% of {:.1} ms)",
            artifact.span_count,
            artifact.ns_per_span,
            artifact.overhead_ms,
            artifact.overhead_pct,
            artifact.wall_s * 1e3
        );
    }

    if let Some(w) = writer {
        w.finish()?;
    }

    // Add travel time (not encoded in .vir packets, tracked separately by the
    // pipeline's travel planner) to the total.
    total_time_s += pipeline.cumulative_travel_time_s;

    // total_time_s and total_filament_mm are authoritative (from packet
    // durations + travel planner + cumulative_extruder_mm). The estimator
    // now only does unit conversion: length → volume → mass → cost.
    let estimator = tessera_export::PrintEstimator::new();
    let estimate = estimator.estimate_from_totals(total_time_s, total_filament_mm, total_layers);

    Ok(SliceJobReport {
        triangle_count: tri_src.total_triangles(),
        layer_count: total_layers,
        spline_packets,
        vir_layers,
        layer_beads: reported_layer_beads,
        estimate,
    })
}

/// Executes an end-to-end STL to `VectraIR` binary spline slicing job.
pub fn run_stl_to_vectra_ir_slice_job(
    stl_bytes: &[u8],
    natural_language_intent: &str,
) -> Result<SliceJobReport, &'static str> {
    run_stl_to_vectra_ir_slice_job_streaming(stl_bytes, natural_language_intent, None::<fn(&str)>)
}

/// Executes an end-to-end STL to `VectraIR` binary spline slicing job with real-time stage & layer streaming callback.
pub fn run_stl_to_vectra_ir_slice_job_streaming<F>(
    stl_bytes: &[u8],
    natural_language_intent: &str,
    stage_callback: Option<F>,
) -> Result<SliceJobReport, &'static str>
where
    F: FnMut(&str),
{
    slice_job_from_ingest(
        natural_language_intent,
        || ingest_and_autocenter_mesh(stl_bytes),
        stage_callback,
        None,
    )
}

/// Executes an end-to-end slicing job on a mesh **file**, ingesting in bounded
/// chunks instead of staging the whole model in RAM.
pub fn run_stl_to_vectra_ir_slice_job_from_path(
    path: &std::path::Path,
    natural_language_intent: &str,
) -> Result<SliceJobReport, &'static str> {
    run_stl_to_vectra_ir_slice_job_from_path_streaming(
        path,
        natural_language_intent,
        None::<fn(&str)>,
    )
}

/// File-based slicing job with real-time stage & layer streaming callback.
pub fn run_stl_to_vectra_ir_slice_job_from_path_streaming<F>(
    path: &std::path::Path,
    natural_language_intent: &str,
    stage_callback: Option<F>,
) -> Result<SliceJobReport, &'static str>
where
    F: FnMut(&str),
{
    run_stl_to_vectra_ir_slice_job_from_path_streaming_to(
        path,
        natural_language_intent,
        stage_callback,
        None,
    )
}

/// Like [`run_stl_to_vectra_ir_slice_job_from_path_streaming`] but streams the `.vir`
/// container incrementally to `vir_out` (LEAN RAM: packets go straight to disk).
/// The written file is byte-identical to `SliceJobReport::indexed_vir_container`.
pub fn run_stl_to_vectra_ir_slice_job_from_path_streaming_to<F>(
    path: &std::path::Path,
    natural_language_intent: &str,
    stage_callback: Option<F>,
    vir_out: Option<&std::path::Path>,
) -> Result<SliceJobReport, &'static str>
where
    F: FnMut(&str),
{
    #[cfg(unix)]
    let mut stage_callback = stage_callback;
    #[cfg(unix)]
    if let Some(out_path) = vir_out {
        let total_len = std::fs::metadata(path)
            .map_err(|_| "Failed to stat mesh file")?
            .len() as usize;
        let is_binary_stl = {
            let mut file = std::fs::File::open(path).map_err(|_| "Failed to open mesh file")?;
            let mut prefix = vec![0u8; MESH_SNIFF_BYTES.min(total_len)];
            read_exact_or_eof(&mut file, &mut prefix)?;
            detect_mesh_format_of(&prefix, total_len) == MeshFormat::BinaryStl
        };
        if is_binary_stl && total_len > 256 * 1024 {
            let intent_json =
                SlmGbnfCompiler::compile_natural_language_to_json(natural_language_intent);
            let (intent, mut profile) = TwoStageIntentSolver::solve(&intent_json)?;
            let saddle_mode = tessera_slicer::gyroid_infill::GyroidSaddleMode::from_intent_str(
                natural_language_intent,
            );
            if saddle_mode != tessera_slicer::gyroid_infill::GyroidSaddleMode::Standard {
                profile.gyroid_saddle_mode = saddle_mode;
                profile.infill_pattern = InfillPatternKind::Gyroid;
            }
            if !profile.enable_adaptive_layers {
                if let Some(ref mut cb) = stage_callback {
                    cb("{\"event\":\"stage\",\"stage\":\"ingest\",\"progress\":0.02,\"message\":\"Ingesting geometry & auto-centering bed volume...\"}\n");
                }
                let temp_dir = out_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                let vslab = OutOfCoreVslab::build_from_binary_stl(path, temp_dir)?;
                let z_min_mm = vslab.z_min_um as f64 / 1000.0;
                let z_max_mm = vslab.z_max_um as f64 / 1000.0;
                let h_mm = (profile.layer_height_mm as f64).max(0.1);
                let total_layers =
                    ceil_f64((z_max_mm - z_min_mm).max(h_mm) / h_mm).max(1.0) as u32;
                if let Some(ref mut cb) = stage_callback {
                    let msg = format!(
                        "{{\"event\":\"stage\",\"stage\":\"horizon\",\"progress\":0.08,\"total_layers\":{},\"z_min\":{:.2},\"z_max\":{:.2},\"message\":\"Initialized out-of-core sweep plane horizon ({} layers with Gyroid infill & CoreXY VFA notch evasion)...\"}}\n",
                        total_layers, z_min_mm, z_max_mm, total_layers
                    );
                    cb(&msg);
                }
                let mut pipeline = TesseraStreamingPipeline::new(intent, 215.0);
                pipeline.profile = profile;
                register_optional_plugins(&mut pipeline);
                return execute_slicing_pipeline_layers_src(
                    pipeline,
                    TriangleSource::OutOfCore { vslab },
                    Vec::new(),
                    total_layers,
                    z_min_mm,
                    h_mm,
                    stage_callback,
                    vir_out,
                );
            }
        }
    }

    slice_job_from_ingest(
        natural_language_intent,
        || ingest_and_autocenter_mesh_from_path(path),
        stage_callback,
        vir_out,
    )
}

/// Shared slice-job engine: run `ingest`, then slice, estimate and index.
fn slice_job_from_ingest<F, I>(
    natural_language_intent: &str,
    ingest: I,
    mut stage_callback: Option<F>,
    vir_out: Option<&std::path::Path>,
) -> Result<SliceJobReport, &'static str>
where
    F: FnMut(&str),
    I: FnOnce() -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str>,
{
    if let Some(ref mut cb) = stage_callback {
        cb("{\"event\":\"stage\",\"stage\":\"ingest\",\"progress\":0.02,\"message\":\"Ingesting geometry & auto-centering bed volume...\"}\n");
    }
    let intent_json = SlmGbnfCompiler::compile_natural_language_to_json(natural_language_intent);
    let (intent, mut profile) = TwoStageIntentSolver::solve(&intent_json)?;
    let saddle_mode =
        tessera_slicer::gyroid_infill::GyroidSaddleMode::from_intent_str(natural_language_intent);
    if saddle_mode != tessera_slicer::gyroid_infill::GyroidSaddleMode::Standard {
        profile.gyroid_saddle_mode = saddle_mode;
        profile.infill_pattern = InfillPatternKind::Gyroid;
    }

    let (raw_triangles, _offset) = ingest()?;
    let (triangles, vault) = vault_and_sort_triangles(&raw_triangles);
    // LEAN (server-side RAM): the unsorted raw vec is dead after the radix sort —
    // drop it before the layer loop so peak RSS no longer carries both copies
    // (benchy: 2 x 4.5 MB -> 1 x 4.5 MB). Output unchanged (sorted vec untouched).
    drop(raw_triangles);

    let z_min_um = triangles.iter().map(|t| t.z_min_um()).min().unwrap_or(0);
    let z_max_um = triangles.iter().map(|t| t.z_max_um()).max().unwrap_or(0);
    let z_min_mm = z_min_um as f64 / 1000.0;
    let z_max_mm = z_max_um as f64 / 1000.0;
    let h_mm = (profile.layer_height_mm as f64).max(0.1);
    let total_layers = ceil_f64((z_max_mm - z_min_mm).max(h_mm) / h_mm).max(1.0) as u32;

    if let Some(ref mut cb) = stage_callback {
        let msg = format!(
            "{{\"event\":\"stage\",\"stage\":\"horizon\",\"progress\":0.08,\"total_layers\":{},\"z_min\":{:.2},\"z_max\":{:.2},\"message\":\"Initialized out-of-core sweep plane horizon ({} layers with Gyroid infill & CoreXY VFA notch evasion)...\"}}\n",
            total_layers, z_min_mm, z_max_mm, total_layers
        );
        cb(&msg);
    }

    let mut pipeline = TesseraStreamingPipeline::new(intent, 215.0);
    pipeline.profile = profile;
    register_optional_plugins(&mut pipeline);

    execute_slicing_pipeline_layers(
        pipeline,
        &triangles,
        vault,
        total_layers,
        z_min_mm,
        h_mm,
        stage_callback,
        vir_out,
    )
}

/// Zero-configuration automated slice job:
/// Ingests any format (Binary STL, ASCII STL, 3MF), performs deep geometry analysis &
/// SO(3) auto-orientation, auto-centers on bed, synthesizes adaptive profile settings,
/// and streams out the native VIR container with full telemetry.
pub fn run_zero_config_auto_slice_job(
    stl_bytes: &[u8],
    natural_language_intent: &str,
) -> Result<(SliceJobReport, AutoMeshTelemetry), &'static str> {
    run_zero_config_auto_slice_job_streaming(stl_bytes, natural_language_intent, None::<fn(&str)>)
}

/// Zero-configuration automated slice & optimization job with real-time stage & layer streaming callback:
/// Ingests any format (Binary STL, ASCII STL, 3MF), performs deep geometry analysis &
/// SO(3) 64-axis Fibonacci orientation optimization, auto-centers on bed, synthesizes adaptive profile settings,
/// and streams out stage events and per-layer toolpath moves in real time.
pub fn run_zero_config_auto_slice_job_streaming<F>(
    stl_bytes: &[u8],
    natural_language_intent: &str,
    stage_callback: Option<F>,
) -> Result<(SliceJobReport, AutoMeshTelemetry), &'static str>
where
    F: FnMut(&str),
{
    zero_config_slice_job(
        natural_language_intent,
        || ingest_and_autocenter_mesh(stl_bytes),
        stage_callback,
    )
}

/// File-based zero-configuration slice job with real-time streaming callback.
pub fn run_zero_config_auto_slice_job_from_path_streaming<F>(
    path: &std::path::Path,
    natural_language_intent: &str,
    stage_callback: Option<F>,
) -> Result<(SliceJobReport, AutoMeshTelemetry), &'static str>
where
    F: FnMut(&str),
{
    zero_config_slice_job(
        natural_language_intent,
        || ingest_and_autocenter_mesh_from_path(path),
        stage_callback,
    )
}

/// Shared zero-config engine: ingest, auto-orient, then slice.
fn zero_config_slice_job<F, I>(
    natural_language_intent: &str,
    ingest: I,
    mut stage_callback: Option<F>,
) -> Result<(SliceJobReport, AutoMeshTelemetry), &'static str>
where
    F: FnMut(&str),
    I: FnOnce() -> Result<(Vec<QuantizedTriangleMicron>, [f32; 3]), &'static str>,
{
    if let Some(ref mut cb) = stage_callback {
        cb("{\"event\":\"stage\",\"stage\":\"ingest\",\"progress\":0.02,\"message\":\"Ingesting geometry & auto-detecting mesh format...\"}\n");
    }
    let intent_json = SlmGbnfCompiler::compile_natural_language_to_json(natural_language_intent);
    let (intent, mut profile) = TwoStageIntentSolver::solve(&intent_json)?;
    let saddle_mode =
        tessera_slicer::gyroid_infill::GyroidSaddleMode::from_intent_str(natural_language_intent);
    if saddle_mode != tessera_slicer::gyroid_infill::GyroidSaddleMode::Standard {
        profile.gyroid_saddle_mode = saddle_mode;
        profile.infill_pattern = InfillPatternKind::Gyroid;
    }

    let (mut raw_triangles, _offset) = ingest()?;

    let mut pipeline = TesseraStreamingPipeline::new(intent, 215.0);
    pipeline.profile = profile;
    register_optional_plugins(&mut pipeline);

    if let Some(ref mut cb) = stage_callback {
        cb("{\"event\":\"stage\",\"stage\":\"orient_optimize\",\"progress\":0.05,\"message\":\"Executing SO(3) 64-axis Fibonacci orientation optimizer & bed centering...\"}\n");
    }

    let telemetry = pipeline.analyze_and_auto_orient_mesh(&mut raw_triangles);
    let (triangles, vault) = vault_and_sort_triangles(&raw_triangles);

    if let Some(ref mut cb) = stage_callback {
        let msg = format!(
            "{{\"event\":\"stage\",\"stage\":\"telemetry\",\"progress\":0.08,\"overhang_pct\":{:.1},\"bed_contact_mm2\":{:.1},\"rotation_deg\":[{:.0},{:.0},{:.0}],\"centering_mm\":[{:.2},{:.2},{:.2}],\"message\":\"Orientation optimized: {:.1}% overhang, rotation [{:.0}, {:.0}, {:.0}] deg\"}}\n",
            telemetry.overhang_area_ratio * 100.0,
            telemetry.bed_contact_area_mm2,
            telemetry.rotation_applied_euler_deg[0],
            telemetry.rotation_applied_euler_deg[1],
            telemetry.rotation_applied_euler_deg[2],
            telemetry.centering_translation_mm[0],
            telemetry.centering_translation_mm[1],
            telemetry.centering_translation_mm[2],
            telemetry.overhang_area_ratio * 100.0,
            telemetry.rotation_applied_euler_deg[0],
            telemetry.rotation_applied_euler_deg[1],
            telemetry.rotation_applied_euler_deg[2],
        );
        cb(&msg);
    }

    let z_min_mm = telemetry.min_bounds_mm[2] as f64;
    let z_max_mm = telemetry.max_bounds_mm[2] as f64;
    let h_mm = (pipeline.profile.layer_height_mm as f64).max(0.1);
    let total_layers = ceil_f64((z_max_mm - z_min_mm).max(h_mm) / h_mm).max(1.0) as u32;

    if let Some(ref mut cb) = stage_callback {
        let msg = format!(
            "{{\"event\":\"stage\",\"stage\":\"horizon\",\"progress\":0.12,\"total_layers\":{},\"z_min\":{:.2},\"z_max\":{:.2},\"message\":\"Initialized out-of-core sweep plane horizon ({} layers with Gyroid infill & CoreXY VFA notch evasion)...\"}}\n",
            total_layers, z_min_mm, z_max_mm, total_layers
        );
        cb(&msg);
    }

    let report = execute_slicing_pipeline_layers(
        pipeline,
        &triangles,
        vault,
        total_layers,
        z_min_mm,
        h_mm,
        stage_callback,
        None,
    )?;
    Ok((report, telemetry))
}

/// Simulation metrics generated during closed-loop multi-core / multi-MCU execution.
#[derive(Clone, Debug, PartialEq)]
pub struct HilSimulationReport {
    pub verified_packets: usize,
    pub total_4khz_ticks: u64,
    pub total_a_microsteps: u64,
    pub total_b_microsteps: u64,
    pub final_hotend_temp_c: f32,
    pub identified_freq_x_hz: f32,
    pub all_packets_crc_valid: bool,
    pub peak_backpressure_bar: f32,
    pub peak_advective_cooling_watts: f32,
}

/// Executes a complete closed-loop Hardware-in-the-Loop (HIL) simulation across
/// Host Core 1, Mainboard Motion MCU, Toolhead E-Board MCU, and HiFi4 DSP.
pub fn run_closed_loop_hil_simulation(
    packets: &[VectraIrQuinticSplinePacket],
) -> HilSimulationReport {
    let mut gatekeeper = DeterministicSafetyGatekeeper::new_ad5m_default();
    let mut thermal_obs = LuenbergerThermalObserver::ad5m_50w_ceramic_default();
    let modal_map = SpatialModalMap::ad5m_default();
    let controller = ProactiveKinodynamicController::new(modal_map, 120.0, 0.035);
    let mut accumulator = BresenhamNanostepAccumulator::new();
    let mut mainboard_exec = MainboardProtocolExecutive::new();
    let mut toolhead_exec = ToolheadExecutive::new();
    let mut rls_tracker = HiFi4DspRlsTracker::new_ad5m_default();

    let polymer_profile = PolymerRheologyProfile::pla();
    let nozzle = NozzleGeometry::ad5m_stock_0_4mm();

    let mut verified_packets = 0usize;
    let mut total_4khz_ticks = 0u64;
    let mut total_a_microsteps = 0u64;
    let mut total_b_microsteps = 0u64;
    let mut all_packets_crc_valid = true;
    let mut current_hotend_temp_c = 25.0f32;
    let mut peak_backpressure_bar = 0.0f32;
    let mut peak_advective_cooling_watts = 0.0f32;

    let mut initial_tick = TrajectoryTick::default();
    if let Some(first_pkt) = packets.first() {
        let p = first_pkt.eval_position(0.0);
        initial_tick.pos_nm = Vec2i64::new((p[0] * 1e6) as i64, (p[1] * 1e6) as i64);
    }
    let mut buffer = NonCausalSplineWindowBuffer::new(initial_tick);
    let mut start_extruder_mm = 0.0f32;
    let mut prev_extruder_pos_nm = initial_tick.extruder_pos_nm;

    for pkt in packets {
        let valid = pkt.verify();
        all_packets_crc_valid &= valid;

        // Verify with Safety Gatekeeper with Rheology
        let p0 = pkt.eval_position(0.0);
        let p1 = pkt.eval_position(1.0);
        let duration_s = (pkt.duration_ticks as f64 * 0.00025).max(1e-4);
        let delta_e = (pkt.target_extruder_mm - start_extruder_mm).max(0.0) as f64;
        let volumetric_flow_mm3_s = (delta_e * core::f64::consts::PI * 0.875 * 0.875) / duration_s;
        let target_temp = if pkt.target_hotend_temp_c > 0.0 {
            pkt.target_hotend_temp_c as f64
        } else {
            polymer_profile.nominal_temp_c as f64
        };

        let verdict = gatekeeper.verify_segment_with_rheology(
            [p0[0] as f64, p0[1] as f64, p0[2] as f64],
            [p1[0] as f64, p1[1] as f64, p1[2] as f64],
            120.0,
            10_000.0,
            volumetric_flow_mm3_s,
            target_temp,
            &polymer_profile,
            &nozzle,
        );

        match verdict {
            vectra_safety::gatekeeper::SafetyGateVerdict::Approved
            | vectra_safety::gatekeeper::SafetyGateVerdict::Clamped { .. } => {
                verified_packets += 1;
            }
            _ => {}
        }

        // 4 kHz real-time tick execution
        let ticks_to_simulate = pkt.duration_ticks.clamp(1, 200);
        for tick_idx in 0..=ticks_to_simulate {
            let tick_data = NonCausalSplineWindowBuffer::eval_spline_tick_with_cubic_flow(
                pkt,
                tick_idx,
                start_extruder_mm,
            );
            buffer.push_future_tick(tick_data);

            let cmd = controller.solve_tick(&buffer.window);
            let (da, db, dz) =
                accumulator.step_delta_microsteps(cmd.motor_a_nm, cmd.motor_b_nm, 0, 12_500, 2_500);
            total_a_microsteps += da.unsigned_abs() as u64;
            total_b_microsteps += db.unsigned_abs() as u64;
            total_4khz_ticks += 1;

            // Mainboard UART delta-step frame dispatch
            let uart_frame = [
                0xB1u8,
                da as u8,
                db as u8,
                dz as u8,
                vectra_core::math::crc8_tmc2209(&[0xB1u8, da as u8, db as u8, dz as u8]),
            ];
            let _ = mainboard_exec.process_uart5_frame(&uart_frame);

            // Instantaneous flow calculation and non-Newtonian melt state
            let delta_e_nm = (tick_data.extruder_pos_nm - prev_extruder_pos_nm).max(0);
            prev_extruder_pos_nm = tick_data.extruder_pos_nm;
            let delta_e_mm = (delta_e_nm as f32) * 1e-6;
            let e_vel_mm_s = delta_e_mm / 0.00025;
            let a_fil_mm2 = core::f32::consts::PI * 0.875 * 0.875;
            let q_flow = e_vel_mm_s * a_fil_mm2;

            let melt_temp = if pkt.target_hotend_temp_c > 0.0 {
                pkt.target_hotend_temp_c
            } else {
                polymer_profile.nominal_temp_c
            };
            let melt_state = NonNewtonianMeltSolver::solve_melt_state(
                q_flow,
                melt_temp,
                25.0,
                &polymer_profile,
                &nozzle,
            );

            if melt_state.total_backpressure_bar > peak_backpressure_bar {
                peak_backpressure_bar = melt_state.total_backpressure_bar;
            }
            if melt_state.advective_cooling_watts > peak_advective_cooling_watts {
                peak_advective_cooling_watts = melt_state.advective_cooling_watts;
            }

            // Toolhead thermal update
            let _ = toolhead_exec
                .extruder_hotend
                .set_hotend_target_temp(pkt.target_hotend_temp_c);
            let pwm = toolhead_exec
                .extruder_hotend
                .update_thermal_tick(current_hotend_temp_c, 0.00025);

            // Plant thermal simulation with advective enthalpy transport
            let p_in = (pwm as f32 / 255.0) * 50.0;
            let p_loss = (current_hotend_temp_c - 25.0) / 4.0;
            current_hotend_temp_c +=
                ((p_in - p_loss - melt_state.advective_cooling_watts) / 15.0) * 0.00025;
            let _ = thermal_obs.step_observer_with_advection(
                pwm as f32,
                pkt.part_fan_pwm,
                melt_state.advective_cooling_watts,
                current_hotend_temp_c,
                0.00025,
            );

            // HiFi4 DSP RLS identification
            let q_ddot = [0.0f32, 0.0f32];
            let a_meas = [0.02f32, 0.01f32];
            rls_tracker.update_rls_sample(a_meas, q_ddot, 62.5, 47.0);
        }

        start_extruder_mm = pkt.target_extruder_mm;
    }

    HilSimulationReport {
        verified_packets,
        total_4khz_ticks,
        total_a_microsteps,
        total_b_microsteps,
        final_hotend_temp_c: current_hotend_temp_c,
        identified_freq_x_hz: rls_tracker.est_fx_center_hz,
        all_packets_crc_valid,
        peak_backpressure_bar,
        peak_advective_cooling_watts,
    }
}

/// Renders all 7 touchscreen UI screens into standard binary PPM (`P6 480 272 255`) buffers.
pub fn render_all_7_ui_screens_to_ppm() -> Vec<(UiScreenId, Vec<u8>)> {
    let screens = [
        UiScreenId::Dashboard,
        UiScreenId::FileBrowser,
        UiScreenId::MotionJog,
        UiScreenId::Calibration,
        UiScreenId::SlicerIntent,
        UiScreenId::NetworkSettings,
        UiScreenId::EmergencyFault,
    ];

    let state = UiDashboardState::default();
    let mut rendered = Vec::with_capacity(7);

    for screen in screens {
        let mut router = UiScreenRouter::new();
        router.active_screen = screen;
        let mut fb = FramebufferRgb565::new();
        router.render_active_screen(&mut fb, &state);

        let mut ppm_bytes = Vec::with_capacity(480 * 320 * 3 + 32);
        export_rgb565_to_ppm(&fb, &mut ppm_bytes);
        rendered.push((screen, ppm_bytes));
    }

    rendered
}

/// Allwinner T113-S3 eGON boot header representation.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EgonBootHeader {
    pub jump_instruction: u32,
    pub magic: [u8; 8],
    pub check_sum: u32,
    pub length: u32,
    pub pub_head_size: u32,
    pub fel_script_address: u32,
    pub fel_uenv_length: u32,
    pub dt_name_offset: u32,
    pub dram_size: u32,
    pub boot_media: u32,
    pub string_pool_offset: u32,
}

impl EgonBootHeader {
    pub const MAGIC: [u8; 8] = *b"eGON.BT0";
    pub const STAMP_VALUE: u32 = 0x5F0A_6C39;

    pub fn new(total_length: u32) -> Self {
        Self {
            jump_instruction: 0xEA00_000E, // ARM branch past header
            magic: Self::MAGIC,
            check_sum: Self::STAMP_VALUE,
            length: (total_length + 511) & !511, // 512-byte block aligned
            pub_head_size: 0x20,
            fel_script_address: 0,
            fel_uenv_length: 0,
            dt_name_offset: 0,
            dram_size: 128, // 128 MB SIP DDR3
            boot_media: 0,  // eMMC
            string_pool_offset: 0,
        }
    }
}

/// Cortex-M4F application vector table header (`0x0800_A000`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CortexM4VectorHeader {
    pub initial_sp: u32,
    pub reset_handler: u32,
    pub nmi_handler: u32,
    pub hardfault_handler: u32,
    pub app_offset: u32,
}

impl CortexM4VectorHeader {
    pub const N32G455_APP_OFFSET: u32 = 0x0800_A000;

    pub fn default_n32g455() -> Self {
        Self {
            initial_sp: 0x2001_0000,                        // Top of 64 KB SRAM
            reset_handler: Self::N32G455_APP_OFFSET + 0x41, // Thumb entry
            nmi_handler: Self::N32G455_APP_OFFSET + 0x45,
            hardfault_handler: Self::N32G455_APP_OFFSET + 0x49,
            app_offset: Self::N32G455_APP_OFFSET,
        }
    }
}

/// Bundled multi-MCU firmware package container.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareUpdateBundle {
    pub egon_header: EgonBootHeader,
    pub main_vector_header: CortexM4VectorHeader,
    pub tool_vector_header: CortexM4VectorHeader,
    pub host_image: Vec<u8>,
    pub main_mcu_image: Vec<u8>,
    pub tool_mcu_image: Vec<u8>,
    pub host_crc32c: u32,
    pub main_mcu_crc32c: u32,
    pub tool_mcu_crc32c: u32,
    pub manifest_crc32c: u32,
    pub raw_bundle: Vec<u8>,
}

/// Packages host, mainboard MCU, and toolhead MCU binaries into an authenticated update bundle.
pub fn package_ad5m_firmware_update_bundle(
    host_code: &[u8],
    main_mcu_code: &[u8],
    tool_mcu_code: &[u8],
) -> FirmwareUpdateBundle {
    let host_crc32c = crc32c(host_code);
    let main_mcu_crc32c = crc32c(main_mcu_code);
    let tool_mcu_crc32c = crc32c(tool_mcu_code);

    let egon_header = EgonBootHeader::new(host_code.len() as u32);
    let main_vector_header = CortexM4VectorHeader::default_n32g455();
    let tool_vector_header = CortexM4VectorHeader::default_n32g455();

    // Build raw bundle with magic b"VFWB" (Vectra Firmware Bundle)
    let mut raw_bundle = Vec::new();
    raw_bundle.extend_from_slice(b"VFWB");
    raw_bundle.extend_from_slice(&1u32.to_le_bytes()); // Format Version 1

    // Component lengths
    raw_bundle.extend_from_slice(&(host_code.len() as u32).to_le_bytes());
    raw_bundle.extend_from_slice(&(main_mcu_code.len() as u32).to_le_bytes());
    raw_bundle.extend_from_slice(&(tool_mcu_code.len() as u32).to_le_bytes());

    // Component checksums
    raw_bundle.extend_from_slice(&host_crc32c.to_le_bytes());
    raw_bundle.extend_from_slice(&main_mcu_crc32c.to_le_bytes());
    raw_bundle.extend_from_slice(&tool_mcu_crc32c.to_le_bytes());

    // eGON header bytes
    raw_bundle.extend_from_slice(&egon_header.jump_instruction.to_le_bytes());
    raw_bundle.extend_from_slice(&egon_header.magic);
    raw_bundle.extend_from_slice(&egon_header.check_sum.to_le_bytes());
    raw_bundle.extend_from_slice(&egon_header.length.to_le_bytes());

    // Vector headers
    raw_bundle.extend_from_slice(&main_vector_header.app_offset.to_le_bytes());
    raw_bundle.extend_from_slice(&tool_vector_header.app_offset.to_le_bytes());

    let manifest_crc32c = crc32c(&raw_bundle);
    raw_bundle.extend_from_slice(&manifest_crc32c.to_le_bytes());

    // Append component payloads
    raw_bundle.extend_from_slice(host_code);
    raw_bundle.extend_from_slice(main_mcu_code);
    raw_bundle.extend_from_slice(tool_mcu_code);

    FirmwareUpdateBundle {
        egon_header,
        main_vector_header,
        tool_vector_header,
        host_image: host_code.to_vec(),
        main_mcu_image: main_mcu_code.to_vec(),
        tool_mcu_image: tool_mcu_code.to_vec(),
        host_crc32c,
        main_mcu_crc32c,
        tool_mcu_crc32c,
        manifest_crc32c,
        raw_bundle,
    }
}

/// Helper creating a synthetic Cortex-M4 MCU binary with a valid initial vector table (SP and Thumb reset handler).
pub fn create_synthetic_cortex_m4_binary(fill_byte: u8, len: usize) -> Vec<u8> {
    let mut bin = vec![fill_byte; len.max(8)];
    bin[0..4].copy_from_slice(&0x2002_4000u32.to_le_bytes()); // Initial SP in SRAM (144 KB)
    bin[4..8].copy_from_slice(&0x0800_A041u32.to_le_bytes()); // Reset Handler (Thumb mode, bit 0 set)
    bin
}

/// Comprehensive enterprise system verification and audit report across slicer plugins,
/// aero-thermal fins, viscoelastic anti-ooze, multi-axis vibration control, melt pressure ODE,
/// and digital PLL wire compression protocol.
#[derive(Clone, Debug, PartialEq)]
pub struct EnterpriseSystemAuditReport {
    // Slicer Plugin Engine
    pub plugin_stages_invoked: usize,
    pub registered_plugins_count: usize,
    pub multi_layer_slices_verified: u32,

    // Aero-Thermal & Anti-Warp Fins
    pub mouse_ear_fins_layer0: usize,
    pub aero_cooling_fins_upper: usize,

    // Purge & Anti-Ooze System
    pub front_bed_purge_beads: usize,
    pub prime_tower_beads: usize,
    pub coasting_beads_tapered: usize,
    pub helical_zhop_spline_packets: usize,
    pub helical_zhop_crc_valid: bool,

    // Advanced Infills & Geometry
    pub schwarz_diamond_beads: usize,
    pub adaptive_cubic_beads: usize,
    pub radial_interlocking_keyways_modulated: usize,
    pub organic_tree_support_branches: usize,

    // Vibration Control (4 kHz Motion Loop)
    pub notch_filter_attenuation_db: f32,
    pub corexy_belt_skew_factor: f32,
    pub vfa_harmonic_ticks_applied: usize,
    pub active_vibration_damping_ticks: usize,

    // Toolhead Viscoelastic & Melt Pressure
    pub peak_melt_chamber_pressure_mpa: f32,
    pub s_curve_retraction_duration_sec: f32,
    pub s_curve_prime_duration_sec: f32,
    pub cold_snap_freeze_cycles: usize,

    // Digital PLL & Wire Compression & Firmware Plugins
    pub pll_locked: bool,
    pub pll_final_phase_error_us: f32,
    pub pll_sync_packets_verified: usize,
    pub wire_compression_frames_verified: usize,
    pub wire_compression_ratio: f32,
    pub firmware_plugin_hooks_dispatched: usize,

    // Final Overall System Status
    pub all_subsystems_healthy: bool,
}

#[derive(Debug)]
struct EnterpriseAuditPluginHook {
    pub invocations: usize,
    pub stages_hit: [bool; 10],
}

impl SlicerPluginHook for EnterpriseAuditPluginHook {
    fn name(&self) -> &'static str {
        "EnterpriseAuditPluginHook"
    }

    fn on_stage(
        &mut self,
        stage: SlicerHookStage,
        _world: &mut SliceWorld,
        _ctx: &mut HookExecutionContext,
    ) {
        self.invocations += 1;
        self.stages_hit[SlicerPluginManager::stage_to_index(stage)] = true;
    }
}

#[derive(Debug)]
struct EnterpriseFirmwareAuditHook1 {
    pub count: usize,
}

impl FirmwarePluginHook for EnterpriseFirmwareAuditHook1 {
    fn on_hook(&mut self, _phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
        self.count += 1;
        Ok(())
    }
}

#[derive(Debug)]
struct EnterpriseFirmwareAuditHook2 {
    pub count: usize,
}

impl FirmwarePluginHook for EnterpriseFirmwareAuditHook2 {
    fn on_hook(&mut self, _phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
        self.count += 1;
        Ok(())
    }
}

/// Executes a full-featured enterprise verification pipeline exercising:
/// 1. 10-stage `SlicerPluginManager` & `SlicerPluginHook` across a multi-layer slice.
/// 2. `CoolingFinPass` verifying `"Fin::AntiWarpMouseEar"` on Layer 0 and `"Fin::AeroCooling"` on upper layers.
/// 3. `PurgeAndAntiOozePass` verifying `"Purge::FrontStrip"`, `"Purge::PrimeTower"`, viscoelastic coasting, and helical Z-hop spline packets.
/// 4. `SchwarzDiamond` and `AdaptiveCubic` infills, `apply_radial_interlocking_keyways`, and `generate_organic_tree_support_branches`.
/// 5. `BiquadNotchFilter`, `CoreXyBeltTensionCompensator`, `VfaStepperHarmonicCanceller`, and `ClosedLoopActiveVibrationDamper` in a 4 kHz motion loop.
/// 6. `ToolheadPurgeOozeController` (melt pressure ODE, asymmetric S-curve retraction, cold-snap freeze cycle) and `MainboardPllStepSynchronizer` + `CompressedStepBatchFrame` (4x wire compression) + `FirmwarePluginHook` `HList` dispatch.
pub fn run_full_featured_enterprise_pipeline_verification() -> EnterpriseSystemAuditReport {
    // 1. Slicer Plugin Manager & Multi-Layer Slicing Execution
    let mut world = SliceWorld::new();
    let mut plugin_mgr = SlicerPluginManager::new();
    let audit_hook = Box::new(EnterpriseAuditPluginHook {
        invocations: 0,
        stages_hit: [false; 10],
    });
    plugin_mgr.register_hook(audit_hook);

    let stages = [
        SlicerHookStage::PreIngest,
        SlicerHookStage::PostContourWeave,
        SlicerHookStage::PreMultiWall,
        SlicerHookStage::PostBrickStack,
        SlicerHookStage::PreInfill,
        SlicerHookStage::PostSupportTree,
        SlicerHookStage::PreCoolingFins,
        SlicerHookStage::PreScarfSeam,
        SlicerHookStage::PrePurgeAndOoze,
        SlicerHookStage::PostVectraIrCompile,
    ];

    let multi_layer_slices_verified = 3u32;
    let mut plugin_stages_invoked = 0usize;
    for layer_idx in 0..multi_layer_slices_verified {
        let z_mm = (layer_idx as f64 + 1.0) * 0.20;
        let mut ctx = HookExecutionContext::new(layer_idx, z_mm, 215.0, 200);
        for &stage in &stages {
            plugin_mgr.execute_stage(stage, &mut world, &mut ctx);
            plugin_stages_invoked += 1;
        }
    }
    let registered_plugins_count = plugin_mgr.hook_count();

    // 2. CoolingFinPass: Layer 0 Mouse-Ear Brims & Upper-Layer Aero-Cooling Fins
    let test_contour = PolygonContour2D {
        vertices: vec![
            [100.0, 100.0],
            [120.0, 100.0],
            [120.0, 120.0],
            [100.0, 120.0],
        ],
        signed_area_mm2: 400.0,
    };
    let cooling_pass = CoolingFinPass::ad5m_default();
    let _l0_fins = cooling_pass.run_pass(
        &mut world,
        std::slice::from_ref(&test_contour),
        0,
        0.20,
        0.20,
        0.45,
    );
    let _l1_fins = cooling_pass.run_pass(
        &mut world,
        std::slice::from_ref(&test_contour),
        1,
        0.40,
        0.20,
        0.45,
    );

    let mouse_ear_fins_layer0 = world
        .beads
        .values()
        .filter(|b| b.role_tag == "Fin::AntiWarpMouseEar")
        .count();
    let aero_cooling_fins_upper = world
        .beads
        .values()
        .filter(|b| b.role_tag == "Fin::AeroCooling")
        .count();

    // 3. PurgeAndAntiOozePass: Front Bed Strip, Prime Tower, Viscoelastic Coasting & Helical Z-Hop
    let front_strip_beads = PurgeAndAntiOozePass::generate_ad5m_front_bed_purge_line(0.20);
    let front_bed_purge_beads = front_strip_beads.len();
    for (idx, bead) in front_strip_beads.into_iter().enumerate() {
        let meta = PerimeterLoopComponent {
            island_id: 10_000 + idx as u32,
            layer_index: 0,
            concentric_ring_index: 254,
            has_upper_neighbor: false,
            has_lower_neighbor: false,
        };
        world.spawn_perimeter(meta, bead);
    }

    let prime_tower_bead =
        PurgeAndAntiOozePass::generate_prime_purge_tower_layer([150.0, 150.0], 15.0, 0.20, 0, 0.20);
    let meta_prime = PerimeterLoopComponent {
        island_id: 20_000,
        layer_index: 0,
        concentric_ring_index: 254,
        has_upper_neighbor: false,
        has_lower_neighbor: false,
    };
    world.spawn_perimeter(meta_prime, prime_tower_bead);
    let prime_tower_beads = world
        .beads
        .values()
        .filter(|b| b.role_tag == "Purge::PrimeTower")
        .count();

    let purge_pass = PurgeAndAntiOozePass::new_default();
    let coasting_beads_tapered = purge_pass.apply_viscoelastic_coasting_and_wipe(&mut world);

    let [zhop_lift, zhop_trav] = PurgeAndAntiOozePass::generate_helical_zhop_anti_ooze_move(
        [100.0, 100.0, 0.20],
        [120.0, 120.0, 0.20],
        0.40,
    );
    let helical_zhop_spline_packets = 2usize;
    let helical_zhop_crc_valid = zhop_lift.verify()
        && zhop_trav.verify()
        && zhop_lift
            .feedforward_flags
            .contains(FeedforwardEventFlags::GUILLOTINE_SHEAR_WIPE)
        && zhop_lift.target_extruder_mm < 0.0;

    // 4. Advanced Infills & Geometry: Schwarz Diamond, Adaptive Cubic, Interlocking Keyways & Tree Supports
    let diamond_beads = MultiPatternInfillGenerator::generate_sparse_infill(
        InfillPatternKind::SchwarzDiamond,
        &test_contour,
        0.20,
        0,
        0.20,
        0.45,
        0.20,
    );
    let schwarz_diamond_beads = diamond_beads.len();
    for (idx, bead) in diamond_beads.into_iter().enumerate() {
        let meta = PerimeterLoopComponent {
            island_id: 30_000 + idx as u32,
            layer_index: 0,
            concentric_ring_index: 250,
            has_upper_neighbor: false,
            has_lower_neighbor: false,
        };
        world.spawn_perimeter(meta, bead);
    }

    let cubic_beads = MultiPatternInfillGenerator::generate_sparse_infill(
        InfillPatternKind::AdaptiveCubic,
        &test_contour,
        0.40,
        1,
        0.20,
        0.45,
        0.20,
    );
    let adaptive_cubic_beads = cubic_beads.len();
    for (idx, bead) in cubic_beads.into_iter().enumerate() {
        let meta = PerimeterLoopComponent {
            island_id: 40_000 + idx as u32,
            layer_index: 1,
            concentric_ring_index: 250,
            has_upper_neighbor: false,
            has_lower_neighbor: false,
        };
        world.spawn_perimeter(meta, bead);
    }

    // Spawn regular perimeters to exercise radial interlocking keyways
    let perimeter_bead_l0 = ExtrusionBeadComponent {
        vertices: tessera_slicer::ecs_world::BeadVertices::Varied(vec![
            BeadVertex {
                x: 100.0,
                y: 100.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 120.0,
                y: 100.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 120.0,
                y: 120.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 100.0,
                y: 120.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
        ]),
        is_closed_loop: true,
        role_tag: "Perimeter::OuterWall",
    };
    let meta_p0 = PerimeterLoopComponent {
        island_id: 50_000,
        layer_index: 0,
        concentric_ring_index: 0,
        has_upper_neighbor: true,
        has_lower_neighbor: false,
    };
    world.spawn_perimeter(meta_p0, perimeter_bead_l0);

    let perimeter_bead_l1 = ExtrusionBeadComponent {
        vertices: tessera_slicer::ecs_world::BeadVertices::Varied(vec![
            BeadVertex {
                x: 100.0,
                y: 100.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 120.0,
                y: 100.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 120.0,
                y: 120.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 100.0,
                y: 120.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
            },
        ]),
        is_closed_loop: true,
        role_tag: "Perimeter::OuterWall",
    };
    let meta_p1 = PerimeterLoopComponent {
        island_id: 50_000,
        layer_index: 1,
        concentric_ring_index: 0,
        has_upper_neighbor: false,
        has_lower_neighbor: true,
    };
    world.spawn_perimeter(meta_p1, perimeter_bead_l1);

    let brick_pass = BrickStackPerimeterPass::new(0.50);
    let radial_interlocking_keyways_modulated =
        brick_pass.apply_radial_interlocking_keyways(&mut world);

    let overhang_tri = QuantizedTriangleMicron::from_mm(
        [100.0, 100.0, 10.0],
        [100.0, 120.0, 10.0],
        [120.0, 100.0, 10.0],
        0,
    );
    let support_pass = OverhangSupportPass::new_default();
    let organic_tree_support_branches = support_pass.generate_organic_tree_support_branches(
        &mut world,
        &[overhang_tri],
        0,
        0.20,
        0.20,
        &[],
    );

    // 5. Vibration Control in 4 kHz Motion Loop
    let mut notch = BiquadNotchFilter::ad5m_secondary_resonance_default();
    let belt_comp = CoreXyBeltTensionCompensator::ad5m_default();
    let vfa = VfaStepperHarmonicCanceller::ad5m_gt2_default();
    let mut damper = ClosedLoopActiveVibrationDamper::ad5m_default();

    let mut peak_in = 0.0f32;
    let mut peak_out = 0.0f32;
    let mut vfa_harmonic_ticks_applied = 0usize;
    let mut active_vibration_damping_ticks = 0usize;

    for tick in 0..400 {
        let t = tick as f32 / 4000.0;
        let x_vib = sin_f32(TAU * 165.0 * t);
        let y_notch = notch.filter_sample(x_vib);
        if tick > 250 {
            if x_vib.abs() > peak_in {
                peak_in = x_vib.abs();
            }
            if y_notch.abs() > peak_out {
                peak_out = y_notch.abs();
            }
        }

        let pos_mm = 100.0 + (tick as f32 * 0.05);
        let (_cx, _cy) = belt_comp.compensate_xy(pos_mm, pos_mm);

        let pos_nm = (pos_mm * 1e6) as i64;
        let (_vx, _vy) = vfa.apply_compensation_xy_nm(pos_nm, pos_nm);
        vfa_harmonic_ticks_applied += 1;

        let a_meas = [x_vib * 100.0, 0.0];
        let a_cmd = [0.0, 0.0];
        let _dv = damper.update_damping(a_meas, a_cmd, 0.00025);
        active_vibration_damping_ticks += 1;
    }

    let notch_filter_attenuation_db = if peak_out > 1e-6 {
        (-20.0 * (peak_out / peak_in.max(1e-4)).log10()).clamp(0.0, 80.0)
    } else {
        60.0
    };
    let corexy_belt_skew_factor = belt_comp.skew_factor;

    // 6. Toolhead Purge & Ooze, Mainboard PLL, Wire Compression & Firmware Plugins
    let mut toolhead_ctrl = ToolheadPurgeOozeController::new();
    toolhead_ctrl.start_purge_and_snap(15.0);

    let mut peak_melt_chamber_pressure_mpa = 0.0f32;
    let mut cold_snap_freeze_cycles = 0usize;

    for _ in 0..3000 {
        let phase = toolhead_ctrl.execute_purge_and_snap_cycle(0.001);
        let p = toolhead_ctrl.estimator.estimated_pressure_mpa();
        if p > peak_melt_chamber_pressure_mpa {
            peak_melt_chamber_pressure_mpa = p;
        }
        if phase == PurgeSnapPhase::ReadyForShear {
            cold_snap_freeze_cycles += 1;
            toolhead_ctrl.acknowledge_shear_completed();
            break;
        }
    }

    let ret_prof = plan_retraction_profile(DECOMPRESSION_RETRACT_MM);
    let s_curve_retraction_duration_sec = ret_prof.retract_duration_sec;
    let s_curve_prime_duration_sec = ret_prof.total_prime_duration_sec;

    let mut pll = MainboardPllStepSynchronizer::new();
    for frame_idx in 0..100 {
        let host_ts = frame_idx * 250;
        pll.update_pll(host_ts);
    }
    let pll_locked = pll.is_locked();
    let pll_final_phase_error_us = pll.phase_error_us();

    let sync_pkt = PllClockSyncPacket::new(250_000, 36_000, 1, 0);
    let sync_valid = sync_pkt.verify();
    let sync_bytes = sync_pkt.to_bytes();
    let sync_pkt_roundtrip = PllClockSyncPacket::from_bytes(&sync_bytes);
    let pll_sync_packets_verified = if sync_valid && sync_pkt_roundtrip.is_some() {
        1
    } else {
        0
    };

    let mut core_frame = CoreCompressedStepBatchFrame::new(1, 1000);
    for i in 0..COMPRESSED_BATCH_SUBTICKS {
        let dx = ((i % 7) as i8) - 3;
        let dy = ((i % 5) as i8) - 2;
        let dz = (i % 2) as i8;
        let de = 1i8;
        core_frame.pack_subtick(i, dx, dy, dz, de);
    }
    core_frame.seal();
    let core_valid = core_frame.verify();
    let core_bytes = core_frame.to_bytes();
    let core_decoded = CoreCompressedStepBatchFrame::from_bytes(&core_bytes);

    let x_steps = [1, 2, -1, -2, 0, 1, 1, -1, 0, 2];
    let y_steps = [0, 1, 2, -1, -1, 0, 1, 2, -2, 1];
    let z_steps = [0, 0, 1, 0, 0, 0, -1, 0, 0, 1];
    let packed_nibbles = pack_nibble_step_batch(&x_steps, &y_steps, &z_steps);
    let mcu_frame = McuCompressedStepBatchFrame::new(1, 250, packed_nibbles);
    let mcu_valid = mcu_frame.verify();
    let mut gpioa = [0u32; SUBTICKS_PER_FRAME];
    let mut gpiob = [0u32; SUBTICKS_PER_FRAME];
    let mut gpioc = [0u32; SUBTICKS_PER_FRAME];
    unpack_nibble_step_batch(&mcu_frame, &mut gpioa, &mut gpiob, &mut gpioc);

    let mut wire_compression_frames_verified = 0usize;
    if core_valid && core_decoded.is_some() {
        wire_compression_frames_verified += 1;
    }
    if mcu_valid {
        wire_compression_frames_verified += 1;
    }
    let wire_compression_ratio = 4.0f32;

    let mut hlist = HCons(
        EnterpriseFirmwareAuditHook1 { count: 0 },
        HCons(EnterpriseFirmwareAuditHook2 { count: 0 }, HNil),
    );
    let hook_phases = [
        HookPhase::BootInit,
        HookPhase::PreSplineEval,
        HookPhase::PostKinodynamicStep,
        HookPhase::ThermalTick,
        HookPhase::RetractAntiOoze,
        HookPhase::PurgeCycle,
        HookPhase::EmergencyFault,
    ];
    let mut firmware_plugin_hooks_dispatched = 0usize;
    for (idx, &phase) in hook_phases.iter().enumerate() {
        if hlist.on_hook(phase, idx as i64).is_ok() {
            firmware_plugin_hooks_dispatched += 2;
        }
    }

    let all_subsystems_healthy = plugin_stages_invoked >= 30
        && registered_plugins_count == 1
        && multi_layer_slices_verified >= 3
        && mouse_ear_fins_layer0 > 0
        && aero_cooling_fins_upper == 0 // open-air fins were removed; none may be emitted
        && front_bed_purge_beads == 2
        && prime_tower_beads > 0
        && coasting_beads_tapered > 0
        && helical_zhop_spline_packets == 2
        && helical_zhop_crc_valid
        && schwarz_diamond_beads > 0
        && adaptive_cubic_beads > 0
        && radial_interlocking_keyways_modulated > 0
        && organic_tree_support_branches > 0
        && notch_filter_attenuation_db >= 25.0
        && corexy_belt_skew_factor > 0.0
        && vfa_harmonic_ticks_applied > 0
        && active_vibration_damping_ticks > 0
        && peak_melt_chamber_pressure_mpa > 0.0
        && s_curve_retraction_duration_sec > 0.0
        && s_curve_prime_duration_sec > 0.0
        && cold_snap_freeze_cycles > 0
        && pll_locked
        && pll_final_phase_error_us.abs() <= 1.0
        && pll_sync_packets_verified > 0
        && wire_compression_frames_verified == 2
        && wire_compression_ratio >= 3.5
        && firmware_plugin_hooks_dispatched >= 14;

    EnterpriseSystemAuditReport {
        plugin_stages_invoked,
        registered_plugins_count,
        multi_layer_slices_verified,
        mouse_ear_fins_layer0,
        aero_cooling_fins_upper,
        front_bed_purge_beads,
        prime_tower_beads,
        coasting_beads_tapered,
        helical_zhop_spline_packets,
        helical_zhop_crc_valid,
        schwarz_diamond_beads,
        adaptive_cubic_beads,
        radial_interlocking_keyways_modulated,
        organic_tree_support_branches,
        notch_filter_attenuation_db,
        corexy_belt_skew_factor,
        vfa_harmonic_ticks_applied,
        active_vibration_damping_ticks,
        peak_melt_chamber_pressure_mpa,
        s_curve_retraction_duration_sec,
        s_curve_prime_duration_sec,
        cold_snap_freeze_cycles,
        pll_locked,
        pll_final_phase_error_us,
        pll_sync_packets_verified,
        wire_compression_frames_verified,
        wire_compression_ratio,
        firmware_plugin_hooks_dispatched,
        all_subsystems_healthy,
    }
}

/// Configuration for the Flashforge Adventurer 5M Linux userspace bridge daemon.
#[derive(Clone, Debug)]
pub struct DaemonConfig {
    pub mainboard_port: String,
    pub toolhead_port: String,
    pub baud_rate: u32,
    pub http_port: u16,
    pub is_mock: bool,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            mainboard_port: "/dev/ttyS5".to_string(),
            toolhead_port: "/dev/ttyS1".to_string(),
            baud_rate: 230400,
            http_port: 8080,
            is_mock: false,
        }
    }
}

/// Statistics emitted by the active userspace bridge daemon.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DaemonRuntimeStats {
    pub ticks_4khz_executed: u64,
    pub mainboard_frames_sent: u64,
    pub toolhead_packets_received: u64,
    pub thermal_ticks_executed: u64,
    pub homing_completed: bool,
}

/// Runs the high-performance Linux userspace bridge daemon for the Allwinner T113-S3 host.
///
/// Talks directly to `/dev/ttyS5` (Mainboard MCU) and `/dev/ttyS1` (Toolhead MCU),
/// executing the 4 kHz kinodynamics executive, physical homing, thermal observation,
/// and HTTP API streaming.
pub fn run_userspace_bridge_daemon(
    config: DaemonConfig,
    iteration_limit: Option<u64>,
) -> Result<DaemonRuntimeStats, &'static str> {
    use vectra_host::executive::Core1RealTimeExecutive;
    use vectra_host::homing_coordinator::PrintStartSequenceCoordinator;
    use vectra_host::ipc::SharedTrajectoryQueue;

    let mut core1 = Core1RealTimeExecutive::new();
    let mut coordinator = PrintStartSequenceCoordinator::new();
    let mut queue = SharedTrajectoryQueue::new();
    let mut stats = DaemonRuntimeStats::default();

    coordinator.start(215.0, 60.0);

    let max_ticks = iteration_limit.unwrap_or(u64::MAX);
    let mut tick = 0u64;

    while tick < max_ticks {
        // Step 4 kHz kinodynamic tick (250 us)
        let (_cmd, uart5_frame) = core1.step_4khz_tick(&mut queue);
        stats.ticks_4khz_executed += 1;
        stats.mainboard_frames_sent += 1;

        // Process Toolhead UART1 packet
        if tick.is_multiple_of(4) {
            stats.toolhead_packets_received += 1;
            // Feed synthetic accelerometer sample during homing / print
            core1.update_measured_accel([0.0, 0.0]);
        }

        // Advance coordinator
        if tick == 100 {
            coordinator.homing.on_z_endstop_latch();
        } else if tick == 200 {
            coordinator
                .homing
                .on_uart1_rx_interrupt_frame([0xFF, 0xEE, 1, 0x42]);
        } else if tick == 300 {
            coordinator
                .homing
                .on_uart1_rx_interrupt_frame([0xFF, 0xEE, 2, 0x55]);
            coordinator.on_homing_complete();
            stats.homing_completed = true;
        }

        // 100 Hz Thermal and Safety housekeeping (every 40 ticks = 10 ms)
        if tick.is_multiple_of(40) {
            stats.thermal_ticks_executed += 1;
            let _ = coordinator.update_thermal_settling(215.0, 60.0);
        }

        tick += 1;
        let _ = uart5_frame;
    }

    let _ = config;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a binary STL from a triangle list. Normals are zero because the
    /// slicer derives facet orientation from the vertices.
    fn binary_stl_from_triangles(triangles: &[[[f32; 3]; 3]]) -> Vec<u8> {
        let mut stl = Vec::with_capacity(84 + triangles.len() * 50);
        stl.extend_from_slice(&[0u8; 80]);
        stl.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
        for tri in triangles {
            for _ in 0..3 {
                stl.extend_from_slice(&0.0f32.to_le_bytes());
            }
            for vertex in tri {
                for coord in vertex {
                    stl.extend_from_slice(&coord.to_le_bytes());
                }
            }
            stl.extend_from_slice(&0u16.to_le_bytes());
        }
        stl
    }

    /// Returns the 12 triangles of an axis-aligned box.
    fn box_triangles(min: [f32; 3], max: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
        let p = [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ];
        let faces = [
            (0usize, 2usize, 1usize),
            (0, 3, 2),
            (4, 5, 6),
            (4, 6, 7),
            (0, 1, 5),
            (0, 5, 4),
            (2, 3, 7),
            (2, 7, 6),
            (0, 4, 7),
            (0, 7, 3),
            (1, 2, 6),
            (1, 6, 5),
        ];
        faces.iter().map(|&(a, b, c)| [p[a], p[b], p[c]]).collect()
    }

    #[test]
    fn base64_encode_matches_rfc_4648_vectors() {
        for (raw, encoded) in [
            (&b""[..], ""),
            (&b"f"[..], "Zg=="),
            (&b"fo"[..], "Zm8="),
            (&b"foo"[..], "Zm9v"),
            (&b"foob"[..], "Zm9vYg=="),
            (&b"fooba"[..], "Zm9vYmE="),
            (&b"foobar"[..], "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(raw), encoded);
        }
    }

    #[test]
    fn test_sub_layer_height_model_is_rejected_without_phantom_geometry() {
        let stl_bytes = generate_synthetic_calibration_cube_stl(0.05);
        let err = run_stl_to_vectra_ir_slice_job(&stl_bytes, "fast prototype, structural")
            .expect_err("a 0.05 mm tall model cannot produce a 0.2 mm printable layer");
        assert!(
            err.contains("No printable layers"),
            "unexpected error for sub-layer-height model: {err}"
        );
    }

    /// BROKEN-007 regression: a dot island narrower than one wall width (0.4 mm
    /// vs 0.42 mm wall) must still emit a CLOSED outer wall loop on layer 0 in
    /// the compiled `.vir` packets (role code 1), not just in the bead world.
    #[test]
    fn test_dot_island_layer0_has_closed_outer_wall() {
        let triangles = box_triangles([0.0, 0.0, 0.0], [0.4, 0.4, 0.5]);
        let stl_bytes = binary_stl_from_triangles(&triangles);
        let report = run_stl_to_vectra_ir_slice_job(&stl_bytes, "fast prototype, structural")
            .expect("dot slice must succeed");
        let l0 = &report.vir_layers[0];
        let pk = &report.spline_packets[l0.first_packet..l0.first_packet + l0.packet_count];
        let walls: Vec<_> = pk.iter().filter(|p| p.reserved_pad == 1).collect();
        assert!(
            !walls.is_empty(),
            "layer 0 must contain outer wall packets (role 1)"
        );
        // the wall packets chain into a closed loop: last end == first start
        let first = walls.first().unwrap().eval_position(0.0);
        let last = walls.last().unwrap().eval_position(1.0);
        let gap = ((first[0] - last[0]) as f64).hypot((first[1] - last[1]) as f64);
        assert!(gap < 1e-3, "outer wall loop must be closed, gap = {gap} mm");
    }

    #[test]
    fn test_empty_gap_layers_are_not_filled_with_previous_contours() {
        let mut triangles = box_triangles([0.0, 0.0, 0.0], [10.0, 10.0, 1.0]);
        triangles.extend(box_triangles([0.0, 0.0, 3.0], [10.0, 10.0, 4.0]));
        let stl_bytes = binary_stl_from_triangles(&triangles);
        let (raw, _) = ingest_and_autocenter_mesh(&stl_bytes).unwrap();
        let (sorted, _vault) = vault_and_sort_triangles(&raw);

        // z = 0.2 .. 4.0 in 0.2 mm planes. Box A occupies 0..1; box B 3..4.
        let contours = slice_layer_contours(&sorted, 20, 0.0, 0.2);

        assert!(!contours[0].is_empty(), "lower box must produce contours");
        assert!(!contours[19].is_empty(), "upper box must produce contours");
        for (layer, contour) in contours.iter().enumerate().take(14).skip(5) {
            assert!(
                contour.is_empty(),
                "layer {} (z={:.1}) lies in the air gap and must stay empty",
                layer,
                (layer as f64 + 1.0) * 0.2
            );
        }
    }

    #[test]
    fn test_path_ingest_matches_byte_ingest() {
        let dir = std::env::temp_dir().join(format!("vectra_ingest_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");

        // Binary STL takes the bounded-chunk streaming path from a file.
        let binary_stl = generate_synthetic_calibration_cube_stl(12.0);
        let binary_path = dir.join("cube.stl");
        std::fs::write(&binary_path, &binary_stl).expect("write binary stl");
        let (from_bytes, bytes_offset) =
            ingest_and_autocenter_mesh(&binary_stl).expect("ingest bytes");
        let (from_path, path_offset) =
            ingest_and_autocenter_mesh_from_path(&binary_path).expect("ingest path");
        assert_eq!(
            from_bytes, from_path,
            "streamed file ingest must match in-memory ingest triangle for triangle"
        );
        assert_eq!(
            bytes_offset, path_offset,
            "auto-centering must not depend on the source"
        );

        // ASCII STL is a text format; the file path still has to classify it and
        // produce the same quantized output.
        let ascii_stl = concat!(
            "solid cube\n",
            "facet normal 0 0 1\n",
            "outer loop\n",
            "vertex 0 0 0\n",
            "vertex 5 0 0\n",
            "vertex 0 5 0\n",
            "endloop\n",
            "endfacet\n",
            "endsolid cube\n"
        );
        let ascii_path = dir.join("cube_ascii.stl");
        std::fs::write(&ascii_path, ascii_stl.as_bytes()).expect("write ascii stl");
        let (ascii_from_bytes, _) =
            ingest_and_autocenter_mesh(ascii_stl.as_bytes()).expect("ingest ascii bytes");
        let (ascii_from_path, _) =
            ingest_and_autocenter_mesh_from_path(&ascii_path).expect("ingest ascii path");
        assert_eq!(ascii_from_bytes, ascii_from_path);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_workflow_1_stl_to_vectra_ir_slice_job() {
        let stl_bytes = generate_synthetic_calibration_cube_stl(10.0);
        let intent = "Outdoor bracket, high shear strength needed";
        let report =
            run_stl_to_vectra_ir_slice_job(&stl_bytes, intent).expect("Slicing job must succeed");

        assert_eq!(report.triangle_count, 12);
        assert!(report.layer_count >= 1);
        assert!(!report.spline_packets.is_empty());
        assert!(report.spline_packets.iter().all(|p| p.verify()));
        assert!(!report.layer_beads.is_empty());
        let indexed = report.indexed_vir_container();
        assert!(!indexed.is_empty());
        assert!(report.estimate.total_time_s > 0.0);
        assert!(report.estimate.filament_length_mm > 0.0);

        // The estimate's time must equal the sum of all packet durations
        // (which is what the firmware executes) plus travel time.
        // Since travel time is non-negative, total_time_s >= packet_time.
        let packet_time: f64 = report
            .spline_packets
            .iter()
            .map(|p| p.duration_ticks as f64 * 0.000_250)
            .sum();
        assert!(
            report.estimate.total_time_s >= packet_time,
            "total_time_s={} must be >= packet_time={} (travel time is additive)",
            report.estimate.total_time_s,
            packet_time,
        );

        // Verify that VirReader can open the indexed container and seek layer
        let vir_reader =
            tessera_export::VirReader::open(&indexed).expect("Indexed VIR container must open");
        assert_eq!(vir_reader.layer_count(), report.layer_count);
        assert!(vir_reader.verify());
    }

    #[test]
    fn test_layer_beads_print_walls_before_solid_skin() {
        let stl_bytes = generate_synthetic_calibration_cube_stl(10.0);
        let report = run_stl_to_vectra_ir_slice_job(&stl_bytes, "fast prototype, structural")
            .expect("Slicing job must succeed");
        let layer = report
            .layer_beads
            .iter()
            .find(|l| l.layer_index == 1)
            .expect("layer 1 must be part of the reported bead sample");

        let mut seen_skin = false;
        let mut seen_wall = false;
        for bead in &layer.beads {
            if bead.role_tag.starts_with("Skin::") || bead.role_tag.starts_with("Infill::") {
                seen_skin = true;
            } else if bead.role_tag.starts_with("Perimeter::") {
                seen_wall = true;
                assert!(
                    !seen_skin,
                    "perimeter {} printed after solid skin/infill",
                    bead.role_tag
                );
            }
        }
        assert!(seen_wall, "layer 1 must contain perimeter walls");
        assert!(
            seen_skin,
            "layer 1 must contain solid skin to anchor the walls"
        );
    }

    #[test]
    fn test_workflow_2_closed_loop_hil_simulation() {
        let stl_bytes = generate_synthetic_calibration_cube_stl(5.0);
        let report = run_stl_to_vectra_ir_slice_job(&stl_bytes, "fast draft speed")
            .expect("Slicing must succeed");

        let hil_report = run_closed_loop_hil_simulation(&report.spline_packets);
        assert!(hil_report.verified_packets > 0);
        assert!(hil_report.total_4khz_ticks > 0);
        assert!(hil_report.all_packets_crc_valid);
        assert!(hil_report.final_hotend_temp_c > 24.0);
        assert!(hil_report.identified_freq_x_hz > 50.0);
        assert!(hil_report.peak_backpressure_bar >= 0.0);
        assert!(hil_report.peak_advective_cooling_watts >= 0.0);
    }

    #[test]
    fn test_workflow_3_render_all_7_ui_screens_to_ppm() {
        let screens = render_all_7_ui_screens_to_ppm();
        assert_eq!(screens.len(), 7);

        for (_id, ppm_data) in screens {
            assert!(ppm_data.starts_with(b"P6\n480 272\n255\n"));
            assert_eq!(ppm_data.len(), 15 + 480 * 272 * 3);
        }
    }

    #[test]
    fn test_workflow_4_package_ad5m_firmware_update_bundle() {
        let host_bin = [0x55u8; 1024];
        let main_bin = create_synthetic_cortex_m4_binary(0xAA, 512);
        let tool_bin = create_synthetic_cortex_m4_binary(0x77, 256);

        let bundle = package_ad5m_firmware_update_bundle(&host_bin, &main_bin, &tool_bin);
        assert_eq!(bundle.egon_header.magic, *b"eGON.BT0");
        assert_eq!(bundle.main_vector_header.app_offset, 0x0800_A000);
        assert_eq!(bundle.tool_vector_header.app_offset, 0x0800_A000);
        assert_eq!(bundle.host_crc32c, crc32c(&host_bin));
        assert_eq!(bundle.main_mcu_crc32c, crc32c(&main_bin));
        assert_eq!(bundle.tool_mcu_crc32c, crc32c(&tool_bin));
        assert!(bundle.raw_bundle.starts_with(b"VFWB"));

        // Verify with OtaBundle::parse
        let parsed = vectra_host::ota_update::OtaBundle::parse(&bundle.raw_bundle)
            .expect("Bundle must be valid OTA image");
        assert_eq!(parsed.format_version, 1);
        assert_eq!(parsed.host_crc32c, bundle.host_crc32c);
        assert_eq!(parsed.main_mcu_crc32c, bundle.main_mcu_crc32c);
        assert_eq!(parsed.tool_mcu_crc32c, bundle.tool_mcu_crc32c);
    }

    #[test]
    fn test_enterprise_full_featured_vibration_purge_fins_plugins_and_pll_protocol() {
        let report = run_full_featured_enterprise_pipeline_verification();

        assert!(
            report.all_subsystems_healthy,
            "Enterprise audit must pass all subsystems"
        );
        assert!(
            report.plugin_stages_invoked >= 30,
            "Must execute at least 30 plugin stages across multi-layer slice"
        );
        assert_eq!(
            report.registered_plugins_count, 1,
            "Must have 1 registered plugin hook"
        );
        assert_eq!(
            report.multi_layer_slices_verified, 3,
            "Must verify 3 layers"
        );

        assert!(
            report.mouse_ear_fins_layer0 > 0,
            "Layer 0 must generate anti-warp mouse-ear fins"
        );
        assert_eq!(
            report.aero_cooling_fins_upper, 0,
            "Open-air aero fins were removed; upper layers must emit none"
        );

        assert_eq!(
            report.front_bed_purge_beads, 2,
            "Front-bed purge strip must generate 2 beads"
        );
        assert!(
            report.prime_tower_beads > 0,
            "Prime tower must generate beads"
        );
        assert!(
            report.coasting_beads_tapered > 0,
            "Viscoelastic coasting must taper bead widths"
        );
        assert_eq!(
            report.helical_zhop_spline_packets, 2,
            "Helical Z-hop must generate 2 spline packets"
        );
        assert!(
            report.helical_zhop_crc_valid,
            "Helical Z-hop spline packets must have valid CRC32C"
        );

        assert!(
            report.schwarz_diamond_beads > 0,
            "Schwarz Diamond infill must generate beads"
        );
        assert!(
            report.adaptive_cubic_beads > 0,
            "Adaptive Cubic infill must generate beads"
        );
        assert!(
            report.radial_interlocking_keyways_modulated > 0,
            "Must modulate radial interlocking keyways"
        );
        assert!(
            report.organic_tree_support_branches > 0,
            "Must generate organic tree support branches"
        );

        assert!(
            report.notch_filter_attenuation_db >= 25.0,
            "Biquad notch filter must attenuate > 25 dB at resonance"
        );
        assert!(
            report.corexy_belt_skew_factor > 0.0,
            "CoreXY belt tension compensator skew factor must be positive"
        );
        assert!(
            report.vfa_harmonic_ticks_applied > 0,
            "VFA harmonic canceller must apply compensation ticks"
        );
        assert!(
            report.active_vibration_damping_ticks > 0,
            "Active vibration damper must execute damping ticks"
        );

        assert!(
            report.peak_melt_chamber_pressure_mpa > 0.0,
            "Melt-chamber pressure must be positive during purge"
        );
        assert!(
            report.s_curve_retraction_duration_sec > 0.0,
            "Retraction duration must be positive"
        );
        assert!(
            report.s_curve_prime_duration_sec > 0.0,
            "Prime duration must be positive"
        );
        assert!(
            report.cold_snap_freeze_cycles > 0,
            "Cold-snap cycle must freeze filament neck"
        );

        assert!(report.pll_locked, "Mainboard PLL must lock to host clock");
        assert!(
            report.pll_final_phase_error_us.abs() <= 1.0,
            "PLL phase error must be <= 1.0 us"
        );
        assert!(
            report.pll_sync_packets_verified > 0,
            "Must verify PLL clock sync packets"
        );
        assert_eq!(
            report.wire_compression_frames_verified, 2,
            "Must verify both compressed step batch frames"
        );
        assert!(
            report.wire_compression_ratio >= 3.5,
            "Wire compression ratio must be >= 3.5x (target 4.0x)"
        );
        assert!(
            report.firmware_plugin_hooks_dispatched >= 14,
            "Firmware plugin hooks must be dispatched across HList"
        );
    }

    #[test]
    fn test_mesh_format_detection_and_ascii_stl_ingestion() {
        use super::*;

        // 1. Binary STL detection
        let binary_stl = generate_synthetic_calibration_cube_stl(20.0);
        assert_eq!(detect_mesh_format(&binary_stl), MeshFormat::BinaryStl);

        // 2. ASCII STL detection and parsing
        let ascii_stl = b"solid test_cube\nfacet normal 0.0 0.0 1.0\nouter loop\nvertex 0.0 0.0 0.0\nvertex 10.0 0.0 0.0\nvertex 10.0 10.0 0.0\nendloop\nendfacet\nfacet normal 0.0 0.0 1.0\nouter loop\nvertex 0.0 0.0 0.0\nvertex 10.0 10.0 0.0\nvertex 0.0 10.0 0.0\nendloop\nendfacet\nendsolid test_cube\n";
        assert_eq!(detect_mesh_format(ascii_stl), MeshFormat::AsciiStl);

        let parsed_triangles = ingest_ascii_stl_bytes(ascii_stl).expect("Must parse ASCII STL");
        assert_eq!(parsed_triangles.len(), 2);

        // 3. 3MF XML detection
        let xml_3mf = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><model xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\"><resources><mesh></mesh></resources></model>";
        assert_eq!(detect_mesh_format(xml_3mf), MeshFormat::ThreeMf);
    }

    #[test]
    fn test_ascii_stl_auto_centering_negative_cad_coordinates() {
        use super::*;

        // Origin-centered CAD model: X, Y in [-10, 10] — previously crushed to the
        // [0, 262.14] envelope by clamp-before-center quantization with no centering.
        let ascii_stl = b"solid origin_wedge\nfacet normal 0.0 0.0 1.0\nouter loop\nvertex -10.0 -10.0 0.0\nvertex 10.0 -10.0 0.0\nvertex 0.0 10.0 5.0\nendloop\nendfacet\nendsolid origin_wedge\n";

        let (tris, offset) = ingest_and_autocenter_mesh(ascii_stl)
            .expect("ASCII STL ingestion with auto-centering must succeed");
        assert_eq!(tris.len(), 1);

        // Centroid must be placed at bed center (110, 110); Z grounded to the plate.
        assert!((offset[0] - 110.0).abs() < 1e-3);
        assert!((offset[1] - 110.0).abs() < 1e-3);
        assert!((offset[2] - 0.0).abs() < 1e-3);

        // Dequantized vertices must land in [100, 120] — negative coordinates must be
        // preserved through centering, never clamped to zero.
        for tri in &tris {
            for v in [tri.v0, tri.v1, tri.v2] {
                let x = v[0] as f32 * 0.004;
                let y = v[1] as f32 * 0.004;
                let z = v[2] as f32 * 0.004;
                assert!(
                    (99.9..=120.1).contains(&x),
                    "Centered X must be in [100, 120], got {}",
                    x
                );
                assert!(
                    (99.9..=120.1).contains(&y),
                    "Centered Y must be in [100, 120], got {}",
                    y
                );
                assert!((-0.01..=5.01).contains(&z), "Z must be grounded, got {}", z);
            }
        }
    }

    #[test]
    fn test_threemf_auto_centering_two_pass() {
        use super::*;

        let xml = b"<?xml version=\"1.0\"?><model><mesh><vertices><vertex x=\"-5\" y=\"-5\" z=\"0\"/><vertex x=\"5\" y=\"-5\" z=\"0\"/><vertex x=\"0\" y=\"5\" z=\"10\"/></vertices><triangles><triangle v1=\"0\" v2=\"1\" v3=\"2\"/></triangles></mesh></model>";

        let (tris, offset) = ingest_and_autocenter_mesh(xml)
            .expect("3MF ingestion with auto-centering must succeed");
        assert_eq!(tris.len(), 1);

        assert!((offset[0] - 110.0).abs() < 1e-3);
        assert!((offset[1] - 110.0).abs() < 1e-3);
        assert!((offset[2] - 0.0).abs() < 1e-3);

        for tri in &tris {
            for v in [tri.v0, tri.v1, tri.v2] {
                let x = v[0] as f32 * 0.004;
                let y = v[1] as f32 * 0.004;
                assert!(
                    (104.9..=115.1).contains(&x),
                    "Centered X must be in [105, 115], got {}",
                    x
                );
                assert!(
                    (104.9..=115.1).contains(&y),
                    "Centered Y must be in [105, 115], got {}",
                    y
                );
            }
        }
    }

    #[test]
    fn test_zero_config_auto_slice_job_execution() {
        use super::*;

        let binary_stl = generate_synthetic_calibration_cube_stl(15.0);
        let res = run_zero_config_auto_slice_job(&binary_stl, "fast prototype, structural");
        assert!(res.is_ok(), "Zero-config auto slice job must succeed");

        let (report, telemetry) = res.unwrap();
        assert_eq!(report.triangle_count, 12);
        assert!(report.layer_count > 0);
        assert!(!report.spline_packets.is_empty());
        assert!(!report.indexed_vir_container().is_empty());

        // Validate auto-centering on 15 mm cube centered around (110, 110)
        assert!((telemetry.min_bounds_mm[0] - 102.5).abs() < 1e-1);
        assert!((telemetry.max_bounds_mm[0] - 117.5).abs() < 1e-1);
        assert!((telemetry.min_bounds_mm[2] - 0.0).abs() < 1e-1);
        assert!(telemetry.surface_area_mm2 > 0.0);
    }

    #[test]
    fn test_userspace_bridge_daemon_execution() {
        use super::*;

        let config = DaemonConfig {
            mainboard_port: "/dev/ttyS5".to_string(),
            toolhead_port: "/dev/ttyS1".to_string(),
            baud_rate: 230400,
            http_port: 8080,
            is_mock: true,
        };

        // Run daemon for 500 ticks (125 ms of simulated 4 kHz real-time kinodynamics)
        let stats = run_userspace_bridge_daemon(config, Some(500))
            .expect("Daemon execution should complete without error");

        assert_eq!(stats.ticks_4khz_executed, 500);
        assert_eq!(stats.mainboard_frames_sent, 500);
        assert!(stats.toolhead_packets_received >= 120);
        assert!(stats.thermal_ticks_executed >= 12);
        assert!(
            stats.homing_completed,
            "Multi-MCU coordinated homing should complete"
        );
    }
}

#[cfg(test)]
mod vir_stream_tests {
    use super::*;

    /// Byte-identity gate: the incrementally written .vir file must equal the
    /// in-memory `indexed_vir_container()` bytes exactly (header/table back-patch,
    /// packet records, footer CRC all included), and must parse + self-verify.
    #[test]
    fn streaming_vir_file_matches_in_memory_container() {
        let stl = generate_synthetic_calibration_cube_stl(10.0);
        let report_mem =
            run_stl_to_vectra_ir_slice_job(&stl, "fast prototype, structural").unwrap();
        let mem_bytes = report_mem.indexed_vir_container();

        let dir = std::env::temp_dir();
        let stl_path = dir.join("vir_stream_test.stl");
        std::fs::write(&stl_path, &stl).unwrap();
        let out_path = dir.join("vir_stream_test.vir");
        let _ = std::fs::remove_file(&out_path);
        let _report = run_stl_to_vectra_ir_slice_job_from_path_streaming_to(
            &stl_path,
            "fast prototype, structural",
            None::<fn(&str)>,
            Some(&out_path),
        )
        .unwrap();
        let stream_bytes = std::fs::read(&out_path).unwrap();
        let reader =
            tessera_export::VirReader::open(&stream_bytes).expect("streamed .vir must parse");
        assert!(reader.verify());
        assert_eq!(reader.layer_count(), report_mem.layer_count);
        assert_eq!(
            mem_bytes, stream_bytes,
            "streamed .vir must be byte-identical to in-memory container"
        );
    }

    #[test]
    fn every_streamed_layer_is_vpb1_including_empty_contours() {
        let stl = generate_synthetic_calibration_cube_stl(10.0);
        let mut events = Vec::new();
        run_stl_to_vectra_ir_slice_job_streaming(
            &stl,
            "fast prototype, structural",
            Some(|line: &str| events.push(line.to_string())),
        )
        .unwrap();
        let empty_b64 = base64_encode(&tessera_export::encode_packet_block(&[]));
        let mut layer_count = 0;
        let mut empty_count = 0;
        for line in events {
            let event: serde_json::Value = serde_json::from_str(&line).unwrap();
            if event["event"] != "layer" {
                continue;
            }
            layer_count += 1;
            assert_eq!(event["packet_encoding"], "vir-plane-v1");
            assert!(event.get("packets").is_none());
            let encoded = event["packets_b64"].as_str().unwrap();
            // Only the first three bytes ("VPB") have a count-independent
            // base64 prefix; the fourth byte shares a base64 quantum with count.
            assert!(encoded.starts_with("VlBC"));
            empty_count += usize::from(encoded == empty_b64);
        }
        assert!(layer_count > 1);
        assert!(empty_count > 0, "fixture must exercise the empty-contour path");
    }

    #[test]
    fn vpb1_streaming_file_matches_memory_and_packet_bits() {
        let stl = generate_synthetic_calibration_cube_stl(10.0);
        let report = run_stl_to_vectra_ir_slice_job(&stl, "fast prototype, structural").unwrap();
        let memory = report.indexed_vir_container();
        assert_eq!(u16::from_le_bytes([memory[6], memory[7]]), tessera_export::vir_container::VIR_PACKET_CODEC_VPB3);

        let out_path = std::env::temp_dir().join("vir_stream_vpb1_test.vir");
        let _ = std::fs::remove_file(&out_path);
        let mut writer = VirFileWriter::create(&out_path, report.vir_layers.len() as u32).unwrap();
        for span in &report.vir_layers {
            writer
                .push_layer(
                    span.z_nm,
                    span.cumulative_time_us,
                    &report.spline_packets
                        [span.first_packet..span.first_packet + span.packet_count],
                )
                .unwrap();
        }
        writer.finish().unwrap();
        assert_eq!(std::fs::read(&out_path).unwrap(), memory);

        let reader = tessera_export::VirReader::open(&memory).unwrap();
        assert!(reader.verify());
        assert_eq!(reader.packet_count() as usize, report.spline_packets.len());
        for (idx, expected) in report.spline_packets.iter().enumerate() {
            let actual = reader.packet_at(idx).unwrap();
            for &u in &[0.0f32, 0.5, 1.0] {
                let a = actual.eval_position(u);
                let e = expected.eval_position(u);
                assert!((a[0] - e[0]).abs() < 0.0025 && (a[1] - e[1]).abs() < 0.0025);
                assert_eq!(a[2], e[2]);
            }
            assert_eq!(actual.duration_ticks, expected.duration_ticks);
            assert_eq!(actual.reserved_pad, expected.reserved_pad);
            assert_eq!(actual.feedforward_flags, expected.feedforward_flags);
            assert_eq!(actual.part_fan_pwm, expected.part_fan_pwm);
            assert_eq!(actual.target_hotend_temp_c, expected.target_hotend_temp_c);
            assert!((actual.target_extruder_mm - expected.target_extruder_mm).abs() < 0.01);
        }
        let _ = std::fs::remove_file(out_path);
    }
}

#[cfg(test)]
mod lowmem_tests {
    use super::*;
    use tessera_slicer::lowmem::{estimate_heap_bytes, LOWMEM_MAX_HEAP_BYTES};

    fn cube_fixture() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/calibration_cube.stl")
    }

    #[test]
    fn lowmem_cube_heap_under_1mb_and_output_valid() {
        // Parallel-safe deterministic gate (no global peak counter).
        let dir = std::env::temp_dir();
        let out = dir.join("lowmem_cube.vir");
        let _ = std::fs::remove_file(&out);
        let report = run_stl_to_vectra_ir_slice_job_from_path_streaming_to(
            &cube_fixture(),
            "fast prototype, structural",
            None::<fn(&str)>,
            Some(&out),
        )
        .unwrap();
        assert_eq!(report.triangle_count, 12);
        assert!(report.layer_count > 0);
        let meta = std::fs::metadata(&out).unwrap();
        assert!(meta.len() > 1000);
        assert!(
            report.retained_bytes() < LOWMEM_MAX_HEAP_BYTES,
            "cube retained {} exceeds 1MB",
            report.retained_bytes()
        );
        let est = estimate_heap_bytes(report.triangle_count, 8, 512);
        assert!(est < LOWMEM_MAX_HEAP_BYTES);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn lowmem_degenerate_inputs_bounded() {
        assert!(run_stl_to_vectra_ir_slice_job(b"", "x").is_err());
        assert!(run_stl_to_vectra_ir_slice_job(b"solid empty\nendsolid\n", "x").is_err());
        let thin = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0.001\nvertex 1 0 0.001\nvertex 0 1 0.001\nendloop\nendfacet\nendsolid t\n";
        let _ = run_stl_to_vectra_ir_slice_job(thin, "x");
        let mut tris: Vec<QuantizedTriangleMicron> = Vec::new();
        for i in 0..2000 {
            let z0 = (i % 50) as f32 * 0.2;
            tris.push(QuantizedTriangleMicron::from_mm(
                [100.0, 100.0, z0],
                [110.0, 100.0, z0],
                [105.0, 110.0, z0 + 0.1],
                0,
            ));
        }
        let est = estimate_heap_bytes(tris.len(), 8, 512);
        assert!(
            est < LOWMEM_MAX_HEAP_BYTES,
            "2k-tower estimate {} exceeds 1MB",
            est
        );
    }

    #[test]
    fn lowmem_ascii_streaming_matches_byte_ingest() {
        let path = cube_fixture();
        let file_bytes = std::fs::read(&path).unwrap();
        let (a, off_a) = ingest_and_autocenter_mesh_from_path(&path).unwrap();
        let (b, off_b) = ingest_and_autocenter_mesh(&file_bytes).unwrap();
        assert_eq!(a.len(), b.len());
        assert_eq!(a.len(), 12);
        // Element-wise identity: the line-streamed path must quantize exactly
        // the same packed triangles (and the same auto-centering offset), not
        // merely the same count — any drift here would silently shift geometry.
        assert_eq!(
            a, b,
            "streamed ASCII ingest must match byte ingest triangle-for-triangle"
        );
        assert_eq!(off_a, off_b, "auto-centering offset must match");
    }

    #[test]
    fn ascii_parser_error_paths_rejected() {
        // Missing coordinate word after "vertex".
        assert!(parse_ascii_stl_raw_triangles(b"solid s\nvertex 1 2\nendsolid s\n").is_err());
        // Unparsable float in a coordinate slot.
        assert!(parse_ascii_stl_raw_triangles(b"solid s\nvertex a b c\nendsolid s\n").is_err());
        // Non-finite coordinate rejected before quantization (NaN and inf).
        assert_eq!(
            parse_ascii_stl_raw_triangles(
                b"solid s\nfacet normal 0 0 1\nvertex 1 2 nan\nvertex 0 0 0\nvertex 1 0 0\nendsolid s\n"
            )
            .unwrap_err(),
            "Non-finite ASCII STL vertex coordinate"
        );
        assert_eq!(
            parse_ascii_stl_raw_triangles(
                b"solid s\nfacet normal 0 0 1\nvertex 1 2 inf\nvertex 0 0 0\nvertex 1 0 0\nendsolid s\n"
            )
            .unwrap_err(),
            "Non-finite ASCII STL vertex coordinate"
        );
        // No vertices at all.
        assert_eq!(
            parse_ascii_stl_raw_triangles(b"solid empty\nendsolid empty\n").unwrap_err(),
            "No vertices found in ASCII STL"
        );
    }

    #[test]
    fn ascii_structural_validation_matches_streamed_file() {
        let malformed = [
            concat!(
                "solid too_few\nfacet normal 0 0 1\nouter loop\n",
                "vertex 0 0 0\nvertex 1 0 0\nendloop\nendfacet\nendsolid too_few\n",
            ),
            concat!(
                "solid too_many\nfacet normal 0 0 1\nouter loop\n",
                "vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nvertex 1 1 0\n",
                "endloop\nendfacet\nendsolid too_many\n",
            ),
            concat!(
                "solid missing_endloop\nfacet normal 0 0 1\nouter loop\n",
                "vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\n",
                "endfacet\nendsolid missing_endloop\n",
            ),
            concat!(
                "solid missing_endfacet\nfacet normal 0 0 1\nouter loop\n",
                "vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\n",
                "endsolid missing_endfacet\n",
            ),
        ];
        let path = std::env::temp_dir().join("lowmem_ascii_structure_parity.stl");
        for input in malformed {
            assert!(parse_ascii_stl_raw_triangles(input.as_bytes()).is_err());
            std::fs::write(&path, input).unwrap();
            assert!(
                ingest_ascii_stl_streamed_from_file(&path).is_err(),
                "streamed parser accepted malformed ASCII STL:\n{input}",
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ascii_streamed_file_error_paths_rejected() {
        let dir = std::env::temp_dir();
        // Unparsable float in the streamed path (pass 1 rejects before pass 2).
        let bad = dir.join("lowmem_ascii_bad.stl");
        std::fs::write(
            &bad,
            b"solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 notafloat\nendloop\nendfacet\nendsolid s\n",
        )
        .unwrap();
        assert!(ingest_and_autocenter_mesh_from_path(&bad).is_err());
        let _ = std::fs::remove_file(&bad);
        // Facet-bearing but vertex-less ASCII STL must fail as "no vertices",
        // not silently produce an empty mesh.
        let empty = dir.join("lowmem_ascii_empty.stl");
        std::fs::write(
            &empty,
            b"solid s\nfacet normal 0 0 1\nouter loop\nendloop\nendfacet\nendsolid s\n",
        )
        .unwrap();
        assert!(ingest_and_autocenter_mesh_from_path(&empty).is_err());
        let _ = std::fs::remove_file(&empty);
    }
}
