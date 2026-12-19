//! Prototype world renderer: budgeted synchronous uploads and frustum culling.
//!
//! This connects `ChunkWorld` to a shared GLES shader/atlas, but is not a
//! Minecraft renderer or an asynchronous streaming system.
use crate::textured::{AtlasLayout, AtlasTexture, TexturedMesh, TexturedPipeline};
use crate::Gl;
use proton_core::culling::{Aabb, Frustum};
use proton_core::mesh::CHUNK_SIZE;
use proton_core::world::{ChunkPos, ChunkWorld, MeshBuild, WorldId};
use std::collections::HashMap;

struct CachedMesh { revision: u64, mesh: TexturedMesh }
/// A renderer attached to one world instance and one atlas layout. It owns a
/// shared program and per-chunk GPU buffers. Call `destroy` with its context
/// current; dropping without it leaks objects until context destruction.
pub struct WorldRenderer {
    world: WorldId,
    layout: AtlasLayout,
    pipeline: TexturedPipeline,
    meshes: HashMap<ChunkPos, CachedMesh>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncStats { pub uploaded: usize, pub pending: usize, pub removed: usize }
/// Outcome of submitting a completed CPU mesh to the GPU cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadResult { Uploaded, Stale }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawStats { pub drawn: usize, pub culled: usize, pub pending: usize, pub out_of_range: usize }

// Chunk-relative offsets within this range and their extent are exactly
// representable as f32. Larger offsets are skipped and counted, not rounded.
const MAX_EXACT_ORIGIN: i64 = 8_388_592;
fn relative_origin(pos: ChunkPos, origin: ChunkPos) -> Option<[f32; 3]> {
    let d = [i64::from(pos.x) - i64::from(origin.x), i64::from(pos.y) - i64::from(origin.y), i64::from(pos.z) - i64::from(origin.z)];
    let blocks = d.map(|v| v * CHUNK_SIZE as i64);
    if blocks.iter().any(|v| v.abs() > MAX_EXACT_ORIGIN) { return None; }
    Some(blocks.map(|v| v as f32))
}
fn translated(matrix: &[f32; 16], offset: [f32; 3]) -> Option<[f32; 16]> {
    let mut out = *matrix;
    for row in 0..4 {
        out[12 + row] = matrix[row] * offset[0] + matrix[4 + row] * offset[1] + matrix[8 + row] * offset[2] + matrix[12 + row];
    }
    out.iter().all(|v| v.is_finite()).then_some(out)
}

impl WorldRenderer {
    /// Attach to a particular world and create a reusable shader program.
    ///
    /// # Safety
    /// `gl` must be a valid GLES function table for a live context current on
    /// this thread. The same context/table must be used for all methods and
    /// resource destruction, and its GL errors must be cleared before creation.
    pub unsafe fn new(gl: &Gl, world: &ChunkWorld, layout: AtlasLayout) -> Result<Self, String> {
        // SAFETY: caller guarantees the shared pipeline's context contract.
        let pipeline = unsafe { TexturedPipeline::new(gl)? };
        Ok(Self { world: world.id(), layout, pipeline, meshes: HashMap::new() })
    }
    fn check_world(&self, world: &ChunkWorld) -> Result<(), String> {
        if self.world != world.id() { Err("renderer is attached to a different world".into()) } else { Ok(()) }
    }
    /// Remove unloaded buffers, then rebuild at most `upload_budget` changed
    /// chunks in stable coordinate order. Changes are detected independently of
    /// `ChunkWorld::take_dirty`, so multiple renderers can observe the world.
    /// On an error, already uploaded meshes remain usable; failed and unprocessed
    /// revisions remain pending and can be retried. Meshing and GL uploads run on
    /// the calling thread: the budget limits count, not time or driver stalls.
    ///
    /// `tile_for_face` must remain consistent between calls. If the block-to-tile
    /// mapping changes, call `invalidate` before the next synchronization.
    ///
    /// # Safety
    /// The owning live context/table must be current on this thread. No owned GL
    /// object may be externally modified, deleted or used concurrently. Clear GL
    /// errors before calling. A failed call may have changed GL bindings.
    pub unsafe fn sync(&mut self, gl: &Gl, world: &ChunkWorld, upload_budget: usize, mut tile_for_face: impl FnMut(u16, [i8; 3]) -> u32) -> Result<SyncStats, String> {
        self.check_world(world)?;
        let removed: Vec<_> = self.meshes.keys().copied().filter(|&pos| world.revision(pos).is_none()).collect();
        for pos in &removed {
            if let Some(cached) = self.meshes.remove(pos) {
                // SAFETY: caller guarantees the current context and ownership.
                unsafe { cached.mesh.destroy(gl); }
            }
        }
        let mut revisions: Vec<_> = world.revisions().collect();
        revisions.sort_unstable_by_key(|&(pos, _)| pos);
        let pending: Vec<_> = revisions.into_iter().filter(|(pos, revision)| self.meshes.get(pos).map(|m| m.revision) != Some(*revision)).collect();
        let mut uploaded = 0;
        for &(pos, revision) in pending.iter().take(upload_budget) {
            let mesh = world.mesh(pos).ok_or("chunk disappeared during synchronization")?;
            // SAFETY: caller guarantees the context and mapping contract.
            let gpu = unsafe { TexturedMesh::new(gl, &mesh, self.layout, &mut tile_for_face)? };
            if let Some(old) = self.meshes.insert(pos, CachedMesh { revision, mesh: gpu }) {
                // SAFETY: old buffer belongs to this renderer and current context.
                unsafe { old.mesh.destroy(gl); }
            }
            uploaded += 1;
        }
        Ok(SyncStats { uploaded, pending: pending.len() - uploaded, removed: removed.len() })
    }
    /// Upload a worker-produced mesh if its world and revision still match.
    /// Stale results are discarded without GL calls. The caller controls the
    /// number of uploads per frame; this call can still block in the GL driver.
    /// Tile mapping must match previous uploads, or `invalidate` must be called.
    ///
    /// # Safety
    /// The renderer's live owning context/table must be current on this thread.
    /// The caller must clear prior GL errors and ensure owned GL objects are not
    /// mutated, deleted, or used concurrently outside this renderer.
    pub unsafe fn upload_mesh(&mut self, gl: &Gl, world: &ChunkWorld, build: MeshBuild, tile_for_face: impl FnMut(u16, [i8; 3]) -> u32) -> Result<UploadResult, String> {
        self.check_world(world)?;
        if !build.is_current(world) { return Ok(UploadResult::Stale); }
        // SAFETY: caller guarantees context and exclusive object ownership.
        let mesh = unsafe { TexturedMesh::new(gl, &build.mesh, self.layout, tile_for_face)? };
        if let Some(old) = self.meshes.insert(build.pos, CachedMesh { revision: build.revision, mesh }) {
            // SAFETY: old buffer is owned by this renderer and context is current.
            unsafe { old.mesh.destroy(gl); }
        }
        Ok(UploadResult::Uploaded)
    }
    /// Draw up-to-date chunks intersecting the camera-relative OpenGL frustum.
    /// `origin` is the chunk coordinate corresponding to (0,0,0) in the matrix;
    /// the matrix must include camera translation relative to that origin.
    /// Unbuilt/stale chunks are skipped and counted as pending. Chunks farther
    /// than approximately 8.4 million blocks from the origin are skipped and
    /// counted as out-of-range to avoid silently losing float precision.
    ///
    /// # Safety
    /// All resources must belong to the live context/table current on this
    /// thread. They must not be modified, deleted or used concurrently. Bind a
    /// VAO on GLES 3, and set a complete framebuffer, viewport and desired depth,
    /// culling and blending state. GL state is changed and not restored.
    pub unsafe fn draw(&self, gl: &Gl, world: &ChunkWorld, atlas: &AtlasTexture, origin: ChunkPos, view_projection: &[f32; 16]) -> Result<DrawStats, String> {
        self.check_world(world)?;
        if self.layout != atlas.layout() { return Err("atlas layout does not match world renderer".into()); }
        let frustum = Frustum::from_gl_matrix(view_projection).ok_or("invalid OpenGL view-projection matrix")?;
        let mut revisions: Vec<_> = world.revisions().collect();
        revisions.sort_unstable_by_key(|&(pos, _)| pos);
        let mut stats = DrawStats::default();
        let mut visible = Vec::new();
        for (pos, revision) in revisions {
            let Some(cached) = self.meshes.get(&pos).filter(|m| m.revision == revision) else { stats.pending += 1; continue };
            let Some(offset) = relative_origin(pos, origin) else { stats.out_of_range += 1; continue };
            let bounds = Aabb::new(offset, offset.map(|v| v + CHUNK_SIZE as f32)).expect("bounded finite chunk bounds");
            if !frustum.intersects(&bounds) { stats.culled += 1; continue; }
            let mvp = translated(view_projection, offset).ok_or("chunk transform overflow")?;
            visible.push((cached, mvp));
        }
        for (cached, mvp) in visible {
            // SAFETY: caller guarantees context, resources and framebuffer state.
            unsafe { cached.mesh.draw(gl, &self.pipeline, atlas, &mvp)?; }
            stats.drawn += 1;
        }
        Ok(stats)
    }
    /// Discard all cached meshes after a change in block-to-tile mapping.
    ///
    /// # Safety
    /// The owning context and table must be current on this thread; no buffer
    /// may have been deleted externally or be in use concurrently.
    pub unsafe fn invalidate(&mut self, gl: &Gl) {
        for (_, cached) in self.meshes.drain() {
            // SAFETY: caller guarantees context and exclusive buffer ownership.
            unsafe { cached.mesh.destroy(gl); }
        }
    }
    /// # Safety
    /// The owning context and table must be current on this thread; no owned GL
    /// object may have been deleted externally or be in use concurrently.
    pub unsafe fn destroy(mut self, gl: &Gl) {
        // SAFETY: caller guarantees all resource destruction contracts.
        unsafe { self.invalidate(gl); self.pipeline.destroy(gl); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pos(x: i32, y: i32, z: i32) -> ChunkPos { ChunkPos { x,y,z } }
    #[test]
    fn relative_offsets_and_translation() {
        let origin = pos(i32::MAX, 0, 0);
        assert_eq!(relative_origin(pos(i32::MAX - 1, 2, -2), origin), Some([-16., 32., -32.]));
        assert_eq!(relative_origin(pos(i32::MIN,0,0), origin), None);
        let identity = [1.,0.,0.,0., 0.,1.,0.,0., 0.,0.,1.,0., 0.,0.,0.,1.];
        let result = translated(&identity, [2., 3., 4.]).unwrap();
        assert_eq!(&result[12..], &[2.,3.,4.,1.]);
        assert!(translated(&[f32::MAX;16], [2.,2.,2.]).is_none());
    }
}
