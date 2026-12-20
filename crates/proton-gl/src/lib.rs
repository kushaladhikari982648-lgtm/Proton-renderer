//! Minimal GLES 2 triangle pipeline. The host owns context creation and presentation.
use std::ffi::{c_char, c_void};

pub mod capabilities;
pub mod chunk;
pub mod textured;
pub mod world;
pub mod legacy;
#[cfg(feature = "legacy-host")]
pub mod legacy_host;

const VERTEX: &[u8] = b"attribute vec2 position;\nvoid main() { gl_Position = vec4(position, 0.0, 1.0); }\n\0";
const FRAGMENT: &[u8] = b"precision mediump float;\nvoid main() { gl_FragColor = vec4(0.2, 0.8, 0.9, 1.0); }\n\0";
const VERTICES: [f32; 6] = [-0.8, -0.8, 0.8, -0.8, 0.0, 0.8];
const VERTEX_SHADER: u32 = 0x8B31;
const FRAGMENT_SHADER: u32 = 0x8B30;
const COMPILE_STATUS: u32 = 0x8B81;
const LINK_STATUS: u32 = 0x8B82;
const INFO_LOG_LENGTH: u32 = 0x8B84;
const ARRAY_BUFFER: u32 = 0x8892;
const STATIC_DRAW: u32 = 0x88E4;
const FLOAT: u32 = 0x1406;
const TRIANGLES: u32 = 0x0004;

/// GLES entry points supplied by the host's platform-specific context loader.
/// All pointers must be for the active context and use the GLES ABI and semantics.
#[derive(Clone)]
pub struct Gl {
    pub create_program: unsafe extern "system" fn() -> u32,
    pub delete_program: unsafe extern "system" fn(u32),
    pub create_shader: unsafe extern "system" fn(u32) -> u32,
    pub shader_source: unsafe extern "system" fn(u32, i32, *const *const c_char, *const i32),
    pub compile_shader: unsafe extern "system" fn(u32),
    pub get_shader_iv: unsafe extern "system" fn(u32, u32, *mut i32),
    pub get_shader_info_log: unsafe extern "system" fn(u32, i32, *mut i32, *mut c_char),
    pub delete_shader: unsafe extern "system" fn(u32),
    pub attach_shader: unsafe extern "system" fn(u32, u32),
    pub bind_attrib_location: unsafe extern "system" fn(u32, u32, *const c_char),
    pub link_program: unsafe extern "system" fn(u32),
    pub get_program_iv: unsafe extern "system" fn(u32, u32, *mut i32),
    pub get_program_info_log: unsafe extern "system" fn(u32, i32, *mut i32, *mut c_char),
    pub detach_shader: unsafe extern "system" fn(u32, u32),
    pub gen_buffers: unsafe extern "system" fn(i32, *mut u32),
    pub delete_buffers: unsafe extern "system" fn(i32, *const u32),
    pub bind_buffer: unsafe extern "system" fn(u32, u32),
    pub buffer_data: unsafe extern "system" fn(u32, isize, *const c_void, u32),
    pub use_program: unsafe extern "system" fn(u32),
    pub enable_vertex_attrib_array: unsafe extern "system" fn(u32),
    pub disable_vertex_attrib_array: unsafe extern "system" fn(u32),
    pub get_vertex_attrib_iv: unsafe extern "system" fn(u32, u32, *mut i32),
    pub get_vertex_attrib_pointer_v: unsafe extern "system" fn(u32, u32, *mut *mut c_void),
    pub vertex_attrib_pointer: unsafe extern "system" fn(u32, i32, u32, u8, i32, *const c_void),
    pub get_uniform_location: unsafe extern "system" fn(u32, *const c_char) -> i32,
    pub uniform_matrix_4fv: unsafe extern "system" fn(i32, i32, u8, *const f32),
    pub active_texture: unsafe extern "system" fn(u32),
    pub bind_texture: unsafe extern "system" fn(u32, u32),
    pub gen_textures: unsafe extern "system" fn(i32, *mut u32),
    pub delete_textures: unsafe extern "system" fn(i32, *const u32),
    pub tex_parameter_i: unsafe extern "system" fn(u32, u32, i32),
    pub tex_image_2d: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    pub uniform_1i: unsafe extern "system" fn(i32, i32),
    pub get_integer_v: unsafe extern "system" fn(u32, *mut i32),
    pub get_error: unsafe extern "system" fn() -> u32,
    pub draw_arrays: unsafe extern "system" fn(u32, i32, i32),
}

/// GL objects owned by one context. Call `destroy` while that context is current.
/// Dropping without destroying leaks the objects until context destruction;
/// automatic deletion cannot safely assume a current context.
pub struct Triangle {
    program: u32,
    buffer: u32,
}

impl Triangle {
    /// Compile GLES 2 shaders and upload the triangle once. Existing GL errors
    /// must be cleared by the caller before creation.
    ///
    /// # Safety
    /// All `gl` pointers must be valid GLES functions for a live GLES 2+ context
    /// current on this thread. The context must remain alive until `destroy`;
    /// subsequent operations must use the same current context and function table.
    pub unsafe fn new(gl: &Gl) -> Result<Self, String> {
        // SAFETY: the caller guarantees a current context and valid entry points.
        // GL objects allocated here are deleted on every detected error path.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before triangle creation".into()); }
            let program = (gl.create_program)();
            if program == 0 { return Err("could not create program".into()); }
            let vertex = match compile(gl, VERTEX_SHADER, VERTEX) {
                Ok(shader) => shader,
                Err(error) => { (gl.delete_program)(program); return Err(error); }
            };
            let fragment = match compile(gl, FRAGMENT_SHADER, FRAGMENT) {
                Ok(shader) => shader,
                Err(error) => { (gl.delete_shader)(vertex); (gl.delete_program)(program); return Err(error); }
            };
            (gl.attach_shader)(program, vertex);
            (gl.attach_shader)(program, fragment);
            (gl.bind_attrib_location)(program, 0, b"position\0".as_ptr().cast());
            (gl.link_program)(program);
            let mut linked = 0;
            (gl.get_program_iv)(program, LINK_STATUS, &mut linked);
            (gl.detach_shader)(program, vertex);
            (gl.detach_shader)(program, fragment);
            (gl.delete_shader)(vertex);
            (gl.delete_shader)(fragment);
            if linked == 0 {
                let log = info_log(gl, program, false);
                (gl.delete_program)(program);
                return Err(format!("program link failed: {log}"));
            }
            let mut buffer = 0;
            (gl.gen_buffers)(1, &mut buffer);
            if buffer == 0 { (gl.delete_program)(program); return Err("could not create buffer".into()); }
            (gl.bind_buffer)(ARRAY_BUFFER, buffer);
            (gl.buffer_data)(ARRAY_BUFFER, std::mem::size_of_val(&VERTICES) as isize, VERTICES.as_ptr().cast(), STATIC_DRAW);
            let error = (gl.get_error)();
            if error != 0 {
                (gl.delete_buffers)(1, &buffer);
                (gl.delete_program)(program);
                return Err(format!("GL error during triangle creation: 0x{error:x}"));
            }
            Ok(Self { program, buffer })
        }
    }

    /// Draw into the host's currently bound framebuffer and viewport.
    /// Changes program, array-buffer binding and vertex attribute 0 state.
    /// The host configures remaining GL state and restores state as needed.
    ///
    /// # Safety
    /// The original live context must be current on this thread, with the same
    /// valid function table; no other code may have deleted the objects. On
    /// GLES 3 the host must bind a valid vertex array object before drawing.
    pub unsafe fn draw(&self, gl: &Gl) {
        // SAFETY: caller guarantees the owning context, functions and objects.
        // The enabled attribute reads exactly three pairs of f32 from our buffer.
        unsafe {
            (gl.use_program)(self.program);
            (gl.bind_buffer)(ARRAY_BUFFER, self.buffer);
            (gl.enable_vertex_attrib_array)(0);
            (gl.vertex_attrib_pointer)(0, 2, FLOAT, 0, 0, std::ptr::null());
            (gl.draw_arrays)(TRIANGLES, 0, 3);
        }
    }

    /// Delete both GPU objects; consumes the handle to prevent double deletion.
    ///
    /// # Safety
    /// The original context must be current on this thread, using the same valid
    /// function table. The objects must not have been externally deleted or be
    /// in use by another thread.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: ownership and current context are guaranteed by the caller.
        unsafe { (gl.delete_buffers)(1, &self.buffer); (gl.delete_program)(self.program); }
    }
}

// SAFETY: callers must provide a valid, current context and function table.
unsafe fn compile(gl: &Gl, kind: u32, source: &[u8]) -> Result<u32, String> {
    // SAFETY: sources are static NUL-terminated strings, and GL copies them.
    unsafe {
        let shader = (gl.create_shader)(kind);
        if shader == 0 { return Err("could not create shader".into()); }
        let ptr = source.as_ptr().cast();
        (gl.shader_source)(shader, 1, &ptr, std::ptr::null());
        (gl.compile_shader)(shader);
        let mut compiled = 0;
        (gl.get_shader_iv)(shader, COMPILE_STATUS, &mut compiled);
        if compiled == 0 {
            let log = info_log(gl, shader, true);
            (gl.delete_shader)(shader);
            return Err(format!("shader compilation failed: {log}"));
        }
        Ok(shader)
    }
}

// SAFETY: object must be a valid shader/program in the current context.
unsafe fn info_log(gl: &Gl, object: u32, shader: bool) -> String {
    // SAFETY: output pointers address properly sized writable buffers; the GL
    // implementation is required to respect the supplied buffer size.
    unsafe {
        let mut len = 0;
        if shader { (gl.get_shader_iv)(object, INFO_LOG_LENGTH, &mut len); }
        else { (gl.get_program_iv)(object, INFO_LOG_LENGTH, &mut len); }
        let len = len.clamp(1, 1024 * 1024);
        let mut bytes = vec![0u8; len as usize];
        let mut written = 0;
        if shader { (gl.get_shader_info_log)(object, len, &mut written, bytes.as_mut_ptr().cast()); }
        else { (gl.get_program_info_log)(object, len, &mut written, bytes.as_mut_ptr().cast()); }
        bytes.truncate(written.clamp(0, len) as usize);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}
