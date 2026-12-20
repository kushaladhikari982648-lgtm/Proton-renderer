//! Android NativeActivity + EGL host for a single static Proton test scene.
//! Android invokes these callbacks on its main thread. No JNI calls are needed.
#[path = "gles.rs"]
mod gles;

use proton_core::{mesh::Chunk, world::{ChunkPos, ChunkWorld}};
use proton_gl::{textured::{AtlasLayout, AtlasTexture}, world::WorldRenderer, Gl};
use std::{ffi::{c_char, c_void, CStr, CString}, panic::{catch_unwind, AssertUnwindSafe}, ptr};

type Handle = *mut c_void;

// Layout follows NDK android/native_activity.h; opaque JNI/Android objects are
// never dereferenced. NativeActivity callbacks are delivered on the main thread.
#[repr(C)]
pub(crate) struct NativeActivity {
    callbacks: *mut NativeActivityCallbacks,
    vm: Handle, env: Handle, clazz: Handle,
    internal_data_path: *const c_char, external_data_path: *const c_char,
    sdk_version: i32, instance: Handle, asset_manager: Handle, obb_path: *const c_char,
}
type ActivityCallback = Option<unsafe extern "C" fn(*mut NativeActivity)>;
type WindowCallback = Option<unsafe extern "C" fn(*mut NativeActivity, Handle)>;
#[repr(C)]
struct NativeActivityCallbacks {
    on_start: ActivityCallback,
    on_resume: ActivityCallback,
    on_save_instance_state: Option<unsafe extern "C" fn(*mut NativeActivity, *mut usize) -> Handle>,
    on_pause: ActivityCallback,
    on_stop: ActivityCallback,
    on_destroy: ActivityCallback,
    on_window_focus_changed: Option<unsafe extern "C" fn(*mut NativeActivity, i32)>,
    on_native_window_created: WindowCallback,
    on_native_window_resized: WindowCallback,
    on_native_window_redraw_needed: WindowCallback,
    on_native_window_destroyed: WindowCallback,
    on_input_queue_created: WindowCallback,
    on_input_queue_destroyed: WindowCallback,
    on_content_rect_changed: Option<unsafe extern "C" fn(*mut NativeActivity, *const c_void)>,
    on_configuration_changed: ActivityCallback,
    on_low_memory: ActivityCallback,
}

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_getWidth(window: Handle) -> i32;
    fn ANativeWindow_getHeight(window: Handle) -> i32;
    fn ANativeWindow_setBuffersGeometry(window: Handle, width: i32, height: i32, format: i32) -> i32;
}
#[link(name = "log")]
extern "C" { fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32; }
#[link(name = "EGL")]
extern "C" {
    fn eglGetDisplay(display: Handle) -> Handle;
    fn eglInitialize(display: Handle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(display: Handle, attrs: *const i32, config: *mut Handle, size: i32, count: *mut i32) -> u32;
    fn eglGetConfigAttrib(display: Handle, config: Handle, attribute: i32, value: *mut i32) -> u32;
    fn eglCreateWindowSurface(display: Handle, config: Handle, window: Handle, attrs: *const i32) -> Handle;
    fn eglCreateContext(display: Handle, config: Handle, share: Handle, attrs: *const i32) -> Handle;
    fn eglMakeCurrent(display: Handle, draw: Handle, read: Handle, context: Handle) -> u32;
    fn eglSwapBuffers(display: Handle, surface: Handle) -> u32;
    fn eglSwapInterval(display: Handle, interval: i32) -> u32;
    fn eglDestroyContext(display: Handle, context: Handle) -> u32;
    fn eglDestroySurface(display: Handle, surface: Handle) -> u32;
    fn eglTerminate(display: Handle) -> u32;
    fn eglGetError() -> i32;
    fn eglQueryString(display: Handle, name: i32) -> *const c_char;
}
const EGL_NONE: i32 = 0x3038;
fn log(message: &str) {
    let Ok(text) = CString::new(message) else { return };
    // SAFETY: both pointers are NUL-terminated and live for the duration of the call.
    unsafe { __android_log_write(4, b"ProtonSmoke\0".as_ptr().cast(), text.as_ptr()); }
}
fn checked(ok: bool, operation: &str) -> Result<(), String> {
    if ok { Ok(()) } else {
        // SAFETY: eglGetError has no preconditions.
        Err(format!("{operation} failed (EGL 0x{:x})", unsafe { eglGetError() }))
    }
}

/// Log the actual EGL and GLES identity exposed by this diagnostic context.
/// This helps collect device evidence; it does not describe another launcher's
/// EGL provider or establish desktop OpenGL compatibility.
fn log_graphics_identity(display: Handle) {
    // SAFETY: EGL is initialized and the GLES context is current before this is
    // called. The queried strings are provider-owned NUL-terminated values.
    unsafe {
        for (name, label) in [(0x3053, "EGL vendor"), (0x3054, "EGL version")] {
            let value = eglQueryString(display, name);
            let value = if value.is_null() { "<unavailable>".into() }
                else { CStr::from_ptr(value).to_string_lossy().into_owned() };
            log(&format!("{label}: {value}"));
        }
        for (name, label) in [
            (0x1f00, "GL vendor"),
            (0x1f01, "GL renderer"),
            (0x1f02, "GL version"),
            (0x8b8c, "GLSL version"),
        ] {
            let value = gles::glGetString(name);
            let value = if value.is_null() { "<unavailable>".into() }
                else { CStr::from_ptr(value.cast()).to_string_lossy().into_owned() };
            log(&format!("{label}: {value}"));
        }
    }
}

/// Owns EGL handles on the NativeActivity main thread.
struct Egl { display: Handle, surface: Handle, context: Handle }
impl Egl {
    unsafe fn new(window: Handle) -> Result<Self, String> {
        // SAFETY: caller supplies Android's live NativeWindow from its callback.
        // Attribute arrays are EGL_NONE-terminated and outputs point to locals.
        unsafe {
            let display = eglGetDisplay(ptr::null_mut());
            if display.is_null() { return Err("eglGetDisplay returned null".into()); }
            let mut egl = Self { display, surface: ptr::null_mut(), context: ptr::null_mut() };
            checked(eglInitialize(display, ptr::null_mut(), ptr::null_mut()) != 0, "eglInitialize")?;
            checked(eglBindAPI(0x30A0) != 0, "eglBindAPI")?;
            let attrs = [0x3033, 0x0004, 0x3040, 0x0004, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3025, 16, EGL_NONE];
            let fallback = [0x3033, 0x0004, 0x3040, 0x0004, 0x3024, 5, 0x3023, 6, 0x3022, 5, 0x3025, 16, EGL_NONE];
            let mut config = ptr::null_mut(); let mut count = 0;
            checked(eglChooseConfig(display, attrs.as_ptr(), &mut config, 1, &mut count) != 0, "eglChooseConfig")?;
            if count == 0 {
                checked(eglChooseConfig(display, fallback.as_ptr(), &mut config, 1, &mut count) != 0, "eglChooseConfig RGB565")?;
            }
            if count == 0 { return Err("no GLES2 window config with a depth buffer".into()); }
            let mut format = 0;
            checked(eglGetConfigAttrib(display, config, 0x302E, &mut format) != 0, "eglGetConfigAttrib")?;
            if ANativeWindow_setBuffersGeometry(window, 0, 0, format) != 0 { return Err("ANativeWindow_setBuffersGeometry failed".into()); }
            egl.surface = eglCreateWindowSurface(display, config, window, ptr::null());
            checked(!egl.surface.is_null(), "eglCreateWindowSurface")?;
            egl.context = eglCreateContext(display, config, ptr::null_mut(), [0x3098, 2, EGL_NONE].as_ptr());
            checked(!egl.context.is_null(), "eglCreateContext")?;
            egl.make_current()?;
            let _ = eglSwapInterval(display, 1);
            Ok(egl)
        }
    }
    fn make_current(&self) -> Result<(), String> {
        // SAFETY: handles belong to this live EGL object on its owning thread.
        unsafe { checked(eglMakeCurrent(self.display, self.surface, self.surface, self.context) != 0, "eglMakeCurrent") }
    }
}
impl Drop for Egl {
    fn drop(&mut self) {
        // SAFETY: handles are either null or owned by this object; callbacks and
        // destruction run on the same thread. Unbind before deleting EGL objects.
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
struct Render {
    // Options allow explicit deletion while EGL is current, before Egl::drop.
    scene: Option<WorldRenderer>, atlas: Option<AtlasTexture>,
    world: ChunkWorld, gl: Gl, egl: Egl, window: Handle,
}
impl Render {
    unsafe fn new(window: Handle) -> Result<Self, String> {
        // SAFETY: Android supplies a live window valid until its destroyed callback.
        let egl = unsafe { Egl::new(window)? };
        log_graphics_identity(egl.display);
        let gl = gles::table();
        let layout = AtlasLayout::new(4, 1, 1, 1)?;
        let pixels = [242,144,71,255, 70,186,119,255, 92,167,226,255, 224,199,90,255];
        // SAFETY: EGL context is current, GL table refers to Android GLES2, and
        // default unpack state reads the tightly packed, live RGBA byte array.
        let atlas = unsafe { AtlasTexture::new(&gl, layout, &pixels)? };
        let mut world = ChunkWorld::new();
        let mut chunk = Chunk::new();
        for (x,y,block) in [(0,0,1), (1,0,2), (0,1,3), (1,1,4)] { chunk.set(x,y,0,block); }
        world.insert(ChunkPos { x:0, y:0, z:0 }, chunk);
        // SAFETY: the same live context and GL table own all GPU objects.
        let mut scene = match unsafe { WorldRenderer::new(&gl, &world, layout) } {
            Ok(scene) => scene,
            Err(error) => { unsafe { atlas.destroy(&gl); } return Err(error); }
        };
        // SAFETY: context is current and block IDs 1..=4 select valid tiles.
        if let Err(error) = unsafe { scene.sync(&gl, &world, 1, |block, _| u32::from(block - 1)) } {
            // SAFETY: newly-created objects still belong to the current context.
            unsafe { scene.destroy(&gl); atlas.destroy(&gl); }
            return Err(error);
        }
        Ok(Self { scene: Some(scene), atlas: Some(atlas), world, gl, egl, window })
    }
    fn draw(&self) -> Result<(), String> {
        self.egl.make_current()?;
        // SAFETY: Android guarantees window validity until onNativeWindowDestroyed;
        // EGL is current on this thread and functions use the declared GLES ABI.
        unsafe {
            let width = ANativeWindow_getWidth(self.window);
            let height = ANativeWindow_getHeight(self.window);
            if width <= 0 || height <= 0 { return Err("native window has zero size".into()); }
            gles::glViewport(0, 0, width, height);
            gles::glClearColor(0.04, 0.07, 0.12, 1.0);
            gles::glEnable(0x0B71); // GL_DEPTH_TEST
            gles::glClear(0x4000 | 0x0100); // color and depth
            let aspect = width as f32 / height as f32;
            let sx = 0.42 / aspect.max(1.0);
            let sy = 0.42 * aspect.min(1.0);
            let mvp = [sx, sy*0.50, 0.1, 0., 0., sy, -0.1, 0., -sx, sy*0.50, 0.1, 0., 0., -sy, 0., 1.];
            let scene = self.scene.as_ref().ok_or("missing scene")?;
            let atlas = self.atlas.as_ref().ok_or("missing atlas")?;
            let stats = scene.draw(&self.gl, &self.world, atlas, ChunkPos { x:0, y:0, z:0 }, &mvp)?;
            if stats.drawn != 1 { return Err(format!("scene not drawn: {stats:?}")); }
            let error = (self.gl.get_error)();
            if error != 0 { return Err(format!("GL draw error 0x{error:x}")); }
            checked(eglSwapBuffers(self.egl.display, self.egl.surface) != 0, "eglSwapBuffers")?;
        }
        Ok(())
    }
}
impl Drop for Render {
    fn drop(&mut self) {
        // If the context has been lost, abandon GL names instead of deleting them
        // without a current context. EGL teardown still runs afterward.
        if self.egl.make_current().is_ok() {
            // SAFETY: the original owning context is current on the callback
            // thread; no other code uses these objects.
            unsafe {
                if let Some(scene) = self.scene.take() { scene.destroy(&self.gl); }
                if let Some(atlas) = self.atlas.take() { atlas.destroy(&self.gl); }
            }
        }
    }
}
#[derive(Default)]
struct State { render: Option<Render> }
fn guarded(f: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(f)).is_err() { log("panic caught in NativeActivity callback"); }
}
// SAFETY: all callbacks are called by Android with a valid activity on its main
// thread. `instance` is initialized once in onCreate and freed in onDestroy.
unsafe fn state<'a>(activity: *mut NativeActivity) -> Option<&'a mut State> {
    // SAFETY: caller guarantees Android's activity and exclusive main-thread use.
    unsafe { activity.as_mut()?.instance.cast::<State>().as_mut() }
}
unsafe extern "C" fn window_created(activity: *mut NativeActivity, window: Handle) {
    guarded(|| {
        // SAFETY: callback contract guarantees activity/window validity.
        unsafe {
            let Some(state) = state(activity) else { return };
            state.render = None;
            match Render::new(window) {
                Ok(render) => { if let Err(e) = render.draw() { log(&e); } else { log("rendered test scene"); } state.render = Some(render); }
                Err(e) => log(&format!("initialization failed: {e}")),
            }
        }
    });
}
unsafe extern "C" fn window_redraw(activity: *mut NativeActivity, _window: Handle) {
    guarded(|| {
        // SAFETY: Android calls on the same thread with the initialized activity.
        unsafe { if let Some(render) = state(activity).and_then(|s| s.render.as_ref()) { if let Err(e) = render.draw() { log(&format!("redraw failed: {e}")); } } }
    });
}
unsafe extern "C" fn window_destroyed(activity: *mut NativeActivity, _window: Handle) {
    guarded(|| {
        // SAFETY: Android calls before the NativeWindow becomes invalid.
        unsafe { if let Some(state) = state(activity) { state.render = None; } }
    });
}
unsafe extern "C" fn destroyed(activity: *mut NativeActivity) {
    guarded(|| {
        // SAFETY: instance was created by Box::into_raw below and is freed once;
        // Android invokes onDestroy on the same thread, after window teardown.
        unsafe {
            if let Some(activity) = activity.as_mut() {
                let instance = std::mem::replace(&mut activity.instance, ptr::null_mut());
                if !instance.is_null() { drop(Box::from_raw(instance.cast::<State>())); }
            }
        }
    });
}
/// NativeActivity entry point called by Android.
///
/// # Safety
/// `activity` must be the live Android-provided activity whose callback table is
/// writable on the main thread. Android owns saved state, which is ignored.
#[no_mangle]
pub unsafe extern "C" fn ANativeActivity_onCreate(activity: *mut NativeActivity, _saved: Handle, _saved_size: usize) {
    guarded(|| {
        // SAFETY: Android guarantees a live activity and writable callback table.
        unsafe {
            let Some(activity) = activity.as_mut() else { return };
            let Some(callbacks) = activity.callbacks.as_mut() else { return };
            activity.instance = Box::into_raw(Box::new(State::default())).cast();
            callbacks.on_native_window_created = Some(window_created);
            callbacks.on_native_window_resized = Some(window_redraw);
            callbacks.on_native_window_redraw_needed = Some(window_redraw);
            callbacks.on_native_window_destroyed = Some(window_destroyed);
            callbacks.on_destroy = Some(destroyed);
            log("NativeActivity created; waiting for a window");
        }
    });
}
