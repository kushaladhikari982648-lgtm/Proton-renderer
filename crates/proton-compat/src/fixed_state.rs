//! Fixed-function state that desktop GLSL compatibility shaders consume.
//!
//! Desktop GL 1.x keeps a matrix stack and a set of current per-vertex values
//! (colour, normal, texture coordinates) that the fixed-function pipeline uses
//! implicitly. Shaders translated by [`crate::glsl`] instead declare them as
//! ordinary uniforms and attributes named `proton_*`. This module owns that state
//! and turns it into exactly the values those declarations need:
//!
//! * `proton_ModelViewMatrix`, `proton_ProjectionMatrix`,
//!   `proton_ModelViewProjectionMatrix` and `proton_NormalMatrix`,
//! * `proton_TextureMatrix[8]`, one stack per texture unit,
//! * the current colour, secondary colour, normal and texture coordinates used
//!   for `proton_ColorIn`, `proton_Normal` and `proton_MultiTexCoord0..7`.
//!
//! Everything here is CPU-side and deterministic: [`FixedState::derive`] and
//! [`plan_uniforms`] return plain data. Uploading that data with
//! `glUniform*`/`glVertexAttrib*` is the host's job and is **not** implemented
//! yet, so this module does not by itself make translated shaders draw.

use std::cell::RefCell;

use crate::glsl::Stage;
use crate::immediate::MatrixMode;
use crate::matrix::{Matrix, MatrixStack, StackError};

/// One matrix stack per texture unit, as desktop GL defines.
pub const MAX_TEXTURE_UNITS: usize = 8;
/// Desktop GL guarantees at least 32 entries in the modelview/projection stacks.
const STACK_LIMIT: usize = 32;

/// Matrices derived from the stacks, ready to be uploaded as uniforms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DerivedMatrices {
    pub modelview: Matrix,
    pub projection: Matrix,
    /// `projection * modelview`, the matrix a compatibility vertex shader uses.
    pub modelview_projection: Matrix,
    /// Column-major inverse transpose of the modelview upper-left 3x3.
    pub normal: [f32; 9],
    /// True when the modelview matrix was singular and `normal` fell back to
    /// the identity. Reporting beats silently shading with garbage normals.
    pub normal_singular: bool,
    pub texture: [Matrix; MAX_TEXTURE_UNITS],
}

/// Current per-vertex values, as set by `glColor*`, `glNormal*`, `glTexCoord*`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurrentAttributes {
    pub color: [f32; 4],
    pub secondary_color: [f32; 4],
    pub normal: [f32; 3],
    pub tex_coord: [[f64; 4]; MAX_TEXTURE_UNITS],
}

impl Default for CurrentAttributes {
    fn default() -> Self {
        Self {
            color: [1.0, 1.0, 1.0, 1.0],
            secondary_color: [0.0, 0.0, 0.0, 1.0],
            normal: [0.0, 0.0, 1.0],
            tex_coord: [[0.0, 0.0, 0.0, 1.0]; MAX_TEXTURE_UNITS],
        }
    }
}

/// Per-context fixed-function state: matrix stacks plus current values.
///
/// Desktop GL keeps one of these per context; a host must not share it between
/// contexts, and must recreate it when a context is lost.
#[derive(Clone, Debug)]
pub struct FixedState {
    selected: MatrixMode,
    modelview: MatrixStack,
    projection: MatrixStack,
    texture: Vec<MatrixStack>,
    active_unit: usize,
    attributes: CurrentAttributes,
}

impl FixedState {
    /// New state with identity stacks, exactly as a freshly created context has.
    pub fn new() -> Self {
        let texture = (0..MAX_TEXTURE_UNITS)
            .map(|_| MatrixStack::new(STACK_LIMIT))
            .collect::<Option<Vec<_>>>()
            .expect("stack limit is within bounds");
        Self {
            selected: MatrixMode::ModelView,
            modelview: MatrixStack::new(STACK_LIMIT).expect("stack limit is within bounds"),
            projection: MatrixStack::new(STACK_LIMIT).expect("stack limit is within bounds"),
            texture,
            active_unit: 0,
            attributes: CurrentAttributes::default(),
        }
    }

    pub fn matrix_mode(&mut self, mode: MatrixMode) {
        self.selected = mode;
    }

    pub fn selected_mode(&self) -> MatrixMode {
        self.selected
    }

    /// `glActiveTexture` unit selection, which chooses the texture matrix stack.
    pub fn active_texture(&mut self, unit: usize) -> Result<(), StackError> {
        if unit >= MAX_TEXTURE_UNITS {
            return Err(StackError::Overflow);
        }
        self.active_unit = unit;
        Ok(())
    }

    pub fn active_unit(&self) -> usize {
        self.active_unit
    }

    pub fn attributes(&self) -> &CurrentAttributes {
        &self.attributes
    }

    pub fn set_color(&mut self, color: [f32; 4]) {
        self.attributes.color = color;
    }

    pub fn set_secondary_color(&mut self, color: [f32; 4]) {
        self.attributes.secondary_color = color;
    }

    pub fn set_normal(&mut self, normal: [f32; 3]) {
        self.attributes.normal = normal;
    }

    pub fn set_tex_coord(&mut self, unit: usize, coord: [f64; 4]) -> Result<(), StackError> {
        if unit >= MAX_TEXTURE_UNITS {
            return Err(StackError::Overflow);
        }
        self.attributes.tex_coord[unit] = coord;
        Ok(())
    }

    pub fn load_identity(&mut self) {
        self.selected_stack().load(Matrix::IDENTITY);
    }

    pub fn load(&mut self, matrix: Matrix) {
        self.selected_stack().load(matrix);
    }

    /// Post-multiply, matching `glMultMatrix` and the `glTranslate` family.
    pub fn multiply(&mut self, matrix: Matrix) {
        self.selected_stack().multiply(matrix);
    }

    pub fn translate(&mut self, x: f64, y: f64, z: f64) {
        self.multiply(Matrix::translation(x, y, z));
    }

    pub fn scale(&mut self, x: f64, y: f64, z: f64) {
        self.multiply(Matrix::scale(x, y, z));
    }

    /// `glRotate`; a non-finite argument leaves the stack unchanged.
    pub fn rotate(&mut self, degrees: f64, x: f64, y: f64, z: f64) {
        if let Some(rotation) = Matrix::rotation(degrees, x, y, z) {
            self.multiply(rotation);
        }
    }

    pub fn ortho(&mut self, left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) {
        if let Some(matrix) = Matrix::ortho(left, right, bottom, top, near, far) {
            self.multiply(matrix);
        }
    }

    pub fn frustum(&mut self, left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) {
        if let Some(matrix) = Matrix::frustum(left, right, bottom, top, near, far) {
            self.multiply(matrix);
        }
    }

    pub fn push(&mut self) -> Result<(), StackError> {
        self.selected_stack().push()
    }

    pub fn pop(&mut self) -> Result<(), StackError> {
        self.selected_stack().pop()
    }

    pub fn current_matrix(&self) -> Matrix {
        match self.selected {
            MatrixMode::ModelView => self.modelview.current(),
            MatrixMode::Projection => self.projection.current(),
            MatrixMode::Texture => self.texture[self.active_unit].current(),
        }
    }

    /// Read the stacks and compute everything a compatibility shader needs.
    pub fn derive(&self) -> DerivedMatrices {
        let modelview = self.modelview.current();
        let projection = self.projection.current();
        let mut texture = [Matrix::IDENTITY; MAX_TEXTURE_UNITS];
        for (slot, stack) in texture.iter_mut().zip(self.texture.iter()) {
            *slot = stack.current();
        }
        let (normal, normal_singular) = inverse_transpose_3x3(&modelview);
        DerivedMatrices {
            modelview,
            projection,
            modelview_projection: projection.multiply(modelview),
            normal,
            normal_singular,
            texture,
        }
    }

    fn selected_stack(&mut self) -> &mut MatrixStack {
        match self.selected {
            MatrixMode::ModelView => &mut self.modelview,
            MatrixMode::Projection => &mut self.projection,
            MatrixMode::Texture => &mut self.texture[self.active_unit],
        }
    }
}

impl Default for FixedState {
    fn default() -> Self {
        Self::new()
    }
}

thread_local! {
    /// Fixed-function state of the context current on this thread.
    ///
    /// Thread-local mirrors GL's own threading rule but does not follow a context
    /// that migrates between threads; call [`reset_current`] when it changes.
    static CURRENT: RefCell<FixedState> = RefCell::new(FixedState::new());
}

/// Mutate the current thread's fixed-function state.
pub fn with_current<R>(apply: impl FnOnce(&mut FixedState) -> R) -> R {
    CURRENT.with(|state| apply(&mut state.borrow_mut()))
}

/// Copy of the current thread's state, so a caller can read it without holding
/// the borrow across GL calls.
pub fn snapshot() -> FixedState {
    CURRENT.with(|state| state.borrow().clone())
}

/// Restore default state for a newly current context.
pub fn reset_current() {
    CURRENT.with(|state| *state.borrow_mut() = FixedState::new());
}

/// A uniform value in the layout `glUniform*` expects (column-major matrices).
#[derive(Clone, Debug, PartialEq)]
pub enum UniformValue {
    Mat4([f32; 16]),
    Mat4Array(Vec<[f32; 16]>),
    Mat3([f32; 9]),
    Vec4([f32; 4]),
    /// A `vec4` array, uploaded as one `glUniform4fv` with a count. Lighting
    /// packs its lights this way so the fixed-function shader can loop them.
    Vec4Array(Vec<[f32; 4]>),
    Float(f32),
    /// An `int` uniform, used for GL enum values the shader switches on.
    Int(i32),
}

/// One uniform the host must upload before drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct UniformBinding {
    pub name: &'static str,
    pub value: UniformValue,
}

/// Where an attribute's data comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AttributeValue {
    /// A constant value from current state (colour, normal, texture coordinate).
    Current([f32; 4]),
    /// One value per vertex, supplied by the draw call.
    PerVertex,
}

/// One vertex attribute the host must bind before drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttributeBinding {
    pub name: &'static str,
    pub value: AttributeValue,
}

fn to_f32(matrix: Matrix) -> [f32; 16] {
    let mut out = [0.0_f32; 16];
    for (slot, value) in out.iter_mut().zip(matrix.0.iter()) {
        *slot = *value as f32;
    }
    out
}

/// Inverse transpose of the upper-left 3x3, returned column-major.
///
/// A singular matrix (a zero scale, for instance) cannot define normals; the
/// identity is returned and `true` is reported so the host can log it.
pub(crate) fn inverse_transpose_3x3(matrix: &Matrix) -> ([f32; 9], bool) {
    let m = |row: usize, col: usize| matrix.0[col * 4 + row];
    // Row-major 3x3 copy: a[row * 3 + col].
    let a = [
        m(0, 0), m(0, 1), m(0, 2),
        m(1, 0), m(1, 1), m(1, 2),
        m(2, 0), m(2, 1), m(2, 2),
    ];
    let determinant = a[0] * (a[4] * a[8] - a[5] * a[7])
        - a[1] * (a[3] * a[8] - a[5] * a[6])
        + a[2] * (a[3] * a[7] - a[4] * a[6]);
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return ([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], true);
    }
    let inv = 1.0 / determinant;
    // Row-major inverse. Because the normal matrix is its transpose, laying this
    // out column-major for glUniformMatrix3fv is the same byte sequence.
    let inverse = [
        (a[4] * a[8] - a[5] * a[7]) * inv,
        (a[2] * a[7] - a[1] * a[8]) * inv,
        (a[1] * a[5] - a[2] * a[4]) * inv,
        (a[5] * a[6] - a[3] * a[8]) * inv,
        (a[0] * a[8] - a[2] * a[6]) * inv,
        (a[2] * a[3] - a[0] * a[5]) * inv,
        (a[3] * a[7] - a[4] * a[6]) * inv,
        (a[1] * a[6] - a[0] * a[7]) * inv,
        (a[0] * a[4] - a[1] * a[3]) * inv,
    ];
    let mut out = [0.0_f32; 9];
    for (slot, value) in out.iter_mut().zip(inverse.iter()) {
        *slot = *value as f32;
    }
    (out, false)
}

/// Build the uniform bindings a translated shader declared.
///
/// Names it does not recognise are skipped: an unknown `proton_` uniform means a
/// newer translator, and silently inventing a value would be worse than leaving
/// the uniform at its default.
pub fn plan_uniforms(names: &[&'static str], derived: &DerivedMatrices) -> Vec<UniformBinding> {
    let mut bindings = Vec::with_capacity(names.len());
    for name in names {
        let value = match *name {
            "proton_ModelViewMatrix" => UniformValue::Mat4(to_f32(derived.modelview)),
            "proton_ProjectionMatrix" => UniformValue::Mat4(to_f32(derived.projection)),
            "proton_ModelViewProjectionMatrix" => {
                UniformValue::Mat4(to_f32(derived.modelview_projection))
            }
            "proton_NormalMatrix" => UniformValue::Mat3(derived.normal),
            "proton_TextureMatrix" => {
                UniformValue::Mat4Array(derived.texture.iter().copied().map(to_f32).collect())
            }
            _ => continue,
        };
        bindings.push(UniformBinding { name, value });
    }
    bindings
}

/// Build the attribute bindings a translated shader declared.
pub fn plan_attributes(
    names: &[&'static str],
    attributes: &CurrentAttributes,
) -> Vec<AttributeBinding> {
    let mut bindings = Vec::with_capacity(names.len());
    for name in names {
        let value = match *name {
            // Positions come from the draw call, not from current state.
            "proton_Vertex" => AttributeValue::PerVertex,
            "proton_Normal" => {
                let [x, y, z] = attributes.normal;
                AttributeValue::Current([x, y, z, 1.0])
            }
            "proton_ColorIn" => AttributeValue::Current(attributes.color),
            _ => {
                if let Some(unit) = multi_tex_coord_unit(name) {
                    let [s, t, r, q] = attributes.tex_coord[unit];
                    AttributeValue::Current([s as f32, t as f32, r as f32, q as f32])
                } else {
                    continue;
                }
            }
        };
        bindings.push(AttributeBinding { name, value });
    }
    bindings
}

fn multi_tex_coord_unit(name: &str) -> Option<usize> {
    let index = name.strip_prefix("proton_MultiTexCoord")?;
    if index.len() != 1 {
        return None;
    }
    let unit = index.as_bytes()[0].checked_sub(b'0')? as usize;
    (unit < MAX_TEXTURE_UNITS).then_some(unit)
}

/// Everything the host needs before submitting a draw with a translated shader.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawPlan {
    pub stage: Stage,
    pub uniforms: Vec<UniformBinding>,
    pub attributes: Vec<AttributeBinding>,
    /// Set when the modelview matrix was singular; normals are then meaningless.
    pub normal_singular: bool,
}

/// Combine a translated shader's declarations with the current state.
pub fn draw_plan(
    stage: Stage,
    uniforms: &[&'static str],
    attributes: &[&'static str],
    state: &FixedState,
) -> DrawPlan {
    let derived = state.derive();
    DrawPlan {
        stage,
        uniforms: plan_uniforms(uniforms, &derived),
        attributes: plan_attributes(attributes, state.attributes()),
        normal_singular: derived.normal_singular,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "expected {expected}, got {actual}");
    }

    #[test]
    fn a_fresh_state_is_all_identity() {
        let state = FixedState::new();
        let derived = state.derive();
        assert_eq!(derived.modelview, Matrix::IDENTITY);
        assert_eq!(derived.projection, Matrix::IDENTITY);
        assert_eq!(derived.modelview_projection, Matrix::IDENTITY);
        assert_eq!(derived.normal, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        assert!(!derived.normal_singular);
        assert_eq!(state.attributes().color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(state.selected_mode(), MatrixMode::ModelView);
    }

    #[test]
    fn translate_post_multiplies_like_desktop_gl() {
        let mut state = FixedState::new();
        state.translate(1.0, 2.0, 3.0);
        let origin = state.current_matrix().transform([0.0, 0.0, 0.0, 1.0]);
        assert_close(origin[0], 1.0);
        assert_close(origin[1], 2.0);
        assert_close(origin[2], 3.0);

        // A point already at 1,0,0 moves by the same amount: M = I * T.
        let point = state.current_matrix().transform([1.0, 0.0, 0.0, 1.0]);
        assert_close(point[0], 2.0);
    }

    #[test]
    fn transform_order_matters_and_matches_the_stack() {
        // Rotate 90 degrees about Z, then translate +X: the translation is
        // rotated too (T is applied first in object space).
        let mut rotated_then_moved = FixedState::new();
        rotated_then_moved.rotate(90.0, 0.0, 0.0, 1.0);
        rotated_then_moved.translate(1.0, 0.0, 0.0);
        let a = rotated_then_moved.current_matrix().transform([0.0, 0.0, 0.0, 1.0]);

        let mut moved_then_rotated = FixedState::new();
        moved_then_rotated.translate(1.0, 0.0, 0.0);
        moved_then_rotated.rotate(90.0, 0.0, 0.0, 1.0);
        let b = moved_then_rotated.current_matrix().transform([0.0, 0.0, 0.0, 1.0]);

        assert!(a[0].abs() < 1e-9, "rotated translation should stay on the Y axis: {a:?}");
        assert_close(a[1], 1.0);
        assert_close(b[0], 1.0);
        assert!(b[1].abs() < 1e-9);
    }

    #[test]
    fn push_and_pop_restore_each_stack_independently() {
        let mut state = FixedState::new();
        state.push().unwrap();
        state.translate(5.0, 0.0, 0.0);
        state.matrix_mode(MatrixMode::Projection);
        state.push().unwrap();
        state.ortho(-1.0, 1.0, -1.0, 1.0, 0.1, 100.0);

        state.matrix_mode(MatrixMode::ModelView);
        state.pop().unwrap();
        state.matrix_mode(MatrixMode::Projection);
        state.pop().unwrap();

        let derived = state.derive();
        assert_eq!(derived.modelview, Matrix::IDENTITY);
        assert_eq!(derived.projection, Matrix::IDENTITY);
        assert_eq!(
            state.pop().unwrap_err(),
            StackError::Underflow,
            "popping the base entry must fail instead of corrupting the stack"
        );
    }

    #[test]
    fn modelview_projection_is_projection_times_modelview() {
        let mut state = FixedState::new();
        state.matrix_mode(MatrixMode::Projection);
        state.ortho(-2.0, 2.0, -1.0, 1.0, 1.0, 10.0);
        state.matrix_mode(MatrixMode::ModelView);
        state.translate(0.0, 0.0, -5.0);

        let derived = state.derive();
        assert_eq!(
            derived.modelview_projection,
            derived.projection.multiply(derived.modelview)
        );
        // The origin of the world sits at the centre of an ortho frustum.
        let clip = derived.modelview_projection.transform([0.0, 0.0, 0.0, 1.0]);
        assert!(clip[0].abs() < 1e-9);
        assert!(clip[1].abs() < 1e-9);
        assert_close(clip[3], 1.0);
    }

    #[test]
    fn normal_matrix_is_the_inverse_transpose() {
        // Non-uniform scale: the inverse transpose is 1/scale, not scale.
        let mut state = FixedState::new();
        state.scale(2.0, 1.0, 1.0);
        let derived = state.derive();
        assert!(!derived.normal_singular);
        #[rustfmt::skip]
        let expected = [0.5, 0.0, 0.0,
                        0.0, 1.0, 0.0,
                        0.0, 0.0, 1.0];
        for (actual, want) in derived.normal.iter().zip(expected.iter()) {
            assert!((actual - want).abs() < 1e-6, "{:?} != {:?}", derived.normal, expected);
        }

        // A rotation has an orthonormal normal matrix, so it is unchanged.
        let mut rotated = FixedState::new();
        rotated.rotate(30.0, 0.0, 1.0, 0.0);
        let rotation = rotated.current_matrix();
        let normals = rotated.derive().normal;
        let expected_rotation = [rotation.0[0], rotation.0[1], rotation.0[2],
            rotation.0[4], rotation.0[5], rotation.0[6],
            rotation.0[8], rotation.0[9], rotation.0[10]];
        for (actual, want) in normals.iter().zip(expected_rotation.iter()) {
            assert!((actual - *want as f32).abs() < 1e-6);
        }
    }

    #[test]
    fn singular_modelview_reports_instead_of_producing_nan() {
        let mut state = FixedState::new();
        state.scale(0.0, 1.0, 1.0);
        let derived = state.derive();
        assert!(derived.normal_singular);
        assert_eq!(derived.normal, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        assert!(derived.normal.iter().all(|value| value.is_finite()));
    }

    #[test]
    fn texture_matrices_are_per_unit() {
        let mut state = FixedState::new();
        state.matrix_mode(MatrixMode::Texture);
        state.translate(0.5, 0.25, 0.0); // unit 0
        state.active_texture(1).unwrap();
        state.scale(2.0, 2.0, 1.0); // unit 1
        let derived = state.derive();
        assert_close(derived.texture[0].0[12], 0.5);
        assert_close(derived.texture[0].0[13], 0.25);
        assert_close(derived.texture[1].0[0], 2.0);
        assert_close(derived.texture[1].0[12], 0.0);
        assert_eq!(derived.texture[2], Matrix::IDENTITY);
        assert_eq!(state.active_texture(MAX_TEXTURE_UNITS), Err(StackError::Overflow));
    }

    #[test]
    fn uniform_plan_matches_the_declarations() {
        let mut state = FixedState::new();
        state.translate(0.0, 0.0, -4.0);
        let derived = state.derive();

        let names = [
            "proton_ModelViewProjectionMatrix",
            "proton_ModelViewMatrix",
            "proton_NormalMatrix",
            "proton_TextureMatrix",
            "something_else",
        ];
        let bindings = plan_uniforms(&names, &derived);
        assert_eq!(bindings.len(), 4, "unknown names are skipped");
        assert_eq!(bindings[0].name, "proton_ModelViewProjectionMatrix");
        match &bindings[0].value {
            UniformValue::Mat4(values) => assert!((values[14] + 4.0).abs() < 1e-6),
            other => panic!("expected a mat4, got {other:?}"),
        }
        match &bindings[3].value {
            UniformValue::Mat4Array(values) => assert_eq!(values.len(), MAX_TEXTURE_UNITS),
            other => panic!("expected a mat4 array, got {other:?}"),
        }
    }

    #[test]
    fn attribute_plan_uses_current_values() {
        let mut state = FixedState::new();
        state.set_color([1.0, 0.0, 0.0, 1.0]);
        state.set_normal([0.0, 1.0, 0.0]);
        state.set_tex_coord(2, [0.25, 0.5, 0.0, 1.0]).unwrap();

        let bindings = plan_attributes(
            &["proton_Vertex", "proton_ColorIn", "proton_Normal", "proton_MultiTexCoord2", "nope"],
            state.attributes(),
        );
        assert_eq!(bindings.len(), 4);
        assert_eq!(bindings[0].value, AttributeValue::PerVertex);
        assert_eq!(bindings[1].value, AttributeValue::Current([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(bindings[2].value, AttributeValue::Current([0.0, 1.0, 0.0, 1.0]));
        assert_eq!(bindings[3].value, AttributeValue::Current([0.25, 0.5, 0.0, 1.0]));
        assert_eq!(state.set_tex_coord(MAX_TEXTURE_UNITS, [0.0; 4]), Err(StackError::Overflow));
    }

    #[test]
    fn draw_plan_combines_stage_declarations_and_state() {
        let mut state = FixedState::new();
        state.translate(2.0, 0.0, 0.0);
        let plan = draw_plan(
            Stage::Vertex,
            &["proton_ModelViewProjectionMatrix", "proton_TextureMatrix"],
            &["proton_Vertex", "proton_ColorIn"],
            &state,
        );
        assert_eq!(plan.stage, Stage::Vertex);
        assert_eq!(plan.uniforms.len(), 2);
        assert_eq!(plan.attributes.len(), 2);
        assert!(!plan.normal_singular);
    }
}
