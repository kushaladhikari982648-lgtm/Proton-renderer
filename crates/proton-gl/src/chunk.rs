//! Minimal opaque chunk draw path. Colors encode block IDs for debugging only.
use crate::{compile, info_log, Gl, ARRAY_BUFFER, FLOAT, FRAGMENT_SHADER, LINK_STATUS, STATIC_DRAW, TRIANGLES, VERTEX_SHADER};
use proton_core::mesh::Mesh;
use std::ffi::c_void;

const VERTEX: &[u8] = b"attribute vec3 position; attribute vec3 color; uniform mat4 mvp; varying vec3 v_color; void main() { v_color = color; gl_Position = mvp * vec4(position, 1.0); }\0";
const FRAGMENT: &[u8] = b"precision mediump float; varying vec3 v_color; void main() { gl_FragColor = vec4(v_color, 1.0); }\0";

/// Owns one uploaded chunk and shader program in the host's GLES context.
/// Call `destroy`; dropping without it leaks objects until context destruction.
pub struct ChunkRenderer { program: u32, buffer: u32, mvp: i32, count: i32 }

/// Expand indices to a simple interleaved position/debug-color stream. GLES2
/// therefore needs no 32-bit index extension. This is not a zero-copy path.
fn expand(mesh: &Mesh) -> Result<Vec<f32>, String> {
    let len = mesh.indices.len().checked_mul(6).ok_or("mesh too large")?;
    if mesh.indices.len() > i32::MAX as usize || len > isize::MAX as usize / 4 {
        return Err("mesh too large".into());
    }
    let mut data = Vec::with_capacity(len);
    for &index in &mesh.indices {
        let v = mesh.vertices.get(index as usize).ok_or("mesh index out of bounds")?;
        data.extend_from_slice(&v.position);
        // Stable, visibly different debug colors; not a Minecraft texture palette.
        let id = u32::from(v.block);
        data.extend_from_slice(&[
            0.25 + (id.wrapping_mul(73) % 192) as f32 / 255.0,
            0.25 + (id.wrapping_mul(151) % 192) as f32 / 255.0,
            0.25 + (id.wrapping_mul(211) % 192) as f32 / 255.0,
        ]);
    }
    Ok(data)
}

impl ChunkRenderer {
    /// Compile shaders and upload one mesh. Rejects invalid indices and reports
    /// GL upload errors. Existing GL errors must be cleared before calling.
    ///
    /// # Safety
    /// The table must contain valid GLES 2+ functions for a live context current
    /// on this thread. Use that same context and table for draw and destruction;
    /// do not externally delete or mutate the owned program or buffer.
    pub unsafe fn new(gl: &Gl, mesh: &Mesh) -> Result<Self, String> {
        let data = expand(mesh)?;
        // SAFETY: the caller guarantees valid entry points and a current context.
        // Every created object is released on detected failure.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before chunk creation".into()); }
            let program = (gl.create_program)();
            if program == 0 { return Err("could not create program".into()); }
            let vertex = match compile(gl, VERTEX_SHADER, VERTEX) {
                Ok(s) => s, Err(e) => { (gl.delete_program)(program); return Err(e); }
            };
            let fragment = match compile(gl, FRAGMENT_SHADER, FRAGMENT) {
                Ok(s) => s, Err(e) => { (gl.delete_shader)(vertex); (gl.delete_program)(program); return Err(e); }
            };
            (gl.attach_shader)(program, vertex);
            (gl.attach_shader)(program, fragment);
            (gl.bind_attrib_location)(program, 0, b"position\0".as_ptr().cast());
            (gl.bind_attrib_location)(program, 1, b"color\0".as_ptr().cast());
            (gl.link_program)(program);
            let mut linked = 0;
            (gl.get_program_iv)(program, LINK_STATUS, &mut linked);
            (gl.detach_shader)(program, vertex); (gl.detach_shader)(program, fragment);
            (gl.delete_shader)(vertex); (gl.delete_shader)(fragment);
            if linked == 0 {
                let log = info_log(gl, program, false);
                (gl.delete_program)(program);
                return Err(format!("program link failed: {log}"));
            }
            let mvp = (gl.get_uniform_location)(program, b"mvp\0".as_ptr().cast());
            if mvp < 0 { (gl.delete_program)(program); return Err("missing mvp uniform".into()); }
            let mut buffer = 0;
            (gl.gen_buffers)(1, &mut buffer);
            if buffer == 0 { (gl.delete_program)(program); return Err("could not create buffer".into()); }
            (gl.bind_buffer)(ARRAY_BUFFER, buffer);
            (gl.buffer_data)(ARRAY_BUFFER, (data.len() * 4) as isize, data.as_ptr().cast(), STATIC_DRAW);
            let error = (gl.get_error)();
            if error != 0 {
                (gl.delete_buffers)(1, &buffer); (gl.delete_program)(program);
                return Err(format!("GL error during chunk creation: 0x{error:x}"));
            }
            Ok(Self { program, buffer, mvp, count: mesh.indices.len() as i32 })
        }
    }

    /// Draw with a column-major model-view-projection matrix. Caller configures
    /// viewport, depth/cull state and framebuffer; attributes 0/1, program and
    /// buffer bindings are modified. No state restoration is performed.
    ///
    /// # Safety
    /// The original live context and valid table must be current on this thread.
    /// Objects must remain valid and exclusive to this renderer. For GLES 3 the
    /// caller must bind a valid VAO. The target framebuffer must be complete.
    pub unsafe fn draw(&self, gl: &Gl, mvp: &[f32; 16]) {
        // SAFETY: caller guarantees the context and objects; the interleaved
        // buffer contains `count` vertices and the attribute offsets fit each one.
        unsafe {
            (gl.use_program)(self.program);
            (gl.uniform_matrix_4fv)(self.mvp, 1, 0, mvp.as_ptr());
            (gl.bind_buffer)(ARRAY_BUFFER, self.buffer);
            (gl.enable_vertex_attrib_array)(0); (gl.enable_vertex_attrib_array)(1);
            (gl.vertex_attrib_pointer)(0, 3, FLOAT, 0, 24, std::ptr::null());
            (gl.vertex_attrib_pointer)(1, 3, FLOAT, 0, 24, 12usize as *const c_void);
            (gl.draw_arrays)(TRIANGLES, 0, self.count);
        }
    }

    /// # Safety
    /// The original live context and function table must be current on this
    /// thread; the objects must not have been deleted externally or used by
    /// another thread.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: the caller guarantees object ownership and a current context.
        unsafe { (gl.delete_buffers)(1, &self.buffer); (gl.delete_program)(self.program); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proton_core::mesh::Chunk;
    #[test]
    fn mesh_expansion_checks_indices_and_preserves_positions() {
        let mut chunk = Chunk::new(); chunk.set(1, 2, 3, 5);
        let mut mesh = chunk.mesh(|_,_,_| 0);
        let data = expand(&mesh).unwrap();
        assert_eq!(data.len(), mesh.indices.len() * 6);
        assert_eq!(&data[..3], &mesh.vertices[mesh.indices[0] as usize].position);
        mesh.indices.push(u32::MAX);
        assert_eq!(expand(&mesh), Err("mesh index out of bounds".into()));
    }
}
