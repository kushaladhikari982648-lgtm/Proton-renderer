//! Fixed-function alpha test (desktop GL 1.1 §2.14.3).
//!
//! GLES 2 and 3 removed `glAlphaFunc`; the replacement is `discard` in the
//! fragment shader. The generated fragment stage compares
//! `proton_Color.a` against a reference using a function passed as a uniform, so
//! changing `glAlphaFunc` does **not** need a relink. [`AlphaFunc::passes`] is the
//! CPU reference for the same eight comparisons.

use crate::fixed_state::{UniformBinding, UniformValue};

pub const GL_ALPHA_TEST: u32 = 0x0BC0;
pub const GL_NEVER: u32 = 0x0200;
pub const GL_LESS: u32 = 0x0201;
pub const GL_EQUAL: u32 = 0x0202;
pub const GL_LEQUAL: u32 = 0x0203;
pub const GL_GREATER: u32 = 0x0204;
pub const GL_NOTEQUAL: u32 = 0x0205;
pub const GL_GEQUAL: u32 = 0x0206;
pub const GL_ALWAYS: u32 = 0x0207;

/// The eight `glAlphaFunc` comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaFunc {
    Never,
    Less,
    Equal,
    Lequal,
    Greater,
    Notequal,
    Gequal,
    Always,
}

impl AlphaFunc {
    pub fn from_gl(func: u32) -> Option<Self> {
        match func {
            GL_NEVER => Some(Self::Never),
            GL_LESS => Some(Self::Less),
            GL_EQUAL => Some(Self::Equal),
            GL_LEQUAL => Some(Self::Lequal),
            GL_GREATER => Some(Self::Greater),
            GL_NOTEQUAL => Some(Self::Notequal),
            GL_GEQUAL => Some(Self::Gequal),
            GL_ALWAYS => Some(Self::Always),
            _ => None,
        }
    }

    /// The GL enum itself, which is what the fragment shader switches on.
    pub fn to_gl(self) -> u32 {
        match self {
            Self::Never => GL_NEVER,
            Self::Less => GL_LESS,
            Self::Equal => GL_EQUAL,
            Self::Lequal => GL_LEQUAL,
            Self::Greater => GL_GREATER,
            Self::Notequal => GL_NOTEQUAL,
            Self::Gequal => GL_GEQUAL,
            Self::Always => GL_ALWAYS,
        }
    }

    /// Whether a fragment with alpha `value` survives the test.
    pub fn passes(self, value: f32, reference: f32) -> bool {
        match self {
            Self::Never => false,
            Self::Less => value < reference,
            Self::Equal => value == reference,
            Self::Lequal => value <= reference,
            Self::Greater => value > reference,
            Self::Notequal => value != reference,
            Self::Gequal => value >= reference,
            Self::Always => true,
        }
    }
}

/// `GL_INVALID_VALUE` for a reference outside `[0, 1]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaTestError {
    InvalidValue,
}

impl AlphaTestError {
    pub fn gl_error(self) -> u32 {
        0x0501 // GL_INVALID_VALUE
    }
}

/// Alpha-test state for one context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlphaTest {
    pub enabled: bool,
    pub func: AlphaFunc,
    pub reference: f32,
}

impl Default for AlphaTest {
    fn default() -> Self {
        Self::new()
    }
}

impl AlphaTest {
    pub fn new() -> Self {
        // GL 1.1 defaults: off, GL_ALWAYS, reference 0.
        Self { enabled: false, func: AlphaFunc::Always, reference: 0. }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn set_func(&mut self, func: u32) -> Option<AlphaFunc> {
        let func = AlphaFunc::from_gl(func)?;
        self.func = func;
        Some(func)
    }

    /// GL clamps the reference into `[0, 1]`; some drivers instead raise
    /// `GL_INVALID_VALUE`. Reporting is the honest choice: a caller that passes
    /// 1.5 gets an error and the state keeps its previous value.
    pub fn set_reference(&mut self, reference: f32) -> Result<(), AlphaTestError> {
        if !(0.0..=1.0).contains(&reference) {
            return Err(AlphaTestError::InvalidValue);
        }
        self.reference = reference;
        Ok(())
    }

    /// Whether a fragment with alpha `value` survives the whole state, including
    /// the enable flag. This is the CPU reference for the shader.
    pub fn accepts(&self, value: f32) -> bool {
        !self.enabled || self.func.passes(value, self.reference)
    }

    /// Uniforms the fragment shader reads.
    pub fn uniforms(&self) -> Vec<UniformBinding> {
        vec![
            UniformBinding { name: "proton_AlphaFunc", value: UniformValue::Int(self.func.to_gl() as i32) },
            UniformBinding { name: "proton_AlphaRef", value: UniformValue::Float(self.reference) },
        ]
    }

    /// Whether the shader must carry the alpha-test code path.
    pub fn active(&self) -> bool {
        // `GL_ALWAYS` never discards, and `GL_NEVER` discards everything; both are
        // handled by the uniform, so the shader only needs the branch when the
        // test can actually change the outcome.
        self.enabled && self.func != AlphaFunc::Always
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_gl_specification() {
        let test = AlphaTest::new();
        assert!(!test.enabled);
        assert_eq!(test.func, AlphaFunc::Always);
        assert_eq!(test.reference, 0.);
        assert!(!test.active(), "a disabled test costs the shader nothing");
        assert!(test.accepts(0.) && test.accepts(1.));
    }

    #[test]
    fn every_comparison_matches_its_name() {
        let cases = [
            (GL_NEVER, false, false),
            (GL_LESS, true, false),
            (GL_EQUAL, false, true),
            (GL_LEQUAL, true, true),
            (GL_GREATER, false, false),
            (GL_NOTEQUAL, true, false),
            (GL_GEQUAL, false, true),
            (GL_ALWAYS, true, true),
        ];
        for (func, below_expected, equal_expected) in cases {
            let parsed = AlphaFunc::from_gl(func).expect("known function");
            assert_eq!(parsed.to_gl(), func, "the enum round-trips");
            assert_eq!(
                parsed.passes(0.25, 0.5),
                below_expected,
                "{parsed:?} at a value below the reference"
            );
            assert_eq!(
                parsed.passes(0.5, 0.5),
                equal_expected,
                "{parsed:?} at exactly the reference"
            );
        }
        assert_eq!(AlphaFunc::from_gl(0x1234), None);
    }

    #[test]
    fn the_reference_is_validated_and_the_state_kept_on_error() {
        let mut test = AlphaTest::new();
        assert_eq!(test.set_reference(0.1), Ok(()));
        assert_eq!(test.reference, 0.1);
        assert_eq!(test.set_reference(1.5), Err(AlphaTestError::InvalidValue));
        assert_eq!(test.reference, 0.1, "a rejected reference leaves the old one");
        assert_eq!(test.set_reference(-0.1), Err(AlphaTestError::InvalidValue));
        assert_eq!(test.set_reference(f32::NAN), Err(AlphaTestError::InvalidValue));
        assert_eq!(AlphaTestError::InvalidValue.gl_error(), 0x0501);
    }

    #[test]
    fn the_enable_flag_gates_the_whole_test() {
        let mut test = AlphaTest::new();
        test.set_func(GL_GREATER);
        test.set_reference(0.5).expect("in range");
        // Disabled: everything passes even though GREATER would reject this.
        assert!(!test.enabled);
        assert!(test.accepts(0.1));
        test.set_enabled(true);
        assert!(!test.accepts(0.1));
        assert!(test.accepts(0.9));
        assert!(test.active());
        assert_eq!(test.set_func(0x1234), None, "an unknown function is reported");
        assert_eq!(test.func, AlphaFunc::Greater, "and the state is unchanged");
    }

    #[test]
    fn uniforms_pass_the_enum_and_reference() {
        let mut test = AlphaTest::new();
        test.set_enabled(true);
        test.set_func(GL_GEQUAL);
        test.set_reference(0.4).expect("in range");
        let uniforms = test.uniforms();
        assert_eq!(
            uniforms[0],
            UniformBinding { name: "proton_AlphaFunc", value: UniformValue::Int(GL_GEQUAL as i32) }
        );
        assert_eq!(
            uniforms[1],
            UniformBinding { name: "proton_AlphaRef", value: UniformValue::Float(0.4) }
        );
    }
}
