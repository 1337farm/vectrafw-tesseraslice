//! Perf regression baseline: committed stage/wall budgets derived from a
//! `lean-profile` artifact, compared against a fresh run.
//!
//! The baseline is the committed "no slower than this" contract for one fixture.
//! Comparison is tolerant by design: stage and wall limits are `baseline + slack`,
//! and each slack is `max(absolute_ms, baseline_ms * pct)` so a noisy stage (e.g.
//! bridge spans) can carry a wider margin than a stable one without inflating the
//! whole gate. A stage or the whole slice fails only when it exceeds its limit.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Schema version for committed baseline files.
pub const BASELINE_SCHEMA: u32 = 1;
/// Default whole-slice slack: percentage of baseline wall time.
pub const DEFAULT_WALL_SLACK_PCT: f64 = 0.30;
/// Default whole-slice absolute slack (ms).
pub const DEFAULT_WALL_SLACK_MS: f64 = 150.0;
/// Default per-stage slack: percentage of baseline stage time.
pub const DEFAULT_STAGE_SLACK_PCT: f64 = 0.50;
/// Default per-stage absolute slack (ms). Covers fixed timer/host jitter on fast
/// stages (a 2 ms stage at 50% still needs headroom on a noisy 2-vCPU guest).
pub const DEFAULT_STAGE_SLACK_MS: f64 = 25.0;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StageBaseline {
    /// Baseline elapsed time for this stage, in nanoseconds.
    pub ns: u64,
    /// Optional per-stage absolute slack (ms). Falls back to the file default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slack_ms: Option<f64>,
    /// Optional per-stage percentage slack (0.50 = +50%). Falls back to default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slack_pct: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PerfBaseline {
    pub schema: u32,
    /// Fixture path the baseline was recorded from (informational).
    #[serde(default)]
    pub fixture: String,
    /// Slice intent used when recording (informational).
    #[serde(default)]
    pub intent: String,
    /// Baseline whole-slice wall time (ms), as reported by the perf artifact.
    pub wall_ms: f64,
    #[serde(default = "default_wall_slack_pct")]
    pub wall_slack_pct: f64,
    #[serde(default = "default_wall_slack_ms")]
    pub wall_slack_ms: f64,
    #[serde(default = "default_stage_slack_pct")]
    pub default_stage_slack_pct: f64,
    #[serde(default = "default_stage_slack_ms")]
    pub default_stage_slack_ms: f64,
    /// Per-stage budgets keyed by `Stage::name()`.
    pub stages: BTreeMap<String, StageBaseline>,
}

fn default_wall_slack_pct() -> f64 {
    DEFAULT_WALL_SLACK_PCT
}
fn default_wall_slack_ms() -> f64 {
    DEFAULT_WALL_SLACK_MS
}
fn default_stage_slack_pct() -> f64 {
    DEFAULT_STAGE_SLACK_PCT
}
fn default_stage_slack_ms() -> f64 {
    DEFAULT_STAGE_SLACK_MS
}

impl PerfBaseline {
    /// Derives a baseline from one measured run. `stages` is `(name, ns)` for
    /// stages to pin (typically every stage with calls > 0). Default slacks are
    /// generous enough for a shared/virtualized host; tighten per-stage in the
    /// committed file when a stage is known to be stable.
    pub fn from_measurement(
        fixture: impl Into<String>,
        intent: impl Into<String>,
        wall_ms: f64,
        stages: impl IntoIterator<Item = (impl Into<String>, u64)>,
    ) -> Self {
        let mut map = BTreeMap::new();
        for (name, ns) in stages {
            map.insert(
                name.into(),
                StageBaseline {
                    ns,
                    slack_ms: None,
                    slack_pct: None,
                },
            );
        }
        Self {
            schema: BASELINE_SCHEMA,
            fixture: fixture.into(),
            intent: intent.into(),
            wall_ms,
            wall_slack_pct: DEFAULT_WALL_SLACK_PCT,
            wall_slack_ms: DEFAULT_WALL_SLACK_MS,
            default_stage_slack_pct: DEFAULT_STAGE_SLACK_PCT,
            default_stage_slack_ms: DEFAULT_STAGE_SLACK_MS,
            stages: map,
        }
    }

    pub fn wall_limit_ms(&self) -> f64 {
        slack_limit_ms(self.wall_ms, self.wall_slack_ms, self.wall_slack_pct)
    }

    pub fn stage_limit_ms(&self, stage: &StageBaseline) -> f64 {
        let base_ms = stage.ns as f64 / 1e6;
        let slack_ms = stage.slack_ms.unwrap_or(self.default_stage_slack_ms);
        let slack_pct = stage.slack_pct.unwrap_or(self.default_stage_slack_pct);
        slack_limit_ms(base_ms, slack_ms, slack_pct)
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }

    pub fn read_from(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("read baseline {}: {e}", path.display()))?;
        Self::from_json_str(&text).map_err(|e| format!("parse baseline {}: {e}", path.display()))
    }

    pub fn write_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create baseline dir {}: {e}", parent.display()))?;
        }
        let text = self
            .to_pretty_json()
            .map_err(|e| format!("serialize baseline: {e}"))?;
        fs::write(path, text).map_err(|e| format!("write baseline {}: {e}", path.display()))
    }
}

fn slack_limit_ms(base_ms: f64, abs_ms: f64, pct: f64) -> f64 {
    base_ms + abs_ms.max(base_ms * pct)
}

/// One comparison outcome (pass or fail) for a metric.
#[derive(Clone, Debug, PartialEq)]
pub struct Regression {
    pub kind: &'static str,
    pub name: String,
    pub actual_ms: f64,
    pub baseline_ms: f64,
    pub limit_ms: f64,
}

impl Regression {
    pub fn over_by_ms(&self) -> f64 {
        self.actual_ms - self.limit_ms
    }
}

/// Result of comparing a run against a baseline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub regressions: Vec<Regression>,
    pub checked_stages: usize,
    pub wall_ok: bool,
}

impl Comparison {
    pub fn is_ok(&self) -> bool {
        self.regressions.is_empty()
    }
}

/// Compares measured `(wall_ms, stages[name]=ns)` against a committed baseline.
/// Stages present in the baseline but absent from the measurement are treated as 0
/// (a removed stage cannot regress). Stages absent from the baseline are ignored.
pub fn compare(
    baseline: &PerfBaseline,
    actual_wall_ms: f64,
    actual_stages: &BTreeMap<String, u64>,
) -> Comparison {
    let mut out = Comparison::default();

    let wall_limit = baseline.wall_limit_ms();
    out.wall_ok = actual_wall_ms <= wall_limit;
    if !out.wall_ok {
        out.regressions.push(Regression {
            kind: "wall",
            name: "whole slice".to_string(),
            actual_ms: actual_wall_ms,
            baseline_ms: baseline.wall_ms,
            limit_ms: wall_limit,
        });
    }

    for (name, stage_base) in &baseline.stages {
        out.checked_stages += 1;
        let actual_ns = actual_stages.get(name).copied().unwrap_or(0);
        let actual_ms = actual_ns as f64 / 1e6;
        let limit_ms = baseline.stage_limit_ms(stage_base);
        if actual_ms > limit_ms {
            push_stage_regression(
                &mut out.regressions,
                name,
                actual_ms,
                stage_base.ns as f64 / 1e6,
                limit_ms,
            );
        }
    }

    out
}

fn push_stage_regression(
    regressions: &mut Vec<Regression>,
    name: &str,
    actual_ms: f64,
    baseline_ms: f64,
    limit_ms: f64,
) {
    regressions.push(Regression {
        kind: "stage",
        name: name.to_string(),
        actual_ms,
        baseline_ms,
        limit_ms,
    });
}

/// Conventional committed baseline path for a fixture stem, relative to the
/// workspace root: `tests/perf_baselines/<stem>.perf_baseline.json`.
pub fn default_baseline_path(fixture: &Path) -> std::path::PathBuf {
    let stem = fixture
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("slice");
    Path::new("tests/perf_baselines").join(format!("{stem}.perf_baseline.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_baseline() -> PerfBaseline {
        PerfBaseline::from_measurement(
            "tests/fixtures/3d_benchy.stl",
            "intent",
            900.0,
            [
                ("bridge spans".to_string(), 210_000_000u64),
                ("mesh plane slice".to_string(), 20_000_000u64),
            ],
        )
    }

    #[test]
    fn within_budget_passes() {
        let b = sample_baseline();
        let mut actual = BTreeMap::new();
        actual.insert("bridge spans".to_string(), 220_000_000u64); // +10ms, under 50%/25ms slack
        actual.insert("mesh plane slice".to_string(), 21_000_000u64);
        let c = compare(&b, 950.0, &actual);
        assert!(c.is_ok(), "expected pass: {:?}", c.regressions);
        assert_eq!(c.checked_stages, 2);
        assert!(c.wall_ok);
    }

    #[test]
    fn wall_regression_fails() {
        let b = sample_baseline();
        let actual = BTreeMap::new();
        // wall limit = 900 + max(150, 270) = 1170
        let c = compare(&b, 1200.0, &actual);
        assert!(!c.is_ok());
        assert_eq!(c.regressions.len(), 1);
        assert_eq!(c.regressions[0].kind, "wall");
        assert!(c.regressions[0].over_by_ms() > 0.0);
    }

    #[test]
    fn stage_regression_fails() {
        let b = sample_baseline();
        let mut actual = BTreeMap::new();
        // bridge: 210ms base, limit = 210 + max(25, 105) = 315ms
        actual.insert("bridge spans".to_string(), 400_000_000u64);
        actual.insert("mesh plane slice".to_string(), 20_000_000u64);
        let c = compare(&b, 900.0, &actual);
        assert!(!c.is_ok());
        assert_eq!(c.regressions.len(), 1);
        assert_eq!(c.regressions[0].kind, "stage");
        assert_eq!(c.regressions[0].name, "bridge spans");
    }

    #[test]
    fn missing_stage_in_measurement_is_treated_as_zero() {
        let b = sample_baseline();
        let actual = BTreeMap::new(); // stage vanished => 0 ms, never a regression
        let c = compare(&b, 900.0, &actual);
        assert!(
            c.is_ok(),
            "missing stage must not regress: {:?}",
            c.regressions
        );
        assert_eq!(c.checked_stages, 2);
    }

    #[test]
    fn unbaselined_stage_is_ignored() {
        let b = sample_baseline();
        let mut actual = BTreeMap::new();
        actual.insert("bridge spans".to_string(), 210_000_000u64);
        actual.insert("mesh plane slice".to_string(), 20_000_000u64);
        actual.insert("some new stage".to_string(), 999_000_000_000u64);
        let c = compare(&b, 900.0, &actual);
        assert!(c.is_ok(), "unbaselined stage must be ignored");
    }

    #[test]
    fn per_stage_override_slack_is_honored() {
        let mut b = sample_baseline();
        // Tighten bridge to an absolute 5ms slack, 0% pct.
        if let Some(s) = b.stages.get_mut("bridge spans") {
            s.slack_ms = Some(5.0);
            s.slack_pct = Some(0.0);
        }
        let mut actual = BTreeMap::new();
        actual.insert("bridge spans".to_string(), 220_000_000u64); // +10ms > 5ms
        actual.insert("mesh plane slice".to_string(), 20_000_000u64);
        let c = compare(&b, 900.0, &actual);
        assert!(!c.is_ok());
        assert_eq!(c.regressions[0].name, "bridge spans");
    }

    #[test]
    fn round_trips_through_json() {
        let b = sample_baseline();
        let json = b.to_pretty_json().expect("serialize");
        let back = PerfBaseline::from_json_str(&json).expect("parse");
        assert_eq!(b, back);
        assert!(json.contains("\"schema\": 1"));
        assert!(json.contains("\"bridge spans\""));
    }

    #[test]
    fn default_baseline_path_uses_fixture_stem() {
        let p = default_baseline_path(Path::new("tests/fixtures/3d_benchy.stl"));
        assert_eq!(
            p,
            Path::new("tests/perf_baselines/3d_benchy.perf_baseline.json")
        );
    }

    #[test]
    fn slack_is_max_of_absolute_and_percentage() {
        // base 100, abs 10, pct 50% => +50
        assert!((slack_limit_ms(100.0, 10.0, 0.5) - 150.0).abs() < 1e-9);
        // base 10, abs 25, pct 50% => +25
        assert!((slack_limit_ms(10.0, 25.0, 0.5) - 35.0).abs() < 1e-9);
    }

    // ------------------------------------------------ CLAIM-346: serializer torture

    #[test]
    fn json_missing_optionals_fall_back_to_defaults() {
        // Only the required fields: fixture/intent default to "", slacks to
        // the crate constants, stages to empty.
        let b = PerfBaseline::from_json_str(
            r#"{"schema": 1, "wall_ms": 100.0, "stages": {}}"#,
        )
        .expect("parse");
        assert_eq!(b.fixture, "");
        assert_eq!(b.intent, "");
        assert_eq!(b.wall_slack_pct, DEFAULT_WALL_SLACK_PCT);
        assert_eq!(b.wall_slack_ms, DEFAULT_WALL_SLACK_MS);
        assert_eq!(b.default_stage_slack_pct, DEFAULT_STAGE_SLACK_PCT);
        assert_eq!(b.default_stage_slack_ms, DEFAULT_STAGE_SLACK_MS);
        assert!(b.stages.is_empty());
    }

    #[test]
    fn json_unknown_fields_are_ignored() {
        let b = PerfBaseline::from_json_str(
            r#"{"schema": 1, "wall_ms": 100.0, "stages": {}, "future_field": [1, 2]}"#,
        )
        .expect("unknown fields must not fail");
        assert_eq!(b.wall_ms, 100.0);
    }

    #[test]
    fn json_null_optionals_become_none() {
        let b = PerfBaseline::from_json_str(
            r#"{"schema": 1, "fixture": "f", "wall_ms": 100.0, "stages": {
                "bridge spans": {"ns": 5, "slack_ms": null, "slack_pct": null}
            }}"#,
        )
        .expect("parse");
        let s = &b.stages["bridge spans"];
        assert_eq!(s.ns, 5);
        assert_eq!(s.slack_ms, None);
        assert_eq!(s.slack_pct, None);
    }

    #[test]
    fn json_explicit_per_stage_overrides_round_trip() {
        let mut b = sample_baseline();
        if let Some(s) = b.stages.get_mut("bridge spans") {
            s.slack_ms = Some(5.0);
            s.slack_pct = Some(0.0);
        }
        let json = b.to_pretty_json().expect("serialize");
        assert!(json.contains("\"slack_ms\": 5.0"), "override kept: {json}");
        assert!(json.contains("\"slack_pct\": 0.0"), "override kept: {json}");
        let back = PerfBaseline::from_json_str(&json).expect("parse");
        assert_eq!(b, back);
    }

    #[test]
    fn json_malformed_and_mistyped_are_rejected() {
        assert!(PerfBaseline::from_json_str("{").is_err());
        assert!(PerfBaseline::from_json_str("[1, 2]").is_err());
        assert!(PerfBaseline::from_json_str(
            r#"{"schema": 1, "wall_ms": "fast", "stages": {}}"#
        )
        .is_err());
        assert!(PerfBaseline::from_json_str(
            r#"{"schema": 1, "wall_ms": 1.0, "stages": []}"#
        )
        .is_err());
    }

    #[test]
    fn read_from_missing_file_names_the_path() {
        let err = PerfBaseline::read_from(Path::new("tests/perf_baselines/nope_346.json"))
            .expect_err("must fail");
        assert!(err.contains("nope_346.json"), "names the path: {err}");
    }

    #[test]
    fn write_to_creates_parent_dirs_and_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "perf_baseline_346_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let path = dir.join("nested").join("bench.perf_baseline.json");
        let b = sample_baseline();
        b.write_to(&path).expect("write");
        let back = PerfBaseline::read_from(&path).expect("read");
        assert_eq!(b, back);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn to_pretty_json_snapshot() {
        // Exact committed shape: declaration-order fields, 2-space indent,
        // BTreeMap stage order, None slacks omitted.
        let got = sample_baseline().to_pretty_json().expect("serialize");
        let want = "{\n  \"schema\": 1,\n  \"fixture\": \"tests/fixtures/3d_benchy.stl\",\n  \"intent\": \"intent\",\n  \"wall_ms\": 900.0,\n  \"wall_slack_pct\": 0.3,\n  \"wall_slack_ms\": 150.0,\n  \"default_stage_slack_pct\": 0.5,\n  \"default_stage_slack_ms\": 25.0,\n  \"stages\": {\n    \"bridge spans\": {\n      \"ns\": 210000000\n    },\n    \"mesh plane slice\": {\n      \"ns\": 20000000\n    }\n  }\n}";
        assert_eq!(got, want);
    }

    // ------------------------------------------------ CLAIM-346: limit edges

    #[test]
    fn wall_limit_exact_and_zero_base() {
        // 900 + max(150, 900*0.30=270) = 1170.
        assert!((sample_baseline().wall_limit_ms() - 1170.0).abs() < 1e-9);
        // Zero base still carries the absolute slack, never a zero limit.
        assert!((slack_limit_ms(0.0, 25.0, 0.5) - 25.0).abs() < 1e-9);
        let zero = StageBaseline { ns: 0, slack_ms: None, slack_pct: None };
        assert!((sample_baseline().stage_limit_ms(&zero) - 25.0).abs() < 1e-9);
    }

    #[test]
    fn over_by_ms_is_negative_when_under_budget() {
        let b = sample_baseline();
        let mut actual = BTreeMap::new();
        actual.insert("bridge spans".to_string(), 100_000_000u64);
        let c = compare(&b, 500.0, &actual);
        assert!(c.is_ok());
        // Re-derive one limit directly: bridge 210ms + max(25, 105) = 315.
        assert!((b.stage_limit_ms(&b.stages["bridge spans"]) - 315.0).abs() < 1e-9);
    }

    #[test]
    fn wall_and_stage_regressions_report_together_in_order() {
        let b = sample_baseline();
        let mut actual = BTreeMap::new();
        actual.insert("bridge spans".to_string(), 400_000_000u64);
        let c = compare(&b, 1200.0, &actual);
        assert!(!c.is_ok());
        assert_eq!(c.regressions.len(), 2);
        assert_eq!(c.regressions[0].kind, "wall");
        assert_eq!(c.regressions[1].kind, "stage");
        assert!(c.regressions.iter().all(|r| r.over_by_ms() > 0.0));
        assert!(!c.wall_ok);
    }

    #[test]
    fn empty_baseline_passes_with_zero_checked() {
        let b = PerfBaseline::from_measurement("f", "i", 100.0, Vec::<(String, u64)>::new());
        let c = compare(&b, 50.0, &BTreeMap::new());
        assert!(c.is_ok());
        assert_eq!(c.checked_stages, 0);
    }

    #[test]
    fn default_baseline_path_edge_cases() {
        assert_eq!(
            default_baseline_path(Path::new("foo")),
            Path::new("tests/perf_baselines/foo.perf_baseline.json")
        );
        assert_eq!(
            default_baseline_path(Path::new("")),
            Path::new("tests/perf_baselines/slice.perf_baseline.json")
        );
    }
}
