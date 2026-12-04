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
/// Barrel diameter/height (mm) above the hex body. Diameter matches the
/// legacy three.js barrel (r=3.0); height is a stub that stays in frame on
/// phone viewports instead of the full legacy stack.
pub const BARREL_DIAM_MM: f32 = 6.0;
pub const BARREL_HEIGHT_MM: f32 = 4.0;
/// Palette row for the brass nozzle assembly (cone/body/barrel), tint-exempt
/// by construction: the shader carries it as a hardcoded albedo, never the
/// tinted `role_color` uniform. Derivation (CLAIM-1004): the old row (10 =
/// aero teal) is ALSO the printed aero/fin bead color, so the whole nozzle
/// rendered teal like plastic. Legacy three.js brass is 0xc8a44d
/// (metalness 0.6, roughness 0.4); the shader pins the sRGB albedo
/// (0.7843, 0.6431, 0.3020) in the glossy bucket to match.
pub const ORIFICE_LINE_TYPE: u32 = 13;
pub const RETICLE_LINE_TYPE: u32 = 14;
pub const NOZZLE_LINE_TYPE: u32 = 21;
/// Dark parting-line groove between the cone base and the hex collar: a thin
/// near-black band (same row as the orifice mouth) that masks the
/// round-to-octagon silhouette step the unit-tube instancing cannot chamfer.
pub const COLLAR_GROOVE_LINE_TYPE: u32 = 13;
/// Groove band height (mm): thin enough to read as a parting line against
/// the 0.6 mm plate grid, proud of the 8.0 mm body by 0.03 mm all round.
pub const GROOVE_HEIGHT_MM: f32 = 0.18;
/// Cone ring count: ring height h/48 ≈ 0.124 mm and width step
/// (8.0-0.4)/48/2 ≈ 0.16 mm stay subpixel outside extreme closeup, so the
/// taper reads smooth. Pinned numerically below.
pub const CONE_RINGS: u32 = 48;
/// Bed-projected reticle: ring radius / segment count / crosshair half-length
/// (mm) ported from the legacy viewer (`main.js`: ring r=3.5/32 segs,
/// crosshair ±5.25, z=0.05). Chord sagitta r·(1−cos(π/32)) ≈ 0.017 mm —
/// far below the 0.1 mm furniture width, so the polygon reads as a circle.
pub const RETICLE_RADIUS_MM: f32 = 3.5;
pub const RETICLE_SEGS: u32 = 32;
pub const RETICLE_CROSS_HALF_MM: f32 = 5.25;
pub const RETICLE_Z_MM: f32 = 0.05;
/// Reticle/orifice tube section (mm). Thin enough to read as a hairline
/// against the 0.6 mm plate grid and 0.42 mm beads.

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
/// tapered cone rings (tip -> base), the hex body tube, then the dark
/// collar groove straddling the cone/body plane. Rings are thin (48 over
/// ~2.97 mm) so the width steps stay subpixel; the shader additionally
/// exempts brass (row 21) from seam-AO/drag so the cone shades smooth.
pub fn nozzle_instances(p: [f32; 3]) -> Vec<ToolpathSegmentInstance> {
    let mut out = Vec::with_capacity(CONE_RINGS as usize + 2);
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
            NOZZLE_LINE_TYPE,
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
        NOZZLE_LINE_TYPE,
        HEX_ACROSS_FLATS_MM,
        HEX_ACROSS_FLATS_MM,
        HEX_ACROSS_FLATS_MM / 1.18,
        HEX_ACROSS_FLATS_MM / 1.18,
    ));
    // collar groove: dark band 0.03 mm proud of the body, straddling the
    // cone/body plane so the round-to-octagon step reads as a parting line
    let gw = HEX_ACROSS_FLATS_MM + 0.06;
    out.push(ToolpathSegmentInstance::new(
        [p[0], p[1], p[2] + h - GROOVE_HEIGHT_MM / 2.0],
        [p[0], p[1], p[2] + h + GROOVE_HEIGHT_MM / 2.0],
        COLLAR_GROOVE_LINE_TYPE,
        gw,
        gw,
        gw / 1.18,
        gw / 1.18,
    ));
    out
}

/// Barrel stub above the hex body: vertical tube from the hex top face up
/// `BARREL_HEIGHT_MM`, section `BARREL_DIAM_MM`. Brass row 21 like the
/// cone/body so it shades as one nozzle assembly.
pub fn barrel_instances(p: [f32; 3]) -> Vec<ToolpathSegmentInstance> {
    let z0 = p[2] + cone_height_mm() + BODY_HEIGHT_MM;
    vec![ToolpathSegmentInstance::new(
        [p[0], p[1], z0],
        [p[0], p[1], z0 + BARREL_HEIGHT_MM],
        NOZZLE_LINE_TYPE,
        BARREL_DIAM_MM,
        BARREL_DIAM_MM,
        BARREL_DIAM_MM / 1.18,
        BARREL_DIAM_MM / 1.18,
    )]
}

/// Orifice mouth: dark disc bar across the tip opening, 0.01 mm above the
/// cone bottom cap plane (avoids a coplanar cap fight), width slightly over
/// the 0.4 mm tip diameter so its edges peek out around the cone wall.
/// line_type 13 (near-black palette row).
pub fn orifice_instances(p: [f32; 3]) -> Vec<ToolpathSegmentInstance> {
    let z = p[2] + 0.01;
    let w = 2.0 * TIP_RADIUS_MM + 0.04;
    vec![ToolpathSegmentInstance::new(
        [p[0] - TIP_RADIUS_MM, p[1], z],
        [p[0] + TIP_RADIUS_MM, p[1], z],
        ORIFICE_LINE_TYPE,
        w,
        w,
        w / 1.18,
        w / 1.18,
    )]
}

/// Bed-projected reticle under the tip: 32-seg ring + crosshair at
/// `RETICLE_Z_MM`, thin 0.1 mm section, line_type 14 (legacy green).
/// Centered on `(p.x, p.y)` so it tracks the nozzle across the bed.
pub fn reticle_instances(p: [f32; 3]) -> Vec<ToolpathSegmentInstance> {
    let mut out = Vec::with_capacity(RETICLE_SEGS as usize + 2);
    let w = 0.1;
    let h = w / 1.18;
    for i in 0..RETICLE_SEGS {
        let a0 = 2.0 * core::f32::consts::PI * i as f32 / RETICLE_SEGS as f32;
        let a1 = 2.0 * core::f32::consts::PI * (i + 1) as f32 / RETICLE_SEGS as f32;
        out.push(ToolpathSegmentInstance::new(
            [
                p[0] + RETICLE_RADIUS_MM * a0.cos(),
                p[1] + RETICLE_RADIUS_MM * a0.sin(),
                RETICLE_Z_MM,
            ],
            [
                p[0] + RETICLE_RADIUS_MM * a1.cos(),
                p[1] + RETICLE_RADIUS_MM * a1.sin(),
                RETICLE_Z_MM,
            ],
            RETICLE_LINE_TYPE,
            w,
            w,
            h,
            h,
        ));
    }
    out.push(ToolpathSegmentInstance::new(
        [p[0] - RETICLE_CROSS_HALF_MM, p[1], RETICLE_Z_MM],
        [p[0] + RETICLE_CROSS_HALF_MM, p[1], RETICLE_Z_MM],
        RETICLE_LINE_TYPE,
        w,
        w,
        h,
        h,
    ));
    out.push(ToolpathSegmentInstance::new(
        [p[0], p[1] - RETICLE_CROSS_HALF_MM, RETICLE_Z_MM],
        [p[0], p[1] + RETICLE_CROSS_HALF_MM, RETICLE_Z_MM],
        RETICLE_LINE_TYPE,
        w,
        w,
        h,
        h,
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
    fn nozzle_cone_rings_form_a_fine_smooth_taper_plus_body_plus_groove() {
        let insts = nozzle_instances([1.0, 2.0, 0.0]);
        assert_eq!(insts.len() as u32, CONE_RINGS + 2, "cone + body + groove");
        let h = cone_height_mm();
        // rings taper up to the apothem with subpixel steps ...
        for w in insts[..CONE_RINGS as usize].windows(2) {
            assert!(w[1].extrusion_width >= w[0].extrusion_width - 1e-6);
            assert!(w[1].extrusion_width - w[0].extrusion_width < 0.2);
        }
        // ring height stays subpixel: h/24 ~= 0.124 mm
        let rh = h / CONE_RINGS as f32;
        assert!(rh < 0.15, "ring height {rh}");
        assert_eq!(insts[0].line_type, NOZZLE_LINE_TYPE);
        let base = insts[CONE_RINGS as usize - 1].extrusion_width / 2.0;
        assert!(base <= hex_apothem_mm() + 1e-6);
        // first ring starts at the tip, last ends at the cone height
        assert!((insts[0].start_pos[2] - 0.0).abs() < 1e-6, "tip at root");
        assert!((insts[CONE_RINGS as usize - 1].end_pos[2] - h).abs() < 1e-6);
        // body: across-flats width, brass row, sits on the cone base plane
        let body = &insts[CONE_RINGS as usize];
        assert_eq!(body.line_type, NOZZLE_LINE_TYPE);
        assert!((body.start_pos[2] - h).abs() < 1e-6);
        assert!((body.end_pos[2] - (h + BODY_HEIGHT_MM)).abs() < 1e-6);
        assert!((body.extrusion_width - HEX_ACROSS_FLATS_MM).abs() < 1e-6);
        // groove: dark band straddling the cone/body plane, just proud
        let groove = insts.last().unwrap();
        assert_eq!(groove.line_type, COLLAR_GROOVE_LINE_TYPE);
        assert!((groove.start_pos[2] - (h - GROOVE_HEIGHT_MM / 2.0)).abs() < 1e-6);
        assert!((groove.end_pos[2] - (h + GROOVE_HEIGHT_MM / 2.0)).abs() < 1e-6);
        assert!((groove.extrusion_width - (HEX_ACROSS_FLATS_MM + 0.06)).abs() < 1e-6);
    }

    #[test]
    fn barrel_sits_atop_hex_body_with_legacy_diameter() {
        let p = [1.0, 2.0, 0.3];
        let b = barrel_instances(p);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].line_type, NOZZLE_LINE_TYPE);
        let z0 = p[2] + cone_height_mm() + BODY_HEIGHT_MM;
        assert!((b[0].start_pos[2] - z0).abs() < 1e-6);
        assert!((b[0].end_pos[2] - (z0 + BARREL_HEIGHT_MM)).abs() < 1e-6);
        assert!((b[0].extrusion_width - BARREL_DIAM_MM).abs() < 1e-6);
        assert!((BARREL_DIAM_MM / 2.0 - 3.0).abs() < 1e-6, "legacy r=3.0");
    }

    #[test]
    fn orifice_is_dark_disc_at_tip_mouth() {
        let p = [1.0, 2.0, 0.4];
        let o = orifice_instances(p);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].line_type, ORIFICE_LINE_TYPE);
        assert_eq!(ORIFICE_LINE_TYPE, 13);
        // bar spans the tip diameter just above the cone cap plane
        assert!((o[0].start_pos[0] - (p[0] - TIP_RADIUS_MM)).abs() < 1e-6);
        assert!((o[0].end_pos[0] - (p[0] + TIP_RADIUS_MM)).abs() < 1e-6);
        assert!((o[0].start_pos[2] - (p[2] + 0.01)).abs() < 1e-6);
    }

    #[test]
    fn reticle_ring_plus_cross_tracks_tip_xy_on_bed() {
        let p = [7.0, -3.0, 0.2];
        let r = reticle_instances(p);
        assert_eq!(r.len() as u32, RETICLE_SEGS + 2);
        assert!(r.iter().all(|i| i.line_type == RETICLE_LINE_TYPE));
        assert_eq!(RETICLE_LINE_TYPE, 14);
        // ring verts sit on the legacy radius at bed height
        for i in &r[..RETICLE_SEGS as usize] {
            for pt in [i.start_pos, i.end_pos] {
                let d = ((pt[0] - p[0]).powi(2) + (pt[1] - p[1]).powi(2)).sqrt();
                assert!((d - RETICLE_RADIUS_MM).abs() < 1e-4, "ring r={d}");
                assert!((pt[2] - RETICLE_Z_MM).abs() < 1e-6);
            }
        }
        // crosshair spans ±5.25 through the tip projection
        let cx = &r[RETICLE_SEGS as usize];
        assert!((cx.start_pos[0] - (p[0] - RETICLE_CROSS_HALF_MM)).abs() < 1e-6);
        assert!((cx.end_pos[0] - (p[0] + RETICLE_CROSS_HALF_MM)).abs() < 1e-6);
        let cy = &r[RETICLE_SEGS as usize + 1];
        assert!((cy.start_pos[1] - (p[1] - RETICLE_CROSS_HALF_MM)).abs() < 1e-6);
        assert!((cy.end_pos[1] - (p[1] + RETICLE_CROSS_HALF_MM)).abs() < 1e-6);
    }
}
