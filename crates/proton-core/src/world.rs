//! Sparse chunk storage and dirty-mesh tracking for the prototype block world.
//!
//! This is not a Minecraft world loader. Missing chunks are treated as air and
//! may expose temporary boundary faces until their neighbors are inserted.
use crate::mesh::{Chunk, Mesh, CHUNK_SIZE};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_WORLD_ID: AtomicU64 = AtomicU64::new(1);

/// Unique process-local identity of a world instance.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct WorldId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct ChunkPos { pub x: i32, pub y: i32, pub z: i32 }
impl ChunkPos {
    fn offset(self, dx: i32, dy: i32, dz: i32) -> Option<Self> {
        Some(Self { x: self.x.checked_add(dx)?, y: self.y.checked_add(dy)?, z: self.z.checked_add(dz)? })
    }
}
const DIRECTIONS: [(i32, i32, i32); 6] = [(1,0,0), (-1,0,0), (0,1,0), (0,-1,0), (0,0,1), (0,0,-1)];

pub struct ChunkWorld {
    id: WorldId,
    chunks: HashMap<ChunkPos, Chunk>,
    dirty: HashSet<ChunkPos>,
    versions: HashMap<ChunkPos, u64>,
    next_version: u64,
}
impl Default for ChunkWorld {
    fn default() -> Self {
        let id = NEXT_WORLD_ID.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)).expect("world identity space exhausted");
        Self { id: WorldId(id), chunks: HashMap::new(), dirty: HashSet::new(), versions: HashMap::new(), next_version: 1 }
    }
}
impl ChunkWorld {
    pub fn new() -> Self { Self::default() }
    pub fn get(&self, pos: ChunkPos) -> Option<&Chunk> { self.chunks.get(&pos) }
    /// Identity is stable for this world instance and differs from other worlds.
    pub fn id(&self) -> WorldId { self.id }
    /// A mesh revision, changed whenever this chunk or a loaded neighbor changes
    /// its boundary. Revisions are never reused within this world instance.
    pub fn revision(&self, pos: ChunkPos) -> Option<u64> { self.versions.get(&pos).copied() }
    /// Snapshot consumers can independently compare revisions without draining
    /// the destructive `take_dirty` queue. Iteration order is unspecified.
    pub fn revisions(&self) -> impl Iterator<Item = (ChunkPos, u64)> + '_ {
        self.versions.iter().map(|(&pos, &revision)| (pos, revision))
    }
    fn touch(&mut self, pos: ChunkPos) {
        let revision = self.next_version;
        self.next_version = self.next_version.checked_add(1).expect("world revision space exhausted");
        self.versions.insert(pos, revision);
        self.dirty.insert(pos);
    }

    /// Insert or replace a chunk; mark it and its loaded neighbors for remeshing.
    pub fn insert(&mut self, pos: ChunkPos, chunk: Chunk) -> Option<Chunk> {
        let previous = self.chunks.insert(pos, chunk);
        self.touch(pos);
        self.mark_neighbors(pos);
        previous
    }
    /// Remove a chunk and mark loaded neighbors. The caller must also retire any
    /// GPU mesh previously associated with the returned position.
    pub fn remove(&mut self, pos: ChunkPos) -> Option<Chunk> {
        let removed = self.chunks.remove(&pos)?;
        self.dirty.remove(&pos);
        self.versions.remove(&pos);
        self.mark_neighbors(pos);
        Some(removed)
    }
    fn mark_neighbors(&mut self, pos: ChunkPos) {
        for (x,y,z) in DIRECTIONS {
            if let Some(neighbor) = pos.offset(x,y,z) {
                if self.chunks.contains_key(&neighbor) { self.touch(neighbor); }
            }
        }
    }
    /// Change a local block. Marks the chunk and affected loaded boundary
    /// neighbors dirty only if its value changed. Returns an error for missing
    /// chunks or out-of-range local coordinates.
    pub fn set_block(&mut self, pos: ChunkPos, x: usize, y: usize, z: usize, block: u16) -> Result<(), &'static str> {
        let chunk = self.chunks.get_mut(&pos).ok_or("chunk is not loaded")?;
        let old = chunk.get(x,y,z).ok_or("block coordinate out of range")?;
        if old == block { return Ok(()); }
        chunk.set(x,y,z,block);
        self.touch(pos);
        let boundary = [(x == 0, (-1,0,0)), (x == CHUNK_SIZE - 1, (1,0,0)), (y == 0, (0,-1,0)), (y == CHUNK_SIZE - 1, (0,1,0)), (z == 0, (0,0,-1)), (z == CHUNK_SIZE - 1, (0,0,1))];
        for (on_edge, (dx,dy,dz)) in boundary {
            if on_edge {
                if let Some(other) = pos.offset(dx,dy,dz) {
                    if self.chunks.contains_key(&other) { self.touch(other); }
                }
            }
        }
        Ok(())
    }
    /// Drain dirty positions in a stable order. The caller owns retry/requeue if
    /// rebuilding or uploading a returned mesh fails.
    pub fn take_dirty(&mut self) -> Vec<ChunkPos> {
        let mut positions: Vec<_> = self.dirty.drain().collect();
        positions.sort_unstable();
        positions
    }
    /// Requeue a loaded chunk after a failed rebuild or GPU upload.
    pub fn mark_dirty(&mut self, pos: ChunkPos) -> bool {
        if self.chunks.contains_key(&pos) { self.dirty.insert(pos); true } else { false }
    }
    /// Copy the chunk and its loaded face-neighbors for off-thread meshing.
    /// A snapshot carries the exact revision it was taken from, so callers can
    /// reject it after edits, unloading, reloading, or world replacement.
    pub fn snapshot(&self, pos: ChunkPos) -> Option<MeshSnapshot> {
        let chunk = self.chunks.get(&pos)?.clone();
        let revision = self.revision(pos)?;
        let mut neighbors = HashMap::new();
        for (dx,dy,dz) in DIRECTIONS {
            if let Some(other) = pos.offset(dx,dy,dz) {
                if let Some(chunk) = self.chunks.get(&other) { neighbors.insert(other, chunk.clone()); }
            }
        }
        Some(MeshSnapshot { world: self.id, pos, revision, chunk, neighbors })
    }
    /// Mesh with loaded face-neighbor data; absent neighbors are air. Coordinates
    /// at the representable chunk-grid limits also use the missing-neighbor policy.
    pub fn mesh(&self, pos: ChunkPos) -> Option<Mesh> {
        let chunk = self.chunks.get(&pos)?;
        Some(chunk.mesh(|x,y,z| {
            let n = CHUNK_SIZE as i32;
            let dx = if x < 0 { -1 } else if x >= n { 1 } else { 0 };
            let dy = if y < 0 { -1 } else if y >= n { 1 } else { 0 };
            let dz = if z < 0 { -1 } else if z >= n { 1 } else { 0 };
            let Some(other) = pos.offset(dx,dy,dz).and_then(|p| self.chunks.get(&p)) else { return 0 };
            other.get(x.rem_euclid(n) as usize, y.rem_euclid(n) as usize, z.rem_euclid(n) as usize).unwrap_or(0)
        }))
    }
}

/// Immutable CPU snapshot; creation copies up to seven chunk arrays.
pub struct MeshSnapshot {
    world: WorldId,
    pos: ChunkPos,
    revision: u64,
    chunk: Chunk,
    neighbors: HashMap<ChunkPos, Chunk>,
}
/// A mesh built from a specific world and chunk revision.
pub struct MeshBuild { pub world: WorldId, pub pos: ChunkPos, pub revision: u64, pub mesh: Mesh }
impl MeshBuild {
    pub fn is_current(&self, world: &ChunkWorld) -> bool {
        self.world == world.id() && world.revision(self.pos) == Some(self.revision)
    }
}
impl MeshSnapshot {
    /// Build on any thread; does not access or lock the live world.
    pub fn build(self) -> MeshBuild {
        let pos = self.pos;
        let mesh = self.chunk.mesh(|x,y,z| {
            let n = CHUNK_SIZE as i32;
            let dx = if x < 0 { -1 } else if x >= n { 1 } else { 0 };
            let dy = if y < 0 { -1 } else if y >= n { 1 } else { 0 };
            let dz = if z < 0 { -1 } else if z >= n { 1 } else { 0 };
            let Some(other) = pos.offset(dx,dy,dz).and_then(|p| self.neighbors.get(&p)) else { return 0 };
            other.get(x.rem_euclid(n) as usize, y.rem_euclid(n) as usize, z.rem_euclid(n) as usize).unwrap_or(0)
        });
        MeshBuild { world: self.world, pos, revision: self.revision, mesh }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pos(x: i32) -> ChunkPos { ChunkPos { x, y: 0, z: 0 } }
    #[test]
    fn neighbor_boundaries_and_dirty_tracking() {
        let mut world = ChunkWorld::new();
        let mut a = Chunk::new(); a.set(15,0,0,1);
        let mut b = Chunk::new(); b.set(0,0,0,1);
        world.insert(pos(0), a); assert_eq!(world.take_dirty(), [pos(0)]);
        assert_eq!(world.mesh(pos(0)).unwrap().indices.len(), 36);
        world.insert(pos(1), b); assert_eq!(world.take_dirty(), [pos(0), pos(1)]);
        assert_eq!(world.mesh(pos(0)).unwrap().indices.len(), 30);
        assert_eq!(world.mesh(pos(1)).unwrap().indices.len(), 30);
        world.set_block(pos(1), 0,0,0,0).unwrap();
        assert_eq!(world.take_dirty(), [pos(0),pos(1)]);
        assert_eq!(world.mesh(pos(0)).unwrap().indices.len(), 36);
        world.set_block(pos(1), 1,1,1,2).unwrap();
        assert_eq!(world.take_dirty(), [pos(1)]);
        world.set_block(pos(1), 1,1,1,2).unwrap(); assert!(world.take_dirty().is_empty());
        assert!(world.set_block(pos(1), usize::MAX,0,0,1).is_err());
        world.remove(pos(1)).unwrap(); assert_eq!(world.take_dirty(), [pos(0)]);
        assert!(!world.mark_dirty(pos(1)));
    }
    #[test]
    fn revisions_track_boundaries_and_reinsertions_independently_of_dirty_queue() {
        let mut w = ChunkWorld::new();
        w.insert(pos(0), Chunk::new()); w.insert(pos(1), Chunk::new());
        let before = w.revision(pos(0)).unwrap();
        w.take_dirty();
        assert_eq!(w.revision(pos(0)), Some(before));
        w.set_block(pos(1), 0, 1, 1, 1).unwrap();
        assert!(w.revision(pos(0)).unwrap() > before);
        let previous = w.revision(pos(1)).unwrap();
        w.remove(pos(1)); assert_eq!(w.revision(pos(1)), None);
        w.insert(pos(1), Chunk::new());
        assert!(w.revision(pos(1)).unwrap() > previous);
        assert_ne!(w.id(), ChunkWorld::new().id());
    }
    #[test]
    fn snapshots_preserve_boundary_data_and_detect_staleness() {
        let mut w = ChunkWorld::new();
        let mut a = Chunk::new(); a.set(15, 0, 0, 1);
        let mut b = Chunk::new(); b.set(0, 0, 0, 1);
        w.insert(pos(0), a); w.insert(pos(1), b);
        let snapshot = w.snapshot(pos(0)).unwrap();
        let expected = w.mesh(pos(0)).unwrap();
        w.set_block(pos(1), 0, 0, 0, 0).unwrap();
        let built = snapshot.build();
        assert_eq!(built.mesh, expected);
        assert!(!built.is_current(&w));
        assert!(w.snapshot(pos(0)).unwrap().build().is_current(&w));
    }
    #[test]
    fn extreme_positions_do_not_wrap() {
        let mut world = ChunkWorld::new();
        let mut c = Chunk::new(); c.set(15,0,0,1);
        world.insert(pos(i32::MAX), c);
        let mut other = Chunk::new(); other.set(0,0,0,1);
        world.insert(pos(i32::MIN), other);
        assert_eq!(world.mesh(pos(i32::MAX)).unwrap().indices.len(), 36);
    }
}
