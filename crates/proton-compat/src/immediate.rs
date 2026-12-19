//! Experimental, context-owned immediate-mode command recorder.
//!
//! This module is not connected to exported GL entry points or the launcher.
//! It supports position, color, modelview/projection matrices and basic primitive
//! assembly for an untextured, unlit test path only. It is not a replacement for
//! desktop OpenGL: among other things, lighting, texturing, fog, clipping rules,
//! flat shading, client arrays, display lists and GL context lifetime are absent.
use crate::matrix::{Matrix, MatrixStack, StackError};

/// Supported desktop primitive modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode { Points, Lines, LineStrip, LineLoop, Triangles, TriangleStrip, TriangleFan, Quads, QuadStrip, Polygon }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawMode { Points, Lines, Triangles }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixMode { ModelView, Projection }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { InvalidOperation, StackOverflow, StackUnderflow, OutOfMemory }

/// Interleaved homogeneous clip-space position and per-vertex RGBA color.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex { pub position: [f32; 4], pub color: [f32; 4] }
#[derive(Debug, Clone, PartialEq)]
pub struct Batch { pub mode: DrawMode, pub vertices: Vec<Vertex> }
#[derive(Debug, Clone, Copy)]
struct InputVertex { position: [f64; 4], color: [f32; 4] }
struct Active { mode: Mode, vertices: Vec<InputVertex> }

/// A recorder belongs to one GL context, not one thread. The host must manage
/// context identity, switching and destruction; that integration does not exist.
pub struct Recorder {
    modelview: MatrixStack,
    projection: MatrixStack,
    selected: MatrixMode,
    color: [f32; 4],
    active: Option<Active>,
    max_vertices: usize,
}
impl Recorder {
    pub fn new(max_vertices: usize) -> Self {
        Self { modelview: MatrixStack::new(32).unwrap(), projection: MatrixStack::new(2).unwrap(), selected: MatrixMode::ModelView, color: [1.; 4], active: None, max_vertices }
    }
    fn outside_begin(&self) -> Result<(), Error> { if self.active.is_some() { Err(Error::InvalidOperation) } else { Ok(()) } }
    fn selected_stack(&mut self) -> &mut MatrixStack { match self.selected { MatrixMode::ModelView => &mut self.modelview, MatrixMode::Projection => &mut self.projection } }
    pub fn matrix_mode(&mut self, mode: MatrixMode) -> Result<(), Error> { self.outside_begin()?; self.selected = mode; Ok(()) }
    pub fn load_matrix(&mut self, matrix: Matrix) -> Result<(), Error> { self.outside_begin()?; self.selected_stack().load(matrix); Ok(()) }
    pub fn multiply_matrix(&mut self, matrix: Matrix) -> Result<(), Error> { self.outside_begin()?; self.selected_stack().multiply(matrix); Ok(()) }
    pub fn push_matrix(&mut self) -> Result<(), Error> { self.outside_begin()?; self.selected_stack().push().map_err(|e| match e { StackError::Overflow => Error::StackOverflow, StackError::Underflow => Error::StackUnderflow }) }
    pub fn pop_matrix(&mut self) -> Result<(), Error> { self.outside_begin()?; self.selected_stack().pop().map_err(|e| match e { StackError::Overflow => Error::StackOverflow, StackError::Underflow => Error::StackUnderflow }) }
    pub fn current_matrix(&self) -> Matrix { match self.selected { MatrixMode::ModelView => self.modelview.current(), MatrixMode::Projection => self.projection.current() } }
    pub fn begin(&mut self, mode: Mode) -> Result<(), Error> { self.outside_begin()?; self.active = Some(Active { mode, vertices: Vec::new() }); Ok(()) }
    /// Current color may be set either inside or outside a begin/end sequence.
    pub fn color(&mut self, color: [f32; 4]) { self.color = color; }
    pub fn vertex(&mut self, position: [f64; 4]) -> Result<(), Error> {
        let a = self.active.as_mut().ok_or(Error::InvalidOperation)?;
        if a.vertices.len() >= self.max_vertices { return Err(Error::OutOfMemory); }
        a.vertices.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
        a.vertices.push(InputVertex { position, color: self.color });
        Ok(())
    }
    /// Assemble a non-indexed GLES-compatible batch. Incomplete primitives are
    /// ignored. Triangles retain the winding order of the desktop primitive.
    pub fn end(&mut self) -> Result<Batch, Error> {
        let active = self.active.take().ok_or(Error::InvalidOperation)?;
        let n = active.vertices.len();
        let (mode, count) = match active.mode {
            Mode::Points => (DrawMode::Points, n),
            Mode::Lines => (DrawMode::Lines, (n / 2) * 2),
            Mode::LineStrip => (DrawMode::Lines, n.saturating_sub(1).checked_mul(2).ok_or(Error::OutOfMemory)?),
            Mode::LineLoop => (DrawMode::Lines, if n < 2 { 0 } else { n.checked_mul(2).ok_or(Error::OutOfMemory)? }),
            Mode::Triangles => (DrawMode::Triangles, (n / 3) * 3),
            Mode::TriangleStrip | Mode::TriangleFan | Mode::Polygon => (DrawMode::Triangles, n.saturating_sub(2).checked_mul(3).ok_or(Error::OutOfMemory)?),
            Mode::Quads => (DrawMode::Triangles, (n / 4).checked_mul(6).ok_or(Error::OutOfMemory)?),
            Mode::QuadStrip => (DrawMode::Triangles, (n / 2).saturating_sub(1).checked_mul(6).ok_or(Error::OutOfMemory)?),
        };
        let mut out = Vec::new();
        out.try_reserve_exact(count).map_err(|_| Error::OutOfMemory)?;
        let mvp = self.projection.current().multiply(self.modelview.current());
        let mut emit = |i: usize| {
            let v = active.vertices[i];
            let mut position = [0f32; 4];
            for (r, x) in position.iter_mut().enumerate() { *x = (0..4).map(|c| mvp.0[c*4+r] * v.position[c]).sum::<f64>() as f32; }
            out.push(Vertex { position, color: v.color });
        };
        match active.mode {
            Mode::Points | Mode::Lines | Mode::Triangles => for i in 0..count { emit(i); },
            Mode::LineStrip | Mode::LineLoop => {
                for i in 1..n { emit(i-1); emit(i); }
                if active.mode == Mode::LineLoop && n >= 2 { emit(n-1); emit(0); }
            }
            Mode::TriangleStrip => for i in 0..n.saturating_sub(2) {
                if i % 2 == 0 { emit(i); emit(i+1); } else { emit(i+1); emit(i); }
                emit(i+2);
            },
            Mode::TriangleFan | Mode::Polygon => for i in 1..n.saturating_sub(1) { emit(0); emit(i); emit(i+1); },
            Mode::Quads => for i in (0..(n/4)*4).step_by(4) { for v in [i,i+1,i+2,i,i+2,i+3] { emit(v); } },
            Mode::QuadStrip => for pair in 0..(n/2).saturating_sub(1) { let i=pair*2; for v in [i,i+1,i+3,i,i+3,i+2] { emit(v); } },
        }
        debug_assert_eq!(out.len(), count);
        Ok(Batch { mode, vertices: out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn build(mode: Mode, n: usize) -> Batch { let mut r=Recorder::new(100); r.begin(mode).unwrap(); for i in 0..n { r.vertex([i as f64,0.,0.,1.]).unwrap(); } r.end().unwrap() }
    fn positions(batch: &Batch) -> Vec<usize> { batch.vertices.iter().map(|v| v.position[0] as usize).collect() }
    #[test]
    fn triangle_winding_and_incomplete_primitives() {
        assert_eq!(positions(&build(Mode::TriangleStrip,5)), [0,1,2, 2,1,3, 2,3,4]);
        assert_eq!(positions(&build(Mode::TriangleFan,5)), [0,1,2, 0,2,3, 0,3,4]);
        assert_eq!(positions(&build(Mode::Quads,6)), [0,1,2, 0,2,3]);
        assert_eq!(positions(&build(Mode::QuadStrip,6)), [0,1,3, 0,3,2, 2,3,5, 2,5,4]);
        assert!(build(Mode::Polygon,2).vertices.is_empty());
    }
    #[test]
    fn lines_points_and_empty_loop() {
        assert_eq!(positions(&build(Mode::LineLoop,3)), [0,1,1,2,2,0]);
        assert_eq!(positions(&build(Mode::LineStrip,3)), [0,1,1,2]);
        assert!(build(Mode::LineLoop,1).vertices.is_empty());
        assert_eq!(positions(&build(Mode::Lines,3)), [0,1]);
        assert_eq!(positions(&build(Mode::Points,3)), [0,1,2]);
    }
    #[test]
    fn state_matrix_color_and_errors() {
        let mut r=Recorder::new(2);
        assert_eq!(r.vertex([0.;4]), Err(Error::InvalidOperation));
        assert_eq!(r.end(), Err(Error::InvalidOperation));
        r.multiply_matrix(Matrix::translation(0.5,0.,0.)).unwrap();
        r.begin(Mode::Points).unwrap();
        assert_eq!(r.begin(Mode::Lines),Err(Error::InvalidOperation));
        assert_eq!(r.load_matrix(Matrix::IDENTITY),Err(Error::InvalidOperation));
        r.color([2.,-1.,0.25,1.]);
        r.vertex([0.,0.,0.,1.]).unwrap();
        r.vertex([0.,0.,0.,1.]).unwrap();
        assert_eq!(r.vertex([0.;4]),Err(Error::OutOfMemory));
        let b=r.end().unwrap();
        assert_eq!(b.vertices[0].position,[0.5,0.,0.,1.]);
        assert_eq!(b.vertices[0].color,[2.,-1.,0.25,1.]);
        r.begin(Mode::Points).unwrap(); r.vertex([0.,0.,0.,1.]).unwrap();
        assert_eq!(r.end().unwrap().vertices[0].color,[2.,-1.,0.25,1.]);
    }
}
