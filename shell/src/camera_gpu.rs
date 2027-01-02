//! Adreno 305B (OpenGL ES 3.0 / GBM / EGL) hardware GPU acceleration for the
//! VFE 4.0 camera stack:
//!
//! 1. **Zero-copy preview** (`GbmNv12Pool` + `PreviewGpu`):
//!    Allocates physically contiguous linear GBM BOs (`R8`, `w x (h*3/2)`) from
//!    the `msm` DRM device, passes their DMABUF fds directly to `qcom-camss`
//!    (`V4L2_MEMORY_DMABUF`) so VFE 4.0 DMA-writes NV12 straight into Adreno
//!    VRAM, then samples them zero-copy on the UI thread's EGL context via
//!    cached `EGLImage` (`DRM_FORMAT_NV12`, `GL_TEXTURE_EXTERNAL_OES`) and a
//!    1-pass rotate/mirror fragment shader into a ping-ponged `GL_TEXTURE_2D`
//!    wrapped with `slint::BorrowedOpenGLTextureBuilder`.
//!
//! 2. **5 MP GLES 3.0 computational photography** (`GpuStillProcessor`):
//!    Runs on a dedicated headless `EGL_PLATFORM_SURFACELESS_MESA` OpenGL ES 3.0
//!    worker thread (fully decoupled from the UI thread) to execute:
//!    - Bright-light single-frame edge-aware unsharp mask + BT.601 NV12->RGB
//!    - Low-light 4-frame burst temporal denoising + edge-preserving chroma NR
//!      + edge-aware sharpening (with coarse 2D motion alignment & ghost rejection)
//!    - 2-frame exposure-bracket HDR fusion (`0 EV` + `-1.5 EV`) with smooth
//!      highlight recovery & local micro-contrast
//!
//! All GBM/EGL/GLES symbols are loaded dynamically via `dlopen`/`dlsym` so
//! non-GPU devices and host tests compile and fall back cleanly to CPU.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::num::NonZeroU32;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::Instant;

// ---------------------------------------------------------------------------
// DRM / EGL / GLES constants
// ---------------------------------------------------------------------------

const DRM_FORMAT_R8: u32 = 0x2020_3852; // 'R','8',' ',' '
const DRM_FORMAT_NV12: u32 = 0x3231_564e; // 'N','V','1','2'
const GBM_BO_USE_LINEAR: u32 = 1 << 4;

const EGL_NONE: i32 = 0x3038;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_ALPHA_SIZE: i32 = 0x3021;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_ES3_BIT: i32 = 0x0040;
const EGL_OPENGL_ES_API: u32 = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: i32 = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: i32 = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: i32 = 0x3274;
const EGL_DMA_BUF_PLANE1_FD_EXT: i32 = 0x3275;
const EGL_DMA_BUF_PLANE1_OFFSET_EXT: i32 = 0x3276;
const EGL_DMA_BUF_PLANE1_PITCH_EXT: i32 = 0x3277;
const EGL_YUV_COLOR_SPACE_HINT_EXT: i32 = 0x327B;
const EGL_SAMPLE_RANGE_HINT_EXT: i32 = 0x327C;
const EGL_ITU_REC601_EXT: i32 = 0x327F;
const EGL_YUV_FULL_RANGE_EXT: i32 = 0x3282;

const GL_FALSE: u8 = 0;
const GL_TRIANGLE_STRIP: u32 = 0x0005;
const GL_BLEND: u32 = 0x0BE2;
const GL_CULL_FACE: u32 = 0x0B44;
const GL_DEPTH_TEST: u32 = 0x0B71;
const GL_SCISSOR_TEST: u32 = 0x0C11;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_EXTERNAL_OES: u32 = 0x8D65;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FLOAT: u32 = 0x1406;
const GL_RGBA: u32 = 0x1908;
const GL_RGBA8: i32 = 0x8058;
const GL_RED: u32 = 0x1903;
const GL_RG: u32 = 0x8227;
const GL_R8: i32 = 0x8229;
const GL_RG8: i32 = 0x822B;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_NEAREST: i32 = 0x2600;
const GL_LINEAR: i32 = 0x2601;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_TEXTURE0: u32 = 0x84C0;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_STATIC_DRAW: u32 = 0x88E4;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_UNPACK_ALIGNMENT: u32 = 0x0CF5;
const GL_UNPACK_ROW_LENGTH: u32 = 0x0CF2;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_CURRENT_PROGRAM: u32 = 0x8B8D;
const GL_VIEWPORT: u32 = 0x0BA2;
const GL_ACTIVE_TEXTURE: u32 = 0x84E0;
const GL_TEXTURE_BINDING_2D: u32 = 0x8069;
const GL_ARRAY_BUFFER_BINDING: u32 = 0x8894;
const GL_PIXEL_UNPACK_BUFFER: u32 = 0x88EC;

fn dl_sym(lib: &CStr, name: &CStr) -> usize {
    unsafe {
        let h = libc::dlopen(lib.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if h.is_null() {
            return 0;
        }
        libc::dlsym(h, name.as_ptr()) as usize
    }
}

// ---------------------------------------------------------------------------
// 1. Dynamic GBM loader & GbmNv12Pool (Zero-copy VFE 4.0 -> VRAM BO pool)
// ---------------------------------------------------------------------------

struct GbmFns {
    create_device: unsafe extern "C" fn(i32) -> *mut c_void,
    destroy_device: unsafe extern "C" fn(*mut c_void),
    bo_create: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void,
    bo_destroy: unsafe extern "C" fn(*mut c_void),
    bo_get_fd: unsafe extern "C" fn(*mut c_void) -> i32,
    bo_get_stride: unsafe extern "C" fn(*mut c_void) -> u32,
}

fn gbm_fns() -> Option<&'static GbmFns> {
    static F: OnceLock<Option<GbmFns>> = OnceLock::new();
    F.get_or_init(|| {
        let lib = c"libgbm.so.1";
        let syms = [
            dl_sym(lib, c"gbm_create_device"),
            dl_sym(lib, c"gbm_device_destroy"),
            dl_sym(lib, c"gbm_bo_create"),
            dl_sym(lib, c"gbm_bo_destroy"),
            dl_sym(lib, c"gbm_bo_get_fd"),
            dl_sym(lib, c"gbm_bo_get_stride"),
        ];
        if syms.iter().any(|&p| p == 0) {
            return None;
        }
        unsafe {
            Some(GbmFns {
                create_device: std::mem::transmute(syms[0]),
                destroy_device: std::mem::transmute(syms[1]),
                bo_create: std::mem::transmute(syms[2]),
                bo_destroy: std::mem::transmute(syms[3]),
                bo_get_fd: std::mem::transmute(syms[4]),
                bo_get_stride: std::mem::transmute(syms[5]),
            })
        }
    })
    .as_ref()
}

struct GbmSlot {
    bo: *mut c_void,
    fd: RawFd,
    map: *mut u8,
    len: usize,
}

/// Pool of physically contiguous linear `msm` GBM buffer objects sized for
/// NV12 (`w x (h * 3 / 2)` as `R8`). VFE 4.0 DMA-writes directly into these
/// BOs via `V4L2_MEMORY_DMABUF`, and Adreno 305B samples them zero-copy via
/// `EGLImage` (`DRM_FORMAT_NV12`).
pub struct GbmNv12Pool {
    id: u64,
    drm_fd: RawFd,
    gbm: *mut c_void,
    slots: Vec<GbmSlot>,
    pub w: u32,
    pub h: u32,
    pub stride: u32,
}

// SAFETY: `GbmNv12Pool` owns its DRM fd, `gbm_device`, BOs, DMABUF fds, and
// read-only mmaps; slot ownership during streaming is synchronized between the
// preview thread and UI thread via the V4L2/channel handoff.
unsafe impl Send for GbmNv12Pool {}
unsafe impl Sync for GbmNv12Pool {}

static NEXT_POOL_ID: AtomicU64 = AtomicU64::new(1);

impl GbmNv12Pool {
    pub fn new(w: u32, h: u32, count: usize) -> Option<Self> {
        if std::env::var("CHEIP_CAM_GPU").ok().as_deref() == Some("0") {
            return None;
        }
        let f = gbm_fns()?;
        let drm_fd = unsafe {
            let fd = libc::open(c"/dev/dri/renderD128".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
            if fd >= 0 {
                fd
            } else {
                libc::open(c"/dev/dri/card0".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC)
            }
        };
        if drm_fd < 0 {
            return None;
        }
        let gbm = unsafe { (f.create_device)(drm_fd) };
        if gbm.is_null() {
            unsafe { libc::close(drm_fd) };
            return None;
        }
        let nv12_h = h * 3 / 2;
        let mut slots = Vec::with_capacity(count);
        let mut stride = 0u32;
        for _ in 0..count {
            let bo = unsafe { (f.bo_create)(gbm, w, nv12_h, DRM_FORMAT_R8, GBM_BO_USE_LINEAR) };
            if bo.is_null() {
                drop_slots(f, &mut slots);
                unsafe {
                    (f.destroy_device)(gbm);
                    libc::close(drm_fd);
                }
                return None;
            }
            let st = unsafe { (f.bo_get_stride)(bo) };
            if stride == 0 {
                stride = st;
            }
            let fd = unsafe { (f.bo_get_fd)(bo) };
            if fd < 0 || st != stride {
                unsafe {
                    if fd >= 0 {
                        libc::close(fd);
                    }
                    (f.bo_destroy)(bo);
                }
                drop_slots(f, &mut slots);
                unsafe {
                    (f.destroy_device)(gbm);
                    libc::close(drm_fd);
                }
                return None;
            }
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            let len = (stride as usize) * (nv12_h as usize);
            let map = unsafe {
                libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0)
            };
            if map == libc::MAP_FAILED {
                unsafe {
                    libc::close(fd);
                    (f.bo_destroy)(bo);
                }
                drop_slots(f, &mut slots);
                unsafe {
                    (f.destroy_device)(gbm);
                    libc::close(drm_fd);
                }
                return None;
            }
            slots.push(GbmSlot { bo, fd, map: map as *mut u8, len });
        }
        Some(GbmNv12Pool {
            id: NEXT_POOL_ID.fetch_add(1, Ordering::Relaxed),
            drm_fd,
            gbm,
            slots,
            w,
            h,
            stride,
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn fd(&self, idx: usize) -> RawFd {
        self.slots[idx].fd
    }

    pub fn byte_len(&self, idx: usize) -> usize {
        self.slots[idx].len
    }

    pub fn data(&self, idx: usize) -> &[u8] {
        let s = &self.slots[idx];
        unsafe { std::slice::from_raw_parts(s.map, s.len) }
    }
}

fn drop_slots(f: &GbmFns, slots: &mut Vec<GbmSlot>) {
    for s in slots.drain(..) {
        unsafe {
            libc::munmap(s.map as *mut c_void, s.len);
            libc::close(s.fd);
            (f.bo_destroy)(s.bo);
        }
    }
}

impl Drop for GbmNv12Pool {
    fn drop(&mut self) {
        if let Some(f) = gbm_fns() {
            drop_slots(f, &mut self.slots);
            unsafe {
                (f.destroy_device)(self.gbm);
                libc::close(self.drm_fd);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Dynamic EGL + GLES function table
// ---------------------------------------------------------------------------

#[allow(dead_code)]
struct GlFns {
    // EGL
    egl_get_current_display: unsafe extern "C" fn() -> usize,
    egl_get_current_context: unsafe extern "C" fn() -> usize,
    egl_get_platform_display: Option<unsafe extern "C" fn(u32, *mut c_void, *const isize) -> usize>,
    egl_get_display: unsafe extern "C" fn(*mut c_void) -> usize,
    egl_initialize: unsafe extern "C" fn(usize, *mut i32, *mut i32) -> u32,
    egl_bind_api: unsafe extern "C" fn(u32) -> u32,
    egl_choose_config: unsafe extern "C" fn(usize, *const i32, *mut usize, i32, *mut i32) -> u32,
    egl_create_context: unsafe extern "C" fn(usize, usize, usize, *const i32) -> usize,
    egl_make_current: unsafe extern "C" fn(usize, usize, usize, usize) -> u32,
    egl_create_image: unsafe extern "C" fn(usize, usize, u32, usize, *const i32) -> usize,
    egl_destroy_image: unsafe extern "C" fn(usize, usize) -> u32,
    // GLES
    gl_egl_image_target_tex2d: unsafe extern "C" fn(u32, usize),
    gl_gen_textures: unsafe extern "C" fn(i32, *mut u32),
    gl_delete_textures: unsafe extern "C" fn(i32, *const u32),
    gl_bind_texture: unsafe extern "C" fn(u32, u32),
    gl_active_texture: unsafe extern "C" fn(u32),
    gl_tex_parameteri: unsafe extern "C" fn(u32, u32, i32),
    gl_tex_image_2d: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    gl_tex_sub_image_2d: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    gl_pixel_storei: unsafe extern "C" fn(u32, i32),
    gl_gen_framebuffers: unsafe extern "C" fn(i32, *mut u32),
    gl_delete_framebuffers: unsafe extern "C" fn(i32, *const u32),
    gl_bind_framebuffer: unsafe extern "C" fn(u32, u32),
    gl_framebuffer_tex2d: unsafe extern "C" fn(u32, u32, u32, u32, i32),
    gl_check_framebuffer_status: unsafe extern "C" fn(u32) -> u32,
    gl_gen_buffers: unsafe extern "C" fn(i32, *mut u32),
    gl_delete_buffers: unsafe extern "C" fn(i32, *const u32),
    gl_bind_buffer: unsafe extern "C" fn(u32, u32),
    gl_buffer_data: unsafe extern "C" fn(u32, isize, *const c_void, u32),
    gl_create_shader: unsafe extern "C" fn(u32) -> u32,
    gl_shader_source: unsafe extern "C" fn(u32, i32, *const *const c_char, *const i32),
    gl_compile_shader: unsafe extern "C" fn(u32),
    gl_get_shaderiv: unsafe extern "C" fn(u32, u32, *mut i32),
    gl_get_shader_info_log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
    gl_delete_shader: unsafe extern "C" fn(u32),
    gl_create_program: unsafe extern "C" fn() -> u32,
    gl_attach_shader: unsafe extern "C" fn(u32, u32),
    gl_bind_attrib_location: unsafe extern "C" fn(u32, u32, *const c_char),
    gl_link_program: unsafe extern "C" fn(u32),
    gl_get_programiv: unsafe extern "C" fn(u32, u32, *mut i32),
    gl_get_program_info_log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
    gl_delete_program: unsafe extern "C" fn(u32),
    gl_use_program: unsafe extern "C" fn(u32),
    gl_get_uniform_location: unsafe extern "C" fn(u32, *const c_char) -> i32,
    gl_uniform1i: unsafe extern "C" fn(i32, i32),
    gl_uniform1f: unsafe extern "C" fn(i32, f32),
    gl_uniform2f: unsafe extern "C" fn(i32, f32, f32),
    gl_enable_vertex_attrib_array: unsafe extern "C" fn(u32),
    gl_disable_vertex_attrib_array: unsafe extern "C" fn(u32),
    gl_vertex_attrib_pointer: unsafe extern "C" fn(u32, i32, u32, u8, i32, *const c_void),
    gl_viewport: unsafe extern "C" fn(i32, i32, i32, i32),
    gl_draw_arrays: unsafe extern "C" fn(u32, i32, i32),
    gl_read_pixels: unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void),
    gl_flush: unsafe extern "C" fn(),
    gl_finish: unsafe extern "C" fn(),
    gl_enable: unsafe extern "C" fn(u32),
    gl_disable: unsafe extern "C" fn(u32),
    gl_is_enabled: unsafe extern "C" fn(u32) -> u8,
    gl_get_integerv: unsafe extern "C" fn(u32, *mut i32),
    gl_get_error: unsafe extern "C" fn() -> u32,
}

fn gl_fns() -> Option<&'static GlFns> {
    static F: OnceLock<Option<GlFns>> = OnceLock::new();
    F.get_or_init(|| {
        let egl = c"libEGL.so.1";
        let gles = c"libGLESv2.so.2";
        let gpa_raw = dl_sym(egl, c"eglGetProcAddress");
        if gpa_raw == 0 {
            return None;
        }
        let gpa: unsafe extern "C" fn(*const c_char) -> usize = unsafe { std::mem::transmute(gpa_raw) };
        let ext = |n: &CStr| unsafe { gpa(n.as_ptr()) };
        let gl = |n: &CStr| {
            let p = dl_sym(gles, n);
            if p != 0 { p } else { ext(n) }
        };
        let req = [
            dl_sym(egl, c"eglGetCurrentDisplay"),          // 0
            dl_sym(egl, c"eglGetCurrentContext"),          // 1
            dl_sym(egl, c"eglGetDisplay"),                 // 2
            dl_sym(egl, c"eglInitialize"),                 // 3
            dl_sym(egl, c"eglBindAPI"),                    // 4
            dl_sym(egl, c"eglChooseConfig"),               // 5
            dl_sym(egl, c"eglCreateContext"),              // 6
            dl_sym(egl, c"eglMakeCurrent"),                // 7
            ext(c"eglCreateImageKHR"),                     // 8
            ext(c"eglDestroyImageKHR"),                    // 9
            ext(c"glEGLImageTargetTexture2DOES"),          // 10
            gl(c"glGenTextures"),                          // 11
            gl(c"glDeleteTextures"),                       // 12
            gl(c"glBindTexture"),                          // 13
            gl(c"glActiveTexture"),                        // 14
            gl(c"glTexParameteri"),                        // 15
            gl(c"glTexImage2D"),                           // 16
            gl(c"glTexSubImage2D"),                        // 17
            gl(c"glPixelStorei"),                          // 18
            gl(c"glGenFramebuffers"),                      // 19
            gl(c"glDeleteFramebuffers"),                   // 20
            gl(c"glBindFramebuffer"),                      // 21
            gl(c"glFramebufferTexture2D"),                 // 22
            gl(c"glCheckFramebufferStatus"),               // 23
            gl(c"glGenBuffers"),                           // 24
            gl(c"glDeleteBuffers"),                        // 25
            gl(c"glBindBuffer"),                           // 26
            gl(c"glBufferData"),                           // 27
            gl(c"glCreateShader"),                         // 28
            gl(c"glShaderSource"),                         // 29
            gl(c"glCompileShader"),                        // 30
            gl(c"glGetShaderiv"),                          // 31
            gl(c"glGetShaderInfoLog"),                     // 32
            gl(c"glDeleteShader"),                         // 33
            gl(c"glCreateProgram"),                        // 34
            gl(c"glAttachShader"),                         // 35
            gl(c"glBindAttribLocation"),                   // 36
            gl(c"glLinkProgram"),                          // 37
            gl(c"glGetProgramiv"),                         // 38
            gl(c"glGetProgramInfoLog"),                    // 39
            gl(c"glDeleteProgram"),                        // 40
            gl(c"glUseProgram"),                           // 41
            gl(c"glGetUniformLocation"),                   // 42
            gl(c"glUniform1i"),                            // 43
            gl(c"glUniform1f"),                            // 44
            gl(c"glUniform2f"),                            // 45
            gl(c"glEnableVertexAttribArray"),              // 46
            gl(c"glDisableVertexAttribArray"),             // 47
            gl(c"glVertexAttribPointer"),                  // 48
            gl(c"glViewport"),                             // 49
            gl(c"glDrawArrays"),                           // 50
            gl(c"glReadPixels"),                           // 51
            gl(c"glFlush"),                                // 52
            gl(c"glFinish"),                               // 53
            gl(c"glEnable"),                               // 54
            gl(c"glDisable"),                              // 55
            gl(c"glIsEnabled"),                            // 56
            gl(c"glGetIntegerv"),                          // 57
            gl(c"glGetError"),                             // 58
        ];
        if req.iter().any(|&p| p == 0) {
            return None;
        }
        let get_plat = ext(c"eglGetPlatformDisplayEXT");
        unsafe {
            Some(GlFns {
                egl_get_current_display: std::mem::transmute(req[0]),
                egl_get_current_context: std::mem::transmute(req[1]),
                egl_get_platform_display: if get_plat != 0 { Some(std::mem::transmute(get_plat)) } else { None },
                egl_get_display: std::mem::transmute(req[2]),
                egl_initialize: std::mem::transmute(req[3]),
                egl_bind_api: std::mem::transmute(req[4]),
                egl_choose_config: std::mem::transmute(req[5]),
                egl_create_context: std::mem::transmute(req[6]),
                egl_make_current: std::mem::transmute(req[7]),
                egl_create_image: std::mem::transmute(req[8]),
                egl_destroy_image: std::mem::transmute(req[9]),
                gl_egl_image_target_tex2d: std::mem::transmute(req[10]),
                gl_gen_textures: std::mem::transmute(req[11]),
                gl_delete_textures: std::mem::transmute(req[12]),
                gl_bind_texture: std::mem::transmute(req[13]),
                gl_active_texture: std::mem::transmute(req[14]),
                gl_tex_parameteri: std::mem::transmute(req[15]),
                gl_tex_image_2d: std::mem::transmute(req[16]),
                gl_tex_sub_image_2d: std::mem::transmute(req[17]),
                gl_pixel_storei: std::mem::transmute(req[18]),
                gl_gen_framebuffers: std::mem::transmute(req[19]),
                gl_delete_framebuffers: std::mem::transmute(req[20]),
                gl_bind_framebuffer: std::mem::transmute(req[21]),
                gl_framebuffer_tex2d: std::mem::transmute(req[22]),
                gl_check_framebuffer_status: std::mem::transmute(req[23]),
                gl_gen_buffers: std::mem::transmute(req[24]),
                gl_delete_buffers: std::mem::transmute(req[25]),
                gl_bind_buffer: std::mem::transmute(req[26]),
                gl_buffer_data: std::mem::transmute(req[27]),
                gl_create_shader: std::mem::transmute(req[28]),
                gl_shader_source: std::mem::transmute(req[29]),
                gl_compile_shader: std::mem::transmute(req[30]),
                gl_get_shaderiv: std::mem::transmute(req[31]),
                gl_get_shader_info_log: std::mem::transmute(req[32]),
                gl_delete_shader: std::mem::transmute(req[33]),
                gl_create_program: std::mem::transmute(req[34]),
                gl_attach_shader: std::mem::transmute(req[35]),
                gl_bind_attrib_location: std::mem::transmute(req[36]),
                gl_link_program: std::mem::transmute(req[37]),
                gl_get_programiv: std::mem::transmute(req[38]),
                gl_get_program_info_log: std::mem::transmute(req[39]),
                gl_delete_program: std::mem::transmute(req[40]),
                gl_use_program: std::mem::transmute(req[41]),
                gl_get_uniform_location: std::mem::transmute(req[42]),
                gl_uniform1i: std::mem::transmute(req[43]),
                gl_uniform1f: std::mem::transmute(req[44]),
                gl_uniform2f: std::mem::transmute(req[45]),
                gl_enable_vertex_attrib_array: std::mem::transmute(req[46]),
                gl_disable_vertex_attrib_array: std::mem::transmute(req[47]),
                gl_vertex_attrib_pointer: std::mem::transmute(req[48]),
                gl_viewport: std::mem::transmute(req[49]),
                gl_draw_arrays: std::mem::transmute(req[50]),
                gl_read_pixels: std::mem::transmute(req[51]),
                gl_flush: std::mem::transmute(req[52]),
                gl_finish: std::mem::transmute(req[53]),
                gl_enable: std::mem::transmute(req[54]),
                gl_disable: std::mem::transmute(req[55]),
                gl_is_enabled: std::mem::transmute(req[56]),
                gl_get_integerv: std::mem::transmute(req[57]),
                gl_get_error: std::mem::transmute(req[58]),
            })
        }
    })
    .as_ref()
}

/// Whether zero-copy GPU preview can run on this device/renderer
pub fn preview_gpu_available() -> bool {
    if std::env::var("CHEIP_CAM_GPU").ok().as_deref() == Some("0") {
        return false;
    }
    std::env::var("CHEIP_RENDERER").ok().as_deref() == Some("gpu")
        && gbm_fns().is_some()
        && gl_fns().is_some()
}

unsafe fn compile_shader(f: &GlFns, kind: u32, src: &str) -> Result<u32, String> {
    let sh = (f.gl_create_shader)(kind);
    let ptr = src.as_ptr() as *const c_char;
    let len = src.len() as i32;
    (f.gl_shader_source)(sh, 1, &ptr, &len);
    (f.gl_compile_shader)(sh);
    let mut ok = 0i32;
    (f.gl_get_shaderiv)(sh, GL_COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = [0u8; 512];
        let mut n = 0i32;
        (f.gl_get_shader_info_log)(sh, buf.len() as i32, &mut n, buf.as_mut_ptr() as *mut c_char);
        (f.gl_delete_shader)(sh);
        return Err(String::from_utf8_lossy(&buf[..n.max(0) as usize]).to_string());
    }
    Ok(sh)
}

unsafe fn link_program(f: &GlFns, vs_src: &str, fs_src: &str) -> Result<u32, String> {
    let vs = compile_shader(f, GL_VERTEX_SHADER, vs_src)?;
    let fs = match compile_shader(f, GL_FRAGMENT_SHADER, fs_src) {
        Ok(s) => s,
        Err(e) => {
            (f.gl_delete_shader)(vs);
            return Err(e);
        }
    };
    let prog = (f.gl_create_program)();
    (f.gl_attach_shader)(prog, vs);
    (f.gl_attach_shader)(prog, fs);
    (f.gl_bind_attrib_location)(prog, 0, c"a_pos".as_ptr());
    (f.gl_link_program)(prog);
    (f.gl_delete_shader)(vs);
    (f.gl_delete_shader)(fs);
    let mut ok = 0i32;
    (f.gl_get_programiv)(prog, GL_LINK_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = [0u8; 512];
        let mut n = 0i32;
        (f.gl_get_program_info_log)(prog, buf.len() as i32, &mut n, buf.as_mut_ptr() as *mut c_char);
        (f.gl_delete_program)(prog);
        return Err(String::from_utf8_lossy(&buf[..n.max(0) as usize]).to_string());
    }
    Ok(prog)
}

// ---------------------------------------------------------------------------
// 3. UI-thread Zero-Copy Preview Renderer (VFE GBM BO -> GLES -> Slint)
// ---------------------------------------------------------------------------

/// A live VFE NV12 frame residing inside a GBM VRAM buffer object, ready to be
/// sampled zero-copy on the UI thread's EGL context.
pub struct GpuPreviewFrame {
    pub pool: Arc<GbmNv12Pool>,
    pub buf_idx: usize,
    pub rot: u32,
    pub mirror: bool,
    pub release: Option<mpsc::Sender<usize>>,
}

impl Drop for GpuPreviewFrame {
    fn drop(&mut self) {
        if let Some(tx) = self.release.take() {
            let _ = tx.send(self.buf_idx);
        }
    }
}

struct CachedExtTex {
    image: usize,
    tex: u32,
}

struct PreviewGpuState {
    dpy: usize,
    prog: u32,
    u_tex: i32,
    u_rot: i32,
    u_mirror: i32,
    u_zoom: i32,
    vbo: u32,
    fbo: u32,
    out_tex: [u32; 2],
    out_w: u32,
    out_h: u32,
    slot: usize,
    pool_id: u64,
    ext_cache: HashMap<usize, CachedExtTex>,
    /// Keep the previous frame's pool/requeue handle alive for 1 draw cycle so
    /// the GPU finishes reading `buf_idx` before VFE can overwrite it.
    in_flight: Option<GpuPreviewFrame>,
}

const PREVIEW_VS: &str = "\
attribute vec2 a_pos;
varying vec2 v_uv;
uniform int u_rot;
uniform int u_mirror;
uniform float u_zoom;
void main() {
    // Output FBO uses TopLeft origin (y=-1 -> top row 0, y=+1 -> bottom row H-1)
    vec2 o = vec2(a_pos.x * 0.5 + 0.5, a_pos.y * 0.5 + 0.5);
    // digital zoom: only the middle of the frame, stretched over the output
    o = (o - 0.5) / u_zoom + 0.5;
    if (u_mirror != 0) { o.x = 1.0 - o.x; }
    vec2 uv;
    if (u_rot == 90) {
        uv = vec2(o.y, 1.0 - o.x);
    } else if (u_rot == 180) {
        uv = vec2(1.0 - o.x, 1.0 - o.y);
    } else if (u_rot == 270) {
        uv = vec2(1.0 - o.y, o.x);
    } else {
        uv = o;
    }
    v_uv = uv;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}";

const PREVIEW_FS: &str = "\
#extension GL_OES_EGL_image_external : require
precision mediump float;
varying vec2 v_uv;
uniform samplerExternalOES u_tex;
void main() {
    gl_FragColor = vec4(texture2D(u_tex, v_uv).rgb, 1.0);
}";

impl PreviewGpuState {
    unsafe fn clear_ext_cache(&mut self, f: &GlFns) {
        for (_, c) in self.ext_cache.drain() {
            (f.gl_delete_textures)(1, &c.tex);
            (f.egl_destroy_image)(self.dpy, c.image);
        }
    }

    unsafe fn ensure_output(&mut self, f: &GlFns, ow: u32, oh: u32) {
        if self.out_w == ow && self.out_h == oh && self.out_tex[0] != 0 {
            return;
        }
        if self.out_tex[0] == 0 {
            (f.gl_gen_textures)(2, self.out_tex.as_mut_ptr());
        }
        for &tex in &self.out_tex {
            (f.gl_bind_texture)(GL_TEXTURE_2D, tex);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            (f.gl_tex_image_2d)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as i32,
                ow as i32,
                oh as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
        }
        self.out_w = ow;
        self.out_h = oh;
    }
}

thread_local! {
    static PREVIEW_GPU: RefCell<Option<PreviewGpuState>> = const { RefCell::new(None) };
}

/// Render a zero-copy VFE NV12 GBM frame on the UI thread's live EGL context
/// into a VRAM RGBA8 `GL_TEXTURE_2D` and return `(tex_id, out_w, out_h)` ready
/// for `slint::BorrowedOpenGLTextureBuilder`.
pub fn render_preview_frame(frame: GpuPreviewFrame) -> Option<(NonZeroU32, u32, u32)> {
    let f = gl_fns()?;
    unsafe {
        let dpy = (f.egl_get_current_display)();
        let ctx = (f.egl_get_current_context)();
        if dpy == 0 || ctx == 0 {
            return None;
        }
        // Save FemtoVG GL state completely so we leave zero side effects
        let mut prev_fbo = 0i32;
        let mut prev_prog = 0i32;
        let mut prev_vp = [0i32; 4];
        let mut prev_active = 0i32;
        let mut prev_tex2d = 0i32;
        let mut prev_vbo = 0i32;
        (f.gl_get_integerv)(GL_FRAMEBUFFER_BINDING, &mut prev_fbo);
        (f.gl_get_integerv)(GL_CURRENT_PROGRAM, &mut prev_prog);
        (f.gl_get_integerv)(GL_VIEWPORT, prev_vp.as_mut_ptr());
        (f.gl_get_integerv)(GL_ACTIVE_TEXTURE, &mut prev_active);
        (f.gl_get_integerv)(GL_TEXTURE_BINDING_2D, &mut prev_tex2d);
        (f.gl_get_integerv)(GL_ARRAY_BUFFER_BINDING, &mut prev_vbo);
        let prev_scissor = (f.gl_is_enabled)(GL_SCISSOR_TEST) != 0;
        let prev_blend = (f.gl_is_enabled)(GL_BLEND) != 0;
        let prev_cull = (f.gl_is_enabled)(GL_CULL_FACE) != 0;
        let prev_depth = (f.gl_is_enabled)(GL_DEPTH_TEST) != 0;

        let res = PREVIEW_GPU.with(|cell| -> Option<(NonZeroU32, u32, u32)> {
            let mut opt = cell.borrow_mut();
            if opt.is_none() {
                let prog = match link_program(f, PREVIEW_VS, PREVIEW_FS) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("camera_gpu: preview shader failed: {e}");
                        return None;
                    }
                };
                let mut vbo = 0u32;
                (f.gl_gen_buffers)(1, &mut vbo);
                (f.gl_bind_buffer)(GL_ARRAY_BUFFER, vbo);
                let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
                (f.gl_buffer_data)(
                    GL_ARRAY_BUFFER,
                    std::mem::size_of_val(&verts) as isize,
                    verts.as_ptr() as *const c_void,
                    GL_STATIC_DRAW,
                );
                let mut fbo = 0u32;
                (f.gl_gen_framebuffers)(1, &mut fbo);
                let u_tex = (f.gl_get_uniform_location)(prog, c"u_tex".as_ptr());
                let u_rot = (f.gl_get_uniform_location)(prog, c"u_rot".as_ptr());
                let u_mirror = (f.gl_get_uniform_location)(prog, c"u_mirror".as_ptr());
                let u_zoom = (f.gl_get_uniform_location)(prog, c"u_zoom".as_ptr());
                *opt = Some(PreviewGpuState {
                    dpy,
                    prog,
                    u_tex,
                    u_rot,
                    u_mirror,
                    u_zoom,
                    vbo,
                    fbo,
                    out_tex: [0, 0],
                    out_w: 0,
                    out_h: 0,
                    slot: 0,
                    pool_id: 0,
                    ext_cache: HashMap::new(),
                    in_flight: None,
                });
                eprintln!("camera_gpu: zero-copy VFE->Adreno preview shader ready");
            }
            let st = opt.as_mut()?;
            let pid = frame.pool.id();
            if st.pool_id != pid {
                st.in_flight = None;
                st.clear_ext_cache(f);
                st.pool_id = pid;
            }

            let w = frame.pool.w;
            let h = frame.pool.h;
            let stride = frame.pool.stride;
            let bidx = frame.buf_idx;
            let ext_tex = if let Some(c) = st.ext_cache.get(&bidx) {
                c.tex
            } else {
                let fd = frame.pool.fd(bidx);
                let attrs: [i32; 27] = [
                    EGL_WIDTH, w as i32,
                    EGL_HEIGHT, h as i32,
                    EGL_LINUX_DRM_FOURCC_EXT, DRM_FORMAT_NV12 as i32,
                    EGL_DMA_BUF_PLANE0_FD_EXT, fd,
                    EGL_DMA_BUF_PLANE0_OFFSET_EXT, 0,
                    EGL_DMA_BUF_PLANE0_PITCH_EXT, stride as i32,
                    EGL_DMA_BUF_PLANE1_FD_EXT, fd,
                    EGL_DMA_BUF_PLANE1_OFFSET_EXT, (stride * h) as i32,
                    EGL_DMA_BUF_PLANE1_PITCH_EXT, stride as i32,
                    EGL_YUV_COLOR_SPACE_HINT_EXT, EGL_ITU_REC601_EXT,
                    EGL_SAMPLE_RANGE_HINT_EXT, EGL_YUV_FULL_RANGE_EXT,
                    EGL_NONE, 0, 0, 0, 0,
                ];
                let img = (f.egl_create_image)(dpy, 0, EGL_LINUX_DMA_BUF_EXT, 0, attrs.as_ptr());
                if img == 0 {
                    eprintln!("camera_gpu: eglCreateImageKHR(NV12) failed for slot {bidx}");
                    return None;
                }
                let mut tex = 0u32;
                (f.gl_gen_textures)(1, &mut tex);
                (f.gl_active_texture)(GL_TEXTURE0);
                (f.gl_bind_texture)(GL_TEXTURE_EXTERNAL_OES, tex);
                (f.gl_tex_parameteri)(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                (f.gl_tex_parameteri)(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                (f.gl_tex_parameteri)(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                (f.gl_tex_parameteri)(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                (f.gl_egl_image_target_tex2d)(GL_TEXTURE_EXTERNAL_OES, img);
                st.ext_cache.insert(bidx, CachedExtTex { image: img, tex });
                tex
            };

            let rot_m = frame.rot % 360;
            let (ow, oh) = if rot_m == 90 || rot_m == 270 { (h, w) } else { (w, h) };
            st.ensure_output(f, ow, oh);
            st.slot ^= 1;
            let target_tex = st.out_tex[st.slot];

            (f.gl_disable)(GL_SCISSOR_TEST);
            (f.gl_disable)(GL_BLEND);
            (f.gl_disable)(GL_CULL_FACE);
            (f.gl_disable)(GL_DEPTH_TEST);
            (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, st.fbo);
            (f.gl_framebuffer_tex2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target_tex, 0);
            (f.gl_viewport)(0, 0, ow as i32, oh as i32);
            (f.gl_use_program)(st.prog);
            (f.gl_active_texture)(GL_TEXTURE0);
            (f.gl_bind_texture)(GL_TEXTURE_EXTERNAL_OES, ext_tex);
            (f.gl_uniform1i)(st.u_tex, 0);
            (f.gl_uniform1i)(st.u_rot, rot_m as i32);
            (f.gl_uniform1i)(st.u_mirror, i32::from(frame.mirror));
            (f.gl_uniform1f)(st.u_zoom, crate::camera::zoom() as f32 / 100.0);
            (f.gl_bind_buffer)(GL_ARRAY_BUFFER, st.vbo);
            (f.gl_enable_vertex_attrib_array)(0);
            (f.gl_vertex_attrib_pointer)(0, 2, GL_FLOAT, GL_FALSE, 0, std::ptr::null());
            (f.gl_draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
            (f.gl_disable_vertex_attrib_array)(0);
            (f.gl_bind_texture)(GL_TEXTURE_EXTERNAL_OES, 0);
            // Flush this tiny 640x480 draw into Adreno command stream; hold
            // `frame` in `st.in_flight` until the NEXT preview frame arrives
            // (dropping the previous `in_flight` requeues its V4L2 slot safely).
            (f.gl_flush)();
            st.in_flight = Some(frame);

            NonZeroU32::new(target_tex).map(|id| (id, ow, oh))
        });

        // Restore FemtoVG GL state
        (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, prev_fbo as u32);
        (f.gl_viewport)(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
        (f.gl_use_program)(prev_prog as u32);
        (f.gl_active_texture)(prev_active as u32);
        (f.gl_bind_texture)(GL_TEXTURE_2D, prev_tex2d as u32);
        (f.gl_bind_buffer)(GL_ARRAY_BUFFER, prev_vbo as u32);
        if prev_scissor { (f.gl_enable)(GL_SCISSOR_TEST); } else { (f.gl_disable)(GL_SCISSOR_TEST); }
        if prev_blend { (f.gl_enable)(GL_BLEND); } else { (f.gl_disable)(GL_BLEND); }
        if prev_cull { (f.gl_enable)(GL_CULL_FACE); } else { (f.gl_disable)(GL_CULL_FACE); }
        if prev_depth { (f.gl_enable)(GL_DEPTH_TEST); } else { (f.gl_disable)(GL_DEPTH_TEST); }

        res
    }
}

/// Release cached `EGLImage`s and any held V4L2 preview buffer on the UI thread
/// when camera preview stops.
pub fn release_preview_gpu() {
    let Some(f) = gl_fns() else { return };
    PREVIEW_GPU.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.in_flight = None;
            unsafe {
                if (f.egl_get_current_context)() != 0 {
                    st.clear_ext_cache(f);
                }
            }
            st.pool_id = 0;
        }
    });
}

// ---------------------------------------------------------------------------
// 4. 5 MP Headless Surfaceless GLES 3.0 Computational Photography Pipeline
// ---------------------------------------------------------------------------

/// Processing mode for `process_still_gpu`
#[derive(Clone, Debug)]
pub enum StillGpuJob {
    /// Bright-light single-frame edge-aware unsharp mask + BT.601 NV12->RGB/RGBA
    SingleSharpen {
        nv12: Vec<u8>,
        w: u32,
        h: u32,
        bpl: usize,
        bpp: usize,
        sharp_amount: f32,
    },
    /// Low-light multi-frame burst temporal NR + chroma NR + edge-aware sharpen
    BurstNr {
        frames: Vec<Vec<u8>>,
        w: u32,
        h: u32,
        bpl: usize,
        bpp: usize,
        sigma_t: f32,
        sharp_amount: f32,
        post_gain: f32,
    },
    /// 2-frame HDR exposure fusion (`normal` 0 EV + `under` -1.5 EV)
    HdrFusion {
        normal: Vec<u8>,
        under: Vec<u8>,
        ev_ratio: f32,
        w: u32,
        h: u32,
        bpl: usize,
        bpp: usize,
        sharp_amount: f32,
    },
}

const STILL_VS: &str = "#version 300 es
layout(location = 0) in vec2 a_pos;
out vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}";

/// Single-frame hot-pixel despike, dark-shadow chroma cleanup, 2-scale
/// edge-aware unsharp mask (1 px fine + 2 px micro-contrast with halo clamp),
/// and BT.601 full-range NV12 -> RGBA8.
const STILL_SHARPEN_FS: &str = "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 fragColor;
uniform sampler2D u_y;
uniform sampler2D u_uv;
uniform vec2 u_px;
uniform float u_amount;

vec3 yuv_to_rgb(float y, float u, float v) {
    float cb = u - 0.5;
    float cr = v - 0.5;
    float r = y + 1.402 * cr;
    float g = y - 0.344136 * cb - 0.714136 * cr;
    float b = y + 1.772 * cb;
    return clamp(vec3(r, g, b), 0.0, 1.0);
}

void main() {
    float y0 = texture(u_y, v_uv).r;
    float yL = texture(u_y, v_uv - vec2(u_px.x, 0.0)).r;
    float yR = texture(u_y, v_uv + vec2(u_px.x, 0.0)).r;
    float yU = texture(u_y, v_uv - vec2(0.0, u_px.y)).r;
    float yD = texture(u_y, v_uv + vec2(0.0, u_px.y)).r;
    float y_nb_max = max(max(yL, yR), max(yU, yD));
    float y_nb_min = min(min(yL, yR), min(yU, yD));
    // Suppress isolated single-pixel hot spikes without touching real edges
    // (tighter threshold in deep shadows where 1-px dark-current spikes stand out)
    float spike_thr = mix(0.035, 0.09, smoothstep(0.04, 0.24, y_nb_max));
    if (y0 > y_nb_max + spike_thr) {
        y0 = y_nb_max;
    }

    // 2-scale unsharp mask: 1-px cross for crisp edges + 2-px diagonals for lens MTF
    vec2 d2 = u_px * 2.0;
    vec2 d3 = u_px * 3.0;
    vec2 d4 = u_px * 4.0;
    // Outer 3-px ring check: suppress 3x3 demosaiced hot-pixel blobs in dark areas
    // (especially helpful on long night-mode exposures).
    float yL3 = texture(u_y, v_uv - vec2(d3.x, 0.0)).r;
    float yR3 = texture(u_y, v_uv + vec2(d3.x, 0.0)).r;
    float yU3 = texture(u_y, v_uv - vec2(0.0, d3.y)).r;
    float yD3 = texture(u_y, v_uv + vec2(0.0, d3.y)).r;
    float ring3_max = max(max(yL3, yR3), max(yU3, yD3));
    float ring3_avg = 0.25 * (yL3 + yR3 + yU3 + yD3);
    float dark_ring = 1.0 - smoothstep(0.08, 0.16, ring3_max);
    if (dark_ring > 0.001 && y0 > ring3_max + 0.028) {
        float blob_w = dark_ring * smoothstep(0.028, 0.065, y0 - ring3_max);
        y0 = mix(y0, ring3_avg, blob_w);
    }

    float yUL = texture(u_y, v_uv + vec2(-d2.x, -d2.y)).r;
    float yUR = texture(u_y, v_uv + vec2( d2.x, -d2.y)).r;
    float yDL = texture(u_y, v_uv + vec2(-d2.x,  d2.y)).r;
    float yDR = texture(u_y, v_uv + vec2( d2.x,  d2.y)).r;

    float blur_f = 0.25 * (yL + yR + yU + yD);
    float blur_m = 0.125 * (yL + yR + yU + yD + yUL + yUR + yDL + yDR);
    float hp_f = y0 - blur_f;
    float hp_m = y0 - blur_m;

    float core_f = smoothstep(0.008, 0.022, abs(hp_f));
    float core_m = smoothstep(0.012, 0.032, abs(hp_m));
    float tone_w = smoothstep(0.05, 0.16, y0) * smoothstep(0.99, 0.88, y0) * (1.0 - 0.85 * dark_ring);
    float delta = clamp((hp_f * 0.72 * core_f + hp_m * 0.56 * core_m) * u_amount * tone_w, -0.11, 0.11);
    float ys = clamp(y0 + delta, max(0.0, y_nb_min - 0.055), min(1.0, y_nb_max + 0.055));

    // UV hot-pixel clamp + outer 4-px ring blob clamp & dark-shadow chroma cleanup
    vec2 uv_c = texture(u_uv, v_uv).rg;
    vec2 cL = texture(u_uv, v_uv - vec2(d2.x, 0.0)).rg;
    vec2 cR = texture(u_uv, v_uv + vec2(d2.x, 0.0)).rg;
    vec2 cU = texture(u_uv, v_uv - vec2(0.0, d2.y)).rg;
    vec2 cD = texture(u_uv, v_uv + vec2(0.0, d2.y)).rg;
    vec2 c_min = min(min(cL, cR), min(cU, cD));
    vec2 c_max = max(max(cL, cR), max(cU, cD));
    vec2 uv_out = clamp(uv_c, c_min - vec2(0.014), c_max + vec2(0.014));
    if (dark_ring > 0.001) {
        vec2 cL4 = texture(u_uv, v_uv - vec2(d4.x, 0.0)).rg;
        vec2 cR4 = texture(u_uv, v_uv + vec2(d4.x, 0.0)).rg;
        vec2 cU4 = texture(u_uv, v_uv - vec2(0.0, d4.y)).rg;
        vec2 cD4 = texture(u_uv, v_uv + vec2(0.0, d4.y)).rg;
        vec2 c4_min = min(min(cL4, cR4), min(cU4, cD4));
        vec2 c4_max = max(max(cL4, cR4), max(cU4, cD4));
        vec2 c4_avg = 0.25 * (cL4 + cR4 + cU4 + cD4);
        vec2 uv_clamped = clamp(uv_out, c4_min - vec2(0.008), c4_max + vec2(0.008));
        uv_out = mix(uv_out, mix(uv_clamped, c4_avg, 0.55), dark_ring);
    }
    float dark_w = 1.0 - smoothstep(0.04, 0.18, ys);
    vec2 uv_avg = 0.2 * (uv_out + cL + cR + cU + cD);
    uv_out = mix(uv_out, uv_avg, dark_w * 0.72);
    float black_sat = smoothstep(0.018, 0.085, ys);
    uv_out = mix(vec2(0.5), uv_out, mix(0.12, 1.0, black_sat));

    fragColor = vec4(yuv_to_rgb(ys, uv_out.x, uv_out.y), 1.0);
}";

/// Pass 1 of Burst NR: 4-frame motion-adaptive robust temporal merge +
/// luma-guided 5-tap chroma denoise -> RGBA8 (R=Y, G=U, B=V)
const STILL_BURST_NR_FS: &str = "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 fragColor;
uniform sampler2D u_y0;
uniform sampler2D u_y1;
uniform sampler2D u_y2;
uniform sampler2D u_y3;
uniform sampler2D u_uv0;
uniform sampler2D u_uv1;
uniform sampler2D u_uv2;
uniform sampler2D u_uv3;
uniform vec2 u_px;
uniform vec2 u_sh1;
uniform vec2 u_sh2;
uniform vec2 u_sh3;
uniform float u_inv_2sig2;
uniform int u_count;

float local_mean(sampler2D s, vec2 uv) {
    return 0.25 * (
        texture(s, uv + vec2(u_px.x, 0.0)).r +
        texture(s, uv - vec2(u_px.x, 0.0)).r +
        texture(s, uv + vec2(0.0, u_px.y)).r +
        texture(s, uv - vec2(0.0, u_px.y)).r
    );
}

void main() {
    float y0 = texture(u_y0, v_uv).r;
    float m0 = local_mean(u_y0, v_uv);
    vec2 c0 = texture(u_uv0, v_uv).rg;

    float y_acc = y0;
    vec2 c_acc = c0;
    float w_acc = 1.0;

    if (u_count >= 2) {
        vec2 p1 = clamp(v_uv + u_sh1, vec2(0.0), vec2(1.0));
        float y1 = texture(u_y1, p1).r;
        float m1 = local_mean(u_y1, p1);
        float d1 = abs(y1 - y0) * 0.65 + abs(m1 - m0) * 0.75;
        float w1 = exp(-d1 * d1 * u_inv_2sig2);
        y_acc += w1 * y1;
        c_acc += w1 * texture(u_uv1, p1).rg;
        w_acc += w1;
    }
    if (u_count >= 3) {
        vec2 p2 = clamp(v_uv + u_sh2, vec2(0.0), vec2(1.0));
        float y2 = texture(u_y2, p2).r;
        float m2 = local_mean(u_y2, p2);
        float d2 = abs(y2 - y0) * 0.65 + abs(m2 - m0) * 0.75;
        float w2 = exp(-d2 * d2 * u_inv_2sig2);
        y_acc += w2 * y2;
        c_acc += w2 * texture(u_uv2, p2).rg;
        w_acc += w2;
    }
    if (u_count >= 4) {
        vec2 p3 = clamp(v_uv + u_sh3, vec2(0.0), vec2(1.0));
        float y3 = texture(u_y3, p3).r;
        float m3 = local_mean(u_y3, p3);
        float d3 = abs(y3 - y0) * 0.65 + abs(m3 - m0) * 0.75;
        float w3 = exp(-d3 * d3 * u_inv_2sig2);
        y_acc += w3 * y3;
        c_acc += w3 * texture(u_uv3, p3).rg;
        w_acc += w3;
    }

    float ym = y_acc / w_acc;
    vec2 cm = c_acc / w_acc;

    // Gentle luma-guided 5-tap chroma smoothing (suppresses dim color blotches
    // without bleeding across sharp object boundaries)
    vec2 c_sum = cm * 2.0;
    float cw = 2.0;
    vec2 step2 = u_px * 2.0;
    vec2 offs[4] = vec2[4](
        vec2(step2.x, 0.0), vec2(-step2.x, 0.0),
        vec2(0.0, step2.y), vec2(0.0, -step2.y)
    );
    for (int i = 0; i < 4; i++) {
        vec2 q = clamp(v_uv + offs[i], vec2(0.0), vec2(1.0));
        float yn = texture(u_y0, q).r;
        float dy = yn - y0;
        float wn = exp(-dy * dy * 280.0);
        c_sum += wn * texture(u_uv0, q).rg;
        cw += wn;
    }
    vec2 c_clean = mix(cm, c_sum / cw, 0.55);
    fragColor = vec4(ym, c_clean.x, c_clean.y, 1.0);
}";

/// Pass 2 of Burst NR: 2-scale edge-aware unsharp mask (1 px + 2 px micro-contrast
/// with halo clamp) + hot-pixel despike + optional post-burst residual linear gain
/// with soft highlight roll-off + dark-shadow chroma cleanup + BT.601 YUV -> RGBA8
const STILL_YUV_FINISH_FS: &str = "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 fragColor;
uniform sampler2D u_yuv;
uniform vec2 u_px;
uniform float u_amount;
uniform float u_gain;

vec3 yuv_to_rgb(float y, float u, float v) {
    float cb = u - 0.5;
    float cr = v - 0.5;
    float r = y + 1.402 * cr;
    float g = y - 0.344136 * cb - 0.714136 * cr;
    float b = y + 1.772 * cb;
    return clamp(vec3(r, g, b), 0.0, 1.0);
}

void main() {
    vec3 c0 = texture(u_yuv, v_uv).rgb;
    float y0 = c0.r;
    float yL = texture(u_yuv, v_uv - vec2(u_px.x, 0.0)).r;
    float yR = texture(u_yuv, v_uv + vec2(u_px.x, 0.0)).r;
    float yU = texture(u_yuv, v_uv - vec2(0.0, u_px.y)).r;
    float yD = texture(u_yuv, v_uv + vec2(0.0, u_px.y)).r;
    float y_nb_max = max(max(yL, yR), max(yU, yD));
    float y_nb_min = min(min(yL, yR), min(yU, yD));
    // Adaptive single-pixel hot-spike suppression (tighter in deep shadows)
    float spike_thr = mix(0.032, 0.09, smoothstep(0.04, 0.24, y_nb_max));
    if (y0 > y_nb_max + spike_thr) {
        y0 = y_nb_max;
    }

    vec2 d2 = u_px * 2.0;
    vec2 d3 = u_px * 3.0;
    vec2 d4 = u_px * 4.0;
    // Outer 3-px ring check: a single Bayer hot pixel becomes a 3x3 demosaiced
    // blob after VFE 4.0 demosaic, so +/-1 px sees its own skirt; if the entire
    // +/-3 px ring is dark (<0.14) while the center pops up, suppress the blob
    // cleanly without touching real edges (which extend across the ring).
    float yL3 = texture(u_yuv, v_uv - vec2(d3.x, 0.0)).r;
    float yR3 = texture(u_yuv, v_uv + vec2(d3.x, 0.0)).r;
    float yU3 = texture(u_yuv, v_uv - vec2(0.0, d3.y)).r;
    float yD3 = texture(u_yuv, v_uv + vec2(0.0, d3.y)).r;
    float ring3_max = max(max(yL3, yR3), max(yU3, yD3));
    float ring3_avg = 0.25 * (yL3 + yR3 + yU3 + yD3);
    float dark_ring = 1.0 - smoothstep(0.08, 0.16, ring3_max);
    if (dark_ring > 0.001 && y0 > ring3_max + 0.028) {
        float blob_w = dark_ring * smoothstep(0.028, 0.065, y0 - ring3_max);
        y0 = mix(y0, ring3_avg, blob_w);
    }

    float yUL = texture(u_yuv, v_uv + vec2(-d2.x, -d2.y)).r;
    float yUR = texture(u_yuv, v_uv + vec2( d2.x, -d2.y)).r;
    float yDL = texture(u_yuv, v_uv + vec2(-d2.x,  d2.y)).r;
    float yDR = texture(u_yuv, v_uv + vec2( d2.x,  d2.y)).r;

    float blur_f = 0.25 * (yL + yR + yU + yD);
    float blur_m = 0.125 * (yL + yR + yU + yD + yUL + yUR + yDL + yDR);
    float hp_f = y0 - blur_f;
    float hp_m = y0 - blur_m;

    // 4-frame merged luma is clean, so tighter coring recovers fine texture
    float core_f = smoothstep(0.006, 0.018, abs(hp_f));
    float core_m = smoothstep(0.010, 0.028, abs(hp_m));
    float tone_w = smoothstep(0.05, 0.18, y0) * smoothstep(0.99, 0.88, y0) * (1.0 - 0.85 * dark_ring);
    float delta = clamp((hp_f * 0.72 * core_f + hp_m * 0.56 * core_m) * u_amount * tone_w, -0.11, 0.11);
    float ys = clamp(y0 + delta, max(0.0, y_nb_min - 0.055), min(1.0, y_nb_max + 0.055));

    // UV 4-neighbor hot-pixel clamp + outer 4-px ring blob clamp in deep shadows
    // (removes 3x3 demosaiced red/blue sensor hot-pixel dots in dark shadows)
    vec2 uv_c = c0.gb;
    vec2 cL = texture(u_yuv, v_uv - vec2(d2.x, 0.0)).gb;
    vec2 cR = texture(u_yuv, v_uv + vec2(d2.x, 0.0)).gb;
    vec2 cU = texture(u_yuv, v_uv - vec2(0.0, d2.y)).gb;
    vec2 cD = texture(u_yuv, v_uv + vec2(0.0, d2.y)).gb;
    vec2 c_min = min(min(cL, cR), min(cU, cD));
    vec2 c_max = max(max(cL, cR), max(cU, cD));
    vec2 uv_out = clamp(uv_c, c_min - vec2(0.014), c_max + vec2(0.014));
    if (dark_ring > 0.001) {
        vec2 cL4 = texture(u_yuv, v_uv - vec2(d4.x, 0.0)).gb;
        vec2 cR4 = texture(u_yuv, v_uv + vec2(d4.x, 0.0)).gb;
        vec2 cU4 = texture(u_yuv, v_uv - vec2(0.0, d4.y)).gb;
        vec2 cD4 = texture(u_yuv, v_uv + vec2(0.0, d4.y)).gb;
        vec2 c4_min = min(min(cL4, cR4), min(cU4, cD4));
        vec2 c4_max = max(max(cL4, cR4), max(cU4, cD4));
        vec2 c4_avg = 0.25 * (cL4 + cR4 + cU4 + cD4);
        vec2 uv_clamped = clamp(uv_out, c4_min - vec2(0.008), c4_max + vec2(0.008));
        uv_out = mix(uv_out, mix(uv_clamped, c4_avg, 0.55), dark_ring);
    }
    float dark_w = 1.0 - smoothstep(0.04, 0.18, ys);
    if (dark_w > 0.001) {
        vec2 uv_avg = 0.2 * (uv_out + cL + cR + cU + cD);
        uv_out = mix(uv_out, uv_avg, dark_w * 0.72);
    }
    float black_sat = smoothstep(0.018, 0.085, ys);
    uv_out = mix(vec2(0.5), uv_out, mix(0.12, 1.0, black_sat));

    // Residual linear-space gain beyond hardware sensor+VFE ceiling (smooth knee)
    if (u_gain > 1.001) {
        float y_lin = pow(max(ys, 0.0), 2.2) * u_gain;
        const float KNEE = 0.72;
        if (y_lin > KNEE) {
            float t = (y_lin - KNEE) / (1.0 - KNEE);
            y_lin = KNEE + (1.0 - KNEE) * (t / (1.0 + t));
        }
        float y_new = pow(clamp(y_lin, 0.0, 1.0), 1.0 / 2.2);
        float c_scale = clamp(y_new / max(ys, 0.05), 1.0, min(sqrt(u_gain), 1.35));
        uv_out = vec2(0.5) + (uv_out - vec2(0.5)) * c_scale;
        ys = y_new;
    }
    fragColor = vec4(yuv_to_rgb(ys, uv_out.x, uv_out.y), 1.0);
}";

/// 2-Frame HDR Exposure Fusion (`0 EV` normal + `-1.5 EV` underexposed):
/// Monotonic linear highlight shoulder recovery (eliminates grey-core highlight
/// inversion on bright LEDs/specularity and dark ghosting under hand motion),
/// hot-pixel despike, dark-shadow chroma cleanup, and 2-scale sharpening.
const STILL_HDR_FS: &str = "#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 fragColor;
uniform sampler2D u_y0;
uniform sampler2D u_uv0;
uniform sampler2D u_y1;
uniform sampler2D u_uv1;
uniform vec2 u_px;
uniform vec2 u_sh1;
uniform float u_ev_ratio;
uniform float u_amount;

vec3 yuv_to_rgb(float y, float u, float v) {
    float cb = u - 0.5;
    float cr = v - 0.5;
    float r = y + 1.402 * cr;
    float g = y - 0.344136 * cb - 0.714136 * cr;
    float b = y + 1.772 * cb;
    return clamp(vec3(r, g, b), 0.0, 1.0);
}

void main() {
    float y0 = texture(u_y0, v_uv).r;
    float y0L = texture(u_y0, v_uv - vec2(u_px.x, 0.0)).r;
    float y0R = texture(u_y0, v_uv + vec2(u_px.x, 0.0)).r;
    float y0U = texture(u_y0, v_uv - vec2(0.0, u_px.y)).r;
    float y0D = texture(u_y0, v_uv + vec2(0.0, u_px.y)).r;
    float y0_nb_max = max(max(y0L, y0R), max(y0U, y0D));
    float y0_nb_min = min(min(y0L, y0R), min(y0U, y0D));
    if (y0 > y0_nb_max + 0.09) {
        y0 = y0_nb_max;
    }

    vec2 p1 = clamp(v_uv + u_sh1, vec2(0.0), vec2(1.0));
    float y1 = texture(u_y1, p1).r;

    // Monotonic linear-space highlight recovery:
    // Keep normal frame untouched in shadows/midtones, extend clipped highlights
    // strictly upward from underexposed frame, then apply one shared monotonic
    // shoulder roll-off above KNEE so bright centers never invert darker than rims.
    float y0_lin = pow(max(y0, 0.0), 2.2);
    float y1_lin = pow(max(y1, 0.0), 2.2) * u_ev_ratio;
    float w_hi = smoothstep(0.70, 0.92, y0);
    float y_rec = max(y0_lin, y1_lin);
    float y_lin = mix(y0_lin, y_rec, w_hi);

    const float KNEE = 0.55;
    float y_tm_lin = y_lin;
    if (y_lin > KNEE) {
        float t = (y_lin - KNEE) / (1.0 - KNEE);
        y_tm_lin = KNEE + (1.0 - KNEE) * (t / (1.0 + t));
    }
    // Preserve clean specular white on point light sources saturated in both frames
    float w_peak = smoothstep(0.88, 0.98, y0) * smoothstep(0.82, 0.96, y1);
    float y_hi = mix(pow(clamp(y_tm_lin, 0.0, 1.0), 1.0 / 2.2), 1.0, w_peak);

    // UV hot-pixel clamp + dark chroma cleanup on normal frame, then blend
    // highlight chroma only where underexposed frame agrees (no motion ghost tint)
    vec2 d2 = u_px * 2.0;
    vec2 c0 = texture(u_uv0, v_uv).rg;
    vec2 cL = texture(u_uv0, v_uv - vec2(d2.x, 0.0)).rg;
    vec2 cR = texture(u_uv0, v_uv + vec2(d2.x, 0.0)).rg;
    vec2 cU = texture(u_uv0, v_uv - vec2(0.0, d2.y)).rg;
    vec2 cD = texture(u_uv0, v_uv + vec2(0.0, d2.y)).rg;
    vec2 c_min = min(min(cL, cR), min(cU, cD));
    vec2 c_max = max(max(cL, cR), max(cU, cD));
    vec2 c0_clean = clamp(c0, c_min - vec2(0.02), c_max + vec2(0.02));
    float dark_w = 1.0 - smoothstep(0.04, 0.16, y0);
    c0_clean = mix(c0_clean, 0.2 * (c0_clean + cL + cR + cU + cD), dark_w * 0.65);

    vec2 c1 = texture(u_uv1, p1).rg;
    float agree = smoothstep(0.75, 1.0, y1_lin / max(y0_lin, 0.05));
    vec2 c_fused = mix(c0_clean, c1, w_hi * agree * 0.80);

    // 2-scale sharpening (1 px fine + 2 px micro-contrast), borrowing fine detail
    // from underexposed frame in recovered highlight regions
    float y0UL = texture(u_y0, v_uv + vec2(-d2.x, -d2.y)).r;
    float y0UR = texture(u_y0, v_uv + vec2( d2.x, -d2.y)).r;
    float y0DL = texture(u_y0, v_uv + vec2(-d2.x,  d2.y)).r;
    float y0DR = texture(u_y0, v_uv + vec2( d2.x,  d2.y)).r;
    float hp0_f = y0 - 0.25 * (y0L + y0R + y0U + y0D);
    float hp0_m = y0 - 0.125 * (y0L + y0R + y0U + y0D + y0UL + y0UR + y0DL + y0DR);

    float y1L = texture(u_y1, clamp(p1 - vec2(u_px.x, 0.0), vec2(0.0), vec2(1.0))).r;
    float y1R = texture(u_y1, clamp(p1 + vec2(u_px.x, 0.0), vec2(0.0), vec2(1.0))).r;
    float y1U = texture(u_y1, clamp(p1 - vec2(0.0, u_px.y), vec2(0.0), vec2(1.0))).r;
    float y1D = texture(u_y1, clamp(p1 + vec2(0.0, u_px.y), vec2(0.0), vec2(1.0))).r;
    float hp1_f = y1 - 0.25 * (y1L + y1R + y1U + y1D);

    float hp_f = mix(hp0_f, hp1_f * 1.25, w_hi * agree);
    float hp_m = hp0_m * (1.0 - 0.5 * w_hi);
    float core_f = smoothstep(0.008, 0.022, abs(hp_f));
    float core_m = smoothstep(0.012, 0.032, abs(hp_m));
    float tone_w = smoothstep(0.05, 0.16, y_hi) * (1.0 - w_peak);
    float delta = clamp((hp_f * 0.72 * core_f + hp_m * 0.52 * core_m) * u_amount * tone_w, -0.10, 0.10);
    float ys = clamp(y_hi + delta, 0.0, 1.0);
    fragColor = vec4(yuv_to_rgb(ys, c_fused.x, c_fused.y), 1.0);
}";

/// Fast exposure-normalized 2D translation alignment (integer pixels, ±16
/// full-res px) between two NV12 Y planes using a downsampled center patch.
/// Scaling `cur` by `mean_ref / mean_cur` handles both equal-exposure burst
/// frames and HDR exposure brackets cleanly without brightness-induced drift.
pub fn estimate_nv12_shift(ref_nv12: &[u8], cur_nv12: &[u8], w: usize, h: usize, bpl: usize) -> (i32, i32) {
    if w < 128 || h < 128 || ref_nv12.len() < bpl * h || cur_nv12.len() < bpl * h {
        return (0, 0);
    }
    let step = 8usize;
    let x0 = w / 4;
    let x1 = (w * 3) / 4;
    let y0 = h / 4;
    let y1 = (h * 3) / 4;

    // Compute Q8 brightness scale so HDR bracket frames align on structure, not luma offset
    let (mut sum_r, mut sum_c) = (0u64, 0u64);
    for y in (y0..y1).step_by(step * 2) {
        let r_row = &ref_nv12[y * bpl..];
        let c_row = &cur_nv12[y * bpl..];
        for x in (x0..x1).step_by(step * 2) {
            sum_r += r_row[x] as u64;
            sum_c += c_row[x] as u64;
        }
    }
    let scale_q8 = if sum_c > 0 {
        ((sum_r * 256) / sum_c).clamp(64, 1024) as i32
    } else {
        256
    };

    let mut best_dx = 0i32;
    let mut best_dy = 0i32;
    let mut best_sad = u64::MAX;

    // Coarse search: ±16 px in steps of 4
    for dy in (-16..=16).step_by(4) {
        for dx in (-16..=16).step_by(4) {
            let mut sad = 0u64;
            for y in (y0..y1).step_by(step) {
                let r_row = &ref_nv12[y * bpl..];
                let c_row = &cur_nv12[(y as isize + dy as isize) as usize * bpl..];
                for x in (x0..x1).step_by(step) {
                    let a = r_row[x] as i32;
                    let b = ((c_row[(x as isize + dx as isize) as usize] as i32) * scale_q8 >> 8).min(255);
                    sad += (a - b).unsigned_abs() as u64;
                }
            }
            if sad < best_sad {
                best_sad = sad;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }

    // Fine search: ±3 px in steps of 1 around coarse winner
    let (cdx, cdy) = (best_dx, best_dy);
    for dy in (cdy - 3)..=(cdy + 3) {
        for dx in (cdx - 3)..=(cdx + 3) {
            let mut sad = 0u64;
            for y in (y0..y1).step_by(step) {
                let r_row = &ref_nv12[y * bpl..];
                let c_row = &cur_nv12[(y as isize + dy as isize) as usize * bpl..];
                for x in (x0..x1).step_by(step) {
                    let a = r_row[x] as i32;
                    let b = ((c_row[(x as isize + dx as isize) as usize] as i32) * scale_q8 >> 8).min(255);
                    sad += (a - b).unsigned_abs() as u64;
                }
            }
            if sad < best_sad {
                best_sad = sad;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }
    (best_dx, best_dy)
}

struct StillWorkerCtx {
    f: &'static GlFns,
    prog_sharpen: u32,
    prog_burst: u32,
    prog_finish: u32,
    prog_hdr: u32,
    vbo: u32,
    fbo_mid: u32,
    tex_mid: u32,
    fbo_out: u32,
    tex_out: u32,
    cur_w: u32,
    cur_h: u32,
    mid_ready: bool,
    y_tex: [u32; 4],
    uv_tex: [u32; 4],
}

impl StillWorkerCtx {
    unsafe fn new(f: &'static GlFns) -> Result<Self, String> {
        let dpy = match f.egl_get_platform_display {
            Some(gp) => gp(EGL_PLATFORM_SURFACELESS_MESA, std::ptr::null_mut(), std::ptr::null()),
            None => (f.egl_get_display)(std::ptr::null_mut()),
        };
        if dpy == 0 {
            return Err("surfaceless EGL display unavailable".into());
        }
        let (mut maj, mut min) = (0i32, 0i32);
        if (f.egl_initialize)(dpy, &mut maj, &mut min) == 0 {
            return Err("eglInitialize failed".into());
        }
        (f.egl_bind_api)(EGL_OPENGL_ES_API);
        let cfg_attr = [
            EGL_SURFACE_TYPE, EGL_PBUFFER_BIT,
            EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
            EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
            EGL_NONE,
        ];
        let mut cfg = 0usize;
        let mut ncfg = 0i32;
        if (f.egl_choose_config)(dpy, cfg_attr.as_ptr(), &mut cfg, 1, &mut ncfg) == 0 || ncfg == 0 {
            return Err("eglChooseConfig(ES3) failed".into());
        }
        let ctx_attr = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
        let ctx = (f.egl_create_context)(dpy, cfg, 0, ctx_attr.as_ptr());
        if ctx == 0 {
            return Err("eglCreateContext(ES3) failed".into());
        }
        if (f.egl_make_current)(dpy, 0, 0, ctx) == 0 {
            return Err("eglMakeCurrent(surfaceless) failed".into());
        }
        let prog_sharpen = link_program(f, STILL_VS, STILL_SHARPEN_FS)?;
        let prog_burst = link_program(f, STILL_VS, STILL_BURST_NR_FS)?;
        let prog_finish = link_program(f, STILL_VS, STILL_YUV_FINISH_FS)?;
        let prog_hdr = link_program(f, STILL_VS, STILL_HDR_FS)?;

        let mut vbo = 0u32;
        (f.gl_gen_buffers)(1, &mut vbo);
        (f.gl_bind_buffer)(GL_ARRAY_BUFFER, vbo);
        let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        (f.gl_buffer_data)(
            GL_ARRAY_BUFFER,
            std::mem::size_of_val(&verts) as isize,
            verts.as_ptr() as *const c_void,
            GL_STATIC_DRAW,
        );

        let mut fbos = [0u32; 2];
        (f.gl_gen_framebuffers)(2, fbos.as_mut_ptr());
        let mut fbo_tex = [0u32; 2];
        (f.gl_gen_textures)(2, fbo_tex.as_mut_ptr());
        let mut y_tex = [0u32; 4];
        let mut uv_tex = [0u32; 4];
        (f.gl_gen_textures)(4, y_tex.as_mut_ptr());
        (f.gl_gen_textures)(4, uv_tex.as_mut_ptr());

        Ok(StillWorkerCtx {
            f,
            prog_sharpen,
            prog_burst,
            prog_finish,
            prog_hdr,
            vbo,
            fbo_mid: fbos[0],
            tex_mid: fbo_tex[0],
            fbo_out: fbos[1],
            tex_out: fbo_tex[1],
            cur_w: 0,
            cur_h: 0,
            mid_ready: false,
            y_tex,
            uv_tex,
        })
    }

    unsafe fn ensure_fbos(&mut self, w: u32, h: u32, need_mid: bool) -> Result<(), String> {
        let f = self.f;
        let alloc_fbo = |fbo: u32, tex: u32| -> Result<(), String> {
            (f.gl_bind_texture)(GL_TEXTURE_2D, tex);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            (f.gl_tex_image_2d)(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                w as i32,
                h as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, fbo);
            (f.gl_framebuffer_tex2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            if (f.gl_check_framebuffer_status)(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE {
                return Err("5MP FBO incomplete".into());
            }
            Ok(())
        };
        if self.cur_w != w || self.cur_h != h {
            alloc_fbo(self.fbo_out, self.tex_out)?;
            self.cur_w = w;
            self.cur_h = h;
            self.mid_ready = false;
        }
        if need_mid && !self.mid_ready {
            alloc_fbo(self.fbo_mid, self.tex_mid)?;
            self.mid_ready = true;
        }
        Ok(())
    }

    unsafe fn upload_nv12(&self, slot: usize, nv12: &[u8], w: u32, h: u32, bpl: usize) {
        let f = self.f;
        let uv_off = bpl * (h as usize);
        (f.gl_bind_buffer)(GL_PIXEL_UNPACK_BUFFER, 0);
        (f.gl_pixel_storei)(GL_UNPACK_ALIGNMENT, 1);

        // Y plane (GL_R8, w x h)
        (f.gl_pixel_storei)(GL_UNPACK_ROW_LENGTH, if bpl != w as usize { bpl as i32 } else { 0 });
        (f.gl_bind_texture)(GL_TEXTURE_2D, self.y_tex[slot]);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        (f.gl_tex_image_2d)(
            GL_TEXTURE_2D,
            0,
            GL_R8,
            w as i32,
            h as i32,
            0,
            GL_RED,
            GL_UNSIGNED_BYTE,
            nv12.as_ptr() as *const c_void,
        );

        // UV plane (GL_RG8, w/2 x h/2)
        (f.gl_pixel_storei)(GL_UNPACK_ROW_LENGTH, if bpl != w as usize { (bpl / 2) as i32 } else { 0 });
        (f.gl_bind_texture)(GL_TEXTURE_2D, self.uv_tex[slot]);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        (f.gl_tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        (f.gl_tex_image_2d)(
            GL_TEXTURE_2D,
            0,
            GL_RG8,
            (w / 2) as i32,
            (h / 2) as i32,
            0,
            GL_RG,
            GL_UNSIGNED_BYTE,
            nv12[uv_off..].as_ptr() as *const c_void,
        );
        (f.gl_pixel_storei)(GL_UNPACK_ROW_LENGTH, 0);
    }

    unsafe fn draw_quad(&self, w: u32, h: u32) {
        let f = self.f;
        (f.gl_viewport)(0, 0, w as i32, h as i32);
        (f.gl_bind_buffer)(GL_ARRAY_BUFFER, self.vbo);
        (f.gl_enable_vertex_attrib_array)(0);
        (f.gl_vertex_attrib_pointer)(0, 2, GL_FLOAT, GL_FALSE, 0, std::ptr::null());
        (f.gl_draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
        (f.gl_disable_vertex_attrib_array)(0);
    }

    unsafe fn readback_packed(&self, w: u32, h: u32, bpp: usize) -> Vec<u8> {
        let f = self.f;
        let npix = (w as usize) * (h as usize);
        let mut rgba = vec![0u8; npix * 4];
        (f.gl_pixel_storei)(GL_PACK_ALIGNMENT, 1);
        (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, self.fbo_out);
        (f.gl_read_pixels)(0, 0, w as i32, h as i32, GL_RGBA, GL_UNSIGNED_BYTE, rgba.as_mut_ptr() as *mut c_void);
        if bpp == 4 {
            return rgba;
        }
        // Fast 4-thread RGBA8 -> RGB8 strip for libjpeg-turbo
        let mut rgb = vec![0u8; npix * 3];
        let rows_per = (h as usize + 3) / 4;
        std::thread::scope(|sc| {
            for (t, dst_chunk) in rgb.chunks_mut(rows_per * w as usize * 3).enumerate() {
                let y0 = t * rows_per;
                let n_rows = dst_chunk.len() / (w as usize * 3);
                let src_chunk = &rgba[y0 * w as usize * 4..(y0 + n_rows) * w as usize * 4];
                sc.spawn(move || {
                    for (dst, src) in dst_chunk.chunks_exact_mut(3).zip(src_chunk.chunks_exact(4)) {
                        dst[0] = src[0];
                        dst[1] = src[1];
                        dst[2] = src[2];
                    }
                });
            }
        });
        rgb
    }

    unsafe fn run(&mut self, job: StillGpuJob) -> Result<Vec<u8>, String> {
        let t0 = Instant::now();
        let f = self.f;
        match job {
            StillGpuJob::SingleSharpen { nv12, w, h, bpl, bpp, sharp_amount } => {
                self.ensure_fbos(w, h, false)?;
                self.upload_nv12(0, &nv12, w, h, bpl);
                let t_up = t0.elapsed();
                (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, self.fbo_out);
                (f.gl_use_program)(self.prog_sharpen);
                (f.gl_active_texture)(GL_TEXTURE0);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.y_tex[0]);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_sharpen, c"u_y".as_ptr()), 0);
                (f.gl_active_texture)(GL_TEXTURE0 + 1);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.uv_tex[0]);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_sharpen, c"u_uv".as_ptr()), 1);
                (f.gl_uniform2f)(
                    (f.gl_get_uniform_location)(self.prog_sharpen, c"u_px".as_ptr()),
                    1.0 / w as f32,
                    1.0 / h as f32,
                );
                (f.gl_uniform1f)((f.gl_get_uniform_location)(self.prog_sharpen, c"u_amount".as_ptr()), sharp_amount);
                self.draw_quad(w, h);
                (f.gl_finish)();
                let t_draw = t0.elapsed();
                let out = self.readback_packed(w, h, bpp);
                eprintln!(
                    "camera_gpu: still-sharpen {}x{} up={:.0}ms gpu={:.0}ms read={:.0}ms total={:.0}ms",
                    w, h,
                    t_up.as_secs_f32() * 1000.0,
                    (t_draw - t_up).as_secs_f32() * 1000.0,
                    (t0.elapsed() - t_draw).as_secs_f32() * 1000.0,
                    t0.elapsed().as_secs_f32() * 1000.0,
                );
                Ok(out)
            }
            StillGpuJob::BurstNr { frames, w, h, bpl, bpp, sigma_t, sharp_amount, post_gain } => {
                let n = frames.len().clamp(1, 4);
                self.ensure_fbos(w, h, true)?;
                let mut shifts = [(0.0f32, 0.0f32); 3];
                for k in 1..n {
                    let (dx, dy) = estimate_nv12_shift(&frames[0], &frames[k], w as usize, h as usize, bpl);
                    shifts[k - 1] = (dx as f32 / w as f32, dy as f32 / h as f32);
                }
                let t_al = t0.elapsed();
                for k in 0..n {
                    self.upload_nv12(k, &frames[k], w, h, bpl);
                }
                let t_up = t0.elapsed();

                // Pass 1: Multi-frame robust temporal merge + chroma denoise -> fbo_mid
                (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, self.fbo_mid);
                (f.gl_use_program)(self.prog_burst);
                let y_names = [c"u_y0", c"u_y1", c"u_y2", c"u_y3"];
                let uv_names = [c"u_uv0", c"u_uv1", c"u_uv2", c"u_uv3"];
                for k in 0..4 {
                    let src = k.min(n - 1);
                    (f.gl_active_texture)(GL_TEXTURE0 + k as u32);
                    (f.gl_bind_texture)(GL_TEXTURE_2D, self.y_tex[src]);
                    (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_burst, y_names[k].as_ptr()), k as i32);
                    (f.gl_active_texture)(GL_TEXTURE0 + 4 + k as u32);
                    (f.gl_bind_texture)(GL_TEXTURE_2D, self.uv_tex[src]);
                    (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_burst, uv_names[k].as_ptr()), (4 + k) as i32);
                }
                (f.gl_uniform2f)(
                    (f.gl_get_uniform_location)(self.prog_burst, c"u_px".as_ptr()),
                    1.0 / w as f32,
                    1.0 / h as f32,
                );
                (f.gl_uniform2f)((f.gl_get_uniform_location)(self.prog_burst, c"u_sh1".as_ptr()), shifts[0].0, shifts[0].1);
                (f.gl_uniform2f)((f.gl_get_uniform_location)(self.prog_burst, c"u_sh2".as_ptr()), shifts[1].0, shifts[1].1);
                (f.gl_uniform2f)((f.gl_get_uniform_location)(self.prog_burst, c"u_sh3".as_ptr()), shifts[2].0, shifts[2].1);
                let inv_2sig2 = 1.0 / (2.0 * sigma_t * sigma_t).max(1e-5);
                (f.gl_uniform1f)((f.gl_get_uniform_location)(self.prog_burst, c"u_inv_2sig2".as_ptr()), inv_2sig2);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_burst, c"u_count".as_ptr()), n as i32);
                self.draw_quad(w, h);

                // Pass 2: Edge-aware sharpen + BT.601 YUV->RGBA8 -> fbo_out
                (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, self.fbo_out);
                (f.gl_use_program)(self.prog_finish);
                (f.gl_active_texture)(GL_TEXTURE0);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.tex_mid);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_finish, c"u_yuv".as_ptr()), 0);
                (f.gl_uniform2f)(
                    (f.gl_get_uniform_location)(self.prog_finish, c"u_px".as_ptr()),
                    1.0 / w as f32,
                    1.0 / h as f32,
                );
                (f.gl_uniform1f)((f.gl_get_uniform_location)(self.prog_finish, c"u_amount".as_ptr()), sharp_amount);
                (f.gl_uniform1f)((f.gl_get_uniform_location)(self.prog_finish, c"u_gain".as_ptr()), post_gain.clamp(1.0, 2.2));
                self.draw_quad(w, h);
                (f.gl_finish)();
                let t_draw = t0.elapsed();
                let out = self.readback_packed(w, h, bpp);
                eprintln!(
                    "camera_gpu: still-burst-nr({n}f,post={:.2}x) {}x{} align={:.0}ms up={:.0}ms gpu={:.0}ms read={:.0}ms total={:.0}ms",
                    post_gain, w, h,
                    t_al.as_secs_f32() * 1000.0,
                    (t_up - t_al).as_secs_f32() * 1000.0,
                    (t_draw - t_up).as_secs_f32() * 1000.0,
                    (t0.elapsed() - t_draw).as_secs_f32() * 1000.0,
                    t0.elapsed().as_secs_f32() * 1000.0,
                );
                Ok(out)
            }
            StillGpuJob::HdrFusion { normal, under, ev_ratio, w, h, bpl, bpp, sharp_amount } => {
                self.ensure_fbos(w, h, false)?;
                let (dx, dy) = estimate_nv12_shift(&normal, &under, w as usize, h as usize, bpl);
                self.upload_nv12(0, &normal, w, h, bpl);
                self.upload_nv12(1, &under, w, h, bpl);
                let t_up = t0.elapsed();

                (f.gl_bind_framebuffer)(GL_FRAMEBUFFER, self.fbo_out);
                (f.gl_use_program)(self.prog_hdr);
                (f.gl_active_texture)(GL_TEXTURE0);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.y_tex[0]);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_hdr, c"u_y0".as_ptr()), 0);
                (f.gl_active_texture)(GL_TEXTURE0 + 1);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.uv_tex[0]);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_hdr, c"u_uv0".as_ptr()), 1);
                (f.gl_active_texture)(GL_TEXTURE0 + 2);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.y_tex[1]);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_hdr, c"u_y1".as_ptr()), 2);
                (f.gl_active_texture)(GL_TEXTURE0 + 3);
                (f.gl_bind_texture)(GL_TEXTURE_2D, self.uv_tex[1]);
                (f.gl_uniform1i)((f.gl_get_uniform_location)(self.prog_hdr, c"u_uv1".as_ptr()), 3);
                (f.gl_uniform2f)(
                    (f.gl_get_uniform_location)(self.prog_hdr, c"u_px".as_ptr()),
                    1.0 / w as f32,
                    1.0 / h as f32,
                );
                (f.gl_uniform2f)(
                    (f.gl_get_uniform_location)(self.prog_hdr, c"u_sh1".as_ptr()),
                    dx as f32 / w as f32,
                    dy as f32 / h as f32,
                );
                (f.gl_uniform1f)((f.gl_get_uniform_location)(self.prog_hdr, c"u_ev_ratio".as_ptr()), ev_ratio);
                (f.gl_uniform1f)((f.gl_get_uniform_location)(self.prog_hdr, c"u_amount".as_ptr()), sharp_amount);
                self.draw_quad(w, h);
                (f.gl_finish)();
                let t_draw = t0.elapsed();
                let out = self.readback_packed(w, h, bpp);
                eprintln!(
                    "camera_gpu: still-hdr(ratio={:.2}) {}x{} shift=({},{}) up={:.0}ms gpu={:.0}ms read={:.0}ms total={:.0}ms",
                    ev_ratio, w, h, dx, dy,
                    t_up.as_secs_f32() * 1000.0,
                    (t_draw - t_up).as_secs_f32() * 1000.0,
                    (t0.elapsed() - t_draw).as_secs_f32() * 1000.0,
                    t0.elapsed().as_secs_f32() * 1000.0,
                );
                Ok(out)
            }
        }
    }
}

type StillReq = (StillGpuJob, mpsc::Sender<Result<Vec<u8>, String>>);

fn still_worker() -> Option<&'static mpsc::Sender<StillReq>> {
    if std::env::var("CHEIP_CAM_GPU").ok().as_deref() == Some("0") {
        return None;
    }
    static WORKER: OnceLock<Option<mpsc::Sender<StillReq>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let f = gl_fns()?;
            let (tx, rx) = mpsc::channel::<StillReq>();
            let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
            std::thread::Builder::new()
                .name("cam-gpu-still".into())
                .spawn(move || {
                    let mut ctx = match unsafe { StillWorkerCtx::new(f) } {
                        Ok(c) => {
                            let _ = init_tx.send(Ok(()));
                            c
                        }
                        Err(e) => {
                            let _ = init_tx.send(Err(e));
                            return;
                        }
                    };
                    while let Ok((job, reply)) = rx.recv() {
                        let res = unsafe { ctx.run(job) };
                        let _ = reply.send(res);
                    }
                })
                .ok()?;
            match init_rx.recv() {
                Ok(Ok(())) => {
                    eprintln!("camera_gpu: headless GLES 3.0 still processor ready");
                    Some(tx)
                }
                Ok(Err(e)) => {
                    eprintln!("camera_gpu: headless GLES 3.0 unavailable ({e}), using CPU");
                    None
                }
                Err(_) => None,
            }
        })
        .as_ref()
}

/// Process a 5 MP VFE NV12 still (single-frame sharpen, multi-frame burst NR,
/// or 2-frame HDR fusion) on Adreno 305B GLES 3.0. Returns `None` if GPU is
/// unavailable/disabled so the caller can fall back cleanly to CPU.
pub fn process_still_gpu(job: StillGpuJob) -> Option<Vec<u8>> {
    let tx = still_worker()?;
    let (rtx, rrx) = mpsc::channel();
    tx.send((job, rtx)).ok()?;
    match rrx.recv() {
        Ok(Ok(buf)) => Some(buf),
        Ok(Err(e)) => {
            eprintln!("camera_gpu: still job failed ({e}), falling back to CPU");
            None
        }
        Err(_) => None,
    }
}
