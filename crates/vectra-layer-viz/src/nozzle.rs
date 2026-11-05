//! Procedural V6-style nozzle marker: hexagonal body + tapered conical tip.
//!
//! Geometry contract (pinned by tests below): the cone's widest point (its
//! base, where it meets the hex body's bottom face) must not exceed the
//! hexagon's inradius (apothem = across-flats / 2), otherwise the cone
//! protrudes past the flat planes of the hexagonal sides. We therefore
//! *solve* for the cone height from that constraint — the cone sits exactly
//! flush with the hex side planes, never beyond them.
//!
//! Half-angle matches the firmware clearance envelope
//! (`vectra-safety::gatekeeper`: 52 deg, `nozzle_cone_clearance_z_mm`).

use tessera_render::ToolpathSegmentInstance;

/// Hexagonal shoulder across-flats (mm). Apothem = this / 2.
pub const HEX_ACROSS_FLATS_MM: f32 = 8.0;
/// Cone half-angle (deg), matches `gatekeeper` nozzle cone envelope.
pub const CONE_HALF_ANGLE_DEG: f32 = 52.0;
/// Tip radius (mm) — 0.4 mm nozzle.
pub const TIP_RADIUS_MM: f32 = 0.20;
/// Hex body height above the cone (mm).
pub const BODY_HEIGHT_MM: f32 = 1.6;
/// Number of stacked tube rings approximating the cone.
pub const CONE_RINGS: u32 = 6;

/// Inradius of the hexagon: the flat side planes sit at this radius.
pub fn hex_apothem_mm() -> f32 {
    HEX_ACROSS_FLATS_MM / 2.0
}

fn tan_half_angle() -> f32 {
    CONE_HALF_ANGLE_DEG.to_radians().tan() // tan(52 deg) = 1.2799
}

/// Cone height solved so the base radius equals the apothem exactly (flush).
pub fn cone_height_mm() -> f32 {
    ((hex_apothem_mm() - TIP_RADIUS_MM) / tan_half_angle()).max(0.05)
}

/// Nozzle instances rooted at `p` = tip contact point, pointing +Z:
/// cone rings (tip -> base) then the hex body tube.
pub fn nozzle_instances(p: [f32; 3]) -> Vec<ToolpathSegmentInstance> {
    let mut out = Vec::with_capacity(CONE_RINGS as usize + 1);
    let h = cone_height_mm();
    let a = hex_apothem_mm();
    // cone: radius grows linearly from TIP_RADIUS_MM (at p) to apothem (at p+h)
    for i in 0..CONE_RINGS {
        let f0 = i as f32 / CONE_RINGS as f32;
        let f1 = (i + 1) as f32 / CONE_RINGS as f32;
        let r0 = TIP_RADIUS_MM + (a - TIP_RADIUS_MM) * f0;
        let r1 = TIP_RADIUS_MM + (a - TIP_RADIUS_MM) * f1;
        out.push(ToolpathSegmentInstance::new(
            [p[0], p[1], p[2] + h * f0],
            [p[0], p[1], p[2] + h * f1],
            10, // aero/fin teal
            2.0 * r0,
            2.0 * r1,
            2.0 * r0 / 1.18,
            2.0 * r1 / 1.18,
        ));
    }
    // hex body: vertical tube with width = across-flats
    let z_top = p[2] + h + BODY_HEIGHT_MM;
    out.push(ToolpathSegmentInstance::new(
        [p[0], p[1], p[2] + h],
        [p[0], p[1], z_top],
        10,
        HEX_ACROSS_FLATS_MM,
        HEX_ACROSS_FLATS_MM,
        HEX_ACROSS_FLATS_MM / 1.18,
        HEX_ACROSS_FLATS_MM / 1.18,
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cone_base_radius_is_flush_with_hex_apothem_not_beyond() {
        let h = cone_height_mm();
        let r_base = TIP_RADIUS_MM + h * tan_half_angle();
        assert!(
            r_base <= hex_apothem_mm() + 1e-6,
            "cone base radius {r_base} protrudes past hex side planes (apothem {})",
            hex_apothem_mm()
        );
        // flush by construction: equality within float tolerance
        assert!((r_base - hex_apothem_mm()).abs() < 1e-4);
    }

    #[test]
    fn cone_height_matches_envelope_half_angle() {
        // tan(52 deg) = 1.27994; apothem 4.0, tip 0.2 -> h = 3.8/1.27994 = 2.969
        let h = cone_height_mm();
        assert!((h - 2.969).abs() < 0.01, "cone height {h}");
    }

    #[test]
    fn nozzle_instances_taper_monotonically_and_body_is_hex_width() {
        let insts = nozzle_instances([1.0, 2.0, 0.0]);
        assert_eq!(insts.len() as u32, CONE_RINGS + 1);
        // cone rings taper up to the apothem, body equals across-flats
        for w in insts[..CONE_RINGS as usize].windows(2) {
            assert!(w[1].extrusion_width >= w[0].extrusion_width - 1e-6);
        }
        let base = insts[CONE_RINGS as usize - 1].extrusion_width / 2.0;
        assert!(base <= hex_apothem_mm() + 1e-6);
        let body = insts.last().unwrap();
        assert!((body.extrusion_width - HEX_ACROSS_FLATS_MM).abs() < 1e-6);
        assert!((insts[0].start_pos[2] - 0.0).abs() < 1e-6, "tip at root");
    }
}
