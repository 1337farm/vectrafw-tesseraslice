//! F3/F4 tent + arch experiment scaffold — measurement only, no slicing.
//!
//! Validates a tent jot + shallow arch pair via
//! `tessera_slicer::bridge_futures::{TentSpec, ArchSpec, arch_point}`,
//! samples the arch parabola, and prints a straight-vs-arch length proxy.
//! No slicing behavior is modified; this example never touches the pipeline.
//!
//! Usage: `cargo run -p vectra-cli --example tent_arch_audit -- <span_mm> <rise_mm> [jot_dia_mm]`
//!
//! Exit codes: 0 if both specs are valid; 2 on bad args or invalid specs
//! (e.g. rise/span > 0.10).

use tessera_slicer::bridge_futures::{arch_point, ArchSpec, TentSpec};

fn usage() -> ! {
    eprintln!("usage: tent_arch_audit <span_mm> <rise_mm> [jot_dia_mm]");
    std::process::exit(2);
}

fn parse_f64(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let span_s = args.next().unwrap_or_else(|| usage());
    let rise_s = args.next().unwrap_or_else(|| usage());
    if args.len() > 1 {
        usage();
    }
    let jot_s = args.next();

    let Some(span_mm) = parse_f64(&span_s) else {
        eprintln!("tent_arch_audit: bad span_mm '{span_s}'");
        std::process::exit(2);
    };
    let Some(rise_mm) = parse_f64(&rise_s) else {
        eprintln!("tent_arch_audit: bad rise_mm '{rise_s}'");
        std::process::exit(2);
    };
    let jot_dia_mm = match jot_s {
        None => 0.3,
        Some(s) => match parse_f64(&s) {
            Some(v) => v,
            None => {
                eprintln!("tent_arch_audit: bad jot_dia_mm '{s}'");
                std::process::exit(2);
            }
        },
    };

    // F3: tent jot; lift is the arch rise expressed in microns, apex mid-span.
    let tent = TentSpec {
        jot_dia_mm,
        lift_um: rise_mm * 1000.0,
        apex_t: 0.5,
    };
    // F4: shallow arch; valid only when rise/span <= 0.10.
    let arch = ArchSpec { rise_mm, span_mm };

    let tent_ok = tent.valid();
    let arch_ok = arch.valid();

    println!("=== tent_arch_audit ===");
    println!("span_mm={span_mm:.4} rise_mm={rise_mm:.4} jot_dia_mm={jot_dia_mm:.4}");
    println!(
        "tent: jot_dia_mm={:.4} lift_um={:.1} apex_t=0.5 valid={}",
        tent.jot_dia_mm, tent.lift_um, tent_ok
    );
    println!(
        "arch: rise_mm={:.4} span_mm={:.4} rise/span={:.6} valid={}",
        arch.rise_mm,
        arch.span_mm,
        if span_mm != 0.0 {
            rise_mm / span_mm
        } else {
            f64::INFINITY
        },
        arch_ok
    );

    // Sample the parabola z(t) = z0 + 4*rise*t*(1-t) at baseline z0 = 0.
    let z0 = 0.0;
    let ts = [0.0, 0.25, 0.5, 0.75, 1.0];
    for t in ts {
        let z = arch_point(t, z0, rise_mm);
        println!("arch_point t={t:.2} z={z:.6}");
    }

    // Apex check: parabola peak at t=0.5 must equal z0 + rise.
    let apex = arch_point(0.5, z0, rise_mm);
    let expected = arch.apex_z(z0);
    let apex_ok = (apex - expected).abs() < 1e-9;
    println!("apex_z={apex:.6} expected={expected:.6} apex_ok={apex_ok}");

    // Length proxy: straight chord vs parabolic-arc approximation
    // arch ≈ span * (1 + 8/3 * (rise/span)^2) for a shallow parabola.
    let straight_mm = span_mm;
    let arch_mm = if span_mm > 0.0 {
        let r = rise_mm / span_mm;
        span_mm * (1.0 + (8.0 / 3.0) * r * r)
    } else {
        f64::NAN
    };
    println!("straight_mm={straight_mm:.6}");
    println!("arch_mm={arch_mm:.6} (parabolic approx span*(1+8/3*(rise/span)^2))");

    if !(tent_ok && arch_ok && apex_ok) {
        if !tent_ok {
            eprintln!("tent_arch_audit: invalid TentSpec");
        }
        if !arch_ok {
            eprintln!("tent_arch_audit: invalid ArchSpec (need rise>=0, span>0, rise/span<=0.10)");
        }
        if !apex_ok {
            eprintln!("tent_arch_audit: apex check failed");
        }
        std::process::exit(2);
    }
}
