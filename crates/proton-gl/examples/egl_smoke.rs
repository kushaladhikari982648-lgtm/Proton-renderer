//! Opt-in headless EGL integration smoke test (Linux, EGL/GLES development libraries required).
#[cfg(not(target_os = "linux"))]
compile_error!("egl_smoke currently supports Linux only");

use proton_core::{mesh::Chunk, worker::MeshWorker, world::{ChunkPos, ChunkWorld}};
use proton_gl::{capabilities::{Capabilities, GlQuery}, chunk::ChunkRenderer, textured::{AtlasLayout, AtlasTexture, TexturedChunk}, world::{UploadResult, WorldRenderer}, Gl, Triangle};
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::ptr;

type Handle = *mut c_void;
#[link(name = "EGL")]
extern "C" {
    fn eglGetDisplay(display: Handle) -> Handle;
    fn eglInitialize(display: Handle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(display: Handle, attrs: *const i32, config: *mut Handle, size: i32, count: *mut i32) -> u32;
    fn eglCreatePbufferSurface(display: Handle, config: Handle, attrs: *const i32) -> Handle;
    fn eglCreateContext(display: Handle, config: Handle, share: Handle, attrs: *const i32) -> Handle;
    fn eglMakeCurrent(display: Handle, draw: Handle, read: Handle, context: Handle) -> u32;
    fn eglDestroyContext(display: Handle, context: Handle) -> u32;
    fn eglDestroySurface(display: Handle, surface: Handle) -> u32;
    fn eglTerminate(display: Handle) -> u32;
    fn eglGetError() -> i32;
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
}
#[link(name = "dl")]
extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}
const NONE: i32 = 0x3038;
struct Context { display: Handle, surface: Handle, context: Handle }
impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: handles are either valid EGL objects owned here or null; calls
        // are made on the creation thread, and unbinding precedes destruction.
        unsafe {
            if !self.display.is_null() {
                eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
                if !self.context.is_null() { eglDestroyContext(self.display, self.context); }
                if !self.surface.is_null() { eglDestroySurface(self.display, self.surface); }
                eglTerminate(self.display);
            }
        }
    }
}
fn egl_check(ok: bool, action: &str) -> Result<(), String> {
    if ok { Ok(()) } else {
        // SAFETY: eglGetError has no arguments or preconditions.
        Err(format!("{action} failed: EGL error 0x{:x}", unsafe { eglGetError() }))
    }
}
impl Context {
    fn new(version: i32) -> Result<Self, String> {
        // SAFETY: EGL pointers are checked before use; attribute arrays are
        // NUL-independent, terminated by EGL_NONE and live through each call.
        unsafe {
            let display = if std::env::var_os("PROTON_EGL_ANGLE").is_some() {
                let name = b"eglGetPlatformDisplayEXT\0";
                let p = eglGetProcAddress(name.as_ptr().cast());
                if p.is_null() { return Err("EGL_EXT_platform_base unavailable".into()); }
                let get: unsafe extern "C" fn(u32, Handle, *const i32) -> Handle = std::mem::transmute(p);
                // ANGLE platform, Vulkan backend, SwiftShader device.
                get(0x3202, ptr::null_mut(), [0x3203, 0x3450, 0x3209, 0x3487, NONE].as_ptr())
            } else { eglGetDisplay(ptr::null_mut()) };
            if display.is_null() { return Err("could not get EGL display".into()); }
            let mut result = Self { display, surface: ptr::null_mut(), context: ptr::null_mut() };
            egl_check(eglInitialize(display, ptr::null_mut(), ptr::null_mut()) != 0, "eglInitialize")?;
            egl_check(eglBindAPI(0x30A0) != 0, "eglBindAPI")?;
            let config_attrs = [0x3033, 1, 0x3040, if version == 3 { 0x40 } else { 4 }, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, NONE];
            let mut config = ptr::null_mut(); let mut count = 0;
            egl_check(eglChooseConfig(display, config_attrs.as_ptr(), &mut config, 1, &mut count) != 0 && count == 1, "eglChooseConfig")?;
            result.surface = eglCreatePbufferSurface(display, config, [0x3057, 64, 0x3056, 64, NONE].as_ptr());
            egl_check(!result.surface.is_null(), "eglCreatePbufferSurface")?;
            result.context = eglCreateContext(display, config, ptr::null_mut(), [0x3098, version, NONE].as_ptr());
            egl_check(!result.context.is_null(), "eglCreateContext")?;
            egl_check(eglMakeCurrent(display, result.surface, result.surface, result.context) != 0, "eglMakeCurrent")?;
            Ok(result)
        }
    }
}

// Each call supplies the exact GLES signature corresponding to its symbol.
// The optional shim is loaded once and intentionally remains loaded until exit;
// the GL table's cached function pointers must never outlive its shared object.
fn optional_shim() -> Result<Option<usize>, String> {
    use std::sync::OnceLock;
    static SHIM: OnceLock<Result<Option<usize>, String>> = OnceLock::new();
    SHIM.get_or_init(|| {
        let Some(path) = std::env::var_os("PROTON_GLES_SHIM") else { return Ok(None) };
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "shim path contains NUL")?;
        // SAFETY: path is NUL-terminated; successful handle is kept until exit.
        let handle = unsafe { dlopen(path.as_ptr(), 2) };
        if handle.is_null() { Err("could not open GLES shim".into()) } else { Ok(Some(handle as usize)) }
    }).clone()
}
macro_rules! load_backend {
    ($shim:expr, $name:literal, $ty:ty) => {{
        // SAFETY: shim handle, if present, remains live; otherwise EGL supplies
        // the current context's symbol. Each explicit type matches its GLES ABI.
        unsafe {
            let name = concat!($name, "\0");
            let p = match $shim {
                Some(handle) => dlsym(handle as *mut c_void, name.as_ptr().cast()) as *const c_void,
                None => eglGetProcAddress(name.as_ptr().cast()),
            };
            if p.is_null() { return Err(format!("missing backend GL entry point {}", $name)); }
            std::mem::transmute::<*const c_void, $ty>(p)
        }
    }};
}
// Compile and link small desktop GLSL 1.50 shaders through the selected GL
// table. A real GLES 3 driver must compile the shim's translated sources.
fn test_desktop_shaders(gl: &Gl, read: unsafe extern "system" fn(i32,i32,i32,i32,u32,u32,*mut c_void)) -> Result<(), String> {
    // SAFETY: the caller has a current GLES3 context, Gl holds correctly typed
    // function pointers, and the source arrays remain alive until submission.
    unsafe {
        let sources: [(u32, &[u8], &[u8]); 2] = [
            (0x8B31, b"#version ", b"150\nvoid main() { vec2 p = gl_VertexID == 0 ? vec2(-1.0, -1.0) : (gl_VertexID == 1 ? vec2(3.0, -1.0) : vec2(-1.0, 3.0)); gl_Position = vec4(p, 0.0, 1.0); }"),
            (0x8B30, b"#version ", b"150\nout vec4 fragColor; void main() { fragColor = vec4(1.0, 0.0, 0.0, 1.0); }"),
        ];
        let mut shaders = Vec::new();
        for (kind, first, second) in sources {
            let shader = (gl.create_shader)(kind);
            let pointers = [first.as_ptr().cast(), second.as_ptr().cast()];
            let lengths = [first.len() as i32, second.len() as i32];
            (gl.shader_source)(shader, 2, pointers.as_ptr(), lengths.as_ptr());
            (gl.compile_shader)(shader);
            let mut status = 0;
            (gl.get_shader_iv)(shader, 0x8B81, &mut status);
            if status == 0 {
                let mut log = [0u8; 1024];
                let mut length = 0;
                (gl.get_shader_info_log)(shader, log.len() as i32, &mut length, log.as_mut_ptr().cast());
                (gl.delete_shader)(shader);
                for id in shaders { (gl.delete_shader)(id); }
                return Err(format!("desktop GLSL shader failed: {}", String::from_utf8_lossy(&log[..(length.max(0) as usize).min(log.len())])));
            }
            shaders.push(shader);
        }
        let program = (gl.create_program)();
        for &shader in &shaders { (gl.attach_shader)(program, shader); }
        (gl.link_program)(program);
        let mut status = 0;
        (gl.get_program_iv)(program, 0x8B82, &mut status);
        let mut log = [0u8; 1024];
        let mut length = 0;
        if status == 0 { (gl.get_program_info_log)(program, log.len() as i32, &mut length, log.as_mut_ptr().cast()); }
        for shader in shaders { (gl.detach_shader)(program, shader); (gl.delete_shader)(shader); }
        if status == 0 {
            (gl.delete_program)(program);
            return Err(format!("desktop GLSL link failed: {}", String::from_utf8_lossy(&log[..(length.max(0) as usize).min(log.len())])));
        }
        (gl.use_program)(program);
        (gl.draw_arrays)(4, 0, 3);
        let mut pixel = [0u8; 4];
        read(32, 32, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
        (gl.use_program)(0);
        (gl.delete_program)(program);
        if pixel[0] < 250 || pixel[1] > 5 || pixel[2] > 5 {
            return Err(format!("translated shader draw produced wrong pixel: {pixel:?}"));
        }
    }
    println!("experimental GLSL 150 shaders compiled, linked and rendered");
    Ok(())
}
// Capture the experimental C ABI's synchronous output for a GLES test draw.
// The real launcher does not currently bind this experimental ABI.
unsafe extern "system" fn capture_legacy_batch(mode: u32, vertices: *const proton_renderer::immediate::Vertex, count: u32, user: *mut c_void) -> i32 {
    if mode != 4 || vertices.is_null() || user.is_null() || count > 65_536 * 6 { return 0; }
    // SAFETY: smoke-test bind passes a live Vec and the ABI callback guarantees
    // `count` readable vertices until this function returns.
    let output = unsafe { &mut *user.cast::<Vec<proton_renderer::immediate::Vertex>>() };
    if output.try_reserve(count as usize).is_err() { return 0; }
    // SAFETY: callback contract guarantees the vertex slice stays valid.
    output.extend_from_slice(unsafe { std::slice::from_raw_parts(vertices, count as usize) });
    1
}
fn invoke_legacy_ffi(shim: Option<usize>, draw: unsafe extern "system" fn(u32, *const proton_renderer::immediate::Vertex, u32, *mut c_void) -> i32, user: *mut c_void) -> Result<(), String> {
    if shim.is_none() { return Err("legacy FFI test requires the experimental shim".into()); }
    type Vertex = proton_renderer::immediate::Vertex;
    type Draw = unsafe extern "system" fn(u32, *const Vertex, u32, *mut c_void) -> i32;
    let create = load_backend!(shim, "proton_legacy_create", unsafe extern "C" fn(u32) -> u64);
    let bind = load_backend!(shim, "proton_legacy_bind", unsafe extern "C" fn(u64, Option<Draw>, *mut c_void) -> i32);
    let unbind = load_backend!(shim, "proton_legacy_unbind", unsafe extern "C" fn() -> i32);
    let destroy = load_backend!(shim, "proton_legacy_destroy", unsafe extern "C" fn(u64) -> i32);
    let matrix_mode = load_backend!(shim, "glMatrixMode", unsafe extern "system" fn(u32));
    let translate = load_backend!(shim, "glTranslatef", unsafe extern "system" fn(f32, f32, f32));
    let begin = load_backend!(shim, "glBegin", unsafe extern "system" fn(u32));
    let color = load_backend!(shim, "glColor4f", unsafe extern "system" fn(f32, f32, f32, f32));
    let texcoord = load_backend!(shim, "glTexCoord4f", unsafe extern "system" fn(f32, f32, f32, f32));
    let vertex = load_backend!(shim, "glVertex2fv", unsafe extern "system" fn(*const f32));
    let color_vec = load_backend!(shim, "glColor4ubv", unsafe extern "system" fn(*const u8));
    let end = load_backend!(shim, "glEnd", unsafe extern "system" fn());
    let error = load_backend!(shim, "glGetError", unsafe extern "system" fn() -> u32);
    // SAFETY: functions come from the ABI-matched test shim, the caller has a
    // current context, and the callback and user data live until unbinding.
    unsafe {
        let id = create(1024);
        if id == 0 { return Err("legacy state creation failed".into()); }
        if bind(id, Some(draw), user) == 0 {
            destroy(id); return Err("legacy state bind failed".into());
        }
        matrix_mode(0x1700); translate(0.1, 0., 0.);
        matrix_mode(0x1702); translate(0.5, 0., 0.);
        matrix_mode(0x1700);
        begin(7); color(1., 1., 1., 1.); color_vec([255,255,255,255].as_ptr()); texcoord(0.5, 1., 0., 2.);
        for (x,y) in [(-0.8,-0.8), (0.8,-0.8), (0.8,0.8), (-0.8,0.8)] { vertex([x,y].as_ptr()); }
        end();
        let gl_error = error();
        let released = unbind();
        let destroyed = destroy(id);
        if gl_error != 0 || released != 1 || destroyed != 1 { return Err(format!("legacy FFI failed: error {gl_error:x}, unbind {released}, destroy {destroyed}")); }
    }
    Ok(())
}
struct TestLegacyDraw<'a> { gl: &'a Gl, renderer: &'a mut proton_gl::legacy::LegacyRenderer, texture: u32, calls: u32 }
unsafe extern "system" fn draw_legacy_batch(mode: u32, vertices: *const proton_renderer::immediate::Vertex, count: u32, user: *mut c_void) -> i32 {
    if mode != 4 || vertices.is_null() || user.is_null() || count > 65_536 * 6 { return 0; }
    // SAFETY: the host binds a live TestLegacyDraw and the FFI contract supplies
    // `count` readable vertices for this synchronous callback only.
    let state = unsafe { &mut *user.cast::<TestLegacyDraw<'_>>() };
    let vertices = unsafe { std::slice::from_raw_parts(vertices, count as usize) };
    // SAFETY: the test owns the GLES state, uses the same current context,
    // and keeps its renderer and texture alive through the entire callback.
    let ok = unsafe { state.renderer.draw_vertices(state.gl, proton_renderer::immediate::DrawMode::Triangles, vertices, Some(state.texture)) }.is_ok();
    if ok { state.calls += 1; 1 } else { 0 }
}
// Exercise the Rust immediate-mode recorder through an actual GLES driver.
// This is an isolated test pipeline, NOT an implementation of GL entry points.
fn test_legacy_recording(gl: &Gl, shim: Option<usize>, clear: unsafe extern "system" fn(u32), read: unsafe extern "system" fn(i32,i32,i32,i32,u32,u32,*mut c_void)) -> Result<(), String> {
    use proton_renderer::immediate::{MatrixMode, Mode, Recorder, Vertex};
    use proton_renderer::matrix::Matrix;
    let vertices = if std::env::var_os("PROTON_TEST_LEGACY_FFI").is_some() {
        let mut output = Vec::<Vertex>::new();
        invoke_legacy_ffi(shim, capture_legacy_batch, (&mut output as *mut Vec<Vertex>).cast())?;
        output
    } else {
    let registry = proton_renderer::contexts::ContextRegistry::new();
    let id = registry.create(1024).map_err(|e| format!("context create: {e:?}"))?;
    let current = registry.bind(id).map_err(|e| format!("context bind: {e:?}"))?;
    let batch = current.with_recorder(|recorder: &mut Recorder| {
        recorder.multiply_matrix(Matrix::translation(0.1, 0., 0.))?;
        recorder.matrix_mode(MatrixMode::Texture)?;
        recorder.multiply_matrix(Matrix::translation(0.5, 0., 0.))?;
        recorder.matrix_mode(MatrixMode::ModelView)?;
        recorder.begin(Mode::Quads)?;
        recorder.color([1., 1., 1., 1.]);
        // Before texture transform: s/q=.25 (red); after: s/q=.75 (green).
        recorder.tex_coord([0.5, 1., 0., 2.]);
        for (x, y) in [(-0.8,-0.8), (0.8,-0.8), (0.8,0.8), (-0.8,0.8)] {
            recorder.vertex([x,y,0.,1.])?;
        }
        recorder.end()
    }).map_err(|e| format!("context access: {e:?}"))?.map_err(|e| format!("record: {e:?}"))?;
    drop(current);
    registry.destroy(id).map_err(|e| format!("context destroy: {e:?}"))?;
    batch.vertices
    };
    if vertices.len() != 6 { return Err("quad did not produce two triangles".into()); }
    // SAFETY: the smoke context and GL table are live, no other renderer owns
    // the current state, and the texture and pipeline stay alive for all draws.
    unsafe {
        let mut texture = 0;
        (gl.gen_textures)(1, &mut texture);
        (gl.active_texture)(0x84c0);
        (gl.bind_texture)(0x0de1, texture);
        (gl.tex_parameter_i)(0x0de1, 0x2801, 0x2600);
        (gl.tex_parameter_i)(0x0de1, 0x2800, 0x2600);
        let texels: [u8; 8] = [255,0,0,255, 0,255,0,255];
        (gl.tex_image_2d)(0x0de1, 0, 0x1908, 2, 1, 0, 0x1908, 0x1401, texels.as_ptr().cast());
        let mut renderer = proton_gl::legacy::LegacyRenderer::new(gl)?;
        assert!(renderer.draw_vertices(gl, proton_renderer::immediate::DrawMode::Triangles, &vertices, Some(0)).is_err());
        clear(0x4000);
        renderer.draw_vertices(gl, proton_renderer::immediate::DrawMode::Triangles, &vertices, None)?;
        let mut pixel = [0u8;4];
        read(32,32,1,1,0x1908,0x1401,pixel.as_mut_ptr().cast());
        if pixel[0] < 250 || pixel[1] < 250 || pixel[2] < 250 { return Err(format!("untextured legacy pixel: {pixel:?}")); }
        clear(0x4000);
        // Existing bindings and vertex attribute descriptions must survive a
        // legacy draw, including enabled and disabled arrays.
        let mut sentinel_buffer = 0;
        (gl.gen_buffers)(1, &mut sentinel_buffer);
        (gl.bind_buffer)(0x8892, sentinel_buffer);
        let expected_attributes = [(2, 0, 4, 0, true), (3, 1, 8, 4, false), (4, 0, 12, 8, true)];
        for (index, (size, normalized, stride, offset, enabled)) in expected_attributes.iter().copied().enumerate() {
            (gl.vertex_attrib_pointer)(index as u32, size, 0x1406, normalized, stride, offset as *const c_void);
            if enabled { (gl.enable_vertex_attrib_array)(index as u32); }
            else { (gl.disable_vertex_attrib_array)(index as u32); }
        }
        let mut sentinel_texture = 0;
        (gl.gen_textures)(1, &mut sentinel_texture);
        (gl.active_texture)(0x84c0);
        (gl.bind_texture)(0x0de1, sentinel_texture);
        (gl.active_texture)(0x84c1);
        let mut before_program = 0;
        (gl.get_integer_v)(0x8b8d, &mut before_program);
        renderer.draw_vertices(gl, proton_renderer::immediate::DrawMode::Triangles, &vertices, Some(texture))?;
        let mut after_program = 0; let mut after_buffer = 0; let mut after_unit = 0;
        (gl.get_integer_v)(0x8b8d, &mut after_program);
        (gl.get_integer_v)(0x8894, &mut after_buffer);
        (gl.get_integer_v)(0x84e0, &mut after_unit);
        if before_program != after_program || after_buffer as u32 != sentinel_buffer || after_unit != 0x84c1 {
            return Err(format!("legacy draw did not restore program/buffer/texture unit: {after_program}, {after_buffer}, {after_unit:x}"));
        }
        (gl.active_texture)(0x84c0);
        let mut after_texture = 0;
        (gl.get_integer_v)(0x8069, &mut after_texture);
        if after_texture as u32 != sentinel_texture { return Err(format!("legacy draw did not restore texture binding: {after_texture}")); }
        for (index, (size, normalized, stride, offset, enabled)) in expected_attributes.iter().copied().enumerate() {
            let index = index as u32;
            let mut actual_enabled = 0; let mut actual_size = 0; let mut actual_type = 0;
            let mut actual_normalized = 0; let mut actual_stride = 0; let mut actual_buffer = 0;
            let mut actual_pointer = std::ptr::null_mut();
            (gl.get_vertex_attrib_iv)(index, 0x8622, &mut actual_enabled);
            (gl.get_vertex_attrib_iv)(index, 0x8623, &mut actual_size);
            (gl.get_vertex_attrib_iv)(index, 0x8625, &mut actual_type);
            (gl.get_vertex_attrib_iv)(index, 0x886a, &mut actual_normalized);
            (gl.get_vertex_attrib_iv)(index, 0x8624, &mut actual_stride);
            (gl.get_vertex_attrib_iv)(index, 0x889f, &mut actual_buffer);
            (gl.get_vertex_attrib_pointer_v)(index, 0x8645, &mut actual_pointer);
            let expected_enabled = if enabled { 1 } else { 0 };
            if actual_enabled != expected_enabled || actual_size != size || actual_type != 0x1406
                || actual_normalized != i32::from(normalized) || actual_stride != stride
                || actual_buffer as u32 != sentinel_buffer || actual_pointer as usize != offset as usize
            {
                return Err(format!("legacy draw did not restore vertex attribute {index}: enabled={actual_enabled}, size={actual_size}, type={actual_type:x}, normalized={actual_normalized}, stride={actual_stride}, buffer={actual_buffer}, pointer={actual_pointer:p}"));
            }
        }
        read(32,32,1,1,0x1908,0x1401,pixel.as_mut_ptr().cast());
        if pixel[0] > 5 || pixel[1] < 250 || pixel[2] > 5 { return Err(format!("textured legacy pixel: {pixel:?}")); }
        if std::env::var_os("PROTON_TEST_LEGACY_FFI").is_some() {
            clear(0x4000);
            let mut state = TestLegacyDraw { gl, renderer: &mut renderer, texture, calls: 0 };
            invoke_legacy_ffi(shim, draw_legacy_batch, (&mut state as *mut TestLegacyDraw<'_>).cast())?;
            if state.calls != 1 { return Err("legacy callback did not draw exactly once".into()); }
            read(32,32,1,1,0x1908,0x1401,pixel.as_mut_ptr().cast());
            if pixel[0] > 5 || pixel[1] < 250 || pixel[2] > 5 { return Err(format!("legacy callback pixel: {pixel:?}")); }
        }
        #[cfg(feature = "legacy-host")]
        {
            use proton_renderer::legacy_ffi as desktop;
            let mut host = proton_gl::legacy_host::LegacyHost::new(gl, 1024)?;
            assert!(host.set_texture(Some(0)).is_err());
            host.set_texture(Some(texture))?;
            host.bind()?;
            assert!(host.bind().is_err());
            assert!(host.set_texture(None).is_err());
            assert!(host.take_draw_error().is_err());
            clear(0x4000);
            desktop::glMatrixMode(0x1702); desktop::glTranslatef(0.5, 0., 0.);
            desktop::glMatrixMode(0x1700);
            desktop::glBegin(7); desktop::glColor4f(1.,1.,1.,1.); desktop::glTexCoord4f(0.5,1.,0.,2.);
            for (x,y) in [(-0.8,-0.8),(0.8,-0.8),(0.8,0.8),(-0.8,0.8)] { desktop::glVertex2f(x,y); }
            desktop::glEnd();
            read(32,32,1,1,0x1908,0x1401,pixel.as_mut_ptr().cast());
            if pixel[0] > 5 || pixel[1] < 250 || pixel[2] > 5 { return Err(format!("legacy host textured pixel: {pixel:?}")); }
            host.unbind()?;
            if let Some(error) = host.take_draw_error()? { return Err(format!("legacy host callback: {error}")); }
            assert!(host.unbind().is_err());
            host.set_texture(None)?;
            host.bind()?;
            clear(0x4000);
            desktop::glBegin(7);
            for (x,y) in [(-0.8,-0.8),(0.8,-0.8),(0.8,0.8),(-0.8,0.8)] { desktop::glVertex2f(x,y); }
            desktop::glEnd();
            read(32,32,1,1,0x1908,0x1401,pixel.as_mut_ptr().cast());
            if pixel[0] < 250 || pixel[1] < 250 || pixel[2] < 250 { return Err(format!("legacy host untextured pixel: {pixel:?}")); }
            host.unbind()?;
            if let Some(error) = host.take_draw_error()? { return Err(format!("legacy host rebind callback: {error}")); }
            host.destroy()?;
            println!("explicit legacy host rendered after bind, unbind and rebind");
        }
        (gl.delete_textures)(1, &sentinel_texture);
        (gl.delete_buffers)(1, &sentinel_buffer);
        renderer.destroy(gl);
        (gl.bind_buffer)(0x8892,0);
        (gl.bind_texture)(0x0de1, 0);
        (gl.delete_textures)(1, &texture);
        let error = (gl.get_error)();
        if error != 0 { return Err(format!("legacy batch cleanup error {error:x}")); }
    }
    println!("legacy-style textured quad rendered and read back through GLES");
    Ok(())
}
fn run(version: i32) -> Result<(), String> {
    let _context = Context::new(version)?;
    let shim = optional_shim()?;
    let gl = Gl {
        create_program: load_backend!(shim, "glCreateProgram", unsafe extern "system" fn() -> u32), delete_program: load_backend!(shim, "glDeleteProgram", unsafe extern "system" fn(u32)),
        create_shader: load_backend!(shim, "glCreateShader", unsafe extern "system" fn(u32) -> u32), shader_source: load_backend!(shim, "glShaderSource", unsafe extern "system" fn(u32, i32, *const *const c_char, *const i32)), compile_shader: load_backend!(shim, "glCompileShader", unsafe extern "system" fn(u32)),
        get_shader_iv: load_backend!(shim, "glGetShaderiv", unsafe extern "system" fn(u32, u32, *mut i32)), get_shader_info_log: load_backend!(shim, "glGetShaderInfoLog", unsafe extern "system" fn(u32, i32, *mut i32, *mut c_char)), delete_shader: load_backend!(shim, "glDeleteShader", unsafe extern "system" fn(u32)),
        attach_shader: load_backend!(shim, "glAttachShader", unsafe extern "system" fn(u32, u32)), bind_attrib_location: load_backend!(shim, "glBindAttribLocation", unsafe extern "system" fn(u32, u32, *const c_char)), link_program: load_backend!(shim, "glLinkProgram", unsafe extern "system" fn(u32)),
        get_program_iv: load_backend!(shim, "glGetProgramiv", unsafe extern "system" fn(u32, u32, *mut i32)), get_program_info_log: load_backend!(shim, "glGetProgramInfoLog", unsafe extern "system" fn(u32, i32, *mut i32, *mut c_char)), detach_shader: load_backend!(shim, "glDetachShader", unsafe extern "system" fn(u32, u32)),
        gen_buffers: load_backend!(shim, "glGenBuffers", unsafe extern "system" fn(i32, *mut u32)), delete_buffers: load_backend!(shim, "glDeleteBuffers", unsafe extern "system" fn(i32, *const u32)), bind_buffer: load_backend!(shim, "glBindBuffer", unsafe extern "system" fn(u32, u32)), buffer_data: load_backend!(shim, "glBufferData", unsafe extern "system" fn(u32, isize, *const c_void, u32)),
        use_program: load_backend!(shim, "glUseProgram", unsafe extern "system" fn(u32)), enable_vertex_attrib_array: load_backend!(shim, "glEnableVertexAttribArray", unsafe extern "system" fn(u32)), disable_vertex_attrib_array: load_backend!(shim, "glDisableVertexAttribArray", unsafe extern "system" fn(u32)),
        get_vertex_attrib_iv: load_backend!(shim, "glGetVertexAttribiv", unsafe extern "system" fn(u32, u32, *mut i32)), get_vertex_attrib_pointer_v: load_backend!(shim, "glGetVertexAttribPointerv", unsafe extern "system" fn(u32, u32, *mut *mut c_void)),
        vertex_attrib_pointer: load_backend!(shim, "glVertexAttribPointer", unsafe extern "system" fn(u32, i32, u32, u8, i32, *const c_void)),
        active_texture: load_backend!(shim, "glActiveTexture", unsafe extern "system" fn(u32)),
        bind_texture: load_backend!(shim, "glBindTexture", unsafe extern "system" fn(u32, u32)),
        gen_textures: load_backend!(shim, "glGenTextures", unsafe extern "system" fn(i32, *mut u32)),
        delete_textures: load_backend!(shim, "glDeleteTextures", unsafe extern "system" fn(i32, *const u32)),
        tex_parameter_i: load_backend!(shim, "glTexParameteri", unsafe extern "system" fn(u32, u32, i32)),
        tex_image_2d: load_backend!(shim, "glTexImage2D", unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void)),
        uniform_1i: load_backend!(shim, "glUniform1i", unsafe extern "system" fn(i32, i32)),
        get_integer_v: load_backend!(shim, "glGetIntegerv", unsafe extern "system" fn(u32, *mut i32)),
        get_uniform_location: load_backend!(shim, "glGetUniformLocation", unsafe extern "system" fn(u32, *const c_char) -> i32), uniform_matrix_4fv: load_backend!(shim, "glUniformMatrix4fv", unsafe extern "system" fn(i32, i32, u8, *const f32)), get_error: load_backend!(shim, "glGetError", unsafe extern "system" fn() -> u32), draw_arrays: load_backend!(shim, "glDrawArrays", unsafe extern "system" fn(u32, i32, i32)),
    };
    let viewport = load_backend!(shim, "glViewport", unsafe extern "system" fn(i32,i32,i32,i32));
    let clear_color = load_backend!(shim, "glClearColor", unsafe extern "system" fn(f32,f32,f32,f32));
    let clear = load_backend!(shim, "glClear", unsafe extern "system" fn(u32));
    let read = load_backend!(shim, "glReadPixels", unsafe extern "system" fn(i32,i32,i32,i32,u32,u32,*mut c_void));
    let get_string = load_backend!(shim, "glGetString", unsafe extern "system" fn(u32) -> *const u8);
    let get_integer = load_backend!(shim, "glGetIntegerv", unsafe extern "system" fn(u32,*mut i32));
    let is_buffer = load_backend!(shim, "glIsBuffer", unsafe extern "system" fn(u32) -> u8);
    let is_program = load_backend!(shim, "glIsProgram", unsafe extern "system" fn(u32) -> u8);
    let is_texture = load_backend!(shim, "glIsTexture", unsafe extern "system" fn(u32) -> u8);
    let desktop_depth = if shim.is_some() {
        Some((
            load_backend!(shim, "glClearDepth", unsafe extern "system" fn(f64)),
            load_backend!(shim, "glDepthRange", unsafe extern "system" fn(f64, f64)),
            load_backend!(shim, "glGetFloatv", unsafe extern "system" fn(u32, *mut f32)),
        ))
    } else { None };
    // SAFETY: EGL is initialized; the pointer is cast only when non-null.
    let get_string_i = unsafe {
        let p = match shim {
            Some(handle) => dlsym(handle as *mut c_void, b"glGetStringi\0".as_ptr().cast()) as *const c_void,
            None => eglGetProcAddress(b"glGetStringi\0".as_ptr().cast()),
        };
        if p.is_null() { None } else { Some(std::mem::transmute::<*const c_void, unsafe extern "system" fn(u32,u32) -> *const u8>(p)) }
    };
    let vao_functions = if version == 3 {
        Some((
            load_backend!(shim, "glGenVertexArrays", unsafe extern "system" fn(i32,*mut u32)),
            load_backend!(shim, "glBindVertexArray", unsafe extern "system" fn(u32)),
            load_backend!(shim, "glDeleteVertexArrays", unsafe extern "system" fn(i32,*const u32)),
        ))
    } else { None };
    // SAFETY: context is current, function signatures match GLES, output arrays
    // have sufficient size, and the VAO is created before GLES3 rendering.
    unsafe {
        let mut vao = 0;
        if let Some((gen, bind, _)) = vao_functions { gen(1, &mut vao); bind(vao); }
        if let Some((clear_depth, depth_range, get_float)) = desktop_depth {
            clear_depth(0.25);
            depth_range(-1.0, 0.75);
            let mut clear_value = [0f32; 1];
            let mut range = [0f32; 2];
            get_float(0x0B73, clear_value.as_mut_ptr()); // GL_DEPTH_CLEAR_VALUE
            get_float(0x0B70, range.as_mut_ptr()); // GL_DEPTH_RANGE
            if (clear_value[0] - 0.25).abs() > 1e-6 || range[0].abs() > 1e-6 || (range[1] - 0.75).abs() > 1e-6 || (gl.get_error)() != 0 {
                return Err(format!("desktop depth conversion failed: {clear_value:?}, {range:?}"));
            }
            clear_depth(1.0);
            depth_range(0.0, 1.0);
            println!("desktop depth calls translated to GLES successfully");
        }
        if version == 3 && std::env::var_os("PROTON_TEST_GLSL150").is_some() {
            if shim.is_none() { return Err("GLSL 150 test requires PROTON_GLES_SHIM".into()); }
            viewport(0, 0, 64, 64);
            test_desktop_shaders(&gl, read)?;
        }
        let version_string = get_string(0x1F02);
        if version_string.is_null() { return Err("glGetString(GL_VERSION) failed".into()); }
        println!("requested GLES {version}, backend {}: {}", if shim.is_some() { "prototype shim" } else { "direct" }, CStr::from_ptr(version_string.cast()).to_string_lossy());
        let caps = Capabilities::probe(&GlQuery { get_string, get_string_i, get_integer_v: get_integer, get_error: gl.get_error })?;
        println!("renderer: {}; tier: {:?}; {} extensions", caps.renderer, caps.tier, caps.extensions.len());
        viewport(0,0,64,64); clear_color(0.,0.,0.,1.); clear(0x4000);
        let triangle = Triangle::new(&gl)?;
        triangle.draw(&gl);
        let mut program = 0; let mut buffer = 0;
        get_integer(0x8B8D, &mut program); get_integer(0x8894, &mut buffer);
        let mut pixel = [0u8;4]; read(32, 32, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
        if !(45..=57).contains(&pixel[0]) || !(198..=210).contains(&pixel[1]) || !(224..=236).contains(&pixel[2]) { return Err(format!("unexpected triangle pixel {pixel:?}")); }
        triangle.destroy(&gl); (gl.use_program)(0);
        if is_buffer(buffer as u32) != 0 || is_program(program as u32) != 0 { return Err("triangle objects were not deleted".into()); }
        if (gl.get_error)() != 0 { return Err("GL error after triangle".into()); }
        clear(0x4000);
        let mut chunk = Chunk::new(); chunk.set(0,0,0,1);
        let mesh = chunk.mesh(|_,_,_| 0);
        let renderer = ChunkRenderer::new(&gl, &mesh)?;
        let mvp = [1.,0.,0.,0., 0.,1.,0.,0., 0.,0.,1.,0., 0.,0.,0.,1.];
        renderer.draw(&gl, &mvp);
        read(48, 48, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
        if pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0 { return Err(format!("chunk pixel was not drawn: {pixel:?}")); }
        get_integer(0x8B8D, &mut program); get_integer(0x8894, &mut buffer);
        renderer.destroy(&gl); (gl.use_program)(0);
        if is_buffer(buffer as u32) != 0 || is_program(program as u32) != 0 { return Err("chunk objects were not deleted".into()); }
        clear(0x4000);
        // Two 1x1 tiles: red and green. Pick green for every face.
        let layout = AtlasLayout::new(2, 1, 1, 1)?;
        let atlas = AtlasTexture::new(&gl, layout, &[255,0,0,255, 0,255,0,255])?;
        let textured = TexturedChunk::new(&gl, &mesh, layout, |_, _| 1)?;
        textured.draw(&gl, &atlas, &mvp)?;
        read(48, 48, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
        if pixel[0] > 5 || pixel[1] < 250 || pixel[2] > 5 { return Err(format!("unexpected textured chunk pixel {pixel:?}")); }
        get_integer(0x8B8D, &mut program); get_integer(0x8894, &mut buffer);
        let mut texture = 0; get_integer(0x8069, &mut texture);
        textured.destroy(&gl); (gl.use_program)(0);
        if is_buffer(buffer as u32) != 0 || is_program(program as u32) != 0 { return Err("textured chunk objects were not deleted".into()); }
        // Exercise actual world synchronization, update failures, culling, and retry.
        let near = ChunkPos { x: 0, y: 0, z: 0 };
        let far = ChunkPos { x: 2, y: 0, z: 0 };
        let mut world = ChunkWorld::new();
        let mut c = Chunk::new(); c.set(0, 0, 0, 1);
        world.insert(near, c.clone()); world.insert(far, c);
        // Another consumer may drain dirty positions without hiding revisions.
        world.take_dirty();
        let mut scene = WorldRenderer::new(&gl, &world, layout)?;
        let first = scene.sync(&gl, &world, 1, |_, _| 0)?;
        if first.uploaded != 1 || first.pending != 1 { return Err(format!("unexpected initial sync: {first:?}")); }
        clear(0x4000);
        let draw = scene.draw(&gl, &world, &atlas, near, &mvp)?;
        if draw.drawn != 1 || draw.pending != 1 { return Err(format!("unexpected partial draw: {draw:?}")); }
        read(48, 48, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
        if pixel[0] < 250 || pixel[1] > 5 || pixel[2] > 5 { return Err(format!("unexpected world pixel {pixel:?}")); }
        let done = scene.sync(&gl, &world, 2, |_, _| 0)?;
        if done.uploaded != 1 || done.pending != 0 { return Err(format!("unexpected second sync: {done:?}")); }
        let draw = scene.draw(&gl, &world, &atlas, near, &mvp)?;
        if draw.drawn != 1 || draw.culled != 1 { return Err(format!("unexpected culled draw: {draw:?}")); }
        world.set_block(near, 0, 0, 0, 2).map_err(str::to_string)?;
        if scene.sync(&gl, &world, 1, |_, _| 2).is_ok() { return Err("invalid atlas mapping unexpectedly succeeded".into()); }
        let draw = scene.draw(&gl, &world, &atlas, near, &mvp)?;
        if draw.drawn != 0 || draw.pending != 1 || draw.culled != 1 { return Err(format!("stale mesh was not skipped: {draw:?}")); }
        let retried = scene.sync(&gl, &world, 1, |_, _| 1)?;
        if retried.uploaded != 1 || retried.pending != 0 { return Err(format!("unexpected retry: {retried:?}")); }
        clear(0x4000);
        scene.draw(&gl, &world, &atlas, near, &mvp)?;
        read(48, 48, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
        if pixel[1] < 250 || pixel[0] > 5 { return Err(format!("updated world pixel incorrect: {pixel:?}")); }
        let worker = MeshWorker::new(2).map_err(|e| e.to_string())?;
        worker.try_submit(world.snapshot(near).unwrap()).map_err(|_| "mesh queue rejected snapshot")?;
        world.set_block(near, 0, 0, 0, 3).map_err(str::to_string)?;
        let stale = worker.receive_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        if scene.upload_mesh(&gl, &world, stale, |_, _| 1)? != UploadResult::Stale { return Err("stale worker mesh accepted".into()); }
        worker.try_submit(world.snapshot(near).unwrap()).map_err(|_| "mesh queue rejected snapshot")?;
        let fresh = worker.receive_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
        if scene.upload_mesh(&gl, &world, fresh, |_, _| 1)? != UploadResult::Uploaded { return Err("fresh worker mesh rejected".into()); }
        if scene.draw(&gl, &world, &atlas, near, &mvp)?.drawn != 1 { return Err("worker-uploaded chunk was not drawn".into()); }
        world.remove(far);
        let removal = scene.sync(&gl, &world, 0, |_, _| 1)?;
        if removal.removed != 1 { return Err(format!("unexpected removal: {removal:?}")); }
        if scene.draw(&gl, &ChunkWorld::new(), &atlas, near, &mvp).is_ok() { return Err("foreign world unexpectedly accepted".into()); }
        get_integer(0x8B8D, &mut program); get_integer(0x8894, &mut buffer);
        scene.destroy(&gl); atlas.destroy(&gl); (gl.use_program)(0);
        if is_buffer(buffer as u32) != 0 || is_program(program as u32) != 0 || is_texture(texture as u32) != 0 { return Err("world objects were not deleted".into()); }
        test_legacy_recording(&gl, shim, clear, read)?;
        if let Some((_, _, delete)) = vao_functions { delete(1, &vao); }
        let error = (gl.get_error)();
        if error != 0 { return Err(format!("GL error 0x{error:x}")); }
        println!("triangle, textured chunk and world renderer readback, culling, worker upload, retry and cleanup passed");
    }
    Ok(())
}
fn main() {
    for version in [2, 3] {
        // Recreate the whole context to catch accidental retained GL names.
        for _ in 0..2 {
            if let Err(e) = run(version) { eprintln!("GLES {version} smoke test failed: {e}"); std::process::exit(1); }
        }
    }
}
