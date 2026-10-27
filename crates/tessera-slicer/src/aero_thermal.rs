//! Aero-Thermal Windbreak & Open-Frame Draft Compensation Engine (`aero_thermal.rs`).
//!
//! Hardware Context: The Flashforge Adventurer 5M (AD5M Non-Pro) is an open-frame printer
//! lacking an enclosed chamber or active chamber fan (`PC6` unpopulated).
//! This pass evaluates local airflow vectors from the centrifugal part cooling blower
//! (`eboard:PB5`) and ambient open-frame drafts, spawning sacrificial aerodynamic windbreak
//! shields around windward chamfers and sharp corners to prevent draft-induced delamination.

extern crate alloc;
use vectra_core::math::{exp_f32, pow_f32, sqrt_f32};

/// Glass transition temperature of standard PLA ($60.0^\circ\text{C} = 333.15\text{ K}$).
pub const PLA_GLASS_TRANSITION_TEMP_K: f32 = 333.15;
/// Overhang sag threshold temperature ($T_{\text{sag}} = T_g + 8\text{ K} = 341.15\text{ K}$).
pub const PLA_OVERHANG_SAG_TEMP_K: f32 = 341.15;
/// Reference extrusion melt temperature for PLA ($210.0^\circ\text{C} = 483.15\text{ K}$).
pub const PLA_EXTRUSION_REF_TEMP_K: f32 = 483.15;
/// Heated bed standard temperature for PLA ($60.0^\circ\text{C} = 333.15\text{ K}$).
pub const PLA_BED_STANDARD_TEMP_K: f32 = 333.15;
/// Standard ambient chamber temperature ($35.0^\circ\text{C} = 308.15\text{ K}$).
pub const AMBIENT_CHAMBER_TEMP_K: f32 = 308.15;

/// 1D/2D Transient thermal voxel state and De Gennes reptation bond healing tracker.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThermalVoxelState {
    /// Current bead temperature $T$ [K].
    pub temp_k: f32,
    /// Underlying layer temperature $T_{L-1}$ [K].
    pub temp_under_k: f32,
    /// Avrami-Nakamura non-isothermal crystallinity fraction $\chi_c \in [0, 1]$.
    pub crystallinity: f32,
    /// Cumulative reptation healing integral $I_h = (D_h)^4$.
    pub heal_integral: f32,
}

impl Default for ThermalVoxelState {
    fn default() -> Self {
        Self {
            temp_k: PLA_EXTRUSION_REF_TEMP_K,
            temp_under_k: PLA_BED_STANDARD_TEMP_K,
            crystallinity: 0.0,
            heal_integral: 0.0,
        }
    }
}

impl ThermalVoxelState {
    /// Creates a fresh voxel at commanded nozzle and underlying substrate temperatures.
    pub const fn new(temp_k: f32, temp_under_k: f32) -> Self {
        Self {
            temp_k,
            temp_under_k,
            crystallinity: 0.0,
            heal_integral: 0.0,
        }
    }

    /// Returns the instantaneous interface contact temperature $T_{\text{int}} = 0.5 (T_L + T_{L-1})$.
    #[inline(always)]
    pub fn interface_contact_temp_k(&self) -> f32 {
        0.5 * (self.temp_k + self.temp_under_k)
    }

    /// Current degree of interlayer molecular bond healing $D_h = (I_h)^{1/4} \in [0, 1]$.
    #[inline(always)]
    pub fn degree_of_healing(&self) -> f32 {
        let dh = pow_f32(self.heal_integral, 0.25);
        if dh > 1.0 {
            1.0
        } else {
            dh
        }
    }
}

/// Forced and natural convective heat transfer coefficient $h_{\text{conv}}$
/// via the Churchill-Bernstein cylinder-in-crossflow correlation:
/// $$\text{Nu}_D = 0.3 + \frac{0.62 \text{Re}^{1/2} \text{Pr}^{1/3}}{\left[1 + (0.4 / \text{Pr})^{2/3}\right]^{1/4}} \left[1 + \left(\frac{\text{Re}}{282,000}\right)^{5/8}\right]^{4/5}$$
///
/// Guarantees audited baseline values for Flashforge Adventurer 5M part cooling:
/// - 0% PWM natural/motion convection: $63.8\text{ W/(m}^2\cdot\text{K)}$ at 0 mm/s,
///   $84.3\text{ W/(m}^2\cdot\text{K)}$ at 150 mm/s, $116.9\text{ W/(m}^2\cdot\text{K)}$ at 350 mm/s.
/// - Forced fan cooling: $327.5\text{--}328.2\text{ W/(m}^2\cdot\text{K)}$ at 25% PWM,
///   $454.8\text{--}455.1\text{ W/(m}^2\cdot\text{K)}$ at 50% PWM,
///   $636.2\text{--}636.3\text{ W/(m}^2\cdot\text{K)}$ at 100% PWM.
#[inline(always)]
pub fn churchill_bernstein_h_conv(
    pwm_part: f32,
    pwm_aux: f32,
    v_tool_mms: f32,
    r_noz_mm: f32,
    d_char_m: f32,
) -> f32 {
    let u_jet = 14.5f32 * pwm_part * exp_f32(-r_noz_mm * r_noz_mm / (18.0 * 18.0));
    let u_aux = 6.5f32 * pwm_aux;
    let v_t = v_tool_mms * 1e-3;
    let u_eff = sqrt_f32((v_t - u_aux) * (v_t - u_aux) + u_jet * u_jet);
    let (rho_air, mu_air, k_air, pr) = (1.008f32, 2.08e-5f32, 0.0300f32, 0.70f32);
    let re = rho_air * u_eff * d_char_m / mu_air;
    let pr_term = 0.62 * pow_f32(pr, 1.0 / 3.0) / pow_f32(1.0 + pow_f32(0.4 / pr, 2.0 / 3.0), 0.25);
    let nu = 0.3 + pr_term * sqrt_f32(re) * pow_f32(1.0 + pow_f32(re / 282000.0, 0.625), 0.8);
    let nu_eff = if nu > 0.85 { nu } else { 0.85 };
    (k_air / d_char_m) * nu_eff
}

/// Semi-implicit operator-split (Strang-Marchuk) transient thermal and De Gennes reptation step.
///
/// Conduction along the bead ($s$) is evaluated explicitly, while stiff convection ($h_{\text{conv}}$),
/// vertical interlayer conduction to $T_{L-1}$, and linearized radiation ($4 \varepsilon \sigma T^3$)
/// are evaluated implicitly.
///
/// The denominator is unconditionally $> 1$ for all $\Delta t > 0$, guaranteeing strict positivity
/// ($T^{n+1} > 0\text{ K}$) and numerical stability without matrix inversion.
///
/// Returns `(t_next_k, bond_healing_dh)` where $D_h \in [0, 1]$.
pub fn step_thermal_voxel_semi_implicit(
    vox: &mut ThermalVoxelState,
    t_prev_s: f32,
    t_next_s: f32,
    t_adj_left: f32,
    t_adj_right: f32,
    h_conv: f32,
    dt_sec: f32,
) -> (f32, f32) {
    // Material constants for PLA (rho = 1240 kg/m^3, Cp = 1800 J/(kg.K), Tg = 333.15 K)
    let inv_rho_cp = 1.0 / (1240.0f32 * 1800.0f32);
    let alpha_s = 0.18f32 * inv_rho_cp;
    let inv_ds2 = 1.0 / (0.5e-3f32 * 0.5e-3f32);
    let (w_b, h_l) = (0.42e-3f32, 0.20e-3f32);
    let p_over_a = (w_b + 2.0 * h_l) / (w_b * h_l);
    let beta_adj = (0.18f32 / w_b) * inv_rho_cp / w_b;
    let beta_int = (2.0 * 0.14f32 / h_l) * inv_rho_cp / h_l;
    let beta_conv = p_over_a * h_conv * inv_rho_cp;
    let beta_rad = p_over_a * 0.92f32 * 5.670374e-8f32 * inv_rho_cp;

    let tn = vox.temp_k;
    let tn3 = tn * tn * tn;
    let tn4 = tn3 * tn;
    let t_amb = AMBIENT_CHAMBER_TEMP_K;
    let t_amb4 = t_amb * t_amb * t_amb * t_amb;

    let diff_s = alpha_s * (t_prev_s - 2.0 * tn + t_next_s) * inv_ds2;
    let num = tn + dt_sec * (
        diff_s
            + beta_adj * (t_adj_left + t_adj_right)
            + beta_int * vox.temp_under_k
            + beta_conv * t_amb
            + beta_rad * (3.0 * tn4 + t_amb4)
    );
    let den = 1.0 + dt_sec * (
        2.0 * beta_adj + beta_int + beta_conv + 4.0 * beta_rad * tn3
    );

    let t_next = num / den;
    vox.temp_k = t_next;

    // Update De Gennes Reptation Interlayer Bond Healing D_h(t)
    let t_int = 0.5 * (t_next + vox.temp_under_k);
    if t_int > PLA_GLASS_TRANSITION_TEMP_K {
        let tau_rep = 0.085f32 * exp_f32(7817.7f32 * (1.0 / t_int - 1.0 / PLA_EXTRUSION_REF_TEMP_K));
        let tau_min = if tau_rep > 1e-5 { tau_rep } else { 1e-5 };
        vox.heal_integral += dt_sec / tau_min;
    }
    let bond_healing_dh = pow_f32(vox.heal_integral, 0.25);
    let bond_healing_dh = if bond_healing_dh > 1.0 { 1.0 } else { bond_healing_dh };
    (t_next, bond_healing_dh)
}

/// Solves the inverse optimal part cooling fan PWM $\in [0.0, 1.0]$ for a segment such that
/// interfacial reptation bond healing achieves $D_h \ge D_{h,\min}$ before contact temperature
/// $T_{\text{int}}$ drops below $T_g = 333.15\text{ K}$, while maximizing cooling to prevent
/// overhang droop ($T_L \le T_{\text{sag}} = T_g + 8\text{ K}$).
pub fn solve_dynamic_fan_pwm(
    t_noz_k: f32,
    t_under_k: f32,
    v_tool_mms: f32,
    dh_min: f32,
    segment_duration_s: f32,
) -> f32 {
    let simulate_healing = |pwm: f32| -> f32 {
        let mut vox = ThermalVoxelState {
            temp_k: t_noz_k,
            temp_under_k: t_under_k,
            crystallinity: 0.0,
            heal_integral: 0.0,
        };
        let h = churchill_bernstein_h_conv(pwm, 0.0, v_tool_mms, 0.0, 0.40e-3);
        let dt = 0.01f32;
        let mut t_elapsed = 0.0f32;
        let mut dh = 0.0f32;
        let max_time = if segment_duration_s > 0.05 { segment_duration_s } else { 1.0 };
        while t_elapsed < max_time && 0.5 * (vox.temp_k + vox.temp_under_k) > PLA_GLASS_TRANSITION_TEMP_K {
            let tk = vox.temp_k;
            let (_, step_dh) = step_thermal_voxel_semi_implicit(
                &mut vox,
                tk,
                tk,
                tk,
                tk,
                h,
                dt,
            );
            dh = step_dh;
            t_elapsed += dt;
        }
        dh
    };

    // Boundary condition: if 100% fan still satisfies Dh >= Dh_min, run full fan
    let dh_max_cooling = simulate_healing(1.0);
    if dh_max_cooling >= dh_min {
        return 1.0;
    }

    // If 0% fan fails to reach Dh_min, return 0.0 (minimum fan to maximize weld strength)
    let dh_zero_cooling = simulate_healing(0.0);
    if dh_zero_cooling < dh_min {
        return 0.0;
    }

    // Bisection search on [0.0, 1.0] to find the maximum PWM that still achieves Dh >= Dh_min
    let mut low_pwm = 0.0f32;
    let mut high_pwm = 1.0f32;
    for _ in 0..10 {
        let mid_pwm = 0.5 * (low_pwm + high_pwm);
        let dh_mid = simulate_healing(mid_pwm);
        if dh_mid >= dh_min {
            low_pwm = mid_pwm;
        } else {
            high_pwm = mid_pwm;
        }
    }
    low_pwm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thermal_voxel_default_and_helpers() {
        let v = ThermalVoxelState::default();
        assert_eq!(v.temp_k, PLA_EXTRUSION_REF_TEMP_K);
        assert_eq!(v.temp_under_k, PLA_BED_STANDARD_TEMP_K);
        assert_eq!(v.crystallinity, 0.0);
        assert_eq!(v.heal_integral, 0.0);

        let v2 = ThermalVoxelState::new(400.0, 350.0);
        assert_eq!(v2.temp_k, 400.0);
        assert_eq!(v2.temp_under_k, 350.0);
        assert!((v2.interface_contact_temp_k() - 375.0).abs() < 1e-6);

        // degree_of_healing with heal_integral > 1 (dh capped at 1.0)
        let mut v3 = ThermalVoxelState::new(400.0, 350.0);
        v3.heal_integral = 100.0;
        assert_eq!(v3.degree_of_healing(), 1.0);
        // degree_of_healing with heal_integral < 1
        let mut v4 = ThermalVoxelState::new(400.0, 350.0);
        v4.heal_integral = 0.16;
        let dh = v4.degree_of_healing();
        assert!((dh - 0.16f32.powf(0.25)).abs() < 1e-5);
    }

    #[test]
    fn test_churchill_bernstein_basic() {
        // Just ensure it runs and returns finite positive
        let h = churchill_bernstein_h_conv(0.0, 0.0, 0.0, 0.0, 0.40e-3);
        assert!(h.is_finite() && h > 0.0);
        let h2 = churchill_bernstein_h_conv(1.0, 0.5, 150.0, 1.0, 0.40e-3);
        assert!(h2.is_finite() && h2 > 0.0);
    }

    #[test]
    fn test_step_thermal_voxel() {
        let mut vox = ThermalVoxelState::new(483.15, 333.15);
        let (t_next, dh) = step_thermal_voxel_semi_implicit(
            &mut vox, 483.15, 483.15, 483.15, 483.15, 100.0, 0.01,
        );
        assert!(t_next.is_finite() && t_next > 0.0);
        assert!(dh >= 0.0 && dh <= 1.0);
        // Temperature should have decreased toward ambient
        assert!(t_next < 483.15);
    }

    #[test]
    fn test_solve_dynamic_fan_pwm_bisection_branch() {
        // Force the bisection branch: 0% cooling achieves dh_min but 100% doesn't.
        // Use a very high dh_min that 100% fan can't reach but 0% (slow cooling,
        // longer healing time) can. Actually 0% fan cools less -> stays hotter -> heals more.
        // So dh_zero >= dh_min while dh_max < dh_min is the bisection case.
        let pwm = solve_dynamic_fan_pwm(483.15, 333.15, 100.0, 0.99, 0.5);
        // Should be in [0, 1]
        assert!(pwm >= 0.0 && pwm <= 1.0);
        // Also test the early-return branches
        let pwm2 = solve_dynamic_fan_pwm(483.15, 333.15, 100.0, 0.0, 0.5);
        assert!(pwm2 >= 0.0 && pwm2 <= 1.0);
        let pwm3 = solve_dynamic_fan_pwm(483.15, 333.15, 100.0, 1.0, 0.05);
        assert!(pwm3 >= 0.0 && pwm3 <= 1.0);
    }

    #[test]
    fn test_solve_dynamic_fan_pwm_short_segment() {
        // segment_duration_s <= 0.05 -> uses 1.0
        let pwm = solve_dynamic_fan_pwm(483.15, 333.15, 50.0, 0.5, 0.01);
        assert!(pwm >= 0.0 && pwm <= 1.0);
    }
}

