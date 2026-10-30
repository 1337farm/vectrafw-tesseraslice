//! Remaining HIL plants: TMC2209 single-wire UART + MSCNT, PBSC step-DMA decode, bed thermal,
//! homing endstops and strain-gauge Z probing. Firmware code under test: `encode_write_datagram`,
//! `read_mscnt_phase`, `PersistentStepDdsState`, `VfaAxisCompensator::sync_from_mscnt`, `BedMeshGrid`.
//! Plant constants (bed C/R, warp shape, trigger force) are emulator assumptions, not vfa.md values.
use vectra_core::hardware_map::n32g455_mainboard::{
    X_DIR_PIN, X_STEP_PIN, Y_DIR_PIN, Y_STEP_PIN, Z_DIR_PIN, Z_STEP_PIN,
};
use vectra_mcu_main::step_dma::{DmaSubtickFrame, PersistentStepDdsState};
use vectra_mcu_main::tmc2209::{
    read_mscnt_phase, tmc2209_crc8, SingleWireUart, Tmc2209Error, REG_CHOPCONF, REG_IFCNT,
    REG_MSCNT,
};
use vectra_motion::BedMeshGrid;

pub const STEPS_PER_MM: f32 = 80.0; // emulator assumption (0.0125 mm/step @ 16 microsteps)
pub const MSCNT_PER_STEP: u16 = 16; // 1024 counts per 64 steps = 0.8 mm electrical period (vfa.md)

/// Virtual TMC2209: registers + half-duplex echo behaviour of the single-wire UART.
pub struct VirtualTmc2209 {
    pub mscnt: u16,
    pub chopconf: u32,
    pub ifcnt: u8,
    rx: [u8; 16],
    rx_len: usize,
    rx_pos: usize,
    pub crc_errors: u32,
}

impl VirtualTmc2209 {
    pub const fn new() -> Self {
        Self {
            mscnt: 0,
            chopconf: 0x1000_0053,
            ifcnt: 0,
            rx: [0; 16],
            rx_len: 0,
            rx_pos: 0,
            crc_errors: 0,
        }
    }
    pub fn apply_steps(&mut self, signed_steps: i32) {
        let d = signed_steps.wrapping_mul(MSCNT_PER_STEP as i32);
        self.mscnt = ((self.mscnt as i32 + d).rem_euclid(1024)) as u16;
    }
    fn reg_read(&self, r: u8) -> u32 {
        match r {
            REG_MSCNT => self.mscnt as u32,
            REG_CHOPCONF => self.chopconf,
            REG_IFCNT => self.ifcnt as u32,
            _ => 0,
        }
    }
}

impl Default for VirtualTmc2209 {
    fn default() -> Self {
        Self::new()
    }
}

impl SingleWireUart for VirtualTmc2209 {
    fn write_bytes(&mut self, buf: &[u8]) -> Result<(), Tmc2209Error> {
        self.rx_len = 0;
        self.rx_pos = 0;
        let n = buf.len();
        if n == 4 && buf[0] == 0x05 {
            if tmc2209_crc8(&buf[0..3]) != buf[3] {
                self.crc_errors += 1;
                return Ok(());
            }
            self.rx[..4].copy_from_slice(buf); // single-wire echo
            let v = self.reg_read(buf[2] & 0x7F);
            let mut f = [
                0x05,
                0xFF,
                buf[2] & 0x7F,
                (v >> 24) as u8,
                (v >> 16) as u8,
                (v >> 8) as u8,
                v as u8,
                0,
            ];
            f[7] = tmc2209_crc8(&f[0..7]);
            self.rx[4..12].copy_from_slice(&f);
            self.rx_len = 12;
        } else if n == 8 && buf[0] == 0x05 && buf[2] & 0x80 != 0 {
            if tmc2209_crc8(&buf[0..7]) != buf[7] {
                self.crc_errors += 1;
                return Ok(());
            }
            let v = u32::from_be_bytes([buf[3], buf[4], buf[5], buf[6]]);
            if buf[2] & 0x7F == REG_CHOPCONF {
                self.chopconf = v;
            }
            self.ifcnt = self.ifcnt.wrapping_add(1);
            self.rx[..8].copy_from_slice(buf);
            self.rx_len = 8;
        }
        Ok(())
    }
    fn read_exact(&mut self, buf: &mut [u8], _t: u32) -> Result<(), Tmc2209Error> {
        if self.rx_pos + buf.len() > self.rx_len {
            return Err(Tmc2209Error::Timeout);
        }
        buf.copy_from_slice(&self.rx[self.rx_pos..self.rx_pos + buf.len()]);
        self.rx_pos += buf.len();
        Ok(())
    }
}

/// Decodes real `GPIOx_PBSC` masks: rising STEP edges and DIR level, as the driver pins would see them.
#[derive(Default)]
pub struct PbscDecoder {
    step_hi: [bool; 3],
    pub edges: [i32; 3], // net signed steps X,Y,Z seen on pins
    pub dir_high: [bool; 3],
}

impl PbscDecoder {
    fn apply(level: &mut bool, mask: u32, pin: u8) {
        if mask & (1 << pin) != 0 {
            *level = true;
        }
        if mask & (1 << (pin as u32 + 16)) != 0 {
            *level = false;
        }
    }
    pub fn feed(&mut self, f: &DmaSubtickFrame) {
        for t in 0..f.gpioa.len() {
            self.feed_subtick(f.gpioa[t], f.gpioc[t]);
        }
    }
    /// One 25 µs sub-tick of PBSC writes (GPIOA word, GPIOC word).
    pub fn feed_subtick(&mut self, a: u32, c: u32) {
        {
            // DIR first (set before STEP edge in the same word is fine: both PBSC writes are atomic)
            let mut d = self.dir_high[0];
            Self::apply(&mut d, c, X_DIR_PIN);
            self.dir_high[0] = d;
            let mut d = self.dir_high[1];
            Self::apply(&mut d, a, Y_DIR_PIN);
            self.dir_high[1] = d;
            let mut d = self.dir_high[2];
            Self::apply(&mut d, a, Z_DIR_PIN);
            self.dir_high[2] = d;
            for (ax, (m, pin)) in [(c, X_STEP_PIN), (a, Y_STEP_PIN), (c, Z_STEP_PIN)]
                .into_iter()
                .enumerate()
            {
                let prev = self.step_hi[ax];
                let mut lvl = prev;
                Self::apply(&mut lvl, m, pin);
                if lvl && !prev {
                    self.edges[ax] += if self.dir_high[ax] { 1 } else { -1 };
                }
                self.step_hi[ax] = lvl;
            }
        }
    }
}

/// Step-engine HIL: 4 kHz frames -> PBSC decode -> TMC2209 MSCNT.
pub struct StepRig {
    pub dds: PersistentStepDdsState,
    pub dec: PbscDecoder,
    pub tmc_x: VirtualTmc2209,
    pub frames: u32,
    pub frame_counts: [i32; 3],
    pub min_frame_steps: i32,
    pub max_frame_steps: i32,
    pub claimed_steps_x: i32,
}

impl StepRig {
    pub fn new() -> Self {
        Self {
            dds: PersistentStepDdsState::new(),
            dec: PbscDecoder::default(),
            tmc_x: VirtualTmc2209::new(),
            frames: 0,
            frame_counts: [0; 3],
            min_frame_steps: i32::MAX,
            max_frame_steps: 0,
            claimed_steps_x: 0,
        }
    }
    /// Runs `n_frames` 250 µs frames at X velocity `v_mms` (signed). Returns pin-decoded X steps.
    pub fn run_x(&mut self, v_mms: f32, n_frames: u32) -> i32 {
        let q16 = (v_mms * STEPS_PER_MM * 250.0e-6 * 65536.0) as i32;
        let start = self.dec.edges[0];
        for _ in 0..n_frames {
            let f = self.dds.encode_frame_from_q16_velocity([q16, 0, 0, 0]);
            let before = self.dec.edges[0];
            self.dec.feed(&f);
            let d = self.dec.edges[0] - before;
            self.tmc_x.apply_steps(d);
            self.claimed_steps_x += f.step_counts[0] as i32;
            let a = d.abs();
            self.min_frame_steps = self.min_frame_steps.min(a);
            self.max_frame_steps = self.max_frame_steps.max(a);
            self.frames += 1;
        }
        self.dec.edges[0] - start
    }
    /// Read MSCNT through the *real* firmware UART path.
    pub fn read_mscnt(&mut self) -> Result<u16, Tmc2209Error> {
        read_mscnt_phase(&mut self.tmc_x, 0)
    }
}

impl Default for StepRig {
    fn default() -> Self {
        Self::new()
    }
}

/// 110 W bed (PB9 PWM) with PI controller; C and R are emulator assumptions.
pub struct BedPlant {
    pub temp_c: f32,
    pub integ: f32,
    pub power_w: f32,
}
impl BedPlant {
    pub const fn new() -> Self {
        Self {
            temp_c: 25.0,
            integ: 0.0,
            power_w: 0.0,
        }
    }
    pub fn step(&mut self, target_c: f32, dt: f32) {
        let e = target_c - self.temp_c;
        self.integ = (self.integ + e * dt * 0.05).clamp(0.0, 110.0);
        self.power_w = (12.0 * e + self.integ).clamp(0.0, 110.0);
        let (c, r) = (420.0f32, 0.5f32);
        self.temp_c += (self.power_w - (self.temp_c - 25.0) / r) / c * dt;
    }
}

impl Default for BedPlant {
    fn default() -> Self {
        Self::new()
    }
}

/// Homing: drive X toward the endstop (X=0 mm) in 4 kHz frames, halt on trigger.
/// Returns (final_position_steps, overshoot_steps_past_trigger).
pub fn home_x(start_mm: f32, v_mms: f32) -> (i32, i32) {
    let mut rig = StepRig::new();
    let start_steps = (start_mm * STEPS_PER_MM) as i32;
    let mut pos = start_steps;
    let q16 = (-v_mms.abs() * STEPS_PER_MM * 250.0e-6 * 65536.0) as i32;
    let mut trig_at = None;
    for _ in 0..200_000 {
        if pos <= 0 && trig_at.is_none() {
            trig_at = Some(pos);
        }
        if trig_at.is_some() {
            break;
        } // endstop IRQ -> flush DMA, no further frames
        let f = rig.dds.encode_frame_from_q16_velocity([q16, 0, 0, 0]);
        let before = rig.dec.edges[0];
        rig.dec.feed(&f);
        pos += rig.dec.edges[0] - before;
    }
    // `trig_at` only decides when the emulated endstop IRQ stops the stream.
    (pos, -(pos.min(0)))
}

/// Strain-gauge probe: descend at 5 mm/s from z0 until contact with warped bed surface.
pub fn bed_surface_mm(x: f32, y: f32) -> f32 {
    let (u, v) = ((x - 110.0) / 110.0, (y - 110.0) / 110.0);
    0.15 * (u * u + v * v) - 0.05 * u + 0.03 // bowl + tilt (assumption)
}
pub fn probe_z(x: f32, y: f32) -> f32 {
    let surf = bed_surface_mm(x, y);
    let mut z = 5.0f32;
    let dz = 5.0 / 4000.0 / 4.0; // per 250 us frame at 5 mm/s => 0.3125 um/frame
    let _ = dz;
    let step = 5.0 * 250.0e-6;
    while z > surf {
        z -= step;
        // load cell trigger: contact force ~ k * penetration > threshold (0.2 um) => triggers on first contact
        if z - surf < 0.0002 {
            break;
        }
    }
    z
}
pub fn probe_mesh_5x5() -> BedMeshGrid<5> {
    let mut z = [[0.0f32; 5]; 5];
    for (i, row) in z.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = probe_z(i as f32 * 55.0, j as f32 * 55.0);
        }
    }
    BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, z)
}
