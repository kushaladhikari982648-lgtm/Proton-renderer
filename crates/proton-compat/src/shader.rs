//! Experimental, deliberately narrow desktop GLSL 1.50 source adaptation.
//!
//! This is not a parser or a general desktop GLSL translator. It handles the
//! version/precision differences for simple shaders only; the GLES compiler is
//! still responsible for rejecting unsupported syntax and semantics.

/// Rewrite a simple desktop 1.50 source to GLES 3.00. Return `None` when the
/// source is outside this deliberately conservative subset. In particular,
/// additional preprocessor directives are not handled: inserting declarations
/// before `#extension` would be invalid and macros may alter version semantics.
pub(crate) fn translate_150(source: &[u8]) -> Option<Vec<u8>> {
    if source.contains(&0) { return None; }
    let text = std::str::from_utf8(source).ok()?;
    let version_start = text.find(|c: char| !c.is_ascii_whitespace())?;
    // GLSL requires #version to appear before any non-comment source. This
    // initial subset intentionally declines even leading comments.
    let version_end = text[version_start..].find('\n').map(|i| version_start + i)?;
    let directive: Vec<_> = text[version_start..version_end].split_ascii_whitespace().collect();
    if directive.as_slice() != ["#version", "150"] { return None; }
    let body = &text[version_end + 1..];
    if body.lines().any(|line| line.trim_start().starts_with('#')) { return None; }
    let next_line = text[..=version_end].bytes().filter(|b| *b == b'\n').count() + 1;
    let mut result = format!("#version 300 es\nprecision highp float;\nprecision highp int;\n#line {next_line}\n").into_bytes();
    result.extend_from_slice(body.as_bytes());
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::translate_150;
    #[test]
    fn version_and_line_numbers() {
        let result = translate_150(b"\n#version 150\r\nin vec3 Position;\n").unwrap();
        assert_eq!(result, b"#version 300 es\nprecision highp float;\nprecision highp int;\n#line 3\nin vec3 Position;\n");
    }
    #[test]
    fn leaves_other_or_unsafe_inputs_untouched() {
        for text in [
            &b"#version 300 es\nvoid main() {}"[..],
            &b"#version 150 core\nvoid main() {}"[..],
            &b"// comment\n#version 150\n"[..],
            &b"#version 150\n#extension GL_FOO : require\n"[..],
            &b"#version 150\n  #define X 1\n"[..],
            &b"#version 150"[..], &b"#version 150\n\0"[..], &b"#version 150\n\xff"[..],
        ] { assert!(translate_150(text).is_none()); }
    }
}
