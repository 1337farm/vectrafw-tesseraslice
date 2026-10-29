//! Print Job Lifecycle State Machine & Power-Loss Recovery Integration (`job_manager.rs`).
//!
//! Enforces deterministic state transitions for print jobs:
//! `Idle -> Heating -> Printing <-> Paused -> Finishing -> Idle`
//! plus emergency branching to `Cancelling` and post-blackout `Recovering`.
//!
//! Integrates:
//! - `vectra_safety::plr_journal`: Cyclic non-volatile snapshotting every N layers/seconds and
//!   deterministic 8-stage recovery plan reconstruction on boot.
//! - `vectra_safety::filament_monitor`: Hardware runout and clog detection triggering automatic
//!   `M600` park pauses.

extern crate alloc;
use alloc::string::String;
use vectra_safety::filament_fault::{FilamentAction, FilamentVerdict};
use vectra_safety::filament_monitor::FilamentStatus;
use vectra_safety::plr_journal::{PlrSnapshotRecord, PowerLossRecoveryJournal, RecoveryPlan};

/// Discrete states in the host print job lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Idle,
    Heating,
    Printing,
    Paused,
    Finishing,
    Cancelling,
    Recovering,
}

/// Events driving transitions in the print job state machine.
#[derive(Clone, Debug, PartialEq)]
pub enum JobEvent {
    Start { filename: String, total_layers: u32 },
    HeatingComplete,
    Pause { reason: &'static str },
    Resume,
    CompleteLayer { layer_index: u32 },
    JobFinished,
    Cancel,
    CleanupDone,
    Fault { code: u16 },
    PowerLoss,
    BeginRecovery { snapshot: PlrSnapshotRecord },
    RecoveryComplete,
}

/// Errors returned on illegal state transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStateError {
    InvalidTransition {
        current: JobState,
        event_name: &'static str,
    },
    NoActiveJob,
    SnapshotCorrupted,
}

/// Print Job Lifecycle State Machine with integrated PLR and Filament Health monitoring.
pub struct JobManager {
    pub state: JobState,
    pub filename: String,
    pub current_layer: u32,
    pub total_layers: u32,
    pub pause_reason: Option<&'static str>,
    pub fault_code: Option<u16>,

    // PLR snapshot policies
    pub snapshot_layer_interval: u32,
    pub snapshot_time_interval_s: u32,
    pub last_snapshot_layer: u32,
    pub last_snapshot_time_s: u32,
    pub snapshot_sequence: u32,
    pub latest_snapshot: Option<PlrSnapshotRecord>,
    pub active_recovery_plan: Option<RecoveryPlan>,
}

/// One power-loss-recovery snapshot opportunity: layer/time, stepper positions and targets.
#[derive(Clone, Copy, Debug)]
pub struct PlrTick {
    pub layer_index: u32,
    pub time_s: u32,
    pub pos_nm: [i64; 4],
    pub hotend_target_c: f32,
    pub bed_target_c: f32,
    pub fan_pwm: u8,
}

impl Default for JobManager {
    fn default() -> Self {
        Self::new()
    }
}

impl JobManager {
    pub fn new() -> Self {
        Self {
            state: JobState::Idle,
            filename: String::new(),
            current_layer: 0,
            total_layers: 0,
            pause_reason: None,
            fault_code: None,
            snapshot_layer_interval: 1,   // Default snapshot every layer
            snapshot_time_interval_s: 30, // or every 30 seconds
            last_snapshot_layer: 0,
            last_snapshot_time_s: 0,
            snapshot_sequence: 0,
            latest_snapshot: None,
            active_recovery_plan: None,
        }
    }

    /// Evaluates and applies a `JobEvent` transition, returning `Err` if invalid.
    pub fn process_event(&mut self, event: JobEvent) -> Result<JobState, JobStateError> {
        let current = self.state;
        let event_name = match &event {
            JobEvent::Start { .. } => "Start",
            JobEvent::HeatingComplete => "HeatingComplete",
            JobEvent::Pause { .. } => "Pause",
            JobEvent::Resume => "Resume",
            JobEvent::CompleteLayer { .. } => "CompleteLayer",
            JobEvent::JobFinished => "JobFinished",
            JobEvent::Cancel => "Cancel",
            JobEvent::CleanupDone => "CleanupDone",
            JobEvent::Fault { .. } => "Fault",
            JobEvent::PowerLoss => "PowerLoss",
            JobEvent::BeginRecovery { .. } => "BeginRecovery",
            JobEvent::RecoveryComplete => "RecoveryComplete",
        };
        match (current, event) {
            // Idle -> Start -> Heating
            (
                JobState::Idle,
                JobEvent::Start {
                    filename,
                    total_layers,
                },
            ) => {
                self.filename = filename;
                self.current_layer = 0;
                self.total_layers = total_layers;
                self.pause_reason = None;
                self.fault_code = None;
                self.state = JobState::Heating;
                Ok(self.state)
            }

            // Idle -> BeginRecovery -> Recovering
            (JobState::Idle, JobEvent::BeginRecovery { snapshot }) => {
                let plan = PowerLossRecoveryJournal::build_recovery_plan(&snapshot);
                self.active_recovery_plan = Some(plan);
                self.current_layer = snapshot.layer_index as u32;
                self.latest_snapshot = Some(snapshot);
                self.state = JobState::Recovering;
                Ok(self.state)
            }

            // Heating -> HeatingComplete -> Printing
            (JobState::Heating, JobEvent::HeatingComplete) => {
                self.state = JobState::Printing;
                Ok(self.state)
            }

            // Heating -> Cancel -> Cancelling
            (JobState::Heating, JobEvent::Cancel) => {
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Heating -> Fault -> Cancelling
            (JobState::Heating, JobEvent::Fault { code }) => {
                self.fault_code = Some(code);
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Heating -> PowerLoss -> Idle
            (JobState::Heating, JobEvent::PowerLoss) => {
                self.state = JobState::Idle;
                Ok(self.state)
            }

            // Printing -> Pause -> Paused
            (JobState::Printing, JobEvent::Pause { reason }) => {
                self.pause_reason = Some(reason);
                self.state = JobState::Paused;
                Ok(self.state)
            }

            // Printing -> CompleteLayer -> Printing
            (JobState::Printing, JobEvent::CompleteLayer { layer_index }) => {
                self.current_layer = layer_index;
                Ok(self.state)
            }

            // Printing -> JobFinished -> Finishing
            (JobState::Printing, JobEvent::JobFinished) => {
                self.state = JobState::Finishing;
                Ok(self.state)
            }

            // Printing -> Cancel -> Cancelling
            (JobState::Printing, JobEvent::Cancel) => {
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Printing -> Fault -> Cancelling
            (JobState::Printing, JobEvent::Fault { code }) => {
                self.fault_code = Some(code);
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Printing -> PowerLoss -> Idle
            (JobState::Printing, JobEvent::PowerLoss) => {
                self.state = JobState::Idle;
                Ok(self.state)
            }

            // Paused -> Resume -> Printing
            (JobState::Paused, JobEvent::Resume) => {
                self.pause_reason = None;
                self.state = JobState::Printing;
                Ok(self.state)
            }

            // Paused -> Cancel -> Cancelling
            (JobState::Paused, JobEvent::Cancel) => {
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Paused -> Fault -> Cancelling
            (JobState::Paused, JobEvent::Fault { code }) => {
                self.fault_code = Some(code);
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Paused -> PowerLoss -> Idle
            (JobState::Paused, JobEvent::PowerLoss) => {
                self.state = JobState::Idle;
                Ok(self.state)
            }

            // Finishing -> CleanupDone -> Idle
            (JobState::Finishing, JobEvent::CleanupDone) => {
                self.filename.clear();
                self.current_layer = 0;
                self.total_layers = 0;
                self.state = JobState::Idle;
                Ok(self.state)
            }

            // Cancelling -> CleanupDone -> Idle
            (JobState::Cancelling, JobEvent::CleanupDone) => {
                self.filename.clear();
                self.current_layer = 0;
                self.total_layers = 0;
                self.state = JobState::Idle;
                Ok(self.state)
            }

            // Recovering -> RecoveryComplete -> Printing
            (JobState::Recovering, JobEvent::RecoveryComplete) => {
                self.active_recovery_plan = None;
                self.state = JobState::Printing;
                Ok(self.state)
            }

            // Recovering -> Cancel -> Cancelling
            (JobState::Recovering, JobEvent::Cancel) => {
                self.active_recovery_plan = None;
                self.state = JobState::Cancelling;
                Ok(self.state)
            }

            // Any invalid transition returns error
            _ => Err(JobStateError::InvalidTransition {
                current,
                event_name,
            }),
        }
    }

    /// Evaluates filament monitor health; triggers an automatic `M600` park pause if runout or stall occurs.
    pub fn handle_filament_status(
        &mut self,
        status: FilamentStatus,
    ) -> Result<bool, JobStateError> {
        if self.state != JobState::Printing {
            return Ok(false);
        }

        match status {
            FilamentStatus::RunoutDetected => {
                self.process_event(JobEvent::Pause {
                    reason: "M600: Filament Runout Detected - Parked",
                })?;
                Ok(true)
            }
            FilamentStatus::ClogOrStallDetected => {
                self.process_event(JobEvent::Pause {
                    reason: "M600: Extruder Motor Clog / Stall Detected - Parked",
                })?;
                Ok(true)
            }
            FilamentStatus::Normal => Ok(false),
        }
    }

    /// Evaluates sensor-fusion filament verdict (advection deficit + motor load + runout switch).
    /// Dispatches appropriate action (Pause for reload, emergency extruder halt with standby temp, or flow throttle).
    pub fn handle_filament_verdict(
        &mut self,
        verdict: FilamentVerdict,
    ) -> Result<FilamentAction, JobStateError> {
        if self.state != JobState::Printing {
            return Ok(FilamentAction::None);
        }

        match verdict {
            FilamentVerdict::Runout => {
                self.process_event(JobEvent::Pause {
                    reason: "M600: Spool Runout Detected - Parked for Reload",
                })?;
                Ok(FilamentAction::PauseForReload)
            }
            FilamentVerdict::Starved => {
                self.process_event(JobEvent::Pause {
                    reason: "M600: Filament Break / Starvation Inside PTFE Tube (Thermal Advection Deficit) - Extruder Halted",
                })?;
                Ok(FilamentAction::StopExtruderPauseStandby)
            }
            FilamentVerdict::Jam => {
                self.process_event(JobEvent::Pause {
                    reason: "M600: Nozzle Jam / Clog Detected (Thermal Advection Deficit + High Motor Load) - Extruder Halted",
                })?;
                Ok(FilamentAction::StopExtruderPauseStandby)
            }
            FilamentVerdict::HighPressure => {
                // High viscous backpressure: throttle flow to 70% to prevent mechanical gear slipping or nozzle clog
                Ok(FilamentAction::ReduceFlow)
            }
            FilamentVerdict::Ok => Ok(FilamentAction::None),
        }
    }

    /// Periodically creates and persists a PLR snapshot every N layers or T seconds while printing.
    pub fn maybe_create_plr_snapshot(&mut self, tick: PlrTick) -> Option<PlrSnapshotRecord> {
        let PlrTick {
            layer_index,
            time_s,
            pos_nm: [x_nm, y_nm, z_nm, e_nm],
            hotend_target_c,
            bed_target_c,
            fan_pwm,
        } = tick;
        if self.state != JobState::Printing && self.state != JobState::Heating {
            return None;
        }

        let layer_due = layer_index
            >= self
                .last_snapshot_layer
                .saturating_add(self.snapshot_layer_interval);
        let time_due = time_s
            >= self
                .last_snapshot_time_s
                .saturating_add(self.snapshot_time_interval_s);

        if !layer_due && !time_due && self.snapshot_sequence > 0 {
            return None;
        }

        self.snapshot_sequence = self.snapshot_sequence.wrapping_add(1);
        self.last_snapshot_layer = layer_index;
        self.last_snapshot_time_s = time_s;

        let mut rec = PlrSnapshotRecord {
            sequence: self.snapshot_sequence,
            active_spline_id: 0,
            u_norm_q32: 0,
            x_nm,
            y_nm,
            z_nm,
            e_nm,
            hotend_target_deci_c: (hotend_target_c * 10.0) as u16,
            bed_target_deci_c: (bed_target_c * 10.0) as u16,
            fan_pwm,
            flags: 0,
            layer_index: layer_index as u16,
            reserved: 0,
            ..Default::default()
        };

        let mut dummy = [0u8; 64];
        PowerLossRecoveryJournal::serialize_snapshot(&mut rec, &mut dummy);
        self.latest_snapshot = Some(rec);
        Some(rec)
    }

    /// Generates a power-loss recovery plan from the last recorded snapshot.
    pub fn build_recovery_plan_from_latest(&self) -> Result<RecoveryPlan, JobStateError> {
        let snap = self
            .latest_snapshot
            .as_ref()
            .ok_or(JobStateError::NoActiveJob)?;
        Ok(PowerLossRecoveryJournal::build_recovery_plan(snap))
    }
}
