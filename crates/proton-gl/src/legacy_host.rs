//! Explicit host bridge from the experimental legacy ABI to the GLES backend.
//!
//! This is not automatic EGL or Zalith integration. A host must call these APIs
//! on the correct thread as it creates, switches and destroys EGL contexts; it
//! must manage and restore GL state, bind a suitable VAO, and select textures.
//! The implementation is deliberately limited to unlit single-texture drawing.
use crate::{legacy::LegacyRenderer, Gl};
use proton_renderer::{immediate::{DrawMode, Vertex}, legacy_ffi};
use std::{cell::UnsafeCell, ffi::c_void, marker::PhantomData, rc::Rc};

struct DrawState { gl: Gl, renderer: Option<LegacyRenderer>, texture: Option<u32>, last_error: Option<String> }

unsafe extern "system" fn draw_callback(mode: u32, vertices: *const Vertex, count: u32, user: *mut c_void) -> i32 {
    if user.is_null() || vertices.is_null() || count > 65_536 * 6 { return 0; }
    let mode = match mode { 0 => DrawMode::Points, 1 => DrawMode::Lines, 4 => DrawMode::Triangles, _ => return 0 };
    // SAFETY: bind passes a stable boxed DrawState which outlives unbind, and
    // the experimental FFI provides count valid vertices for this call only.
    let state = unsafe { &mut *user.cast::<DrawState>() };
    let vertices = unsafe { std::slice::from_raw_parts(vertices, count as usize) };
    let Some(renderer) = state.renderer.as_mut() else { return 0; };
    // Never allow a Rust panic to unwind through the extern callback. A host
    // providing foreign GL entry points must itself obey the same rule.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: the host contract keeps the original context current and
        // ensures exclusive ownership of the GL state and resources.
        unsafe { renderer.draw_vertices(&state.gl, mode, vertices, state.texture) }
    }));
    match result {
        Ok(Ok(())) => 1,
        Ok(Err(error)) => { state.last_error = Some(error); 0 },
        Err(_) => { state.last_error = Some("panic in experimental GLES draw callback".into()); 0 },
    }
}

/// Thread-affine host for one explicitly managed legacy/EGL context pair.
/// Not `Send` or `Sync`. Drop unbinds and frees the CPU state, but cannot
/// safely delete GPU names without a guaranteed current context: call
/// `destroy` explicitly on the owning context to avoid leaking those names.
pub struct LegacyHost { state: Option<Box<UnsafeCell<DrawState>>>, id: Option<u64>, bound: bool, not_send: PhantomData<Rc<()>> }

impl LegacyHost {
    /// Create a pipeline and a separate CPU legacy state object. `max_vertices`
    /// limits each begin/end sequence and must be in 1..=65536.
    ///
    /// # Safety
    /// The supplied table must match the live GLES context current on this
    /// thread. Clear pending GL errors first. The host must keep this same
    /// context/table alive through `destroy`, own all affected GL state and use
    /// a suitable VAO on GLES 3. GL entry points must not unwind or re-enter the
    /// host callback. A host is responsible for actual EGL context lifecycle.
    pub unsafe fn new(gl: &Gl, max_vertices: u32) -> Result<Self, String> {
        if !(1..=65_536).contains(&max_vertices) { return Err("invalid legacy vertex limit".into()); }
        // SAFETY: caller guarantees current context, function table and state.
        let renderer = unsafe { LegacyRenderer::new(gl) }?;
        let id = legacy_ffi::proton_legacy_create(max_vertices);
        if id == 0 {
            // SAFETY: same current context; object has not escaped.
            unsafe { renderer.destroy(gl) };
            return Err("could not create legacy CPU state".into());
        }
        Ok(Self { state: Some(Box::new(UnsafeCell::new(DrawState { gl: gl.clone(), renderer: Some(renderer), texture: None, last_error: None }))), id: Some(id), bound: false, not_send: PhantomData })
    }

    /// Select the host-owned GLES texture for subsequent draws; `None` disables
    /// texturing. This is not an implementation of desktop texture state.
    /// The name must belong to the host context and stay valid through drawing.
    /// Unbind first so callback data is never mutably accessed while in use.
    pub fn set_texture(&mut self, texture: Option<u32>) -> Result<(), String> {
        if self.bound { return Err("unbind before changing texture".into()); }
        if texture == Some(0) { return Err("texture name zero is not a texture".into()); }
        self.state.as_mut().ok_or("legacy host already destroyed")?.get_mut().texture = texture;
        Ok(())
    }

    /// Bind legacy state to this thread after making the matching EGL context
    /// current. Call `unbind` before switching or destroying that EGL context.
    ///
    /// # Safety
    /// The creating GLES context must be current; its renderer, table and
    /// selected texture must be valid. The host must exclusively manage all GL
    /// state changed by LegacyRenderer and must not call the raw legacy bind or
    /// unbind functions separately, including from GL callbacks.
    pub unsafe fn bind(&mut self) -> Result<(), String> {
        if self.bound { return Err("legacy host already bound".into()); }
        let id = self.id.ok_or("legacy host destroyed")?;
        let state = self.state.as_ref().ok_or("legacy host destroyed")?;
        // SAFETY: the stable UnsafeCell allocation outlives binding, no other
        // references to the contained state are used while bound, and the host
        // upholds the synchronous, thread-affine callback contract.
        let result = unsafe { legacy_ffi::proton_legacy_bind(id, Some(draw_callback), state.get().cast()) };
        if result == 0 { return Err("could not bind legacy host".into()); }
        self.bound = true;
        Ok(())
    }

    /// Unbind on the same thread before changing EGL contexts.
    pub fn unbind(&mut self) -> Result<(), String> {
        if !self.bound { return Err("legacy host is not bound".into()); }
        if legacy_ffi::proton_legacy_unbind() == 0 { return Err("could not unbind legacy host".into()); }
        self.bound = false;
        Ok(())
    }

    /// Retrieve and clear the most recent backend draw error after unbinding.
    /// The GL shim also records an error for a failed callback.
    pub fn take_draw_error(&mut self) -> Result<Option<String>, String> {
        if self.bound { return Err("unbind before accessing callback data".into()); }
        Ok(self.state.as_mut().ok_or("legacy host already destroyed")?.get_mut().last_error.take())
    }

    /// Unbind, release CPU state, and delete the owned GPU program and buffer.
    ///
    /// # Safety
    /// The creating GLES context and its matching table must be current on this
    /// thread, with no concurrent or reentrant calls and no external deletion of
    /// its GPU names. This changes the current GLES program to zero.
    pub unsafe fn destroy(mut self) -> Result<(), String> {
        if self.bound { self.unbind()?; }
        let id = self.id.ok_or("legacy host already destroyed")?;
        if legacy_ffi::proton_legacy_destroy(id) == 0 { return Err("could not destroy legacy CPU state".into()); }
        self.id = None;
        let mut cell = self.state.take().ok_or("legacy host already destroyed")?;
        let state = cell.get_mut();
        let renderer = state.renderer.take().ok_or("legacy pipeline missing")?;
        // SAFETY: caller guarantees the original current context and ownership.
        unsafe { renderer.destroy(&state.gl) };
        Ok(())
    }
}
impl Drop for LegacyHost {
    fn drop(&mut self) {
        if self.bound && legacy_ffi::proton_legacy_unbind() == 0 {
            // If the host violated the no-reentrancy/raw-unbind contract, keep
            // callback data alive rather than leave a dangling FFI pointer.
            if let Some(state) = self.state.take() { std::mem::forget(state); }
            return;
        }
        if let Some(id) = self.id.take() { legacy_ffi::proton_legacy_destroy(id); }
        // GPU names are intentionally not deleted without a current context.
    }
}
