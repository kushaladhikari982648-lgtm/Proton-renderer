//! The desktop GL 1.1 entry points LWJGL 2.9.4 refuses a context without.
//!
//! LWJGL's annotation processor generates `ContextCapabilities` with one
//! boolean AND-chain over *every* function address of `GL11`
//! (`src/templates/org/lwjgl/opengl/GL11.java`, LWJGL 2.9.4):
//!
//! ```java
//! if (!GL11_initNativeFunctionAddresses(forwardCompatible))
//!     throw new LWJGLException("GL11 not supported");
//! ```
//!
//! and `GL11_initNativeFunctionAddresses` is
//! `(glAccum = GLContext.getFunctionAddress("glAccum")) != 0 & …` over all 229
//! native names. One missing address fails the whole chain, which is why
//! Minecraft 1.12.2 died with `GL11 not supported` — logged as `Couldn't set
//! pixel format` around it — even though the pipeline implements the calls it
//! actually draws with. Before this module the library answered 112 of those 229
//! names.
//!
//! The names are in three groups:
//!
//! * **Conversions desktop GL specifies in a width the pipeline only took in
//!   one** — `glColor3b`, `glColor4d`, `glNormal3i`, `glTexCoord1d`,
//!   `glVertex3i`, `glRect*`. These are real: they convert exactly as the
//!   specification says and call the same entry point the float form does.
//! * **Answers this layer can give honestly** — `glAreTexturesResident` (nothing
//!   is ever paged out) and `glRenderMode` (there is no selection or feedback
//!   mode to return to).
//! * **Calls GLES cannot express at all** — evaluators and their mesh/grid
//!   driver, selection, feedback and picking names, raster position, bitmap,
//!   draw/copy pixels, pixel transfer and zoom, polygon stipple, texture
//!   generation, clip planes, 1D textures and the attribute/client-attribute
//!   stacks. These are exported so capability detection passes, then counted in
//!   [`ignored_calls`] and logged once per name:
//!
//! ```text
//! proton: ignored glRasterPos3f (no GLES equivalent)
//! ```
//!
//! Counting instead of silently succeeding is the point: a device capture then
//! says which of them the application really calls, which is what a decision to
//! implement any of them has to be based on.
//!
//! Everything here needs `experimental-fixed-state`, because the conversions
//! feed [`crate::state_entry`] and [`crate::immediate_entry`].

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

/// `GL_RENDER`, the only render mode this layer can be in.
const GL_RENDER: i32 = 0x1C00;
const GL_QUADS: u32 = 0x0007;
const GL_TRUE: u8 = 1;

thread_local! {
    /// Calls to exported-but-unimplemented desktop functions.
    static IGNORED_CALLS: Cell<u32> = const { Cell::new(0) };
    /// Names already logged, so a per-frame call does not flood logcat.
    static IGNORED_NAMES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// How many calls this thread made into desktop functions GLES cannot express.
pub fn ignored_calls() -> u32 {
    IGNORED_CALLS.with(Cell::get)
}

/// The distinct ignored names this thread has logged, in first-hit order.
pub fn ignored_names() -> Vec<&'static str> {
    IGNORED_NAMES.with(|names| names.borrow().clone())
}

/// Drop the counters, as when the context changes.
pub fn reset() {
    IGNORED_CALLS.with(|calls| calls.set(0));
    IGNORED_NAMES.with(|names| names.borrow_mut().clear());
}

fn note_ignored(name: &'static str) {
    IGNORED_CALLS.with(|calls| calls.set(calls.get() + 1));
    IGNORED_NAMES.with(|names| {
        let mut names = names.borrow_mut();
        if names.iter().any(|seen| *seen == name) {
            return;
        }
        names.push(name);
        eprintln!("proton: ignored {name} (no GLES equivalent)");
    });
}

/// Return value of an ignored function: zero/`()` rather than a guess.
fn nothing<T: Default>() -> T {
    T::default()
}

/// Desktop GL's signed-byte attribute conversion: `value / 127`, clamped.
fn signed_byte(value: i8) -> f32 {
    (value as f32 / 127.0).clamp(-1.0, 1.0)
}

// ------------------------------------------------------- real conversions --

#[no_mangle]
pub extern "system" fn glColor3b(red: i8, green: i8, blue: i8) {
    crate::state_entry::glColor3f(signed_byte(red), signed_byte(green), signed_byte(blue));
}

#[no_mangle]
pub extern "system" fn glColor3d(red: f64, green: f64, blue: f64) {
    crate::state_entry::glColor3f(red as f32, green as f32, blue as f32);
}

#[no_mangle]
pub extern "system" fn glColor4b(red: i8, green: i8, blue: i8, alpha: i8) {
    crate::state_entry::glColor4f(
        signed_byte(red),
        signed_byte(green),
        signed_byte(blue),
        signed_byte(alpha),
    );
}

#[no_mangle]
pub extern "system" fn glColor4d(red: f64, green: f64, blue: f64, alpha: f64) {
    crate::state_entry::glColor4f(red as f32, green as f32, blue as f32, alpha as f32);
}

#[no_mangle]
pub extern "system" fn glNormal3b(nx: i8, ny: i8, nz: i8) {
    crate::state_entry::glNormal3f(signed_byte(nx), signed_byte(ny), signed_byte(nz));
}

#[no_mangle]
pub extern "system" fn glNormal3d(nx: f64, ny: f64, nz: f64) {
    crate::state_entry::glNormal3f(nx as f32, ny as f32, nz as f32);
}

#[no_mangle]
pub extern "system" fn glNormal3i(nx: i32, ny: i32, nz: i32) {
    crate::state_entry::glNormal3f(nx as f32, ny as f32, nz as f32);
}

/// `glTexCoord1*` sets `s` and leaves `t = r = 0`, `q = 1`.
#[no_mangle]
pub extern "system" fn glTexCoord1d(s: f64) {
    crate::state_entry::glTexCoord2f(s as f32, 0.0);
}

#[no_mangle]
pub extern "system" fn glTexCoord2d(s: f64, t: f64) {
    crate::state_entry::glTexCoord2f(s as f32, t as f32);
}

/// `glTexCoord3*` carries an `r` but still no `q`.
#[no_mangle]
pub extern "system" fn glTexCoord3d(s: f64, t: f64, r: f64) {
    crate::state_entry::glTexCoord4f(s as f32, t as f32, r as f32, 1.0);
}

#[no_mangle]
pub extern "system" fn glTexCoord4d(s: f64, t: f64, r: f64, q: f64) {
    crate::state_entry::glTexCoord4f(s as f32, t as f32, r as f32, q as f32);
}

#[no_mangle]
pub extern "system" fn glVertex2i(x: i32, y: i32) {
    crate::immediate_entry::glVertex2f(x as f32, y as f32);
}

#[no_mangle]
pub extern "system" fn glVertex3i(x: i32, y: i32, z: i32) {
    crate::immediate_entry::glVertex3f(x as f32, y as f32, z as f32);
}

#[no_mangle]
pub extern "system" fn glVertex4i(x: i32, y: i32, z: i32, w: i32) {
    crate::immediate_entry::glVertex4f(x as f32, y as f32, z as f32, w as f32);
}

/// `glRect*` is defined as one `GL_QUADS` block of four corners.
fn rect(x1: f32, y1: f32, x2: f32, y2: f32) {
    crate::immediate_entry::glBegin(GL_QUADS);
    crate::immediate_entry::glVertex2f(x1, y1);
    crate::immediate_entry::glVertex2f(x2, y1);
    crate::immediate_entry::glVertex2f(x2, y2);
    crate::immediate_entry::glVertex2f(x1, y2);
    crate::immediate_entry::glEnd();
}

#[no_mangle]
pub extern "system" fn glRectf(x1: f32, y1: f32, x2: f32, y2: f32) {
    rect(x1, y1, x2, y2);
}

#[no_mangle]
pub extern "system" fn glRectd(x1: f64, y1: f64, x2: f64, y2: f64) {
    rect(x1 as f32, y1 as f32, x2 as f32, y2 as f32);
}

#[no_mangle]
pub extern "system" fn glRecti(x1: i32, y1: i32, x2: i32, y2: i32) {
    rect(x1 as f32, y1 as f32, x2 as f32, y2 as f32);
}

/// Nothing this layer allocates is ever paged out, so every texture is resident.
///
/// # Safety
/// `residences`, when non-null, must have room for `n` bytes.
#[no_mangle]
pub unsafe extern "system" fn glAreTexturesResident(
    n: i32,
    textures: *const u32,
    residences: *mut u8,
) -> u8 {
    let _ = textures;
    if n < 0 {
        crate::record_error_code(0x0501); // GL_INVALID_VALUE
        return 0;
    }
    if !residences.is_null() {
        // SAFETY: the caller guarantees `n` writable bytes.
        let written = unsafe { std::slice::from_raw_parts_mut(residences, n as usize) };
        written.fill(GL_TRUE);
    }
    GL_TRUE
}

/// There is no selection or feedback mode here, so the current mode is always
/// `GL_RENDER`; asking to change it is counted rather than pretended.
#[no_mangle]
pub extern "system" fn glRenderMode(mode: u32) -> i32 {
    if mode != GL_RENDER as u32 {
        note_ignored("glRenderMode");
    }
    GL_RENDER
}

// ------------------------------------------------- calls GLES cannot do --

macro_rules! desktop_only {
    ($( fn $name:ident($($arg:ident: $arg_type:ty),* $(,)?) $(-> $ret:ty)? ; )*) => {
        $(
            #[no_mangle]
            pub extern "system" fn $name($(_: $arg_type),*) $(-> $ret)? {
                note_ignored(stringify!($name));
                nothing()
            }
        )*
    };
}

desktop_only! {
    fn glAccum(op: u32, value: f32);
    fn glArrayElement(i: i32);
    fn glBitmap(width: i32, height: i32, xorg: f32, yorg: f32, xmove: f32, ymove: f32, bitmap: *const u8);
    fn glClearAccum(red: f32, green: f32, blue: f32, alpha: f32);
    fn glClipPlane(plane: u32, equation: *const f64);
    fn glCopyPixels(x: i32, y: i32, width: i32, height: i32, kind: u32);
    fn glCopyTexImage1D(target: u32, level: i32, internalformat: i32, x: i32, y: i32, width: i32, border: i32);
    fn glCopyTexSubImage1D(target: u32, level: i32, xoffset: i32, x: i32, y: i32, width: i32);
    fn glDrawBuffer(mode: u32);
    fn glDrawPixels(width: i32, height: i32, format: u32, kind: u32, pixels: *const c_void);
    fn glEdgeFlag(flag: u8);
    fn glEdgeFlagPointer(stride: i32, pointer: *const c_void);
    fn glEvalCoord1d(u: f64);
    fn glEvalCoord1f(u: f32);
    fn glEvalCoord2d(u: f64, v: f64);
    fn glEvalCoord2f(u: f32, v: f32);
    fn glEvalMesh1(mode: u32, i1: i32, i2: i32);
    fn glEvalMesh2(mode: u32, i1: i32, i2: i32, j1: i32, j2: i32);
    fn glEvalPoint1(i: i32);
    fn glEvalPoint2(i: i32, j: i32);
    fn glFeedbackBuffer(size: i32, kind: u32, buffer: *mut f32);
    fn glGetClipPlane(plane: u32, equation: *mut f64);
    fn glGetDoublev(pname: u32, params: *mut f64);
    fn glGetLightfv(light: u32, pname: u32, params: *mut f32);
    fn glGetLightiv(light: u32, pname: u32, params: *mut i32);
    fn glGetMapdv(target: u32, query: u32, v: *mut f64);
    fn glGetMapfv(target: u32, query: u32, v: *mut f32);
    fn glGetMapiv(target: u32, query: u32, v: *mut i32);
    fn glGetMaterialfv(face: u32, pname: u32, params: *mut f32);
    fn glGetMaterialiv(face: u32, pname: u32, params: *mut i32);
    fn glGetPixelMapfv(map: u32, values: *mut f32);
    fn glGetPixelMapuiv(map: u32, values: *mut u32);
    fn glGetPixelMapusv(map: u32, values: *mut u16);
    fn glGetPolygonStipple(mask: *mut u8);
    fn glGetTexEnvfv(target: u32, pname: u32, params: *mut f32);
    fn glGetTexEnviv(target: u32, pname: u32, params: *mut i32);
    fn glGetTexGendv(coord: u32, pname: u32, params: *mut f64);
    fn glGetTexGenfv(coord: u32, pname: u32, params: *mut f32);
    fn glGetTexGeniv(coord: u32, pname: u32, params: *mut i32);
    fn glGetTexImage(target: u32, level: i32, format: u32, kind: u32, pixels: *mut c_void);
    fn glInitNames();
    fn glInterleavedArrays(format: u32, stride: i32, pointer: *const c_void);
    fn glLightModeli(pname: u32, param: i32);
    fn glLightModeliv(pname: u32, params: *const i32);
    fn glLighti(light: u32, pname: u32, param: i32);
    fn glLineStipple(factor: i32, pattern: u16);
    fn glLoadName(name: u32);
    fn glLogicOp(opcode: u32);
    fn glMap1d(target: u32, u1: f64, u2: f64, stride: i32, order: i32, points: *const f64);
    fn glMap1f(target: u32, u1: f32, u2: f32, stride: i32, order: i32, points: *const f32);
    fn glMap2d(target: u32, u1: f64, u2: f64, ustride: i32, uorder: i32, v1: f64, v2: f64, vstride: i32, vorder: i32, points: *const f64);
    fn glMap2f(target: u32, u1: f32, u2: f32, ustride: i32, uorder: i32, v1: f32, v2: f32, vstride: i32, vorder: i32, points: *const f32);
    fn glMapGrid1d(un: i32, u1: f64, u2: f64);
    fn glMapGrid1f(un: i32, u1: f32, u2: f32);
    fn glMapGrid2d(un: i32, u1: f64, u2: f64, vn: i32, v1: f64, v2: f64);
    fn glMapGrid2f(un: i32, u1: f32, u2: f32, vn: i32, v1: f32, v2: f32);
    fn glMateriali(face: u32, pname: u32, param: i32);
    fn glMaterialiv(face: u32, pname: u32, params: *const i32);
    fn glPassThrough(token: f32);
    fn glPixelMapfv(map: u32, mapsize: i32, values: *const f32);
    fn glPixelMapuiv(map: u32, mapsize: i32, values: *const u32);
    fn glPixelMapusv(map: u32, mapsize: i32, values: *const u16);
    fn glPixelStoref(pname: u32, param: f32);
    fn glPixelTransferf(pname: u32, param: f32);
    fn glPixelTransferi(pname: u32, param: i32);
    fn glPixelZoom(xfactor: f32, yfactor: f32);
    fn glPointSize(size: f32);
    fn glPolygonMode(face: u32, mode: u32);
    fn glPolygonStipple(mask: *const u8);
    fn glPopAttrib();
    fn glPopClientAttrib();
    fn glPopName();
    fn glPrioritizeTextures(n: i32, textures: *const u32, priorities: *const f32);
    fn glPushAttrib(mask: u32);
    fn glPushClientAttrib(mask: u32);
    fn glPushName(name: u32);
    fn glRasterPos2d(x: f64, y: f64);
    fn glRasterPos2f(x: f32, y: f32);
    fn glRasterPos2i(x: i32, y: i32);
    fn glRasterPos3d(x: f64, y: f64, z: f64);
    fn glRasterPos3f(x: f32, y: f32, z: f32);
    fn glRasterPos3i(x: i32, y: i32, z: i32);
    fn glRasterPos4d(x: f64, y: f64, z: f64, w: f64);
    fn glRasterPos4f(x: f32, y: f32, z: f32, w: f32);
    fn glRasterPos4i(x: i32, y: i32, z: i32, w: i32);
    fn glSelectBuffer(size: i32, buffer: *mut u32);
    fn glTexEnvf(target: u32, pname: u32, param: f32);
    fn glTexEnvfv(target: u32, pname: u32, params: *const f32);
    fn glTexEnvi(target: u32, pname: u32, param: i32);
    fn glTexEnviv(target: u32, pname: u32, params: *const i32);
    fn glTexGend(coord: u32, pname: u32, param: f64);
    fn glTexGendv(coord: u32, pname: u32, params: *const f64);
    fn glTexGenf(coord: u32, pname: u32, param: f32);
    fn glTexGenfv(coord: u32, pname: u32, params: *const f32);
    fn glTexGeni(coord: u32, pname: u32, param: i32);
    fn glTexGeniv(coord: u32, pname: u32, params: *const i32);
    fn glTexImage1D(target: u32, level: i32, internalformat: i32, width: i32, border: i32, format: u32, kind: u32, pixels: *const c_void);
    fn glTexSubImage1D(target: u32, level: i32, xoffset: i32, width: i32, format: u32, kind: u32, pixels: *const c_void);
}

// ------------------------------------------------------------------ reports --

#[no_mangle]
pub extern "system" fn proton_state_ignored_calls() -> u32 {
    ignored_calls()
}

#[no_mangle]
pub extern "system" fn proton_state_ignored_reset() -> u32 {
    let previous = ignored_calls();
    reset();
    previous
}

// --------------------------------------------------------------- the check --

/// The 229 native names LWJGL 2.9.4 asks for, minus the 112 the library already
/// exported: the 117 this module provides, walked by a test so a name cannot
/// quietly disappear from the procedure table again.
pub const REQUIRED_NAMES: [&str; 117] = [
    "glAccum",
    "glAreTexturesResident",
    "glArrayElement",
    "glBitmap",
    "glClearAccum",
    "glClipPlane",
    "glColor3b",
    "glColor3d",
    "glColor4b",
    "glColor4d",
    "glCopyPixels",
    "glCopyTexImage1D",
    "glCopyTexSubImage1D",
    "glDrawBuffer",
    "glDrawPixels",
    "glEdgeFlag",
    "glEdgeFlagPointer",
    "glEvalCoord1d",
    "glEvalCoord1f",
    "glEvalCoord2d",
    "glEvalCoord2f",
    "glEvalMesh1",
    "glEvalMesh2",
    "glEvalPoint1",
    "glEvalPoint2",
    "glFeedbackBuffer",
    "glGetClipPlane",
    "glGetDoublev",
    "glGetLightfv",
    "glGetLightiv",
    "glGetMapdv",
    "glGetMapfv",
    "glGetMapiv",
    "glGetMaterialfv",
    "glGetMaterialiv",
    "glGetPixelMapfv",
    "glGetPixelMapuiv",
    "glGetPixelMapusv",
    "glGetPolygonStipple",
    "glGetTexEnvfv",
    "glGetTexEnviv",
    "glGetTexGendv",
    "glGetTexGenfv",
    "glGetTexGeniv",
    "glGetTexImage",
    "glInitNames",
    "glInterleavedArrays",
    "glLightModeli",
    "glLightModeliv",
    "glLighti",
    "glLineStipple",
    "glLoadName",
    "glLogicOp",
    "glMap1d",
    "glMap1f",
    "glMap2d",
    "glMap2f",
    "glMapGrid1d",
    "glMapGrid1f",
    "glMapGrid2d",
    "glMapGrid2f",
    "glMateriali",
    "glMaterialiv",
    "glNormal3b",
    "glNormal3d",
    "glNormal3i",
    "glPassThrough",
    "glPixelMapfv",
    "glPixelMapuiv",
    "glPixelMapusv",
    "glPixelStoref",
    "glPixelTransferf",
    "glPixelTransferi",
    "glPixelZoom",
    "glPointSize",
    "glPolygonMode",
    "glPolygonStipple",
    "glPopAttrib",
    "glPopClientAttrib",
    "glPopName",
    "glPrioritizeTextures",
    "glPushAttrib",
    "glPushClientAttrib",
    "glPushName",
    "glRasterPos2d",
    "glRasterPos2f",
    "glRasterPos2i",
    "glRasterPos3d",
    "glRasterPos3f",
    "glRasterPos3i",
    "glRasterPos4d",
    "glRasterPos4f",
    "glRasterPos4i",
    "glRectd",
    "glRectf",
    "glRecti",
    "glRenderMode",
    "glSelectBuffer",
    "glTexCoord1d",
    "glTexCoord2d",
    "glTexCoord3d",
    "glTexCoord4d",
    "glTexEnvf",
    "glTexEnvfv",
    "glTexEnvi",
    "glTexEnviv",
    "glTexGend",
    "glTexGendv",
    "glTexGenf",
    "glTexGenfv",
    "glTexGeni",
    "glTexGeniv",
    "glTexImage1D",
    "glTexSubImage1D",
    "glVertex2i",
    "glVertex3i",
    "glVertex4i",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-5, "expected {expected}, got {actual}");
    }

    #[test]
    fn the_proc_table_answers_every_required_name() {
        // This is the whole point of the module: LWJGL asks for all of them and
        // refuses the context if one address is zero.
        // `shim_proc` takes the name without its terminator; stripping it is
        // what `glXGetProcAddress` does before it looks the name up.
        let mut missing = Vec::new();
        for name in REQUIRED_NAMES {
            if crate::shim_proc(name.as_bytes()).is_null() {
                missing.push(name);
            }
        }
        assert!(missing.is_empty(), "not in the procedure table: {missing:?}");
    }

    #[test]
    fn byte_and_double_colours_reach_the_same_state() {
        crate::state_entry::proton_state_reset();
        glColor3b(127, 0, -127);
        let from_bytes = crate::fixed_state::with_current(|state| state.attributes().color);
        close(from_bytes[0], 1.0);
        close(from_bytes[1], 0.0);
        close(from_bytes[2], -1.0);
        close(from_bytes[3], 1.0);

        glColor4d(0.25, 0.5, 0.75, 0.5);
        let from_doubles = crate::fixed_state::with_current(|state| state.attributes().color);
        assert_eq!(from_doubles, [0.25, 0.5, 0.75, 0.5]);
    }

    #[test]
    fn texcoord_widths_keep_the_coordinate_convention() {
        crate::state_entry::proton_state_reset();
        glTexCoord1d(0.5);
        let one = crate::fixed_state::with_current(|state| state.attributes().tex_coord[0]);
        assert_eq!(one, [0.5, 0.0, 0.0, 1.0]);

        glTexCoord3d(0.25, 0.5, 0.75);
        let three = crate::fixed_state::with_current(|state| state.attributes().tex_coord[0]);
        assert_eq!(three, [0.25, 0.5, 0.75, 1.0]);
    }

    thread_local! {
        /// Vertices the test submitter accepted, per thread.
        static SUBMITTED: Cell<u32> = const { Cell::new(0) };
    }

    /// Accept every batch, counting its vertices, so the delegation tests read
    /// the geometry that actually arrived rather than the recorder's own count.
    unsafe extern "system" fn count_submit(
        _mode: u32,
        _vertices: *const crate::immediate::Vertex,
        count: u32,
        _user: *mut c_void,
    ) -> i32 {
        SUBMITTED.with(|total| total.set(total.get() + count));
        1
    }

    fn with_submitter(apply: impl FnOnce()) -> u32 {
        crate::immediate_entry::reset();
        SUBMITTED.with(|total| total.set(0));
        // SAFETY: the callback outlives the call and never retains the pointer.
        unsafe { crate::immediate_entry::proton_immediate_set_submitter(Some(count_submit), std::ptr::null_mut()) };
        apply();
        let accepted = SUBMITTED.with(Cell::get);
        // SAFETY: as above, with no callback retained.
        unsafe { crate::immediate_entry::proton_immediate_set_submitter(None, std::ptr::null_mut()) };
        accepted
    }

    #[test]
    fn rectangles_are_one_quad_of_four_integer_vertices() {
        crate::state_entry::proton_state_reset();
        let accepted = with_submitter(|| glRecti(0, 0, 10, 4));
        let stats = crate::immediate_entry::stats();
        assert_eq!(stats.begins, 1, "one glBegin");
        assert_eq!(stats.batches, 1, "closed by glEnd");
        // A quad is submitted as two triangles, so four corners arrive as six
        // vertices with GL_TRIANGLES: `Recorder` triangulates on close.
        assert_eq!(accepted, 6, "four corners become two triangles");
    }

    #[test]
    fn integer_vertices_reach_the_recorder() {
        crate::state_entry::proton_state_reset();
        let accepted = with_submitter(|| {
            crate::immediate_entry::glBegin(0x0004); // GL_TRIANGLES
            glVertex2i(1, 2);
            glVertex3i(3, 4, 5);
            glVertex4i(6, 7, 8, 1);
            crate::immediate_entry::glEnd();
        });
        assert_eq!(accepted, 3, "three vertices reach the submitter");
        assert_eq!(crate::immediate_entry::stats().batches, 1);
    }

    #[test]
    fn ignored_names_are_counted_but_logged_once() {
        reset();
        glRasterPos2f(0.0, 0.0);
        glRasterPos3d(1.0, 2.0, 3.0);
        glRasterPos2f(9.0, 9.0);
        assert_eq!(ignored_calls(), 3, "every call is counted");
        assert_eq!(ignored_names(), vec!["glRasterPos2f", "glRasterPos3d"]);
        reset();
        assert_eq!(ignored_calls(), 0);
    }

    #[test]
    fn resident_textures_report_true() {
        let textures = [1u32, 2, 3];
        let mut residences = [0u8; 3];
        // SAFETY: three readable texture names and three writable bytes.
        let all = unsafe { glAreTexturesResident(3, textures.as_ptr(), residences.as_mut_ptr()) };
        assert_eq!(all, GL_TRUE);
        assert_eq!(residences, [GL_TRUE; 3]);
    }

    #[test]
    fn render_mode_is_always_render() {
        assert_eq!(GL_RENDER, 0x1C00);
        // The mode never changes here, so a selection-mode request is not
        // reported as leaving render mode.
        glRenderMode(GL_RENDER as u32);
        assert_eq!(ignored_calls(), 0);
    }
}
