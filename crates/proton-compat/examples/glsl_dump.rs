//! Print translated shaders so the translator's real output can be inspected
//! without a GPU, a device or a running game.
//!
//! ```sh
//! cargo run -p proton-compat --example glsl_dump
//! ```

// The library target is `proton_renderer` even though the package is
// `proton-compat`; examples link against the library name.
use proton_renderer::fixed_state::{draw_plan, FixedState, UniformValue};
use proton_renderer::glsl::{translate, Stage};
use proton_renderer::immediate::MatrixMode;

const VERTEX: &str = r#"#version 120
attribute vec3 aPadding; // unused legacy attribute
varying vec4 vColor;
varying vec2 vUv;
varying float vFog;

void main() {
    vec4 position = gl_Vertex;
    position.y += sin(position.x * 0.1) * 0.02;
    gl_Position = gl_ModelViewProjectionMatrix * position;
    vec4 normal = vec4(gl_Normal, 1.0);
    vColor = gl_Color * (0.5 + 0.5 * normal.y);
    vUv = (gl_TextureMatrix[0] * gl_MultiTexCoord0).st;
    vFog = gl_FogFragCoord;
    gl_TexCoord[0] = gl_MultiTexCoord0;
}
"#;

const FRAGMENT: &str = r#"#version 120
#extension GL_ARB_shader_texture_lod : enable

uniform sampler2D uAtlas;
uniform sampler2D uLightMap;
uniform vec3 uLightDir;
varying vec4 vColor;
varying vec2 vUv;
varying float vFog;

vec4 shade(vec3 normal) {
    float lambert = max(dot(normalize(normal), uLightDir), 0.0);
    return vec4(vec3(lambert * 0.9 + 0.1), 1.0);
}

void main() {
    // texture2D in a comment must stay untouched
    vec4 albedo = texture2D(uAtlas, vUv);
    vec4 light = texture2D(uLightMap, gl_TexCoord[0].st);
    vec4 lit = albedo * shade(vec3(0.0, 1.0, 0.0)) * light * vColor;
    if (lit.a < 0.1) discard;
    gl_FragColor = mix(lit, vec4(0.6, 0.7, 1.0, 1.0), clamp(vFog, 0.0, 1.0));
}
"#;

fn dump(name: &str, source: &str, stage: Stage) {
    println!("===== {name} ({stage:?}) =====");
    match translate(source.as_bytes(), stage) {
        Ok(result) => {
            println!("compat: {:?}", result.compat);
            println!("notes: {:?}", result.notes);
            println!("{}", result.source);
        }
        Err(error) => println!("rejected: {error}"),
    }
}

/// End-to-end: fixed-function state -> derived matrices -> uniform bindings.
///
/// The numbers are chosen so they can be checked by hand: an orthographic
/// frustum of (-8..8, -4.5..4.5) with the modelview translated by (2, 1, -10)
/// must place the world origin at clip (0.25, 0.2222, ..).
fn dump_state_plan() {
    let vertex = translate(VERTEX.as_bytes(), Stage::Vertex).expect("vertex translates");
    let mut state = FixedState::new();
    state.matrix_mode(MatrixMode::Projection);
    state.ortho(-8.0, 8.0, -4.5, 4.5, 1.0, 100.0);
    state.matrix_mode(MatrixMode::ModelView);
    state.translate(2.0, 1.0, -10.0);
    state.matrix_mode(MatrixMode::Texture);
    state.translate(0.5, 0.5, 0.0);
    state.set_color([0.8, 0.85, 1.0, 1.0]);
    state.set_tex_coord(0, [0.25, 0.75, 0.0, 1.0]).expect("unit 0");

    let derived = state.derive();
    let clip = derived.modelview_projection.transform([0.0, 0.0, 0.0, 1.0]);
    println!("===== state plan =====");
    println!(
        "clip(origin) = [{:.4}, {:.4}, {:.4}, {:.4}]",
        clip[0], clip[1], clip[2], clip[3]
    );
    println!("normal_singular = {}", derived.normal_singular);

    let plan = draw_plan(Stage::Vertex, &vertex.uniforms, &vertex.attributes, &state);
    for binding in &plan.uniforms {
        match &binding.value {
            UniformValue::Mat4(values) => {
                println!("{} = [{:.3} {:.3} {:.3} {:.3} | {:.3} {:.3} {:.3} {:.3} | {:.3} {:.3} {:.3} {:.3} | {:.3} {:.3} {:.3} {:.3}]",
                    binding.name,
                    values[0], values[1], values[2], values[3],
                    values[4], values[5], values[6], values[7],
                    values[8], values[9], values[10], values[11],
                    values[12], values[13], values[14], values[15])
            }
            UniformValue::Mat3(values) => {
                println!("{} = [{:.3} {:.3} {:.3} | {:.3} {:.3} {:.3} | {:.3} {:.3} {:.3}]",
                    binding.name,
                    values[0], values[1], values[2],
                    values[3], values[4], values[5],
                    values[6], values[7], values[8])
            }
            UniformValue::Mat4Array(values) => {
                println!("{} = [{} matrices], unit0 column3 = [{:.2} {:.2} {:.2}]",
                    binding.name, values.len(), values[0][12], values[0][13], values[0][14])
            }
            other => println!("{} = {other:?}", binding.name),
        }
    }
    for binding in &plan.attributes {
        println!("attribute {} = {:?}", binding.name, binding.value);
    }
}

fn main() {
    // Optional stage filter: `glsl_dump vertex` prints only that shader.
    let filter = std::env::args().nth(1);
    let wanted = |name: &str| filter.as_deref().map_or(true, |value| value == name);
    if wanted("vertex") {
        dump("vertex", VERTEX, Stage::Vertex);
    }
    if wanted("fragment") {
        dump("fragment", FRAGMENT, Stage::Fragment);
    }
    if wanted("state") {
        dump_state_plan();
    }
    if wanted("rejected") {
        // Outside the supported subset: callers submit the original source instead.
        dump("rejected", "#version 330 core\nvoid main() {}\n", Stage::Vertex);
    }
}
