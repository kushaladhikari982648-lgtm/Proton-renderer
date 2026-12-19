//! GLES 2-compatible opaque textured chunk path, using an RGBA8 tile atlas.
//!
//! The host supplies the atlas pixels and maps block IDs/faces to tiles. This
//! module does not load Minecraft assets or implement transparency or lighting.
use crate::{compile, info_log, Gl, ARRAY_BUFFER, FLOAT, FRAGMENT_SHADER, LINK_STATUS, STATIC_DRAW, TRIANGLES, VERTEX_SHADER};
use proton_core::mesh::Mesh;
use std::ffi::c_void;

const TEXTURE_2D: u32 = 0x0DE1;
const TEXTURE0: u32 = 0x84C0;
const RGBA: u32 = 0x1908;
const UNSIGNED_BYTE: u32 = 0x1401;
const VERTEX: &[u8] = b"attribute vec3 position; attribute vec2 texcoord; uniform mat4 mvp; varying vec2 v_uv; void main() { v_uv = texcoord; gl_Position = mvp * vec4(position, 1.0); }\0";
const FRAGMENT: &[u8] = b"precision mediump float; varying vec2 v_uv; uniform sampler2D atlas; void main() { gl_FragColor = texture2D(atlas, v_uv); }\0";

/// A uniformly divided atlas. Pixel rows and tile indices start at the bottom,
/// matching OpenGL texture coordinates; columns advance left to right.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AtlasLayout { width: u32, height: u32, tile_width: u32, tile_height: u32 }
impl AtlasLayout {
    pub fn new(width: u32, height: u32, tile_width: u32, tile_height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 || tile_width == 0 || tile_height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 || width % tile_width != 0 || height % tile_height != 0 {
            return Err("invalid atlas dimensions or tile size".into());
        }
        // Bound the tile count and RGBA byte size on all supported architectures.
        (width / tile_width).checked_mul(height / tile_height).ok_or("too many atlas tiles")?;
        (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).filter(|&n| n <= isize::MAX as usize).ok_or("atlas too large")?;
        Ok(Self { width, height, tile_width, tile_height })
    }
    fn byte_len(self) -> usize { self.width as usize * self.height as usize * 4 }
    /// Map a tile-local [0,1] UV to pixel centers to avoid crossing tile edges
    /// with nearest filtering. This intentionally does not support mipmaps.
    fn uv(self, tile: u32, uv: [f32; 2]) -> Result<[f32; 2], String> {
        let columns = self.width / self.tile_width;
        let rows = self.height / self.tile_height;
        if tile >= columns * rows { return Err(format!("atlas tile {tile} out of range")); }
        if !uv.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) { return Err("invalid tile UV".into()); }
        let x = (tile % columns) * self.tile_width;
        let y = (tile / columns) * self.tile_height;
        Ok([
            (x as f32 + 0.5 + uv[0] * (self.tile_width - 1) as f32) / self.width as f32,
            (y as f32 + 0.5 + uv[1] * (self.tile_height - 1) as f32) / self.height as f32,
        ])
    }
}

/// GPU texture owned by the creating context. Explicitly destroy before context
/// teardown; dropping without destroy leaks the texture until context destruction.
pub struct AtlasTexture { name: u32, layout: AtlasLayout }
impl AtlasTexture {
    /// Atlas dimensions and tile layout used by this texture.
    pub fn layout(&self) -> AtlasLayout { self.layout }
    /// Upload tightly packed bottom-to-top RGBA8 rows with nearest sampling and
    /// clamp-to-edge wrapping. No mipmaps are allocated.
    ///
    /// # Safety
    /// The correct live GLES context and matching function table must be current.
    /// The caller must clear GL errors and configure pixel unpack state for tightly
    /// packed CPU memory (including no bound pixel-unpack buffer on GLES 3).
    /// Do not mutate/delete the texture externally, and use this same context
    /// until destruction. GL texture-unit-zero binding is modified.
    pub unsafe fn new(gl: &Gl, layout: AtlasLayout, pixels: &[u8]) -> Result<Self, String> {
        if pixels.len() != layout.byte_len() { return Err("atlas pixel byte count does not match dimensions".into()); }
        // SAFETY: caller guarantees unpack state and current context; pixels is
        // exactly width*height*4 bytes and is alive during the synchronous upload.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before atlas creation".into()); }
            let mut name = 0;
            (gl.gen_textures)(1, &mut name);
            if name == 0 { return Err("could not create atlas texture".into()); }
            (gl.active_texture)(TEXTURE0);
            (gl.bind_texture)(TEXTURE_2D, name);
            (gl.tex_parameter_i)(TEXTURE_2D, 0x2801, 0x2600); // MIN_FILTER = NEAREST
            (gl.tex_parameter_i)(TEXTURE_2D, 0x2800, 0x2600); // MAG_FILTER = NEAREST
            (gl.tex_parameter_i)(TEXTURE_2D, 0x2802, 0x812F); // WRAP_S = CLAMP_TO_EDGE
            (gl.tex_parameter_i)(TEXTURE_2D, 0x2803, 0x812F); // WRAP_T = CLAMP_TO_EDGE
            (gl.tex_image_2d)(TEXTURE_2D, 0, RGBA as i32, layout.width as i32, layout.height as i32, 0, RGBA, UNSIGNED_BYTE, pixels.as_ptr().cast());
            let error = (gl.get_error)();
            if error != 0 { (gl.delete_textures)(1, &name); return Err(format!("GL error during atlas creation: 0x{error:x}")); }
            Ok(Self { name, layout })
        }
    }
    /// # Safety
    /// The original context and function table must be current on this thread;
    /// the texture must not have been deleted externally or used concurrently.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: caller guarantees the texture's context and exclusive ownership.
        unsafe { (gl.delete_textures)(1, &self.name); }
    }
}

fn expand(mesh: &Mesh, layout: AtlasLayout, mut tile_for_face: impl FnMut(u16, [i8; 3]) -> u32) -> Result<Vec<f32>, String> {
    let len = mesh.indices.len().checked_mul(5).ok_or("mesh too large")?;
    if mesh.indices.len() > i32::MAX as usize || len > isize::MAX as usize / 4 { return Err("mesh too large".into()); }
    let mut data = Vec::with_capacity(len);
    for &i in &mesh.indices {
        let vertex = mesh.vertices.get(i as usize).ok_or("mesh index out of bounds")?;
        let uv = layout.uv(tile_for_face(vertex.block, vertex.normal), vertex.uv)?;
        data.extend_from_slice(&vertex.position);
        data.extend_from_slice(&uv);
    }
    Ok(data)
}

/// Shared shader program for any number of textured chunk buffers.
/// Explicitly destroy it while its owning context is current.
pub struct TexturedPipeline { program: u32, mvp: i32, sampler: i32 }
impl TexturedPipeline {
    /// Compile the GLES 2 shader once. Existing GL errors must be cleared first.
    ///
    /// # Safety
    /// `gl` must be a valid function table for a live GLES context current on
    /// this thread. Use the same context and table until destruction and do not
    /// externally delete or mutate the program.
    pub unsafe fn new(gl: &Gl) -> Result<Self, String> {
        // SAFETY: caller guarantees a current context and valid entry points.
        // All created names are deleted on every detected failure path.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before pipeline creation".into()); }
            let program = (gl.create_program)();
            if program == 0 { return Err("could not create program".into()); }
            let vs = match compile(gl, VERTEX_SHADER, VERTEX) { Ok(s) => s, Err(e) => { (gl.delete_program)(program); return Err(e); } };
            let fs = match compile(gl, FRAGMENT_SHADER, FRAGMENT) { Ok(s) => s, Err(e) => { (gl.delete_shader)(vs); (gl.delete_program)(program); return Err(e); } };
            (gl.attach_shader)(program, vs); (gl.attach_shader)(program, fs);
            (gl.bind_attrib_location)(program, 0, b"position\0".as_ptr().cast());
            (gl.bind_attrib_location)(program, 1, b"texcoord\0".as_ptr().cast());
            (gl.link_program)(program);
            let mut linked = 0; (gl.get_program_iv)(program, LINK_STATUS, &mut linked);
            (gl.detach_shader)(program, vs); (gl.detach_shader)(program, fs);
            (gl.delete_shader)(vs); (gl.delete_shader)(fs);
            if linked == 0 { let log = info_log(gl, program, false); (gl.delete_program)(program); return Err(format!("program link failed: {log}")); }
            let mvp = (gl.get_uniform_location)(program, b"mvp\0".as_ptr().cast());
            let sampler = (gl.get_uniform_location)(program, b"atlas\0".as_ptr().cast());
            let error = (gl.get_error)();
            if error != 0 || mvp < 0 || sampler < 0 {
                (gl.delete_program)(program);
                return Err(format!("shader uniform query failed (GL error 0x{error:x})"));
            }
            Ok(Self { program, mvp, sampler })
        }
    }
    /// # Safety
    /// The owning context and table must be current on this thread. The program
    /// must not have been deleted externally or be in use by another thread.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: caller guarantees ownership and the correct current context.
        unsafe { (gl.delete_program)(self.program); }
    }
}

/// One uploaded mesh, drawable with a shared pipeline and matching atlas.
/// Explicitly destroy it while its owning context is current.
pub struct TexturedMesh { buffer: u32, count: i32, layout: AtlasLayout }
impl TexturedMesh {
    /// Upload a chunk using one tile for each `(block_id, face_normal)` pair.
    /// The mapping must be deterministic for every occurrence of the same face.
    /// Existing GL errors must be cleared before calling.
    ///
    /// # Safety
    /// The table must provide GLES functions for a live context current on this
    /// thread. Use the same context and table until destruction; do not mutate
    /// or delete the owned buffer externally.
    pub unsafe fn new(gl: &Gl, mesh: &Mesh, layout: AtlasLayout, tile_for_face: impl FnMut(u16, [i8; 3]) -> u32) -> Result<Self, String> {
        let data = expand(mesh, layout, tile_for_face)?;
        // SAFETY: caller guarantees the context and function table; the buffer
        // is deleted if creation or upload reports an error.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before textured mesh creation".into()); }
            let mut buffer = 0; (gl.gen_buffers)(1, &mut buffer);
            if buffer == 0 { return Err("could not create buffer".into()); }
            (gl.bind_buffer)(ARRAY_BUFFER, buffer);
            (gl.buffer_data)(ARRAY_BUFFER, (data.len() * 4) as isize, data.as_ptr().cast(), STATIC_DRAW);
            let error = (gl.get_error)();
            if error != 0 { (gl.delete_buffers)(1, &buffer); return Err(format!("GL error during textured mesh creation: 0x{error:x}")); }
            Ok(Self { buffer, count: mesh.indices.len() as i32, layout })
        }
    }
    /// Draw with the matching atlas and column-major MVP matrix. This modifies
    /// program, buffer, attributes 0/1, active texture unit and texture binding.
    /// The caller configures framebuffer, viewport, depth and culling state.
    ///
    /// # Safety
    /// All resources and the valid table must belong to the live context current
    /// on this thread, and must not be in use by another thread. Bind a VAO first
    /// on GLES 3. The caller must provide a complete target framebuffer.
    pub unsafe fn draw(&self, gl: &Gl, pipeline: &TexturedPipeline, atlas: &AtlasTexture, mvp: &[f32; 16]) -> Result<(), String> {
        if self.layout != atlas.layout { return Err("atlas layout does not match chunk".into()); }
        // SAFETY: caller guarantees same context, valid names and bound VAO where
        // required; interleaved positions and UVs cover all `count` vertices.
        unsafe {
            (gl.use_program)(pipeline.program);
            (gl.uniform_matrix_4fv)(pipeline.mvp, 1, 0, mvp.as_ptr());
            (gl.uniform_1i)(pipeline.sampler, 0);
            (gl.active_texture)(TEXTURE0); (gl.bind_texture)(TEXTURE_2D, atlas.name);
            (gl.bind_buffer)(ARRAY_BUFFER, self.buffer);
            (gl.enable_vertex_attrib_array)(0); (gl.enable_vertex_attrib_array)(1);
            (gl.vertex_attrib_pointer)(0, 3, FLOAT, 0, 20, std::ptr::null());
            (gl.vertex_attrib_pointer)(1, 2, FLOAT, 0, 20, 12usize as *const c_void);
            (gl.draw_arrays)(TRIANGLES, 0, self.count);
        }
        Ok(())
    }
    /// # Safety
    /// The owning context and table must be current on this thread; the buffer
    /// must not have been deleted externally or be in use by another thread.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: caller guarantees ownership and the correct current context.
        unsafe { (gl.delete_buffers)(1, &self.buffer); }
    }
}

/// Convenience wrapper for a single chunk; world rendering should instead share
/// one `TexturedPipeline` among `TexturedMesh` values.
pub struct TexturedChunk { pipeline: TexturedPipeline, mesh: TexturedMesh }
impl TexturedChunk {
    /// # Safety
    /// The context and table must satisfy the contracts of `TexturedPipeline::new`
    /// and `TexturedMesh::new`, and remain valid until `destroy`.
    pub unsafe fn new(gl: &Gl, mesh: &Mesh, layout: AtlasLayout, tile_for_face: impl FnMut(u16, [i8; 3]) -> u32) -> Result<Self, String> {
        // SAFETY: caller guarantees both constructors' context requirements.
        unsafe {
            let pipeline = TexturedPipeline::new(gl)?;
            match TexturedMesh::new(gl, mesh, layout, tile_for_face) {
                Ok(mesh) => Ok(Self { pipeline, mesh }),
                Err(error) => { pipeline.destroy(gl); Err(error) }
            }
        }
    }
    /// # Safety
    /// All resources must satisfy `TexturedMesh::draw`'s safety contract.
    pub unsafe fn draw(&self, gl: &Gl, atlas: &AtlasTexture, mvp: &[f32; 16]) -> Result<(), String> {
        // SAFETY: caller guarantees the draw contract for all owned resources.
        unsafe { self.mesh.draw(gl, &self.pipeline, atlas, mvp) }
    }
    /// # Safety
    /// The owning context and table must be current, and both owned resources
    /// must satisfy their respective destroy contracts.
    pub unsafe fn destroy(self, gl: &Gl) {
        // SAFETY: caller guarantees the current context and exclusive ownership.
        unsafe { self.mesh.destroy(gl); self.pipeline.destroy(gl); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proton_core::mesh::Chunk;
    #[test]
    fn atlas_validation_and_uvs() {
        assert!(AtlasLayout::new(0, 1, 1, 1).is_err());
        assert!(AtlasLayout::new(3, 2, 2, 1).is_err());
        assert!(AtlasLayout::new(u32::MAX, 1, 1, 1).is_err());
        let l = AtlasLayout::new(8, 4, 4, 4).unwrap();
        assert_eq!(l.uv(1, [0., 0.]).unwrap(), [4.5/8., 0.5/4.]);
        assert_eq!(l.uv(1, [1., 1.]).unwrap(), [7.5/8., 3.5/4.]);
        assert!(l.uv(2, [0., 0.]).is_err());
        assert!(l.uv(0, [f32::NAN, 0.]).is_err());
    }
    #[test]
    fn expanded_mesh_maps_tiles_and_validates_indices() {
        let mut c = Chunk::new(); c.set(1, 1, 1, 5);
        let mut m = c.mesh(|_,_,_| 0);
        let layout = AtlasLayout::new(2, 1, 1, 1).unwrap();
        let data = expand(&m, layout, |block, _| { assert_eq!(block, 5); 1 }).unwrap();
        assert_eq!(data.len(), m.indices.len() * 5);
        assert_eq!(&data[3..5], &[0.75, 0.5]);
        assert!(expand(&m, layout, |_,_| 2).is_err());
        m.indices.push(u32::MAX);
        assert!(expand(&m, layout, |_,_| 0).is_err());
    }
}
