//! GLES backend for experimental legacy batches, for an explicitly managed host.
//!
//! This only handles unlit vertex colors and one optional 2D texture, using
//! clip-space positions already computed by `proton-compat`. It restores the
//! program, buffer/texture bindings, and attribute 0–2 descriptors, but does not
//! implement fixed-function OpenGL, integrate with EGL lifecycle, or make
//! Minecraft compatible. The caller owns context state and remains responsible
//! for viewport, depth, blending, culling, VAO binding and other GL state.
use crate::{compile, info_log, Gl, ARRAY_BUFFER, FLOAT, FRAGMENT_SHADER, LINK_STATUS, VERTEX_SHADER};
use proton_renderer::immediate::{Batch, DrawMode, Vertex};
use std::{ffi::c_void, mem};

const STREAM_DRAW: u32 = 0x88e0;
const VERTEX_ATTRIB_ARRAY_ENABLED: u32 = 0x8622;
const VERTEX_ATTRIB_ARRAY_SIZE: u32 = 0x8623;
const VERTEX_ATTRIB_ARRAY_STRIDE: u32 = 0x8624;
const VERTEX_ATTRIB_ARRAY_TYPE: u32 = 0x8625;
const VERTEX_ATTRIB_ARRAY_NORMALIZED: u32 = 0x886a;
const VERTEX_ATTRIB_ARRAY_POINTER: u32 = 0x8645;
const VERTEX_ATTRIB_ARRAY_BUFFER_BINDING: u32 = 0x889f;
const VERTEX: &[u8] = b"attribute vec4 position; attribute vec4 color; attribute vec4 texcoord; varying vec4 v_color; varying vec4 v_texcoord; void main() { gl_Position = position; v_color = color; v_texcoord = texcoord; }\0";
const FRAGMENT: &[u8] = b"precision mediump float; uniform sampler2D image; uniform int use_texture; varying vec4 v_color; varying vec4 v_texcoord; void main() { if (use_texture != 0) { gl_FragColor = v_color * texture2DProj(image, v_texcoord); } else { gl_FragColor = v_color; } }\0";

/// Owns a program and streaming buffer in one GLES context. Dropping without
/// `destroy` leaks them until context destruction, because no current context
/// can be assumed in `Drop`.
pub struct LegacyRenderer { program: u32, buffer: u32, sampler: i32, use_texture: i32 }

fn draw_parameters(mode: DrawMode, count: usize) -> Result<(u32, i32, isize), String> {
    let count_i32 = i32::try_from(count).map_err(|_| "legacy vertex count exceeds GLES limit")?;
    let bytes = count.checked_mul(mem::size_of::<Vertex>()).and_then(|n| isize::try_from(n).ok()).ok_or("legacy vertex buffer is too large")?;
    let mode = match mode { DrawMode::Points => 0, DrawMode::Lines => 1, DrawMode::Triangles => 4 };
    Ok((mode, count_i32, bytes))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VertexAttribState {
    enabled: i32,
    size: i32,
    kind: i32,
    normalized: i32,
    stride: i32,
    buffer: i32,
    pointer: *mut c_void,
}
impl VertexAttribState {
    const EMPTY: Self = Self {
        enabled: 0, size: 0, kind: 0, normalized: 0, stride: 0, buffer: 0,
        pointer: std::ptr::null_mut(),
    };
}

unsafe fn capture_vertex_attrib(gl: &Gl, index: u32) -> VertexAttribState {
    let mut state = VertexAttribState::EMPTY;
    // SAFETY: caller guarantees a current GLES2+ context and an attribute index
    // in the guaranteed minimum range 0..3.
    unsafe {
        (gl.get_vertex_attrib_iv)(index, VERTEX_ATTRIB_ARRAY_ENABLED, &mut state.enabled);
        (gl.get_vertex_attrib_iv)(index, VERTEX_ATTRIB_ARRAY_SIZE, &mut state.size);
        (gl.get_vertex_attrib_iv)(index, VERTEX_ATTRIB_ARRAY_TYPE, &mut state.kind);
        (gl.get_vertex_attrib_iv)(index, VERTEX_ATTRIB_ARRAY_NORMALIZED, &mut state.normalized);
        (gl.get_vertex_attrib_iv)(index, VERTEX_ATTRIB_ARRAY_STRIDE, &mut state.stride);
        (gl.get_vertex_attrib_iv)(index, VERTEX_ATTRIB_ARRAY_BUFFER_BINDING, &mut state.buffer);
        (gl.get_vertex_attrib_pointer_v)(index, VERTEX_ATTRIB_ARRAY_POINTER, &mut state.pointer);
    }
    state
}

unsafe fn restore_vertex_attrib(gl: &Gl, index: u32, state: VertexAttribState) {
    // SAFETY: state was read from this current context and its buffer name and
    // pointer describe the original attribute array binding.
    unsafe {
        (gl.bind_buffer)(ARRAY_BUFFER, state.buffer as u32);
        (gl.vertex_attrib_pointer)(index, state.size, state.kind as u32, state.normalized as u8, state.stride, state.pointer as *const c_void);
        if state.enabled != 0 { (gl.enable_vertex_attrib_array)(index); }
        else { (gl.disable_vertex_attrib_array)(index); }
    }
}

impl LegacyRenderer {
    /// Compile a reusable program and allocate a streaming vertex buffer.
    ///
    /// # Safety
    /// `gl` must contain valid entry points for a live GLES 2+ context current on
    /// this thread. Clear pre-existing GL errors first. Use this same context and
    /// table for all later draws and destruction; do not mutate the names outside
    /// this object. The host must configure a suitable VAO on GLES 3.
    pub unsafe fn new(gl: &Gl) -> Result<Self, String> {
        // SAFETY: caller supplies a current context and matching entry points.
        // Temporary names are deleted on all detected failures.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before legacy pipeline creation".into()); }
            let program = (gl.create_program)();
            if program == 0 { return Err("could not create legacy program".into()); }
            let vertex = match compile(gl, VERTEX_SHADER, VERTEX) { Ok(v) => v, Err(e) => { (gl.delete_program)(program); return Err(e); } };
            let fragment = match compile(gl, FRAGMENT_SHADER, FRAGMENT) { Ok(v) => v, Err(e) => { (gl.delete_shader)(vertex); (gl.delete_program)(program); return Err(e); } };
            (gl.attach_shader)(program, vertex); (gl.attach_shader)(program, fragment);
            (gl.bind_attrib_location)(program, 0, b"position\0".as_ptr().cast());
            (gl.bind_attrib_location)(program, 1, b"color\0".as_ptr().cast());
            (gl.bind_attrib_location)(program, 2, b"texcoord\0".as_ptr().cast());
            (gl.link_program)(program);
            let mut linked = 0; (gl.get_program_iv)(program, LINK_STATUS, &mut linked);
            let log = if linked == 0 { Some(info_log(gl, program, false)) } else { None };
            (gl.detach_shader)(program, vertex); (gl.detach_shader)(program, fragment);
            (gl.delete_shader)(vertex); (gl.delete_shader)(fragment);
            if let Some(log) = log { (gl.delete_program)(program); return Err(format!("legacy program link failed: {log}")); }
            let sampler = (gl.get_uniform_location)(program, b"image\0".as_ptr().cast());
            let use_texture = (gl.get_uniform_location)(program, b"use_texture\0".as_ptr().cast());
            let mut buffer = 0; (gl.gen_buffers)(1, &mut buffer);
            let error = (gl.get_error)();
            if sampler < 0 || use_texture < 0 || buffer == 0 || error != 0 {
                if buffer != 0 { (gl.delete_buffers)(1, &buffer); }
                (gl.delete_program)(program);
                return Err(format!("legacy pipeline setup failed (GL error 0x{error:x})"));
            }
            Ok(Self { program, buffer, sampler, use_texture })
        }
    }

    /// Stream and draw vertices. `texture` is the host-owned GLES texture name;
    /// `None` uses vertex color alone. Output follows the caller's existing
    /// viewport, framebuffer and raster state. It restores program, array-buffer,
    /// texture, and vertex attribute 0–2 state. On GLES 3, it still requires a
    /// host-dedicated VAO; it does not bind or restore the VAO itself.
    ///
    /// # Safety
    /// The creating GLES context and matching table must be current and the
    /// program/buffer must not be externally mutated. The host must bind a
    /// dedicated VAO on GLES 3 before drawing. Other GL state (including the
    /// active VAO, viewport, framebuffer, and raster state) remains host-owned.
    /// Any supplied texture name must be valid, complete,
    /// and owned by that context. The host must clear existing GL errors first.
    pub unsafe fn draw_vertices(&mut self, gl: &Gl, mode: DrawMode, vertices: &[Vertex], texture: Option<u32>) -> Result<(), String> {
        let (mode, count, bytes) = draw_parameters(mode, vertices.len())?;
        if texture == Some(0) { return Err("texture name zero is not a texture".into()); }
        if vertices.is_empty() { return Ok(()); }
        // SAFETY: the caller guarantees context, texture and state ownership.
        // BufferData copies the valid slice before returning, and attribute
        // pointers are offsets into the newly bound buffer, not CPU pointers.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before legacy draw".into()); }
            let mut old_program = 0; let mut old_buffer = 0;
            (gl.get_integer_v)(0x8b8d, &mut old_program); // CURRENT_PROGRAM
            (gl.get_integer_v)(0x8894, &mut old_buffer); // ARRAY_BUFFER_BINDING
            let mut old_active = 0; let mut old_texture = 0;
            if texture.is_some() {
                (gl.get_integer_v)(0x84e0, &mut old_active); // ACTIVE_TEXTURE
                (gl.active_texture)(0x84c0);
                (gl.get_integer_v)(0x8069, &mut old_texture); // TEXTURE_BINDING_2D
            }
            let old_attributes = [
                capture_vertex_attrib(gl, 0),
                capture_vertex_attrib(gl, 1),
                capture_vertex_attrib(gl, 2),
            ];
            let error = (gl.get_error)();
            if error != 0 {
                if texture.is_some() { (gl.active_texture)(old_active as u32); }
                return Err(format!("GL error saving legacy state: 0x{error:x}"));
            }
            (gl.bind_buffer)(ARRAY_BUFFER, self.buffer);
            (gl.buffer_data)(ARRAY_BUFFER, bytes, vertices.as_ptr().cast(), STREAM_DRAW);
            (gl.use_program)(self.program);
            for index in 0..3 { (gl.enable_vertex_attrib_array)(index); }
            let stride = mem::size_of::<Vertex>() as i32;
            (gl.vertex_attrib_pointer)(0, 4, FLOAT, 0, stride, std::ptr::null());
            (gl.vertex_attrib_pointer)(1, 4, FLOAT, 0, stride, (4 * mem::size_of::<f32>()) as *const c_void);
            (gl.vertex_attrib_pointer)(2, 4, FLOAT, 0, stride, (8 * mem::size_of::<f32>()) as *const c_void);
            (gl.uniform_1i)(self.sampler, 0);
            (gl.uniform_1i)(self.use_texture, i32::from(texture.is_some()));
            if let Some(texture) = texture { (gl.active_texture)(0x84c0); (gl.bind_texture)(0x0de1, texture); }
            (gl.draw_arrays)(mode, 0, count);
            let draw_error = (gl.get_error)();
            for (index, state) in old_attributes.into_iter().enumerate() {
                restore_vertex_attrib(gl, index as u32, state);
            }
            (gl.use_program)(old_program as u32);
            (gl.bind_buffer)(ARRAY_BUFFER, old_buffer as u32);
            if texture.is_some() {
                (gl.active_texture)(0x84c0);
                (gl.bind_texture)(0x0de1, old_texture as u32);
                (gl.active_texture)(old_active as u32);
            }
            let restore_error = (gl.get_error)();
            if draw_error != 0 { return Err(format!("GL error during legacy draw: 0x{draw_error:x}; restore error: 0x{restore_error:x}")); }
            if restore_error != 0 { return Err(format!("GL error restoring legacy state: 0x{restore_error:x}")); }
            Ok(())
        }
    }

    /// Draw a batch emitted by the experimental legacy command recorder.
    ///
    /// # Safety
    /// The same requirements as [`Self::draw_vertices`] apply.
    pub unsafe fn draw(&mut self, gl: &Gl, batch: &Batch, texture: Option<u32>) -> Result<(), String> {
        // SAFETY: caller accepts draw_vertices' context and state requirements.
        unsafe { self.draw_vertices(gl, batch.mode, &batch.vertices, texture) }
    }

    /// Delete this pipeline's program and buffer.
    ///
    /// # Safety
    /// The creating GLES context and matching table must be current, with no
    /// concurrent use and no external deletion of this pipeline's names.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: caller guarantees the owning context and exclusive ownership.
        unsafe { (gl.delete_buffers)(1, &self.buffer); (gl.delete_program)(self.program); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_modes_counts_and_sizes() {
        assert_eq!(draw_parameters(DrawMode::Triangles, 3), Ok((4, 3, (3 * mem::size_of::<Vertex>()) as isize)));
        assert_eq!(draw_parameters(DrawMode::Points, 0), Ok((0, 0, 0)));
        assert!(draw_parameters(DrawMode::Lines, usize::MAX).is_err());
    }
}
