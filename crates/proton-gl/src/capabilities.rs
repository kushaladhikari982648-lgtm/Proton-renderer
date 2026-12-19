//! GLES context introspection and conservative feature selection.
use std::collections::HashSet;
use std::ffi::{c_char, CStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier { Gles2, Gles3, Gles32 }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub version: (u32, u32),
    pub vendor: String,
    pub renderer: String,
    pub version_string: String,
    pub tier: Tier,
    pub extensions: HashSet<String>,
    pub etc2: bool,
    pub astc_ldr: bool,
    pub program_binary: bool,
    pub buffer_storage: bool,
}

/// The host obtains these entry points from the same current GLES context. For
/// GLES 3+, `get_string_i` is mandatory; GLES 2 uses the extension string.
pub struct GlQuery {
    pub get_string: unsafe extern "system" fn(u32) -> *const u8,
    pub get_string_i: Option<unsafe extern "system" fn(u32, u32) -> *const u8>,
    pub get_integer_v: unsafe extern "system" fn(u32, *mut i32),
    pub get_error: unsafe extern "system" fn() -> u32,
}

fn parse_version(value: &str) -> Result<(u32, u32), String> {
    let suffix = value.strip_prefix("OpenGL ES ").ok_or("not an OpenGL ES version string")?;
    let token = suffix.split_whitespace().next().ok_or("missing GLES version")?;
    let (major, minor) = token.split_once('.').ok_or("invalid GLES version")?;
    let minor = minor.split('.').next().ok_or("invalid GLES version")?;
    let major = major.parse::<u32>().map_err(|_| "invalid GLES major version")?;
    let minor = minor.parse::<u32>().map_err(|_| "invalid GLES minor version")?;
    if major < 2 { return Err("GLES 2.0 or later is required".into()); }
    Ok((major, minor))
}

impl Capabilities {
    /// Construct a capability snapshot from a context's reported information.
    /// `binary_formats` is GL_NUM_PROGRAM_BINARY_FORMATS, when that query is
    /// supported. Flags describe reported support, not validated entry points.
    pub fn from_report(version_string: &str, vendor: &str, renderer: &str, extensions: impl IntoIterator<Item = String>, binary_formats: u32) -> Result<Self, String> {
        let version = parse_version(version_string)?;
        let extensions: HashSet<String> = extensions.into_iter().collect();
        let tier = if version >= (3, 2) { Tier::Gles32 } else if version >= (3, 0) { Tier::Gles3 } else { Tier::Gles2 };
        let program_binary_api = version >= (3, 0) || extensions.contains("GL_OES_get_program_binary");
        Ok(Self {
            version, vendor: vendor.into(), renderer: renderer.into(), version_string: version_string.into(), tier,
            etc2: version >= (3, 0),
            astc_ldr: extensions.contains("GL_KHR_texture_compression_astc_ldr"),
            program_binary: program_binary_api && binary_formats > 0,
            buffer_storage: extensions.contains("GL_EXT_buffer_storage"),
            extensions,
        })
    }

    /// Query the current context. Clear pre-existing GL errors first. Each
    /// returned snapshot belongs to this context and must be discarded on loss.
    ///
    /// # Safety
    /// The table must contain valid GLES entry points from the current, live
    /// context on this thread. The driver must return valid NUL-terminated GL
    /// strings and honor the specified output buffers, as required by GLES.
    pub unsafe fn probe(gl: &GlQuery) -> Result<Self, String> {
        // SAFETY: caller guarantees the GL ABI, context and returned string
        // lifetimes; all output pointers target initialized local values.
        unsafe {
            if (gl.get_error)() != 0 { return Err("GL error pending before capability query".into()); }
            let string = |token| -> Result<String, String> {
                let p = (gl.get_string)(token);
                if p.is_null() { return Err(format!("missing GL string 0x{token:x}")); }
                CStr::from_ptr(p.cast::<c_char>()).to_str().map(str::to_owned).map_err(|_| format!("non-UTF8 GL string 0x{token:x}"))
            };
            let version_string = string(0x1F02)?;
            let version = parse_version(&version_string)?;
            let vendor = string(0x1F00)?;
            let renderer = string(0x1F01)?;
            let mut extensions = Vec::new();
            if version >= (3, 0) {
                let get_string_i = gl.get_string_i.ok_or("glGetStringi required for GLES 3")?;
                let mut count = 0;
                (gl.get_integer_v)(0x821D, &mut count); // GL_NUM_EXTENSIONS
                if !(0..=65536).contains(&count) { return Err("invalid extension count".into()); }
                for i in 0..count as u32 {
                    let p = get_string_i(0x1F03, i);
                    if p.is_null() { return Err("null extension string".into()); }
                    extensions.push(CStr::from_ptr(p.cast()).to_str().map_err(|_| "non-UTF8 extension string")?.to_owned());
                }
            } else {
                extensions.extend(string(0x1F03)?.split_whitespace().map(str::to_owned));
            }
            let supports_binary = version >= (3, 0) || extensions.iter().any(|e| e == "GL_OES_get_program_binary");
            let mut binary_formats = 0;
            if supports_binary { (gl.get_integer_v)(0x87FE, &mut binary_formats); }
            let error = (gl.get_error)();
            if error != 0 { return Err(format!("GL error during capability query: 0x{error:x}")); }
            if binary_formats < 0 { return Err("invalid program binary format count".into()); }
            Self::from_report(&version_string, &vendor, &renderer, extensions, binary_formats as u32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_tiers_and_exact_extension_names() {
        let low = Capabilities::from_report("OpenGL ES 2.0 vendor", "v", "r", ["GL_KHR_texture_compression_astc_ldr_extra".into(), "GL_OES_get_program_binary".into()], 0).unwrap();
        assert_eq!(low.tier, Tier::Gles2); assert!(!low.astc_ldr); assert!(!low.program_binary); assert!(!low.etc2);
        let high = Capabilities::from_report("OpenGL ES 3.2.1 driver", "v", "r", ["GL_KHR_texture_compression_astc_ldr".into()], 2).unwrap();
        assert_eq!(high.tier, Tier::Gles32); assert!(high.astc_ldr && high.etc2 && high.program_binary);
        assert_eq!(Capabilities::from_report("OpenGL ES 3.1 test", "", "", [], 0).unwrap().tier, Tier::Gles3);
    }
    #[test]
    fn rejects_non_es_and_invalid_versions() {
        for s in ["4.6 OpenGL", "OpenGL ES 1.1", "OpenGL ES 3", "OpenGL ES 3.x", "OpenGL ES "] {
            assert!(Capabilities::from_report(s, "", "", [], 0).is_err(), "{s}");
        }
    }
}
