//! Just-in-time (JIT) pre-`rAF` frame pacer and per-workload CPU/GPU timing model.
//!
//! Instead of unconditionally starting a frame *at* `requestAnimationFrame`
//! (which either starts too early on fast frames—missing fresher mid-frame touch
//! samples—or stacks a 2–3 frame GPU FIFO backlog when a heavy Realistic frame
//! exceeds one vsync period), [`FramePacer`] tracks:
//!
//! 1. **Per-workload CPU/GPU timing buckets** ([`NUM_BUCKETS`] = 15):
//!    - CAD tiers `0..=3`
//!    - Realistic Tier 2A clean tiers `0..=3`
//!    - Realistic Tier 2A with active print oddities tiers `0..=3`
//!    - Realistic shadow-map rebuild frames (2048×2048 re-raster on scrub/play)
//!    - Realistic Tier 2B progressive path-tracer tiles
//!    - Lines / legacy mode
//!    Each bucket maintains an asymmetric EWMA (fast rise `0.45`, slow decay
//!    `0.14`) plus mean absolute deviation so zooming into high-overdraw views
//!    widens the lead time within ~2 frames without jittering.
//! 2. **Optional hardware per-pass GPU timings** ([`PassTimings`]) populated
//!    when the adapter supports `wgpu::Features::TIMESTAMP_QUERY` (Shadow,
//!    G-Buffer, GTAO+Blur, Main, Post/DoF, PT tile).
//! 3. **1-frame in-flight GPU backpressure** via `queue.on_submitted_work_done`
//!    (with a 120 ms safety watchdog) so slow frames never queue stale poses.
//! 4. **Pre-`rAF` JIT launch scheduling** (`target_vsync - (est + margin)`),
//!    with an adaptive safety margin driven by real `done_ms - target_vsync`
//!    lateness/slack, and a single-submission-per-vsync guard.
//!
//! Pure, deterministic, host-testable (`no_std`-friendly math; zero browser APIs).

pub const NUM_BUCKETS: usize = 15;
pub const BUCKET_CAD_BASE: u8 = 0;
pub const BUCKET_REAL_CLEAN_BASE: u8 = 4;
pub const BUCKET_REAL_DEFECT_BASE: u8 = 8;
pub const BUCKET_SHADOW_REBUILD: u8 = 12;
pub const BUCKET_PT_TILE: u8 = 13;
pub const BUCKET_LINES_LEGACY: u8 = 14;

pub const PASS_SHADOW: u8 = 1 << 0;
pub const PASS_GBUF: u8 = 1 << 1;
pub const PASS_GTAO: u8 = 1 << 2;
pub const PASS_MAIN: u8 = 1 << 3;
pub const PASS_POST: u8 = 1 << 4;
pub const PASS_PT: u8 = 1 << 5;

/// Return sentinel from [`FramePacer::plan_gesture_delay`]: wait for the
/// in-flight GPU submission's `on_submitted_work_done` callback.
pub const WAIT_GPU: f64 = -2.0;
/// Return sentinel: no fresh `rAF` vsync anchor yet; wait for the next `rAF`.
pub const WAIT_RAF: f64 = -1.0;

/// Maximum time an in-flight GPU frame blocks new submissions before the
/// watchdog releases backpressure (guards against backgrounded/stalled drivers).
pub const WATCHDOG_MS: f64 = 120.0;
/// Minimum `setTimeout` delay worth scheduling; avoids Chromium's nested 4 ms
/// timer clamp overshooting a tiny wait right before vsync.
pub const MIN_TIMER_MS: f64 = 2.0;
/// Age after which a stored `rAF` anchor is treated as stale (e.g. after idle).
pub const ANCHOR_STALE_MS: f64 = 500.0;

const ALPHA_UP: f64 = 0.45;
const ALPHA_DOWN: f64 = 0.14;
const DEV_ALPHA: f64 = 0.20;
const PASS_ALPHA: f32 = 0.25;
const MIN_MARGIN_MS: f64 = 1.0;
const MAX_MARGIN_MS: f64 = 4.0;
const DEFAULT_MARGIN_MS: f64 = 1.8;

/// Classify a raster frame into its timing bucket (`0..NUM_BUCKETS`).
#[inline]
pub fn bucket_for(
    realistic: bool,
    editor: bool,
    lines: bool,
    tier: u8,
    has_defects: bool,
    rebuilt_shadow: bool,
) -> u8 {
    if lines || (!realistic && !editor) {
        return BUCKET_LINES_LEGACY;
    }
    let t = tier.min(3);
    if realistic {
        if rebuilt_shadow {
            BUCKET_SHADOW_REBUILD
        } else if has_defects {
            BUCKET_REAL_DEFECT_BASE + t
        } else {
            BUCKET_REAL_CLEAN_BASE + t
        }
    } else {
        BUCKET_CAD_BASE + t
    }
}

/// Conservative fraction of one display period assumed before a bucket has
/// recorded its first real GPU completion sample.
#[inline]
fn prior_period_fraction(bucket: u8) -> f64 {
    match bucket {
        0 => 0.40,
        1 => 0.28,
        2 => 0.20,
        3 => 0.15,
        4 => 0.68,
        5 => 0.45,
        6 => 0.28,
        7 => 0.20,
        8 => 0.80,
        9 => 0.55,
        10 => 0.36,
        11 => 0.25,
        BUCKET_SHADOW_REBUILD => 0.88,
        BUCKET_PT_TILE => 0.75,
        _ => 0.18,
    }
}

/// Asymmetric EWMA statistics for one workload bucket (milliseconds).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct BucketStats {
    pub cpu_ms: f64,
    pub gpu_ms: f64,
    pub total_ms: f64,
    pub dev_ms: f64,
    pub samples: u32,
}

impl BucketStats {
    pub fn record(&mut self, cpu_ms: f64, gpu_ms: f64, total_ms: f64) {
        if !cpu_ms.is_finite() || !gpu_ms.is_finite() || !total_ms.is_finite() {
            return;
        }
        if total_ms > 250.0 || gpu_ms > 250.0 || cpu_ms > 250.0 {
            // Drop obvious background/suspend stalls so they never poison lead time.
            return;
        }
        let c = cpu_ms.max(0.0);
        let g = gpu_ms.max(0.0);
        let t = total_ms.max(c).max(g);
        if self.samples == 0 {
            self.cpu_ms = c;
            self.gpu_ms = g;
            self.total_ms = t;
            self.dev_ms = (t * 0.12).clamp(0.25, 2.5);
        } else {
            let ac = if c > self.cpu_ms { ALPHA_UP } else { ALPHA_DOWN };
            let ag = if g > self.gpu_ms { ALPHA_UP } else { ALPHA_DOWN };
            let at = if t > self.total_ms { ALPHA_UP } else { ALPHA_DOWN };
            let err = (t - self.total_ms).abs();
            self.cpu_ms += ac * (c - self.cpu_ms);
            self.gpu_ms += ag * (g - self.gpu_ms);
            self.total_ms += at * (t - self.total_ms);
            self.dev_ms += DEV_ALPHA * (err - self.dev_ms);
        }
        self.samples = self.samples.saturating_add(1);
    }

    /// Conservative end-to-end estimate (mean + 1×MAD) used for JIT lead time.
    #[inline]
    pub fn conservative_total_ms(&self, period_ms: f64, bucket: u8) -> f64 {
        if self.samples == 0 {
            return (period_ms * prior_period_fraction(bucket)).clamp(0.5, period_ms);
        }
        (self.total_ms + self.dev_ms).clamp(0.5, 200.0)
    }

    /// Bottleneck stage time (`max(cpu, gpu)`) compared against the vsync budget.
    #[inline]
    pub fn work_ms(&self) -> f64 {
        self.cpu_ms.max(self.gpu_ms)
    }
}

/// Optional per-pass GPU durations (ms) populated by `TIMESTAMP_QUERY`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PassTimings {
    pub shadow_ms: f32,
    pub gbuf_ms: f32,
    pub gtao_ms: f32,
    pub main_ms: f32,
    pub post_ms: f32,
    pub pt_ms: f32,
    /// Bitmask of `PASS_*` fields that have received at least one valid sample.
    pub valid_mask: u8,
}

impl PassTimings {
    fn blend(dst: &mut f32, val: f32, first: bool) {
        if !val.is_finite() || !(0.0..=500.0).contains(&val) {
            return;
        }
        if first {
            *dst = val;
        } else {
            *dst += PASS_ALPHA * (val - *dst);
        }
    }

    pub fn merge_sample(&mut self, bit: u8, val_ms: f32) {
        if !val_ms.is_finite() || !(0.0..=500.0).contains(&val_ms) {
            return;
        }
        let first = (self.valid_mask & bit) == 0;
        match bit {
            PASS_SHADOW => Self::blend(&mut self.shadow_ms, val_ms, first),
            PASS_GBUF => Self::blend(&mut self.gbuf_ms, val_ms, first),
            PASS_GTAO => Self::blend(&mut self.gtao_ms, val_ms, first),
            PASS_MAIN => Self::blend(&mut self.main_ms, val_ms, first),
            PASS_POST => Self::blend(&mut self.post_ms, val_ms, first),
            PASS_PT => Self::blend(&mut self.pt_ms, val_ms, first),
            _ => return,
        }
        self.valid_mask |= bit;
    }
}

/// Summary returned by [`FramePacer::on_gpu_done`].
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct GpuDoneReport {
    pub matched: bool,
    pub bucket: u8,
    pub cpu_ms: f64,
    pub gpu_ms: f64,
    pub total_ms: f64,
    /// True if a newer gesture input arrived while the GPU was busy.
    pub flush_dirty: bool,
    /// True if this frame completed after its planned pre-`rAF` target vsync.
    pub late: bool,
}

/// Per-app JIT pre-`rAF` frame pacer.
#[derive(Clone, Debug)]
pub struct FramePacer {
    pub buckets: [BucketStats; NUM_BUCKETS],
    pub vsync_anchor_ms: f64,
    pub last_submitted_vsync_ms: f64,
    pub planned_target_vsync_ms: f64,
    pub in_flight_seq: u32,
    pub in_flight_start_ms: f64,
    pub in_flight_submit_ms: f64,
    pub in_flight_target_vsync_ms: f64,
    pub in_flight_bucket: u8,
    next_seq: u32,
    pub margin_ms: f64,
    pub last_lead_ms: f64,
    pub last_cpu_ms: f64,
    pub last_gpu_ms: f64,
    pub last_bucket: u8,
    pub last_pass_mask: u8,
    pub gesture_dirty: bool,
    pub late_frames: u32,
    pub on_time_frames: u32,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self {
            buckets: [BucketStats::default(); NUM_BUCKETS],
            vsync_anchor_ms: 0.0,
            last_submitted_vsync_ms: -1e9,
            planned_target_vsync_ms: 0.0,
            in_flight_seq: 0,
            in_flight_start_ms: 0.0,
            in_flight_submit_ms: 0.0,
            in_flight_target_vsync_ms: 0.0,
            in_flight_bucket: 0,
            next_seq: 1,
            margin_ms: DEFAULT_MARGIN_MS,
            last_lead_ms: 0.0,
            last_cpu_ms: 0.0,
            last_gpu_ms: 0.0,
            last_bucket: 0,
            last_pass_mask: 0,
            gesture_dirty: false,
            late_frames: 0,
            on_time_frames: 0,
        }
    }
}

#[inline]
fn period_for_hz(hz: f64) -> f64 {
    let clamped = if hz.is_finite() && hz > 0.0 {
        hz.clamp(30.0, 240.0)
    } else {
        60.0
    };
    1000.0 / clamped
}

impl FramePacer {
    /// Reset transient in-flight state (foreground restore, resize, GPU lost).
    pub fn reset_transient(&mut self) {
        self.in_flight_seq = 0;
        self.planned_target_vsync_ms = 0.0;
        self.gesture_dirty = false;
    }

    /// True while a submitted GPU frame has not yet fired `on_submitted_work_done`
    /// (auto-clears after [`WATCHDOG_MS`] so a stalled driver can never deadlock).
    /// Smoothed GPU time (ms) of the last PT tile dispatch, or 0.0 if unmeasured.
    pub fn pt_tile_gpu_ms(&self) -> f64 {
        self.buckets[BUCKET_PT_TILE as usize].gpu_ms
    }

    pub fn is_gpu_busy(&mut self, now_ms: f64) -> bool {
        if self.in_flight_seq == 0 {
            return false;
        }
        if !now_ms.is_finite()
            || now_ms - self.in_flight_submit_ms > WATCHDOG_MS
            || now_ms < self.in_flight_submit_ms - 1.0
        {
            self.in_flight_seq = 0;
            return false;
        }
        true
    }

    /// Re-anchor the vsync phase from a `requestAnimationFrame(ts)` callback.
    pub fn anchor_vsync(&mut self, raf_ts_ms: f64, now_ms: f64, hz: f64) {
        if !now_ms.is_finite() || now_ms <= 0.0 {
            return;
        }
        let period = period_for_hz(hz);
        let ts = if raf_ts_ms.is_finite() && raf_ts_ms > 0.0 {
            raf_ts_ms.clamp(now_ms - 2.0 * period, now_ms)
        } else {
            now_ms
        };
        self.vsync_anchor_ms = ts;
    }

    /// First vsync timestamp strictly after `now_ms`.
    #[inline]
    pub fn next_vsync_after(&self, now_ms: f64, period_ms: f64) -> f64 {
        let k = ((now_ms - self.vsync_anchor_ms) / period_ms).floor() as i64 + 1;
        self.vsync_anchor_ms + (k as f64) * period_ms
    }

    /// Plan when to submit the next gesture-driven frame.
    ///
    /// Returns:
    /// - [`WAIT_GPU`] (`-2.0`): GPU is still finishing the previous frame; caller
    ///   should wait for `on_gpu_done` before submitting the latest pose.
    /// - [`WAIT_RAF`] (`-1.0`): no fresh vsync anchor yet; caller should run in
    ///   the next `rAF` to lock phase.
    /// - `0.0`: submit immediately (either inside the pre-`rAF` launch window or
    ///   from inside `rAF` so we never miss the active `BeginMainFrame` commit).
    /// - `> 0.0`: delay in milliseconds before the pre-`rAF` launch window;
    ///   caller should arm `setTimeout(delay)` plus a `rAF` anchor fallback.
    pub fn plan_gesture_delay(
        &mut self,
        now_ms: f64,
        hz: f64,
        bucket: u8,
        from_raf: bool,
        has_raw_pointer: bool,
    ) -> f64 {
        self.gesture_dirty = true;
        if !now_ms.is_finite() || now_ms <= 0.0 {
            return if from_raf { 0.0 } else { WAIT_RAF };
        }
        if self.is_gpu_busy(now_ms) {
            return WAIT_GPU;
        }
        let period = period_for_hz(hz);
        let b = (bucket as usize).min(NUM_BUCKETS - 1);
        let est = self.buckets[b].conservative_total_ms(period, bucket);
        let lead = (est + self.margin_ms).clamp(self.margin_ms, period);
        self.last_lead_ms = lead;

        let anchor_stale =
            self.vsync_anchor_ms <= 0.0 || (now_ms - self.vsync_anchor_ms).abs() > ANCHOR_STALE_MS;
        if anchor_stale {
            self.planned_target_vsync_ms = 0.0;
            return if from_raf { 0.0 } else { WAIT_RAF };
        }

        let mut target = self.next_vsync_after(now_ms, period);
        if from_raf {
            // Inside rAF (`BeginMainFrame` is open right now): if we already
            // pre-rendered for this vsync, advance to the following vsync so we
            // never submit two frames for one display interval; otherwise render
            // immediately when no raw-pointer mid-frame feed can improve latency
            // or when `now` is already inside the next frame's launch window.
            let just_rendered_this_raf =
                (now_ms - self.last_submitted_vsync_ms).abs() < period * 0.45;
            if just_rendered_this_raf {
                let launch_at = target - lead;
                let delay = launch_at - now_ms;
                self.planned_target_vsync_ms = target;
                return if delay <= MIN_TIMER_MS { 0.0 } else { delay };
            }
            if !has_raw_pointer {
                self.planned_target_vsync_ms = target;
                return 0.0;
            }
            // Even with raw pointers, never defer past the currently open rAF
            // when `gesture_dirty` wasn't pre-rendered yet — Chrome commits this
            // frame right after rAF returns.
            self.planned_target_vsync_ms = target;
            return 0.0;
        }

        // Outside rAF (mid-frame `pointerrawupdate`, `pointermove`, `wheel`, or
        // `on_gpu_done` wake-up): start right at `target - lead` so the GPU
        // finishes just before the upcoming `BeginMainFrame` while accumulating
        // the latest touch samples up to the last possible millisecond.
        if (target - self.last_submitted_vsync_ms).abs() < period * 0.45 {
            target += period;
        }
        self.planned_target_vsync_ms = target;
        let launch_at = target - lead;
        let delay = launch_at - now_ms;
        if delay <= MIN_TIMER_MS {
            0.0
        } else {
            delay
        }
    }

    /// Allocate a non-zero submission sequence number and stamp in-flight timing.
    pub fn record_submit(
        &mut self,
        start_ms: f64,
        submit_ms: f64,
        hz: f64,
        bucket: u8,
        pass_mask: u8,
        is_gesture: bool,
    ) -> u32 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        let period = period_for_hz(hz);
        let target = if self.planned_target_vsync_ms > 0.0
            && (self.planned_target_vsync_ms - submit_ms).abs() <= period * 2.5
        {
            self.planned_target_vsync_ms
        } else if self.vsync_anchor_ms > 0.0
            && (submit_ms - self.vsync_anchor_ms).abs() <= ANCHOR_STALE_MS
        {
            self.next_vsync_after(submit_ms, period)
        } else {
            0.0
        };
        self.planned_target_vsync_ms = 0.0;
        if is_gesture && target > 0.0 {
            self.last_submitted_vsync_ms = target;
        }
        if is_gesture || bucket != BUCKET_PT_TILE {
            self.gesture_dirty = false;
        }
        self.in_flight_seq = seq;
        self.in_flight_start_ms = start_ms;
        self.in_flight_submit_ms = submit_ms;
        self.in_flight_target_vsync_ms = target;
        self.in_flight_bucket = bucket.min((NUM_BUCKETS - 1) as u8);
        self.last_cpu_ms = (submit_ms - start_ms).max(0.0);
        self.last_bucket = self.in_flight_bucket;
        self.last_pass_mask = pass_mask;
        seq
    }

    /// Complete an in-flight GPU submission (called from `on_submitted_work_done`).
    pub fn on_gpu_done(&mut self, seq: u32, done_ms: f64, hz: f64) -> GpuDoneReport {
        if seq == 0 || seq != self.in_flight_seq {
            return GpuDoneReport {
                flush_dirty: self.in_flight_seq == 0 && self.gesture_dirty,
                ..Default::default()
            };
        }
        let start = self.in_flight_start_ms;
        let submit = self.in_flight_submit_ms;
        let target = self.in_flight_target_vsync_ms;
        let bucket = self.in_flight_bucket;
        self.in_flight_seq = 0;

        let cpu_ms = (submit - start).max(0.0);
        let gpu_ms = (done_ms - submit).max(0.0);
        let total_ms = (done_ms - start).max(cpu_ms).max(gpu_ms);
        self.last_cpu_ms = cpu_ms;
        self.last_gpu_ms = gpu_ms;
        self.buckets[bucket as usize].record(cpu_ms, gpu_ms, total_ms);

        // Adapt JIT safety margin only on interactive frames that fit within a
        // vsync period (frames exceeding the period are handled by tier step-down).
        let period = period_for_hz(hz);
        let mut late = false;
        if target > 0.0 && bucket != BUCKET_PT_TILE && total_ms < period * 1.15 {
            let lateness = done_ms - target;
            if lateness > 0.25 {
                late = true;
                self.late_frames = self.late_frames.saturating_add(1);
                self.margin_ms = (self.margin_ms + lateness.min(1.5) * 0.5).min(MAX_MARGIN_MS);
            } else {
                self.on_time_frames = self.on_time_frames.saturating_add(1);
                let slack = -lateness;
                if slack > 1.5 {
                    self.margin_ms = (self.margin_ms - 0.08).max(MIN_MARGIN_MS);
                }
            }
        }
        GpuDoneReport {
            matched: true,
            bucket,
            cpu_ms,
            gpu_ms,
            total_ms,
            flush_dirty: self.gesture_dirty,
            late,
        }
    }

    /// Format a compact, phone-friendly `#hud-perf` timing line.
    pub fn format_hud(&self, hz: u32, tier: u8, realistic: bool, passes: &PassTimings) -> String {
        let tier_label = match tier {
            0 => "Full",
            1 => "Fast (Q1)",
            2 => "Lite (Q2)",
            _ => "68% (Q3)",
        };
        let mut out = if hz > 0 {
            format!("{hz} Hz · {tier_label}")
        } else {
            format!("measuring… · {tier_label}")
        };
        let b = &self.buckets[self.last_bucket as usize];
        if b.samples > 0 {
            out.push_str(&format!(" · G{:.1} C{:.1}ms", b.gpu_ms, b.cpu_ms));
            if self.last_lead_ms > 0.0 {
                out.push_str(&format!(" · -{:.1}ms", self.last_lead_ms));
            }
        }
        if realistic && (passes.valid_mask & (PASS_MAIN | PASS_PT)) != 0 {
            if self.last_bucket == BUCKET_PT_TILE && (passes.valid_mask & PASS_PT) != 0 {
                out.push_str(&format!(" [PT{:.1}]", passes.pt_ms));
            } else {
                let mut parts = Vec::with_capacity(5);
                if (passes.valid_mask & PASS_SHADOW) != 0 && passes.shadow_ms >= 0.05 {
                    parts.push(format!("S{:.1}", passes.shadow_ms));
                }
                if (passes.valid_mask & PASS_GBUF) != 0 {
                    parts.push(format!("B{:.1}", passes.gbuf_ms));
                }
                if (passes.valid_mask & PASS_GTAO) != 0 {
                    parts.push(format!("A{:.1}", passes.gtao_ms));
                }
                if (passes.valid_mask & PASS_MAIN) != 0 {
                    parts.push(format!("M{:.1}", passes.main_ms));
                }
                if (passes.valid_mask & PASS_POST) != 0 {
                    parts.push(format!("P{:.1}", passes.post_ms));
                }
                if !parts.is_empty() {
                    out.push_str(" [");
                    out.push_str(&parts.join(" "));
                    out.push(']');
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_separate_cad_realistic_defects_and_shadow_rebuild() {
        assert_eq!(bucket_for(false, true, false, 0, false, false), 0);
        assert_eq!(bucket_for(false, true, false, 3, true, true), 3);
        assert_eq!(bucket_for(true, false, false, 0, false, false), 4);
        assert_eq!(bucket_for(true, false, false, 2, false, false), 6);
        assert_eq!(bucket_for(true, false, false, 1, true, false), 9);
        assert_eq!(bucket_for(true, false, false, 0, false, true), BUCKET_SHADOW_REBUILD);
        assert_eq!(bucket_for(true, false, false, 0, true, true), BUCKET_SHADOW_REBUILD);
        assert_eq!(bucket_for(true, false, true, 0, false, false), BUCKET_LINES_LEGACY);
        assert_eq!(bucket_for(false, false, false, 0, false, false), BUCKET_LINES_LEGACY);
    }

    #[test]
    fn jit_pre_raf_delays_fast_frame_and_launches_heavy_frame_immediately() {
        let mut p = FramePacer::default();
        let period = 1000.0 / 90.0; // 11.111 ms
        p.anchor_vsync(100.0, 100.0, 90.0);

        // Unmeasured CAD T0 has prior 0.40 * 11.11 = 4.44 ms + 1.8 ms margin = 6.24 ms.
        // Event at 101.0 ms targets 111.111 ms -> launch at 104.87 ms -> delay ~3.87 ms.
        let d_fast = p.plan_gesture_delay(101.0, 90.0, 0, false, true);
        assert!(d_fast > 3.0 && d_fast < 5.0, "expected ~3.87 ms delay, got {d_fast}");

        // Heavy Realistic T0 (9.5 ms total) + 1.8 ms margin -> clamped to full period -> delay 0.
        for _ in 0..8 {
            p.buckets[4].record(1.0, 8.5, 9.5);
        }
        let d_heavy = p.plan_gesture_delay(101.0, 90.0, 4, false, true);
        assert_eq!(d_heavy, 0.0, "heavy frame must start immediately before rAF");

        // Fast frame when only 1.2 ms remain before launch (< MIN_TIMER_MS) starts immediately.
        p.buckets[0].samples = 0;
        for _ in 0..8 {
            p.buckets[0].record(0.5, 1.5, 2.0);
        }
        // lead = ~4.05 ms -> launch_at ~107.06 ms -> at 106.0 ms delay is 1.06 <= 2.0 -> 0.
        assert_eq!(p.plan_gesture_delay(106.0, 90.0, 0, false, true), 0.0);
        assert!((p.last_lead_ms - 4.0).abs() < 0.8);
        assert!((p.next_vsync_after(106.0, period) - (100.0 + period)).abs() < 1e-6);
    }

    #[test]
    fn in_flight_backpressure_blocks_stacking_and_flushes_dirty_on_done() {
        let mut p = FramePacer::default();
        p.anchor_vsync(100.0, 100.0, 90.0);
        assert_eq!(p.plan_gesture_delay(105.0, 90.0, 4, false, true), 0.0);
        let seq = p.record_submit(105.0, 106.0, 90.0, 4, PASS_MAIN, true);
        assert_eq!(seq, 1);
        assert!(p.is_gpu_busy(109.0));
        // Touch arrives while GPU is still busy -> WAIT_GPU, sets gesture_dirty.
        assert_eq!(p.plan_gesture_delay(109.0, 90.0, 4, false, true), WAIT_GPU);
        assert!(p.gesture_dirty);
        // Stale sequence is ignored.
        assert!(!p.on_gpu_done(99, 110.0, 90.0).matched);
        // Matching completion releases GPU, records timings, and signals flush_dirty.
        let rep = p.on_gpu_done(seq, 110.5, 90.0);
        assert!(rep.matched && rep.flush_dirty && !rep.late);
        assert!((rep.cpu_ms - 1.0).abs() < 1e-6);
        assert!((rep.gpu_ms - 4.5).abs() < 1e-6);
        assert!(!p.is_gpu_busy(110.6));
        assert_eq!(p.buckets[4].samples, 1);

        // Next event inside the SAME vsync (111.111) advances to the following vsync (122.222)
        // so we never double-submit for one display interval.
        let d_next = p.plan_gesture_delay(110.6, 90.0, 4, false, true);
        assert!(d_next > 2.0, "must defer to next vsync instead of double-submitting: {d_next}");
    }

    #[test]
    fn watchdog_releases_stalled_gpu_and_margin_adapts_on_lateness() {
        let mut p = FramePacer::default();
        p.anchor_vsync(100.0, 100.0, 60.0);
        p.plan_gesture_delay(109.0, 60.0, 4, false, true);
        let seq = p.record_submit(109.0, 110.0, 60.0, 4, PASS_MAIN, true);
        // Target vsync was 116.667; finishing at 117.8 is 1.13 ms late -> widens margin.
        let m0 = p.margin_ms;
        let rep = p.on_gpu_done(seq, 117.8, 60.0);
        assert!(rep.late && p.margin_ms > m0 && p.margin_ms <= MAX_MARGIN_MS);

        // Stall past WATCHDOG_MS clears busy flag.
        let seq2 = p.record_submit(200.0, 201.0, 60.0, 4, PASS_MAIN, true);
        assert!(seq2 != 0 && p.is_gpu_busy(250.0));
        assert!(!p.is_gpu_busy(201.0 + WATCHDOG_MS + 1.0));

        // Background stall (> 250 ms) is dropped from EWMA.
        let prev_gpu = p.buckets[4].gpu_ms;
        p.buckets[4].record(1.0, 900.0, 901.0);
        p.buckets[4].record(f64::NAN, 2.0, 3.0);
        assert_eq!(p.buckets[4].gpu_ms, prev_gpu);
    }

    #[test]
    fn unanchored_or_stale_waits_for_raf_and_from_raf_runs_immediately() {
        let mut p = FramePacer::default();
        assert_eq!(p.plan_gesture_delay(50.0, 90.0, 0, false, false), WAIT_RAF);
        assert_eq!(p.plan_gesture_delay(50.0, 90.0, 0, true, false), 0.0);
        p.anchor_vsync(50.0, 50.0, 90.0);
        // Stale after idle > 500 ms.
        assert_eq!(p.plan_gesture_delay(700.0, 90.0, 0, false, true), WAIT_RAF);
    }

    #[test]
    fn hud_format_includes_gpu_cpu_lead_and_optional_pass_breakdown() {
        let mut p = FramePacer::default();
        p.buckets[4].record(0.6, 3.4, 4.0);
        p.last_bucket = 4;
        p.last_lead_ms = 5.8;
        let mut pt = PassTimings::default();
        pt.merge_sample(PASS_GBUF, 0.5);
        pt.merge_sample(PASS_GTAO, 0.9);
        pt.merge_sample(PASS_MAIN, 1.6);
        pt.merge_sample(PASS_POST, 0.4);
        let s = p.format_hud(90, 0, true, &pt);
        assert_eq!(s, "90 Hz · Full · G3.4 C0.6ms · -5.8ms [B0.5 A0.9 M1.6 P0.4]");
        let s_cad = p.format_hud(90, 0, false, &pt);
        assert_eq!(s_cad, "90 Hz · Full · G3.4 C0.6ms · -5.8ms");
    }
}
