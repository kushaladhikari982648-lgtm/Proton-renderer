//! Submitting completed immediate-mode batches through GLES.
//!
//! [`crate::immediate_entry`] turns a `glBegin`/`glEnd` block into a
//! [`Batch`] of clip-space vertices with a colour and a texture coordinate. GLES
//! has no such thing, so this module turns that batch into a real draw: pack the
//! vertices interleaved, upload them to one reused streaming VBO, point the
//! program's `proton_*` attributes at them, `glDrawArrays`, then put the vertex
//! state back.
//!
//! Everything that decides *what* to draw is separated from the GL calls through
//! [`BatchTarget`], so the packing, the attribute wiring, the mode mapping and the
//! cleanup are all testable without a context — which matters, because this
//! sandbox has no GPU. [`GlBatchTarget`] is the thin GL-backed implementation.
//!
//! Batches are clip-space by construction (desktop GL transforms a `glBegin`
//! block at `glBegin`), so the program used for them must be the pre-transformed
//! variant from [`crate::fixed_shader`] (`gl_Position = proton_Vertex`), not the
//! transforming one.
//!
//! Not handled here: index buffers (a batch is non-indexed by construction),
//! vertex normals (a [`Vertex`] carries none, so these batches are unlit), and
//! multiple texture units.

use std::cell::RefCell;
use std::ffi::c_void;

use crate::immediate::{Batch, DrawMode, Vertex};

/// Floats per interleaved vertex: position (4), colour (4), texture coord (4).
pub const FLOATS_PER_VERTEX: usize = 12;
/// Bytes per interleaved vertex.
pub const STRIDE_BYTES: i32 = (FLOATS_PER_VERTEX * 4) as i32;

const OFFSET_POSITION: i32 = 0;
const OFFSET_COLOR: i32 = 16;
const OFFSET_TEXCOORD: i32 = 32;

const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_STREAM_DRAW: u32 = 0x88E0;
const GL_FLOAT: u32 = 0x1406;

/// Which compatibility attribute a vertex field feeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attribute {
    Position,
    Color,
    TexCoord,
}

impl Attribute {
    /// The name the fixed-function shaders declare.
    pub fn name(self) -> &'static str {
        match self {
            Self::Position => "proton_Vertex",
            Self::Color => "proton_ColorIn",
            Self::TexCoord => "proton_MultiTexCoord0",
        }
    }

    /// Components the attribute takes.
    pub fn size(self) -> i32 {
        4
    }

    /// Byte offset inside an interleaved vertex.
    pub fn offset(self) -> i32 {
        match self {
            Self::Position => OFFSET_POSITION,
            Self::Color => OFFSET_COLOR,
            Self::TexCoord => OFFSET_TEXCOORD,
        }
    }

    /// All three, in the order they are bound.
    pub const ALL: [Attribute; 3] = [Attribute::Position, Attribute::Color, Attribute::TexCoord];
}

/// The GL calls a batch draw needs, as a trait so tests can record them.
pub trait BatchTarget {
    /// Upload `bytes` as the current array buffer's contents.
    fn buffer_data(&mut self, bytes: &[u8]) -> bool;
    fn attribute_pointer(&mut self, index: u32, size: i32, stride: i32, offset: i32) -> bool;
    fn enable_attribute(&mut self, index: u32);
    fn disable_attribute(&mut self, index: u32);
    /// Returns whether the driver accepted the command.
    fn draw_arrays(&mut self, mode: u32, first: i32, count: i32) -> bool;
}

/// What one batch draw did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchReport {
    pub drawn: bool,
    pub vertices: u32,
    /// Attributes that were bound.
    pub attributes: u32,
    /// Attributes the program did not have a location for.
    pub missing_attributes: u32,
}

/// GLES primitive mode for a batch.
pub fn draw_mode(mode: DrawMode) -> u32 {
    match mode {
        DrawMode::Points => 0x0000,
        DrawMode::Lines => 0x0001,
        DrawMode::Triangles => 0x0004,
    }
}

/// Interleave a batch into `FLOATS_PER_VERTEX` floats per vertex.
pub fn pack(batch: &Batch) -> Vec<f32> {
    let mut out = Vec::with_capacity(batch.vertices.len() * FLOATS_PER_VERTEX);
    for Vertex { position, color, tex_coord } in &batch.vertices {
        out.extend_from_slice(position);
        out.extend_from_slice(color);
        out.extend_from_slice(tex_coord);
    }
    out
}

/// Pack, bind and draw `batch` through `target`.
///
/// `locations` are the resolved attribute locations for the program in use; an
/// attribute the program does not have is reported rather than treated as an
/// error, because a shader is free to ignore the colour or the texture
/// coordinate.
pub fn upload<T: BatchTarget + ?Sized>(
    batch: &Batch,
    locations: &[(Attribute, u32)],
    target: &mut T,
) -> BatchReport {
    let count = batch.vertices.len();
    if count == 0 {
        return BatchReport::default();
    }
    // A vertex count of i32::MAX could not be described to GLES's count argument.
    if count > i32::MAX as usize {
        return BatchReport::default();
    }
    let mut report = BatchReport {
        missing_attributes: (Attribute::ALL.len() - locations.len()) as u32,
        ..BatchReport::default()
    };
    if locations.is_empty() {
        return report;
    }

    let packed = pack(batch);
    // SAFETY-free reinterpretation: `pack` produced exactly the floats described
    // by STRIDE_BYTES, and f32 has no padding.
    let bytes = unsafe {
        std::slice::from_raw_parts(packed.as_ptr() as *const u8, std::mem::size_of_val(&packed[..]))
    };
    if !target.buffer_data(bytes) {
        return report;
    }

    // Bind in a stable order so a test (and a driver trace) reads the same way
    // twice.
    let mut bound = [0u32; Attribute::ALL.len()];
    let mut bound_count = 0;
    for attribute in Attribute::ALL {
        let Some((_, index)) = locations.iter().find(|(kind, _)| *kind == attribute) else {
            continue;
        };
        if !target.attribute_pointer(*index, attribute.size(), STRIDE_BYTES, attribute.offset()) {
            continue;
        }
        target.enable_attribute(*index);
        bound[bound_count] = *index;
        bound_count += 1;
    }
    report.attributes = bound_count as u32;
    if bound_count == 0 {
        return report;
    }

    report.drawn = target.draw_arrays(draw_mode(batch.mode), 0, count as i32);
    // Put the vertex state back: a later draw must not inherit our pointers.
    for index in &bound[..bound_count] {
        target.disable_attribute(*index);
    }
    if report.drawn {
        report.vertices = count as u32;
    }
    report
}

/// The GL-backed target. One instance owns the streaming buffer.
#[derive(Debug, Default)]
pub struct GlBatchTarget {
    buffer: u32,
}

impl GlBatchTarget {
    pub fn new() -> Self {
        Self::default()
    }

    /// The buffer object, once one has been created.
    pub fn buffer(&self) -> u32 {
        self.buffer
    }
}

impl BatchTarget for GlBatchTarget {
    fn buffer_data(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        // SAFETY: the callers of `upload_current` guarantee a current context.
        unsafe {
            if self.buffer == 0 {
                let mut id = 0_u32;
                crate::glGenBuffers(1, &mut id);
                if id == 0 {
                    return false;
                }
                self.buffer = id;
            }
            crate::glBindBuffer(GL_ARRAY_BUFFER, self.buffer);
            crate::glBufferData(
                GL_ARRAY_BUFFER,
                bytes.len() as isize,
                bytes.as_ptr() as *const c_void,
                GL_STREAM_DRAW,
            );
        }
        true
    }

    fn attribute_pointer(&mut self, index: u32, size: i32, stride: i32, offset: i32) -> bool {
        // SAFETY: a compatible context is current and the buffer is bound; the
        // offset is a byte offset into it, never a host pointer.
        unsafe {
            crate::glVertexAttribPointer(index, size, GL_FLOAT, 0, stride, offset as usize as *const c_void)
        };
        true
    }

    fn enable_attribute(&mut self, index: u32) {
        // SAFETY: as above.
        unsafe { crate::glEnableVertexAttribArray(index) };
    }

    fn disable_attribute(&mut self, index: u32) {
        // SAFETY: as above.
        unsafe { crate::glDisableVertexAttribArray(index) };
    }

    fn draw_arrays(&mut self, mode: u32, first: i32, count: i32) -> bool {
        // SAFETY: as above. The raw forwarder is used on purpose: the public
        // `glDrawArrays` is the application's interceptor, and re-entering it
        // here would re-run the fixed-function flush and the host's client-array
        // binding on top of the attributes this upload just set.
        let drawn = unsafe { crate::forward_draw_arrays(mode, first, count) };
        // SAFETY: as above; leaving our buffer bound would be visible to the
        // application's own vertex-array calls.
        unsafe { crate::glBindBuffer(GL_ARRAY_BUFFER, 0) };
        drawn
    }
}

thread_local! {
    static TARGET: RefCell<GlBatchTarget> = RefCell::new(GlBatchTarget::new());
    /// `(program, locations)` for the last program this thread drew a batch with.
    static LOCATIONS: RefCell<Option<(u32, Vec<(Attribute, u32)>)>> = const { RefCell::new(None) };
}

/// Attribute locations for `program`, queried once and cached per program.
pub fn resolve_locations(program: u32) -> Vec<(Attribute, u32)> {
    resolve_cached(program, |name| {
        let Ok(name) = std::ffi::CString::new(name) else { return -1 };
        // SAFETY: a context must be current for a query; a missing symbol
        // returns a negative location rather than panicking.
        unsafe { crate::glGetAttribLocation(program, name.as_ptr()) }
    })
}

/// The cached lookup with an injectable query, so the cache and the
/// missing-attribute handling are testable without a GL context.
fn resolve_cached(program: u32, lookup: impl Fn(&str) -> i32) -> Vec<(Attribute, u32)> {
    if let Some((cached_program, cached)) = LOCATIONS.with(|slot| slot.borrow().clone()) {
        if cached_program == program {
            return cached;
        }
    }
    let mut locations = Vec::with_capacity(Attribute::ALL.len());
    for attribute in Attribute::ALL {
        let location = lookup(attribute.name());
        if location >= 0 {
            locations.push((attribute, location as u32));
        }
    }
    LOCATIONS.with(|slot| *slot.borrow_mut() = Some((program, locations.clone())));
    locations
}

/// Drop the cached locations, for example when the program is relinked.
pub fn invalidate_locations() {
    LOCATIONS.with(|slot| *slot.borrow_mut() = None);
}

/// Draw `batch` with the program the draw path currently has bound.
///
/// Flushes fixed-function state first (the same call the application's own draws
/// go through), then binds this batch's attributes over whatever the host had,
/// draws, and restores the vertex state. Returns a report whose `drawn` is false
/// when there is no program, no attribute location, or the driver refused.
pub fn upload_current(batch: &Batch) -> BatchReport {
    let program = crate::draw_path::current_program();
    if program == 0 || batch.vertices.is_empty() {
        return BatchReport::default();
    }
    // Flush uniforms and bind the host's arrays *before* overriding them.
    crate::draw_path::before_draw();
    let locations = resolve_locations(program);
    TARGET.with(|target| upload(batch, &locations, &mut *target.borrow_mut()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Call {
        BufferData(Vec<f32>),
        Pointer { index: u32, size: i32, stride: i32, offset: i32 },
        Enable(u32),
        Disable(u32),
        Draw { mode: u32, first: i32, count: i32 },
    }

    #[derive(Default)]
    struct RecordingTarget {
        calls: Vec<Call>,
        accept_buffer: bool,
        accept_pointer: bool,
        accept_draw: bool,
    }

    impl RecordingTarget {
        fn accepting() -> Self {
            Self { calls: Vec::new(), accept_buffer: true, accept_pointer: true, accept_draw: true }
        }
    }

    impl BatchTarget for RecordingTarget {
        fn buffer_data(&mut self, bytes: &[u8]) -> bool {
            assert_eq!(bytes.len() % 4, 0, "the payload is whole floats");
            let floats: Vec<f32> = bytes
                .chunks_exact(4)
                .map(|chunk| f32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                .collect();
            self.calls.push(Call::BufferData(floats));
            self.accept_buffer
        }

        fn attribute_pointer(&mut self, index: u32, size: i32, stride: i32, offset: i32) -> bool {
            self.calls.push(Call::Pointer { index, size, stride, offset });
            self.accept_pointer
        }

        fn enable_attribute(&mut self, index: u32) {
            self.calls.push(Call::Enable(index));
        }

        fn disable_attribute(&mut self, index: u32) {
            self.calls.push(Call::Disable(index));
        }

        fn draw_arrays(&mut self, mode: u32, first: i32, count: i32) -> bool {
            self.calls.push(Call::Draw { mode, first, count });
            self.accept_draw
        }
    }

    fn vertex(x: f32, r: f32, s: f32) -> Vertex {
        Vertex { position: [x, 0., 0., 1.], color: [r, 0., 0., 1.], tex_coord: [s, 0., 0., 1.] }
    }

    fn triangle() -> Batch {
        Batch {
            mode: DrawMode::Triangles,
            vertices: vec![vertex(0., 1., 0.), vertex(1., 1., 0.5), vertex(2., 1., 1.)],
        }
    }

    fn all_locations() -> Vec<(Attribute, u32)> {
        vec![(Attribute::Position, 3), (Attribute::Color, 4), (Attribute::TexCoord, 5)]
    }

    #[test]
    fn packing_interleaves_position_colour_and_texcoord() {
        let packed = pack(&triangle());
        assert_eq!(packed.len(), 3 * FLOATS_PER_VERTEX);
        assert_eq!(&packed[0..4], &[0., 0., 0., 1.]);
        assert_eq!(&packed[4..8], &[1., 0., 0., 1.]);
        assert_eq!(&packed[8..12], &[0., 0., 0., 1.]);
        assert_eq!(&packed[12..16], &[1., 0., 0., 1.], "the second vertex starts at 12 floats");
        assert_eq!(&packed[24..28], &[2., 0., 0., 1.], "and the third at 24");
        assert_eq!(STRIDE_BYTES, 48);
        assert_eq!(Attribute::Position.offset(), 0);
        assert_eq!(Attribute::Color.offset(), 16);
        assert_eq!(Attribute::TexCoord.offset(), 32);
    }

    #[test]
    fn draw_modes_match_gles() {
        assert_eq!(draw_mode(DrawMode::Points), 0x0000);
        assert_eq!(draw_mode(DrawMode::Lines), 0x0001);
        assert_eq!(draw_mode(DrawMode::Triangles), 0x0004);
    }

    #[test]
    fn a_batch_binds_its_attributes_draws_and_cleans_up() {
        let mut target = RecordingTarget::accepting();
        let report = upload(&triangle(), &all_locations(), &mut target);

        assert!(report.drawn);
        assert_eq!(report.vertices, 3);
        assert_eq!(report.attributes, 3);
        assert_eq!(report.missing_attributes, 0);

        let pointers: Vec<_> = target
            .calls
            .iter()
            .filter_map(|call| match call {
                Call::Pointer { index, size, stride, offset } => Some((*index, *size, *stride, *offset)),
                _ => None,
            })
            .collect();
        assert_eq!(
            pointers,
            vec![(3, 4, STRIDE_BYTES, 0), (4, 4, STRIDE_BYTES, 16), (5, 4, STRIDE_BYTES, 32)],
            "attributes are bound in a stable order with byte offsets"
        );
        // Upload, then bind, then draw, then release.
        assert!(matches!(target.calls[0], Call::BufferData(_)));
        assert_eq!(target.calls[1], Call::Pointer { index: 3, size: 4, stride: STRIDE_BYTES, offset: 0 });
        assert_eq!(target.calls[2], Call::Enable(3));
        assert_eq!(
            target.calls.last(),
            Some(&Call::Disable(5)),
            "the last array bound is the first released"
        );
        assert_eq!(
            target.calls.iter().filter(|call| matches!(call, Call::Disable(_))).count(),
            3,
            "every enabled array is disabled again"
        );
    }

    #[test]
    fn missing_attributes_are_reported_but_the_rest_still_draws() {
        let mut target = RecordingTarget::accepting();
        // A shader that only consumes positions.
        let report = upload(&triangle(), &[(Attribute::Position, 0)], &mut target);

        assert!(report.drawn, "one attribute is enough to draw");
        assert_eq!(report.attributes, 1);
        assert_eq!(report.missing_attributes, 2);
        assert_eq!(report.vertices, 3);
    }

    #[test]
    fn an_empty_batch_does_nothing() {
        let mut target = RecordingTarget::accepting();
        let batch = Batch { mode: DrawMode::Lines, vertices: Vec::new() };
        assert_eq!(upload(&batch, &all_locations(), &mut target), BatchReport::default());
        assert!(target.calls.is_empty());
    }

    #[test]
    fn no_locations_means_no_draw() {
        let mut target = RecordingTarget::accepting();
        let report = upload(&triangle(), &[], &mut target);
        assert!(!report.drawn);
        assert_eq!(report.missing_attributes, 3);
        assert!(target.calls.iter().all(|call| !matches!(call, Call::Draw { .. })), "nothing was drawn");
    }

    #[test]
    fn a_refused_upload_or_draw_is_reported_and_still_cleans_up() {
        let mut refused_buffer = RecordingTarget { accept_buffer: false, ..RecordingTarget::accepting() };
        let report = upload(&triangle(), &all_locations(), &mut refused_buffer);
        assert!(!report.drawn);
        assert_eq!(report.vertices, 0);
        assert!(refused_buffer.calls.iter().all(|call| !matches!(call, Call::Draw { .. })));

        let mut refused_draw = RecordingTarget { accept_draw: false, ..RecordingTarget::accepting() };
        let report = upload(&triangle(), &all_locations(), &mut refused_draw);
        assert!(!report.drawn, "a refused draw is not reported as drawn");
        assert_eq!(report.vertices, 0);
        assert_eq!(
            refused_draw.calls.iter().filter(|call| matches!(call, Call::Disable(_))).count(),
            3,
            "the arrays are released even when the draw fails"
        );

        let mut refused_pointer = RecordingTarget { accept_pointer: false, ..RecordingTarget::accepting() };
        let report = upload(&triangle(), &all_locations(), &mut refused_pointer);
        assert!(!report.drawn, "no attribute could be bound");
        assert_eq!(report.attributes, 0);
    }

    #[test]
    fn attribute_names_match_the_generated_shader() {
        // The uploader binds by name; the generator declares the same names.
        let shader = crate::fixed_shader::generate(crate::fixed_shader::FixedFeatures {
            textured: true,
            ..crate::fixed_shader::FixedFeatures::default()
        });
        for attribute in Attribute::ALL {
            assert!(
                shader.attributes.contains(&attribute.name()),
                "{} is bound but never declared",
                attribute.name()
            );
        }
    }

    #[test]
    fn locations_are_queried_once_per_program_and_missing_ones_are_skipped() {
        invalidate_locations();
        let queries = std::cell::Cell::new(0_usize);
        let lookup = |name: &str| {
            queries.set(queries.get() + 1);
            match name {
                "proton_Vertex" => 3,
                "proton_ColorIn" => 7,
                // A shader may not consume the texture coordinate at all.
                _ => -1,
            }
        };
        let first = resolve_cached(11, lookup);
        assert_eq!(first, vec![(Attribute::Position, 3), (Attribute::Color, 7)]);
        assert_eq!(queries.get(), 3, "every attribute is queried once");

        // The second call for the same program is served from the cache.
        let second = resolve_cached(11, |_| {
            queries.set(queries.get() + 100);
            9
        });
        assert_eq!(second, first);
        assert_eq!(queries.get(), 3, "a cached program is not re-queried");

        // A different program is queried again.
        let other = resolve_cached(12, |_| {
            queries.set(queries.get() + 1);
            1
        });
        assert_eq!(other.len(), 3, "this program has every attribute");
        assert_eq!(queries.get(), 6, "a new program re-queries all three names");
        invalidate_locations();
    }
}
