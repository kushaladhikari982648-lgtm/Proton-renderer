//! Desktop GLSL source translation to GLSL ES 3.00.
//!
//! Scope: the desktop shader styles that a GL 1.x/2.x era engine actually submits —
//! `#version 100` through `#version 150`, including
//!
//! * precision-free source, `attribute`/`varying` qualifiers and the
//!   `texture2D`/`textureCube`/`texture2DLod` function family,
//! * the fixed-function built-ins (`gl_Vertex`, `gl_Normal`, `gl_MultiTexCoord0`,
//!   `gl_Color`, `gl_FrontColor`, `gl_TexCoord[]`, `gl_FogFragCoord`,
//!   `gl_ModelViewMatrix`, `gl_ProjectionMatrix`, `gl_ModelViewProjectionMatrix`,
//!   `gl_NormalMatrix`, `gl_TextureMatrix`, `ftransform()`), and
//! * `gl_FragColor` as a fragment output.
//!
//! This is a token-level rewriter, not a compiler: it does not run the
//! preprocessor, does not type-check, and does not implement GLSL semantics. The
//! GLES driver still compiles the result and reports its own errors.
//!
//! Translated shaders declare the compatibility uniforms and attributes they use.
//! Feeding those values from fixed-function state (matrix stacks, immediate-mode
//! vertices, texture units) is a separate subsystem and is **not** implemented
//! here, so a translated shader compiles but has no live state behind it yet.

use std::fmt;

/// Which pipeline stage a source belongs to. It changes qualifier mapping,
/// default precision and the compatibility declarations that are emitted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Vertex,
    Fragment,
}

impl Stage {
    /// Map a GL shader-type enum to a stage.
    pub fn from_gl(kind: u32) -> Option<Stage> {
        match kind {
            0x8B30 => Some(Stage::Fragment),
            0x8B31 => Some(Stage::Vertex),
            _ => None,
        }
    }
}

/// Compatibility features the translated source depends on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Compat {
    /// A fixed-function matrix built-in was referenced.
    pub matrices: bool,
    /// A fixed-function vertex attribute was referenced.
    pub attributes: bool,
    /// A legacy varying was written (vertex) or read (fragment).
    pub varyings: bool,
    /// `gl_FragColor` was written.
    pub frag_color: bool,
    /// `ftransform()` was called.
    pub ftransform: bool,
}

impl Compat {
    /// True when the shader needs state that only a fixed-function host can supply.
    pub fn needs_fixed_function_state(&self) -> bool {
        self.matrices || self.attributes || self.varyings
    }
}

/// Why a source was rejected. Rejections are reported to the caller so it can
/// pass the original source through instead of submitting something invalid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    Empty,
    NulByte,
    NotUtf8,
    MissingVersion,
    UnsupportedVersion(u16),
    /// `gl_FragData` (multiple render targets) has no direct ES 3.00 equivalent.
    FragData,
    /// Too many `#version` directives.
    DuplicateVersion,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Empty => write!(f, "shader source is empty"),
            Error::NulByte => write!(f, "shader source contains a NUL byte"),
            Error::NotUtf8 => write!(f, "shader source is not valid UTF-8"),
            Error::MissingVersion => write!(f, "shader source has no #version directive"),
            Error::UnsupportedVersion(v) => write!(f, "unsupported GLSL version {v}"),
            Error::FragData => write!(f, "gl_FragData is not translated"),
            Error::DuplicateVersion => write!(f, "multiple #version directives"),
        }
    }
}

/// A translated shader plus what the host still has to provide for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Translation {
    pub source: String,
    pub stage: Stage,
    pub compat: Compat,
    pub notes: Vec<&'static str>,
    /// Compatibility uniform names the translated source declares, in order.
    pub uniforms: Vec<&'static str>,
    /// Compatibility attribute names the translated source declares, in order.
    pub attributes: Vec<&'static str>,
}

const NOTE_EXTENSION: &str = "extension_directive_removed";
const NOTE_PRAGMA: &str = "pragma_directive_removed";
const NOTE_PASSTHROUGH: &str = "already_gles3";

/// Translate desktop GLSL to `#version 300 es`.
///
/// Returns `Err` when the source is outside the supported subset; callers are
/// expected to submit the original source in that case (the driver then reports
/// the real problem) rather than fabricating a partial translation.
pub fn translate(source: &[u8], stage: Stage) -> Result<Translation, Error> {
    if source.is_empty() {
        return Err(Error::Empty);
    }
    if source.contains(&0) {
        return Err(Error::NulByte);
    }
    let text = std::str::from_utf8(source).map_err(|_| Error::NotUtf8)?;
    let header = split_header(text)?;
    let version = header.version.ok_or(Error::MissingVersion)?;

    if version == 300 {
        let mut notes = header.notes;
        notes.push(NOTE_PASSTHROUGH);
        return Ok(Translation {
            source: text.to_string(),
            stage,
            compat: Compat::default(),
            notes,
            uniforms: Vec::new(),
            attributes: Vec::new(),
        });
    }

    let mut compat = Compat::default();
    let body = rewrite(&header.body, stage, &mut compat)?;

    let (declarations, uniforms, attributes) = compat_block(stage, &compat);
    let mut out = String::with_capacity(body.len() + 768);
    out.push_str("#version 300 es\n");
    out.push_str(&precision_block(stage));
    out.push_str(&declarations);
    out.push_str(&body);

    Ok(Translation {
        source: out,
        stage,
        compat,
        notes: header.notes,
        uniforms,
        attributes,
    })
}

struct Header {
    version: Option<u16>,
    body: String,
    notes: Vec<&'static str>,
}

/// Remove `#version`, `#extension` and `#pragma` lines, remembering the version.
///
/// The remaining body is returned verbatim so `#define`, `#if` and `#line`
/// directives keep working; the preprocessor is not evaluated.
fn split_header(text: &str) -> Result<Header, Error> {
    let mut body = String::with_capacity(text.len());
    let mut version = None;
    let mut notes = Vec::new();
    let mut in_block_comment = false;

    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let is_directive = !in_block_comment && trimmed.starts_with('#');
        if is_directive {
            let mut parts = trimmed.split_ascii_whitespace();
            match parts.next().unwrap_or("") {
                "#version" => {
                    let number = parts.next().unwrap_or("");
                    let profile = parts.next().unwrap_or("");
                    let value: u16 = number.parse().map_err(|_| Error::UnsupportedVersion(0))?;
                    if version.is_some() {
                        return Err(Error::DuplicateVersion);
                    }
                    if value == 300 {
                        if !profile.is_empty() && !profile.eq_ignore_ascii_case("es") {
                            return Err(Error::UnsupportedVersion(value));
                        }
                    } else if (100..=150).contains(&value) {
                        if !profile.is_empty()
                            && !profile.eq_ignore_ascii_case("core")
                            && !profile.eq_ignore_ascii_case("compatibility")
                        {
                            return Err(Error::UnsupportedVersion(value));
                        }
                    } else {
                        return Err(Error::UnsupportedVersion(value));
                    }
                    version = Some(value);
                    continue;
                }
                "#extension" => {
                    notes.push(NOTE_EXTENSION);
                    continue;
                }
                "#pragma" => {
                    notes.push(NOTE_PRAGMA);
                    continue;
                }
                _ => {}
            }
        }
        update_comment_state(line, &mut in_block_comment);
        body.push_str(line);
    }

    Ok(Header {
        version,
        body,
        notes,
    })
}

/// Track `/* */` state so a `#` inside a block comment is not a directive.
fn update_comment_state(line: &str, in_block: &mut bool) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if *in_block {
            if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block = false;
                i += 2;
                continue;
            }
        } else if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block = true;
            i += 2;
            continue;
        } else if bytes[i] == b'/' && bytes[i + 1] == b'/' {
            return;
        }
        i += 1;
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn is_ident_continue(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

/// Rewrite identifiers, leaving comments, literals and member access alone.
fn rewrite(body: &str, stage: Stage, compat: &mut Compat) -> Result<String, Error> {
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len() + 256);
    let mut i = 0;
    let mut previous_significant = b'\n';

    while i < bytes.len() {
        let byte = bytes[i];

        // Line comment.
        if byte == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&body[start..i]);
            continue;
        }

        // Block comment.
        if byte == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push_str(&body[start..i]);
            continue;
        }

        if is_ident_start(byte) {
            let start = i;
            while i < bytes.len() && is_ident_continue(bytes[i]) {
                i += 1;
            }
            let word = &body[start..i];
            // `something.texture2D` is member access, not a function call.
            let member = previous_significant == b'.';
            if !member {
                if word == "gl_FragData" {
                    return Err(Error::FragData);
                }
                if let Some(replacement) = map_identifier(word, stage, compat) {
                    out.push_str(replacement);
                    previous_significant = b'a';
                    continue;
                }
            }
            out.push_str(word);
            previous_significant = b'a';
            continue;
        }

        // Any other character, including non-ASCII UTF-8 sequences.
        let ch = body[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
        if !ch.is_whitespace() {
            previous_significant = if ch == '.' { b'.' } else { b'a' };
        }
    }

    Ok(out)
}

fn map_identifier(word: &str, stage: Stage, compat: &mut Compat) -> Option<&'static str> {
    // Legacy qualifiers and texture functions apply to both stages.
    match word {
        "attribute" => {
            if stage == Stage::Vertex {
                return Some("in");
            }
        }
        "varying" => return Some(if stage == Stage::Vertex { "out" } else { "in" }),
        "texture2D" | "textureCube" | "texture3D" | "shadow2D" => return Some("texture"),
        "texture2DProj" | "shadow2DProj" => return Some("textureProj"),
        "texture2DLod" | "textureCubeLod" | "texture3DLod" => return Some("textureLod"),
        "texture2DProjLod" => return Some("textureProjLod"),
        _ => {}
    }

    if let Some(index) = multi_tex_coord_index(word) {
        if stage == Stage::Vertex {
            compat.attributes = true;
            return Some(MULTI_TEX_COORDS[index]);
        }
        return None;
    }

    match stage {
        Stage::Vertex => match word {
            "gl_Vertex" => {
                compat.attributes = true;
                Some("proton_Vertex")
            }
            "gl_Normal" => {
                compat.attributes = true;
                Some("proton_Normal")
            }
            "gl_Color" => {
                compat.attributes = true;
                Some("proton_ColorIn")
            }
            "gl_FrontColor" => {
                compat.varyings = true;
                Some("proton_Color")
            }
            "gl_TexCoord" => {
                compat.varyings = true;
                Some("proton_TexCoord")
            }
            "gl_FogFragCoord" => {
                compat.varyings = true;
                Some("proton_FogFragCoord")
            }
            "gl_ModelViewMatrix" => matrix(compat, "proton_ModelViewMatrix"),
            "gl_ProjectionMatrix" => matrix(compat, "proton_ProjectionMatrix"),
            "gl_ModelViewProjectionMatrix" => matrix(compat, "proton_ModelViewProjectionMatrix"),
            "gl_NormalMatrix" => matrix(compat, "proton_NormalMatrix"),
            "gl_TextureMatrix" => matrix(compat, "proton_TextureMatrix"),
            "ftransform" => {
                compat.ftransform = true;
                compat.matrices = true;
                identity("ftransform")
            }
            _ => None,
        },
        Stage::Fragment => match word {
            "gl_Color" => {
                compat.varyings = true;
                Some("proton_Color")
            }
            "gl_SecondaryColor" => {
                compat.varyings = true;
                Some("proton_SecondaryColor")
            }
            "gl_TexCoord" => {
                compat.varyings = true;
                Some("proton_TexCoord")
            }
            "gl_FogFragCoord" => {
                compat.varyings = true;
                Some("proton_FogFragCoord")
            }
            "gl_FragColor" => {
                compat.frag_color = true;
                Some("proton_FragColor")
            }
            "gl_ModelViewMatrix" => matrix(compat, "proton_ModelViewMatrix"),
            "gl_NormalMatrix" => matrix(compat, "proton_NormalMatrix"),
            "gl_TextureMatrix" => matrix(compat, "proton_TextureMatrix"),
            _ => None,
        },
    }
}

fn matrix(compat: &mut Compat, name: &'static str) -> Option<&'static str> {
    compat.matrices = true;
    Some(name)
}

fn identity(name: &'static str) -> Option<&'static str> {
    Some(name)
}

const MULTI_TEX_COORDS: [&str; 8] = [
    "proton_MultiTexCoord0",
    "proton_MultiTexCoord1",
    "proton_MultiTexCoord2",
    "proton_MultiTexCoord3",
    "proton_MultiTexCoord4",
    "proton_MultiTexCoord5",
    "proton_MultiTexCoord6",
    "proton_MultiTexCoord7",
];

fn multi_tex_coord_index(word: &str) -> Option<usize> {
    let rest = word.strip_prefix("gl_MultiTexCoord")?;
    if rest.len() != 1 {
        return None;
    }
    rest.as_bytes()[0].checked_sub(b'0').map(|value| value as usize).filter(|index| *index < 8)
}

fn precision_block(stage: Stage) -> String {
    let mut out = String::new();
    match stage {
        Stage::Vertex => {
            out.push_str("precision highp float;\nprecision highp int;\n");
            out.push_str("precision highp sampler2D;\nprecision highp samplerCube;\n");
        }
        Stage::Fragment => {
            out.push_str("precision mediump float;\nprecision mediump int;\n");
            out.push_str("precision lowp sampler2D;\nprecision lowp samplerCube;\n");
            out.push_str("precision lowp sampler3D;\nprecision lowp sampler2DShadow;\n");
        }
    }
    out
}

/// Compatibility declarations for a stage, plus the names they introduced so a
/// host can bind exactly those uniforms and attributes.
fn compat_block(stage: Stage, compat: &Compat) -> (String, Vec<&'static str>, Vec<&'static str>) {
    let mut out = String::new();
    let mut uniforms: Vec<&'static str> = Vec::new();
    let mut attributes: Vec<&'static str> = Vec::new();
    if !compat.needs_fixed_function_state() && !compat.frag_color && !compat.ftransform {
        return (out, uniforms, attributes);
    }

    match stage {
        Stage::Vertex => {
            if compat.matrices {
                for name in [
                    "proton_ModelViewMatrix",
                    "proton_ProjectionMatrix",
                    "proton_ModelViewProjectionMatrix",
                ] {
                    out.push_str("uniform mat4 ");
                    out.push_str(name);
                    out.push_str(";\n");
                    uniforms.push(name);
                }
                out.push_str("uniform mat3 proton_NormalMatrix;\n");
                uniforms.push("proton_NormalMatrix");
                out.push_str("uniform mat4 proton_TextureMatrix[8];\n");
                uniforms.push("proton_TextureMatrix");
            }
            if compat.attributes {
                out.push_str("in vec4 proton_Vertex;\n");
                attributes.push("proton_Vertex");
                out.push_str("in vec3 proton_Normal;\n");
                attributes.push("proton_Normal");
                out.push_str("in vec4 proton_ColorIn;\n");
                attributes.push("proton_ColorIn");
                let mut unit = 0;
                while unit < MULTI_TEX_COORDS.len() {
                    out.push_str("in vec4 ");
                    out.push_str(MULTI_TEX_COORDS[unit]);
                    out.push_str(";\n");
                    attributes.push(MULTI_TEX_COORDS[unit]);
                    unit += 1;
                }
            }
            if compat.varyings {
                // The same four declarations are emitted for the fragment stage;
                // a fragment input without a vertex output is a link error.
                out.push_str("out vec4 proton_Color;\n");
                out.push_str("out vec4 proton_SecondaryColor;\n");
                out.push_str("out vec4 proton_TexCoord[8];\n");
                out.push_str("out float proton_FogFragCoord;\n");
            }
            if compat.ftransform {
                out.push_str("vec4 ftransform() { return proton_ModelViewProjectionMatrix * proton_Vertex; }\n");
            }
        }
        Stage::Fragment => {
            if compat.matrices {
                out.push_str("uniform mat4 proton_ModelViewMatrix;\n");
                uniforms.push("proton_ModelViewMatrix");
                out.push_str("uniform mat3 proton_NormalMatrix;\n");
                uniforms.push("proton_NormalMatrix");
                out.push_str("uniform mat4 proton_TextureMatrix[8];\n");
                uniforms.push("proton_TextureMatrix");
            }
            if compat.varyings {
                out.push_str("in vec4 proton_Color;\n");
                out.push_str("in vec4 proton_SecondaryColor;\n");
                out.push_str("in vec4 proton_TexCoord[8];\n");
                out.push_str("in float proton_FogFragCoord;\n");
            }
            if compat.frag_color {
                out.push_str("out highp vec4 proton_FragColor;\n");
            }
        }
    }
    (out, uniforms, attributes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(source: &str) -> Translation {
        translate(source.as_bytes(), Stage::Vertex).expect("vertex source should translate")
    }

    fn fragment(source: &str) -> Translation {
        translate(source.as_bytes(), Stage::Fragment).expect("fragment source should translate")
    }

    /// Identifiers that are legal in ES 3.00 and must survive translation.
    const ES3_BUILTINS: [&str; 8] = [
        "gl_Position",
        "gl_PointSize",
        "gl_FragCoord",
        "gl_PointCoord",
        "gl_FrontFacing",
        "gl_FragDepth",
        "gl_VertexID",
        "gl_InstanceID",
    ];

    fn assert_no_legacy_builtins(source: &str) {
        for word in source.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if word.starts_with("gl_") && !ES3_BUILTINS.contains(&word) {
                panic!("legacy built-in survived translation: {word}");
            }
        }
        for function in ["texture2D(", "textureCube(", "texture2DLod(", "shadow2D("] {
            assert!(!source.contains(function), "{function} survived translation");
        }
    }

    #[test]
    fn simple_source_gets_version_and_precision() {
        let result = vertex("#version 150\nvoid main() { gl_Position = vec4(0.0); }\n");
        assert!(result.source.starts_with("#version 300 es\n"));
        assert!(result.source.contains("precision highp float;"));
        assert_eq!(result.source.matches("#version").count(), 1);
        assert!(result.notes.is_empty());
        assert!(!result.compat.needs_fixed_function_state());
    }

    #[test]
    fn qualifiers_are_mapped_per_stage() {
        let vs = vertex("#version 120\nattribute vec3 Position;\nvarying vec2 Uv;\nvoid main() { Uv = Position.xy; }\n");
        assert!(vs.source.contains("in vec3 Position;"), "{}", vs.source);
        assert!(vs.source.contains("out vec2 Uv;"), "{}", vs.source);

        let fs = fragment("#version 120\nvarying vec2 Uv;\nvoid main() { gl_FragColor = vec4(Uv, 0.0, 1.0); }\n");
        assert!(fs.source.contains("in vec2 Uv;"), "{}", fs.source);
        assert!(fs.source.contains("out highp vec4 proton_FragColor;"), "{}", fs.source);
        assert!(fs.source.contains("proton_FragColor = vec4(Uv, 0.0, 1.0);"));
        assert!(fs.compat.frag_color);
    }

    #[test]
    fn texture_functions_are_renamed_but_comments_and_members_are_not() {
        let fs = fragment(
            "#version 120\nuniform sampler2D Tex;\nvarying vec2 Uv;\n\
             // texture2D is fine inside a comment\n\
             /* textureCube too */\n\
             void main() { gl_FragColor = texture2D(Tex, Uv); }\n",
        );
        assert!(fs.source.contains("texture(Tex, Uv)"), "{}", fs.source);
        assert!(fs.source.contains("// texture2D is fine inside a comment"));
        assert!(fs.source.contains("/* textureCube too */"));

        let lod = fragment("#version 130\nuniform sampler2D T;\nvoid main() { gl_FragColor = texture2DLod(T, vec2(0.0), 2.0); }\n");
        assert!(lod.source.contains("textureLod(T, vec2(0.0), 2.0)"), "{}", lod.source);
    }

    #[test]
    fn fixed_function_builtins_become_compatibility_declarations() {
        let vs = vertex(
            "#version 120\nvoid main() {\n  gl_Position = ftransform();\n  gl_FrontColor = gl_Color;\n  gl_TexCoord[0] = gl_MultiTexCoord0;\n}\n",
        );
        assert!(vs.compat.matrices);
        assert!(vs.compat.attributes);
        assert!(vs.compat.varyings);
        assert!(vs.compat.ftransform);
        assert!(vs.source.contains("uniform mat4 proton_ModelViewProjectionMatrix;"));
        assert!(vs.source.contains("in vec4 proton_Vertex;"));
        assert!(vs.source.contains("vec4 ftransform()"));
        assert!(vs.source.contains("proton_Color = proton_ColorIn;"), "{}", vs.source);
        assert!(vs.source.contains("proton_TexCoord[0] = proton_MultiTexCoord0;"));
        assert_no_legacy_builtins(&vs.source);
    }

    #[test]
    fn medium_legacy_shader_pair_translates_consistently() {
        let vs = vertex(
            "#version 120\n\
             uniform float uTime;\n\
             varying vec4 vColor;\n\
             varying vec2 vUv;\n\
             varying float vFog;\n\
             void main() {\n\
               vec4 position = gl_Vertex;\n\
               position.y += sin(uTime + position.x) * 0.05;\n\
               gl_Position = gl_ModelViewProjectionMatrix * position;\n\
               vColor = gl_Color;\n\
               vUv = (gl_TextureMatrix[0] * gl_MultiTexCoord0).st;\n\
               vFog = gl_FogFragCoord;\n\
               gl_TexCoord[0] = gl_MultiTexCoord0;\n\
             }\n",
        );
        let fs = fragment(
            "#version 120\n\
             uniform sampler2D uAtlas;\n\
             uniform sampler2D uLightMap;\n\
             uniform vec3 uLightDir;\n\
             varying vec4 vColor;\n\
             varying vec2 vUv;\n\
             varying float vFog;\n\
             vec4 shade(vec3 normal) {\n\
               float lambert = max(dot(normalize(normal), uLightDir), 0.0);\n\
               return vec4(vec3(lambert * 0.9 + 0.1), 1.0);\n\
             }\n\
             void main() {\n\
               vec4 albedo = texture2D(uAtlas, vUv);\n\
               vec4 light = texture2D(uLightMap, gl_TexCoord[0].st);\n\
               vec4 lit = albedo * shade(vec3(0.0, 1.0, 0.0)) * light;\n\
               if (lit.a < 0.1) discard;\n\
               gl_FragColor = mix(lit * vColor, vec4(0.6, 0.7, 1.0, 1.0), clamp(vFog, 0.0, 1.0));\n\
             }\n",
        );

        for (result, stage) in [(&vs, Stage::Vertex), (&fs, Stage::Fragment)] {
            assert!(result.source.starts_with("#version 300 es\n"));
            assert_eq!(result.source.matches("#version").count(), 1);
            assert!(result.source.contains("precision"));
            assert_no_legacy_builtins(&result.source);
            assert_eq!(result.stage, stage);
        }

        // Both stages must agree on the compatibility varying names, or linking fails.
        for name in ["proton_Color", "proton_TexCoord[8]", "proton_FogFragCoord"] {
            assert!(vs.source.contains(name), "vertex stage missing {name}");
        }
        assert!(fs.source.contains("in vec4 proton_TexCoord[8];"));
        assert!(fs.source.contains("in float proton_FogFragCoord;"));
        assert!(fs.source.contains("texture(uAtlas, vUv)"));
        assert!(!fs.source.contains("gl_TexCoord"));
        assert!(fs.source.contains("texture(uLightMap, proton_TexCoord[0].st)"));
        // Declarations are reported so the host can bind them.
        assert_eq!(
            vs.uniforms,
            [
                "proton_ModelViewMatrix",
                "proton_ProjectionMatrix",
                "proton_ModelViewProjectionMatrix",
                "proton_NormalMatrix",
                "proton_TextureMatrix",
            ]
        );
        assert_eq!(vs.attributes.len(), 11, "vertex, normal, colour and 8 texcoords");
        assert_eq!(vs.attributes[3], "proton_MultiTexCoord0");
        assert!(fs.uniforms.is_empty(), "fragment stage declared no matrices");
        assert!(fs.attributes.is_empty());

        // User uniforms and structs are untouched.
        assert!(fs.source.contains("uniform sampler2D uAtlas;"));
        assert!(fs.source.contains("vec4 shade(vec3 normal)"));
        assert!(fs.source.contains("discard;"));
    }

    /// Fragment inputs must be declared identically to vertex outputs.
    #[test]
    fn compatibility_varyings_match_between_stages() {
        let vs = vertex("#version 120\nvoid main() { gl_TexCoord[0] = gl_MultiTexCoord0; }\n");
        let fs = fragment("#version 120\nvoid main() { gl_FragColor = gl_Color * gl_TexCoord[0] + gl_SecondaryColor + gl_FogFragCoord; }\n");
        for declaration in [
            "vec4 proton_Color;",
            "vec4 proton_SecondaryColor;",
            "vec4 proton_TexCoord[8];",
            "float proton_FogFragCoord;",
        ] {
            assert!(
                vs.source.contains(&format!("out {declaration}")),
                "vertex stage is missing out {declaration}"
            );
            assert!(
                fs.source.contains(&format!("in {declaration}")),
                "fragment stage is missing in {declaration}"
            );
        }
    }

    #[test]
    fn preprocessor_directives_survive_and_extension_lines_are_dropped() {
        let result = fragment(
            "#version 120\n\
             #extension GL_ARB_draw_buffers : enable\n\
             #define SAT(x) clamp((x), 0.0, 1.0)\n\
             #ifdef GL_ES\n\
             precision mediump float;\n\
             #endif\n\
             void main() { gl_FragColor = vec4(SAT(0.5)); }\n",
        );
        assert!(result.notes.contains(&NOTE_EXTENSION));
        assert!(!result.source.contains("GL_ARB_draw_buffers"));
        assert!(result.source.contains("#define SAT(x) clamp((x), 0.0, 1.0)"));
        assert!(result.source.contains("#ifdef GL_ES"));
    }

    #[test]
    fn gles3_source_passes_through_untouched() {
        let original = "#version 300 es\nprecision highp float;\nout vec4 color;\nvoid main() { color = vec4(1.0); }\n";
        let result = fragment(original);
        assert_eq!(result.source, original);
        assert!(result.notes.contains(&NOTE_PASSTHROUGH));
    }

    #[test]
    fn unsupported_inputs_are_rejected_instead_of_mangled() {
        let cases: [(&[u8], Stage, Error); 6] = [
            (b"", Stage::Vertex, Error::Empty),
            (b"void main() {}", Stage::Vertex, Error::MissingVersion),
            (b"#version 330 core\nvoid main() {}", Stage::Vertex, Error::UnsupportedVersion(330)),
            (b"#version 460\nvoid main() {}", Stage::Vertex, Error::UnsupportedVersion(460)),
            (b"#version 150\nvoid main() { gl_FragData[0] = vec4(1.0); }", Stage::Fragment, Error::FragData),
            (b"#version 150\n\0", Stage::Vertex, Error::NulByte),
        ];
        for (source, stage, expected) in cases {
            match translate(source, stage) {
                Err(error) => assert_eq!(error, expected),
                Ok(translation) => panic!("expected {expected:?}, translated to {:?}", translation.source),
            }
        }
        assert_eq!(translate(b"#version 150\n\xff", Stage::Vertex), Err(Error::NotUtf8));
        assert_eq!(
            translate(b"#version 150\n#version 150\n", Stage::Vertex),
            Err(Error::DuplicateVersion)
        );
    }

    #[test]
    fn stage_mapping_matches_gl_enums() {
        assert_eq!(Stage::from_gl(0x8B30), Some(Stage::Fragment));
        assert_eq!(Stage::from_gl(0x8B31), Some(Stage::Vertex));
        assert_eq!(Stage::from_gl(0x8DD9), None);
    }
}
