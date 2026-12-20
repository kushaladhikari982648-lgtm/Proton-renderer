//! Legacy OpenGL-style matrix-stack building blocks.
//!
//! These are pure CPU-side primitives, **not yet connected** to OpenGL entry
//! points or drawing. A future context manager must own one set of stacks per
//! GL context (including one texture matrix per texture unit); thread-local
//! state alone is not sufficient when contexts move between threads.

/// A column-major 4x4 matrix using OpenGL's column-vector convention.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f64; 16]);

impl Matrix {
    pub const IDENTITY: Self = Self([
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ]);

    /// Matrix multiplication `self * rhs`; OpenGL post-multiplies transforms.
    pub fn multiply(self, rhs: Self) -> Self {
        let mut result = [0.; 16];
        for col in 0..4 {
            for row in 0..4 {
                result[col * 4 + row] = (0..4).map(|k| self.0[k * 4 + row] * rhs.0[col * 4 + k]).sum();
            }
        }
        Self(result)
    }

    /// Transform a homogeneous column vector without perspective division.
    pub fn transform(self, vector: [f64; 4]) -> [f64; 4] {
        let mut result = [0.; 4];
        for (row, value) in result.iter_mut().enumerate() {
            *value = (0..4).map(|col| self.0[col * 4 + row] * vector[col]).sum();
        }
        result
    }

    pub fn translation(x: f64, y: f64, z: f64) -> Self {
        let mut m = Self::IDENTITY;
        m.0[12] = x; m.0[13] = y; m.0[14] = z;
        m
    }

    pub fn scale(x: f64, y: f64, z: f64) -> Self {
        let mut m = Self::IDENTITY;
        m.0[0] = x; m.0[5] = y; m.0[10] = z;
        m
    }

    /// Axis-angle rotation in degrees. A zero-length axis is the identity.
    /// Returns None for non-finite inputs, avoiding undefined arithmetic.
    pub fn rotation(degrees: f64, x: f64, y: f64, z: f64) -> Option<Self> {
        if ![degrees, x, y, z].iter().all(|v| v.is_finite()) { return None; }
        // Normalize using hypot, which avoids overflow for finite large vectors.
        let length = x.hypot(y).hypot(z);
        if length == 0. { return Some(Self::IDENTITY); }
        if !length.is_finite() { return None; }
        let (x, y, z) = (x / length, y / length, z / length);
        let (s, c) = degrees.to_radians().sin_cos();
        let t = 1. - c;
        Some(Self([
            t*x*x+c, t*x*y+s*z, t*x*z-s*y, 0.,
            t*x*y-s*z, t*y*y+c, t*y*z+s*x, 0.,
            t*x*z+s*y, t*y*z-s*x, t*z*z+c, 0.,
            0., 0., 0., 1.,
        ]))
    }

    /// OpenGL orthographic projection. Degenerate planes are rejected.
    pub fn ortho(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) -> Option<Self> {
        if ![left, right, bottom, top, near, far].iter().all(|v| v.is_finite()) || left == right || bottom == top || near == far { return None; }
        Some(Self([
            2. / (right-left), 0., 0., 0.,
            0., 2. / (top-bottom), 0., 0.,
            0., 0., -2. / (far-near), 0.,
            -(right+left) / (right-left), -(top+bottom) / (top-bottom), -(far+near) / (far-near), 1.,
        ]))
    }

    /// OpenGL perspective projection. Near and far must be positive.
    pub fn frustum(left: f64, right: f64, bottom: f64, top: f64, near: f64, far: f64) -> Option<Self> {
        if ![left, right, bottom, top, near, far].iter().all(|v| v.is_finite()) || left == right || bottom == top || near == far || near <= 0. || far <= 0. { return None; }
        Some(Self([
            2.*near/(right-left), 0., 0., 0.,
            0., 2.*near/(top-bottom), 0., 0.,
            (right+left)/(right-left), (top+bottom)/(top-bottom), -(far+near)/(far-near), -1.,
            0., 0., -(2.*far*near)/(far-near), 0.,
        ]))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackError { Overflow, Underflow }

/// Bounded matrix stack. Invalid push/pop never changes the current matrix.
#[derive(Debug, Clone)]
pub struct MatrixStack { matrices: Vec<Matrix>, limit: usize }
impl MatrixStack {
    pub fn new(limit: usize) -> Option<Self> {
        if limit == 0 { return None; }
        Some(Self { matrices: vec![Matrix::IDENTITY], limit })
    }
    pub fn current(&self) -> Matrix { *self.matrices.last().expect("stack is never empty") }
    pub fn load(&mut self, matrix: Matrix) { *self.matrices.last_mut().expect("stack is never empty") = matrix; }
    pub fn multiply(&mut self, matrix: Matrix) { self.load(self.current().multiply(matrix)); }
    pub fn push(&mut self) -> Result<(), StackError> {
        if self.matrices.len() == self.limit { return Err(StackError::Overflow); }
        self.matrices.push(self.current()); Ok(())
    }
    pub fn pop(&mut self) -> Result<(), StackError> {
        if self.matrices.len() == 1 { return Err(StackError::Underflow); }
        self.matrices.pop(); Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn transform(m: Matrix, v: [f64; 4]) -> [f64; 4] {
        let mut out = [0.; 4];
        for (row, item) in out.iter_mut().enumerate() {
            *item = (0..4).map(|col| m.0[col*4+row]*v[col]).sum();
        }
        out
    }
    fn close(a: [f64; 4], b: [f64; 4]) { for (a,b) in a.iter().zip(b) { assert!((a-b).abs() < 1e-10, "{a} != {b}"); } }
    #[test]
    fn postmultiply_and_column_major() {
        let m = Matrix::translation(5., 6., 7.).multiply(Matrix::scale(2., 3., 4.));
        close(transform(m, [1., 1., 1., 1.]), [7., 9., 11., 1.]);
        assert_eq!(m.multiply(Matrix::IDENTITY), m);
        assert_eq!(Matrix::IDENTITY.multiply(m), m);
    }
    #[test]
    fn rotation_and_projection() {
        close(transform(Matrix::rotation(90., 0., 0., 2.).unwrap(), [1.,0.,0.,1.]), [0.,1.,0.,1.]);
        assert_eq!(Matrix::rotation(1., 0., 0., 0.), Some(Matrix::IDENTITY));
        assert!(Matrix::rotation(f64::NAN, 1., 0., 0.).is_none());
        let ortho = Matrix::ortho(-2., 2., -1., 1., 1., 11.).unwrap();
        close(transform(ortho, [-2.,-1.,-1.,1.]), [-1.,-1.,-1.,1.]);
        close(transform(ortho, [2.,1.,-11.,1.]), [1.,1.,1.,1.]);
        let perspective = Matrix::frustum(-1., 1., -1., 1., 1., 11.).unwrap();
        close(transform(perspective, [1.,1.,-1.,1.]), [1.,1.,-1.,1.]);
        close(transform(perspective, [0.,0.,-11.,1.]), [0.,0.,11.,11.]);
        assert!(Matrix::frustum(-1.,1.,-1.,1.,0.,10.).is_none());
        assert!(Matrix::ortho(1.,1.,-1.,1.,1.,10.).is_none());
    }
    #[test]
    fn stack_bounds_and_preservation() {
        assert!(MatrixStack::new(0).is_none());
        let mut stack = MatrixStack::new(2).unwrap();
        assert_eq!(stack.pop(), Err(StackError::Underflow));
        stack.multiply(Matrix::translation(1.,2.,3.));
        let old = stack.current();
        stack.push().unwrap();
        stack.multiply(Matrix::scale(2.,2.,2.));
        let top = stack.current();
        assert_eq!(stack.push(), Err(StackError::Overflow));
        assert_eq!(stack.current(), top);
        stack.pop().unwrap();
        assert_eq!(stack.current(), old);
    }
}
