//! Shader generation for the desktop fixed-function pipeline (program 0).
//!
//! Desktop GL 1.1 has a complete pipeline behind "no shader bound": transform,
//! per-vertex lighting, texture application and coordinate generation, fog and
//! the alpha test. GLES 3 has none of it, so a renderer that draws with program 0
//! gets nothing. This module emits a complete GLSL ES 3.00 vertex/fragment pair
//! that reproduces that pipeline from the `proton_*` uniforms this crate
//! maintains.
//!
//! The generator is pure: it takes the state ([`LightingState`], [`Fog`],
//! [`AlphaTest`]) plus the features in use and returns source strings and the
//! uniform/attribute names the caller must bind. Emitting only the code the state
//! needs keeps the shader small and makes the feature set visible in the output.
//!
//! What is reproduced: modelview/projection transform, per-vertex lighting
//! through [`LightingState`]'s equations (including `GL_COLOR_MATERIAL`), vertex
//! colours, one texture unit with the texture matrix applied and division by `q`,
//! fog on the eye-space depth, and the eight `glAlphaFunc` comparisons via
//! `discard`.
//!
//! What is not: multi-texture units beyond the first, `GL_SPOT_*` attenuation,
//! texture coordinate generation, `GL_LIGHT_MODEL_TWO_SIDE`, and per-fragment
//! lighting. Those are listed so the gap stays visible rather than implied.

use crate::alpha_test::AlphaTest;
use crate::fog::Fog;
use crate::lighting::LightingState;

/// Feature set the generated shader has to cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedFeatures {
    /// Sample texture unit 0 and multiply it into the vertex colour.
    pub textured: bool,
    /// Use the lighting equations instead of the incoming vertex colour.
    pub lighting: bool,
    /// `GL_FLAT` shading.
    pub flat_shading: bool,
    /// Mix towards `GL_FOG_COLOR` on the eye-space depth.
    pub fog: bool,
    /// Discard fragments that fail `glAlphaFunc`.
    pub alpha_test: bool,
    /// The vertex attribute already holds a clip-space position, as immediate
    /// mode produces. The stage then ignores the matrix uniforms and the normal,
    /// so [`crate::batch_upload`] can draw it without any transform.
    pub pre_transformed: bool,
}

impl FixedFeatures {
    /// The features the state asks for. `textured` comes from the draw call
    /// (whether a texture is bound), not from a state flag.
    pub fn from_state(lighting: &LightingState, fog: &Fog, alpha_test: &AlphaTest, textured: bool) -> Self {
        Self {
            textured,
            lighting: lighting.enabled,
            // Flat shading only means anything when lighting computes the colour.
            flat_shading: lighting.enabled && lighting.flat_shading,
            fog: fog.enabled,
            alpha_test: alpha_test.active(),
            pre_transformed: false,
        }
    }
}

impl Default for FixedFeatures {
    fn default() -> Self {
        Self {
            textured: false,
            lighting: false,
            flat_shading: false,
            fog: false,
            alpha_test: false,
            pre_transformed: false,
        }
    }
}

/// Generated program source plus the names a host must bind.
#[derive(Clone, Debug, PartialEq)]
pub struct FixedShader {
    pub vertex: String,
    pub fragment: String,
    /// Uniform names in declaration order; every one appears in the source.
    pub uniforms: Vec<&'static str>,
    /// Attribute names in declaration order.
    pub attributes: Vec<&'static str>,
}

impl FixedShader {
    /// Whether both stages declare `name`.
    pub fn declares(&self, name: &str) -> bool {
        self.uniforms.contains(&name) || self.attributes.contains(&name)
    }
}

/// Build the shader for the given feature set.
///
/// Use [`FixedFeatures::from_state`] for the features the current state asks
/// for, or build the set by hand to keep a path compiled in and switch it off
/// through its uniform instead (a renderer may keep the alpha test linked and
/// drive it with `GL_ALWAYS`).
pub fn generate(features: FixedFeatures) -> FixedShader {
    let mut uniforms: Vec<&'static str> = Vec::new();
    let mut attributes: Vec<&'static str> = Vec::new();
    let mut vertex = String::new();
    let mut fragment = String::new();

    // ---------------------------------------------------------------- header --
    vertex.push_str("#version 300 es\n");
    vertex.push_str("precision highp float;\nprecision highp int;\nprecision highp sampler2D;\n");
    fragment.push_str("#version 300 es\n");
    fragment.push_str("precision mediump float;\nprecision mediump int;\nprecision lowp sampler2D;\n");

    // ---------------------------------------------------------------- uniforms --
    // A pre-transformed batch carries clip-space positions already: no matrices
    // and no normal matrix are needed, and asking for them would make the caller
    // upload values the shader never reads.
    let transforming = !features.pre_transformed;
    if transforming {
        vertex.push_str("uniform mat4 proton_ModelViewMatrix;\n");
        vertex.push_str("uniform mat4 proton_ProjectionMatrix;\n");
        uniforms.push("proton_ModelViewMatrix");
        uniforms.push("proton_ProjectionMatrix");

        if features.textured {
            vertex.push_str("uniform mat4 proton_TextureMatrix[1];\n");
            uniforms.push("proton_TextureMatrix[0]");
        }
    }
    if features.lighting && transforming {
        vertex.push_str("uniform mat3 proton_NormalMatrix;\n");
        uniforms.push("proton_NormalMatrix");
        for name in lighting_uniform_names() {
            vertex.push_str(&lighting_uniform_declaration(name));
            uniforms.push(name);
        }
    }
    if features.textured {
        fragment.push_str("uniform sampler2D proton_Texture0;\n");
        uniforms.push("proton_Texture0");
    }
    if features.alpha_test {
        fragment.push_str("uniform int proton_AlphaFunc;\n");
        fragment.push_str("uniform float proton_AlphaRef;\n");
        uniforms.push("proton_AlphaFunc");
        uniforms.push("proton_AlphaRef");
    }
    if features.fog {
        fragment.push_str("uniform vec4 proton_FogColor;\n");
        fragment.push_str("uniform vec4 proton_FogParams;\n");
        uniforms.push("proton_FogColor");
        uniforms.push("proton_FogParams");
    }

    // -------------------------------------------------------------- attributes --
    vertex.push_str("in vec4 proton_Vertex;\n");
    attributes.push("proton_Vertex");
    if transforming {
        vertex.push_str("in vec3 proton_Normal;\n");
        attributes.push("proton_Normal");
    }
    vertex.push_str("in vec4 proton_ColorIn;\n");
    attributes.push("proton_ColorIn");
    if features.textured {
        vertex.push_str("in vec4 proton_MultiTexCoord0;\n");
        attributes.push("proton_MultiTexCoord0");
    }

    // ---------------------------------------------------------------- varyings --
    // `flat` is how GLSL ES reproduces `GL_FLAT`: the fragment sees one vertex's
    // colour instead of an interpolated one.
    let color_qualifier = if features.flat_shading { "flat out" } else { "out" };
    let color_input = if features.flat_shading { "flat in" } else { "in" };
    vertex.push_str(&format!("{color_qualifier} vec4 proton_Color;\n"));
    vertex.push_str("out float proton_FogFragCoord;\n");
    fragment.push_str(&format!("{color_input} vec4 proton_Color;\n"));
    fragment.push_str("in float proton_FogFragCoord;\n");
    if features.textured {
        vertex.push_str("out vec4 proton_TexCoord[1];\n");
        fragment.push_str("in vec4 proton_TexCoord[1];\n");
    }
    fragment.push_str("out vec4 proton_FragColor;\n");

    // ------------------------------------------------------------ vertex body --
    vertex.push_str("void main() {\n");
    if transforming {
        vertex.push_str("    vec4 eye = proton_ModelViewMatrix * proton_Vertex;\n");
        vertex.push_str("    gl_Position = proton_ProjectionMatrix * eye;\n");
    } else {
        vertex.push_str("    gl_Position = proton_Vertex;\n");
    }
    if features.lighting && transforming {
        vertex.push_str("    vec4 vertexColor = proton_ColorIn;\n");
        vertex.push_str("    int mask = proton_ColorMaterialMask;\n");
        for (component, bit) in [("Ambient", 1), ("Diffuse", 2), ("Specular", 4), ("Emission", 8)] {
            vertex.push_str(&format!(
                "    vec4 material{component} = ((mask & {bit}) != 0) ? vertexColor : proton_Material{component};\n"
            ));
        }
        vertex.push_str("    vec3 n = normalize(proton_NormalMatrix * proton_Normal);\n");
        vertex.push_str("    vec3 eyeDir = vec3(0.0, 0.0, 1.0);\n");
        vertex.push_str("    vec4 lit = materialEmission + materialAmbient * proton_LightModelAmbient;\n");
        vertex.push_str("    for (int i = 0; i < proton_LightCount; ++i) {\n");
        vertex.push_str("        vec4 lightPosition = proton_LightPosition[i];\n");
        vertex.push_str(
            "        vec3 lightDir = (lightPosition.w == 0.0)\n            ? normalize(lightPosition.xyz)\n            : normalize(lightPosition.xyz - eye.xyz);\n",
        );
        vertex.push_str("        float nDotL = max(dot(n, lightDir), 0.0);\n");
        vertex.push_str("        vec3 halfDir = normalize(lightDir + eyeDir);\n");
        vertex.push_str(
            "        float specularTerm = (nDotL > 0.0) ? pow(max(dot(n, halfDir), 0.0), proton_MaterialShininess) : 0.0;\n",
        );
        vertex.push_str("        lit.rgb += proton_LightAmbient[i].rgb * materialAmbient.rgb\n");
        vertex.push_str("                 + proton_LightDiffuse[i].rgb * materialDiffuse.rgb * nDotL\n");
        vertex.push_str("                 + proton_LightSpecular[i].rgb * materialSpecular.rgb * specularTerm;\n");
        vertex.push_str("    }\n");
        vertex.push_str("    lit = clamp(lit, 0.0, 1.0);\n");
        vertex.push_str("    lit.a = (proton_ColorMaterialAlpha > 0.5) ? vertexColor.a : proton_MaterialDiffuse.a;\n");
        vertex.push_str("    proton_Color = lit;\n");
    } else {
        vertex.push_str("    proton_Color = proton_ColorIn;\n");
    }
    if features.textured {
        if transforming {
            vertex.push_str("    proton_TexCoord[0] = proton_TextureMatrix[0] * proton_MultiTexCoord0;\n");
        } else {
            vertex.push_str("    proton_TexCoord[0] = proton_MultiTexCoord0;\n");
        }
    }
    if transforming {
        // Desktop GL's fog coordinate is the eye-space depth, so it is the
        // distance along the view direction, not the distance to the eye.
        vertex.push_str("    proton_FogFragCoord = abs(eye.z);\n");
    } else {
        // A pre-transformed batch lost its eye-space position when it was baked;
        // reporting zero keeps the shader valid instead of inventing a depth.
        vertex.push_str("    proton_FogFragCoord = 0.0;\n");
    }
    vertex.push_str("}\n");

    // ---------------------------------------------------------- fragment body --
    if features.alpha_test {
        fragment.push_str(&alpha_predicate());
    }
    fragment.push_str("void main() {\n");
    if features.textured {
        fragment.push_str("    vec4 color = proton_Color * texture(proton_Texture0, proton_TexCoord[0].xy / proton_TexCoord[0].w);\n");
    } else {
        fragment.push_str("    vec4 color = proton_Color;\n");
    }
    if features.alpha_test {
        fragment.push_str("    if (!proton_AlphaPass(color.a)) discard;\n");
    }
    if features.fog {
        fragment.push_str(&fog_block());
    }
    fragment.push_str("    proton_FragColor = color;\n");
    fragment.push_str("}\n");

    FixedShader { vertex, fragment, uniforms, attributes }
}

/// Uniform names the lighting equations read, in declaration order.
pub fn lighting_uniform_names() -> Vec<&'static str> {
    let mut names = vec![
        "proton_LightCount",
        "proton_LightPosition[0]",
        "proton_LightAmbient[0]",
        "proton_LightDiffuse[0]",
        "proton_LightSpecular[0]",
        "proton_MaterialAmbient",
        "proton_MaterialDiffuse",
        "proton_MaterialSpecular",
        "proton_MaterialEmission",
        "proton_MaterialShininess",
        "proton_LightModelAmbient",
        "proton_ColorMaterialMask",
        "proton_ColorMaterialAlpha",
    ];
    names.shrink_to_fit();
    names
}

fn lighting_uniform_declaration(name: &str) -> String {
    match name {
        "proton_LightCount" => "uniform int proton_LightCount;\n".to_string(),
        "proton_LightPosition[0]" => "uniform vec4 proton_LightPosition[8];\n".to_string(),
        "proton_LightAmbient[0]" => "uniform vec4 proton_LightAmbient[8];\n".to_string(),
        "proton_LightDiffuse[0]" => "uniform vec4 proton_LightDiffuse[8];\n".to_string(),
        "proton_LightSpecular[0]" => "uniform vec4 proton_LightSpecular[8];\n".to_string(),
        "proton_MaterialShininess" => "uniform float proton_MaterialShininess;\n".to_string(),
        "proton_ColorMaterialMask" => "uniform int proton_ColorMaterialMask;\n".to_string(),
        "proton_ColorMaterialAlpha" => "uniform float proton_ColorMaterialAlpha;\n".to_string(),
        other => format!("uniform vec4 {other};\n"),
    }
}

/// `discard` replacement for `glAlphaFunc`, switching on the GL enum so the
/// function can change without a relink.
fn alpha_predicate() -> String {
    let mut out = String::from("bool proton_AlphaPass(float a) {\n");
    for (enum_value, name, expression) in [
        (0x0200, "GL_NEVER", "false"),
        (0x0201, "GL_LESS", "a < proton_AlphaRef"),
        (0x0202, "GL_EQUAL", "a == proton_AlphaRef"),
        (0x0203, "GL_LEQUAL", "a <= proton_AlphaRef"),
        (0x0204, "GL_GREATER", "a > proton_AlphaRef"),
        (0x0205, "GL_NOTEQUAL", "a != proton_AlphaRef"),
        (0x0206, "GL_GEQUAL", "a >= proton_AlphaRef"),
    ] {
        out.push_str(&format!("    if (proton_AlphaFunc == 0x{enum_value:04X}) return {expression}; // {name}\n"));
    }
    // GL_ALWAYS, and any value the caller corrupted, keeps the fragment.
    out.push_str("    return true;\n}\n");
    out
}

fn fog_block() -> String {
    let mut out = String::from("    // GL_LINEAR is the default; GL_EXP and GL_EXP2 are 0x0800/0x0801.\n");
    out.push_str("    float fogFactor;\n");
    out.push_str("    if (proton_FogParams.w == float(0x2601)) {\n");
    out.push_str("        fogFactor = clamp((proton_FogParams.y - proton_FogFragCoord) / (proton_FogParams.y - proton_FogParams.x), 0.0, 1.0);\n");
    out.push_str("    } else if (proton_FogParams.w == float(0x0800)) {\n");
    out.push_str("        fogFactor = exp(-proton_FogParams.z * proton_FogFragCoord);\n");
    out.push_str("    } else {\n");
    out.push_str("        fogFactor = exp(-pow(proton_FogParams.z * proton_FogFragCoord, 2.0));\n");
    out.push_str("    }\n");
    out.push_str("    color.rgb = mix(proton_FogColor.rgb, color.rgb, clamp(fogFactor, 0.0, 1.0));\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> (LightingState, Fog, AlphaTest) {
        (LightingState::new(), Fog::new(), AlphaTest::new())
    }

    #[test]
    fn a_minimal_shader_is_es300_with_matched_varyings() {
        let (lighting, fog, alpha) = plain();
        assert_eq!(
            FixedFeatures::from_state(&lighting, &fog, &alpha, false),
            FixedFeatures::default(),
            "the default state asks for the minimal shader"
        );
        let shader = generate(FixedFeatures::default());
        assert!(shader.vertex.starts_with("#version 300 es\n"));
        assert!(shader.fragment.starts_with("#version 300 es\n"));
        assert!(shader.vertex.contains("precision highp float;"));
        assert!(shader.fragment.contains("precision mediump float;"));
        // Everything the fragment declares as input must be an output of the
        // vertex stage, or the program fails to link.
        for varying in ["proton_Color", "proton_FogFragCoord"] {
            assert!(shader.vertex.contains(&format!("out vec4 {varying}")) || shader.vertex.contains(&format!("out float {varying}")), "{varying}");
            assert!(shader.fragment.contains(&format!("in vec4 {varying}")) || shader.fragment.contains(&format!("in float {varying}")), "{varying}");
        }
        assert!(shader.fragment.contains("out vec4 proton_FragColor;"));
        assert!(!shader.vertex.contains("proton_NormalMatrix"), "no lighting uniforms without lighting");
        assert!(!shader.fragment.contains("proton_AlphaFunc"));
        assert!(!shader.fragment.contains("proton_FogColor"));
        assert!(!shader.vertex.contains("texture("), "texturing is a fragment-stage concern");
        assert!(shader.uniforms.contains(&"proton_ModelViewMatrix"));
        assert_eq!(shader.attributes, vec!["proton_Vertex", "proton_Normal", "proton_ColorIn"]);
    }

    #[test]
    fn lighting_emits_the_equation_and_every_uniform_it_reads() {
        let (mut lighting, _fog, _alpha) = plain();
        lighting.set_enabled(true);
        let features = FixedFeatures { lighting: true, ..FixedFeatures::default() };
        let shader = generate(features);

        assert!(shader.vertex.contains("uniform mat3 proton_NormalMatrix;"));
        assert!(shader.vertex.contains("uniform vec4 proton_LightPosition[8];"));
        assert!(shader.vertex.contains("for (int i = 0; i < proton_LightCount; ++i)"));
        assert!(shader.vertex.contains("proton_LightDiffuse[i].rgb * materialDiffuse.rgb * nDotL"));
        assert!(shader.vertex.contains("pow(max(dot(n, halfDir), 0.0), proton_MaterialShininess)"));
        assert!(shader.vertex.contains("(mask & 1) != 0"), "colour material picks the vertex colour");

        // Every uniform the source mentions is in the bind list, so the uploader
        // can never miss one.
        for name in lighting_uniform_names() {
            assert!(shader.uniforms.contains(&name), "{name} is not bindable");
        }
        for binding in lighting.uniforms() {
            assert!(shader.declares(binding.name), "{} is uploaded but not declared", binding.name);
        }
    }

    #[test]
    fn flat_shading_marks_the_colour_varying_flat() {
        let (_lighting, _fog, _alpha) = plain();
        let features = FixedFeatures { flat_shading: true, lighting: true, ..FixedFeatures::default() };
        let shader = generate(features);
        assert!(shader.vertex.contains("flat out vec4 proton_Color;"));
        assert!(shader.fragment.contains("flat in vec4 proton_Color;"));
    }

    #[test]
    fn texturing_samples_unit_zero_with_the_texture_matrix_and_q_division() {
        let (_lighting, _fog, _alpha) = plain();
        let features = FixedFeatures { textured: true, ..FixedFeatures::default() };
        let shader = generate(features);
        assert!(shader.vertex.contains("uniform mat4 proton_TextureMatrix[1];"));
        assert!(shader.vertex.contains("proton_TexCoord[0] = proton_TextureMatrix[0] * proton_MultiTexCoord0;"));
        assert!(shader.fragment.contains("uniform sampler2D proton_Texture0;"));
        assert!(
            shader.fragment.contains("texture(proton_Texture0, proton_TexCoord[0].xy / proton_TexCoord[0].w)"),
            "desktop GL divides texture coordinates by q"
        );
        assert!(shader.attributes.contains(&"proton_MultiTexCoord0"));
        assert!(!shader.fragment.contains("texture2D"), "ES 3 has no texture2D");
    }

    #[test]
    fn the_alpha_test_covers_all_eight_comparisons() {
        let (_lighting, _fog, mut alpha) = plain();
        alpha.set_enabled(true);
        alpha.set_func(crate::alpha_test::GL_GREATER);
        alpha.set_reference(0.5).expect("in range");
        assert!(alpha.active());
        let features = FixedFeatures { alpha_test: true, ..FixedFeatures::default() };
        let shader = generate(features);

        assert!(shader.fragment.contains("if (!proton_AlphaPass(color.a)) discard;"));
        for expression in [
            "return false; // GL_NEVER",
            "return a < proton_AlphaRef; // GL_LESS",
            "return a == proton_AlphaRef; // GL_EQUAL",
            "return a <= proton_AlphaRef; // GL_LEQUAL",
            "return a > proton_AlphaRef; // GL_GREATER",
            "return a != proton_AlphaRef; // GL_NOTEQUAL",
            "return a >= proton_AlphaRef; // GL_GEQUAL",
        ] {
            assert!(shader.fragment.contains(expression), "missing {expression}");
        }
        assert!(shader.fragment.contains("return true;"), "GL_ALWAYS falls through");
        assert!(shader.uniforms.contains(&"proton_AlphaFunc"));
        assert!(shader.uniforms.contains(&"proton_AlphaRef"));
    }

    #[test]
    fn fog_follows_the_three_modes_and_keeps_the_cpu_equations_in_step() {
        let (_lighting, mut fog, _alpha) = plain();
        fog.set_enabled(true);
        fog.start = 4.;
        fog.end = 64.;
        let features = FixedFeatures { fog: true, ..FixedFeatures::default() };
        let shader = generate(features);

        assert!(shader.fragment.contains("proton_FogParams.w == float(0x2601)"), "GL_LINEAR branch");
        assert!(shader.fragment.contains("proton_FogParams.w == float(0x0800)"), "GL_EXP branch");
        assert!(shader.fragment.contains("exp(-pow(proton_FogParams.z * proton_FogFragCoord, 2.0))"), "GL_EXP2");
        assert!(shader.fragment.contains("mix(proton_FogColor.rgb, color.rgb, clamp(fogFactor, 0.0, 1.0))"));
        assert!(shader.vertex.contains("proton_FogFragCoord = abs(eye.z);"), "eye-space depth");
        assert!(shader.uniforms.contains(&"proton_FogParams"));

        // The CPU reference and the shader must agree on the linear formula.
        assert!((fog.factor(34.) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn every_feature_together_produces_a_self_consistent_program() {
        let (mut lighting, mut fog, mut alpha) = plain();
        lighting.set_enabled(true);
        fog.set_enabled(true);
        alpha.set_enabled(true);
        alpha.set_func(crate::alpha_test::GL_GEQUAL);
        let features = FixedFeatures {
            textured: true,
            lighting: true,
            flat_shading: false,
            fog: true,
            alpha_test: true,
            pre_transformed: false,
        };
        let shader = generate(features);

        // Uniform names are unique, or two bindings would fight over a location.
        let mut names = shader.uniforms.clone();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "duplicate uniform name in {names:?}");

        // Every identifier the fragment stage reads must be declared in it: a
        // uniform, a varying, or a function it defines.
        for name in [
            "proton_Color",
            "proton_FogFragCoord",
            "proton_TexCoord",
            "proton_Texture0",
            "proton_FogColor",
            "proton_FogParams",
            "proton_AlphaFunc",
            "proton_AlphaRef",
            "proton_FragColor",
        ] {
            assert!(shader.fragment.contains(name), "fragment never mentions {name}");
        }
        assert!(shader.fragment.matches("{").count() == shader.fragment.matches("}").count());
        assert!(shader.vertex.matches("{").count() == shader.vertex.matches("}").count());
    }

    #[test]
    fn a_pre_transformed_batch_needs_no_matrices_or_normals() {
        let features = FixedFeatures {
            textured: true,
            lighting: true,
            pre_transformed: true,
            ..FixedFeatures::default()
        };
        let shader = generate(features);
        assert!(shader.vertex.contains("gl_Position = proton_Vertex;"));
        assert!(!shader.vertex.contains("proton_ModelViewMatrix"));
        assert!(!shader.vertex.contains("proton_ProjectionMatrix"));
        assert!(!shader.vertex.contains("proton_NormalMatrix"));
        assert!(!shader.uniforms.contains(&"proton_ModelViewMatrix"));
        assert!(
            !shader.attributes.contains(&"proton_Normal"),
            "a batch vertex carries no normal, so the stage must not ask for one"
        );
        assert!(shader.vertex.contains("proton_TexCoord[0] = proton_MultiTexCoord0;"));
        assert!(!shader.vertex.contains("proton_TextureMatrix"));
        assert!(shader.vertex.contains("proton_FogFragCoord = 0.0;"));
        assert!(
            shader.vertex.contains("proton_Color = proton_ColorIn;"),
            "lighting cannot run without normals, so the colour passes through"
        );
        assert!(!shader.vertex.contains("materialDiffuse"));
        // Everything the batch uploader binds is declared.
        for attribute in crate::batch_upload::Attribute::ALL {
            assert!(shader.attributes.contains(&attribute.name()), "{}", attribute.name());
        }
    }

    #[test]
    fn the_generated_uniform_lists_match_the_state_objects() {
        let (mut lighting, mut fog, mut alpha) = plain();
        lighting.set_enabled(true);
        fog.set_enabled(true);
        alpha.set_enabled(true);
        alpha.set_func(crate::alpha_test::GL_LESS);
        let shader = generate(FixedFeatures { lighting: true, fog: true, alpha_test: true, ..FixedFeatures::default() });

        for binding in lighting.uniforms().iter().chain(fog.uniforms().iter()).chain(alpha.uniforms().iter()) {
            assert!(
                shader.uniforms.contains(&binding.name),
                "state uploads {} but the shader does not bind it",
                binding.name
            );
        }
        // And the declaration for each is present in the stage that uses it.
        for name in ["proton_LightCount", "proton_FogParams", "proton_AlphaFunc"] {
            assert!(shader.vertex.contains(name) || shader.fragment.contains(name), "{name}");
        }
    }
}
