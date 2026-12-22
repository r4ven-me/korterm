//! OpenGL 3.3 backend. Works inside the GL context GTK makes current on a `GLArea`.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

use glow::HasContext;
use libloading::Library;

use crate::atlas::{Atlas, ATLAS_SIZE};
use crate::scene::Vertex;

const VERTEX_SHADER: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_fg;
layout(location = 3) in vec4 a_bg;
layout(location = 4) in float a_kind;
uniform vec2 u_viewport;
out vec2 v_uv;
out vec4 v_fg;
out vec4 v_bg;
out float v_kind;
void main() {
    vec2 ndc = a_pos / u_viewport * 2.0 - 1.0;
    gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
    v_uv = a_uv;
    v_fg = a_fg;
    v_bg = a_bg;
    v_kind = a_kind;
}
"#;

const FRAGMENT_SHADER: &str = r#"#version 330 core
in vec2 v_uv;
in vec4 v_fg;
in vec4 v_bg;
in float v_kind;
uniform sampler2D u_atlas;
uniform sampler2D u_color;
out vec4 frag_color;
void main() {
    if (v_uv.x < 0.0) {
        frag_color = v_bg;
        return;
    }
    if (v_kind > 0.5) {
        // Colour glyphs keep their own colours; their alpha blends over the cell background.
        vec4 texel = texture(u_color, v_uv);
        frag_color = mix(v_bg, vec4(texel.rgb, 1.0), texel.a);
        return;
    }
    // Glyph coverage is linear in light, so thin strokes look too faint on screen.
    // A gamma below 1 thickens the anti-aliased edges and makes text crisper.
    float coverage = pow(texture(u_atlas, v_uv).r, 0.7);
    frag_color = mix(v_bg, v_fg, coverage);
}
"#;

#[derive(Debug)]
pub enum GlError {
    NoLibrary,
    Shader(String),
    Link(String),
}

impl std::fmt::Display for GlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLibrary => write!(f, "neither libGL nor libEGL provides a proc loader"),
            Self::Shader(log) => write!(f, "shader compile failed: {log}"),
            Self::Link(log) => write!(f, "program link failed: {log}"),
        }
    }
}

impl std::error::Error for GlError {}

type ProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;

/// Proc loaders for the two context kinds GTK can create on Linux.
/// GLX contexts resolve through `glXGetProcAddressARB`, EGL ones through `eglGetProcAddress`.
fn loaders() -> &'static [(Library, &'static [u8])] {
    static LOADERS: OnceLock<Vec<(Library, &'static [u8])>> = OnceLock::new();
    LOADERS.get_or_init(|| {
        let candidates: [(&str, &'static [u8]); 2] = [
            ("libGL.so.1", b"glXGetProcAddressARB\0"),
            ("libEGL.so.1", b"eglGetProcAddress\0"),
        ];
        candidates
            .into_iter()
            .filter_map(|(lib, sym)| {
                // SAFETY: loading the system GL/EGL libraries runs no code we control.
                let library = unsafe { Library::new(lib) }.ok()?;
                // SAFETY: verify the required loader symbol before keeping the library.
                unsafe { library.get::<ProcAddress>(sym).ok()? };
                Some((library, sym))
            })
            .collect()
    })
}

fn proc_address(name: &str) -> *const c_void {
    let Ok(cname) = CString::new(name) else {
        return std::ptr::null();
    };
    for (lib, sym) in loaders() {
        // SAFETY: the symbol names and signature match the GLX and EGL specs.
        let Ok(func) = (unsafe { lib.get::<ProcAddress>(*sym) }) else {
            continue;
        };
        // SAFETY: called with a valid NUL-terminated name, on the thread owning the current context.
        let ptr = unsafe { func(cname.as_ptr()) };
        if !ptr.is_null() {
            return ptr;
        }
    }
    std::ptr::null()
}

/// The textures of one atlas: the single-channel glyph coverage and the colour glyphs.
#[derive(Clone, Copy)]
struct AtlasTextures {
    coverage: glow::Texture,
    colour: glow::Texture,
}

pub struct GlRenderer {
    gl: glow::Context,
    program: glow::Program,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    /// One pair of textures per atlas, keyed by the caller (the font size).
    textures: HashMap<u32, AtlasTextures>,
    u_viewport: Option<glow::UniformLocation>,
    u_atlas: Option<glow::UniformLocation>,
    u_color: Option<glow::UniformLocation>,
    vertex_count: i32,
}

impl Drop for GlRenderer {
    fn drop(&mut self) {
        // SAFETY: the renderer is dropped while its owning GLArea context is current.
        unsafe {
            for textures in self.textures.drain().map(|(_, textures)| textures) {
                self.gl.delete_texture(textures.coverage);
                self.gl.delete_texture(textures.colour);
            }
            self.gl.delete_buffer(self.vbo);
            self.gl.delete_vertex_array(self.vao);
            self.gl.delete_program(self.program);
        }
    }
}

/// Creates the two textures of an atlas, with nearest filtering and clamped edges.
///
/// # Safety
/// The GL context must be current.
unsafe fn create_atlas_textures(gl: &glow::Context) -> Result<AtlasTextures, GlError> {
    let create = || -> Result<glow::Texture, GlError> {
        let texture = gl.create_texture().map_err(GlError::Link)?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        for (name, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
        }
        Ok(texture)
    };
    let coverage = create()?;
    let colour = match create() {
        Ok(colour) => colour,
        Err(err) => {
            gl.delete_texture(coverage);
            return Err(err);
        }
    };
    Ok(AtlasTextures { coverage, colour })
}

impl GlRenderer {
    /// Must be called while the target GL context is current.
    pub fn new() -> Result<Self, GlError> {
        if loaders().is_empty() {
            return Err(GlError::NoLibrary);
        }
        // SAFETY: the loader only returns addresses valid for the current context.
        let gl = unsafe { glow::Context::from_loader_function(proc_address) };

        // SAFETY: all calls below run on the thread with the context current, and every
        // object created here is owned by this struct.
        unsafe {
            let program = compile_program(&gl)?;
            let vao = match gl.create_vertex_array() {
                Ok(vao) => vao,
                Err(err) => {
                    gl.delete_program(program);
                    return Err(GlError::Link(err));
                }
            };
            let vbo = match gl.create_buffer() {
                Ok(vbo) => vbo,
                Err(err) => {
                    gl.delete_vertex_array(vao);
                    gl.delete_program(program);
                    return Err(GlError::Link(err));
                }
            };
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let stride = std::mem::size_of::<Vertex>() as i32;
            let floats = |index: u32, count: i32, offset: usize| {
                gl.enable_vertex_attrib_array(index);
                gl.vertex_attrib_pointer_f32(
                    index,
                    count,
                    glow::FLOAT,
                    false,
                    stride,
                    offset as i32,
                );
            };
            floats(0, 2, std::mem::offset_of!(Vertex, pos));
            floats(1, 2, std::mem::offset_of!(Vertex, uv));
            floats(2, 4, std::mem::offset_of!(Vertex, fg));
            floats(3, 4, std::mem::offset_of!(Vertex, bg));
            floats(4, 1, std::mem::offset_of!(Vertex, kind));
            gl.bind_vertex_array(None);

            let u_viewport = gl.get_uniform_location(program, "u_viewport");
            let u_atlas = gl.get_uniform_location(program, "u_atlas");
            let u_color = gl.get_uniform_location(program, "u_color");

            Ok(Self {
                u_viewport,
                u_atlas,
                u_color,
                program,
                vao,
                vbo,
                textures: HashMap::new(),
                gl,
                vertex_count: 0,
            })
        }
    }

    /// Starts a frame: clears the whole `viewport` and binds the program. For each area of the
    /// frame call `bind_atlas` with the atlas its glyphs come from, then `draw_region`.
    pub fn begin_frame(&mut self, viewport: [f32; 2], clear: [f32; 4]) {
        // SAFETY: the context is current, and every GL object used here is owned by `self`.
        unsafe {
            let gl = &self.gl;
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(0, 0, viewport[0] as i32, viewport[1] as i32);
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);

            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
        }
    }

    /// Makes `atlas` the one the following draws sample. Its pixels are uploaded when they changed,
    /// and all of them the first time `key` is seen. Each key keeps its own textures.
    pub fn bind_atlas(&mut self, key: u32, atlas: &mut Atlas) {
        // SAFETY: the context is current, and the textures belong to this renderer.
        unsafe {
            let fresh = !self.textures.contains_key(&key);
            if fresh {
                match create_atlas_textures(&self.gl) {
                    Ok(textures) => {
                        self.textures.insert(key, textures);
                    }
                    Err(err) => {
                        eprintln!("korterm: {err}");
                        return;
                    }
                }
            }
            let textures = self.textures[&key];
            let gl = &self.gl;

            let coverage_dirty = atlas.take_dirty();
            if fresh || coverage_dirty {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(textures.coverage));
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::R8 as i32,
                    ATLAS_SIZE as i32,
                    ATLAS_SIZE as i32,
                    0,
                    glow::RED,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(atlas.pixels())),
                );
            }
            let colour_dirty = atlas.take_color_dirty();
            if (fresh || colour_dirty) && !atlas.color_pixels().is_empty() {
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_2D, Some(textures.colour));
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    ATLAS_SIZE as i32,
                    ATLAS_SIZE as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(atlas.color_pixels())),
                );
            }

            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(textures.coverage));
            gl.uniform_1_i32(self.u_atlas.as_ref(), 0);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(textures.colour));
            gl.uniform_1_i32(self.u_color.as_ref(), 1);
            gl.active_texture(glow::TEXTURE0);
        }
    }

    /// Deletes the textures of every atlas. The next `bind_atlas` for a key creates them again.
    pub fn forget_atlases(&mut self) {
        // SAFETY: the context is current; the textures are owned by this renderer and dropped here.
        unsafe {
            let gl = &self.gl;
            for (_, textures) in self.textures.drain() {
                gl.delete_texture(textures.coverage);
                gl.delete_texture(textures.colour);
            }
        }
    }

    /// Draws `vertices` into the rectangle `region` = `[x, y, width, height]` of a frame that
    /// is `frame_height` pixels tall. Vertex positions are relative to the region's top left.
    pub fn draw_region(&mut self, vertices: &[Vertex], region: [f32; 4], frame_height: f32) {
        let [x, y, width, height] = region;
        // GL counts rows from the bottom; the region is given from the top.
        let bottom = frame_height - y - height;
        // SAFETY: the context is current and `begin_frame` bound the program and buffers.
        unsafe {
            let gl = &self.gl;
            gl.viewport(x as i32, bottom as i32, width as i32, height as i32);
            gl.scissor(x as i32, bottom as i32, width as i32, height as i32);
            gl.enable(glow::SCISSOR_TEST);
            gl.uniform_2_f32(self.u_viewport.as_ref(), width, height);
            let bytes = std::slice::from_raw_parts(
                vertices.as_ptr() as *const u8,
                std::mem::size_of_val(vertices),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
            gl.draw_arrays(glow::TRIANGLES, 0, vertices.len() as i32);
            self.vertex_count = vertices.len() as i32;
            // Leave the default state for whatever draws next.
            gl.disable(glow::SCISSOR_TEST);
        }
    }

    /// Submits queued GL draw commands so GSK's shared context sees the updated FBO texture
    /// immediately on the current frame.
    pub fn flush(&self) {
        // SAFETY: called at the end of a frame while the owning GLArea context is current.
        unsafe {
            self.gl.flush();
        }
    }

    /// Number of vertices submitted by the last `draw`. Useful for debugging.
    pub fn last_vertex_count(&self) -> i32 {
        self.vertex_count
    }
}

/// Compiles and links the shader program. Logs are returned on failure.
unsafe fn compile_program(gl: &glow::Context) -> Result<glow::Program, GlError> {
    let program = gl.create_program().map_err(GlError::Link)?;
    let mut shaders = Vec::with_capacity(2);
    for (kind, source) in [
        (glow::VERTEX_SHADER, VERTEX_SHADER),
        (glow::FRAGMENT_SHADER, FRAGMENT_SHADER),
    ] {
        let shader = gl.create_shader(kind).map_err(GlError::Shader)?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            gl.delete_program(program);
            for shader in shaders {
                gl.delete_shader(shader);
            }
            return Err(GlError::Shader(log));
        }
        gl.attach_shader(program, shader);
        shaders.push(shader);
    }
    gl.link_program(program);
    for shader in shaders {
        gl.detach_shader(program, shader);
        gl.delete_shader(shader);
    }
    if !gl.get_program_link_status(program) {
        let log = gl.get_program_info_log(program);
        gl.delete_program(program);
        return Err(GlError::Link(log));
    }
    Ok(program)
}
