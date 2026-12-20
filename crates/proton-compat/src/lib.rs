//! Experimental GL ABI boundary for a future Zalith renderer plugin.
//!
//! This is **not** a desktop OpenGL implementation. GLES core calls are forwarded
//! when provided by GLES. With `experimental-fixed-state` it also emulates a
//! subset of desktop GL 1.1 (state, client arrays, display lists, lighting/fog/
//! alpha test, immediate mode) and exports the full GL 1.1 *name* set LWJGL asks
//! for, counting the calls GLES cannot express. It has no EGL implementation and
//! has never been run on a GPU or a device; Minecraft is unsupported. Do not
//! install or advertise this library as a game renderer.
#![allow(non_snake_case)]

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

pub mod glsl;
pub mod fixed_state;
pub mod state_glue;
pub mod draw_path;
pub mod client_arrays;
pub mod display_list;
pub mod batch_upload;
pub mod lighting;
pub mod fog;
pub mod alpha_test;
pub mod fixed_shader;
pub mod matrix;
pub mod immediate;
pub mod contexts;
#[cfg(feature = "experimental-legacy-ffi")]
pub mod legacy_ffi;
#[cfg(feature = "experimental-fixed-state")]
pub mod state_entry;
#[cfg(feature = "experimental-fixed-state")]
pub mod list_entry;
#[cfg(feature = "experimental-fixed-state")]
pub mod pipeline_entry;
#[cfg(feature = "experimental-fixed-state")]
pub mod state_report;
// The immediate-mode entry points are host-free; `legacy_ffi` defines the same
// symbols against a host-bound context, so only one of the two may exist.
#[cfg(all(feature = "experimental-fixed-state", not(feature = "experimental-legacy-ffi")))]
pub mod immediate_entry;
// The remaining desktop GL 1.1 names LWJGL's `ContextCapabilities` insists on
// before it will accept a context; see the module docs for why one missing
// address is fatal.
#[cfg(feature = "experimental-fixed-state")]
pub mod gl11_entry;

#[cfg(all(feature = "experimental-legacy-ffi", feature = "experimental-fixed-state"))]
compile_error!(
    "experimental-legacy-ffi and experimental-fixed-state both define the desktop \
     fixed-function entry points (glMatrixMode, glColor*, ...); enable only one"
);

const GL_NO_ERROR: u32 = 0;
const GL_INVALID_OPERATION: u32 = 0x0502;

/// Host-supplied function resolver. Returned pointers must use the GLES ABI.
pub type Resolver = unsafe extern "C" fn(*const c_char) -> *const c_void;
enum Backend { Custom(Resolver), System(usize) }
static BACKEND: OnceLock<Backend> = OnceLock::new();
thread_local! { static SHIM_ERROR: Cell<u32> = const { Cell::new(GL_NO_ERROR) }; }

#[cfg(any(target_os = "android", target_os = "linux"))]
#[link(name = "dl")]
extern "C" {
    fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

fn system_backend() -> Backend {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    {
        // SAFETY: static names are NUL-terminated; successful handles are
        // deliberately kept alive for the process because functions are cached.
        unsafe {
            let mut handle = dlopen(b"libGLESv2.so\0".as_ptr().cast(), 2);
            #[cfg(target_os = "linux")]
            if handle.is_null() { handle = dlopen(b"libGLESv2.so.2\0".as_ptr().cast(), 2); }
            Backend::System(handle as usize)
        }
    }
    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    { Backend::System(0) }
}

fn record_error() { record_error_code(GL_INVALID_OPERATION); }
fn record_error_code(code: u32) {
    SHIM_ERROR.with(|error| { if error.get() == GL_NO_ERROR { error.set(code); } });
}
/// Resolve a NUL-terminated symbol from the selected backend, returning 0 when
/// unavailable. The backend is selected on the first lookup and never unloaded.
fn lookup(name: &'static [u8]) -> usize {
    match BACKEND.get_or_init(system_backend) {
        // SAFETY: the host guarantees the custom resolver contract, and names
        // passed by the wrappers are static NUL-terminated strings.
        Backend::Custom(resolve) => unsafe { resolve(name.as_ptr().cast()) as usize },
        Backend::System(handle) => {
            #[cfg(any(target_os = "android", target_os = "linux"))]
            {
                if *handle == 0 { return 0; }
                // SAFETY: handle is a live dlopen handle, and `name` is static
                // NUL-terminated data. The library remains open for the process.
                unsafe { dlsym(*handle as *mut c_void, name.as_ptr().cast()) as usize }
            }
            #[cfg(not(any(target_os = "android", target_os = "linux")))]
            { let _ = (handle, name); 0 }
        }
    }
}

// Custom resolvers can depend on the current context/thread. Never cache their
// result globally. For a system library, cache only successful lookups: a
// missing symbol must not permanently poison a wrapper's dispatch slot.
fn dispatch(name: &'static [u8], entry: &OnceLock<usize>) -> usize {
    match BACKEND.get_or_init(system_backend) {
        Backend::Custom(_) => lookup(name),
        Backend::System(_) => {
            if let Some(&address) = entry.get() { return address; }
            let address = lookup(name);
            if address != 0 { let _ = entry.set(address); }
            address
        }
    }
}

/// Set a host resolver before **any** forwarded call. Returns 1 on success, 0
/// for a null pointer or if a backend is already selected. Zalith itself does
/// not currently call this function; without a host it uses system GLESv2.
///
/// # Safety
/// The resolver must be callable concurrently for the life of the process and
/// return null or a valid GLES function pointer matching the requested symbol and
/// ABI for the calling thread and current context. It must not unwind or
/// recursively enter these wrappers. It must resolve functions for the same
/// GLES provider as the active EGL context.
#[no_mangle]
pub unsafe extern "C" fn proton_renderer_set_resolver(resolver: Option<Resolver>) -> i32 {
    let installed = matches!(resolver, Some(r) if BACKEND.set(Backend::Custom(r)).is_ok());
    #[cfg(feature = "experimental-fixed-state")]
    {
        if installed {
            // One line when the renderer takes over: a device log should say
            // which layer is active and what it starts from, without the host
            // having to call anything.
            eprintln!("proton: resolver installed {}", crate::state_report::report());
        }
    }
    i32::from(installed)
}

/// ABI version of this experimental bridge. This does not mean Minecraft or
/// desktop OpenGL compatibility is implemented.
#[no_mangle]
pub extern "C" fn proton_renderer_abi_version() -> u32 { 1 }

// System library pointers are cached only on success. Custom resolver pointers
// are resolved on each call because they can depend on the current context. A
// missing function records a thread-local GL_INVALID_OPERATION and returns a
// safe default. It cannot emulate desktop functions absent from the library.
macro_rules! forward {
    ($name:ident ( $($arg:ident : $ty:ty),* $(,)? )) => {
        /// # Safety
        /// A compatible GLES context must be current on this thread. Pointer
        /// arguments must satisfy the corresponding GLES API's validity rules.
        #[no_mangle]
        pub unsafe extern "system" fn $name($($arg: $ty),*) {
            type Entry = unsafe extern "system" fn($($ty),*);
            static ENTRY: OnceLock<usize> = OnceLock::new();
            let address = dispatch(concat!(stringify!($name), "\0").as_bytes(), &ENTRY);
            if address == 0 { record_error(); return; }
            // SAFETY: the symbol and backend resolver must match this GLES ABI.
            let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
            // SAFETY: the caller guarantees a current context and valid arguments.
            unsafe { function($($arg),*) }
        }
    };
    ($(#[$meta:meta])* $name:ident ( $($arg:ident : $ty:ty),* $(,)? ) -> $ret:ty, $fallback:expr) => {
        $(#[$meta])*
        /// # Safety
        /// A compatible GLES context must be current on this thread. Pointer
        /// arguments must satisfy the corresponding GLES API's validity rules.
        #[no_mangle]
        pub unsafe extern "system" fn $name($($arg: $ty),*) -> $ret {
            type Entry = unsafe extern "system" fn($($ty),*) -> $ret;
            static ENTRY: OnceLock<usize> = OnceLock::new();
            let address = dispatch(concat!(stringify!($name), "\0").as_bytes(), &ENTRY);
            if address == 0 { record_error(); return $fallback; }
            // SAFETY: GLES defines this symbol's signature as Entry; the custom
            // resolver contract requires the same ABI. The backend stays loaded.
            let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
            // SAFETY: caller guarantees context and GLES pointer-argument rules.
            unsafe { function($($arg),*) }
        }
    };
}

/// Return shim errors first, then the underlying GLES error. No active GL
/// version or extensions are fabricated.
///
/// # Safety
/// A compatible GLES context must be current on this thread for driver errors.
#[no_mangle]
pub unsafe extern "system" fn glGetError() -> u32 {
    let pending = SHIM_ERROR.with(|e| e.replace(GL_NO_ERROR));
    if pending != GL_NO_ERROR { return pending; }
    type Entry = unsafe extern "system" fn() -> u32;
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glGetError\0", &ENTRY);
    if address == 0 { return GL_INVALID_OPERATION; }
    // SAFETY: lookup provides the GLES glGetError entry and retains its library.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    // SAFETY: caller guarantees a current context.
    unsafe { function() }
}

forward!(glGetString(name: u32) -> *const u8, std::ptr::null());
forward!(glGetIntegerv(name: u32, value: *mut i32));
forward!(glViewport(x: i32, y: i32, width: i32, height: i32));
forward!(glClearColor(r: f32, g: f32, b: f32, a: f32));

/// Desktop OpenGL `glClearDepth` mapped to GLES `glClearDepthf`.
/// Values are clamped to the standard depth interval before conversion.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glClearDepth(depth: f64) {
    // SAFETY: forwarded function has the same context precondition.
    unsafe { glClearDepthf(depth.clamp(0.0, 1.0) as f32) };
}

/// Desktop OpenGL `glDepthRange` mapped to GLES `glDepthRangef`.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glDepthRange(near: f64, far: f64) {
    // SAFETY: forwarded function has the same context precondition.
    unsafe { glDepthRangef(near.clamp(0.0, 1.0) as f32, far.clamp(0.0, 1.0) as f32) };
}
/// Forward a void GLES call after offering it to the display-list recorder.
///
/// With the `experimental-fixed-state` feature off this is `forward!`. With it
/// on, a call made while a list is being compiled is stored instead of executed,
/// which is what `GL_COMPILE` requires.
macro_rules! recording_forward {
    ($name:ident ( $($arg:ident : $ty:ty),* ), $record:expr) => {
        /// # Safety
        /// A compatible GLES context must be current on this thread.
        #[no_mangle]
        pub unsafe extern "system" fn $name($($arg: $ty),*) {
            #[cfg(feature = "experimental-fixed-state")]
            {
                // Captured by the open display list, so it must not run now.
                if crate::list_entry::record($record) {
                    return;
                }
            }
            type Entry = unsafe extern "system" fn($($ty),*);
            static ENTRY: OnceLock<usize> = OnceLock::new();
            let address = dispatch(concat!(stringify!($name), "\0").as_bytes(), &ENTRY);
            if address == 0 { record_error(); return; }
            // SAFETY: the symbol and backend resolver must match this GLES ABI.
            let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
            // SAFETY: the caller guarantees a current context and valid arguments.
            unsafe { function($($arg),*) }
        }
    };
}

forward!(glClear(mask: u32));
/// Forward `glEnable`/`glDisable` to the driver, caching the address per call.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
unsafe fn enable_disable(enable: bool, cap: u32) {
    type Entry = unsafe extern "system" fn(u32);
    static ENABLE: OnceLock<usize> = OnceLock::new();
    static DISABLE: OnceLock<usize> = OnceLock::new();
    let (name, slot): (&'static [u8], &OnceLock<usize>) =
        if enable { (b"glEnable\0", &ENABLE) } else { (b"glDisable\0", &DISABLE) };
    let address = dispatch(name, slot);
    if address == 0 { record_error(); return; }
    // SAFETY: the symbol and backend resolver must match this GLES ABI.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    // SAFETY: the caller guarantees a current context.
    unsafe { function(cap) }
}

/// Enable a capability.
///
/// The fixed-function capabilities (`GL_LIGHTING`, `GL_LIGHT0`…`GL_LIGHT7`,
/// `GL_FOG`, `GL_ALPHA_TEST`, `GL_COLOR_MATERIAL`) are consumed by
/// [`pipeline_entry::set_capability`] instead of being forwarded: GLES rejects
/// them with `GL_INVALID_ENUM`, and the pipeline state needs them anyway.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glEnable(cap: u32) {
    #[cfg(feature = "experimental-fixed-state")]
    {
        if crate::pipeline_entry::set_capability(cap, true) {
            return;
        }
        // While a display list compiles, the call is stored instead of executed.
        if crate::list_entry::record(crate::display_list::ListOp::Enable(cap)) {
            return;
        }
    }
    // SAFETY: the caller guarantees a current context.
    unsafe { enable_disable(true, cap) }
}

/// Disable a capability; see `glEnable` for the fixed-function capabilities.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glDisable(cap: u32) {
    #[cfg(feature = "experimental-fixed-state")]
    {
        if crate::pipeline_entry::set_capability(cap, false) {
            return;
        }
        if crate::list_entry::record(crate::display_list::ListOp::Disable(cap)) {
            return;
        }
    }
    // SAFETY: the caller guarantees a current context.
    unsafe { enable_disable(false, cap) }
}
/// Draw arrays, flushing fixed-function state first when the draw path is on.
///
/// # Safety
/// A compatible GLES context must be current on this thread; pointer arguments
/// must satisfy the corresponding GLES API's validity rules.
#[no_mangle]
pub unsafe extern "system" fn glDrawArrays(mode: u32, first: i32, count: i32) {
    draw_path::before_draw();
    // SAFETY: the caller guarantees a current context and valid arguments.
    unsafe { forward_draw_arrays(mode, first, count) };
}

/// Send `glDrawArrays` to the driver without running the application interceptor.
///
/// The batch uploader needs this: it sets vertex-attribute state that
/// [`draw_path::before_draw`] would overwrite, and re-entering the interceptor
/// would flush state and rebind the host's client arrays underneath it.
///
/// Returns whether a backend symbol was available.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
pub(crate) unsafe fn forward_draw_arrays(mode: u32, first: i32, count: i32) -> bool {
    type Entry = unsafe extern "system" fn(u32, i32, i32);
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glDrawArrays\0", &ENTRY);
    if address == 0 { record_error(); return false; }
    // SAFETY: the symbol and backend resolver must match this GLES ABI.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    // SAFETY: the caller guarantees a current context and valid arguments.
    unsafe { function(mode, first, count) };
    true
}

/// Draw indexed arrays, flushing fixed-function state first when enabled.
///
/// # Safety
/// A compatible GLES context must be current on this thread; pointer arguments
/// must satisfy the corresponding GLES API's validity rules.
#[no_mangle]
pub unsafe extern "system" fn glDrawElements(mode: u32, count: i32, kind: u32, indices: *const c_void) {
    type Entry = unsafe extern "system" fn(u32, i32, u32, *const c_void);
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glDrawElements\0", &ENTRY);
    if address == 0 { record_error(); return; }
    // SAFETY: the symbol and backend resolver must match this GLES ABI.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    draw_path::before_draw();
    // SAFETY: the caller guarantees a current context and valid arguments.
    unsafe { function(mode, count, kind, indices) }
}
forward!(glGenBuffers(n: i32, buffers: *mut u32));
forward!(glDeleteBuffers(n: i32, buffers: *const u32));
forward!(glBindBuffer(target: u32, buffer: u32));
forward!(glBufferData(target: u32, size: isize, data: *const c_void, usage: u32));
forward!(glBufferSubData(target: u32, offset: isize, size: isize, data: *const c_void));
/// Shader id -> pipeline stage, recorded at creation because `glShaderSource`
/// receives only the id. Entries are dropped by `glDeleteShader`.
fn shader_stages() -> &'static Mutex<HashMap<u32, glsl::Stage>> {
    static STAGES: OnceLock<Mutex<HashMap<u32, glsl::Stage>>> = OnceLock::new();
    STAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember_shader_stage(shader: u32, kind: u32) {
    if shader == 0 { return; }
    if let Some(stage) = glsl::Stage::from_gl(kind) {
        if let Ok(mut map) = shader_stages().lock() { map.insert(shader, stage); }
    }
}

fn shader_stage(shader: u32) -> Option<glsl::Stage> {
    shader_stages().lock().ok().and_then(|map| map.get(&shader).copied())
}

/// Create a shader, recording its stage for source translation.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glCreateShader(kind: u32) -> u32 {
    type Entry = unsafe extern "system" fn(u32) -> u32;
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glCreateShader\0", &ENTRY);
    if address == 0 { record_error(); return 0; }
    // SAFETY: the symbol and backend resolver must match this GLES ABI.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    // SAFETY: the caller guarantees a current context.
    let shader = unsafe { function(kind) };
    remember_shader_stage(shader, kind);
    shader
}
/// Submit shader source, translating desktop GLSL to GLSL ES 3.00 when
/// `PROTON_EXPERIMENTAL_GLSL=1` (or the legacy `PROTON_EXPERIMENTAL_GLSL150=1`).
///
/// The translator covers `#version 100`-`150`, legacy qualifiers, the
/// `texture2D` family, `gl_FragColor` and the fixed-function built-ins; see
/// [`glsl`]. Sources outside that subset, unknown stages and untranslatable
/// input are passed to the driver unchanged. This is source translation only:
/// the compatibility uniforms and attributes it declares are not yet fed from
/// fixed-function state, and it is not a general desktop GLSL implementation.
///
/// # Safety
/// A compatible GLES context must be current. Arrays and source strings must
/// satisfy the GLES glShaderSource pointer, count, and length requirements.
#[no_mangle]
pub unsafe extern "system" fn glShaderSource(shader: u32, count: i32, strings: *const *const c_char, lengths: *const i32) {
    type Entry = unsafe extern "system" fn(u32, i32, *const *const c_char, *const i32);
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glShaderSource\0", &ENTRY);
    if address == 0 { record_error(); return; }
    // SAFETY: the backend contract supplies the actual GLES function signature
    // and the selected shared library remains loaded throughout the process.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    if translation_enabled() {
        if let Some(stage) = shader_stage(shader) {
            // SAFETY: the caller supplies valid source arrays as required above.
            if let Some(source) = unsafe { collect_shader_source(count, strings, lengths) } {
                if let Ok(translated) = glsl::translate(&source, stage) {
                    let bytes = translated.source.into_bytes();
                    let size = bytes.len() as i32;
                    let pointer = bytes.as_ptr().cast::<c_char>();
                    // SAFETY: the source, length and pointer remain valid during
                    // the call; GLES copies the source before returning.
                    unsafe { function(shader, 1, &pointer, &size) };
                    return;
                }
            }
        }
    }
    // SAFETY: caller guarantees the original glShaderSource arguments are valid.
    unsafe { function(shader, count, strings, lengths) };
}

/// Desktop GLSL translation is opt-in until the fixed-function state pipeline
/// exists; both the current and the previous variable name enable it.
fn translation_enabled() -> bool {
    fn on(name: &str) -> bool {
        std::env::var_os(name).as_deref() == Some(std::ffi::OsStr::new("1"))
    }
    on("PROTON_EXPERIMENTAL_GLSL") || on("PROTON_EXPERIMENTAL_GLSL150")
}

/// Collect bounded sources without assuming NUL termination for explicit lengths.
/// Invalid/unusual inputs pass through to the backend rather than being rewritten.
unsafe fn collect_shader_source(count: i32, strings: *const *const c_char, lengths: *const i32) -> Option<Vec<u8>> {
    const LIMIT: usize = 1024 * 1024;
    if !(1..=1024).contains(&count) || strings.is_null() { return None; }
    let mut out = Vec::new();
    for i in 0..count as usize {
        // SAFETY: caller guarantees arrays contain count entries.
        let pointer = unsafe { *strings.add(i) };
        if pointer.is_null() { return None; }
        // SAFETY: the optional lengths array has count entries if non-null.
        let length = if lengths.is_null() { -1 } else { unsafe { *lengths.add(i) } };
        let bytes = if length < 0 {
            // SAFETY: a negative or absent length requires a NUL-terminated string.
            unsafe { std::ffi::CStr::from_ptr(pointer) }.to_bytes()
        } else {
            let n = length as usize;
            if n > LIMIT { return None; }
            // SAFETY: the caller guarantees at least length readable bytes.
            unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), n) }
        };
        if out.len().checked_add(bytes.len())? > LIMIT { return None; }
        out.try_reserve(bytes.len()).ok()?;
        out.extend_from_slice(bytes);
    }
    Some(out)
}
forward!(glCompileShader(shader: u32));
forward!(glGetShaderiv(shader: u32, pname: u32, params: *mut i32));
forward!(glGetShaderInfoLog(shader: u32, size: i32, length: *mut i32, log: *mut c_char));
/// Delete a shader and forget its recorded stage.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glDeleteShader(shader: u32) {
    if let Ok(mut map) = shader_stages().lock() { map.remove(&shader); }
    type Entry = unsafe extern "system" fn(u32);
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glDeleteShader\0", &ENTRY);
    if address == 0 { record_error(); return; }
    // SAFETY: the symbol and backend resolver must match this GLES ABI.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    // SAFETY: the caller guarantees a current context and a valid shader id.
    unsafe { function(shader) }
}
forward!(glCreateProgram() -> u32, 0);
forward!(glAttachShader(program: u32, shader: u32));
forward!(glDetachShader(program: u32, shader: u32));
forward!(glBindAttribLocation(program: u32, index: u32, name: *const c_char));
forward!(glLinkProgram(program: u32));
forward!(glGetProgramiv(program: u32, pname: u32, params: *mut i32));
forward!(glGetProgramInfoLog(program: u32, size: i32, length: *mut i32, log: *mut c_char));
/// Bind a program and remember it, so draws can flush state to it.
///
/// # Safety
/// A compatible GLES context must be current on this thread.
#[no_mangle]
pub unsafe extern "system" fn glUseProgram(program: u32) {
    type Entry = unsafe extern "system" fn(u32);
    static ENTRY: OnceLock<usize> = OnceLock::new();
    let address = dispatch(b"glUseProgram\0", &ENTRY);
    // Track even when the forwarder is missing: the state machine should not
    // disagree with what the host believes it bound.
    draw_path::set_program(program);
    if address == 0 { record_error(); return; }
    // SAFETY: the symbol and backend resolver must match this GLES ABI.
    let function: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    // SAFETY: the caller guarantees a current context.
    unsafe { function(program) }
}
forward!(glDeleteProgram(program: u32));
forward!(glGetUniformLocation(program: u32, name: *const c_char) -> i32, -1);
forward!(glUniform1i(location: i32, value: i32));
forward!(glUniformMatrix4fv(location: i32, count: i32, transpose: u8, value: *const f32));
forward!(glEnableVertexAttribArray(index: u32));
forward!(glVertexAttribPointer(index: u32, size: i32, kind: u32, normalized: u8, stride: i32, pointer: *const c_void));
recording_forward!(glActiveTexture(texture: u32), crate::display_list::ListOp::ActiveTexture(texture));
forward!(glGenTextures(n: i32, textures: *mut u32));
forward!(glDeleteTextures(n: i32, textures: *const u32));
recording_forward!(glBindTexture(target: u32, texture: u32), crate::display_list::ListOp::BindTexture { target, texture });
forward!(glTexParameteri(target: u32, pname: u32, value: i32));
forward!(glTexImage2D(target: u32, level: i32, internal: i32, width: i32, height: i32, border: i32, format: u32, kind: u32, pixels: *const c_void));

include!("gles_generated.rs");
include!("proc_generated.rs");

/// Return a pointer to a shim-exported entry point, or null for unknown names.
/// This does not claim that the current GLES provider supports the function.
///
/// # Safety
/// `name` must be null or point to a valid NUL-terminated byte string. A caller
/// must use the exact function ABI and check the actual context capabilities.
#[no_mangle]
pub unsafe extern "system" fn glXGetProcAddress(name: *const u8) -> *const c_void {
    if name.is_null() { return std::ptr::null(); }
    // SAFETY: the caller supplies a valid NUL-terminated procedure name.
    let name = unsafe { std::ffi::CStr::from_ptr(name.cast()) };
    shim_proc(name.to_bytes())
}

/// ARB spelling of [`glXGetProcAddress`].
///
/// # Safety
/// The pointer and returned function have the same requirements as above.
#[no_mangle]
pub unsafe extern "system" fn glXGetProcAddressARB(name: *const u8) -> *const c_void {
    // SAFETY: identical contract to glXGetProcAddress.
    unsafe { glXGetProcAddress(name) }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::CStr, sync::atomic::{AtomicBool, AtomicU32, Ordering}};
    static DRAW_AVAILABLE: AtomicBool = AtomicBool::new(false);
    static CLEAR: AtomicU32 = AtomicU32::new(0);
    static CLEAR_DEPTH: AtomicU32 = AtomicU32::new(0);
    static RANGE_NEAR: AtomicU32 = AtomicU32::new(0);
    static RANGE_FAR: AtomicU32 = AtomicU32::new(0);
    unsafe extern "system" fn clear_depth(value: f32) { CLEAR_DEPTH.store(value.to_bits(), Ordering::SeqCst); }
    unsafe extern "system" fn depth_range(near: f32, far: f32) {
        RANGE_NEAR.store(near.to_bits(), Ordering::SeqCst);
        RANGE_FAR.store(far.to_bits(), Ordering::SeqCst);
    }
    unsafe extern "system" fn clear(mask: u32) { CLEAR.store(mask, Ordering::SeqCst); }
    unsafe extern "system" fn draw(_mode: u32, _first: i32, count: i32) { CLEAR.store(count as u32, Ordering::SeqCst); }
    unsafe extern "system" fn error() -> u32 { 0 }
    unsafe extern "system" fn version(_name: u32) -> *const u8 { b"OpenGL ES mock\0".as_ptr() }
    unsafe extern "system" fn get_string_i(name: u32, index: u32) -> *const u8 {
        if name == 0x1f03 && index == 7 { b"mock_extension\0".as_ptr() } else { std::ptr::null() }
    }
    unsafe extern "system" fn map_buffer(_target: u32, offset: isize, length: isize, access: u32) -> *mut c_void {
        assert_eq!((offset, length, access), (4, 8, 1));
        std::ptr::NonNull::<u8>::dangling().as_ptr().cast()
    }
    unsafe extern "system" fn callback(_source: u32, _kind: u32, id: u32, _severity: u32, _len: i32, _message: *const c_char, user: *const c_void) {
        assert_eq!(id, 42);
        assert_eq!(user as usize, 123);
        CLEAR.store(id, Ordering::SeqCst);
    }
    unsafe extern "system" fn debug_message_callback(cb: Option<unsafe extern "system" fn(u32, u32, u32, u32, i32, *const c_char, *const c_void)>, user: *const c_void) {
        if let Some(cb) = cb {
            // SAFETY: callback is provided by the test with its specified ABI.
            unsafe { cb(1, 2, 42, 3, 0, std::ptr::null(), user) };
        }
    }
    unsafe extern "C" fn resolver(name: *const c_char) -> *const c_void {
        // SAFETY: wrapper provides static NUL-terminated symbol names.
        match unsafe { CStr::from_ptr(name) }.to_bytes() {
            b"glClear" => clear as *const c_void,
            b"glDrawArrays" if DRAW_AVAILABLE.load(Ordering::SeqCst) => draw as *const c_void,
            b"glClearDepthf" => clear_depth as *const c_void,
            b"glDepthRangef" => depth_range as *const c_void,
            b"glGetError" => error as *const c_void,
            b"glGetString" => version as *const c_void,
            b"glGetStringi" => get_string_i as *const c_void,
            b"glMapBufferRange" => map_buffer as *const c_void,
            b"glDebugMessageCallback" => debug_message_callback as *const c_void,
            _ => std::ptr::null(),
        }
    }
    #[test]
    fn procedure_lookup_only_returns_shim_exports() {
        // SAFETY: all names below are valid NUL-terminated constants.
        unsafe {
            assert_eq!(glXGetProcAddress(b"glClear\0".as_ptr()), glClear as *const () as *const c_void);
            assert_eq!(glXGetProcAddressARB(b"glClearDepth\0".as_ptr()), glClearDepth as *const () as *const c_void);
            assert_eq!(glXGetProcAddress(b"glNotARealFunction\0".as_ptr()), std::ptr::null());
            assert_eq!(glXGetProcAddress(std::ptr::null()), std::ptr::null());
            #[cfg(feature = "experimental-legacy-ffi")]
            assert_eq!(glXGetProcAddress(b"glBegin\0".as_ptr()), legacy_ffi::glBegin as *const () as *const c_void);
            #[cfg(not(feature = "experimental-legacy-ffi"))]
            assert!(glXGetProcAddress(b"glBegin\0".as_ptr()).is_null());
        }
    }

    #[test]
    fn source_collection_supports_mixed_lengths_and_limits() {
        let a = b"#version ";
        let b = b"150\nvoid main() {}\0ignored";
        let strings = [a.as_ptr().cast(), b.as_ptr().cast()];
        let lengths = [a.len() as i32, -1];
        // SAFETY: both buffers and arrays remain live and follow GLES length rules.
        unsafe {
            assert_eq!(collect_shader_source(2, strings.as_ptr(), lengths.as_ptr()).unwrap(), b"#version 150\nvoid main() {}");
            assert!(collect_shader_source(0, strings.as_ptr(), lengths.as_ptr()).is_none());
            assert!(collect_shader_source(1025, strings.as_ptr(), lengths.as_ptr()).is_none());
            let too_large = [1024 * 1024 + 1, -1];
            assert!(collect_shader_source(2, strings.as_ptr(), too_large.as_ptr()).is_none());
        }
    }
    #[test]
    fn dispatches_known_symbols_and_reports_missing_per_thread() {
        // SAFETY: test resolver is static, returns correctly typed function
        // pointers and only emulates functions that do not access GPU state.
        unsafe {
            assert_eq!(proton_renderer_set_resolver(Some(resolver)), 1);
            assert_eq!(proton_renderer_set_resolver(Some(resolver)), 0);
            glClear(0x4000);
            assert_eq!(CLEAR.load(Ordering::SeqCst), 0x4000);
            glClearDepth(1.75);
            assert_eq!(f32::from_bits(CLEAR_DEPTH.load(Ordering::SeqCst)), 1.0);
            glClearDepth(0.25);
            assert_eq!(f32::from_bits(CLEAR_DEPTH.load(Ordering::SeqCst)), 0.25);
            glDepthRange(-0.5, 0.75);
            assert_eq!(f32::from_bits(RANGE_NEAR.load(Ordering::SeqCst)), 0.0);
            assert_eq!(f32::from_bits(RANGE_FAR.load(Ordering::SeqCst)), 0.75);
            assert_eq!(CStr::from_ptr(glGetString(0).cast()).to_bytes(), b"OpenGL ES mock");
            assert_eq!(CStr::from_ptr(glGetStringi(0x1f03, 7).cast()).to_bytes(), b"mock_extension");
            assert_eq!(glMapBufferRange(0, 4, 8, 1), std::ptr::NonNull::<u8>::dangling().as_ptr().cast());
            glDebugMessageCallback(Some(callback), 123usize as *const c_void);
            assert_eq!(CLEAR.load(Ordering::SeqCst), 42);
            assert_eq!(glIsBuffer(77), 0); // absent generated boolean function
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
            assert!(glFenceSync(0, 0).is_null()); // absent generated pointer function
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
            assert_eq!(glGetAttribLocation(0, std::ptr::null()), -1);
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
            assert_eq!(glClientWaitSync(std::ptr::null_mut(), 0, 0), 0x911d);
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
            glDrawArrays(0,0,3);
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
            assert_eq!(glGetError(), GL_NO_ERROR);
            glDrawArrays(0,0,3);
            let other = std::thread::spawn(|| glGetError()).join().unwrap();
            assert_eq!(other, GL_NO_ERROR);
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
            // A function unavailable before a context is ready can become
            // available later; a missing lookup must not be cached forever.
            DRAW_AVAILABLE.store(true, Ordering::SeqCst);
            glDrawArrays(0, 0, 17);
            assert_eq!(CLEAR.load(Ordering::SeqCst), 17);
            assert_eq!(glGetError(), GL_NO_ERROR);
            // A resolver may also stop providing it after a context switch.
            DRAW_AVAILABLE.store(false, Ordering::SeqCst);
            glDrawArrays(0, 0, 3);
            assert_eq!(glGetError(), GL_INVALID_OPERATION);
        }
    }
}
