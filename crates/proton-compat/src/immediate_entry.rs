//! `glBegin`/`glEnd` immediate mode without a host bind.
//!
//! [`crate::legacy_ffi`] requires the host to create and bind a context object
//! before any of it works, which is right for an explicit-ABI experiment and
//! wrong for a renderer plugin: an application that calls `glBegin` has no idea
//! it must bind anything first. This module is the host-free version, compiled
//! together with [`crate::state_entry`], [`crate::list_entry`] and
//! [`crate::pipeline_entry`] into the one fixed-state feature. It is excluded
//! when `experimental-legacy-ffi` is on, because that feature already defines
//! these symbols against its own bound context.
//!
//! ## How a batch reaches the screen
//!
//! Desktop GL transforms a `glBegin` block with the matrices current at
//! `glBegin`. [`crate::immediate::Recorder`] does the same thing, so a batch is
//! stored in **clip space**: `glBegin` primes the recorder with the current
//! modelview·projection and texture matrix, and `glEnd` hands the result to a
//! submitter the host installs with [`proton_immediate_set_submitter`]. The
//! callback shape matches `legacy_ffi`'s: a GLES primitive mode, interleaved
//! `Vertex` records, a count and a user pointer.
//!
//! With no submitter installed the batch is drawn by this layer itself through
//! [`crate::batch_upload`], which binds the program's `proton_*` attributes to a
//! streaming buffer. If that is not possible either — no program bound, no
//! attribute locations, or the driver refused — the batch is **counted**, not
//! dropped silently: [`ImmediateStats::unsubmitted`] and the
//! `proton_state_immediate_*` exports make it visible in a device log.
//!
//! ## What is missing
//!
//! Per-vertex normals are not carried in a [`Vertex`], so immediate-mode
//! geometry is not lit even though fixed-function lighting is modelled. Textures
//! use unit 0 only. A `glBegin` block inside a display list is refused (it would
//! bake the matrices of the moment the list was compiled) and marks the list
//! partial.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use crate::immediate::{Batch, DrawMode, Error, MatrixMode, Mode, Recorder, Vertex};

const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_OUT_OF_MEMORY: u32 = 0x0505;

/// Same bound as the legacy path: input vertices per begin/end.
const MAX_INPUT_VERTICES: usize = 65_536;

/// Host submission callback: GLES primitive mode, interleaved clip-space
/// vertices, vertex count, user pointer. Returns non-zero on success.
///
/// The pointer is borrowed for the call only; the host must consume or copy the
/// vertices synchronously, must not unwind, and must leave GLES state as it found
/// it.
pub type SubmitFn = unsafe extern "system" fn(u32, *const Vertex, u32, *mut c_void) -> i32;

/// What immediate mode has done on this thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImmediateStats {
    /// `glBegin` calls with a valid primitive mode.
    pub begins: u32,
    /// Completed batches.
    pub batches: u32,
    /// Vertices handed to a submitter.
    pub vertices: u64,
    /// Completed batches no submitter could draw.
    pub unsubmitted: u32,
    /// Completed batches this layer drew itself through the program's attributes.
    pub uploaded: u32,
}

thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
    static SUBMITTER: Cell<Option<(SubmitFn, *mut c_void)>> = const { Cell::new(None) };
    static BEGIN_OPEN: Cell<bool> = const { Cell::new(false) };
    static STATS: Cell<ImmediateStats> = const { Cell::new(ImmediateStats {
        begins: 0, batches: 0, vertices: 0, unsubmitted: 0, uploaded: 0,
    }) };
}

fn report_error(error: Error) {
    crate::record_error_code(match error {
        Error::InvalidOperation => GL_INVALID_OPERATION,
        Error::StackOverflow => 0x0503,
        Error::StackUnderflow => 0x0504,
        Error::OutOfMemory => GL_OUT_OF_MEMORY,
    });
}

/// Run `apply` against this thread's recorder, creating it on first use.
fn with_recorder<R>(apply: impl FnOnce(&mut Recorder) -> R) -> Option<R> {
    RECORDER.with(|slot| {
        let mut slot = match slot.try_borrow_mut() {
            Ok(slot) => slot,
            // Re-entering from a submitter callback is a programming error; the
            // alternative (panicking across the FFI boundary) is worse.
            Err(_) => {
                crate::record_error_code(GL_INVALID_OPERATION);
                return None;
            }
        };
        let recorder = slot.get_or_insert_with(|| Recorder::new(MAX_INPUT_VERTICES));
        Some(apply(recorder))
    })
}

fn update_stats(apply: impl FnOnce(&mut ImmediateStats)) {
    STATS.with(|stats| {
        let mut value = stats.get();
        apply(&mut value);
        stats.set(value);
    });
}

/// Counters for this thread.
pub fn stats() -> ImmediateStats {
    STATS.with(Cell::get)
}

/// Whether a `glBegin` block is open.
pub fn in_begin() -> bool {
    BEGIN_OPEN.with(Cell::get)
}

/// Drop the recorder, the submitter and the counters, as when the context
/// changes.
pub fn reset() {
    RECORDER.with(|slot| *slot.borrow_mut() = None);
    SUBMITTER.with(|submitter| submitter.set(None));
    BEGIN_OPEN.with(|flag| flag.set(false));
    update_stats(|stats| *stats = ImmediateStats::default());
}

/// Mirror `glColor*` into the recorder's current colour.
///
/// [`crate::state_entry`] owns the `glColor3f`/`glColor4f` symbols (they feed
/// [`crate::fixed_state`]), so it calls this to keep the recorder in step.
pub fn set_color(color: [f32; 4]) {
    with_recorder(|recorder| recorder.color(color));
}

/// Mirror `glTexCoord*` into the recorder's current texture coordinate.
pub fn set_tex_coord(coord: [f64; 4]) {
    with_recorder(|recorder| recorder.tex_coord(coord));
}

pub fn primitive(mode: u32) -> Option<Mode> {
    match mode {
        0 => Some(Mode::Points),
        1 => Some(Mode::Lines),
        2 => Some(Mode::LineLoop),
        3 => Some(Mode::LineStrip),
        4 => Some(Mode::Triangles),
        5 => Some(Mode::TriangleStrip),
        6 => Some(Mode::TriangleFan),
        7 => Some(Mode::Quads),
        8 => Some(Mode::QuadStrip),
        9 => Some(Mode::Polygon),
        _ => None,
    }
}

fn requires_begin<T>(apply: impl FnOnce(&mut Recorder) -> Result<T, Error>) -> Option<T> {
    with_recorder(|recorder| match apply(recorder) {
        Ok(value) => Some(value),
        Err(error) => {
            report_error(error);
            None
        }
    })
    .flatten()
}

// -------------------------------------------------------------- entry points --

#[no_mangle]
pub extern "system" fn glBegin(mode: u32) {
    let Some(primitive) = primitive(mode) else {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    };
    if in_begin() {
        // Nested glBegin is GL_INVALID_OPERATION in desktop GL.
        crate::record_error_code(GL_INVALID_OPERATION);
        return;
    }
    // Prime the recorder with the transform current *now*: desktop GL transforms
    // a begin/end block with the matrices that were current at glBegin.
    let derived = crate::fixed_state::with_current(|state| state.derive());
    let started = with_recorder(|recorder| {
        let _ = recorder.matrix_mode(MatrixMode::ModelView);
        let _ = recorder.load_matrix(derived.modelview_projection);
        let _ = recorder.matrix_mode(MatrixMode::Texture);
        let _ = recorder.load_matrix(derived.texture[0]);
        let _ = recorder.matrix_mode(MatrixMode::ModelView);
        recorder.begin(primitive).is_ok()
    })
    .unwrap_or(false);
    if !started {
        return;
    }
    BEGIN_OPEN.with(|flag| flag.set(true));
    update_stats(|stats| stats.begins += 1);
}

#[no_mangle]
pub extern "system" fn glEnd() {
    if !in_begin() {
        crate::record_error_code(GL_INVALID_OPERATION);
        return;
    }
    BEGIN_OPEN.with(|flag| flag.set(false));
    let Some(batch) = requires_begin(|recorder| recorder.end()) else { return };
    update_stats(|stats| stats.batches += 1);
    submit(batch);
}

fn submit(batch: Batch) {
    if batch.vertices.is_empty() {
        return;
    }
    // A list being compiled cannot store a batch that was transformed at record
    // time, so refuse it and let the list report itself as partial.
    if crate::list_entry::is_compiling() {
        crate::list_entry::note_uncaptured();
        update_stats(|stats| stats.unsubmitted += 1);
        return;
    }
    let Some((submit_fn, user)) = SUBMITTER.with(Cell::get) else {
        // No host submitter: draw it ourselves through the program's attributes.
        let report = crate::batch_upload::upload_current(&batch);
        if report.drawn {
            update_stats(|stats| {
                stats.vertices += u64::from(report.vertices);
                stats.uploaded += 1;
            });
        } else {
            update_stats(|stats| stats.unsubmitted += 1);
        }
        return;
    };
    let mode = match batch.mode {
        DrawMode::Points => 0,
        DrawMode::Lines => 1,
        DrawMode::Triangles => 4,
    };
    // SAFETY: the host contract requires a synchronous, non-unwinding callback
    // that does not retain the pointer. The batch outlives the call, and the
    // vertex limit bounds the count well below u32::MAX.
    let accepted = unsafe { submit_fn(mode, batch.vertices.as_ptr(), batch.vertices.len() as u32, user) };
    if accepted == 0 {
        crate::record_error_code(GL_INVALID_OPERATION);
        update_stats(|stats| stats.unsubmitted += 1);
        return;
    }
    let count = batch.vertices.len() as u64;
    update_stats(|stats| stats.vertices += count);
}

/// Install (or clear) the batch submitter.
///
/// Returns 1 when a submitter is now installed, 0 otherwise. Passing `None`
/// clears it.
///
/// # Safety
/// `user` must remain valid until the submitter is replaced or cleared, and the
/// function must satisfy [`SubmitFn`]'s contract.
#[no_mangle]
pub unsafe extern "C" fn proton_immediate_set_submitter(submit: Option<SubmitFn>, user: *mut c_void) -> i32 {
    match submit {
        Some(submit) => {
            SUBMITTER.with(|slot| slot.set(Some((submit, user))));
            1
        }
        None => {
            SUBMITTER.with(|slot| slot.set(None));
            0
        }
    }
}

// -------------------------------------------------------------------- exports --

#[no_mangle]
pub extern "system" fn proton_state_immediate_begins() -> u32 {
    stats().begins
}

#[no_mangle]
pub extern "system" fn proton_state_immediate_batches() -> u32 {
    stats().batches
}

#[no_mangle]
pub extern "system" fn proton_state_immediate_vertices() -> u32 {
    stats().vertices as u32
}

/// Batches that had no submitter (or were refused during a display-list
/// compilation). Zero is the healthy value once a submitter is installed.
#[no_mangle]
pub extern "system" fn proton_state_immediate_unsubmitted() -> u32 {
    stats().unsubmitted
}

/// Batches this layer drew itself, through the current program's attributes.
#[no_mangle]
pub extern "system" fn proton_state_immediate_uploaded() -> u32 {
    stats().uploaded
}

#[no_mangle]
pub extern "system" fn proton_state_immediate_reset() {
    reset();
}

// --------------------------------------------------------- vertex/colour API --
// `glColor3f`, `glColor4f`, `glTexCoord2f` and `glTexCoord4f` live in
// `state_entry`; the rest of the family has no other definition.

#[no_mangle]
pub extern "system" fn glVertex2f(x: f32, y: f32) {
    let _ = requires_begin(|recorder| recorder.vertex([x as f64, y as f64, 0., 1.]));
}

#[no_mangle]
pub extern "system" fn glVertex2d(x: f64, y: f64) {
    let _ = requires_begin(|recorder| recorder.vertex([x, y, 0., 1.]));
}

#[no_mangle]
pub extern "system" fn glVertex3f(x: f32, y: f32, z: f32) {
    let _ = requires_begin(|recorder| recorder.vertex([x as f64, y as f64, z as f64, 1.]));
}

#[no_mangle]
pub extern "system" fn glVertex3d(x: f64, y: f64, z: f64) {
    let _ = requires_begin(|recorder| recorder.vertex([x, y, z, 1.]));
}

#[no_mangle]
pub extern "system" fn glVertex4f(x: f32, y: f32, z: f32, w: f32) {
    let _ = requires_begin(|recorder| recorder.vertex([x as f64, y as f64, z as f64, w as f64]));
}

#[no_mangle]
pub extern "system" fn glVertex4d(x: f64, y: f64, z: f64, w: f64) {
    let _ = requires_begin(|recorder| recorder.vertex([x, y, z, w]));
}

/// # Safety
/// `v` must point to two readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glVertex2fv(v: *const f32) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees two readable floats.
    let values = unsafe { std::slice::from_raw_parts(v, 2) };
    glVertex2f(values[0], values[1]);
}

/// # Safety
/// `v` must point to three readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glVertex3fv(v: *const f32) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees three readable floats.
    let values = unsafe { std::slice::from_raw_parts(v, 3) };
    glVertex3f(values[0], values[1], values[2]);
}

/// # Safety
/// `v` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glVertex4fv(v: *const f32) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees four readable floats.
    let values = unsafe { std::slice::from_raw_parts(v, 4) };
    glVertex4f(values[0], values[1], values[2], values[3]);
}

/// # Safety
/// `v` must point to two readable doubles, or be null.
#[no_mangle]
pub unsafe extern "system" fn glVertex2dv(v: *const f64) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees two readable doubles.
    let values = unsafe { std::slice::from_raw_parts(v, 2) };
    glVertex2d(values[0], values[1]);
}

/// # Safety
/// `v` must point to three readable doubles, or be null.
#[no_mangle]
pub unsafe extern "system" fn glVertex3dv(v: *const f64) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees three readable doubles.
    let values = unsafe { std::slice::from_raw_parts(v, 3) };
    glVertex3d(values[0], values[1], values[2]);
}

/// # Safety
/// `v` must point to four readable doubles, or be null.
#[no_mangle]
pub unsafe extern "system" fn glVertex4dv(v: *const f64) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees four readable doubles.
    let values = unsafe { std::slice::from_raw_parts(v, 4) };
    glVertex4d(values[0], values[1], values[2], values[3]);
}

#[no_mangle]
pub extern "system" fn glColor3ub(r: u8, g: u8, b: u8) {
    set_color([r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.]);
}

#[no_mangle]
pub extern "system" fn glColor4ub(r: u8, g: u8, b: u8, a: u8) {
    set_color([r as f32 / 255., g as f32 / 255., b as f32 / 255., a as f32 / 255.]);
}

/// # Safety
/// `v` must point to three readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glColor3fv(v: *const f32) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees three readable floats.
    let values = unsafe { std::slice::from_raw_parts(v, 3) };
    set_color([values[0], values[1], values[2], 1.]);
}

/// # Safety
/// `v` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glColor4fv(v: *const f32) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees four readable floats.
    let values = unsafe { std::slice::from_raw_parts(v, 4) };
    set_color([values[0], values[1], values[2], values[3]]);
}

/// # Safety
/// `v` must point to three readable bytes, or be null.
#[no_mangle]
pub unsafe extern "system" fn glColor3ubv(v: *const u8) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees three readable bytes.
    let values = unsafe { std::slice::from_raw_parts(v, 3) };
    glColor3ub(values[0], values[1], values[2]);
}

/// # Safety
/// `v` must point to four readable bytes, or be null.
#[no_mangle]
pub unsafe extern "system" fn glColor4ubv(v: *const u8) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees four readable bytes.
    let values = unsafe { std::slice::from_raw_parts(v, 4) };
    glColor4ub(values[0], values[1], values[2], values[3]);
}

#[no_mangle]
pub extern "system" fn glTexCoord1f(s: f32) {
    set_tex_coord([s as f64, 0., 0., 1.]);
}

#[no_mangle]
pub extern "system" fn glTexCoord2fv(v: *const f32) {
    // SAFETY: forwarded to the checked vector form below.
    unsafe { copy_tex_coord(v, 2) }
}

/// # Safety
/// `v` must point to `count` readable floats, or be null.
unsafe fn copy_tex_coord(v: *const f32, count: usize) {
    if v.is_null() {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    // SAFETY: the caller guarantees `count` readable floats.
    let values = unsafe { std::slice::from_raw_parts(v, count) };
    let mut coord = [0.0_f64, 0., 0., 1.];
    for (slot, value) in coord.iter_mut().zip(values.iter()) {
        *slot = *value as f64;
    }
    set_tex_coord(coord);
}

/// # Safety
/// `v` must point to one readable float, or be null.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord1fv(v: *const f32) {
    // SAFETY: one readable float.
    unsafe { copy_tex_coord(v, 1) }
}

/// # Safety
/// `v` must point to three readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord3fv(v: *const f32) {
    // SAFETY: three readable floats.
    unsafe { copy_tex_coord(v, 3) }
}

/// # Safety
/// `v` must point to four readable floats, or be null.
#[no_mangle]
pub unsafe extern "system" fn glTexCoord4fv(v: *const f32) {
    // SAFETY: four readable floats.
    unsafe { copy_tex_coord(v, 4) }
}

#[no_mangle]
pub extern "system" fn glTexCoord3f(s: f32, t: f32, r: f32) {
    set_tex_coord([s as f64, t as f64, r as f64, 1.]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixed_state;
    use crate::immediate::MatrixMode as StateMatrixMode;
    use std::sync::Mutex;

    /// The submitter is a thread-local pointer pair, so a test that installs one
    /// must not run concurrently with another that does. These tests all take
    /// this lock; they also restore the process-wide pipeline flags.
    static SERIAL: Mutex<()> = Mutex::new(());

    struct Harness {
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    impl Harness {
        fn new() -> Self {
            let guard = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            reset();
            fixed_state::reset_current();
            crate::list_entry::reset();
            crate::draw_path::set_enabled(true);
            Self { _guard: guard }
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            reset();
            fixed_state::reset_current();
            crate::list_entry::reset();
            crate::draw_path::set_enabled(false);
        }
    }

    /// Records the submitted batches in a thread-local so the FFI-shaped
    /// callback can reach them.
    thread_local! {
        static SUBMITTED: RefCell<Vec<(u32, Vec<Vertex>)>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn record_submit(mode: u32, vertices: *const Vertex, count: u32, _user: *mut c_void) -> i32 {
        // SAFETY: the caller guarantees `count` readable vertices for this call.
        let slice = unsafe { std::slice::from_raw_parts(vertices, count as usize) };
        SUBMITTED.with(|slot| slot.borrow_mut().push((mode, slice.to_vec())));
        1
    }

    fn install_submitter() {
        // SAFETY: the callback outlives the test and never retains the pointer.
        unsafe { proton_immediate_set_submitter(Some(record_submit), std::ptr::null_mut()) };
        SUBMITTED.with(|slot| slot.borrow_mut().clear());
    }

    fn submitted() -> Vec<(u32, Vec<Vertex>)> {
        SUBMITTED.with(|slot| slot.borrow().clone())
    }

    #[test]
    fn a_triangle_becomes_one_clip_space_batch() {
        let _harness = Harness::new();
        install_submitter();

        glBegin(4); // GL_TRIANGLES
        glVertex2f(-1., -1.);
        glVertex2f(1., -1.);
        glVertex2f(0., 1.);
        glEnd();

        let batches = submitted();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].0, 4, "GL_TRIANGLES maps to the GLES mode");
        assert_eq!(batches[0].1.len(), 3);
        // Identity matrices: object space is already clip space.
        assert_eq!(batches[0].1[0].position, [-1., -1., 0., 1.]);
        let stats = stats();
        assert_eq!((stats.begins, stats.batches, stats.vertices), (1, 1, 3));
        assert_eq!(stats.unsubmitted, 0);
        assert_eq!(proton_state_immediate_batches(), 1);
        assert_eq!(proton_state_immediate_vertices(), 3);
    }

    #[test]
    fn quads_tessellate_into_two_triangles() {
        let _harness = Harness::new();
        install_submitter();

        glBegin(7); // GL_QUADS
        for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
            glVertex2f(x as f32, y as f32);
        }
        glEnd();

        let batches = submitted();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].0, 4, "a quad is submitted as triangles");
        assert_eq!(batches[0].1.len(), 6, "two triangles per quad");
    }

    #[test]
    fn the_current_transform_is_applied_at_begin_time() {
        let _harness = Harness::new();
        install_submitter();
        fixed_state::with_current(|state| {
            state.matrix_mode(StateMatrixMode::Projection);
            state.ortho(-1., 1., -1., 1., -1., 1.);
            state.matrix_mode(StateMatrixMode::ModelView);
            state.translate(0.5, 0., 0.);
        });

        glBegin(0); // GL_POINTS
        glVertex3f(0., 0., 0.);
        glEnd();
        let first = submitted();

        // A later change of the matrix must not affect the batch that was already
        // made: GL transforms at glBegin, and so does this path.
        fixed_state::with_current(|state| state.translate(10., 0., 0.));
        glBegin(0);
        glVertex3f(0., 0., 0.);
        glEnd();
        let both = submitted();

        assert_eq!(both.len(), 2);
        // Ortho maps x in [-1, 1] to clip space; the modelview moved x by 0.5.
        let x = both[0].1[0].position[0];
        assert!((x - 0.5).abs() < 1e-5, "clip x was {x}");
        let later = both[1].1[0].position[0];
        assert!(later > 1.0, "the second batch sees the second transform: {later}");
        assert_eq!(first.len(), 1);
    }

    #[test]
    fn a_batch_without_a_submitter_is_counted_not_drawn() {
        let _harness = Harness::new();
        // SAFETY: clearing a submitter is always valid.
        unsafe { proton_immediate_set_submitter(None, std::ptr::null_mut()) };

        glBegin(1); // GL_LINES
        glVertex2f(0., 0.);
        glVertex2f(1., 0.);
        glEnd();

        let stats = stats();
        assert_eq!(stats.batches, 1);
        assert_eq!(stats.unsubmitted, 1, "a missing submitter is visible, not silent");
        assert_eq!(stats.vertices, 0);
        assert_eq!(proton_state_immediate_unsubmitted(), 1);
    }

    #[test]
    fn misuse_is_reported_without_panicking() {
        let _harness = Harness::new();
        install_submitter();

        glBegin(99); // not a primitive
        assert!(!in_begin(), "an invalid mode opens nothing");
        glEnd();
        assert_eq!(stats().batches, 0);

        glBegin(4);
        assert!(in_begin());
        glBegin(4);
        assert!(in_begin(), "a nested glBegin is refused");
        glVertex2f(0., 0.);
        glEnd();
        assert!(!in_begin());
        assert_eq!(stats().batches, 1);
    }

    #[test]
    fn colours_and_texture_coordinates_reach_the_vertices() {
        let _harness = Harness::new();
        install_submitter();

        set_color([0.25, 0.5, 0.75, 1.]);
        set_tex_coord([0.125, 0.25, 0., 1.]);
        glBegin(0);
        glVertex2f(0., 0.);
        glEnd();

        let batches = submitted();
        let vertex = batches[0].1[0];
        assert_eq!(vertex.color, [0.25, 0.5, 0.75, 1.]);
        assert_eq!(vertex.tex_coord, [0.125, 0.25, 0., 1.]);

        // The byte forms scale into [0, 1].
        glColor3ub(255, 128, 0);
        glBegin(0);
        glVertex2f(0., 0.);
        glEnd();
        let batches = submitted();
        let color = batches[1].1[0].color;
        assert!((color[0] - 1.0).abs() < 1e-6);
        assert!((color[1] - 128.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn a_batch_during_list_compilation_marks_the_list_partial() {
        let _harness = Harness::new();
        install_submitter();

        let name = crate::list_entry::glGenLists(1);
        crate::list_entry::glNewList(name, 0x1300); // GL_COMPILE
        glBegin(4);
        glVertex2f(0., 0.);
        glVertex2f(1., 0.);
        glVertex2f(0., 1.);
        glEnd();
        crate::list_entry::glEndList();

        assert!(
            submitted().is_empty(),
            "drawing while compiling would be a GL_COMPILE violation"
        );
        assert_eq!(crate::list_entry::partial_lists(), 1, "the list says it is incomplete");
        assert_eq!(stats().unsubmitted, 1);
    }

    #[test]
    fn reset_clears_the_recorder_and_the_counters() {
        let _harness = Harness::new();
        install_submitter();
        glBegin(0);
        glVertex2f(0., 0.);
        glEnd();
        assert_eq!(stats().batches, 1);

        reset();
        assert_eq!(stats(), ImmediateStats::default());
        assert!(!in_begin());
        // The submitter is cleared too, so the next batch is counted.
        glBegin(0);
        glVertex2f(0., 0.);
        glEnd();
        assert_eq!(stats().unsubmitted, 1);
    }
}
