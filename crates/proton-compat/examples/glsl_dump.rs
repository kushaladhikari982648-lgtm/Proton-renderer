//! Print translated shaders so the translator's real output can be inspected
//! without a GPU, a device or a running game.
//!
//! ```sh
//! cargo run -p proton-compat --example glsl_dump
//! ```

// The library target is `proton_renderer` even though the package is
// `proton-compat`; examples link against the library name.
use proton_renderer::glsl::{translate, Stage};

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
    if wanted("rejected") {
        // Outside the supported subset: callers submit the original source instead.
        dump("rejected", "#version 330 core\nvoid main() {}\n", Stage::Vertex);
    }
}
