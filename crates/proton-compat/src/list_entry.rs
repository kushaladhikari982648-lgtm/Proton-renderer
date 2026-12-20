//! Desktop GL display-list entry points and the executor that replays them.
//!
//! Enabled by the `experimental-fixed-state` feature, next to
//! [`crate::state_entry`]. Lists are part of the fixed-function pipeline, not a
//! separate feature: a list stores the *translated* operations this crate
//! understands, so replaying one means driving [`crate::fixed_state`] and the
//! draw path exactly as if the calls had been made again.
//!
//! Recording follows the same switch as flushing ([`crate::draw_path::is_enabled`]):
//! when the pipeline is off, `glNewList`/`glEndList` accept the calls but nothing
//! is captured, so the layer never half-emulates a list.
//!
//! Two honesty mechanisms are built in:
//!
//! * [`note_uncaptured`] lets entry points that lists cannot represent (client
//!   array pointers, for example) flag the compilation. A list compiled with
//!   such calls is counted as *partial* instead of looking correct.
//! * A `glBegin`/`glEnd` block replayed from a list cannot be submitted yet,
//!   because there is no immediate-mode batch uploader. Those batches are
//!   counted by [`proton_state_list_unsupported`] rather than silently dropped.
//!
//! Replay forwards raster state (`glEnable`, `glDisable`, `glBindTexture`,
//! `glActiveTexture`) to GLES and applies transform/attribute state to
//! [`crate::fixed_state`]. [`StateExecutor::state_only`] skips the GL forwarding,
//! which is what tests use without a context.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use crate::display_list::{DisplayLists, ListError, ListExecutor, ListOp, ListStats};
use crate::fixed_state::with_current;
use crate::matrix::StackError;

const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_STACK_OVERFLOW: u32 = 0x0503;
const GL_STACK_UNDERFLOW: u32 = 0x0504;

const GL_COMPILE: u32 = 0x1300;
const GL_COMPILE_AND_EXECUTE: u32 = 0x1301;

const GL_TEXTURE0: u32 = 0x84C0;

const GL_BYTE: u32 = 0x1400;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_SHORT: u32 = 0x1402;
const GL_UNSIGNED_SHORT: u32 = 0x1403;
const GL_INT: u32 = 0x1404;
const GL_UNSIGNED_INT: u32 = 0x1405;
const GL_FLOAT: u32 = 0x1406;
const GL_2_BYTES: u32 = 0x1407;
const GL_3_BYTES: u32 = 0x1408;
const GL_4_BYTES: u32 = 0x1409;

thread_local! {
    static LISTS: RefCell<DisplayLists> = RefCell::new(DisplayLists::new());
    /// Whether the open list must also execute its commands as they are made
    /// (`GL_COMPILE_AND_EXECUTE`).
    static EXECUTE_WHILE_COMPILING: Cell<bool> = Cell::new(false);
    /// Draw-path and uncaptured counters when the open list started compiling.
    static RECORD_START: Cell<Option<(u32, u64)>> = Cell::new(None);
    /// Commands seen while compiling that a list cannot store. Lists belong to
    /// one context on one thread, so these counters are thread-local too: a
    /// process-wide counter would mix two contexts' compilations together.
    static UNCAPTURED: Cell<u64> = Cell::new(0);
    /// Lists compiled while such commands were seen.
    static PARTIAL_LISTS: Cell<u64> = Cell::new(0);
    /// `glBegin`/`glEnd` batches replayed without a submission path.
    static UNSUPPORTED_DRAWS: Cell<u64> = Cell::new(0);
}

fn uncaptured() -> u64 { UNCAPTURED.with(Cell::get) }
fn add_uncaptured() { UNCAPTURED.with(|cell| cell.set(cell.get() + 1)); }
/// Lists compiled while commands the recorder could not store were issued.
pub fn partial_lists() -> u64 { PARTIAL_LISTS.with(Cell::get) }
fn add_partial_list() { PARTIAL_LISTS.with(|cell| cell.set(cell.get() + 1)); }
/// `glBegin`/`glEnd` batches replayed without a submission path.
pub fn unsupported_draws() -> u64 { UNSUPPORTED_DRAWS.with(Cell::get) }
fn add_unsupported_draw() { UNSUPPORTED_DRAWS.with(|cell| cell.set(cell.get() + 1)); }

/// Run `apply` against this thread's display lists.
pub fn with_lists<R>(apply: impl FnOnce(&mut DisplayLists) -> R) -> R {
    LISTS.with(|lists| apply(&mut lists.borrow_mut()))
}

/// Offer `op` to the open list.
///
/// Returns true when the operation was captured and the caller must therefore
/// *not* execute it now. `GL_COMPILE_AND_EXECUTE` lists capture and also run,
/// which is why this returns false in that mode.
pub fn record(op: ListOp) -> bool {
    if !crate::draw_path::is_enabled() {
        return false;
    }
    let captured = with_lists(|lists| lists.record(op));
    captured && !EXECUTE_WHILE_COMPILING.with(Cell::get)
}

/// Report a command that cannot be stored in a list. While a list is being
/// compiled this marks the list as partial.
pub fn note_uncaptured() {
    if is_compiling() {
        add_uncaptured();
    }
}

/// Whether a list is currently being compiled on this thread.
pub fn is_compiling() -> bool {
    with_lists(|lists| lists.recording_name().is_some())
}

/// Counters for the lists owned by this thread.
pub fn stats() -> ListStats {
    with_lists(|lists| lists.counters())
}

/// Drop every list and clear the counters.
pub fn reset() {
    with_lists(|lists| lists.reset());
    EXECUTE_WHILE_COMPILING.with(|flag| flag.set(false));
    RECORD_START.with(|slot| slot.set(None));
    UNCAPTURED.with(|cell| cell.set(0));
    PARTIAL_LISTS.with(|cell| cell.set(0));
    UNSUPPORTED_DRAWS.with(|cell| cell.set(0));
}

fn report(error: ListError) {
    crate::record_error_code(error.gl_error());
}

fn report_stack(result: Result<(), StackError>) {
    match result {
        Ok(()) => {}
        Err(StackError::Overflow) => crate::record_error_code(GL_STACK_OVERFLOW),
        Err(StackError::Underflow) => crate::record_error_code(GL_STACK_UNDERFLOW),
    }
}

// ------------------------------------------------------------------- executor --

/// Applies replayed operations to fixed-function state, and optionally forwards
/// raster state to GLES.
pub struct StateExecutor {
    forward_gl: bool,
    /// Batches that had no submission path.
    pub unsupported_draws: u32,
}

impl StateExecutor {
    /// Replay into GLES as well as into [`crate::fixed_state`].
    pub fn full() -> Self {
        Self { forward_gl: true, unsupported_draws: 0 }
    }

    /// Replay only into the CPU-side state. Used by tests, and by a host that
    /// installs its own GL bridge.
    pub fn state_only() -> Self {
        Self { forward_gl: false, unsupported_draws: 0 }
    }
}

impl ListExecutor for StateExecutor {
    fn apply(&mut self, op: &ListOp) -> Result<(), ListError> {
        match op {
            ListOp::MatrixMode(mode) => with_current(|state| state.matrix_mode(*mode)),
            ListOp::LoadIdentity => with_current(|state| state.load_identity()),
            ListOp::Load(matrix) => with_current(|state| state.load(*matrix)),
            ListOp::Multiply(matrix) => with_current(|state| state.multiply(*matrix)),
            ListOp::Translate(v) => with_current(|state| state.translate(v[0], v[1], v[2])),
            ListOp::Rotate { degrees, axis } => {
                with_current(|state| state.rotate(*degrees, axis[0], axis[1], axis[2]))
            }
            ListOp::Scale(v) => with_current(|state| state.scale(v[0], v[1], v[2])),
            ListOp::Ortho(a) => with_current(|state| state.ortho(a[0], a[1], a[2], a[3], a[4], a[5])),
            ListOp::Frustum(a) => with_current(|state| state.frustum(a[0], a[1], a[2], a[3], a[4], a[5])),
            ListOp::PushMatrix => {
                let mut result = Ok(());
                with_current(|state| result = state.push());
                report_stack(result);
            }
            ListOp::PopMatrix => {
                let mut result = Ok(());
                with_current(|state| result = state.pop());
                report_stack(result);
            }
            ListOp::Color(color) => with_current(|state| state.set_color(*color)),
            ListOp::Normal(normal) => with_current(|state| state.set_normal(*normal)),
            // `glTexCoord` targets the unit selected by `glActiveTexture`, which
            // is how `state_entry` records it too.
            ListOp::TexCoord(coord) => with_current(|state| {
                let unit = state.active_unit();
                let _ = state.set_tex_coord(unit, *coord);
            }),
            ListOp::MultiTexCoord { target, coord } => {
                let unit = target.wrapping_sub(GL_TEXTURE0) as usize;
                let mut invalid = false;
                with_current(|state| invalid = state.set_tex_coord(unit, *coord).is_err());
                if invalid {
                    crate::record_error_code(GL_INVALID_ENUM);
                }
            }
            ListOp::ActiveTexture(texture) => {
                if self.forward_gl {
                    // SAFETY: the caller of glCallList has a current context.
                    unsafe { crate::glActiveTexture(*texture) };
                }
            }
            ListOp::ClientActiveTexture(texture) => {
                if self.forward_gl {
                    crate::client_arrays::glClientActiveTexture(*texture);
                }
            }
            ListOp::BindTexture { target, texture } => {
                if self.forward_gl {
                    // SAFETY: the caller of glCallList has a current context.
                    unsafe { crate::glBindTexture(*target, *texture) };
                }
            }
            ListOp::Enable(cap) => {
                if self.forward_gl {
                    // SAFETY: the caller of glCallList has a current context.
                    unsafe { crate::glEnable(*cap) };
                }
            }
            ListOp::Disable(cap) => {
                if self.forward_gl {
                    // SAFETY: the caller of glCallList has a current context.
                    unsafe { crate::glDisable(*cap) };
                }
            }
            ListOp::Draw(_batch) => {
                // No immediate-mode uploader exists yet, so a compiled
                // `glBegin`/`glEnd` block cannot be submitted. Count it: the
                // caller sees `proton_state_list_unsupported` grow instead of
                // wondering why geometry vanished.
                self.unsupported_draws += 1;
                add_unsupported_draw();
            }
            // Nested calls are resolved by the list owner before reaching the
            // executor.
            ListOp::Call(_) => {}
        }
        Ok(())
    }
}

// -------------------------------------------------------------- entry points --

/// `glGenLists`. A negative count is `GL_INVALID_VALUE`; 0 names yields 0.
#[no_mangle]
pub extern "system" fn glGenLists(count: i32) -> u32 {
    if count < 0 {
        crate::record_error_code(GL_INVALID_VALUE);
        return 0;
    }
    if !crate::draw_path::is_enabled() {
        return 0;
    }
    with_lists(|lists| lists.gen_lists(count as u32))
}

#[no_mangle]
pub extern "system" fn glDeleteLists(list: u32, count: i32) {
    if count < 0 {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    if let Err(error) = with_lists(|lists| lists.delete_lists(list, count as u32)) {
        report(error);
    }
}

#[no_mangle]
pub extern "system" fn glIsList(list: u32) -> u8 {
    u8::from(with_lists(|lists| lists.is_list(list)))
}

#[no_mangle]
pub extern "system" fn glNewList(list: u32, mode: u32) {
    if mode != GL_COMPILE && mode != GL_COMPILE_AND_EXECUTE {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    }
    if !crate::draw_path::is_enabled() {
        // The pipeline is off: accept the call, capture nothing. Reporting an
        // error would make a disabled pipeline look broken to the application.
        return;
    }
    if is_compiling() {
        crate::record_error_code(GL_INVALID_OPERATION);
        return;
    }
    match with_lists(|lists| lists.new_list(list)) {
        Ok(()) => {
            EXECUTE_WHILE_COMPILING.with(|flag| flag.set(mode == GL_COMPILE_AND_EXECUTE));
            let draws = crate::draw_path::stats().draws;
            let uncaptured = uncaptured();
            RECORD_START.with(|slot| slot.set(Some((draws, uncaptured))));
        }
        Err(error) => report(error),
    }
}

#[no_mangle]
pub extern "system" fn glEndList() {
    let name = match with_lists(|lists| lists.end_list()) {
        Ok(name) => name,
        Err(error) => {
            report(error);
            EXECUTE_WHILE_COMPILING.with(|flag| flag.set(false));
            RECORD_START.with(|slot| slot.set(None));
            return;
        }
    };
    let _ = name;
    // A list is only trustworthy if every command reached the recorder. Draws
    // that happened during compilation, and commands the recorder was told it
    // cannot store, mean this one is partial.
    let (draws_at_start, uncaptured_at_start) = RECORD_START.with(Cell::take).unwrap_or((0, 0));
    let draws_now = crate::draw_path::stats().draws;
    let uncaptured_now = uncaptured();
    if draws_now != draws_at_start || uncaptured_now != uncaptured_at_start {
        add_partial_list();
    }
    EXECUTE_WHILE_COMPILING.with(|flag| flag.set(false));
}

#[no_mangle]
pub extern "system" fn glCallList(list: u32) {
    let mut executor = StateExecutor::full();
    match with_lists(|lists| lists.call_list(list, &mut executor)) {
        Ok(_) => {}
        Err(error) => report(error),
    }
}

fn decode_names(count: usize, gl_type: u32, lists: *const c_void) -> Option<Vec<u32>> {
    if lists.is_null() {
        return None;
    }
    let mut names = Vec::with_capacity(count);
    // SAFETY: the caller guarantees `count` elements of `gl_type` at `lists`,
    // which GL requires for the types accepted below.
    unsafe {
        match gl_type {
            GL_UNSIGNED_BYTE => {
                let source = lists as *const u8;
                for index in 0..count {
                    names.push(u32::from(*source.add(index)));
                }
            }
            GL_BYTE => {
                let source = lists as *const i8;
                for index in 0..count {
                    names.push(u32::from(*source.add(index) as u8));
                }
            }
            GL_SHORT => {
                let source = lists as *const i16;
                for index in 0..count {
                    names.push(u32::from(*source.add(index) as u16));
                }
            }
            GL_UNSIGNED_SHORT => {
                let source = lists as *const u16;
                for index in 0..count {
                    names.push(u32::from(*source.add(index)));
                }
            }
            GL_INT => {
                let source = lists as *const i32;
                for index in 0..count {
                    names.push(*source.add(index) as u32);
                }
            }
            GL_UNSIGNED_INT => {
                let source = lists as *const u32;
                for index in 0..count {
                    names.push(*source.add(index));
                }
            }
            GL_FLOAT => {
                let source = lists as *const f32;
                for index in 0..count {
                    names.push(*source.add(index) as u32);
                }
            }
            // Packed types are base-256 big-endian, per the GL specification.
            GL_2_BYTES | GL_3_BYTES | GL_4_BYTES => {
                let width = match gl_type {
                    GL_2_BYTES => 2,
                    GL_3_BYTES => 3,
                    _ => 4,
                };
                let source = lists as *const u8;
                for index in 0..count {
                    let mut value = 0u32;
                    for byte in 0..width {
                        value = (value << 8) | u32::from(*source.add(index * width + byte));
                    }
                    names.push(value);
                }
            }
            _ => return None,
        }
    }
    Some(names)
}

/// `glCallLists`, with the element types desktop GL defines.
///
/// # Safety
/// `lists` must point to `count` readable elements of `gl_type`, or be null.
#[no_mangle]
pub unsafe extern "system" fn glCallLists(count: i32, gl_type: u32, lists: *const c_void) {
    if count < 0 {
        crate::record_error_code(GL_INVALID_VALUE);
        return;
    }
    let Some(names) = decode_names(count as usize, gl_type, lists) else {
        crate::record_error_code(GL_INVALID_ENUM);
        return;
    };
    let mut executor = StateExecutor::full();
    match with_lists(|store| store.call_lists(&names, &mut executor)) {
        Ok(_) => {}
        Err(error) => report(error),
    }
}

#[no_mangle]
pub extern "system" fn glListBase(base: u32) {
    with_lists(|lists| lists.set_list_base(base));
}

// -------------------------------------------------------------------- exports --

/// Compiled lists owned by this thread.
#[no_mangle]
pub extern "system" fn proton_state_lists() -> u32 {
    stats().lists as u32
}

/// `glCallList`/`glCallLists` executions that replayed at least one list.
#[no_mangle]
pub extern "system" fn proton_state_list_calls() -> u32 {
    stats().calls as u32
}

/// Operations applied by replay.
#[no_mangle]
pub extern "system" fn proton_state_list_ops() -> u32 {
    stats().ops as u32
}

/// Lists compiled while commands the recorder could not store were issued.
/// Zero is the healthy value; anything else means the list is incomplete.
#[no_mangle]
pub extern "system" fn proton_state_list_partial() -> u32 {
    partial_lists() as u32
}

/// `glBegin`/`glEnd` batches replayed without a submission path.
#[no_mangle]
pub extern "system" fn proton_state_list_unsupported() -> u32 {
    unsupported_draws() as u32
}

/// Drop every list, as when the current context changes.
#[no_mangle]
pub extern "system" fn proton_state_list_reset() {
    reset();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_list::ListOp;
    use crate::fixed_state;
    use crate::immediate::{DrawMode, MatrixMode, Vertex};
    use crate::matrix::Matrix;

    /// Serialises tests that share the thread-local pipeline, and leaves the
    /// process-wide flags in the state the rest of the suite expects.
    struct Pipeline;

    impl Pipeline {
        fn on() -> Self {
            crate::draw_path::set_enabled(true);
            crate::draw_path::reset();
            fixed_state::reset_current();
            reset();
            Self
        }
    }

    impl Drop for Pipeline {
        fn drop(&mut self) {
            reset();
            fixed_state::reset_current();
            crate::draw_path::reset();
            crate::draw_path::set_enabled(false);
        }
    }

    fn modelview() -> Matrix {
        fixed_state::with_current(|state| {
            state.matrix_mode(MatrixMode::ModelView);
            state.current_matrix()
        })
    }

    #[test]
    fn names_compile_and_replay_through_the_entry_points() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(1);
        assert_eq!(name, 1);
        assert_eq!(glIsList(name), 0);

        glNewList(name, GL_COMPILE);
        assert!(is_compiling());
        // Captured by the recorder, so it must not touch the live state yet.
        assert!(record(ListOp::Translate([5., 0., 0.])));
        assert!(record(ListOp::Color([1., 0., 0., 1.])));
        glEndList();
        assert!(!is_compiling());
        assert_eq!(glIsList(name), 1);
        assert_eq!(modelview().0[12], 0.0, "compiling a list must not execute it");

        glCallList(name);
        assert_eq!(modelview().0[12], 5.0, "replay applied the translation");
        assert_eq!(fixed_state::with_current(|state| state.attributes().color), [1., 0., 0., 1.]);
        assert_eq!(stats().calls, 1);
        assert_eq!(stats().ops, 2);
        assert_eq!(proton_state_lists(), 1);
        assert_eq!(proton_state_list_calls(), 1);
        assert_eq!(proton_state_list_ops(), 2);
    }

    #[test]
    fn compile_and_execute_stores_the_list_and_applies_it_immediately() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(1);
        glNewList(name, GL_COMPILE_AND_EXECUTE);
        // `record` reports false so the caller still executes: that is the
        // contract `GL_COMPILE_AND_EXECUTE` needs from the state hooks.
        assert!(!record(ListOp::Translate([2., 0., 0.])));
        fixed_state::with_current(|state| state.translate(2., 0., 0.));
        glEndList();

        assert_eq!(modelview().0[12], 2.0, "the call took effect while recording");
        assert_eq!(proton_state_list_partial(), 0, "a fully captured list is not partial");
        glCallList(name);
        assert_eq!(modelview().0[12], 4.0, "and ran again on replay");
    }

    #[test]
    fn bad_modes_and_double_compilation_are_refused() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(1);
        glNewList(name, 0x9999);
        assert!(!is_compiling(), "an unknown compile mode is rejected");

        glNewList(name, GL_COMPILE);
        assert!(is_compiling());
        glNewList(name, GL_COMPILE);
        assert_eq!(glIsList(name), 0, "a second glNewList is refused");
        glEndList();
        assert_eq!(glIsList(name), 1, "the first compilation completed");

        glNewList(0, GL_COMPILE);
        assert!(!is_compiling(), "name 0 is not a list");
        assert_eq!(glGenLists(-1), 0);
    }

    #[test]
    fn lists_are_inert_when_the_pipeline_is_off() {
        let _pipeline = Pipeline::on();
        crate::draw_path::set_enabled(false);
        assert_eq!(glGenLists(2), 0, "no names are handed out while disabled");
        glNewList(1, GL_COMPILE);
        assert!(!is_compiling());
        assert!(!record(ListOp::Translate([1., 0., 0.])), "nothing is captured");
        glEndList();
        glCallList(1);
        assert_eq!(modelview().0[12], 0.0);
        let counters = stats();
        assert_eq!(
            (counters.lists, counters.calls, counters.ops),
            (0, 0, 0),
            "a disabled pipeline captures and replays nothing"
        );

        crate::draw_path::set_enabled(true);
        let name = glGenLists(1);
        assert_eq!(name, 1, "names start over once the pipeline is back on");
        assert_eq!(glIsList(name), 0);
    }

    #[test]
    fn commands_the_recorder_cannot_store_mark_the_list_partial() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(2);
        glNewList(name, GL_COMPILE);
        note_uncaptured();
        record(ListOp::LoadIdentity);
        glEndList();
        assert_eq!(proton_state_list_partial(), 1);

        // A clean list compiled afterwards does not change the count.
        glNewList(name + 1, GL_COMPILE);
        record(ListOp::LoadIdentity);
        glEndList();
        assert_eq!(proton_state_list_partial(), 1);
        assert!(!is_compiling());
    }

    #[test]
    fn draws_during_compilation_mark_the_list_partial() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(1);
        glNewList(name, GL_COMPILE);
        // A draw that happened while a list was open means the list contains
        // commands we never saw.
        crate::draw_path::set_array_hook(Some(stub_hook));
        crate::draw_path::set_flush_hook(Some(stub_hook));
        crate::draw_path::reset();
        with_lists(|_| ());
        crate::draw_path::set_program(7);
        crate::draw_path::before_draw();
        glEndList();
        assert_eq!(proton_state_list_partial(), 1, "an uncaptured draw is visible in the counter");
        crate::draw_path::set_array_hook(None);
        crate::draw_path::set_flush_hook(None);
    }

    fn stub_hook(_program: u32) -> i32 {
        0
    }

    #[test]
    fn call_lists_decodes_every_element_type_and_honours_the_base() {
        let _pipeline = Pipeline::on();
        let first = glGenLists(8);
        for offset in 0..8 {
            glNewList(first + offset, GL_COMPILE);
            record(ListOp::Translate([offset as f64, 0., 0.]));
            glEndList();
        }

        glListBase(first);
        let bytes: [u8; 3] = [0, 1, 9];
        // SAFETY: the slice is readable for the three elements named.
        unsafe { glCallLists(3, GL_UNSIGNED_BYTE, bytes.as_ptr() as *const c_void) };
        assert_eq!(proton_state_list_calls(), 2, "the unknown name is skipped");

        fixed_state::reset_current();
        let shorts: [u16; 2] = [2, 3];
        // SAFETY: the slice is readable for the two elements named.
        unsafe { glCallLists(2, GL_UNSIGNED_SHORT, shorts.as_ptr() as *const c_void) };
        assert_eq!(modelview().0[12], 5.0, "lists 2 and 3 translated by 2 and 3");

        fixed_state::reset_current();
        let packed: [u8; 4] = [0, 4, 0, 5];
        // SAFETY: two 2-byte names.
        unsafe { glCallLists(2, GL_2_BYTES, packed.as_ptr() as *const c_void) };
        assert_eq!(modelview().0[12], 9.0, "packed names are base-256");

        // An unsupported element type is rejected without touching a list.
        let calls = proton_state_list_calls();
        // SAFETY: the type is rejected before the pointer is read.
        unsafe { glCallLists(1, 0x140A, packed.as_ptr() as *const c_void) };
        assert_eq!(proton_state_list_calls(), calls);
        // SAFETY: a null name array is reported, not dereferenced.
        unsafe { glCallLists(1, GL_UNSIGNED_BYTE, std::ptr::null()) };
        // SAFETY: a negative count is rejected before the pointer is read.
        unsafe { glCallLists(-1, GL_UNSIGNED_BYTE, std::ptr::null()) };
        assert_eq!(glIsList(first), 1);
    }

    #[test]
    fn deleting_lists_frees_the_names() {
        let _pipeline = Pipeline::on();
        let first = glGenLists(2);
        glNewList(first, GL_COMPILE);
        record(ListOp::LoadIdentity);
        glEndList();
        assert_eq!(proton_state_lists(), 1);

        glDeleteLists(first, 2);
        assert_eq!(glIsList(first), 0);
        assert_eq!(proton_state_lists(), 0);
        glCallList(first);
        assert_eq!(stats().calls, 0, "a deleted list replays nothing");
    }

    #[test]
    fn the_state_executor_applies_transforms_and_attributes() {
        let _pipeline = Pipeline::on();
        let mut executor = StateExecutor::state_only();
        let ops = [
            ListOp::MatrixMode(MatrixMode::Projection),
            ListOp::LoadIdentity,
            ListOp::Ortho([0., 64., 0., 48., -100., 100.]),
            ListOp::MatrixMode(MatrixMode::ModelView),
            ListOp::LoadIdentity,
            ListOp::Scale([2., 3., 1.]),
            ListOp::Rotate { degrees: 90., axis: [0., 0., 1.] },
            ListOp::Color([0.5, 0.25, 0., 1.]),
            ListOp::Normal([0., 0., 1.]),
            ListOp::PushMatrix,
            ListOp::Translate([1., 0., 0.]),
            ListOp::PopMatrix,
        ];
        for op in &ops {
            executor.apply(op).expect("state-only replay cannot fail");
        }
        let state = fixed_state::snapshot();
        assert_eq!(state.selected_mode(), MatrixMode::ModelView);
        // The projection ortho is preserved on its own stack.
        assert!(state.derive().projection.0[0] > 0.);
        assert_eq!(state.attributes().color, [0.5, 0.25, 0., 1.]);
        assert_eq!(state.attributes().normal, [0., 0., 1.]);
        // Scale then rotate was composed; the translate was popped again.
        assert!((state.current_matrix().0[0]).abs() < 1e-6);
        assert_eq!(executor.unsupported_draws, 0);
    }

    #[test]
    fn replayed_begin_end_batches_are_counted_not_silently_dropped() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(1);
        let batch = crate::immediate::Batch {
            mode: DrawMode::Triangles,
            vertices: vec![Vertex { position: [0.; 4], color: [1.; 4], tex_coord: [0.; 4] }],
        };
        // Stored directly: the crate has no `glBegin` hook in this feature set,
        // so this is the shape replay has to tolerate today.
        glNewList(name, GL_COMPILE);
        record(ListOp::Draw(batch));
        glEndList();

        glCallList(name);
        assert_eq!(proton_state_list_unsupported(), 1);
        assert_eq!(stats().calls, 1, "the rest of the list still ran");
    }

    #[test]
    fn reset_clears_lists_and_counters() {
        let _pipeline = Pipeline::on();
        let name = glGenLists(1);
        glNewList(name, GL_COMPILE);
        record(ListOp::LoadIdentity);
        glEndList();
        glCallList(name);
        assert_eq!(proton_state_list_calls(), 1);

        reset();
        assert_eq!(proton_state_lists(), 0);
        assert_eq!(proton_state_list_calls(), 0);
        assert_eq!(proton_state_list_partial(), 0);
        assert_eq!(proton_state_list_unsupported(), 0);
    }
}
