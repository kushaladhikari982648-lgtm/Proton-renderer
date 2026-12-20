//! Typed GLES 2 entry points provided by Android.
use std::ffi::{c_char,c_void};
use proton_gl::Gl;

#[link(name = "GLESv2")]
extern "system" {
    fn glCreateProgram() -> u32;
    fn glDeleteProgram(_: u32);
    fn glCreateShader(_: u32) -> u32;
    fn glShaderSource(_: u32, _: i32, _: *const *const c_char, _: *const i32);
    fn glCompileShader(_: u32);
    fn glGetShaderiv(_: u32, _: u32, _: *mut i32);
    fn glGetShaderInfoLog(_: u32, _: i32, _: *mut i32, _: *mut c_char);
    fn glDeleteShader(_: u32);
    fn glAttachShader(_: u32, _: u32);
    fn glBindAttribLocation(_: u32, _: u32, _: *const c_char);
    fn glLinkProgram(_: u32);
    fn glGetProgramiv(_: u32, _: u32, _: *mut i32);
    fn glGetProgramInfoLog(_: u32, _: i32, _: *mut i32, _: *mut c_char);
    fn glDetachShader(_: u32, _: u32);
    fn glGenBuffers(_: i32, _: *mut u32);
    fn glDeleteBuffers(_: i32, _: *const u32);
    fn glBindBuffer(_: u32, _: u32);
    fn glBufferData(_: u32, _: isize, _: *const c_void, _: u32);
    fn glUseProgram(_: u32);
    fn glEnableVertexAttribArray(_: u32);
    fn glDisableVertexAttribArray(_: u32);
    fn glGetVertexAttribiv(_: u32, _: u32, _: *mut i32);
    fn glGetVertexAttribPointerv(_: u32, _: u32, _: *mut *mut c_void);
    fn glVertexAttribPointer(_: u32, _: i32, _: u32, _: u8, _: i32, _: *const c_void);
    fn glGetUniformLocation(_: u32, _: *const c_char) -> i32;
    fn glUniformMatrix4fv(_: i32, _: i32, _: u8, _: *const f32);
    fn glActiveTexture(_: u32);
    fn glBindTexture(_: u32, _: u32);
    fn glGenTextures(_: i32, _: *mut u32);
    fn glDeleteTextures(_: i32, _: *const u32);
    fn glTexParameteri(_: u32, _: u32, _: i32);
    fn glTexImage2D(_: u32, _: i32, _: i32, _: i32, _: i32, _: i32, _: u32, _: u32, _: *const c_void);
    fn glUniform1i(_: i32, _: i32);
    fn glGetIntegerv(_: u32, _: *mut i32);
    fn glGetError() -> u32;
    fn glGetString(name: u32) -> *const u8;
    fn glDrawArrays(_: u32, _: i32, _: i32);
    pub fn glViewport(x: i32, y: i32, width: i32, height: i32);
    pub fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    pub fn glClear(mask: u32);
    pub fn glEnable(cap: u32);
}

pub fn table() -> Gl {
    Gl {
        create_program: glCreateProgram,
        delete_program: glDeleteProgram,
        create_shader: glCreateShader,
        shader_source: glShaderSource,
        compile_shader: glCompileShader,
        get_shader_iv: glGetShaderiv,
        get_shader_info_log: glGetShaderInfoLog,
        delete_shader: glDeleteShader,
        attach_shader: glAttachShader,
        bind_attrib_location: glBindAttribLocation,
        link_program: glLinkProgram,
        get_program_iv: glGetProgramiv,
        get_program_info_log: glGetProgramInfoLog,
        detach_shader: glDetachShader,
        gen_buffers: glGenBuffers,
        delete_buffers: glDeleteBuffers,
        bind_buffer: glBindBuffer,
        buffer_data: glBufferData,
        use_program: glUseProgram,
        enable_vertex_attrib_array: glEnableVertexAttribArray,
        disable_vertex_attrib_array: glDisableVertexAttribArray,
        get_vertex_attrib_iv: glGetVertexAttribiv,
        get_vertex_attrib_pointer_v: glGetVertexAttribPointerv,
        vertex_attrib_pointer: glVertexAttribPointer,
        get_uniform_location: glGetUniformLocation,
        uniform_matrix_4fv: glUniformMatrix4fv,
        active_texture: glActiveTexture,
        bind_texture: glBindTexture,
        gen_textures: glGenTextures,
        delete_textures: glDeleteTextures,
        tex_parameter_i: glTexParameteri,
        tex_image_2d: glTexImage2D,
        uniform_1i: glUniform1i,
        get_integer_v: glGetIntegerv,
        get_error: glGetError,
        draw_arrays: glDrawArrays,
    }
}
