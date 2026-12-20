//! Desktop fixed-function lighting, fog and alpha-test entry points.
//!
//! Enabled by the `experimental-fixed-state` feature, next to
//! [`crate::state_entry`]. The state itself lives in [`crate::lighting`],
//! [`crate::fog`] and [`crate::alpha_test`]; this module is the ABI boundary:
//! it validates enums, routes capabilities that GLES does not have, and lets a
//! host fetch the generated fixed-function shader.
//!
//! Capability routing matters as much as the setters. `glEnable(GL_LIGHTING)`,
//! `glEnable(GL_FOG)`, `glEnable(GL_ALPHA_TEST)`, `glEnable(GL_COLOR_MATERIAL)`
//! and `glEnable(GL_LIGHTn)` name capabilities that GLES rejects with
//! `GL_INVALID_ENUM`. They are consumed here instead of being forwarded, which
//! also stops the driver's error queue filling with noise the application then
//! reads back.
//!
//! Everything is thread-local, matching the rest of the state pipeline. Display
//! lists cannot store these commands yet, so each one marks a list being
//! compiled as partial rather than letting it look complete.

use std::cell::{Cell, RefCell};
use std::ffi::c_char;

use crate::alpha_test::{AlphaTest, AlphaFunc};
use crate::fog::{Fog, FogMode};
use crate::lighting::{LightingError, LightingState};
use crate::matrix::Matrix;

const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;

const GL_LIGHTING: u32 = 0x0B50;
const GL_COLOR_MATERIAL: u32 = 0x0B57;
const GL_FOG: u32 = 0x0B60;
const GL_ALPHA_TEST: u32 = 0x0BC0;

const GL_LIGHT_MODEL_TWO_SIDE: u32 = 0x0B52;
const GL_LIGHT_MODEL_LOCAL_VIEWER: u32 = 0x0B51;
const GL_FRONT: u32 = 0x0404;
const GL_FRONT_AND_BACK: u32 = 0x0408;

const GL_FOG_MODE: u32 = 0x0B65;
const GL_FOG_START: u32 = 0x0B63;
const GL_FOG_END: u32 = 0x0B64;
const GL_FOG_DENSITY: u32 = 0x0B62;
const GL_FOG_COLOR: u32 = 0x0B66;

const GL_SHADE_MODEL: u32 = 0x0B54;
const GL_FLAT: u32 = 0x1D00;
const GL_SMOOTH: u32 = 0x1D01;

const GL_ALPHA_TEST_FUNC: u32 = 0x0BC1;
const GL_ALPHA_TEST_REF: u32 = 0x0BC2;

const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_NORMALIZE: u32 = 0x0BA1;
const GL_AUTO_NORMAL: u32 = 0x0D80;
const GL_POLYGON_STIPPLE: u32 = 0x0B42;
const GL_RESCALE_NORMAL: u32 = 0x803A;
const GL_COLOR_SUM: u32 = 0x8458;
const GL_TEXTURE_GEN_S: u32 = 0x0C60;
const GL_TEXTURE_GEN_T: u32 = 0x0C61;
const GL_TEXTURE_GEN_R: u32 = 0x0C62;
const GL_TEXTURE_GEN_Q: u32 = 0x0C63;

/// Desktop capabilities with no GLES equivalent that are pointless enough to
/// accept and ignore: GLES always samples texture unit 0, and the rest have no
/// counterpart at all.
///
/// Raising `GL_INVALID_ENUM` for these is what a plain forwarder does, and it
/// pollutes the application's error queue. The count of them is reported so the
/// decision stays visible instead of silent.
const IGNORED_CAPABILITIES: [u32; 10] = [
    GL_TEXTURE_2D,
    GL_NORMALIZE,
    GL_AUTO_NORMAL,
    GL_POLYGON_STIPPLE,
    GL_RESCALE_NORMAL,
    GL_COLOR_SUM,
    GL_TEXTURE_GEN_S,
    GL_TEXTURE_GEN_T,
    GL_TEXTURE_GEN_R,
    GL_TEXTURE_GEN_Q,
];

/// Fixed-function lighting, fog and alpha-test state for one thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PipelineState {
    pub lighting: LightingState,
    pub fog: Fog,
    pub alpha_test: AlphaTest,
}

impl PipelineState {
    pub fn new() -> Self {
        Self { lighting: LightingState::new(), fog: Fog::new(), alpha_test: AlphaTest::new() }
    }
}

thread_local! {
    static PIPELINE: RefCell<PipelineState> = RefCell::new(PipelineState::new());
    /// Desktop-only capabilities accepted and ignored on this thread.
    static IGNORED: Cell<u64> = Cell::new(0);
}

/// How many desktop-only capabilities have been accepted and ignored.
pub fn ignored_capabilities() -> u32 {
    IGNORED.with(Cell::get) as u32
}

/// Run `apply` against this thread's pipeline state.
pub fn with_pipeline<R>(apply: impl FnOnce(&mut PipelineState) -> R) -> R {
    PIPELINE.with(|state| apply(&mut state.borrow_mut()))
}

/// A copy of the current state, for a host building the fixed shader.
pub fn snapshot() -> PipelineState {
    with_pipeline(|state| state.clone())
}

/// Reset to the GL defaults, as when the current context changes.
pub fn reset() {
    PIPELINE.with(|state| *state.borrow_mut() = PipelineState::new());
    IGNORED.with(|cell| cell.set(0));
}

fn report(error: LightingError) {
    crate::record_error_code(error.gl_error());
}

/// Note that a list being compiled cannot store this command.
fn note_list() {
    crate::list_entry::note_uncaptured();
}

/// Route a fixed-function capability to local state.
///
/// Returns true when the capability was consumed, so the caller must not forward
/// it to GLES. Capabilities GLES does have (`GL_BLEND`, `GL_DEPTH_TEST`, …) return
/// false and are forwarded as usual.
pub fn set_capability(capability: u32, enabled: bool) -> bool {
    if !crate::draw_path::is_enabled() {
        return false;
    }
    match capability {
        GL_LIGHTING => with_pipeline(|state| state.lighting.set_enabled(enabled)),
        GL_FOG => with_pipeline(|state| state.fog.set_enabled(enabled)),
        GL_ALPHA_TEST => with_pipeline(|state| state.alpha_test.set_enabled(enabled)),
        GL_COLOR_MATERIAL => with_pipeline(|state| {
            if enabled {
                // Enabling without a mode keeps the GL default: ambient and
                // diffuse follow the vertex colour.
                if state.lighting.color_material.is_none() {
                    let _ = state.lighting.set_color_material(crate::lighting::GL_AMBIENT_AND_DIFFUSE);
                }
            } else {
                state.lighting.clear_color_material();
            }
        }),
        // GL_LIGHT0..GL_LIGHT7.
        0x4000..=0x4007 => with_pipeline(|state| {
            if let Err(error) = state.lighting.set_light_enabled(capability, enabled) {
                report(error);
            }
        }),
        _ => {
            if IGNORED_CAPABILITIES.contains(&capability) {
                IGNORED.with(|cell| cell.set(cell.get() + 1));
                note_list();
                return true;
            }
            return false;
        }
    }
    note_list();
    true
}

/// Whether `capability` is a fixed-function one this layer owns.
pub fn owns_capability(capability: u32) -> bool {
    matches!(
        capability,
        GL_LIGHTING | GL_FOG | GL_ALPHA_TEST | GL_COLOR_MATERIAL | 0x4000..=0x4007
    ) || IGNORED_CAPABILITIES.contains(&capability)
}

fn values4(params: *const f32) -> Option<[f32; 4]> {
    if params.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return None;
    }
    // SAFETY: the caller guarantees four readable floats for the colour
    // entry points, which is the only use of this helper.
    let slice = unsafe { std::slice::from_raw_parts(params, 4) };
    Some([slice[0], slice[1], slice[2], slice[3]])
}

/// The current modelview matrix, which `glLightfv(GL_POSITION)` needs to put the
/// position into eye space.
fn modelview() -> Matrix {
    crate::fixed_state::with_current(|state| state.derive().modelview)
}

// -------------------------------------------------------------- entry points --

/// # Safety
/// `params` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glLightfv(light: u32, pname: u32, params: *const f32) {
    let Some(values) = values4(params) else { return };
    let result = if pname == crate::lighting::GL_POSITION {
        let matrix = modelview();
        with_pipeline(|state| state.lighting.set_light_position(light, values, matrix))
    } else {
        with_pipeline(|state| state.lighting.set_light(light, pname, values))
    };
    if let Err(error) = result {
        report(error);
    }
    note_list();
}

#[no_mangle]
pub extern "system" fn glLightf(light: u32, pname: u32, param: f32) {
    // The scalar form only carries shininess-like values, none of which a light
    // has; GL accepts it for attenuation and spot parameters we do not model.
    let _ = (light, param);
    if pname == crate::lighting::GL_POSITION {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    note_list();
}

/// # Safety
/// `params` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glLightiv(light: u32, pname: u32, params: *const i32) {
    if params.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees four readable ints.
    let slice = unsafe { std::slice::from_raw_parts(params, 4) };
    let values = [slice[0] as f32, slice[1] as f32, slice[2] as f32, slice[3] as f32];
    let matrix = modelview();
    let result = if pname == crate::lighting::GL_POSITION {
        with_pipeline(|state| state.lighting.set_light_position(light, values, matrix))
    } else {
        with_pipeline(|state| state.lighting.set_light(light, pname, values))
    };
    if let Err(error) = result {
        report(error);
    }
    note_list();
}

/// # Safety
/// `params` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glLightModelfv(pname: u32, params: *const f32) {
    let Some(values) = values4(params) else { return };
    match pname {
        crate::lighting::GL_LIGHT_MODEL_AMBIENT => with_pipeline(|state| state.lighting.set_model_ambient(values)),
        // A boolean parameter arrives as a float in the vector form.
        GL_LIGHT_MODEL_TWO_SIDE => with_pipeline(|state| state.lighting.set_two_side(values[0] != 0.)),
        GL_LIGHT_MODEL_LOCAL_VIEWER => with_pipeline(|state| state.lighting.set_local_viewer(values[0] != 0.)),
        _ => crate::record_error_code(GL_INVALID_ENUM),
    }
    note_list();
}

#[no_mangle]
pub extern "system" fn glLightModelf(pname: u32, param: f32) {
    match pname {
        GL_LIGHT_MODEL_TWO_SIDE => with_pipeline(|state| state.lighting.set_two_side(param != 0.)),
        GL_LIGHT_MODEL_LOCAL_VIEWER => with_pipeline(|state| state.lighting.set_local_viewer(param != 0.)),
        _ => crate::record_error_code(GL_INVALID_ENUM),
    }
    note_list();
}

/// # Safety
/// `params` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glMaterialfv(face: u32, pname: u32, params: *const f32) {
    // Only the front material is modelled; the face argument is validated and
    // otherwise ignored, which is documented in `lighting`.
    if face != GL_FRONT && face != GL_FRONT_AND_BACK {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    let Some(values) = values4(params) else { return };
    if pname == crate::lighting::GL_SHININESS {
        if let Err(error) = with_pipeline(|state| state.lighting.set_shininess(values[0])) {
            report(error);
        }
    } else if let Err(error) = with_pipeline(|state| state.lighting.set_material(pname, values)) {
        report(error);
    }
    note_list();
}

#[no_mangle]
pub extern "system" fn glMaterialf(face: u32, pname: u32, param: f32) {
    if face != GL_FRONT && face != GL_FRONT_AND_BACK {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    if pname != crate::lighting::GL_SHININESS {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    if let Err(error) = with_pipeline(|state| state.lighting.set_shininess(param)) {
        report(error);
    }
    note_list();
}

#[no_mangle]
pub extern "system" fn glShadeModel(mode: u32) {
    match mode {
        GL_FLAT => with_pipeline(|state| state.lighting.set_shade_model(true)),
        GL_SMOOTH => with_pipeline(|state| state.lighting.set_shade_model(false)),
        _ => crate::record_error_code(GL_INVALID_ENUM),
    }
    note_list();
}

/// `glColorMaterial`. The face is validated and ignored, like `glMaterialfv`.
#[no_mangle]
pub extern "system" fn glColorMaterial(face: u32, mode: u32) {
    if face != GL_FRONT && face != GL_FRONT_AND_BACK {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    if let Err(error) = with_pipeline(|state| state.lighting.set_color_material(mode)) {
        report(error);
    }
    note_list();
}

#[no_mangle]
pub extern "system" fn glAlphaFunc(func: u32, reference: f32) {
    if AlphaFunc::from_gl(func).is_none() {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    with_pipeline(|state| {
        state.alpha_test.set_func(func);
        if let Err(error) = state.alpha_test.set_reference(reference) {
            crate::record_error_code(error.gl_error());
        }
    });
    note_list();
}

#[no_mangle]
pub extern "system" fn glFogf(pname: u32, param: f32) {
    match pname {
        GL_FOG_START => with_pipeline(|state| state.fog.start = param),
        GL_FOG_END => with_pipeline(|state| state.fog.end = param),
        GL_FOG_DENSITY => with_pipeline(|state| {
            if let Err(error) = state.fog.set_density(param) {
                crate::record_error_code(error.gl_error());
            }
        }),
        _ => crate::record_error_code(GL_INVALID_ENUM),
    }
    note_list();
}

#[no_mangle]
pub extern "system" fn glFogi(pname: u32, param: i32) {
    match pname {
        GL_FOG_MODE => {
            let mode = param as u32;
            if FogMode::from_gl(mode).is_none() {
                crate::record_error_code(GL_INVALID_ENUM);
            } else {
                with_pipeline(|state| {
                    let _ = state.fog.set_mode(mode);
                });
            }
        }
        // The scalar fog parameters accept the integer form as well.
        GL_FOG_START | GL_FOG_END | GL_FOG_DENSITY => glFogf(pname, param as f32),
        _ => crate::record_error_code(GL_INVALID_ENUM),
    }
    note_list();
}

/// # Safety
/// `params` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glFogfv(pname: u32, params: *const f32) {
    if pname == GL_FOG_COLOR {
        let Some(values) = values4(params) else { return };
        with_pipeline(|state| state.fog.color = values);
        note_list();
        return;
    }
    if params.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees at least one readable float for the scalar
    // fog parameters, which the vector form also accepts.
    let first = unsafe { *params };
    glFogf(pname, first);
}

/// # Safety
/// `params` must point to four readable ints, or be null.
#[no_mangle]
pub unsafe extern "system" fn glFogiv(pname: u32, params: *const i32) {
    if params.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    if pname == GL_FOG_COLOR {
        // SAFETY: the caller guarantees four readable ints.
        let slice = unsafe { std::slice::from_raw_parts(params, 4) };
        let values = [slice[0] as f32, slice[1] as f32, slice[2] as f32, slice[3] as f32];
        with_pipeline(|state| state.fog.color = values);
        note_list();
        return;
    }
    // SAFETY: one readable int for the scalar parameters.
    let first = unsafe { *params };
    glFogi(pname, first);
}

/// `glGetError`-friendly alias: `GL_ALPHA_TEST_FUNC`/`GL_ALPHA_TEST_REF` are
/// accepted by `glGet*`, which this crate does not intercept; naming them keeps
/// the mapping visible next to the setter.
pub const ALPHA_TEST_PNAMES: [u32; 2] = [GL_ALPHA_TEST_FUNC, GL_ALPHA_TEST_REF];

// -------------------------------------------------------------------- exports --

/// Lights currently enabled.
#[no_mangle]
pub extern "system" fn proton_state_lights() -> u32 {
    with_pipeline(|state| state.lighting.active_light_count() as u32)
}

/// 1 when lighting is enabled, 0 otherwise.
#[no_mangle]
pub extern "system" fn proton_state_lighting() -> u32 {
    with_pipeline(|state| u32::from(state.lighting.enabled))
}

/// The active `GL_FOG_MODE` value.
#[no_mangle]
pub extern "system" fn proton_state_fog_mode() -> u32 {
    with_pipeline(|state| state.fog.mode.to_gl())
}

/// 1 when the alpha test can discard a fragment, 0 otherwise.
#[no_mangle]
pub extern "system" fn proton_state_alpha_test() -> u32 {
    with_pipeline(|state| u32::from(state.alpha_test.active()))
}

/// Drop lighting/fog/alpha state back to the GL defaults.
#[no_mangle]
pub extern "system" fn proton_state_pipeline_reset() {
    reset();
}

/// Copy the generated fixed-function vertex shader into `buffer`.
///
/// `textured` selects the variant that samples unit 0. Returns the number of
/// bytes written, excluding the terminating NUL, or -1 when the arguments are
/// unusable or the buffer is too small to hold the source. The host links this
/// program itself; this crate does not compile shaders behind the application's
/// back.
///
/// # Safety
/// `buffer` must be valid for writes of `size` bytes, or be null.
#[no_mangle]
pub unsafe extern "system" fn proton_fixed_shader_vertex(textured: i32, buffer: *mut c_char, size: i32) -> i32 {
    // SAFETY: forwarded to the shared writer, which validates the buffer.
    unsafe { write_shader(textured != 0, buffer, size, ShaderStage::Vertex) }
}

/// Copy the generated fixed-function fragment shader into `buffer`.
///
/// # Safety
/// `buffer` must be valid for writes of `size` bytes, or be null.
#[no_mangle]
pub unsafe extern "system" fn proton_fixed_shader_fragment(textured: i32, buffer: *mut c_char, size: i32) -> i32 {
    // SAFETY: forwarded to the shared writer, which validates the buffer.
    unsafe { write_shader(textured != 0, buffer, size, ShaderStage::Fragment) }
}

#[derive(Clone, Copy)]
enum ShaderStage {
    Vertex,
    Fragment,
}

unsafe fn write_shader(textured: bool, buffer: *mut c_char, size: i32, stage: ShaderStage) -> i32 {
    if buffer.is_null() || size <= 0 {
        return -1;
    }
    let shader = with_pipeline(|state| {
        let features = crate::fixed_shader::FixedFeatures::from_state(
            &state.lighting,
            &state.fog,
            &state.alpha_test,
            textured,
        );
        crate::fixed_shader::generate(features)
    });
    let source = match stage {
        ShaderStage::Vertex => shader.vertex,
        ShaderStage::Fragment => shader.fragment,
    };
    let bytes = source.as_bytes();
    let capacity = size as usize;
    if bytes.len() + 1 > capacity {
        return -1;
    }
    // SAFETY: the caller guarantees `size` writable bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, buffer, bytes.len());
        *buffer.add(bytes.len()) = 0;
    }
    bytes.len() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fog::GL_EXP2;
    use crate::lighting::{GL_AMBIENT, GL_DIFFUSE, GL_LIGHT0, GL_POSITION};

    /// Enables the pipeline for a test and restores the process-wide flags.
    struct Pipeline;

    impl Pipeline {
        fn on() -> Self {
            crate::draw_path::set_enabled(true);
            reset();
            crate::draw_path::reset();
            Self
        }
    }

    impl Drop for Pipeline {
        fn drop(&mut self) {
            reset();
            crate::draw_path::reset();
            crate::draw_path::set_enabled(false);
            crate::list_entry::reset();
        }
    }

    fn ambient_light(index: u32, values: [f32; 4]) {
        // SAFETY: the array is readable for four floats.
        unsafe { glLightfv(index, GL_AMBIENT, values.as_ptr()) };
    }

    #[test]
    fn fixed_function_capabilities_are_consumed_and_gles_ones_are_not() {
        let _pipeline = Pipeline::on();
        assert!(set_capability(GL_LIGHTING, true));
        assert!(snapshot().lighting.enabled);
        assert!(set_capability(GL_FOG, true));
        assert!(snapshot().fog.enabled);
        assert!(set_capability(GL_ALPHA_TEST, true));
        assert!(snapshot().alpha_test.enabled);
        assert!(set_capability(GL_LIGHT0 + 1, true));
        assert_eq!(proton_state_lights(), 2);
        assert!(owns_capability(GL_LIGHT0 + 7));
        assert!(!owns_capability(GL_LIGHT0 + 8));

        // Capabilities GLES implements must still reach the driver.
        assert!(!set_capability(0x0BE2 /* GL_BLEND */, true));
        assert!(!set_capability(0x0B71 /* GL_DEPTH_TEST */, true));

        // Desktop-only capabilities are accepted and counted, so the
        // application's error queue stays clean and the decision stays visible.
        assert_eq!(ignored_capabilities(), 0);
        assert!(set_capability(GL_TEXTURE_2D, true));
        assert!(set_capability(GL_NORMALIZE, true));
        assert_eq!(ignored_capabilities(), 2);
        assert!(owns_capability(GL_TEXTURE_2D));
        assert!(!owns_capability(0x0B71 /* GL_DEPTH_TEST */), "a GLES capability is not ours");

        assert!(set_capability(GL_LIGHT0 + 1, false));
        assert_eq!(proton_state_lights(), 1);
        assert_eq!(proton_state_lighting(), 1);
    }

    #[test]
    fn a_disabled_pipeline_forwards_capabilities_untouched() {
        let _pipeline = Pipeline::on();
        crate::draw_path::set_enabled(false);
        assert!(!set_capability(GL_LIGHTING, true), "the layer does not claim what it will not emulate");
        assert!(!snapshot().lighting.enabled);
    }

    #[test]
    fn light_positions_are_transformed_and_bad_lights_are_reported() {
        let _pipeline = Pipeline::on();
        crate::fixed_state::reset_current();
        crate::fixed_state::with_current(|state| {
            use crate::immediate::MatrixMode;
            state.matrix_mode(MatrixMode::ModelView);
            state.translate(0., 0., -5.);
        });
        let position = [0., 0., 1., 1.];
        // SAFETY: readable for four floats.
        unsafe { glLightfv(GL_LIGHT0, GL_POSITION, position.as_ptr()) };
        assert_eq!(snapshot().lighting.lights[0].position, [0., 0., -4., 1.]);

        ambient_light(GL_LIGHT0, [0.5, 0.25, 0.125, 1.]);
        assert_eq!(snapshot().lighting.lights[0].ambient, [0.5, 0.25, 0.125, 1.]);

        // GL_LIGHT8 does not exist.
        ambient_light(GL_LIGHT0 + 8, [1., 1., 1., 1.]);
        assert_eq!(snapshot().lighting.lights[0].ambient, [0.5, 0.25, 0.125, 1.]);
        crate::fixed_state::reset_current();
    }

    #[test]
    fn material_and_shading_commands_round_trip() {
        let _pipeline = Pipeline::on();
        let diffuse = [0.1, 0.2, 0.3, 1.];
        // SAFETY: readable for four floats.
        unsafe { glMaterialfv(GL_FRONT_AND_BACK, GL_DIFFUSE, diffuse.as_ptr()) };
        assert_eq!(snapshot().lighting.material.diffuse, diffuse);

        glMaterialf(GL_FRONT, crate::lighting::GL_SHININESS, 24.);
        assert_eq!(snapshot().lighting.material.shininess, 24.);
        // A negative exponent is refused and the old value stays.
        glMaterialf(GL_FRONT, crate::lighting::GL_SHININESS, -1.);
        assert_eq!(snapshot().lighting.material.shininess, 24.);

        glShadeModel(GL_FLAT);
        assert!(snapshot().lighting.flat_shading);
        glShadeModel(GL_SMOOTH);
        assert!(!snapshot().lighting.flat_shading);
        glShadeModel(0x1234);
        assert!(!snapshot().lighting.flat_shading, "an unknown mode changes nothing");

        glColorMaterial(GL_FRONT_AND_BACK, crate::lighting::GL_AMBIENT_AND_DIFFUSE);
        assert_eq!(snapshot().lighting.color_material_mask(), 3);
        // GL_COLOR_MATERIAL is switched off through glDisable.
        assert!(set_capability(GL_COLOR_MATERIAL, false));
        assert_eq!(snapshot().lighting.color_material_mask(), 0);
        // Enabling it without a mode picks the GL default.
        assert!(set_capability(GL_COLOR_MATERIAL, true));
        assert_eq!(snapshot().lighting.color_material_mask(), 3);
    }

    #[test]
    fn fog_commands_set_the_three_modes_and_the_range() {
        let _pipeline = Pipeline::on();
        glFogi(GL_FOG_MODE, GL_EXP2 as i32);
        assert_eq!(proton_state_fog_mode(), GL_EXP2);
        glFogi(GL_FOG_MODE, 0x1234);
        assert_eq!(proton_state_fog_mode(), GL_EXP2, "an unknown mode is ignored");

        glFogf(GL_FOG_START, 8.);
        glFogf(GL_FOG_END, 128.);
        glFogi(GL_FOG_DENSITY, 2); // the integer form of a scalar parameter
        let fog = snapshot().fog;
        assert_eq!((fog.start, fog.end, fog.density), (8., 128., 2.));

        let color = [0.25, 0.5, 0.75, 1.];
        // SAFETY: readable for four floats.
        unsafe { glFogfv(GL_FOG_COLOR, color.as_ptr()) };
        assert_eq!(snapshot().fog.color, color);

        glFogf(GL_FOG_DENSITY, -1.);
        assert_eq!(snapshot().fog.density, 2., "a negative density is refused");
        glFogf(0x1234, 1.);
        assert_eq!(snapshot().fog.start, 8.);
    }

    #[test]
    fn the_alpha_test_validates_its_function_and_reference() {
        let _pipeline = Pipeline::on();
        glAlphaFunc(crate::alpha_test::GL_GREATER, 0.5);
        let state = snapshot().alpha_test;
        assert_eq!(state.func, AlphaFunc::Greater);
        assert_eq!(state.reference, 0.5);

        glAlphaFunc(crate::alpha_test::GL_GREATER, 1.5);
        assert_eq!(snapshot().alpha_test.reference, 0.5, "an out-of-range reference is refused");
        glAlphaFunc(0x1234, 0.5);
        assert_eq!(snapshot().alpha_test.func, AlphaFunc::Greater, "an unknown function is refused");

        assert!(set_capability(GL_ALPHA_TEST, true));
        assert_eq!(proton_state_alpha_test(), 1);
        glAlphaFunc(crate::alpha_test::GL_ALWAYS, 0.);
        assert_eq!(proton_state_alpha_test(), 0, "GL_ALWAYS cannot discard");
    }

    #[test]
    fn the_generated_shader_is_exported_for_a_host_to_link() {
        let _pipeline = Pipeline::on();
        assert!(set_capability(GL_LIGHTING, true));
        assert!(set_capability(GL_FOG, true));
        glMaterialf(GL_FRONT, crate::lighting::GL_SHININESS, 16.);

        let mut buffer = [0 as c_char; 8192];
        // SAFETY: the buffer is writable for its full length.
        let written = unsafe { proton_fixed_shader_vertex(1, buffer.as_mut_ptr(), buffer.len() as i32) };
        assert!(written > 0, "the vertex shader was not written");
        let source = unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }
            .to_str()
            .expect("the shader is UTF-8");
        assert_eq!(source.len(), written as usize);
        assert!(source.starts_with("#version 300 es"));
        assert!(source.contains("proton_LightCount"), "lighting is compiled in");
        assert!(source.contains("proton_MultiTexCoord0"), "texturing was requested");

        let mut fragment = [0 as c_char; 8192];
        // SAFETY: as above.
        let written = unsafe { proton_fixed_shader_fragment(0, fragment.as_mut_ptr(), fragment.len() as i32) };
        assert!(written > 0);
        let source = unsafe { std::ffi::CStr::from_ptr(fragment.as_ptr()) }.to_str().expect("UTF-8");
        assert!(source.contains("proton_FogFragCoord"));

        // A buffer that cannot hold the source is reported, not truncated.
        let mut tiny = [0 as c_char; 8];
        // SAFETY: the buffer is writable for 8 bytes; the function must refuse it.
        let refused = unsafe { proton_fixed_shader_vertex(0, tiny.as_mut_ptr(), tiny.len() as i32) };
        assert_eq!(refused, -1);
        // SAFETY: null and non-positive sizes are rejected before any write.
        assert_eq!(unsafe { proton_fixed_shader_vertex(0, std::ptr::null_mut(), 64) }, -1);
        assert_eq!(unsafe { proton_fixed_shader_vertex(0, buffer.as_mut_ptr(), 0) }, -1);
    }

    #[test]
    fn reset_restores_the_gl_defaults() {
        let _pipeline = Pipeline::on();
        assert!(set_capability(GL_LIGHTING, true));
        glAlphaFunc(crate::alpha_test::GL_LESS, 0.9);
        glFogf(GL_FOG_START, 3.);
        reset();
        let state = snapshot();
        assert!(!state.lighting.enabled);
        assert_eq!(state.lighting.active_light_count(), 1, "GL_LIGHT0 is on by default");
        assert_eq!(state.alpha_test.reference, 0.);
        assert_eq!(state.fog.start, 0.);
        assert_eq!(proton_state_lights(), 1);
    }
}
