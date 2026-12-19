//! Explicit-host-only legacy GL ABI experiment; feature disabled by default.
//!
//! The host must mirror real EGL context lifetime, bind/unbind on the correct
//! thread, and provide a synchronous renderer callback. Zalith does none of
//! this yet. This is NOT a complete OpenGL implementation or usable plugin.
use crate::{contexts::{ContextId, ContextRegistry, CurrentContext}, immediate::{Batch, DrawMode, Error, MatrixMode, Mode, Recorder, Vertex}, matrix::Matrix, record_error_code};
use std::{cell::RefCell, ffi::c_void, sync::OnceLock};
const INVALID_ENUM: u32 = 0x0500;
const INVALID_VALUE: u32 = 0x0501;
const INVALID_OPERATION: u32 = 0x0502;
const STACK_OVERFLOW: u32 = 0x0503;
const STACK_UNDERFLOW: u32 = 0x0504;
const OUT_OF_MEMORY: u32 = 0x0505;
const MAX_INPUT_VERTICES: u32 = 65_536;

/// Callback receives a GLES primitive mode, interleaved clip-space vertices,
/// count, and user pointer. All data is borrowed until callback returns.
/// The host must synchronously consume or copy it, never unwind, and correctly
/// preserve/restore any GLES state it changes. Returning 0 reports failure.
type DrawCallback = unsafe extern "system" fn(u32, *const Vertex, u32, *mut c_void) -> i32;
struct Bound { current: CurrentContext, draw: DrawCallback, user: *mut c_void }
thread_local! { static BOUND: RefCell<Option<Bound>> = const { RefCell::new(None) }; }
fn registry() -> &'static ContextRegistry { static REG: OnceLock<ContextRegistry> = OnceLock::new(); REG.get_or_init(ContextRegistry::new) }
fn fail(error: Error) { record_error_code(match error { Error::InvalidOperation => INVALID_OPERATION, Error::StackOverflow => STACK_OVERFLOW, Error::StackUnderflow => STACK_UNDERFLOW, Error::OutOfMemory => OUT_OF_MEMORY }); }
fn apply<T>(f: impl FnOnce(&mut Recorder) -> Result<T, Error>) -> Option<T> {
    BOUND.with(|slot| {
        let slot = match slot.try_borrow() { Ok(s) => s, Err(_) => { record_error_code(INVALID_OPERATION); return None; } };
        let Some(bound) = slot.as_ref() else { record_error_code(INVALID_OPERATION); return None; };
        match bound.current.with_recorder(f) {
            Ok(Ok(v)) => Some(v),
            Ok(Err(e)) => { fail(e); None },
            Err(_) => { record_error_code(INVALID_OPERATION); None },
        }
    })
}

/// Create a host-managed legacy state object. Zero means failure. The limit
/// bounds input vertices per begin/end; generated triangles can be up to six
/// times that many vertices. The host must destroy the object after unbinding.
#[no_mangle]
pub extern "C" fn proton_legacy_create(max_vertices: u32) -> u64 {
    if max_vertices == 0 || max_vertices > MAX_INPUT_VERTICES { record_error_code(INVALID_VALUE); return 0; }
    match registry().create(max_vertices as usize) { Ok(id) => id.raw(), Err(_) => { record_error_code(OUT_OF_MEMORY); 0 } }
}
/// Bind the state on the calling thread. The host must have made its matching
/// EGL context current and must unbind before switching or destroying it.
///
/// # Safety
/// `draw` and `user` must remain valid on this thread until unbind. The callback
/// must obey its documented contract and not unwind; it may not retain the
/// vertex pointer. The supplied EGL context and its renderer must be current.
#[no_mangle]
pub unsafe extern "C" fn proton_legacy_bind(id: u64, draw: Option<DrawCallback>, user: *mut c_void) -> i32 {
    let Some(draw) = draw else { record_error_code(INVALID_VALUE); return 0; };
    BOUND.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else { record_error_code(INVALID_OPERATION); return 0; };
        if slot.is_some() { record_error_code(INVALID_OPERATION); return 0; }
        match registry().bind(ContextId::from_raw(id)) {
            Ok(current) => { *slot = Some(Bound { current, draw, user }); 1 },
            Err(_) => { record_error_code(INVALID_OPERATION); 0 },
        }
    })
}
/// Unbind from the current thread before switching or destroying its EGL context.
#[no_mangle]
pub extern "C" fn proton_legacy_unbind() -> i32 {
    BOUND.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else { record_error_code(INVALID_OPERATION); return 0; };
        if slot.take().is_none() { record_error_code(INVALID_OPERATION); 0 } else { 1 }
    })
}
/// Destroy an unbound state object. Does not destroy any EGL or GPU resources.
#[no_mangle]
pub extern "C" fn proton_legacy_destroy(id: u64) -> i32 {
    match registry().destroy(ContextId::from_raw(id)) { Ok(()) => 1, Err(_) => { record_error_code(INVALID_OPERATION); 0 } }
}

fn matrix_mode(value: u32) -> Option<MatrixMode> { match value { 0x1700 => Some(MatrixMode::ModelView), 0x1701 => Some(MatrixMode::Projection), 0x1702 => Some(MatrixMode::Texture), _ => None } }
fn primitive(value: u32) -> Option<Mode> { match value { 0 => Some(Mode::Points), 1 => Some(Mode::Lines), 2 => Some(Mode::LineLoop), 3 => Some(Mode::LineStrip), 4 => Some(Mode::Triangles), 5 => Some(Mode::TriangleStrip), 6 => Some(Mode::TriangleFan), 7 => Some(Mode::Quads), 8 => Some(Mode::QuadStrip), 9 => Some(Mode::Polygon), _ => None } }
fn apply_matrix(matrix: Matrix) { apply(|r| r.multiply_matrix(matrix)); }

/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glMatrixMode(mode: u32) { if let Some(mode) = matrix_mode(mode) { apply(|r| r.matrix_mode(mode)); } else { record_error_code(INVALID_ENUM); } }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glLoadIdentity() { apply(|r| r.load_matrix(Matrix::IDENTITY)); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glPushMatrix() { apply(|r| r.push_matrix()); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glPopMatrix() { apply(|r| r.pop_matrix()); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glTranslatef(x: f32, y: f32, z: f32) { apply_matrix(Matrix::translation(x as f64, y as f64, z as f64)); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glTranslated(x: f64, y: f64, z: f64) { apply_matrix(Matrix::translation(x, y, z)); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glScalef(x: f32, y: f32, z: f32) { apply_matrix(Matrix::scale(x as f64, y as f64, z as f64)); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glScaled(x: f64, y: f64, z: f64) { apply_matrix(Matrix::scale(x, y, z)); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glRotatef(angle: f32, x: f32, y: f32, z: f32) { rotate(angle as f64, x as f64, y as f64, z as f64); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glRotated(angle: f64, x: f64, y: f64, z: f64) { rotate(angle, x, y, z); }
fn rotate(a: f64, x: f64, y: f64, z: f64) { match Matrix::rotation(a, x, y, z) { Some(m) => apply_matrix(m), None => record_error_code(INVALID_VALUE) } }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glOrtho(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64) { match Matrix::ortho(l,r,b,t,n,f) { Some(m) => apply_matrix(m), None => record_error_code(INVALID_VALUE) } }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glFrustum(l: f64, r: f64, b: f64, t: f64, n: f64, f: f64) { match Matrix::frustum(l,r,b,t,n,f) { Some(m) => apply_matrix(m), None => record_error_code(INVALID_VALUE) } }

/// # Safety
/// A matching host-managed legacy context must be bound on this thread; `m`
/// must point to 16 readable column-major floats.
#[no_mangle]
pub unsafe extern "system" fn glLoadMatrixf(m: *const f32) { matrix_f(m, false); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread; `m`
/// must point to 16 readable column-major floats.
#[no_mangle]
pub unsafe extern "system" fn glMultMatrixf(m: *const f32) { matrix_f(m, true); }
fn matrix_f(m: *const f32, multiply: bool) {
    if m.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: GL entry-point callers guarantee 16 readable float elements.
    let values = unsafe { std::slice::from_raw_parts(m, 16) };
    let mut out = [0.; 16]; for (to, from) in out.iter_mut().zip(values) { *to = *from as f64; }
    if multiply { apply_matrix(Matrix(out)); } else { apply(|r| r.load_matrix(Matrix(out))); }
}

/// # Safety
/// A matching host-managed legacy context must be bound on this thread; `m`
/// must point to 16 readable column-major doubles.
#[no_mangle]
pub unsafe extern "system" fn glLoadMatrixd(m: *const f64) { matrix_d(m, false); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread; `m`
/// must point to 16 readable column-major doubles.
#[no_mangle]
pub unsafe extern "system" fn glMultMatrixd(m: *const f64) { matrix_d(m, true); }
fn matrix_d(m: *const f64, multiply: bool) {
    if m.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: GL entry-point callers guarantee 16 readable double elements.
    let values = unsafe { std::slice::from_raw_parts(m, 16) };
    let mut out = [0.; 16]; out.copy_from_slice(values);
    if multiply { apply_matrix(Matrix(out)); } else { apply(|r| r.load_matrix(Matrix(out))); }
}

/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glBegin(mode: u32) { if let Some(mode) = primitive(mode) { apply(|r| r.begin(mode)); } else { record_error_code(INVALID_ENUM); } }
/// End a batch and synchronously invoke the host draw callback.
///
/// # Safety
/// A matching host-managed legacy context must be bound; the callback supplied
/// to `proton_legacy_bind` must satisfy its contract.
#[no_mangle]
pub unsafe extern "system" fn glEnd() {
    let Some(batch) = apply(|r| r.end()) else { return; };
    let info = BOUND.with(|slot| slot.try_borrow().ok().and_then(|s| s.as_ref().map(|b| (b.draw, b.user))));
    let Some((draw, user)) = info else { record_error_code(INVALID_OPERATION); return; };
    submit(batch, draw, user);
}
fn submit(batch: Batch, draw: DrawCallback, user: *mut c_void) {
    if batch.vertices.is_empty() { return; }
    let mode = match batch.mode { DrawMode::Points => 0, DrawMode::Lines => 1, DrawMode::Triangles => 4 };
    // SAFETY: host contract requires a synchronous, non-unwinding callback;
    // vertex allocation remains alive throughout the call. Vertex limit bounds
    // count well below u32::MAX. The pointer must not be retained by the host.
    if unsafe { draw(mode, batch.vertices.as_ptr(), batch.vertices.len() as u32, user) } == 0 { record_error_code(INVALID_OPERATION); }
}
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glColor4f(r: f32,g: f32,b: f32,a: f32) { apply(|s| { s.color([r,g,b,a]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glColor3f(r: f32,g: f32,b: f32) { apply(|s| { s.color([r,g,b,1.]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glColor4ub(r: u8,g: u8,b: u8,a: u8) { apply(|s| { s.color([r as f32/255.,g as f32/255.,b as f32/255.,a as f32/255.]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glColor3ub(r: u8,g: u8,b: u8) { apply(|s| { s.color([r as f32/255.,g as f32/255.,b as f32/255.,1.]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glVertex2d(x: f64,y: f64) { apply(|s| s.vertex([x,y,0.,1.])); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glVertex3d(x: f64,y: f64,z: f64) { apply(|s| s.vertex([x,y,z,1.])); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glVertex4d(x: f64,y: f64,z: f64,w: f64) { apply(|s| s.vertex([x,y,z,w])); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glVertex2f(x: f32,y: f32) { apply(|s| s.vertex([x as f64,y as f64,0.,1.])); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glVertex3f(x: f32,y: f32,z: f32) { apply(|s| s.vertex([x as f64,y as f64,z as f64,1.])); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glVertex4f(x: f32,y: f32,z: f32,w: f32) { apply(|s| s.vertex([x as f64,y as f64,z as f64,w as f64])); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord1f(s: f32) { apply(|r| { r.tex_coord([s as f64,0.,0.,1.]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord3f(s: f32,t: f32,r: f32) { apply(|state| { state.tex_coord([s as f64,t as f64,r as f64,1.]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord2f(s: f32,t: f32) { apply(|r| { r.tex_coord([s as f64,t as f64,0.,1.]); Ok(()) }); }
/// # Safety
/// A matching host-managed legacy context must be bound on this thread.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord4f(s: f32,t: f32,r: f32,q: f32) { apply(|state| { state.tex_coord([s as f64,t as f64,r as f64,q as f64]); Ok(()) }); }


// Pointer variants used by desktop GL callers. They copy only the documented
// number of elements and reuse the scalar path, including context validation.
/// # Safety
/// A legacy context must be bound; `v` must point to 2 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glVertex2fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 2 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 2) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glVertex2f(a[0], a[1]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 3 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glVertex3fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 3 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 3) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glVertex3f(a[0], a[1], a[2]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 4 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glVertex4fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 4 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 4) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glVertex4f(a[0], a[1], a[2], a[3]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 2 readable f64 values.
#[no_mangle]
pub unsafe extern "system" fn glVertex2dv(v: *const f64) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 2 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 2) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glVertex2d(a[0], a[1]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 3 readable f64 values.
#[no_mangle]
pub unsafe extern "system" fn glVertex3dv(v: *const f64) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 3 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 3) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glVertex3d(a[0], a[1], a[2]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 4 readable f64 values.
#[no_mangle]
pub unsafe extern "system" fn glVertex4dv(v: *const f64) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 4 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 4) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glVertex4d(a[0], a[1], a[2], a[3]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 3 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glColor3fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 3 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 3) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glColor3f(a[0], a[1], a[2]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 3 readable u8 values.
#[no_mangle]
pub unsafe extern "system" fn glColor3ubv(v: *const u8) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 3 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 3) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glColor3ub(a[0], a[1], a[2]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 4 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glColor4fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 4 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 4) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glColor4f(a[0], a[1], a[2], a[3]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 4 readable u8 values.
#[no_mangle]
pub unsafe extern "system" fn glColor4ubv(v: *const u8) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 4 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 4) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glColor4ub(a[0], a[1], a[2], a[3]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 1 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord1fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 1 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 1) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glTexCoord1f(a[0]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 2 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord2fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 2 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 2) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glTexCoord2f(a[0], a[1]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 3 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord3fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 3 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 3) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glTexCoord3f(a[0], a[1], a[2]) };
}
/// # Safety
/// A legacy context must be bound; `v` must point to 4 readable f32 values.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord4fv(v: *const f32) {
    if v.is_null() { record_error_code(INVALID_VALUE); return; }
    // SAFETY: the caller supplies 4 initialized elements.
    let a = unsafe { std::slice::from_raw_parts(v, 4) };
    // SAFETY: the caller also guarantees a bound legacy context.
    unsafe { glTexCoord4f(a[0], a[1], a[2], a[3]) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SHIM_ERROR;
    unsafe extern "system" fn capture(mode: u32, ptr: *const Vertex, count: u32, user: *mut c_void) -> i32 {
        assert_eq!(mode, 4);
        // SAFETY: test passes valid mutable Vec and callback contract guarantees
        // count valid vertices for the duration of this call.
        let out = unsafe { &mut *user.cast::<Vec<Vertex>>() };
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, count as usize) });
        1
    }
    #[test]
    fn explicit_host_translates_legacy_calls_and_errors() {
        SHIM_ERROR.with(|e| e.set(0));
        let id = proton_legacy_create(4); assert_ne!(id,0);
        let mut out = Vec::<Vertex>::new();
        // SAFETY: callback and output Vec outlive bind and follow callback rules;
        // test uses no actual EGL calls and verifies the isolated ABI contract.
        unsafe {
            assert_eq!(proton_legacy_bind(id,Some(capture),(&mut out as *mut Vec<Vertex>).cast()),1);
            glMatrixMode(0x1700); glLoadMatrixd(Matrix::IDENTITY.0.as_ptr()); glTranslatef(0.25,0.,0.);
            glMatrixMode(0x1702); glTranslatef(0.5,0.,0.);
            glColor4ubv([255,128,0,255].as_ptr()); glTexCoord2fv([0.25,0.5].as_ptr());
            glBegin(7);
            glVertex3dv([-0.5,-0.5,0.].as_ptr()); glVertex2fv([0.5,-0.5].as_ptr()); glVertex2f(0.5,0.5); glVertex2f(-0.5,0.5);
            glEnd();
            assert_eq!(out.len(),6);
            assert_eq!(out[0].position,[-0.25,-0.5,0.,1.]);
            assert_eq!(out[0].color,[1.,128. / 255.,0.,1.]);
            assert_eq!(out[0].tex_coord,[0.75,0.5,0.,1.]);
            assert_eq!(SHIM_ERROR.with(|e| e.replace(0)),0);
            glVertex2f(0.,0.);
            assert_eq!(SHIM_ERROR.with(|e| e.replace(0)),INVALID_OPERATION);
            glMatrixMode(0xffff);
            assert_eq!(SHIM_ERROR.with(|e| e.replace(0)),INVALID_ENUM);
            glVertex3fv(std::ptr::null());
            assert_eq!(SHIM_ERROR.with(|e| e.replace(0)),INVALID_VALUE);
            glLoadMatrixd(std::ptr::null());
            assert_eq!(SHIM_ERROR.with(|e| e.replace(0)),INVALID_VALUE);
            assert_eq!(proton_legacy_destroy(id),0);
            assert_eq!(SHIM_ERROR.with(|e| e.replace(0)),INVALID_OPERATION);
            assert_eq!(proton_legacy_unbind(),1);
            assert_eq!(proton_legacy_destroy(id),1);
        }
    }
}
