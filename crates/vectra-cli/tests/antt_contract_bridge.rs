//! AnTT↔Rust contract bridge + formal-suite hygiene gate.
//!
//! The `antt/` formal verification suite (AnTT, migrated from `lean/`) pins
//! contract constants that must match the Rust implementations. This test
//! statically parses the `.antt` sources and asserts:
//!
//! 1. every `.antt` module file is exported from `Lib.antt`, and vice versa
//! 2. no `sorry`/`admit`/`axiom`/hole (`{! … !}`) markers in the sources
//! 3. the `.vir` container constants in `SlicerExport.antt` equal the
//!    `tessera-export` constants and record sizes
//! 4. the low-memory budget constants in `SlicerLowMem.antt` equal the
//!    `tessera-slicer`/`vectra-cli` constants
//! 5. the `ContractDump.antt` pins equal the Rust values
//! 6. when an `antt` binary is available (`ANTT_BIN` or `PATH`), `antt check
//!    --no-cache antt/src` exits 0 and logs no error, warning or info
//!    diagnostics; otherwise the test skips with a loud message (the same
//!    semantics as `lean_contract_bridge.rs`: gate-less hosts stay green)
//!
//! Editing a constant on one side only fails here: that is the drift alarm.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use tessera_export::vir_container::{
    VIR_FOOTER_SIZE, VIR_HEADER_SIZE, VIR_LAYER_ENTRY_SIZE, VIR_PACKET_BLOCK_HEADER_SIZE,
    VIR_PACKET_PAYLOAD_SIZE,
};
use tessera_export::{VirFileHeader64, VirLayerIndexEntry64, VirSegmentPacket128};
use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
use tessera_slicer::lean_profile::WorkOp;
use tessera_slicer::lowmem::{
    LOWMEM_INGEST_CHUNK_BYTES, LOWMEM_MAX_HEAP_BYTES, LOWMEM_OUT_BUF_BYTES,
};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn antt_dir() -> PathBuf {
    repo_root().join("antt").join("src")
}

/// Parses `abbrev pub name : ℕ` constant definitions from an `.antt` file.
/// Both the two-line form (`abbrev pub n : ℕ` / `n = 42`) and the single-line
/// form (`abbrev pub n : ℕ = 42`) are recognised; only plain numeral values
/// are collected (compound expressions are left to the pin checks).
fn parse_antt_constants(text: &str) -> BTreeMap<String, u64> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if let Some(rest) = line
            .strip_prefix("abbrev pub ")
            .and_then(|l| l.strip_suffix(" : ℕ"))
        {
            let name = rest.trim();
            if i + 1 < lines.len() {
                let next = lines[i + 1].trim();
                if let Some(value) = next
                    .strip_prefix(name)
                    .and_then(|v| v.trim_start().strip_prefix('='))
                    .map(str::trim)
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    out.insert(name.to_string(), value);
                    i += 2;
                    continue;
                }
            }
        }
        if let Some(rest) = line
            .strip_prefix("abbrev pub ")
            .and_then(|l| l.split_once(" : ℕ = "))
        {
            if let Ok(value) = rest.1.trim().parse::<u64>() {
                out.insert(rest.0.trim().to_string(), value);
            }
        }
        i += 1;
    }
    out
}

/// Parses `pub pin_name : const_name ≡ VALUE` pins from `ContractDump.antt`.
fn parse_antt_pins(text: &str) -> BTreeMap<String, (String, u64)> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("pub pin_") else {
            continue;
        };
        let Some((pin, tail)) = rest.split_once(" : ") else {
            continue;
        };
        let Some((constant, value)) = tail.split_once(" ≡ ") else {
            continue;
        };
        if let Ok(value) = value.trim().parse::<u64>() {
            out.insert(
                format!("pin_{pin}"),
                (constant.trim().to_string(), value),
            );
        }
    }
    out
}

#[test]
fn antt_lib_exports_match_files_on_disk() {
    let dir = antt_dir();
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .trim_end_matches(".antt")
                .to_string()
        })
        .filter(|n| n != "Lib")
        .collect();
    files.sort();

    let lib = std::fs::read_to_string(dir.join("Lib.antt")).unwrap();
    let mut exports: Vec<String> = lib
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub mod ").map(str::to_string))
        .collect();
    exports.sort();

    assert_eq!(
        files, exports,
        "antt/src module files and Lib.antt `pub mod` exports must match exactly"
    );
}

#[test]
fn antt_sources_have_no_holes_sorries_or_axioms() {
    let dir = antt_dir();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("antt") {
            continue;
        }
        for (lineno, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            let code = line.split("--").next().unwrap_or("");
            for bad in ["sorry", "admit", "axiom", "{!", "!}"] {
                assert!(
                    !code.contains(bad),
                    "{}: '{}' marker found in AnTT source (line {})",
                    path.display(),
                    bad,
                    lineno + 1
                );
            }
        }
    }
}

#[test]
fn antt_export_constants_match_rust() {
    let text = std::fs::read_to_string(antt_dir().join("SlicerExport.antt")).unwrap();
    let c = parse_antt_constants(&text);
    let get = |name: &str| {
        *c.get(name)
            .unwrap_or_else(|| panic!("SlicerExport.antt is missing constant {name}"))
    };
    assert_eq!(get("vir_packet_payload_size"), VIR_PACKET_PAYLOAD_SIZE as u64);
    assert_eq!(
        get("vir_packet_block_header_size"),
        VIR_PACKET_BLOCK_HEADER_SIZE as u64
    );
    assert_eq!(get("vir_indexed_header_size"), VIR_HEADER_SIZE as u64);
    assert_eq!(
        get("vir_indexed_layer_entry_size"),
        VIR_LAYER_ENTRY_SIZE as u64
    );
    assert_eq!(get("vir_footer_size"), VIR_FOOTER_SIZE as u64);
    assert_eq!(
        get("vir_stream_header_size"),
        core::mem::size_of::<VirFileHeader64>() as u64
    );
    assert_eq!(
        get("vir_stream_packet_size"),
        core::mem::size_of::<VirSegmentPacket128>() as u64
    );
    assert_eq!(
        get("vir_stream_layer_entry_size"),
        core::mem::size_of::<VirLayerIndexEntry64>() as u64
    );
    // The packet payload width is the serialized packet record itself.
    assert_eq!(
        get("vir_packet_payload_size"),
        core::mem::size_of::<VectraIrQuinticSplinePacket>() as u64
    );
}

#[test]
fn antt_lowmem_constants_match_rust() {
    let text = std::fs::read_to_string(antt_dir().join("SlicerLowMem.antt")).unwrap();
    let c = parse_antt_constants(&text);
    let get = |name: &str| {
        *c.get(name)
            .unwrap_or_else(|| panic!("SlicerLowMem.antt is missing constant {name}"))
    };
    assert_eq!(get("lowmem_max_heap"), LOWMEM_MAX_HEAP_BYTES as u64);
    assert_eq!(get("lowmem_out_buf"), LOWMEM_OUT_BUF_BYTES as u64);
    assert_eq!(get("lowmem_ingest_chunk"), LOWMEM_INGEST_CHUNK_BYTES as u64);
    assert_eq!(
        get("mesh_stream_chunk"),
        vectra_cli::MESH_STREAM_CHUNK_BYTES as u64
    );
    assert_eq!(
        get("tri_bytes"),
        core::mem::size_of::<QuantizedTriangleMicron>() as u64
    );
    assert_eq!(
        get("packet_bytes"),
        core::mem::size_of::<VectraIrQuinticSplinePacket>() as u64
    );
}

#[test]
fn antt_contract_dump_pins_match_rust() {
    let text = std::fs::read_to_string(antt_dir().join("ContractDump.antt")).unwrap();
    let pins = parse_antt_pins(&text);
    let get = |name: &str| {
        pins.get(name)
            .unwrap_or_else(|| panic!("ContractDump.antt is missing pin {name}"))
    };
    assert_eq!(get("pin_vir_payload").1, VIR_PACKET_PAYLOAD_SIZE as u64);
    assert_eq!(get("pin_vir_header").1, VIR_HEADER_SIZE as u64);
    assert_eq!(get("pin_vir_layer_entry").1, VIR_LAYER_ENTRY_SIZE as u64);
    assert_eq!(get("pin_vir_footer").1, VIR_FOOTER_SIZE as u64);
    assert_eq!(
        get("pin_workop_size_bytes").1,
        core::mem::size_of::<WorkOp>() as u64
    );
    // Spec-level hardware constants (no Rust const; pinned to the documented
    // AD5M values: 4 µm centre-line tolerance, 12.5 µm 1/16-microstep,
    // 0.42 mm default outer wall width).
    assert_eq!(get("pin_centre_line_tol_nm").1, 4_000);
    assert_eq!(get("pin_ad5m_microstep_nm").1, 12_500);
    assert_eq!(get("pin_outer_wall_width_nm").1, 420_000);
}

fn find_antt_bin() -> Option<PathBuf> {
    if let Ok(bin) = std::env::var("ANTT_BIN") {
        let p = PathBuf::from(bin);
        if p.is_file() {
            return Some(p);
        }
    }
    if Command::new("antt").arg("--version").output().is_ok() {
        return Some(PathBuf::from("antt"));
    }
    None
}

#[test]
fn antt_check_is_clean_when_tool_available() {
    let Some(antt) = find_antt_bin() else {
        eprintln!(
            "SKIP: antt_check_is_clean_when_tool_available — no antt binary found \
             (set ANTT_BIN or put antt on PATH); the AnTT suite was NOT re-checked. \
             Build it with `cargo build --release -p antt` in anthropics/rattle."
        );
        return;
    };

    // 1. `antt check` exits 0 — the documented verdict channel (0 = accepted) —
    //    and logs no error, warning or info diagnostics.
    let output = Command::new(&antt)
        .args(["check", "--no-cache"])
        .arg(antt_dir())
        .output()
        .expect("failed to run antt check");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "antt check failed (exit {:?}):\n{log}",
        output.status.code()
    );
    for line in log.lines() {
        assert!(
            !line.contains("error:") && !line.contains("warning:") && !line.contains("info:"),
            "antt check logged a diagnostic line: {line}"
        );
    }

    // 2. `antt report` gives the machine-readable verdict: exactly `accepted`
    //    (no axioms, no holes, nothing refused), nothing admitted on trust, no
    //    caught panics, and exactly the project-declared `nat` native
    //    extension (the suite's `Prim.Native.Nat` dependency — `trust.clean`
    //    is false for any project that enables a native extension, by design).
    let output = Command::new(&antt)
        .args(["report", "--no-cache"])
        .arg(antt_dir())
        .output()
        .expect("failed to run antt report");
    assert!(
        output.status.success(),
        "antt report failed (exit {:?}): {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .expect("antt report must emit one JSON document on stdout");
    assert_eq!(
        json["verdict"], "accepted",
        "the AnTT suite must verify with verdict `accepted` (no axioms, no holes)"
    );
    assert_eq!(
        json["trust"]["assumed"],
        serde_json::json!([]),
        "no declaration may be admitted on trust: {json}"
    );
    assert_eq!(
        json["trust"]["native_extensions"],
        serde_json::json!(["nat"]),
        "only the project-declared `nat` native extension may be enabled: {json}"
    );
    assert_eq!(
        json["caught"],
        serde_json::json!([]),
        "no antt panic may be caught during the check: {json}"
    );
    assert_eq!(
        json["sums"]["modules_at_a_limit"],
        serde_json::json!(0),
        "no module may stop at a limit: {json}"
    );
}
