//! Conservative CPU frustum tests for chunk-level AABBs.

/// A world-space axis-aligned bounding box with finite, ordered bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb { min: [f32; 3], max: [f32; 3] }
impl Aabb {
    pub fn new(min: [f32; 3], max: [f32; 3]) -> Option<Self> {
        if (0..3).all(|i| min[i].is_finite() && max[i].is_finite() && min[i] <= max[i]) {
            Some(Self { min, max })
        } else { None }
    }
}

/// Six clip planes extracted from an OpenGL column-major projection-view matrix.
/// AABBs touching a plane are considered visible to avoid over-culling.
pub struct Frustum { planes: [[f32; 4]; 6] }
impl Frustum {
    /// Returns None for non-finite or degenerate plane equations. The matrix
    /// must use OpenGL's -w..w clip-space convention (not Vulkan's 0..w depth).
    pub fn from_gl_matrix(m: &[f32; 16]) -> Option<Self> {
        if !m.iter().all(|v| v.is_finite()) { return None; }
        let row = |r: usize| [m[r], m[4+r], m[8+r], m[12+r]];
        let w = row(3);
        let make = |r: usize, sign: f32| {
            let a = row(r);
            [w[0]+sign*a[0], w[1]+sign*a[1], w[2]+sign*a[2], w[3]+sign*a[3]]
        };
        let planes = [make(0, 1.), make(0, -1.), make(1, 1.), make(1, -1.), make(2, 1.), make(2, -1.)];
        if planes.iter().any(|p| !p.iter().all(|v| v.is_finite()) || (p[0] == 0. && p[1] == 0. && p[2] == 0.)) { return None; }
        Some(Self { planes })
    }
    /// Conservative intersection test. Floating point overflow is treated as
    /// visible rather than risking removal of geometry.
    pub fn intersects(&self, bounds: &Aabb) -> bool {
        self.planes.iter().all(|p| {
            let farthest = [0,1,2].map(|i| if p[i] >= 0. { bounds.max[i] } else { bounds.min[i] });
            let distance = p[0]*farthest[0] + p[1]*farthest[1] + p[2]*farthest[2] + p[3];
            !distance.is_finite() || distance >= 0.
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_frustum_accepts_intersection_and_rejects_outside() {
        let matrix = [1.,0.,0.,0., 0.,1.,0.,0., 0.,0.,1.,0., 0.,0.,0.,1.];
        let f = Frustum::from_gl_matrix(&matrix).unwrap();
        assert!(f.intersects(&Aabb::new([-0.5;3], [0.5;3]).unwrap()));
        assert!(f.intersects(&Aabb::new([1.,0.,0.], [2.,1.,1.]).unwrap()));
        assert!(!f.intersects(&Aabb::new([1.01,0.,0.], [2.,1.,1.]).unwrap()));
        assert!(!f.intersects(&Aabb::new([-1.,-1.,-3.], [1.,1.,-2.]).unwrap()));
    }
    #[test]
    fn rejects_invalid_input() {
        assert!(Aabb::new([1.;3], [0.;3]).is_none());
        assert!(Aabb::new([f32::NAN;3], [1.;3]).is_none());
        assert!(Frustum::from_gl_matrix(&[0.;16]).is_none());
    }
}
