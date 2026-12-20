//! Desktop GL client arrays mapped onto GLES vertex attributes.
//!
//! Desktop GL 1.x lets an application describe vertex data in client memory with
//! `glVertexPointer`, `glNormalPointer`, `glColorPointer` and
//! `glTexCoordPointer`, enabled through `glEnableClientState`, and then draw with
//! `glDrawArrays`/`glDrawElements`. GLES has no such calls: it wants
//! `glVertexAttribPointer` against an attribute location in the current program.
//!
//! This module owns the client-array state and maps it onto the `proton_*`
//! attributes that translated shaders declare. `glDrawArrays`/`glDrawElements`
//! bind the enabled arrays before each draw (see `draw_path`), so `proton_Vertex`
//! finally carries per-vertex positions; attributes that are disabled fall back
//! to the constant current values from [`fixed_state`](crate::fixed_state).
//!
//! Limitations, stated plainly:
//!
//! * Doubles and packed types (`GL_2_BYTES`, `GL_DOUBLE`, …) are reported as
//!   unsupported rather than converted, and their attribute is disabled so stale
//!   state cannot leak into the next draw.
//! * Pointers are passed to GLES as client memory. That is legal in GLES 2/3 when
//!   no buffer is bound to `GL_ARRAY_BUFFER`, but a driver that refuses client
//!   arrays will need a packing path, which is not implemented here.
//! * Edge flags, secondary colours, fog coordinates and index arrays
//!   (`glDrawElements` with a client index pointer) still travel through the
//!   host's own GLES submission.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

#[cfg(feature = "experimental-fixed-state")]
use crate::display_list::ListOp;
use crate::fixed_state::CurrentAttributes;

pub const GL_VERTEX_ARRAY: u32 = 0x8074;
pub const GL_NORMAL_ARRAY: u32 = 0x8075;
pub const GL_COLOR_ARRAY: u32 = 0x8076;
pub const GL_FOG_COORD_ARRAY: u32 = 0x8457;
pub const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
pub const GL_TEXTURE0: u32 = 0x84C0;

/// Desktop GL scalar types.
pub const GL_BYTE: u32 = 0x1400;
pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub const GL_SHORT: u32 = 0x1402;
pub const GL_UNSIGNED_SHORT: u32 = 0x1403;
pub const GL_INT: u32 = 0x1404;
pub const GL_UNSIGNED_INT: u32 = 0x1405;
pub const GL_FLOAT: u32 = 0x1406;
pub const GL_DOUBLE: u32 = 0x140A;
pub const GL_HALF_FLOAT: u32 = 0x140B;

pub const MAX_TEXTURE_UNITS: usize = 8;

/// Which client array a call refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayKind {
    Vertex,
    Normal,
    Color,
    TexCoord(usize),
}

impl ArrayKind {
    /// Decode a `glEnableClientState` capability, for the active client unit.
    pub fn from_capability(capability: u32, client_unit: usize) -> Option<ArrayKind> {
        match capability {
            GL_VERTEX_ARRAY => Some(ArrayKind::Vertex),
            GL_NORMAL_ARRAY => Some(ArrayKind::Normal),
            GL_COLOR_ARRAY => Some(ArrayKind::Color),
            GL_TEXTURE_COORD_ARRAY => Some(ArrayKind::TexCoord(client_unit)),
            _ => None,
        }
    }

    /// The compatibility attribute this array feeds, if any.
    pub fn attribute_name(self) -> Option<&'static str> {
        match self {
            ArrayKind::Vertex => Some("proton_Vertex"),
            ArrayKind::Normal => Some("proton_Normal"),
            ArrayKind::Color => Some("proton_ColorIn"),
            ArrayKind::TexCoord(unit) => TEX_COORD_NAMES.get(unit).copied(),
        }
    }
}

const TEX_COORD_NAMES: [&str; MAX_TEXTURE_UNITS] = [
    "proton_MultiTexCoord0",
    "proton_MultiTexCoord1",
    "proton_MultiTexCoord2",
    "proton_MultiTexCoord3",
    "proton_MultiTexCoord4",
    "proton_MultiTexCoord5",
    "proton_MultiTexCoord6",
    "proton_MultiTexCoord7",
];

/// One client array's GL state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientArray {
    pub enabled: bool,
    pub size: i32,
    pub gl_type: u32,
    pub stride: i32,
    pub pointer: usize,
}

impl ClientArray {
    fn new(default_size: i32) -> Self {
        Self {
            enabled: false,
            size: default_size,
            gl_type: GL_FLOAT,
            stride: 0,
            pointer: 0,
        }
    }

    fn describe(&mut self, size: i32, gl_type: u32, stride: i32, pointer: usize) {
        // Desktop GL accepts 1..=4 components; clamp instead of forwarding junk.
        self.size = size.clamp(1, 4);
        self.gl_type = gl_type;
        self.stride = stride.max(0);
        self.pointer = pointer;
    }
}

/// All client arrays plus the client-active texture unit.
#[derive(Clone, Debug)]
pub struct ClientArrays {
    vertex: ClientArray,
    normal: ClientArray,
    color: ClientArray,
    tex_coord: [ClientArray; MAX_TEXTURE_UNITS],
    client_unit: usize,
}

impl Default for ClientArrays {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientArrays {
    pub fn new() -> Self {
        Self {
            vertex: ClientArray::new(4),
            normal: ClientArray::new(3),
            color: ClientArray::new(4),
            tex_coord: [ClientArray::new(4); MAX_TEXTURE_UNITS],
            client_unit: 0,
        }
    }

    pub fn client_unit(&self) -> usize {
        self.client_unit
    }

    /// `glClientActiveTexture`; selects the unit `glTexCoordPointer` targets.
    pub fn set_client_unit(&mut self, unit: usize) -> bool {
        if unit >= MAX_TEXTURE_UNITS {
            return false;
        }
        self.client_unit = unit;
        true
    }

    pub fn get(&self, kind: ArrayKind) -> ClientArray {
        match kind {
            ArrayKind::Vertex => self.vertex,
            ArrayKind::Normal => self.normal,
            ArrayKind::Color => self.color,
            ArrayKind::TexCoord(unit) => self.tex_coord[unit.min(MAX_TEXTURE_UNITS - 1)],
        }
    }

    fn get_mut(&mut self, kind: ArrayKind) -> Option<&mut ClientArray> {
        match kind {
            ArrayKind::Vertex => Some(&mut self.vertex),
            ArrayKind::Normal => Some(&mut self.normal),
            ArrayKind::Color => Some(&mut self.color),
            ArrayKind::TexCoord(unit) => self.tex_coord.get_mut(unit),
        }
    }

    pub fn set_enabled(&mut self, kind: ArrayKind, enabled: bool) {
        if let Some(array) = self.get_mut(kind) {
            array.enabled = enabled;
        }
    }

    pub fn is_enabled(&self, kind: ArrayKind) -> bool {
        self.get(kind).enabled
    }

    /// Pointer state behind `glVertexPointer`/`glNormalPointer`/…; `size` is
    /// ignored for arrays that always have three components.
    pub fn set_pointer(&mut self, kind: ArrayKind, size: i32, gl_type: u32, stride: i32, pointer: usize) {
        if let Some(array) = self.get_mut(kind) {
            array.describe(size, gl_type, stride, pointer);
        }
    }

    /// Enabled arrays, in a stable order.
    pub fn enabled(&self) -> Vec<(ArrayKind, ClientArray)> {
        let mut out = Vec::new();
        for kind in [ArrayKind::Vertex, ArrayKind::Normal, ArrayKind::Color]
            .into_iter()
            .chain((0..MAX_TEXTURE_UNITS).map(ArrayKind::TexCoord))
        {
            let array = self.get(kind);
            if array.enabled {
                out.push((kind, array));
            }
        }
        out
    }
}

/// How a desktop type is submitted to GLES.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttributeFormat {
    pub gles_type: u32,
    pub normalized: bool,
}

/// Map a desktop scalar type to a GLES attribute type.
///
/// Returns `None` for types GLES cannot consume directly (doubles, packed byte
/// types, edge flags). Converting those needs a copy, which is not implemented.
pub fn attribute_format(gl_type: u32) -> Option<AttributeFormat> {
    let format = match gl_type {
        GL_FLOAT => AttributeFormat { gles_type: GL_FLOAT, normalized: false },
        GL_BYTE => AttributeFormat { gles_type: GL_BYTE, normalized: true },
        GL_UNSIGNED_BYTE => AttributeFormat { gles_type: GL_UNSIGNED_BYTE, normalized: true },
        GL_SHORT => AttributeFormat { gles_type: GL_SHORT, normalized: true },
        GL_UNSIGNED_SHORT => AttributeFormat { gles_type: GL_UNSIGNED_SHORT, normalized: true },
        GL_INT => AttributeFormat { gles_type: GL_INT, normalized: false },
        GL_UNSIGNED_INT => AttributeFormat { gles_type: GL_UNSIGNED_INT, normalized: false },
        GL_HALF_FLOAT => AttributeFormat { gles_type: GL_HALF_FLOAT, normalized: false },
        _ => return None,
    };
    Some(format)
}

/// The GL operations binding client arrays need.
pub trait AttributeBinder {
    fn get_attrib_location(&mut self, name: &str) -> Option<u32>;
    fn vertex_attrib_pointer(
        &mut self,
        index: u32,
        size: i32,
        gl_type: u32,
        normalized: bool,
        stride: i32,
        pointer: usize,
    );
    fn enable_vertex_attrib_array(&mut self, index: u32);
    fn disable_vertex_attrib_array(&mut self, index: u32);
    /// Constant value for an attribute with no enabled array.
    fn vertex_attrib4f(&mut self, index: u32, values: &[f32]);
}

/// Attribute locations for one program.
#[derive(Debug, Default)]
pub struct AttributeLocations {
    locations: HashMap<&'static str, Option<u32>>,
}

impl AttributeLocations {
    pub fn clear(&mut self) {
        self.locations.clear();
    }

    pub fn cached(&self) -> usize {
        self.locations.len()
    }

    fn get(&mut self, binder: &mut dyn AttributeBinder, name: &'static str) -> Option<u32> {
        if let Some(cached) = self.locations.get(name) {
            return *cached;
        }
        let location = binder.get_attrib_location(name);
        self.locations.insert(name, location);
        location
    }
}

/// What happened while binding attributes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArrayReport {
    pub arrays_bound: Vec<&'static str>,
    pub constants_set: Vec<&'static str>,
    /// Declared by the shader but absent from the program, or with no data.
    pub missing: Vec<&'static str>,
    /// Arrays whose type GLES cannot take directly.
    pub unsupported: Vec<&'static str>,
}

impl ArrayReport {
    pub fn bound(&self) -> usize {
        self.arrays_bound.len()
    }
}

fn constant_for(kind: ArrayKind, attributes: &CurrentAttributes) -> Option<[f32; 4]> {
    match kind {
        // Positions have no constant meaning in desktop GL.
        ArrayKind::Vertex => None,
        ArrayKind::Normal => {
            let [x, y, z] = attributes.normal;
            Some([x, y, z, 1.0])
        }
        ArrayKind::Color => Some(attributes.color),
        ArrayKind::TexCoord(unit) => {
            let [s, t, r, q] = attributes.tex_coord[unit.min(MAX_TEXTURE_UNITS - 1)];
            Some([s as f32, t as f32, r as f32, q as f32])
        }
    }
}

/// Bind every compatibility attribute for the current program: enabled arrays as
/// attribute pointers, disabled ones as constants from current state.
pub fn bind_arrays(
    arrays: &ClientArrays,
    attributes: &CurrentAttributes,
    binder: &mut dyn AttributeBinder,
    locations: &mut AttributeLocations,
) -> ArrayReport {
    let mut report = ArrayReport::default();

    for kind in [ArrayKind::Vertex, ArrayKind::Normal, ArrayKind::Color]
        .into_iter()
        .chain((0..MAX_TEXTURE_UNITS).map(ArrayKind::TexCoord))
    {
        let Some(name) = kind.attribute_name() else { continue };
        let Some(location) = locations.get(binder, name) else {
            report.missing.push(name);
            continue;
        };

        let array = arrays.get(kind);
        if array.enabled {
            if array.pointer == 0 {
                report.missing.push(name);
                binder.disable_vertex_attrib_array(location);
                continue;
            }
            let Some(format) = attribute_format(array.gl_type) else {
                report.unsupported.push(name);
                binder.disable_vertex_attrib_array(location);
                continue;
            };
            binder.vertex_attrib_pointer(
                location,
                array.size,
                format.gles_type,
                format.normalized,
                array.stride,
                array.pointer,
            );
            binder.enable_vertex_attrib_array(location);
            report.arrays_bound.push(name);
        } else if let Some(values) = constant_for(kind, attributes) {
            // A constant only applies when no array is enabled for the attribute.
            binder.disable_vertex_attrib_array(location);
            binder.vertex_attrib4f(location, &values);
            report.constants_set.push(name);
        } else {
            report.missing.push(name);
        }
    }

    report
}

// ------------------------------------------------------------------ exports --

thread_local! {
    static ARRAYS: RefCell<ClientArrays> = RefCell::new(ClientArrays::new());
    static LOCATIONS: RefCell<AttributeLocations> = RefCell::new(AttributeLocations::default());
    static BOUND_PROGRAM: RefCell<Option<u32>> = const { RefCell::new(None) };
}

/// Current client-array state.
pub fn with_arrays<R>(apply: impl FnOnce(&mut ClientArrays) -> R) -> R {
    ARRAYS.with(|arrays| apply(&mut arrays.borrow_mut()))
}

pub fn reset() {
    ARRAYS.with(|arrays| *arrays.borrow_mut() = ClientArrays::new());
    LOCATIONS.with(|locations| locations.borrow_mut().clear());
    BOUND_PROGRAM.with(|program| *program.borrow_mut() = None);
}

/// GL-backed binder for the program that is about to draw.
pub struct GlBinder {
    pub program: u32,
}

impl AttributeBinder for GlBinder {
    fn get_attrib_location(&mut self, name: &str) -> Option<u32> {
        use std::ffi::CString;
        let name = CString::new(name).ok()?;
        // SAFETY: a GLES context must be current when drawing.
        let index = unsafe { crate::glGetAttribLocation(self.program, name.as_ptr()) };
        (index >= 0).then_some(index as u32)
    }

    fn vertex_attrib_pointer(
        &mut self,
        index: u32,
        size: i32,
        gl_type: u32,
        normalized: bool,
        stride: i32,
        pointer: usize,
    ) {
        // SAFETY: the pointer is the caller's client array, valid for this draw.
        unsafe {
            crate::glVertexAttribPointer(
                index,
                size,
                gl_type,
                normalized as u8,
                stride,
                pointer as *const c_void,
            )
        }
    }

    fn enable_vertex_attrib_array(&mut self, index: u32) {
        // SAFETY: a GLES context must be current.
        unsafe { crate::glEnableVertexAttribArray(index) }
    }

    fn disable_vertex_attrib_array(&mut self, index: u32) {
        // SAFETY: a GLES context must be current.
        unsafe { crate::glDisableVertexAttribArray(index) }
    }

    fn vertex_attrib4f(&mut self, index: u32, values: &[f32]) {
        if values.len() >= 4 {
            // SAFETY: a GLES context must be current.
            unsafe { crate::glVertexAttrib4f(index, values[0], values[1], values[2], values[3]) }
        }
    }
}

/// Bind the client arrays for `program`. Returns the number of arrays bound.
///
/// # Safety
/// A GLES context must be current on this thread and `program` must be the
/// program that will draw next; pointers recorded by `glVertexPointer` and
/// friends must still be valid.
pub unsafe fn bind_current(program: u32) -> i32 {
    let snapshot = crate::fixed_state::snapshot();
    let arrays = ARRAYS.with(|arrays| arrays.borrow().clone());
    let mut binder = GlBinder { program };
    let report = LOCATIONS.with(|locations| {
        let mut locations = locations.borrow_mut();
        let switched = BOUND_PROGRAM.with(|current| {
            let mut current = current.borrow_mut();
            let changed = *current != Some(program);
            *current = Some(program);
            changed
        });
        if switched {
            locations.clear();
        }
        bind_arrays(&arrays, snapshot.attributes(), &mut binder, &mut locations)
    });
    report.bound() as i32
}

// ------------------------------------------------------------ GL entry points --

#[no_mangle]
pub extern "system" fn glEnableClientState(capability: u32) {
    // Array commands are not stored in display lists, so a list that issues them
    // is reported as partial instead of looking complete.
    #[cfg(feature = "experimental-fixed-state")]
    crate::list_entry::note_uncaptured();
    with_arrays(|arrays| {
        if let Some(kind) = ArrayKind::from_capability(capability, arrays.client_unit()) {
            arrays.set_enabled(kind, true);
        }
    });
}

#[no_mangle]
pub extern "system" fn glDisableClientState(capability: u32) {
    // Array commands are not stored in display lists, so a list that issues them
    // is reported as partial instead of looking complete.
    #[cfg(feature = "experimental-fixed-state")]
    crate::list_entry::note_uncaptured();
    with_arrays(|arrays| {
        if let Some(kind) = ArrayKind::from_capability(capability, arrays.client_unit()) {
            arrays.set_enabled(kind, false);
        }
    });
}

/// # Safety
/// `pointer` must remain readable for the vertices the application draws.
#[no_mangle]
pub unsafe extern "system" fn glVertexPointer(size: i32, gl_type: u32, stride: i32, pointer: *const c_void) {
    // Array commands are not stored in display lists, so a list that issues them
    // is reported as partial instead of looking complete.
    #[cfg(feature = "experimental-fixed-state")]
    crate::list_entry::note_uncaptured();
    with_arrays(|arrays| {
        arrays.set_pointer(ArrayKind::Vertex, size, gl_type, stride, pointer as usize)
    });
}

/// # Safety
/// `pointer` must remain readable for the vertices the application draws.
#[no_mangle]
pub unsafe extern "system" fn glNormalPointer(gl_type: u32, stride: i32, pointer: *const c_void) {
    // Array commands are not stored in display lists, so a list that issues them
    // is reported as partial instead of looking complete.
    #[cfg(feature = "experimental-fixed-state")]
    crate::list_entry::note_uncaptured();
    with_arrays(|arrays| {
        arrays.set_pointer(ArrayKind::Normal, 3, gl_type, stride, pointer as usize)
    });
}

/// # Safety
/// `pointer` must remain readable for the vertices the application draws.
#[no_mangle]
pub unsafe extern "system" fn glColorPointer(size: i32, gl_type: u32, stride: i32, pointer: *const c_void) {
    // Array commands are not stored in display lists, so a list that issues them
    // is reported as partial instead of looking complete.
    #[cfg(feature = "experimental-fixed-state")]
    crate::list_entry::note_uncaptured();
    with_arrays(|arrays| {
        arrays.set_pointer(ArrayKind::Color, size, gl_type, stride, pointer as usize)
    });
}

/// # Safety
/// `pointer` must remain readable for the vertices the application draws.
#[no_mangle]
pub unsafe extern "system" fn glTexCoordPointer(size: i32, gl_type: u32, stride: i32, pointer: *const c_void) {
    // Array commands are not stored in display lists, so a list that issues them
    // is reported as partial instead of looking complete.
    #[cfg(feature = "experimental-fixed-state")]
    crate::list_entry::note_uncaptured();
    with_arrays(|arrays| {
        let unit = arrays.client_unit();
        arrays.set_pointer(ArrayKind::TexCoord(unit), size, gl_type, stride, pointer as usize)
    });
}

#[no_mangle]
pub extern "system" fn glClientActiveTexture(texture: u32) {
    #[cfg(feature = "experimental-fixed-state")]
    if crate::list_entry::record(ListOp::ClientActiveTexture(texture)) {
        return;
    }
    let unit = texture.wrapping_sub(GL_TEXTURE0) as usize;
    with_arrays(|arrays| {
        arrays.set_client_unit(unit);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Call {
        Pointer { index: u32, size: i32, gl_type: u32, normalized: bool, stride: i32, pointer: usize },
        Enable(u32),
        Disable(u32),
        Constant { index: u32, values: [f32; 4] },
    }

    struct RecordingBinder {
        locations: HashMap<String, u32>,
        calls: Vec<Call>,
        queries: usize,
    }

    impl RecordingBinder {
        fn new() -> Self {
            let mut locations = HashMap::new();
            for (index, name) in [
                "proton_Vertex",
                "proton_Normal",
                "proton_ColorIn",
                "proton_MultiTexCoord0",
                "proton_MultiTexCoord2",
            ]
            .iter()
            .enumerate()
            {
                locations.insert(name.to_string(), index as u32);
            }
            Self { locations, calls: Vec::new(), queries: 0 }
        }
    }

    impl AttributeBinder for RecordingBinder {
        fn get_attrib_location(&mut self, name: &str) -> Option<u32> {
            self.queries += 1;
            self.locations.get(name).copied()
        }

        fn vertex_attrib_pointer(
            &mut self,
            index: u32,
            size: i32,
            gl_type: u32,
            normalized: bool,
            stride: i32,
            pointer: usize,
        ) {
            self.calls.push(Call::Pointer { index, size, gl_type, normalized, stride, pointer });
        }

        fn enable_vertex_attrib_array(&mut self, index: u32) {
            self.calls.push(Call::Enable(index));
        }

        fn disable_vertex_attrib_array(&mut self, index: u32) {
            self.calls.push(Call::Disable(index));
        }

        fn vertex_attrib4f(&mut self, index: u32, values: &[f32]) {
            self.calls.push(Call::Constant {
                index,
                values: [values[0], values[1], values[2], values[3]],
            });
        }
    }

    fn attributes() -> CurrentAttributes {
        let mut attributes = CurrentAttributes::default();
        attributes.color = [0.5, 0.25, 1.0, 1.0];
        attributes.normal = [0.0, 1.0, 0.0];
        attributes.tex_coord[0] = [0.25, 0.75, 0.0, 1.0];
        attributes
    }

    #[test]
    fn enabling_a_capability_tracks_the_array() {
        let mut arrays = ClientArrays::new();
        assert!(!arrays.is_enabled(ArrayKind::Vertex));
        arrays.set_enabled(ArrayKind::Vertex, true);
        assert!(arrays.is_enabled(ArrayKind::Vertex));
        assert_eq!(arrays.enabled().len(), 1);
        arrays.set_enabled(ArrayKind::Vertex, false);
        assert!(arrays.enabled().is_empty());
    }

    #[test]
    fn pointer_state_is_recorded_and_sizes_are_clamped() {
        let mut arrays = ClientArrays::new();
        arrays.set_pointer(ArrayKind::Vertex, 3, GL_FLOAT, 12, 0x1000);
        let vertex = arrays.get(ArrayKind::Vertex);
        assert_eq!((vertex.size, vertex.gl_type, vertex.stride, vertex.pointer), (3, GL_FLOAT, 12, 0x1000));

        arrays.set_pointer(ArrayKind::Color, 9, GL_UNSIGNED_BYTE, 4, 0x2000);
        assert_eq!(arrays.get(ArrayKind::Color).size, 4, "sizes are clamped to 1..=4");
        arrays.set_pointer(ArrayKind::Color, 0, GL_UNSIGNED_BYTE, -8, 0x2000);
        assert_eq!(arrays.get(ArrayKind::Color).size, 1);
        assert_eq!(arrays.get(ArrayKind::Color).stride, 0, "negative strides are rejected");
    }

    #[test]
    fn the_client_active_unit_selects_the_texcoord_array() {
        let mut arrays = ClientArrays::new();
        assert!(arrays.set_client_unit(2));
        arrays.set_pointer(ArrayKind::TexCoord(2), 2, GL_FLOAT, 0, 0x3000);
        assert_eq!(arrays.get(ArrayKind::TexCoord(2)).pointer, 0x3000);
        assert_eq!(arrays.get(ArrayKind::TexCoord(0)).pointer, 0);
        assert!(!arrays.set_client_unit(MAX_TEXTURE_UNITS));
        assert_eq!(ArrayKind::from_capability(GL_TEXTURE_COORD_ARRAY, 2), Some(ArrayKind::TexCoord(2)));
    }

    #[test]
    fn types_map_onto_gles_attribute_types() {
        assert_eq!(attribute_format(GL_FLOAT), Some(AttributeFormat { gles_type: GL_FLOAT, normalized: false }));
        assert_eq!(attribute_format(GL_UNSIGNED_BYTE), Some(AttributeFormat { gles_type: GL_UNSIGNED_BYTE, normalized: true }));
        assert_eq!(attribute_format(GL_DOUBLE), None, "doubles need conversion");
        assert_eq!(attribute_format(0x1407), None, "GL_2_BYTES has no GLES equivalent");
    }

    #[test]
    fn enabled_arrays_become_attrib_pointers() {
        let mut arrays = ClientArrays::new();
        arrays.set_enabled(ArrayKind::Vertex, true);
        arrays.set_pointer(ArrayKind::Vertex, 3, GL_FLOAT, 12, 0x1000);
        let mut binder = RecordingBinder::new();
        let mut locations = AttributeLocations::default();

        let report = bind_arrays(&arrays, &attributes(), &mut binder, &mut locations);
        assert_eq!(report.arrays_bound, vec!["proton_Vertex"]);
        assert!(report.unsupported.is_empty());
        assert_eq!(
            binder.calls[0],
            Call::Pointer { index: 0, size: 3, gl_type: GL_FLOAT, normalized: false, stride: 12, pointer: 0x1000 }
        );
        assert_eq!(binder.calls[1], Call::Enable(0));
    }

    #[test]
    fn disabled_arrays_fall_back_to_constants() {
        let mut arrays = ClientArrays::new();
        arrays.set_enabled(ArrayKind::Color, false);
        let mut binder = RecordingBinder::new();
        let mut locations = AttributeLocations::default();
        let report = bind_arrays(&arrays, &attributes(), &mut binder, &mut locations);

        assert!(report.constants_set.contains(&"proton_ColorIn"));
        assert!(report.constants_set.contains(&"proton_Normal"));
        // Attributes are visited vertex, normal, colour, then texcoords; a
        // constant must never leave an array enabled from an earlier draw.
        assert_eq!(binder.calls[0], Call::Disable(1), "normal array cleared first");
        assert_eq!(
            binder.calls[1],
            Call::Constant { index: 1, values: [0.0, 1.0, 0.0, 1.0] }
        );
        assert_eq!(binder.calls[2], Call::Disable(2));
        assert_eq!(
            binder.calls[3],
            Call::Constant { index: 2, values: [0.5, 0.25, 1.0, 1.0] }
        );
    }

    #[test]
    fn unsupported_types_and_null_pointers_are_reported() {
        let mut arrays = ClientArrays::new();
        arrays.set_enabled(ArrayKind::Vertex, true);
        arrays.set_pointer(ArrayKind::Vertex, 3, GL_DOUBLE, 0, 0x1000);
        let mut binder = RecordingBinder::new();
        let mut locations = AttributeLocations::default();
        let report = bind_arrays(&arrays, &attributes(), &mut binder, &mut locations);
        assert_eq!(report.unsupported, vec!["proton_Vertex"]);
        assert!(report.arrays_bound.is_empty());
        assert_eq!(binder.calls[0], Call::Disable(0), "stale array state is cleared");

        let mut arrays = ClientArrays::new();
        arrays.set_enabled(ArrayKind::Vertex, true); // pointer still 0
        let mut binder = RecordingBinder::new();
        let mut locations = AttributeLocations::default();
        let report = bind_arrays(&arrays, &attributes(), &mut binder, &mut locations);
        assert_eq!(report.missing.first(), Some(&"proton_Vertex"));
        assert!(report.arrays_bound.is_empty());
    }

    #[test]
    fn attributes_absent_from_the_program_are_reported_once_per_program() {
        let mut arrays = ClientArrays::new();
        arrays.set_enabled(ArrayKind::TexCoord(2), true);
        arrays.set_pointer(ArrayKind::TexCoord(2), 2, GL_FLOAT, 8, 0x4000);
        let mut binder = RecordingBinder::new();
        let mut locations = AttributeLocations::default();

        let report = bind_arrays(&arrays, &attributes(), &mut binder, &mut locations);
        assert!(report.arrays_bound.contains(&"proton_MultiTexCoord2"));
        let missing = report.missing.len();
        assert!(missing >= 6, "texcoords the program lacks are reported: {missing}");

        let queries = binder.queries;
        bind_arrays(&arrays, &attributes(), &mut binder, &mut locations);
        assert_eq!(binder.queries, queries, "locations are cached per program");
    }

    #[test]
    fn export_entry_points_record_client_state() {
        reset();
        glEnableClientState(GL_VERTEX_ARRAY);
        glClientActiveTexture(GL_TEXTURE0 + 3);
        glEnableClientState(GL_TEXTURE_COORD_ARRAY);
        let state = ARRAYS.with(|arrays| arrays.borrow().clone());
        assert!(state.is_enabled(ArrayKind::Vertex));
        assert!(state.is_enabled(ArrayKind::TexCoord(3)));
        assert!(!state.is_enabled(ArrayKind::TexCoord(0)));
        glDisableClientState(GL_VERTEX_ARRAY);
        assert!(!ARRAYS.with(|arrays| arrays.borrow().is_enabled(ArrayKind::Vertex)));
        reset();
    }
}
