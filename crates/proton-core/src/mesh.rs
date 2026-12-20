//! CPU-side, opaque block meshing. No Minecraft block semantics are implied.

pub const CHUNK_SIZE: usize = 16;
const VOLUME: usize = CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE;

/// Block 0 is air; all other IDs are treated as completely opaque cubes.
#[derive(Clone)]
pub struct Chunk { blocks: Box<[u16; VOLUME]> }

impl Default for Chunk {
    fn default() -> Self { Self { blocks: Box::new([0; VOLUME]) } }
}

impl Chunk {
    pub fn new() -> Self { Self::default() }
    fn index(x: usize, y: usize, z: usize) -> Option<usize> {
        if x < CHUNK_SIZE && y < CHUNK_SIZE && z < CHUNK_SIZE {
            Some(x + CHUNK_SIZE * (y + CHUNK_SIZE * z))
        } else { None }
    }
    pub fn get(&self, x: usize, y: usize, z: usize) -> Option<u16> {
        Self::index(x, y, z).map(|i| self.blocks[i])
    }
    /// Returns false for coordinates outside the chunk.
    pub fn set(&mut self, x: usize, y: usize, z: usize, block: u16) -> bool {
        match Self::index(x, y, z) { Some(i) => { self.blocks[i] = block; true }, None => false }
    }

    /// Generate only faces adjacent to air. `neighbor` is called for coordinates
    /// just outside this chunk, in local coordinates (-1 or 16 on one axis).
    /// The caller decides whether missing neighboring chunks are air or solid,
    /// and must remesh when their boundary data changes. Vertices are chunk-local.
    pub fn mesh(&self, mut neighbor: impl FnMut(i32, i32, i32) -> u16) -> Mesh {
        let mut mesh = Mesh::default();
        for z in 0..CHUNK_SIZE { for y in 0..CHUNK_SIZE { for x in 0..CHUNK_SIZE {
            let block = self.blocks[Self::index(x, y, z).expect("bounded loops")];
            if block == 0 { continue; }
            for face in FACES {
                let nx = x as i32 + face.normal[0] as i32;
                let ny = y as i32 + face.normal[1] as i32;
                let nz = z as i32 + face.normal[2] as i32;
                let adjacent = if nx >= 0 && ny >= 0 && nz >= 0 {
                    self.get(nx as usize, ny as usize, nz as usize)
                } else { None }.unwrap_or_else(|| neighbor(nx, ny, nz));
                if adjacent != 0 { continue; }
                // At most 6 * 4096 * 4 vertices fit well within u32.
                let base = mesh.vertices.len() as u32;
                for (corner, uv) in face.corners.iter().zip([[0., 0.], [1., 0.], [1., 1.], [0., 1.]]) {
                    mesh.vertices.push(Vertex { position: [x as f32 + corner[0], y as f32 + corner[1], z as f32 + corner[2]], normal: face.normal, uv, block });
                }
                mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        } } }
        mesh
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Vertex { pub position: [f32; 3], pub normal: [i8; 3], pub uv: [f32; 2], pub block: u16 }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh { pub vertices: Vec<Vertex>, pub indices: Vec<u32> }

#[derive(Clone, Copy)]
struct Face { normal: [i8; 3], corners: [[f32; 3]; 4] }
// Counter-clockwise winding viewed from outside each face.
const FACES: [Face; 6] = [
    Face { normal: [1,0,0], corners: [[1.,0.,0.],[1.,1.,0.],[1.,1.,1.],[1.,0.,1.]] },
    Face { normal: [-1,0,0], corners: [[0.,0.,1.],[0.,1.,1.],[0.,1.,0.],[0.,0.,0.]] },
    Face { normal: [0,1,0], corners: [[0.,1.,1.],[1.,1.,1.],[1.,1.,0.],[0.,1.,0.]] },
    Face { normal: [0,-1,0], corners: [[0.,0.,0.],[1.,0.,0.],[1.,0.,1.],[0.,0.,1.]] },
    Face { normal: [0,0,1], corners: [[1.,0.,1.],[1.,1.,1.],[0.,1.,1.],[0.,0.,1.]] },
    Face { normal: [0,0,-1], corners: [[0.,0.,0.],[0.,1.,0.],[1.,1.,0.],[1.,0.,0.]] },
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_single_and_adjacent_blocks() {
        let mut chunk = Chunk::new();
        assert!(chunk.mesh(|_,_,_| 0).indices.is_empty());
        assert!(!chunk.set(16, 0, 0, 1));
        assert_eq!(chunk.get(usize::MAX, usize::MAX, usize::MAX), None);
        chunk.set(1, 1, 1, 7);
        let mesh = chunk.mesh(|_,_,_| 0);
        assert_eq!((mesh.vertices.len(), mesh.indices.len()), (24, 36));
        assert!(mesh.vertices.iter().all(|v| v.block == 7));
        chunk.set(2, 1, 1, 2);
        assert_eq!(chunk.mesh(|_,_,_| 0).indices.len(), 60);
    }
    #[test]
    fn boundary_neighbors_and_full_chunk() {
        let mut c = Chunk::new(); c.set(0, 0, 0, 1);
        assert_eq!(c.mesh(|_,_,_| 1).indices.len(), 18);
        for z in 0..16 { for y in 0..16 { for x in 0..16 { c.set(x,y,z,1); } } }
        assert_eq!(c.mesh(|_,_,_| 0).indices.len(), 6 * 16 * 16 * 6);
        assert_eq!(c.mesh(|_,_,_| 1).indices.len(), 0);
    }
    #[test]
    fn winding_points_outward() {
        let mut c = Chunk::new(); c.set(1,1,1,1);
        let mesh = c.mesh(|_,_,_| 0);
        for face in mesh.vertices.chunks_exact(4) {
            let a = face[0].position; let b = face[1].position; let c = face[2].position;
            let u = [b[0]-a[0], b[1]-a[1], b[2]-a[2]];
            let v = [c[0]-a[0], c[1]-a[1], c[2]-a[2]];
            let cross = [u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]];
            assert_eq!(cross, face[0].normal.map(f32::from));
        }
    }
}
