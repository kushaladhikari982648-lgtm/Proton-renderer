//! Desktop GL fixed-function entry points that drive [`FixedState`], plus the
//! GL-backed upload of the resulting plan.
//!
//! Enabled by the `experimental-fixed-state` feature. It defines the same
//! desktop entry points (`glMatrixMode`, `glTranslate*`, `glColor*`, …) as the
//! `experimental-legacy-ffi` recorder, so the two features are mutually
//! exclusive; `lib.rs` rejects enabling both.
//!
//! Everything here is state plus submission:
//!
//! * matrix and attribute calls write into a thread-local [`FixedState`],
//! * [`proton_state_flush`] builds a [`DrawPlan`] from that state and uploads it
//!   to the named program through the existing GLES forwarders,
//! * [`proton_state_active_texture`] selects the texture unit, because
//!   `glActiveTexture` is already forwarded by the crate and cannot be
//!   redefined here.
//!
//! While a display list is being compiled, every entry point below hands its
//! operation to [`crate::list_entry::record`] instead of applying it, which is
//! what `GL_COMPILE` means. `GL_COMPILE_AND_EXECUTE` keeps executing.
//!
//! The state is thread-local, which matches GL's "context must be current on the
//! calling thread" rule but does not follow contexts that move between threads:
//! call [`proton_state_reset`] when the current context changes.

use crate::display_list::ListOp;
use crate::fixed_state::{DerivedMatrices, FixedState};
use crate::immediate::MatrixMode;
use crate::matrix::{Matrix, StackError};

const GL_INVALID_ENUM: u32 = 0x0500;
const GL_STACK_OVERFLOW: u32 = 0x0503;
const GL_STACK_UNDERFLOW: u32 = 0x0504;
const GL_TEXTURE0: u32 = 0x84C0;

const GL_MODELVIEW: u32 = 0x1700;
const GL_PROJECTION: u32 = 0x1701;
const GL_TEXTURE: u32 = 0x1702;

/// The state lives in `fixed_state`, so the draw path and these entry points
/// share one source of truth.
fn with_state<R>(apply: impl FnOnce(&mut FixedState) -> R) -> R {
    crate::fixed_state::with_current(apply)
}

fn report_stack(result: Result<(), StackError>) {
    match result {
        Ok(()) => {}
        Err(StackError::Overflow) => crate::record_error_code(GL_STACK_OVERFLOW),
        Err(StackError::Underflow) => crate::record_error_code(GL_STACK_UNDERFLOW),
    }
}

unsafe fn matrix_from_f32(source: *const f32) -> Option<Matrix> {
    if source.is_null() {
        return None;
    }
    let mut values = [0.0_f64; 16];
    for (index, slot) in values.iter_mut().enumerate() {
        // SAFETY: the caller guarantees 16 readable floats.
        *slot = unsafe { *source.add(index) } as f64;
    }
    Some(Matrix(values))
}

unsafe fn matrix_from_f64(source: *const f64) -> Option<Matrix> {
    if source.is_null() {
        return None;
    }
    let mut values = [0.0_f64; 16];
    for (index, slot) in values.iter_mut().enumerate() {
        // SAFETY: the caller guarantees 16 readable doubles.
        *slot = unsafe { *source.add(index) };
    }
    Some(Matrix(values))
}

/// Current derived matrices, for tests and for hosts that want to inspect state
/// without uploading anything.
pub fn derived_matrices() -> DerivedMatrices {
    crate::fixed_state::snapshot().derive()
}

/// Restore a fresh default state. Call this whenever the current context changes.
#[no_mangle]
pub extern "system" fn proton_state_reset() {
    crate::fixed_state::reset_current();
    crate::state_glue::invalidate_cache();
}

/// Select the active texture unit (which selects the texture matrix stack and
/// the target of `glTexCoord4f`). Returns 1 on success, 0 for an invalid unit.
#[no_mangle]
pub extern "system" fn proton_state_active_texture(unit: u32) -> i32 {
    with_state(|state| match state.active_texture(unit as usize) {
        Ok(()) => 1,
        Err(_) => {
            crate::record_error_code(GL_INVALID_ENUM);
            0
        }
    })
}

// ------------------------------------------------------------------ matrices --

#[no_mangle]
pub extern "system" fn glMatrixMode(mode: u32) {
    let selected = match mode {
        GL_MODELVIEW => MatrixMode::ModelView,
        GL_PROJECTION => MatrixMode::Projection,
        GL_TEXTURE => MatrixMode::Texture,
        _ => {
            crate::record_error_code(GL_INVALID_ENUM);
            return;
        }
    };
    if crate::list_entry::record(ListOp::MatrixMode(selected)) {
        return;
    }
    with_state(|state| state.matrix_mode(selected));
}

#[no_mangle]
pub extern "system" fn glPushMatrix() {
    if crate::list_entry::record(ListOp::PushMatrix) {
        return;
    }
    with_state(|state| report_stack(state.push()));
}

#[no_mangle]
pub extern "system" fn glPopMatrix() {
    if crate::list_entry::record(ListOp::PopMatrix) {
        return;
    }
    with_state(|state| report_stack(state.pop()));
}

#[no_mangle]
pub extern "system" fn glLoadIdentity() {
    if crate::list_entry::record(ListOp::LoadIdentity) {
        return;
    }
    with_state(|state| state.load_identity());
}

/// # Safety
/// `matrix` must point to 16 readable floats in column-major order, or be null.
#[no_mangle]
pub unsafe extern "system" fn glLoadMatrixf(matrix: *const f32) {
    if let Some(matrix) = unsafe { matrix_from_f32(matrix) } {
        if crate::list_entry::record(ListOp::Load(matrix)) {
            return;
        }
        with_state(|state| state.load(matrix));
    }
}

/// # Safety
/// `matrix` must point to 16 readable doubles, or be null.
#[no_mangle]
pub unsafe extern "system" fn glLoadMatrixd(matrix: *const f64) {
    if let Some(matrix) = unsafe { matrix_from_f64(matrix) } {
        if crate::list_entry::record(ListOp::Load(matrix)) {
            return;
        }
        with_state(|state| state.load(matrix));
    }
}

/// # Safety
/// `matrix` must point to 16 readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glMultMatrixf(matrix: *const f32) {
    if let Some(matrix) = unsafe { matrix_from_f32(matrix) } {
        if crate::list_entry::record(ListOp::Multiply(matrix)) {
            return;
        }
        with_state(|state| state.multiply(matrix));
    }
}

/// # Safety
/// `matrix` must point to 16 readable doubles, or be null.
#[no_mangle]
pub unsafe extern "system" fn glMultMatrixd(matrix: *const f64) {
    if let Some(matrix) = unsafe { matrix_from_f64(matrix) } {
        if crate::list_entry::record(ListOp::Multiply(matrix)) {
            return;
        }
        with_state(|state| state.multiply(matrix));
    }
}

#[no_mangle]
pub extern "system" fn glTranslatef(x: f32, y: f32, z: f32) {
    if crate::list_entry::record(ListOp::Translate([x as f64, y as f64, z as f64])) {
        return;
    }
    with_state(|state| state.translate(x as f64, y as f64, z as f64));
}

#[no_mangle]
pub extern "system" fn glTranslated(x: f64, y: f64, z: f64) {
    if crate::list_entry::record(ListOp::Translate([x, y, z])) {
        return;
    }
    with_state(|state| state.translate(x, y, z));
}

#[no_mangle]
pub extern "system" fn glRotatef(angle: f32, x: f32, y: f32, z: f32) {
    let op = ListOp::Rotate { degrees: angle as f64, axis: [x as f64, y as f64, z as f64] };
    if crate::list_entry::record(op) {
        return;
    }
    with_state(|state| state.rotate(angle as f64, x as f64, y as f64, z as f64));
}

#[no_mangle]
pub extern "system" fn glRotated(angle: f64, x: f64, y: f64, z: f64) {
    if crate::list_entry::record(ListOp::Rotate { degrees: angle, axis: [x, y, z] }) {
        return;
    }
    with_state(|state| state.rotate(angle, x, y, z));
}

#[no_mangle]
pub extern "system" fn glScalef(x: f32, y: f32, z: f32) {
    if crate::list_entry::record(ListOp::Scale([x as f64, y as f64, z as f64])) {
        return;
    }
    with_state(|state| state.scale(x as f64, y as f64, z as f64));
}

#[no_mangle]
pub extern "system" fn glScaled(x: f64, y: f64, z: f64) {
    if crate::list_entry::record(ListOp::Scale([x, y, z])) {
        return;
    }
    with_state(|state| state.scale(x, y, z));
}

#[no_mangle]
pub extern "system" fn glOrtho(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) {
    if crate::list_entry::record(ListOp::Ortho([left, right, bottom, top, near, far])) {
        return;
    }
    with_state(|state| state.ortho(left, right, bottom, top, near, far));
}

#[no_mangle]
pub extern "system" fn glFrustum(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) {
    if crate::list_entry::record(ListOp::Frustum([left, right, bottom, top, near, far])) {
        return;
    }
    with_state(|state| state.frustum(left, right, bottom, top, near, far));
}

// ---------------------------------------------------------------- attributes --

#[no_mangle]
pub extern "system" fn glColor3f(r: f32, g: f32, b: f32) {
    if crate::list_entry::record(ListOp::Color([r, g, b, 1.0])) {
        return;
    }
    // `glBegin` blocks need the same current colour the state kept.
    #[cfg(not(feature = "experimental-legacy-ffi"))]
    crate::immediate_entry::set_color([r, g, b, 1.0]);
    with_state(|state| state.set_color([r, g, b, 1.0]));
}

#[no_mangle]
pub extern "system" fn glColor4f(r: f32, g: f32, b: f32, a: f32) {
    if crate::list_entry::record(ListOp::Color([r, g, b, a])) {
        return;
    }
    #[cfg(not(feature = "experimental-legacy-ffi"))]
    crate::immediate_entry::set_color([r, g, b, a]);
    with_state(|state| state.set_color([r, g, b, a]));
}

#[no_mangle]
pub extern "system" fn glNormal3f(x: f32, y: f32, z: f32) {
    if crate::list_entry::record(ListOp::Normal([x, y, z])) {
        return;
    }
    with_state(|state| state.set_normal([x, y, z]));
}

#[no_mangle]
pub extern "system" fn glTexCoord2f(s: f32, t: f32) {
    if crate::list_entry::record(ListOp::TexCoord([s as f64, t as f64, 0.0, 1.0])) {
        return;
    }
    #[cfg(not(feature = "experimental-legacy-ffi"))]
    crate::immediate_entry::set_tex_coord([s as f64, t as f64, 0.0, 1.0]);
    with_state(|state| {
        let unit = state.active_unit();
        let _ = state.set_tex_coord(unit, [s as f64, t as f64, 0.0, 1.0]);
    });
}

#[no_mangle]
pub extern "system" fn glTexCoord4f(s: f32, t: f32, r: f32, q: f32) {
    if crate::list_entry::record(ListOp::TexCoord([s as f64, t as f64, r as f64, q as f64])) {
        return;
    }
    #[cfg(not(feature = "experimental-legacy-ffi"))]
    crate::immediate_entry::set_tex_coord([s as f64, t as f64, r as f64, q as f64]);
    with_state(|state| {
        let unit = state.active_unit();
        let _ = state.set_tex_coord(unit, [s as f64, t as f64, r as f64, q as f64]);
    });
}

#[no_mangle]
pub extern "system" fn glMultiTexCoord4f(target: u32, s: f32, t: f32, r: f32, q: f32) {
    let coord = [s as f64, t as f64, r as f64, q as f64];
    if crate::list_entry::record(ListOp::MultiTexCoord { target, coord }) {
        return;
    }
    let unit = target.wrapping_sub(GL_TEXTURE0) as usize;
    with_state(|state| {
        if state.set_tex_coord(unit, [s as f64, t as f64, r as f64, q as f64]).is_err() {
            crate::record_error_code(GL_INVALID_ENUM);
        }
    });
}

// ---------------------------------------------------------------- submission --

/// Upload the fixed-function state to `program`: every compatibility uniform
/// plus the constant attributes (positions stay per-vertex).
///
/// Returns the number of uniforms uploaded. Zero usually means the program does
/// not contain translated `proton_*` uniforms, or no GLES context is current.
/// The draw path calls the same code automatically before each draw when flushing
/// is enabled.
///
/// # Safety
/// A GLES context must be current on this thread and `program` must be the
/// program GL will draw with.
#[no_mangle]
pub unsafe extern "system" fn proton_state_flush(program: u32) -> i32 {
    // SAFETY: the caller guarantees a current context and the bound program.
    unsafe { crate::state_glue::flush_current(program) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
    }

    #[test]
    fn ortho_and_translate_produce_the_expected_clip_position() {
        proton_state_reset();
        glMatrixMode(GL_PROJECTION);
        glOrtho(-8.0, 8.0, -4.5, 4.5, 1.0, 100.0);
        glMatrixMode(GL_MODELVIEW);
        glTranslatef(2.0, 1.0, -10.0);

        let derived = derived_matrices();
        let clip = derived.modelview_projection.transform([0.0, 0.0, 0.0, 1.0]);
        close(clip[0], 0.25);
        close(clip[1], 1.0 / 4.5);
        close(clip[3], 1.0);
        close(derived.projection.0[0], 2.0 / 16.0);
    }

    #[test]
    fn push_and_pop_isolate_matrix_edits() {
        proton_state_reset();
        glMatrixMode(GL_MODELVIEW);
        glPushMatrix();
        glTranslatef(3.0, 0.0, 0.0);
        close(derived_matrices().modelview.0[12], 3.0);
        glPopMatrix();
        close(derived_matrices().modelview.0[12], 0.0);
    }

    #[test]
    fn current_attributes_reach_the_state() {
        proton_state_reset();
        glColor4f(0.25, 0.5, 0.75, 1.0);
        glNormal3f(0.0, 1.0, 0.0);
        let derived = derived_matrices();
        assert!(!derived.normal_singular);

        // Texture coordinates follow the selected unit.
        proton_state_reset();
        glMultiTexCoord4f(GL_TEXTURE0 + 2, 0.5, 0.25, 0.0, 1.0);
        glTexCoord2f(0.125, 0.875);
        let state = crate::fixed_state::with_current(|state| state.attributes().tex_coord);
        assert_eq!(state[2], [0.5, 0.25, 0.0, 1.0]);
        assert_eq!(state[0], [0.125, 0.875, 0.0, 1.0], "glTexCoord4f targets the active unit");
    }

    #[test]
    fn texture_units_select_their_own_matrix_stack() {
        proton_state_reset();
        assert_eq!(proton_state_active_texture(0), 1);
        glMatrixMode(GL_TEXTURE);
        glTranslatef(0.5, 0.5, 0.0);
        assert_eq!(proton_state_active_texture(1), 1);
        glTranslatef(0.25, 0.0, 0.0);

        let derived = derived_matrices();
        close(derived.texture[0].0[12], 0.5);
        close(derived.texture[1].0[12], 0.25);
        close(derived.texture[2].0[12], 0.0);
        assert_eq!(proton_state_active_texture(9), 0, "unit out of range is rejected");
    }

    #[test]
    fn reset_restores_a_fresh_state() {
        proton_state_reset();
        glTranslatef(1.0, 2.0, 3.0);
        glColor4f(0.0, 0.0, 0.0, 0.0);
        proton_state_reset();
        let derived = derived_matrices();
        assert_eq!(derived.modelview, Matrix::IDENTITY);
        assert_eq!(derived.projection, Matrix::IDENTITY);
        let attributes = crate::fixed_state::with_current(|state| *state.attributes());
        assert_eq!(attributes.color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(attributes.tex_coord[0], [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn invalid_enums_are_ignored_and_recorded() {
        proton_state_reset();
        glMatrixMode(0x1234);
        // Still in modelview mode: a translate must land on the modelview stack.
        glTranslatef(1.0, 0.0, 0.0);
        close(derived_matrices().modelview.0[12], 1.0);
        close(derived_matrices().projection.0[12], 0.0);
    }

    #[test]
    fn matrix_loading_and_multiplying_read_their_pointers() {
        proton_state_reset();
        let mut values = [0.0_f32; 16];
        values[0] = 1.0;
        values[5] = 1.0;
        values[10] = 1.0;
        values[15] = 1.0;
        values[12] = 7.0;
        // SAFETY: 16 valid floats, as the GL contract requires.
        unsafe { glLoadMatrixf(values.as_ptr()) };
        close(derived_matrices().modelview.0[12], 7.0);
        // SAFETY: as above; the same array stays alive for the call.
        unsafe { glMultMatrixf(values.as_ptr()) };
        close(derived_matrices().modelview.0[12], 14.0);
    }
}
