//! Submitting a [`DrawPlan`] to a GL program.
//!
//! [`fixed_state`](crate::fixed_state) derives the values a translated shader
//! needs; this module resolves `proton_*` uniform/attribute locations for the
//! current program (cached per program) and hands the values to a
//! [`UniformSink`]. The sink is the only place that touches GL, so the logic
//! here — caching, array packing, missing-location handling — is testable with a
//! recording sink and no context at all.
//!
//! The GL-backed sink and the `glUniform*` entry points are not implemented yet:
//! this is the mechanism, not the live path.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;

use crate::fixed_state::{
    plan_attributes, plan_uniforms, AttributeBinding, AttributeValue, DrawPlan, FixedState,
    UniformValue,
};
use crate::glsl::Stage;

/// The GL operations uploading a plan needs. Implemented by the real GLES
/// bridge and by recording sinks in tests.
pub trait UniformSink {
    /// `glGetUniformLocation`; `None` when the symbol is unavailable.
    fn get_uniform_location(&mut self, name: &str) -> Option<i32>;
    /// `glGetAttribLocation`; `None` when the symbol is unavailable.
    fn get_attrib_location(&mut self, name: &str) -> Option<u32>;
    fn uniform_matrix4fv(&mut self, location: i32, count: usize, values: &[f32]);
    fn uniform_matrix3fv(&mut self, location: i32, count: usize, values: &[f32]);
    /// Upload `values.len() / 4` consecutive `vec4`s, starting at `location`.
    fn uniform4fv(&mut self, location: i32, values: &[f32]);
    fn uniform1f(&mut self, location: i32, value: f32);
    fn uniform1i(&mut self, location: i32, value: i32);
    /// `glVertexAttrib4f`, for values that come from current state.
    fn vertex_attrib4f(&mut self, index: u32, values: &[f32]);
}

/// Per-program location cache. Locations belong to a program, so switching
/// programs invalidates them; a relink requires [`ProgramCache::invalidate`].
#[derive(Debug, Default)]
pub struct ProgramCache {
    program: u32,
    uniforms: HashMap<&'static str, Option<i32>>,
    attributes: HashMap<&'static str, Option<u32>>,
}

impl ProgramCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn program(&self) -> u32 {
        self.program
    }

    /// Select the program whose locations are cached, clearing them on change.
    pub fn select(&mut self, program: u32) {
        if self.program != program {
            self.program = program;
            self.invalidate();
        }
    }

    /// Drop cached locations, for example after the program is relinked.
    pub fn invalidate(&mut self) {
        self.uniforms.clear();
        self.attributes.clear();
    }

    pub fn cached_uniforms(&self) -> usize {
        self.uniforms.len()
    }

    fn uniform_location(&mut self, sink: &mut dyn UniformSink, name: &'static str) -> Option<i32> {
        if let Some(cached) = self.uniforms.get(name) {
            return *cached;
        }
        let location = sink.get_uniform_location(name);
        self.uniforms.insert(name, location);
        location
    }

    fn attrib_location(&mut self, sink: &mut dyn UniformSink, name: &'static str) -> Option<u32> {
        if let Some(cached) = self.attributes.get(name) {
            return *cached;
        }
        let location = sink.get_attrib_location(name);
        self.attributes.insert(name, location);
        location
    }
}

/// What happened while uploading, so a host can log rather than guess.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UploadReport {
    pub uniforms_uploaded: usize,
    pub attributes_uploaded: usize,
    /// Declared by the shader source but absent from the linked program: the
    /// compiler removed them as unused, so there is nothing to upload.
    pub missing_uniforms: Vec<&'static str>,
    pub missing_attributes: Vec<&'static str>,
    /// Attributes that must be supplied by the draw call, not current state.
    pub per_vertex_attributes: Vec<&'static str>,
    pub normal_singular: bool,
}

impl UploadReport {
    /// True when every value that needed uploading reached the program.
    pub fn is_clean(&self) -> bool {
        self.missing_uniforms.is_empty() && self.missing_attributes.is_empty()
    }
}

/// Upload every binding in `plan` for the program currently selected in `cache`.
pub fn upload_plan(
    plan: &DrawPlan,
    sink: &mut dyn UniformSink,
    cache: &mut ProgramCache,
) -> UploadReport {
    let mut report = UploadReport {
        normal_singular: plan.normal_singular,
        ..UploadReport::default()
    };

    for binding in &plan.uniforms {
        let location = match cache.uniform_location(sink, binding.name) {
            Some(location) if location >= 0 => location,
            // -1 means the program does not have the uniform active.
            _ => {
                report.missing_uniforms.push(binding.name);
                continue;
            }
        };
        match &binding.value {
            UniformValue::Mat4(values) => sink.uniform_matrix4fv(location, 1, values),
            UniformValue::Mat4Array(matrices) => {
                let mut flat = Vec::with_capacity(matrices.len() * 16);
                for matrix in matrices {
                    flat.extend_from_slice(matrix);
                }
                sink.uniform_matrix4fv(location, matrices.len(), &flat);
            }
            UniformValue::Mat3(values) => sink.uniform_matrix3fv(location, 1, values),
            UniformValue::Vec4(values) => sink.uniform4fv(location, values),
            UniformValue::Vec4Array(vectors) => {
                let mut flat = Vec::with_capacity(vectors.len() * 4);
                for vector in vectors {
                    flat.extend_from_slice(vector);
                }
                sink.uniform4fv(location, &flat);
            }
            UniformValue::Float(value) => sink.uniform1f(location, *value),
            UniformValue::Int(value) => sink.uniform1i(location, *value),
        }
        report.uniforms_uploaded += 1;
    }

    for binding in &plan.attributes {
        match binding.value {
            AttributeValue::PerVertex => report.per_vertex_attributes.push(binding.name),
            AttributeValue::Current(values) => {
                let index = match cache.attrib_location(sink, binding.name) {
                    Some(index) => index,
                    None => {
                        report.missing_attributes.push(binding.name);
                        continue;
                    }
                };
                sink.vertex_attrib4f(index, &values);
                report.attributes_uploaded += 1;
            }
        }
    }

    report
}

/// Convenience wrapper for a single attribute binding.
pub fn attribute_index(
    binding: &AttributeBinding,
    sink: &mut dyn UniformSink,
    cache: &mut ProgramCache,
) -> Option<u32> {
    cache.attrib_location(sink, binding.name)
}

/// Every compatibility uniform the matrix/attribute half of a translated shader
/// can declare. The lighting, fog and alpha-test uniforms of the fixed-function
/// shader live in `lighting`, `fog` and `alpha_test`.
pub const COMPAT_UNIFORMS: [&str; 5] = [
    "proton_ModelViewMatrix",
    "proton_ProjectionMatrix",
    "proton_ModelViewProjectionMatrix",
    "proton_NormalMatrix",
    "proton_TextureMatrix",
];

/// Every compatibility attribute a translated vertex shader can declare.
pub const COMPAT_ATTRIBUTES: [&str; 11] = [
    "proton_Vertex",
    "proton_Normal",
    "proton_ColorIn",
    "proton_MultiTexCoord0",
    "proton_MultiTexCoord1",
    "proton_MultiTexCoord2",
    "proton_MultiTexCoord3",
    "proton_MultiTexCoord4",
    "proton_MultiTexCoord5",
    "proton_MultiTexCoord6",
    "proton_MultiTexCoord7",
];

thread_local! {
    /// Location cache for the program last flushed on this thread.
    static CACHE: RefCell<ProgramCache> = RefCell::new(ProgramCache::new());
}

/// Drop cached locations, for example when the current context changes.
pub fn invalidate_cache() {
    CACHE.with(|cache| cache.borrow_mut().invalidate());
}

/// GL-backed sink: resolves locations for `program` and uploads through the
/// crate's existing GLES forwarders.
pub struct GlSink {
    pub program: u32,
}

impl UniformSink for GlSink {
    fn get_uniform_location(&mut self, name: &str) -> Option<i32> {
        let name = CString::new(name).ok()?;
        // SAFETY: a GLES context must be current (documented on the callers).
        Some(unsafe { crate::glGetUniformLocation(self.program, name.as_ptr()) })
    }

    fn get_attrib_location(&mut self, name: &str) -> Option<u32> {
        let name = CString::new(name).ok()?;
        // SAFETY: as above.
        let index = unsafe { crate::glGetAttribLocation(self.program, name.as_ptr()) };
        (index >= 0).then_some(index as u32)
    }

    fn uniform_matrix4fv(&mut self, location: i32, count: usize, values: &[f32]) {
        // SAFETY: values holds exactly count * 16 floats from the plan.
        unsafe { crate::glUniformMatrix4fv(location, count as i32, 0, values.as_ptr()) }
    }

    fn uniform_matrix3fv(&mut self, location: i32, count: usize, values: &[f32]) {
        // SAFETY: values holds exactly count * 9 floats from the plan.
        unsafe { crate::glUniformMatrix3fv(location, count as i32, 0, values.as_ptr()) }
    }

    fn uniform4fv(&mut self, location: i32, values: &[f32]) {
        // A vec4 array arrives flattened: one element per four floats.
        let count = values.len() / 4;
        if count == 0 {
            return;
        }
        // SAFETY: values holds exactly count * 4 floats from the plan.
        unsafe { crate::glUniform4fv(location, count as i32, values.as_ptr()) }
    }

    fn uniform1f(&mut self, location: i32, value: f32) {
        // SAFETY: a GLES context must be current.
        unsafe { crate::glUniform1f(location, value) }
    }

    fn uniform1i(&mut self, location: i32, value: i32) {
        // SAFETY: a GLES context must be current.
        unsafe { crate::glUniform1i(location, value) }
    }

    fn vertex_attrib4f(&mut self, index: u32, values: &[f32]) {
        if values.len() >= 4 {
            // SAFETY: a GLES context must be current.
            unsafe { crate::glVertexAttrib4f(index, values[0], values[1], values[2], values[3]) }
        }
    }
}

/// Build the plan from the current thread's state and upload it to `program`.
///
/// Returns the number of uniforms uploaded. Zero usually means the program has no
/// translated `proton_*` uniforms, or no GLES context is current.
///
/// # Safety
/// A GLES context must be current on this thread and `program` must be the
/// program that will draw next.
pub unsafe fn flush_current(program: u32) -> i32 {
    let snapshot = crate::fixed_state::snapshot();
    let derived = snapshot.derive();
    let plan = DrawPlan {
        stage: Stage::Vertex,
        uniforms: plan_uniforms(&COMPAT_UNIFORMS, &derived),
        attributes: plan_attributes(&COMPAT_ATTRIBUTES, snapshot.attributes()),
        normal_singular: derived.normal_singular,
    };
    let mut sink = GlSink { program };
    let report = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.select(program);
        upload_plan(&plan, &mut sink, &mut cache)
    });
    if report.normal_singular {
        // Normals are undefined for a singular modelview; make it visible instead
        // of shading with an identity normal matrix as if nothing happened.
        crate::record_error_code(GL_INVALID_OPERATION);
    }
    report.uniforms_uploaded as i32
}

const GL_INVALID_OPERATION: u32 = 0x0502;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixed_state::{plan_attributes, plan_uniforms, FixedState};
    use crate::glsl::Stage;

    #[derive(Debug, PartialEq)]
    enum Call {
        Matrix4 { location: i32, count: usize, values: Vec<f32> },
        Matrix3 { location: i32, values: Vec<f32> },
        Vec4 { location: i32, values: Vec<f32> },
        Float { location: i32, value: f32 },
        Int { location: i32, value: i32 },
        Attrib4 { index: u32, values: Vec<f32> },
    }

    struct RecordingSink {
        uniforms: HashMap<String, i32>,
        attributes: HashMap<String, u32>,
        calls: Vec<Call>,
        uniform_queries: usize,
        attrib_queries: usize,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                uniforms: HashMap::new(),
                attributes: HashMap::new(),
                calls: Vec::new(),
                uniform_queries: 0,
                attrib_queries: 0,
            }
        }

        fn with_uniform(mut self, name: &str, location: i32) -> Self {
            self.uniforms.insert(name.to_string(), location);
            self
        }

        fn with_attrib(mut self, name: &str, index: u32) -> Self {
            self.attributes.insert(name.to_string(), index);
            self
        }
    }

    impl UniformSink for RecordingSink {
        fn get_uniform_location(&mut self, name: &str) -> Option<i32> {
            self.uniform_queries += 1;
            Some(self.uniforms.get(name).copied().unwrap_or(-1))
        }

        fn get_attrib_location(&mut self, name: &str) -> Option<u32> {
            self.attrib_queries += 1;
            self.attributes.get(name).copied()
        }

        fn uniform_matrix4fv(&mut self, location: i32, count: usize, values: &[f32]) {
            self.calls.push(Call::Matrix4 { location, count, values: values.to_vec() });
        }

        fn uniform_matrix3fv(&mut self, location: i32, count: usize, values: &[f32]) {
            assert_eq!(count, 1, "the sink only handles single matrices here");
            self.calls.push(Call::Matrix3 { location, values: values.to_vec() });
        }

        fn uniform4fv(&mut self, location: i32, values: &[f32]) {
            self.calls.push(Call::Vec4 { location, values: values.to_vec() });
        }

        fn uniform1f(&mut self, location: i32, value: f32) {
            self.calls.push(Call::Float { location, value });
        }

        fn uniform1i(&mut self, location: i32, value: i32) {
            self.calls.push(Call::Int { location, value });
        }

        fn vertex_attrib4f(&mut self, index: u32, values: &[f32]) {
            self.calls.push(Call::Attrib4 { index, values: values.to_vec() });
        }
    }

    fn plan_with_state() -> DrawPlan {
        let mut state = FixedState::new();
        state.translate(2.0, 1.0, -10.0);
        state.set_color([0.5, 0.25, 1.0, 1.0]);
        let derived = state.derive();
        DrawPlan {
            stage: Stage::Vertex,
            uniforms: plan_uniforms(
                &["proton_ModelViewMatrix", "proton_TextureMatrix"],
                &derived,
            ),
            attributes: plan_attributes(&["proton_Vertex", "proton_ColorIn"], state.attributes()),
            normal_singular: derived.normal_singular,
        }
    }

    #[test]
    fn matrices_and_arrays_reach_the_program() {
        let mut sink = RecordingSink::new()
            .with_uniform("proton_ModelViewMatrix", 3)
            .with_uniform("proton_TextureMatrix", 7)
            .with_attrib("proton_ColorIn", 4);
        let mut cache = ProgramCache::new();
        let plan = plan_with_state();

        let report = upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(report.uniforms_uploaded, 2);
        assert_eq!(report.missing_uniforms, Vec::<&str>::new());
        assert_eq!(report.missing_attributes, Vec::<&str>::new());
        assert!(report.is_clean());

        assert_eq!(
            sink.calls[0],
            Call::Matrix4 {
                location: 3,
                count: 1,
                values: vec![1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 1.0, -10.0, 1.0],
            }
        );
        match &sink.calls[1] {
            Call::Matrix4 { location, count, values } => {
                assert_eq!(*location, 7);
                assert_eq!(*count, 8, "one mat4 per texture unit");
                assert_eq!(values.len(), 128);
            }
            other => panic!("expected a matrix array upload, got {other:?}"),
        }
    }

    #[test]
    fn per_vertex_attributes_are_reported_not_uploaded() {
        let mut sink = RecordingSink::new()
            .with_attrib("proton_ColorIn", 4);
        let mut cache = ProgramCache::new();
        let plan = plan_with_state();

        let report = upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(report.per_vertex_attributes, vec!["proton_Vertex"]);
        assert_eq!(report.attributes_uploaded, 1);
        assert_eq!(sink.calls, vec![Call::Attrib4 { index: 4, values: vec![0.5, 0.25, 1.0, 1.0] }]);
    }

    #[test]
    fn uniforms_the_program_optimised_out_are_reported() {
        let mut sink = RecordingSink::new(); // resolves every location to -1
        let mut cache = ProgramCache::new();
        let plan = plan_with_state();

        let report = upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(report.uniforms_uploaded, 0);
        assert_eq!(report.missing_uniforms.len(), 2);
        assert!(sink.calls.is_empty(), "nothing should be uploaded at location -1");
        assert!(!report.is_clean());
    }

    #[test]
    fn attribute_locations_that_do_not_exist_are_reported() {
        let mut sink = RecordingSink::new();
        let mut cache = ProgramCache::new();
        let plan = plan_with_state();

        let report = upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(report.missing_attributes, vec!["proton_ColorIn"]);
        assert_eq!(report.attributes_uploaded, 0);
        assert!(!report.is_clean());
    }

    #[test]
    fn locations_are_queried_once_per_program() {
        let mut sink = RecordingSink::new()
            .with_uniform("proton_ModelViewMatrix", 3)
            .with_attrib("proton_ColorIn", 4);
        let mut cache = ProgramCache::new();
        cache.select(42);
        let plan = plan_with_state();

        upload_plan(&plan, &mut sink, &mut cache);
        let first_uniform_queries = sink.uniform_queries;
        let first_attrib_queries = sink.attrib_queries;
        assert_eq!(cache.cached_uniforms(), 2);

        upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(sink.uniform_queries, first_uniform_queries, "cache must avoid re-querying");
        assert_eq!(sink.attrib_queries, first_attrib_queries);
        assert_eq!(cache.program(), 42);
    }

    #[test]
    fn switching_or_relinking_a_program_clears_the_cache() {
        let mut sink = RecordingSink::new().with_uniform("proton_ModelViewMatrix", 3);
        let mut cache = ProgramCache::new();
        let plan = plan_with_state();

        cache.select(1);
        upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(cache.cached_uniforms(), 2);

        // Re-selecting the same program keeps the cache.
        cache.select(1);
        assert_eq!(cache.cached_uniforms(), 2);

        // A different program starts empty.
        cache.select(2);
        assert_eq!(cache.cached_uniforms(), 0);

        upload_plan(&plan, &mut sink, &mut cache);
        cache.invalidate();
        assert_eq!(cache.cached_uniforms(), 0);
    }

    #[test]
    fn singular_normals_are_flagged_in_the_report() {
        let mut state = FixedState::new();
        state.scale(0.0, 1.0, 1.0);
        let derived = state.derive();
        let plan = DrawPlan {
            stage: Stage::Vertex,
            uniforms: plan_uniforms(&["proton_NormalMatrix"], &derived),
            attributes: Vec::new(),
            normal_singular: derived.normal_singular,
        };

        let mut sink = RecordingSink::new().with_uniform("proton_NormalMatrix", 9);
        let mut cache = ProgramCache::new();
        let report = upload_plan(&plan, &mut sink, &mut cache);
        assert!(report.normal_singular);
        assert_eq!(
            sink.calls,
            vec![Call::Matrix3 {
                location: 9,
                values: vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            }]
        );
    }

    #[test]
    fn scalar_and_vector_uniforms_use_the_right_entry_points() {
        let plan = DrawPlan {
            stage: Stage::Fragment,
            uniforms: vec![
                crate::fixed_state::UniformBinding {
                    name: "uTint",
                    value: UniformValue::Vec4([1.0, 0.5, 0.25, 1.0]),
                },
                crate::fixed_state::UniformBinding {
                    name: "uTime",
                    value: UniformValue::Float(1.5),
                },
            ],
            attributes: Vec::new(),
            normal_singular: false,
        };
        let mut sink = RecordingSink::new()
            .with_uniform("uTint", 1)
            .with_uniform("uTime", 2);
        let mut cache = ProgramCache::new();
        upload_plan(&plan, &mut sink, &mut cache);
        assert_eq!(
            sink.calls,
            vec![
                Call::Vec4 { location: 1, values: vec![1.0, 0.5, 0.25, 1.0] },
                Call::Float { location: 2, value: 1.5 },
            ]
        );
    }
}
