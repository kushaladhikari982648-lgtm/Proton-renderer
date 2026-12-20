//! Fixed-function fog state (desktop GL 1.1 §2.14.2).
//!
//! GLES has no fog, so the fixed-function shader computes the fog factor and
//! mixes it in. This module owns the state and the equations; [`Fog::factor`] is
//! the CPU reference for the same formula the shader implements.
//!
//! The factor is desktop GL's `f`: **1 means no fog** and 0 means the fragment is
//! entirely `GL_FOG_COLOR`, mixed as `C = f * C_in + (1 - f) * C_fog`. `GL_FOG_MODE`
//! selects linear, exponential or squared-exponential falloff. `GL_FOG_HINT` is
//! accepted by the entry point and ignored, as it changes quality only.

use crate::fixed_state::{UniformBinding, UniformValue};

pub const GL_FOG: u32 = 0x0B60;
pub const GL_FOG_MODE: u32 = 0x0B65;
pub const GL_FOG_START: u32 = 0x0B63;
pub const GL_FOG_END: u32 = 0x0B64;
pub const GL_FOG_DENSITY: u32 = 0x0B62;
pub const GL_FOG_COLOR: u32 = 0x0B66;
pub const GL_LINEAR: u32 = 0x2601;
pub const GL_EXP: u32 = 0x0800;
pub const GL_EXP2: u32 = 0x0801;

/// Fog falloff mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FogMode {
    Linear,
    Exp,
    Exp2,
}

impl FogMode {
    pub fn from_gl(mode: u32) -> Option<Self> {
        match mode {
            GL_LINEAR => Some(Self::Linear),
            GL_EXP => Some(Self::Exp),
            GL_EXP2 => Some(Self::Exp2),
            _ => None,
        }
    }

    /// The value the shader switches on, matching the GL enum for readability.
    pub fn to_gl(self) -> u32 {
        match self {
            Self::Linear => GL_LINEAR,
            Self::Exp => GL_EXP,
            Self::Exp2 => GL_EXP2,
        }
    }
}

/// `GL_INVALID_VALUE` in the one case fog can produce it: a negative density.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FogError {
    InvalidValue,
}

impl FogError {
    pub fn gl_error(self) -> u32 {
        0x0501 // GL_INVALID_VALUE
    }
}

/// Fog state for one context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    pub enabled: bool,
    pub mode: FogMode,
    pub start: f32,
    pub end: f32,
    pub density: f32,
    pub color: [f32; 4],
}

impl Default for Fog {
    fn default() -> Self {
        Self::new()
    }
}

impl Fog {
    pub fn new() -> Self {
        // GL 1.1 defaults: off, linear, start 0, end 1, density 1, black.
        Self {
            enabled: false,
            mode: FogMode::Linear,
            start: 0.,
            end: 1.,
            density: 1.,
            color: [0., 0., 0., 1.],
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn set_mode(&mut self, mode: u32) -> Result<(), FogError> {
        match FogMode::from_gl(mode) {
            Some(mode) => {
                self.mode = mode;
                Ok(())
            }
            // An unknown mode is reported by the entry point as GL_INVALID_ENUM;
            // this method only has to leave the state untouched.
            None => Ok(()),
        }
    }

    pub fn set_density(&mut self, density: f32) -> Result<(), FogError> {
        if !density.is_finite() || density < 0. {
            return Err(FogError::InvalidValue);
        }
        self.density = density;
        Ok(())
    }

    /// Desktop GL's fog factor `f` for a fragment at eye-space depth `depth`: 1 is
    /// clear, 0 is fully fogged.
    pub fn factor(&self, depth: f32) -> f32 {
        self.factor_with(self.mode, depth)
    }

    /// The same equation for an explicit mode, which is what the tests use to
    /// pin all three curves at once.
    pub fn factor_with(&self, mode: FogMode, depth: f32) -> f32 {
        if !depth.is_finite() {
            return 0.;
        }
        let coverage = match mode {
            FogMode::Linear => {
                if self.end == self.start {
                    // A degenerate range is GL's "step at end": everything before
                    // it is clear, everything after is fully fogged.
                    if depth >= self.end { 1. } else { 0. }
                } else {
                    ((self.end - depth) / (self.end - self.start)).clamp(0., 1.)
                }
            }
            FogMode::Exp => (-self.density * depth).exp(),
            FogMode::Exp2 => (-(self.density * depth).powi(2)).exp(),
        };
        coverage.clamp(0., 1.)
    }

    /// The fogged colour, the CPU reference for what the fragment shader does.
    pub fn apply(&self, color: [f32; 4], depth: f32) -> [f32; 4] {
        if !self.enabled {
            return color;
        }
        let coverage = self.factor(depth);
        let mut out = [0.0_f32; 4];
        for channel in 0..3 {
            out[channel] = color[channel] * coverage + self.color[channel] * (1. - coverage);
        }
        out[3] = color[3];
        out
    }

    /// Uniforms the fixed-function shader reads. The mode travels as a float in
    /// `w` so one `vec4` carries start, end, density and mode.
    pub fn uniforms(&self) -> Vec<UniformBinding> {
        vec![
            UniformBinding { name: "proton_FogColor", value: UniformValue::Vec4(self.color) },
            UniformBinding {
                name: "proton_FogParams",
                value: UniformValue::Vec4([self.start, self.end, self.density, self.mode.to_gl() as f32]),
            },
        ]
    }

    /// Whether the shader must carry fog code at all.
    pub fn active(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_gl_specification() {
        let fog = Fog::new();
        assert!(!fog.enabled);
        assert_eq!(fog.mode, FogMode::Linear);
        assert_eq!((fog.start, fog.end, fog.density), (0., 1., 1.));
        assert_eq!(fog.color, [0., 0., 0., 1.]);
        assert!(!fog.active());
    }

    #[test]
    fn linear_fog_ramps_between_start_and_end() {
        let mut fog = Fog::new();
        fog.start = 10.;
        fog.end = 20.;
        assert_eq!(fog.factor(5.), 1., "in front of the near plane: no fog");
        assert_eq!(fog.factor(10.), 1., "at start the fog factor is still 1 (clear)");
        assert!((fog.factor(15.) - 0.5).abs() < 1e-6, "halfway is half way to full fog");
        assert_eq!(fog.factor(20.), 0.);
        assert_eq!(fog.factor(30.), 0., "beyond end: fully fogged");
    }

    #[test]
    fn exponential_modes_decay_with_density() {
        let mut fog = Fog::new();
        fog.mode = FogMode::Exp;
        fog.density = 0.5;
        // exp(-0.5 * 2) = exp(-1)
        assert!((fog.factor(2.) - (-1.0_f32).exp()).abs() < 1e-6);

        fog.mode = FogMode::Exp2;
        // exp(-(0.5 * 2)^2) = exp(-1) as well, by construction.
        assert!((fog.factor(2.) - (-1.0_f32).exp()).abs() < 1e-6);
        // Denser fog covers more at the same depth.
        fog.density = 1.;
        assert!(fog.factor(2.) < fog.factor(1.));

        assert_eq!(fog.set_density(-1.), Err(FogError::InvalidValue));
        assert_eq!(fog.set_density(f32::INFINITY), Err(FogError::InvalidValue));
        assert_eq!(FogError::InvalidValue.gl_error(), 0x0501);
    }

    #[test]
    fn a_degenerate_linear_range_does_not_divide_by_zero() {
        let mut fog = Fog::new();
        fog.start = 5.;
        fog.end = 5.;
        assert_eq!(fog.factor(4.9), 0.);
        assert_eq!(fog.factor(5.), 1.);
        assert_eq!(fog.factor(f32::NAN), 0., "a non-finite depth is treated as clear");
    }

    #[test]
    fn applying_fog_mixes_towards_the_fog_colour_and_keeps_alpha() {
        let mut fog = Fog::new();
        fog.enabled = true;
        fog.start = 0.;
        fog.end = 10.;
        fog.color = [0.1, 0.2, 0.3, 1.];

        // Disabled fog is a pass-through.
        let unfogged = Fog::new().apply([1., 1., 1., 0.5], 10.);
        assert_eq!(unfogged, [1., 1., 1., 0.5]);

        // At the near end the factor is 1, so the original colour shows through
        // and alpha is untouched.
        let near = fog.apply([1., 0., 0., 0.25], 0.);
        assert_eq!(near, [1., 0., 0., 0.25]);

        // At the far end the fragment is entirely the fog colour, alpha included.
        let far = fog.apply([1., 0., 0., 0.25], 10.);
        assert!((far[0] - 0.1).abs() < 1e-6, "red: {}", far[0]);
        assert!((far[1] - 0.2).abs() < 1e-6);
        assert_eq!(far[3], 0.25, "fog does not change alpha");
    }

    #[test]
    fn uniforms_carry_start_end_density_and_mode() {
        let mut fog = Fog::new();
        fog.start = 4.;
        fog.end = 64.;
        fog.density = 0.25;
        fog.mode = FogMode::Exp2;
        let uniforms = fog.uniforms();
        let params = uniforms.iter().find(|b| b.name == "proton_FogParams").map(|b| &b.value);
        assert_eq!(
            params,
            Some(&UniformValue::Vec4([4., 64., 0.25, GL_EXP2 as f32])),
            "the shader switches on the GL enum carried in w"
        );
        assert_eq!(FogMode::from_gl(GL_EXP), Some(FogMode::Exp));
        assert_eq!(FogMode::from_gl(0x1234), None);
        assert_eq!(FogMode::Linear.to_gl(), GL_LINEAR);
    }
}
