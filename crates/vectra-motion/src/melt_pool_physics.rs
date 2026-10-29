//! High-Speed Non-Newtonian Viscoelastic Extrusion Physics & Melt-Pool Fluid Simulation (`melt_pool_physics.rs`).
//!
//! Models:
//! 1. Cross / Carreau-Yasuda non-Newtonian polymer melt viscosity:
//!    $$\eta(\dot{\gamma}, T) = \eta_\infty + \frac{\eta_0(T) - \eta_\infty}{\left[1 + (\lambda \dot{\gamma})^a\right]^{\frac{1 - n}{a}}}$$
//!    with Arrhenius temperature dependency on zero-shear viscosity:
//!    $$\eta_0(T) = \eta_{0,\text{ref}} \exp\left( \frac{E_a}{R} \left(\frac{1}{T_K} - \frac{1}{T_{\text{ref},K}}\right) \right)$$
//! 2. Apparent capillary shear rate in circular nozzle capillary:
//!    $$\dot{\gamma}_{\text{apparent}} = \frac{4 Q}{\pi R_{\text{nozzle}}^3}$$
//!    and Weissenberg-Rabinowitsch-Mooney (WRM) true wall shear rate:
//!    $$\dot{\gamma}_w = \dot{\gamma}_{\text{apparent}} \left(\frac{3n + 1}{4n}\right)$$
//! 3. Dynamic capillary backpressure $\Delta P(Q, T)$ with Bagley entrance loss correction:
//!    $$\Delta P_{\text{total}} = 2 \tau_w \left(\frac{L_{\text{capillary}}}{R_{\text{nozzle}}} + e_{\text{Bagley}}\right)$$
//! 4. Die swell ratio $\beta(\tau_w)$ and compensated bead profile:
//!    $$\beta(\tau_w) = \left[1 + \frac{1}{2}\left(\frac{\lambda \tau_w}{\eta_0(T)}\right)^2\right]^{1/6}$$
//! 5. Advective enthalpy depletion:
//!    $$\dot{Q}_{\text{advective}} = \rho C_p Q (T_{\text{melt}} - T_{\text{ambient}}) + \rho Q \Delta H_{\text{melt}}$$
//!
//! Strict `#![no_std]` compliance using `vectra_core::math::*`.

use vectra_core::math::{abs_f32, exp_f32, pow_f32, PI};

/// Universal gas constant $R \approx 8.314462618\text{ J}/(\text{mol}\cdot\text{K})$.
pub const UNIVERSAL_GAS_CONSTANT_R: f32 = 8.314462618;

/// Supported polymer families with audited rheology and thermal constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolymerType {
    Pla,
    Petg,
    AbsAsa,
    PaCf,
}

/// Polymer rheology and thermal material parameters for non-Newtonian melt simulation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolymerRheologyProfile {
    pub polymer_type: PolymerType,
    pub name: &'static str,
    /// Zero-shear viscosity at reference temperature $\eta_{0,\text{ref}}$ (Pa*s).
    pub eta_0_ref: f32,
    /// Reference temperature $T_{\text{ref}}$ (Celsius).
    pub t_ref_c: f32,
    /// Infinite shear viscosity $\eta_\infty$ (Pa*s).
    pub eta_inf: f32,
    /// Characteristic relaxation time $\lambda$ (seconds).
    pub lambda_sec: f32,
    /// Transition width parameter $a$ (dimensionless, Carreau-Yasuda).
    pub a_param: f32,
    /// Power-law shear-thinning index $n$ ($0 < n < 1$).
    pub n_index: f32,
    /// Arrhenius flow activation energy $E_a$ (J/mol).
    pub activation_energy_j_mol: f32,
    /// Polymer density $\rho$ in solid/melt state (kg/m^3).
    pub density_kg_m3: f32,
    /// Specific heat capacity $C_p$ (J / (kg * K)).
    pub c_p_j_kg_k: f32,
    /// Latent heat of fusion $\Delta H_{\text{melt}}$ (J / kg).
    pub delta_h_melt_j_kg: f32,
    /// Minimum safe extrusion temperature (Celsius).
    pub min_extrusion_temp_c: f32,
    /// Nominal printing temperature (Celsius).
    pub nominal_temp_c: f32,
}

impl PolymerRheologyProfile {
    /// Polylactic Acid (PLA) audited rheology preset.
    pub const fn pla() -> Self {
        Self {
            polymer_type: PolymerType::Pla,
            name: "PLA",
            eta_0_ref: 1200.0,
            t_ref_c: 210.0,
            eta_inf: 0.05,
            lambda_sec: 0.065,
            a_param: 1.0,
            n_index: 0.35,
            activation_energy_j_mol: 52_000.0,
            density_kg_m3: 1240.0,
            c_p_j_kg_k: 1800.0,
            delta_h_melt_j_kg: 38_000.0,
            min_extrusion_temp_c: 175.0,
            nominal_temp_c: 215.0,
        }
    }

    /// Polyethylene Terephthalate Glycol (PETG) audited rheology preset.
    pub const fn petg() -> Self {
        Self {
            polymer_type: PolymerType::Petg,
            name: "PETG",
            eta_0_ref: 1800.0,
            t_ref_c: 240.0,
            eta_inf: 0.08,
            lambda_sec: 0.090,
            a_param: 1.0,
            n_index: 0.38,
            activation_energy_j_mol: 68_000.0,
            density_kg_m3: 1270.0,
            c_p_j_kg_k: 1950.0,
            delta_h_melt_j_kg: 0.0, // Amorphous
            min_extrusion_temp_c: 215.0,
            nominal_temp_c: 240.0,
        }
    }

    /// Acrylonitrile Butadiene Styrene / Acrylonitrile Styrene Acrylate (ABS/ASA) preset.
    pub const fn abs_asa() -> Self {
        Self {
            polymer_type: PolymerType::AbsAsa,
            name: "ABS/ASA",
            eta_0_ref: 2500.0,
            t_ref_c: 250.0,
            eta_inf: 0.10,
            lambda_sec: 0.120,
            a_param: 1.0,
            n_index: 0.30,
            activation_energy_j_mol: 85_000.0,
            density_kg_m3: 1060.0,
            c_p_j_kg_k: 2100.0,
            delta_h_melt_j_kg: 0.0, // Amorphous
            min_extrusion_temp_c: 220.0,
            nominal_temp_c: 255.0,
        }
    }

    /// Carbon-Fiber Reinforced Polyamide 12 (PA-CF / Nylon-CF) preset.
    pub const fn pa_cf() -> Self {
        Self {
            polymer_type: PolymerType::PaCf,
            name: "PA-CF",
            eta_0_ref: 3800.0,
            t_ref_c: 270.0,
            eta_inf: 0.25,
            lambda_sec: 0.150,
            a_param: 1.0,
            n_index: 0.28,
            activation_energy_j_mol: 74_000.0,
            density_kg_m3: 1180.0,
            c_p_j_kg_k: 2250.0,
            delta_h_melt_j_kg: 45_000.0,
            min_extrusion_temp_c: 250.0,
            nominal_temp_c: 280.0,
        }
    }
}

/// Capillary nozzle geometry specifications for backpressure and shear calculations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NozzleGeometry {
    pub diameter_mm: f32,
    pub capillary_length_mm: f32,
    pub bagley_correction_e: f32,
}

impl NozzleGeometry {
    /// Factory stock 0.40 mm hardened steel / brass nozzle on Flashforge Adventurer 5M.
    pub const fn ad5m_stock_0_4mm() -> Self {
        Self {
            diameter_mm: 0.40,
            capillary_length_mm: 1.00,
            bagley_correction_e: 2.0,
        }
    }

    #[inline(always)]
    pub fn radius_mm(&self) -> f32 {
        self.diameter_mm * 0.5
    }

    #[inline(always)]
    pub fn radius_m(&self) -> f32 {
        self.radius_mm() * 1e-3
    }

    #[inline(always)]
    pub fn capillary_length_m(&self) -> f32 {
        self.capillary_length_mm * 1e-3
    }
}

/// Instantaneous fluid and thermal state within the extrusion melt pool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtrusionMeltState {
    pub volumetric_flow_mm3_s: f32,
    pub apparent_shear_rate_s_1: f32,
    pub true_wall_shear_rate_s_1: f32,
    pub viscosity_pa_s: f32,
    pub wall_shear_stress_pa: f32,
    pub capillary_pressure_pa: f32,
    pub entrance_pressure_pa: f32,
    pub total_backpressure_pa: f32,
    pub total_backpressure_bar: f32,
    pub die_swell_ratio: f32,
    pub advective_cooling_watts: f32,
}

/// Real-time Non-Newtonian Polymer Melt & Fluid Mechanics Solver.
pub struct NonNewtonianMeltSolver;

impl NonNewtonianMeltSolver {
    /// Evaluates zero-shear viscosity $\eta_0(T)$ via Arrhenius relation:
    /// $$\eta_0(T) = \eta_{0,\text{ref}} \exp\left( \frac{E_a}{R} \left(\frac{1}{T_K} - \frac{1}{T_{\text{ref},K}}\right) \right)$$
    pub fn zero_shear_viscosity(profile: &PolymerRheologyProfile, temp_c: f32) -> f32 {
        let t_k = (temp_c + 273.15).max(100.0);
        let t_ref_k = profile.t_ref_c + 273.15;
        let inv_t_diff = (1.0 / t_k) - (1.0 / t_ref_k);
        let arg = (profile.activation_energy_j_mol / UNIVERSAL_GAS_CONSTANT_R) * inv_t_diff;
        // Clamp argument to avoid numeric overflow in exp
        let clamped_arg = arg.clamp(-15.0, 15.0);
        profile.eta_0_ref * exp_f32(clamped_arg)
    }

    /// Evaluates apparent shear viscosity $\eta(\dot{\gamma}, T)$ via Cross / Carreau-Yasuda model:
    /// $$\eta(\dot{\gamma}, T) = \eta_\infty + \frac{\eta_0(T) - \eta_\infty}{\left[1 + (\lambda \dot{\gamma})^a\right]^{\frac{1 - n}{a}}}$$
    pub fn viscosity(profile: &PolymerRheologyProfile, shear_rate_s_1: f32, temp_c: f32) -> f32 {
        let eta_0 = Self::zero_shear_viscosity(profile, temp_c);
        let gamma_dot = abs_f32(shear_rate_s_1);
        if gamma_dot <= 1e-6 {
            return eta_0;
        }

        let lambda_gamma = profile.lambda_sec * gamma_dot;
        let base = 1.0 + pow_f32(lambda_gamma, profile.a_param);
        let exponent = (1.0 - profile.n_index) / profile.a_param;
        let denominator = pow_f32(base, exponent).max(1e-6);

        profile.eta_inf + (eta_0 - profile.eta_inf) / denominator
    }

    /// Computes apparent wall shear rate $\dot{\gamma}_{\text{apparent}} = \frac{4 Q}{\pi R^3}$
    /// in the circular nozzle capillary ($Q$ in $\text{mm}^3/\text{s}$, $R$ in $\text{mm}$, output in $\text{s}^{-1}$).
    #[inline]
    pub fn apparent_shear_rate(volumetric_flow_mm3_s: f32, nozzle_radius_mm: f32) -> f32 {
        let r = nozzle_radius_mm.max(0.01);
        let r3 = r * r * r;
        (4.0 * abs_f32(volumetric_flow_mm3_s)) / (PI * r3)
    }

    /// Computes Weissenberg-Rabinowitsch-Mooney (WRM) true wall shear rate:
    /// $$\dot{\gamma}_w = \dot{\gamma}_{\text{apparent}} \left(\frac{3n + 1}{4n}\right)$$
    #[inline]
    pub fn true_wall_shear_rate(
        volumetric_flow_mm3_s: f32,
        nozzle_radius_mm: f32,
        n_index: f32,
    ) -> f32 {
        let gamma_app = Self::apparent_shear_rate(volumetric_flow_mm3_s, nozzle_radius_mm);
        let n = n_index.clamp(0.05, 1.0);
        let wrm_factor = (3.0 * n + 1.0) / (4.0 * n);
        gamma_app * wrm_factor
    }

    /// Computes wall shear stress $\tau_w = \eta(\dot{\gamma}_w, T) \cdot \dot{\gamma}_w$ (in Pa).
    #[inline]
    pub fn wall_shear_stress(
        profile: &PolymerRheologyProfile,
        volumetric_flow_mm3_s: f32,
        nozzle_radius_mm: f32,
        temp_c: f32,
    ) -> f32 {
        let gamma_w =
            Self::true_wall_shear_rate(volumetric_flow_mm3_s, nozzle_radius_mm, profile.n_index);
        let eta = Self::viscosity(profile, gamma_w, temp_c);
        eta * gamma_w
    }

    /// Computes total dynamic capillary backpressure $\Delta P(Q, T)$ (in Pa) including Bagley entrance loss:
    /// $$\Delta P_{\text{total}} = 2 \tau_w \left(\frac{L_{\text{capillary}}}{R_{\text{nozzle}}} + e_{\text{Bagley}}\right)$$
    pub fn backpressure_pa(
        volumetric_flow_mm3_s: f32,
        temp_c: f32,
        profile: &PolymerRheologyProfile,
        nozzle: &NozzleGeometry,
    ) -> f32 {
        let tau_w =
            Self::wall_shear_stress(profile, volumetric_flow_mm3_s, nozzle.radius_mm(), temp_c);
        let geometric_ratio = nozzle.capillary_length_mm / nozzle.radius_mm().max(0.01);
        let total_factor = 2.0 * (geometric_ratio + nozzle.bagley_correction_e);
        tau_w * total_factor
    }

    /// Computes elastic die-swell expansion ratio $\beta(\tau_w)$:
    /// $$\beta(\tau_w) = \left[1 + \frac{1}{2}\left(\frac{\lambda \tau_w}{\eta_0(T)}\right)^2\right]^{1/6}$$
    /// Bounded in $[1.00, 1.40]$ to prevent physical singularity.
    pub fn die_swell_ratio(tau_w_pa: f32, eta_0_pa_s: f32, lambda_sec: f32) -> f32 {
        let recoverable_shear = (lambda_sec * abs_f32(tau_w_pa)) / eta_0_pa_s.max(1e-3);
        let base = 1.0 + 0.5 * recoverable_shear * recoverable_shear;
        let beta = pow_f32(base, 1.0 / 6.0);
        beta.clamp(1.0, 1.40)
    }

    /// Computes advective enthalpy depletion $\dot{Q}_{\text{advective}}$ (in Watts):
    /// $$\dot{Q}_{\text{advective}} = \rho C_p Q (T_{\text{melt}} - T_{\text{ambient}}) + \rho Q \Delta H_{\text{melt}}$$
    /// Feeds forward into the nozzle heater power loop to prevent melt-chamber thermal starvation.
    pub fn advective_heat_loss_watts(
        volumetric_flow_mm3_s: f32,
        melt_temp_c: f32,
        ambient_temp_c: f32,
        profile: &PolymerRheologyProfile,
    ) -> f32 {
        let q_m3_s = abs_f32(volumetric_flow_mm3_s) * 1e-9;
        let delta_t = (melt_temp_c - ambient_temp_c).max(0.0);
        let sensible = profile.density_kg_m3 * profile.c_p_j_kg_k * q_m3_s * delta_t;
        let latent = profile.density_kg_m3 * q_m3_s * profile.delta_h_melt_j_kg;
        sensible + latent
    }

    /// Solves the comprehensive instantaneous melt pool state given flow rate, temperatures, and geometry.
    pub fn solve_melt_state(
        volumetric_flow_mm3_s: f32,
        temp_c: f32,
        ambient_temp_c: f32,
        profile: &PolymerRheologyProfile,
        nozzle: &NozzleGeometry,
    ) -> ExtrusionMeltState {
        let r_mm = nozzle.radius_mm();
        let gamma_app = Self::apparent_shear_rate(volumetric_flow_mm3_s, r_mm);
        let gamma_w = Self::true_wall_shear_rate(volumetric_flow_mm3_s, r_mm, profile.n_index);
        let eta = Self::viscosity(profile, gamma_w, temp_c);
        let tau_w = eta * gamma_w;

        let aspect = nozzle.capillary_length_mm / r_mm.max(0.01);
        let p_cap = 2.0 * tau_w * aspect;
        let p_ent = 2.0 * tau_w * nozzle.bagley_correction_e;
        let p_tot = p_cap + p_ent;
        let p_bar = p_tot * 1e-5;

        let eta_0 = Self::zero_shear_viscosity(profile, temp_c);
        let beta = Self::die_swell_ratio(tau_w, eta_0, profile.lambda_sec);
        let q_dot =
            Self::advective_heat_loss_watts(volumetric_flow_mm3_s, temp_c, ambient_temp_c, profile);

        ExtrusionMeltState {
            volumetric_flow_mm3_s,
            apparent_shear_rate_s_1: gamma_app,
            true_wall_shear_rate_s_1: gamma_w,
            viscosity_pa_s: eta,
            wall_shear_stress_pa: tau_w,
            capillary_pressure_pa: p_cap,
            entrance_pressure_pa: p_ent,
            total_backpressure_pa: p_tot,
            total_backpressure_bar: p_bar,
            die_swell_ratio: beta,
            advective_cooling_watts: q_dot,
        }
    }

    /// Applies die-swell compensation to nominal bead width and layer height.
    /// When extrudate swells radially by factor $\beta$, commanded width must scale by $1/\beta$
    /// to preserve precise planar contour boundary tolerances.
    pub fn compensate_bead_dimensions(
        target_width_mm: f32,
        target_height_mm: f32,
        die_swell_ratio: f32,
    ) -> (f32, f32) {
        let beta = die_swell_ratio.clamp(1.0, 1.40);
        let compensated_width = target_width_mm / beta;
        (compensated_width, target_height_mm)
    }

    /// Evaluates maximum allowable backpressure (in Pa) for the Flashforge AD5M dual-gear extruder motor
    /// as a function of toolhead print speed $v$ (up to $600\text{ mm/s}$), preventing motor step-slipping:
    /// - Rated holding torque: $0.12\text{ N}\cdot\text{m}$ ($120\text{ mN}\cdot\text{m}$)
    /// - Dual-drive gear ratio: $3.5 : 1$
    /// - Drive gear effective radius: $4.0\text{ mm}$ ($0.004\text{ m}$)
    /// - Mechanical efficiency: $\eta = 0.85$
    /// - Filament cross-section: $A = \frac{\pi}{4} (1.75\text{ mm})^2 \approx 2.405\text{ mm}^2$
    pub fn ad5m_max_allowable_backpressure_pa(toolhead_speed_mm_s: f32) -> f32 {
        const T_HOLDING_NM: f32 = 0.12;
        const GEAR_RATIO: f32 = 3.5;
        const GEAR_RADIUS_M: f32 = 0.004;
        const EFFICIENCY: f32 = 0.85;
        const FILAMENT_AREA_M2: f32 = 2.40528e-6;

        let v = abs_f32(toolhead_speed_mm_s);
        // Back-EMF derating curve: torque drops at higher step frequency
        let torque_factor = (1.0 - 0.70 * (v / 600.0).min(1.0)).max(0.30);
        let available_torque = T_HOLDING_NM * torque_factor;

        let max_force_n = (available_torque * GEAR_RATIO * EFFICIENCY) / GEAR_RADIUS_M;
        max_force_n / FILAMENT_AREA_M2
    }
}

/// Complete Arrhenius/WLF-Shifted Carreau-Yasuda Rheology Profile with Weissenberg-Rabinowitsch,
/// Bagley Entrance Correction, Tanner Viscoelastic Die Swell, and Differential Flatness Compliance
/// (Pillar 2, Section 2.1–2.3).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RheologyProfile {
    /// Reference temperature $T_{\text{ref}}$ [$\text{K}$] (e.g., $483.15\text{ K} = 210^\circ\text{C}$).
    pub t_ref_k: f64,
    /// Glass transition temperature $T_g$ [$\text{K}$] (e.g., $333.15\text{ K} = 60^\circ\text{C}$).
    pub t_glass_k: f64,
    /// Arrhenius activation ratio $E_a / R_{\text{gas}}$ [$\text{K}$] (e.g., $7817.7\text{ K}$ for PLA).
    pub e_act_over_r: f64,
    /// WLF constant $C_1$ (e.g., $17.44$).
    pub wlf_c1: f64,
    /// WLF constant $C_2$ [$\text{K}$] (e.g., $51.6\text{ K}$).
    pub wlf_c2: f64,
    /// Zero-shear viscosity at $T_{\text{ref}}$ [$\text{Pa}\cdot\text{s}$].
    pub eta_0_ref: f64,
    /// Infinite-shear viscosity at $T_{\text{ref}}$ [$\text{Pa}\cdot\text{s}$].
    pub eta_inf_ref: f64,
    /// Characteristic relaxation time at $T_{\text{ref}}$ [$\text{s}$].
    pub lambda_ref: f64,
    /// Yasuda transition breadth parameter $a$.
    pub yasuda_a: f64,
    /// Power-law shear-thinning index $n \in (0, 1)$.
    pub power_n: f64,
    /// Baseline Bagley entrance constant $n_{B,0}$.
    pub bagley_n0: f64,
    /// Viscoelastic Bagley coefficient $\alpha_B$.
    pub bagley_alpha: f64,
    /// First normal stress difference coefficient $\alpha_N$.
    pub normal_alpha: f64,
    /// Capillary orifice radius $R_{\text{cap}}$ [$\text{m}$] ($0.0002\text{ m}$ for $0.40\text{ mm}$ nozzle).
    pub r_cap_m: f64,
    /// Capillary land length $L_{\text{cap}}$ [$\text{m}$] ($0.0008\text{ m}$).
    pub l_cap_m: f64,
    /// Solid filament cross-sectional area $A_{\text{fil}}$ [$\text{m}^2$] ($2.40528 \times 10^{-6}\text{ m}^2$).
    pub a_fil_m2: f64,
    /// Total hydro-mechanical compliance $C_{\text{hyd}}$ [$\text{m}^3/\text{Pa}$] ($1.7840 \times 10^{-16}\text{ m}^3/\text{Pa}$).
    pub c_hyd_m3_pa: f64,
}

impl RheologyProfile {
    /// Audited Flashforge Adventurer 5M PLA rheology profile from `RESEARCH_SPEC.md` Section 2.1–2.3.
    pub const fn ad5m_pla_default() -> Self {
        Self {
            t_ref_k: 483.15,        // 210 C
            t_glass_k: 333.15,      // 60 C
            e_act_over_r: 7817.705, // 65.0 kJ/mol / 8.31446 J/(mol.K)
            wlf_c1: 17.44,
            wlf_c2: 51.6,
            eta_0_ref: 1250.0,
            eta_inf_ref: 1.5,
            lambda_ref: 0.045,
            yasuda_a: 1.8,
            power_n: 0.32,
            bagley_n0: 1.45,
            bagley_alpha: 0.35,
            normal_alpha: 0.85,
            r_cap_m: 0.0002,
            l_cap_m: 0.0008,
            a_fil_m2: 2.405281875e-6,
            c_hyd_m3_pa: 1.7840e-16,
        }
    }
}

/// Output of the Differential Flatness Proactive Extruder Solver at a $250\ \mu\text{s}$ ($4.0\text{ kHz}$) tick.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtruderFlatnessOutput {
    /// Commanded solid filament extruder velocity $\dot{E}(t)$ [$\text{mm/s}$].
    pub e_vel_mms: f64,
    /// Predicted instantaneous melt-pool barrel pressure $\Delta P(t)$ [$\text{Pa}$].
    pub delta_p_pa: f64,
    /// Predicted Barus viscoelastic die swell ratio $B = d_{\text{bead}} / d_{\text{orifice}}$.
    pub die_swell_ratio: f64,
    /// Predicted filament drive force $F_{\text{drive}}(t)$ [$\text{N}$].
    pub f_drive_n: f64,
    /// Instantaneous local tangent advance time constant $\tau_{\text{diff}}(Q_{\text{out}}, T)$ [$\text{s}$].
    pub tau_diff_sec: f64,
    /// Secant (linear heuristic) advance time $\tau_{\text{secant}}(Q_{\text{out}}, T)$ [$\text{s}$].
    pub tau_secant_sec: f64,
}

/// Fast `#![no_std]` natural exponential $e^x$ for `f64` using IEEE-754 range reduction and 7th-order Taylor polynomial.
#[inline(always)]
pub fn exp_f64_fast(x: f64) -> f64 {
    if x > 700.0 {
        return f64::INFINITY;
    }
    if x < -700.0 {
        return 0.0;
    }
    const LN_2: f64 = core::f64::consts::LN_2;
    const INV_LN_2: f64 = core::f64::consts::LOG2_E;
    let kf = if x * INV_LN_2 >= 0.0 {
        ((x * INV_LN_2 + 0.5) as i64) as f64
    } else {
        ((x * INV_LN_2 - 0.5) as i64) as f64
    };
    let k = kf as i64;
    let r = x - kf * LN_2;
    let exp_r = 1.0
        + r * (1.0
            + r * (0.5
                + r * ((1.0 / 6.0)
                    + r * ((1.0 / 24.0)
                        + r * ((1.0 / 120.0) + r * ((1.0 / 720.0) + r * (1.0 / 5040.0)))))));
    if k < -1022 {
        0.0
    } else if k > 1023 {
        f64::INFINITY
    } else {
        let scale = f64::from_bits(((k + 1023) as u64) << 52);
        exp_r * scale
    }
}

/// Fast `#![no_std]` natural logarithm $\ln(x)$ for `f64` using IEEE-754 mantissa extraction and Pade/series expansion.
#[inline(always)]
pub fn ln_f64_fast(x: f64) -> f64 {
    if x <= 0.0 {
        return f64::NEG_INFINITY;
    }
    let bits = x.to_bits();
    let exp_raw = ((bits >> 52) & 0x7FF) as i64;
    let k = exp_raw - 1023;
    let m = f64::from_bits((bits & 0x000F_FFFF_FFFF_FFFF) | (1023u64 << 52));
    let u = (m - 1.0) / (m + 1.0);
    let u2 = u * u;
    let poly = u
        * (1.0
            + u2 * ((1.0 / 3.0)
                + u2 * ((1.0 / 5.0)
                    + u2 * ((1.0 / 7.0)
                        + u2 * ((1.0 / 9.0) + u2 * ((1.0 / 11.0) + u2 * (1.0 / 13.0)))))));
    (k as f64) * core::f64::consts::LN_2 + 2.0 * poly
}

/// Fast `#![no_std]` power function $a^b$ for `f64` avoiding external libm dependencies.
#[inline(always)]
pub fn pow_f64_fast(base: f64, exp: f64) -> f64 {
    if exp == 0.0 {
        return 1.0;
    }
    if base <= 0.0 {
        0.0
    } else {
        exp_f64_fast(exp * ln_f64_fast(base))
    }
}

/// Evaluates the Time-Temperature Superposition (TTS) shift factor $a_T(T)$ and its temperature
/// derivative $\frac{da_T}{dT}$ using WLF for $T \le T_g + 100\text{ K}$ and Arrhenius for $T > T_g + 100\text{ K}$
/// (Pillar 2, Section 2.1 & 2.3).
#[inline(always)]
pub fn shift_factor_at(prof: &RheologyProfile, temp_k: f64) -> (f64, f64) {
    if temp_k <= prof.t_glass_k + 100.0 {
        let dt = temp_k - prof.t_ref_k;
        let denom = if prof.wlf_c2 + dt > 1.0 {
            prof.wlf_c2 + dt
        } else {
            1.0
        };
        let ln10 = core::f64::consts::LN_10;
        let a_t = exp_f64_fast(-prof.wlf_c1 * dt * ln10 / denom);
        let da_dt = -a_t * (prof.wlf_c1 * prof.wlf_c2 * ln10) / (denom * denom);
        (a_t, da_dt)
    } else {
        let a_t = exp_f64_fast(prof.e_act_over_r * (1.0 / temp_k - 1.0 / prof.t_ref_k));
        let da_dt = -a_t * prof.e_act_over_r / (temp_k * temp_k);
        (a_t, da_dt)
    }
}

/// Evaluates total nozzle backpressure $\Phi(Q_{\text{out}}, T)$ [$\text{Pa}$], Barus viscoelastic die swell
/// ratio $B(Q_{\text{out}}, T)$ (Tanner theory), and effective relaxation time $\lambda_{\text{eff}}(Q_{\text{out}}, T)$ [$\text{s}$]
/// using the exact analytical Weissenberg-Rabinowitsch wall shear rate correction and Bagley end-correction
/// (Pillar 2, Section 2.1 & 2.3).
#[inline(always)]
pub fn eval_pressure_and_swell(prof: &RheologyProfile, q_m3s: f64, temp_k: f64) -> (f64, f64, f64) {
    if q_m3s <= 1e-15 {
        return (0.0, 1.13, 0.0);
    }
    let (a_t, _) = shift_factor_at(prof, temp_k);
    let e0 = prof.eta_0_ref * a_t;
    let einf = prof.eta_inf_ref * a_t;
    let lam = prof.lambda_ref * a_t;
    let r3 = prof.r_cap_m * prof.r_cap_m * prof.r_cap_m;

    // Apparent wall shear rate and exact closed-form Weissenberg-Rabinowitsch correction
    let g_app = 4.0 * q_m3s / (core::f64::consts::PI * r3);
    let u_cy = pow_f64_fast(lam * g_app, prof.yasuda_a);
    let p_exp = (prof.power_n - 1.0) / prof.yasuda_a;
    let base_pow = pow_f64_fast(1.0 + u_cy, p_exp);
    let eta_app = einf + (e0 - einf) * base_pow;
    let n_eff = (einf
        + (e0 - einf) * pow_f64_fast(1.0 + u_cy, p_exp - 1.0) * (1.0 + prof.power_n * u_cy))
        / eta_app;
    let g_w = g_app * (3.0 * n_eff + 1.0) / (4.0 * n_eff);
    let u_w = pow_f64_fast(lam * g_w, prof.yasuda_a);
    let w_pow = pow_f64_fast(1.0 + u_w, p_exp);
    let eta_w = einf + (e0 - einf) * w_pow;
    let tau_w = eta_w * g_w;

    // Viscoelastic recoverable shear s_R with capillary residence relaxation
    let v_cap = q_m3s / (core::f64::consts::PI * prof.r_cap_m * prof.r_cap_m);
    let t_res = prof.l_cap_m / (v_cap + 1e-12);
    let s_r = prof.normal_alpha
        * pow_f64_fast(lam * g_w, prof.power_n)
        * exp_f64_fast(-0.15 * t_res / lam);
    let n_bagley = prof.bagley_n0 + prof.bagley_alpha * s_r;
    let delta_p = (2.0 * prof.l_cap_m / prof.r_cap_m + 2.0 * n_bagley) * tau_w;
    let swell_b = pow_f64_fast(1.0 + 0.5 * s_r * s_r, 1.0 / 6.0) + 0.13;
    let lam_eff = lam * w_pow;
    (delta_p, swell_b, lam_eff)
}

/// Computes the proactive flat-output extruder velocity command $\dot{E}(t)$, instantaneous melt-pool
/// barrel pressure $\Delta P(t)$, Barus die-swell ratio $B$, filament drive force $F_{\text{drive}}$,
/// and local tangent vs. secant advance time constants (Pillar 2, Section 2.2–2.3):
/// $$Q_{\text{in}}(t) = Q_{\text{out}}(t) + C_{\text{hyd}} \left(\frac{d\Phi}{dt} + \lambda_{\text{eff}} \frac{d^2\Phi}{dt^2}\right)$$
pub fn compute_proactive_extruder_flatness(
    prof: &RheologyProfile,
    q_mm3s: f64,
    dq_dt_mm3s2: f64,
    d2q_dt2_mm3s3: f64,
    temp_k: f64,
    dtemp_dt_ks: f64,
) -> ExtruderFlatnessOutput {
    let q_m3s = if q_mm3s > 0.0 { q_mm3s * 1e-9 } else { 0.0 };
    let dq_m3s2 = dq_dt_mm3s2 * 1e-9;
    let d2q_m3s3 = d2q_dt2_mm3s3 * 1e-9;
    let (p0, swell_b, lam_eff) = eval_pressure_and_swell(prof, q_m3s, temp_k);

    // Exact tangent partial derivatives dPhi/dQ and dPhi/dT
    let eps_q = 1e-13;
    let (p_qp, _, _) = eval_pressure_and_swell(prof, q_m3s + eps_q, temp_k);
    let q_minus = if q_m3s - eps_q > 1e-15 {
        q_m3s - eps_q
    } else {
        1e-15
    };
    let (p_qm, _, _) = eval_pressure_and_swell(prof, q_minus, temp_k);
    let dphi_dq = (p_qp - p_qm) / ((q_m3s + eps_q) - q_minus);

    let (a_t, da_dt) = shift_factor_at(prof, temp_k);
    let dphi_dt = p0 * (da_dt / a_t);

    // Viscoelastic barrel pressure and flat-output extruder velocity
    let dphi_time = dphi_dq * dq_m3s2 + dphi_dt * dtemp_dt_ks;
    let d2phi_time2 = dphi_dq * d2q_m3s3;
    let delta_p_inst = p0 + lam_eff * dphi_time;
    let q_in_m3s = q_m3s + prof.c_hyd_m3_pa * (dphi_time + lam_eff * d2phi_time2);
    let e_vel_mms = (q_in_m3s / prof.a_fil_m2) * 1e3;

    let tau_diff_sec = prof.c_hyd_m3_pa * dphi_dq;
    let tau_secant_sec = if q_m3s > 1e-15 {
        prof.c_hyd_m3_pa * (p0 / q_m3s)
    } else {
        tau_diff_sec
    };

    ExtruderFlatnessOutput {
        e_vel_mms,
        delta_p_pa: delta_p_inst,
        die_swell_ratio: swell_b,
        f_drive_n: delta_p_inst * prof.a_fil_m2,
        tau_diff_sec,
        tau_secant_sec,
    }
}

/// Fixed-point Q16.16 fast Carreau-Yasuda and Barus die-swell evaluator for deterministic
/// single-cycle Cortex-M4F / Cortex-A7 execution without transcendental floating-point bottlenecks.
pub struct FixedPointRheologyLut {
    /// Precomputed tangent advance time $\tau_{\text{diff}}(Q)$ in microseconds across $Q \in [0, 35]\text{ mm}^3/\text{s}$ (36 entries).
    pub tau_diff_us_table: [u32; 36],
    /// Precomputed Barus die swell ratio $B(Q)$ in `FixedQ16_16` across $Q \in [0, 35]\text{ mm}^3/\text{s}$ (36 entries).
    pub swell_q16_table: [vectra_core::fixed_point::FixedQ16_16; 36],
}

impl FixedPointRheologyLut {
    /// Builds the 36-point fixed-point lookup table for $Q \in [0, 35]\text{ mm}^3/\text{s}$ at reference temperature $T_K$.
    pub fn from_profile(prof: &RheologyProfile, temp_k: f64) -> Self {
        use vectra_core::fixed_point::FixedQ16_16;
        let mut tau_diff_us_table = [0u32; 36];
        let mut swell_q16_table = [FixedQ16_16::ONE; 36];

        for q_int in 0..36 {
            let q_mm3s = if q_int == 0 { 0.5 } else { q_int as f64 };
            let out = compute_proactive_extruder_flatness(prof, q_mm3s, 0.0, 0.0, temp_k, 0.0);
            tau_diff_us_table[q_int] = (out.tau_diff_sec * 1e6) as u32;
            swell_q16_table[q_int] = FixedQ16_16::from_f32(out.die_swell_ratio as f32);
        }
        Self {
            tau_diff_us_table,
            swell_q16_table,
        }
    }

    /// Evaluates `(tau_diff_us, die_swell_q16)` at flow rate `q_mm3s_q16` in $\mathcal{O}(1)$ integer operations
    /// without any transcendental floating-point calls.
    #[inline(always)]
    pub fn sample_fast(
        &self,
        q_mm3s_q16: vectra_core::fixed_point::FixedQ16_16,
    ) -> (u32, vectra_core::fixed_point::FixedQ16_16) {
        use vectra_core::fixed_point::FixedQ16_16;
        let raw = q_mm3s_q16.0.max(0);
        let idx = ((raw >> 16) as usize).min(34);
        let frac = (raw & 0xFFFF) as u32;
        let t0 = self.tau_diff_us_table[idx];
        let t1 = self.tau_diff_us_table[idx + 1];
        let tau_us = if t1 >= t0 {
            t0 + (((t1 - t0) * frac) >> 16)
        } else {
            t0 - (((t0 - t1) * frac) >> 16)
        };

        let s0 = self.swell_q16_table[idx].0;
        let s1 = self.swell_q16_table[idx + 1].0;
        let swell_raw = s0 + (((s1 - s0) as i64 * (frac as i64)) >> 16) as i32;
        (tau_us, FixedQ16_16(swell_raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zero_shear_viscosity_arrhenius_convergence() {
        let pla = PolymerRheologyProfile::pla();
        // At reference temperature (210C), eta_0 must equal eta_0_ref
        let eta_ref = NonNewtonianMeltSolver::zero_shear_viscosity(&pla, 210.0);
        assert!((eta_ref - pla.eta_0_ref).abs() < 1e-2);

        // Lower temperature (180C) must have strictly higher viscosity
        let eta_cold = NonNewtonianMeltSolver::zero_shear_viscosity(&pla, 180.0);
        assert!(
            eta_cold > eta_ref * 1.5,
            "Cold polymer must be significantly more viscous"
        );

        // Higher temperature (240C) must have strictly lower viscosity
        let eta_hot = NonNewtonianMeltSolver::zero_shear_viscosity(&pla, 240.0);
        assert!(
            eta_hot < eta_ref * 0.7,
            "Hot polymer must be significantly less viscous"
        );
    }

    #[test]
    fn test_shear_thinning_carreau_yasuda_power_law() {
        let pla = PolymerRheologyProfile::pla();
        let eta_0 = NonNewtonianMeltSolver::viscosity(&pla, 0.0, 210.0);
        let eta_low = NonNewtonianMeltSolver::viscosity(&pla, 10.0, 210.0);
        let eta_high = NonNewtonianMeltSolver::viscosity(&pla, 10_000.0, 210.0);

        assert!((eta_0 - pla.eta_0_ref).abs() < 1.0);
        assert!(eta_low < eta_0);
        assert!(
            eta_high < eta_low * 0.2,
            "High shear rate (10k s^-1) must show strong pseudoplastic shear thinning"
        );
        assert!(eta_high >= pla.eta_inf);
    }

    #[test]
    fn test_apparent_and_wrm_shear_rate_calculations() {
        // Q = 20 mm^3/s, R = 0.2 mm
        let q = 20.0f32;
        let r = 0.20f32;
        let gamma_app = NonNewtonianMeltSolver::apparent_shear_rate(q, r);
        let expected_app = (4.0 * 20.0) / (PI * 0.008);
        assert!((gamma_app - expected_app).abs() < 1.0);

        // For n = 0.35, wrm factor is (3*0.35 + 1) / (4*0.35) = 2.05 / 1.40 ~ 1.464
        let gamma_w = NonNewtonianMeltSolver::true_wall_shear_rate(q, r, 0.35);
        assert!(gamma_w > gamma_app);
        assert!((gamma_w / gamma_app - (2.05 / 1.40)).abs() < 1e-4);
    }

    #[test]
    fn test_backpressure_and_bagley_entrance_loss() {
        let pla = PolymerRheologyProfile::pla();
        let nozzle = NozzleGeometry::ad5m_stock_0_4mm();
        let state = NonNewtonianMeltSolver::solve_melt_state(15.0, 215.0, 25.0, &pla, &nozzle);

        // Capillary length = 1.0 mm, R = 0.2 mm -> L/R = 5
        // Bagley e = 2.0
        // p_cap = 2 * tau_w * 5 = 10 * tau_w
        // p_ent = 2 * tau_w * 2 = 4 * tau_w
        // p_tot = 14 * tau_w
        assert!((state.capillary_pressure_pa - 10.0 * state.wall_shear_stress_pa).abs() < 1e-1);
        assert!((state.entrance_pressure_pa - 4.0 * state.wall_shear_stress_pa).abs() < 1e-1);
        assert!(
            (state.total_backpressure_pa
                - (state.capillary_pressure_pa + state.entrance_pressure_pa))
                .abs()
                < 1e-1
        );
        assert!(state.total_backpressure_bar > 5.0 && state.total_backpressure_bar < 100.0);
    }

    #[test]
    fn test_die_swell_and_bead_compensation() {
        let pla = PolymerRheologyProfile::pla();
        let nozzle = NozzleGeometry::ad5m_stock_0_4mm();
        let state = NonNewtonianMeltSolver::solve_melt_state(25.0, 215.0, 25.0, &pla, &nozzle);

        assert!(state.die_swell_ratio >= 1.0);
        assert!(state.die_swell_ratio <= 1.40);

        let (comp_w, comp_h) =
            NonNewtonianMeltSolver::compensate_bead_dimensions(0.42, 0.20, state.die_swell_ratio);
        assert!(
            comp_w < 0.42,
            "Compensated width must be reduced so post-swell width equals target"
        );
        assert_eq!(comp_h, 0.20);
        assert!((comp_w * state.die_swell_ratio - 0.42).abs() < 1e-4);
    }

    #[test]
    fn test_advective_heat_loss_and_enthalpy_depletion() {
        let pla = PolymerRheologyProfile::pla();
        // At Q = 20 mm^3/s, 215C melt, 25C ambient:
        let q_dot = NonNewtonianMeltSolver::advective_heat_loss_watts(20.0, 215.0, 25.0, &pla);
        // Sensible: 1240 * 1800 * 20e-9 * 190 = 8.48 W
        // Latent: 1240 * 20e-9 * 38000 = 0.94 W
        // Total ~ 9.42 W
        assert!(
            q_dot > 8.0 && q_dot < 11.0,
            "Advective heat loss for 20 mm^3/s PLA should be ~9.4W, got {}",
            q_dot
        );
    }

    #[test]
    fn test_ad5m_motor_torque_limit_prevents_step_slipping() {
        let max_p_0 = NonNewtonianMeltSolver::ad5m_max_allowable_backpressure_pa(0.0);
        let max_p_600 = NonNewtonianMeltSolver::ad5m_max_allowable_backpressure_pa(600.0);

        // At 0 mm/s: ~37 MPa = 370 bar
        assert!(max_p_0 > 3.0e7 && max_p_0 < 4.0e7);
        // At 600 mm/s: drops to 30% of stall torque: ~11 MPa = 110 bar
        assert!(max_p_600 > 1.0e7 && max_p_600 < 1.3e7);
        assert!(max_p_600 < max_p_0);
    }
}
