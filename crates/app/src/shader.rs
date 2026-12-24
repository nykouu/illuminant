//! Runs GLSL shaders off screen, so they also work without a window.

use glow::HasContext;
use gtk::prelude::*;
use gtk::{gdk, glib};
use illuminant_client::Rgb;
use illuminant_engine::media::Picture;

/// Rendered larger than needed, then averaged, which keeps fine detail from
/// flickering on single lights.
const W: usize = 148;
const H: usize = 112;
const SHRINK: usize = 2;

pub const EXAMPLE: &str = "\
// iTime, iResolution and iColors work here,
// and so do most single-pass shaders from Shadertoy.
void mainImage(out vec4 color, in vec2 pixel) {
    vec2 uv = pixel / iResolution.xy;
    float wave = sin(uv.x * 6.0 + iTime * 2.0) * cos(uv.y * 5.0 - iTime);
    vec3 c = mix(iColors[0], iColors[1], wave * 0.5 + 0.5);
    color = vec4(mix(c, iColors[2], smoothstep(0.5, 1.0, wave)), 1.0);
}
";

pub struct Renderer {
    context: gdk::GLContext,
    gl: glow::Context,
    target: glow::Framebuffer,
    header: String,
}

pub struct Program(glow::Program);

pub struct Inputs {
    pub time: f32,
    pub frame: i32,
    pub colors: [Rgb; 3],
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
}

/// Whether the shader takes its colours from the app.
pub fn uses_colors(source: &str) -> bool {
    words(source).any(|w| w == "iColors")
}

/// Wraps what people paste into something that compiles on its own.
fn complete(header: &str, source: &str) -> String {
    let mut own = String::new();
    // These belong at the top, where ours already are.
    for line in source.lines() {
        let start = line.trim_start().trim_start_matches('\u{feff}');
        if !start.starts_with("#version") && !start.starts_with("precision ") && !start.starts_with("#extension") {
            own.push_str(line);
        }
        own.push('\n');
    }
    let mut full = header.to_string();
    full += "uniform vec3 iColors[3];\n";
    if words(source).any(|w| w == "mainImage") && !words(source).any(|w| w == "gl_FragColor") {
        full += "uniform vec3 iResolution; uniform float iTime; uniform float iTimeDelta; uniform float iFrameRate;\n\
                 uniform int iFrame; uniform vec4 iMouse; uniform vec4 iDate; uniform float iSampleRate;\n\
                 uniform float iChannelTime[4]; uniform vec3 iChannelResolution[4];\n\
                 uniform sampler2D iChannel0; uniform sampler2D iChannel1; uniform sampler2D iChannel2; uniform sampler2D iChannel3;\n\
                 out vec4 illuminantColor;\n#line 1\n";
        full += &own;
        if !source.contains("void main(") {
            full += "\nvoid main() { vec4 c = vec4(0.0, 0.0, 0.0, 1.0); mainImage(c, gl_FragCoord.xy); illuminantColor = vec4(c.rgb, 1.0); }\n";
        }
    } else {
        // Older sites: plain GLSL with its own uniforms.
        full += "#define varying in\n#define texture2D texture\n#define gl_FragColor illuminantColor\n";
        if !source.lines().any(|l| l.trim_start().starts_with("out ") || l.trim_start().starts_with("layout")) {
            full += "out vec4 illuminantColor;\n";
        }
        full += "#line 1\n";
        full += &own;
    }
    full
}

impl Renderer {
    pub fn new() -> Result<Renderer, String> {
        let text = |e: glib::Error| e.message().to_string();
        let display = gdk::Display::default().ok_or("no display")?;
        let context = display.create_gl_context().map_err(text)?;
        context.realize().map_err(text)?;
        context.make_current();
        let (major, minor) = context.version();
        let header = if context.uses_es() {
            "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n"
        } else if (major, minor) >= (3, 3) {
            "#version 330 core\n"
        } else {
            "#version 150\n"
        };
        let (library, function) = match context.type_().name().contains("GLX") {
            true => ("libGL.so.1", &b"glXGetProcAddressARB\0"[..]),
            false => ("libEGL.so.1", &b"eglGetProcAddress\0"[..]),
        };
        type Lookup = unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;
        // SAFETY: GTK has loaded this very library, both functions have this
        // signature, and the context stays current while names are looked up.
        let gl = unsafe {
            let library = libloading::Library::new(library).map_err(|e| e.to_string())?;
            let lookup = *library.get::<Lookup>(function).map_err(|e| e.to_string())?;
            std::mem::forget(library);
            glow::Context::from_loader_function_cstr(|name| lookup(name.as_ptr()))
        };
        // SAFETY: plain OpenGL calls with our context current.
        let target = unsafe {
            gl.bind_vertex_array(Some(gl.create_vertex_array()?));
            let image = gl.create_renderbuffer()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(image));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, W as i32, H as i32);
            let target = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(image));
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("Shaders don’t work with this graphics driver".into());
            }
            noise(&gl)?;
            target
        };
        Ok(Renderer { context, gl, target, header: header.into() })
    }

    pub fn compile(&self, source: &str) -> Result<Program, String> {
        self.context.make_current();
        let gl = &self.gl;
        let vertex = format!("{}void main() {{ gl_Position = vec4(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0, 0.0, 1.0); }}\n", self.header);
        // SAFETY: plain OpenGL calls with our context current.
        unsafe {
            let program = gl.create_program()?;
            let mut problem = None;
            for (kind, text) in [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, complete(&self.header, source))] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, &text);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    problem.get_or_insert(gl.get_shader_info_log(shader));
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            if problem.is_none() {
                gl.link_program(program);
                if !gl.get_program_link_status(program) {
                    problem = Some(gl.get_program_info_log(program));
                }
            }
            if let Some(log) = problem {
                gl.delete_program(program);
                let log = log.trim_matches(['\0', '\n', ' ']).to_string();
                return Err(if log.is_empty() { "The shader doesn’t compile".into() } else { log });
            }
            Ok(Program(program))
        }
    }

    pub fn forget(&self, program: Program) {
        self.context.make_current();
        // SAFETY: the program came from this context.
        unsafe { self.gl.delete_program(program.0) }
    }

    pub fn render(&self, program: &Program, inputs: &Inputs) -> Picture {
        self.context.make_current();
        let gl = &self.gl;
        let mut pixels = vec![0u8; W * H * 4];
        let (w, h) = (W as f32, H as f32);
        // SAFETY: plain OpenGL calls with our context current; the buffer is
        // as large as the image that is read into it.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.target));
            gl.viewport(0, 0, W as i32, H as i32);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.use_program(Some(program.0));
            let at = |name: &str| gl.get_uniform_location(program.0, name);
            gl.uniform_3_f32(at("iResolution").as_ref(), w, h, 1.0);
            for name in ["iTime", "time", "u_time"] {
                gl.uniform_1_f32(at(name).as_ref(), inputs.time);
            }
            for name in ["resolution", "u_resolution"] {
                gl.uniform_2_f32(at(name).as_ref(), w, h);
            }
            for name in ["mouse", "u_mouse"] {
                gl.uniform_2_f32(at(name).as_ref(), 0.5, 0.5);
            }
            gl.uniform_1_f32(at("iTimeDelta").as_ref(), 1.0 / 60.0);
            gl.uniform_1_f32(at("iFrameRate").as_ref(), 60.0);
            gl.uniform_1_f32(at("iSampleRate").as_ref(), 44100.0);
            gl.uniform_1_i32(at("iFrame").as_ref(), inputs.frame);
            if let Ok(now) = glib::DateTime::now_local() {
                let seconds = now.hour() * 3600 + now.minute() * 60;
                let day = (now.year() as f32, now.month() as f32 - 1.0, now.day_of_month() as f32);
                gl.uniform_4_f32(at("iDate").as_ref(), day.0, day.1, day.2, seconds as f32 + now.seconds() as f32);
            }
            let colors: Vec<f32> = inputs.colors.iter().flat_map(|c| [c.0, c.1, c.2]).map(|v| v as f32 / 255.0).collect();
            gl.uniform_3_f32_slice(at("iColors").as_ref(), &colors);
            gl.uniform_3_f32_slice(at("iChannelResolution").as_ref(), &[NOISE as f32, NOISE as f32, 1.0].repeat(4));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(0, 0, W as i32, H as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
        }
        shrink(&pixels)
    }
}

/// Averages blocks of pixels and turns the picture the right way up.
fn shrink(pixels: &[u8]) -> Picture {
    let (w, h) = (W / SHRINK, H / SHRINK);
    let mut out = Picture::black(w, h);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let mut sum = 0u32;
                for sy in 0..SHRINK {
                    for sx in 0..SHRINK {
                        sum += pixels[(((h - 1 - y) * SHRINK + sy) * W + x * SHRINK + sx) * 4 + c] as u32;
                    }
                }
                out.rgb[(y * w + x) * 3 + c] = (sum / (SHRINK * SHRINK) as u32) as u8;
            }
        }
    }
    out
}

const NOISE: usize = 256;

/// Many shaders expect a noise picture, so all inputs have one. Texture
/// unit 0 is what every sampler reads unless told otherwise.
///
/// # Safety
/// Needs a current context.
unsafe fn noise(gl: &glow::Context) -> Result<(), String> {
    let mut seed = 0x2545_f491_u32;
    let data: Vec<u8> = std::iter::repeat_with(|| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 11) as u8
    })
    .take(NOISE * NOISE * 4)
    .collect();
    unsafe {
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(gl.create_texture()?));
        let (size, format) = (NOISE as i32, glow::RGBA8 as i32);
        let pixels = glow::PixelUnpackData::Slice(Some(&data));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, format, size, size, 0, glow::RGBA, glow::UNSIGNED_BYTE, pixels);
        gl.generate_mipmap(glow::TEXTURE_2D);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_keeps_line_numbers_and_drops_versions() {
        let toy = complete("H\n", "#version 300 es\nvoid mainImage(out vec4 c, in vec2 p) {}\n");
        let own = toy.split("#line 1\n").nth(1).unwrap();
        assert!(own.starts_with("\nvoid mainImage") && own.contains("void main()"));
        let old = complete("H\n", "precision mediump float;\nuniform float time;\nvoid main() { gl_FragColor = vec4(1); }");
        assert!(!old.contains("precision") && old.contains("out vec4 illuminantColor"));
        let modern = complete("H\n", "out vec4 frag;\nvoid main() { frag = vec4(1); }");
        assert!(!modern.contains("out vec4 illuminantColor"));
        assert!(uses_colors(EXAMPLE) && !uses_colors("vec3 iColorsB;"));
    }
}
