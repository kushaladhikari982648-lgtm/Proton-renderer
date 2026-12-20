//! Draw-path interception: remember the bound program and flush the
//! fixed-function state before each draw.
//!
//! `glUseProgram`, `glDrawArrays` and `glDrawElements` in `lib.rs` call into this
//! module, so a translated program receives the compatibility uniforms and
//! constant attributes derived from the desktop GL calls made since the last
//! flush.
//!
//! Flushing is off unless the crate is built with `experimental-fixed-state` or
//! the host sets `PROTON_STATE_FLUSH=1`. When it is off, the interceptors only
//! count draws and forward exactly as before, so installing this build never
//! changes rendering by itself.
//!
//! Only the non-instanced draw entry points are intercepted: the instanced
//! variants are generated forwarders and GL 1.x-era engines do not use them.

use std::cell::Cell;

/// A flush implementation. A plain function pointer keeps the default path free
/// of allocation while letting tests observe the calls.
pub type FlushFn = fn(u32) -> i32;

/// What the draw path has seen on this thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    pub draws: u32,
    pub flushes: u32,
    /// Draws where client arrays were bound to the program's attributes.
    pub array_binds: u32,
    pub program: u32,
}

thread_local! {
    static PROGRAM: Cell<u32> = Cell::new(0);
    static ENABLED: Cell<bool> = Cell::new(false);
    static INITIALISED: Cell<bool> = Cell::new(false);
    static HOOK: Cell<Option<FlushFn>> = Cell::new(None);
    static ARRAY_HOOK: Cell<Option<FlushFn>> = Cell::new(None);
    static DRAWS: Cell<u32> = Cell::new(0);
    static FLUSHES: Cell<u32> = Cell::new(0);
    static ARRAY_BINDS: Cell<u32> = Cell::new(0);
}

/// Record the program bound by `glUseProgram`.
pub fn set_program(program: u32) {
    PROGRAM.with(|cell| cell.set(program));
}

pub fn current_program() -> u32 {
    PROGRAM.with(Cell::get)
}

fn enabled() -> bool {
    INITIALISED.with(|initialised| {
        if !initialised.get() {
            initialised.set(true);
            let default = cfg!(feature = "experimental-fixed-state")
                || std::env::var_os("PROTON_STATE_FLUSH").as_deref()
                    == Some(std::ffi::OsStr::new("1"));
            ENABLED.with(|flag| flag.set(default));
        }
    });
    ENABLED.with(Cell::get)
}

/// Whether the fixed-function pipeline is active on this thread. Display-list
/// recording follows the same switch, so emulation turns on and off as one unit.
pub fn is_enabled() -> bool {
    enabled()
}

/// Force flushing on or off, overriding the build default and environment.
pub fn set_enabled(value: bool) {
    INITIALISED.with(|initialised| initialised.set(true));
    ENABLED.with(|flag| flag.set(value));
}

/// Replace the flush implementation (tests, or a host with its own bridge).
pub fn set_flush_hook(hook: Option<FlushFn>) {
    HOOK.with(|slot| slot.set(hook));
}

/// Replace the client-array binding implementation.
pub fn set_array_hook(hook: Option<FlushFn>) {
    ARRAY_HOOK.with(|slot| slot.set(hook));
}

pub fn stats() -> DrawStats {
    DrawStats {
        draws: DRAWS.with(Cell::get),
        flushes: FLUSHES.with(Cell::get),
        array_binds: ARRAY_BINDS.with(Cell::get),
        program: current_program(),
    }
}

/// Clear counters and the bound program, for example when the context changes.
pub fn reset() {
    set_program(0);
    DRAWS.with(|cell| cell.set(0));
    FLUSHES.with(|cell| cell.set(0));
    ARRAY_BINDS.with(|cell| cell.set(0));
}

/// Called by every intercepted draw, before the real GLES call.
pub fn before_draw() {
    DRAWS.with(|cell| cell.set(cell.get() + 1));
    if !enabled() {
        return;
    }
    let program = current_program();
    // Program 0 is the fixed-function pipeline: it has no shader uniforms.
    if program == 0 {
        return;
    }
    let hook = HOOK.with(Cell::get).unwrap_or(default_flush as FlushFn);
    let _ = hook(program);
    FLUSHES.with(|cell| cell.set(cell.get() + 1));

    // Per-vertex data: map the host's client arrays onto the program's
    // attributes, so `proton_Vertex` finally carries the geometry.
    let arrays = ARRAY_HOOK.with(Cell::get).unwrap_or(default_bind_arrays as FlushFn);
    let _ = arrays(program);
    ARRAY_BINDS.with(|cell| cell.set(cell.get() + 1));
}

fn default_bind_arrays(program: u32) -> i32 {
    // SAFETY: the interceptors are only reached with a GLES context current.
    unsafe { crate::client_arrays::bind_current(program) }
}

fn default_flush(program: u32) -> i32 {
    // SAFETY: the interceptors are only reached with a GLES context current,
    // which is the documented contract of every entry point in this crate.
    unsafe { crate::state_glue::flush_current(program) }
}

/// Number of intercepted draws on this thread.
#[no_mangle]
pub extern "system" fn proton_state_draws() -> u32 {
    stats().draws
}

/// Number of state flushes performed on this thread.
#[no_mangle]
pub extern "system" fn proton_state_flushes() -> u32 {
    stats().flushes
}

/// Number of draws where client arrays were bound on this thread.
#[no_mangle]
pub extern "system" fn proton_state_array_binds() -> u32 {
    stats().array_binds
}

#[cfg(test)]
mod tests {
    //! Every test that enables flushing stubs *both* hooks. The real hooks call
    //! GLES through the crate's forwarders, which would initialise the
    //! process-wide backend and change `lib.rs`'s resolver test.
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEEN_A: AtomicU32 = AtomicU32::new(u32::MAX);
    static CALLS_A: AtomicU32 = AtomicU32::new(0);
    static CALLS_B: AtomicU32 = AtomicU32::new(0);
    static CALLS_C: AtomicU32 = AtomicU32::new(0);

    fn hook_a(program: u32) -> i32 {
        CALLS_A.fetch_add(1, Ordering::SeqCst);
        SEEN_A.store(program, Ordering::SeqCst);
        0
    }

    fn hook_b(_: u32) -> i32 {
        CALLS_B.fetch_add(1, Ordering::SeqCst);
        0
    }

    fn hook_c(_: u32) -> i32 {
        CALLS_C.fetch_add(1, Ordering::SeqCst);
        0
    }

    #[test]
    fn program_tracking_follows_use_program() {
        reset();
        assert_eq!(current_program(), 0);
        set_program(7);
        assert_eq!(current_program(), 7);
        set_program(0);
        assert_eq!(current_program(), 0);
    }

    #[test]
    fn draws_are_counted_when_flushing_is_off() {
        reset();
        set_enabled(false);
        CALLS_B.store(0, Ordering::SeqCst);
        set_flush_hook(Some(hook_b));
        set_program(3);
        before_draw();
        before_draw();
        assert_eq!(stats().draws, 2);
        assert_eq!(stats().flushes, 0);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), 0, "disabled flushing must not flush");
        set_flush_hook(None);
    }

    #[test]
    fn flushing_calls_the_hook_with_the_bound_program() {
        reset();
        set_enabled(true);
        CALLS_A.store(0, Ordering::SeqCst);
        // Both hooks must be stubbed: the real ones dispatch into GL and would
        // initialise the process-wide backend that another test asserts on.
        set_flush_hook(Some(hook_a));
        set_array_hook(Some(hook_arrays));
        set_program(9);
        before_draw();
        assert_eq!(CALLS_A.load(Ordering::SeqCst), 1);
        assert_eq!(SEEN_A.load(Ordering::SeqCst), 9);
        assert_eq!(stats().flushes, 1);
        assert_eq!(stats().draws, 1);
        set_flush_hook(None);
        set_array_hook(None);
    }

    #[test]
    fn the_fixed_function_pipeline_has_nothing_to_flush() {
        reset();
        set_enabled(true);
        CALLS_C.store(0, Ordering::SeqCst);
        set_flush_hook(Some(hook_c));
        before_draw();
        assert_eq!(stats().draws, 1);
        assert_eq!(stats().flushes, 0);
        assert_eq!(CALLS_C.load(Ordering::SeqCst), 0);
        set_flush_hook(None);
    }

    static ARRAYS_CALLS: AtomicU32 = AtomicU32::new(0);
    static ARRAYS_SEEN: AtomicU32 = AtomicU32::new(u32::MAX);

    fn hook_arrays(program: u32) -> i32 {
        ARRAYS_CALLS.fetch_add(1, Ordering::SeqCst);
        ARRAYS_SEEN.store(program, Ordering::SeqCst);
        2
    }

    #[test]
    fn client_arrays_are_bound_on_every_flushed_draw() {
        reset();
        set_enabled(true);
        ARRAYS_CALLS.store(0, Ordering::SeqCst);
        set_flush_hook(Some(hook_b));
        set_array_hook(Some(hook_arrays));
        set_program(11);
        before_draw();
        assert_eq!(ARRAYS_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(ARRAYS_SEEN.load(Ordering::SeqCst), 11);
        assert_eq!(stats().array_binds, 1);
        set_flush_hook(None);
        set_array_hook(None);
    }

    #[test]
    fn arrays_are_not_bound_when_flushing_is_off() {
        reset();
        set_enabled(false);
        ARRAYS_CALLS.store(0, Ordering::SeqCst);
        set_array_hook(Some(hook_arrays));
        set_program(11);
        before_draw();
        assert_eq!(ARRAYS_CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(stats().array_binds, 0);
        set_array_hook(None);
    }

    #[test]
    fn reset_clears_counters_and_program() {
        reset();
        set_enabled(false);
        set_program(5);
        before_draw();
        reset();
        assert_eq!(stats(), DrawStats::default());
    }

    #[test]
    fn exports_report_the_counters() {
        reset();
        set_enabled(false);
        set_program(1);
        before_draw();
        assert_eq!(proton_state_draws(), 1);
        assert_eq!(proton_state_flushes(), 0);
        reset();
    }
}
