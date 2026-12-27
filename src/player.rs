//! Safe Rust wrapper around `libmpv` + OpenGL FBO rendering into `egui_glow`.

use crate::api::{ANI_ORIGIN, ANI_REFERER};
use crate::enhance::{resolve_shader_paths, InterpMode, UpscaleMode};
use crate::mpv_ffi::{
    gl_get_proc_address, mpv_handle, mpv_opengl_fbo, mpv_opengl_init_params, mpv_render_context,
    mpv_render_param, MpvLib, MPV_EVENT_NONE, MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG,
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_FLIP_Y, MPV_RENDER_PARAM_INVALID,
    MPV_RENDER_PARAM_OPENGL_FBO, MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, MPV_RENDER_UPDATE_FRAME,
};
use anyhow::{anyhow, Result};
use egui_glow::glow::{self, HasContext};
use std::ffi::{c_char, c_double, c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Default)]
pub struct PlaybackState {
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub buffering: bool,
    pub volume: f64,
    pub speed: f64,
    pub muted: bool,
}

struct RepaintTrigger {
    ctx: egui::Context,
    needs_redraw: AtomicBool,
}

unsafe extern "C" fn on_mpv_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let trigger = &*(cb_ctx as *const RepaintTrigger);
    trigger.needs_redraw.store(true, Ordering::Release);
    trigger.ctx.request_repaint();
}

struct GlFbo {
    fbo: glow::NativeFramebuffer,
    tex: glow::NativeTexture,
    width: i32,
    height: i32,
}

struct RenderState {
    render_ctx: Option<*mut mpv_render_context>,
    trigger: Option<Box<RepaintTrigger>>,
    fbo: Option<GlFbo>,
}

// Safety: RenderState is always accessed behind a Mutex inside the GL thread / PaintCallback.
unsafe impl Send for RenderState {}

pub struct MpvPlayer {
    lib: &'static MpvLib,
    handle: *mut mpv_handle,
    render: Arc<Mutex<RenderState>>,
}

// Safety: libmpv handle is thread-safe per mpv documentation.
unsafe impl Send for MpvPlayer {}
unsafe impl Sync for MpvPlayer {}

impl MpvPlayer {
    pub fn new(volume: f64) -> Result<Self> {
        let lib = MpvLib::load()?;
        let handle = unsafe { (lib.create)() };
        if handle.is_null() {
            return Err(anyhow!("mpv_create() 失敗"));
        }

        let player = Self {
            lib,
            handle,
            render: Arc::new(Mutex::new(RenderState {
                render_ctx: None,
                trigger: None,
                fbo: None,
            })),
        };

        player.set_option("vo", "libmpv")?;
        // Use copy-back hwdec (vaapi-copy / auto-copy) so libmpv never attempts unsafe
        // zero-copy EGL/DMA-BUF interop without a Wayland/X11 display handle.
        player.set_option("hwdec", "vaapi-copy,auto-copy,no")?;
        let _ = player.set_option("gpu-hwdec-interop", "no");
        player.set_option("keep-open", "yes")?;
        player.set_option("idle", "yes")?;
        player.set_option("cache", "yes")?;
        player.set_option("demuxer-max-bytes", "64MiB")?;
        player.set_option("demuxer-max-back-bytes", "16MiB")?;
        player.set_option("audio-display", "no")?;
        player.set_option("osc", "no")?;
        player.set_option("osd-level", "0")?;
        player.set_option("ytdl", "no")?;

        let rc = unsafe { (lib.initialize)(handle) };
        if rc < 0 {
            return Err(anyhow!("mpv_initialize() 失敗，錯誤碼：{rc}"));
        }

        player.set_volume(volume);
        Ok(player)
    }

    pub fn set_option(&self, key: &str, value: &str) -> Result<()> {
        let k = CString::new(key)?;
        let v = CString::new(value)?;
        let rc = unsafe { (self.lib.set_option_string)(self.handle, k.as_ptr(), v.as_ptr()) };
        if rc < 0 {
            return Err(anyhow!("mpv_set_option_string({key}) 失敗：{rc}"));
        }
        Ok(())
    }

    pub fn set_http_headers(&self, cookie: &str, user_agent: &str) {
        let mut fields = vec![
            format!("Origin: {ANI_ORIGIN}"),
            format!("Referer: {ANI_REFERER}"),
        ];
        if !cookie.trim().is_empty() {
            fields.push(format!("Cookie: {}", cookie.trim()));
        }
        let header_list = fields.join(",");
        let _ = self.set_property_string("http-header-fields", &header_list);
        if !user_agent.trim().is_empty() {
            let _ = self.set_property_string("user-agent", user_agent.trim());
        }
    }

    pub fn set_property_string(&self, key: &str, value: &str) -> Result<()> {
        let k = CString::new(key)?;
        let v = CString::new(value)?;
        let rc = unsafe { (self.lib.set_property_string)(self.handle, k.as_ptr(), v.as_ptr()) };
        if rc < 0 {
            return Err(anyhow!("mpv_set_property_string({key}) 失敗：{rc}"));
        }
        Ok(())
    }

    pub fn load_url(&self, url: &str, start_sec: Option<f64>) -> Result<()> {
        if let Some(pos) = start_sec {
            if pos > 1.0 {
                let _ = self.set_property_string("start", &format!("{pos:.2}"));
            } else {
                let _ = self.set_property_string("start", "none");
            }
        } else {
            let _ = self.set_property_string("start", "none");
        }
        self.command_async(&["loadfile", url, "replace"])?;
        self.set_paused(false);
        Ok(())
    }

    pub fn stop(&self) {
        let _ = self.command_async(&["stop"]);
    }

    pub fn toggle_pause(&self) {
        let paused = self.state().paused;
        self.set_paused(!paused);
    }

    pub fn set_paused(&self, paused: bool) {
        let Ok(k) = CString::new("pause") else { return };
        let mut flag: c_int = if paused { 1 } else { 0 };
        unsafe {
            (self.lib.set_property)(
                self.handle,
                k.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast(),
            );
        }
    }

    pub fn seek_absolute(&self, sec: f64) {
        let target = format!("{:.2}", sec.max(0.0));
        let _ = self.command_async(&["seek", &target, "absolute"]);
    }

    pub fn seek_relative(&self, delta: f64) {
        let delta_str = format!("{delta:.2}");
        let _ = self.command_async(&["seek", &delta_str, "relative"]);
    }

    pub fn set_volume(&self, vol: f64) {
        let Ok(k) = CString::new("volume") else { return };
        let mut v: c_double = vol.clamp(0.0, 150.0);
        unsafe {
            (self.lib.set_property)(
                self.handle,
                k.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut v as *mut c_double).cast(),
            );
        }
    }

    pub fn set_muted(&self, muted: bool) {
        let Ok(k) = CString::new("mute") else { return };
        let mut flag: c_int = if muted { 1 } else { 0 };
        unsafe {
            (self.lib.set_property)(
                self.handle,
                k.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast(),
            );
        }
    }

    pub fn set_speed(&self, speed: f64) {
        let Ok(k) = CString::new("speed") else { return };
        let mut v: c_double = speed.clamp(0.25, 4.0);
        unsafe {
            (self.lib.set_property)(
                self.handle,
                k.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut v as *mut c_double).cast(),
            );
        }
    }

    /// Apply GPU upscaling (Anime4K / CAS / EWA Lanczos), debanding, and frame interpolation live.
    pub fn apply_enhancement(
        &self,
        upscale: UpscaleMode,
        interp: InterpMode,
        deband: bool,
    ) -> Result<()> {
        // 1. Deband
        let _ = self.set_property_string("deband", if deband { "yes" } else { "no" });

        // 2. Upscaling & GLSL shaders
        match upscale {
            UpscaleMode::Off => {
                let _ = self.set_property_string("scale", "bilinear");
                let _ = self.set_property_string("cscale", "bilinear");
                let _ = self.set_property_string("dscale", "bilinear");
                let _ = self.set_property_string("glsl-shaders", "");
            }
            UpscaleMode::HighQuality => {
                let _ = self.set_property_string("scale", "ewa_lanczossharp");
                let _ = self.set_property_string("cscale", "ewa_lanczossharp");
                let _ = self.set_property_string("dscale", "mitchell");
                let _ = self.set_property_string("glsl-shaders", "");
            }
            _ => {
                let _ = self.set_property_string("scale", "ewa_lanczossharp");
                let _ = self.set_property_string("cscale", "ewa_lanczossharp");
                let _ = self.set_property_string("dscale", "mitchell");
                let paths = resolve_shader_paths(upscale)?;
                let joined = paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(":");
                self.set_property_string("glsl-shaders", &joined)?;
            }
        }

        // 3. Frame interpolation / FPS boost
        match interp {
            InterpMode::Off => {
                let _ = self.set_property_string("vf", "");
                let _ = self.set_property_string("interpolation", "no");
                let _ = self.set_property_string("video-sync", "audio");
            }
            InterpMode::SmoothGpu => {
                let _ = self.set_property_string("vf", "");
                let _ = self.set_property_string("video-sync", "display-resample");
                let _ = self.set_property_string("interpolation", "yes");
                let _ = self.set_property_string("tscale", "oversample");
            }
            InterpMode::UltraSmoothGpu => {
                let _ = self.set_property_string("vf", "");
                let _ = self.set_property_string("video-sync", "display-resample");
                let _ = self.set_property_string("interpolation", "yes");
                let _ = self.set_property_string("tscale", "sphinx");
                let _ = self.set_property_string("tscale-blur", "0.6991556596428412");
                let _ = self.set_property_string("tscale-radius", "1.05");
            }
            InterpMode::Motion60Cpu => {
                let _ = self.set_property_string("interpolation", "no");
                let _ = self.set_property_string("video-sync", "audio");
                let _ = self.set_property_string(
                    "vf",
                    "lavfi=[minterpolate=fps=60:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1]",
                );
            }
        }

        Ok(())
    }

    /// Drain pending libmpv events so the internal event queue never overflows.
    pub fn drain_events(&self) {
        unsafe {
            for _ in 0..64 {
                let ev = (self.lib.wait_event)(self.handle, 0.0);
                if ev.is_null() || (*ev).event_id == MPV_EVENT_NONE {
                    break;
                }
            }
        }
    }

    pub fn state(&self) -> PlaybackState {
        unsafe {
            PlaybackState {
                position: self.lib.get_double(self.handle, "time-pos").unwrap_or(0.0),
                duration: self.lib.get_double(self.handle, "duration").unwrap_or(0.0),
                paused: self.lib.get_flag(self.handle, "pause").unwrap_or(true),
                buffering: self
                    .lib
                    .get_flag(self.handle, "paused-for-cache")
                    .unwrap_or(false),
                volume: self.lib.get_double(self.handle, "volume").unwrap_or(85.0),
                speed: self.lib.get_double(self.handle, "speed").unwrap_or(1.0),
                muted: self.lib.get_flag(self.handle, "mute").unwrap_or(false),
            }
        }
    }

    fn command_async(&self, args: &[&str]) -> Result<()> {
        let c_args: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a))
            .collect::<std::result::Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let rc = unsafe { (self.lib.command_async)(self.handle, 0, ptrs.as_ptr()) };
        if rc < 0 {
            return Err(anyhow!("mpv_command_async({args:?}) 失敗：{rc}"));
        }
        Ok(())
    }

    /// Render the current video frame into the given egui viewport rect using OpenGL FBO + Blit.
    pub fn render_gl(
        &self,
        gl: &glow::Context,
        egui_ctx: &egui::Context,
        info: egui::PaintCallbackInfo,
    ) {
        let vp = info.viewport_in_pixels();
        if vp.width_px <= 0 || vp.height_px <= 0 || vp.width_px > 8192 || vp.height_px > 8192 {
            return;
        }

        let Ok(mut state) = self.render.lock() else {
            return;
        };

        // 1. Lazily initialize mpv_render_context inside the active GL context
        if state.render_ctx.is_none() {
            let api_type = CString::new("opengl").unwrap();
            let mut gl_init = mpv_opengl_init_params {
                get_proc_address: Some(gl_get_proc_address),
                get_proc_address_ctx: std::ptr::null_mut(),
            };
            let mut params = [
                mpv_render_param {
                    param_type: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type.as_ptr() as *mut c_void,
                },
                mpv_render_param {
                    param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                    data: (&mut gl_init as *mut mpv_opengl_init_params).cast(),
                },
                mpv_render_param {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];

            let mut ctx_ptr: *mut mpv_render_context = std::ptr::null_mut();
            let rc = unsafe {
                (self.lib.render_context_create)(&mut ctx_ptr, self.handle, params.as_mut_ptr())
            };
            if rc < 0 || ctx_ptr.is_null() {
                return;
            }

            let mut trigger = Box::new(RepaintTrigger {
                ctx: egui_ctx.clone(),
                needs_redraw: AtomicBool::new(true),
            });
            let trigger_ptr: *mut c_void = (&mut *trigger as *mut RepaintTrigger).cast();
            unsafe {
                (self.lib.render_context_set_update_callback)(
                    ctx_ptr,
                    Some(on_mpv_render_update),
                    trigger_ptr,
                );
            }
            state.render_ctx = Some(ctx_ptr);
            state.trigger = Some(trigger);
        }

        // 2. Ensure offscreen FBO matches viewport size
        let need_resize = match &state.fbo {
            Some(f) => f.width != vp.width_px || f.height != vp.height_px,
            None => true,
        };

        if need_resize {
            unsafe {
                if let Some(old) = state.fbo.take() {
                    gl.delete_framebuffer(old.fbo);
                    gl.delete_texture(old.tex);
                }
                if let (Ok(fbo), Ok(tex)) = (gl.create_framebuffer(), gl.create_texture()) {
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA8 as i32,
                        vp.width_px,
                        vp.height_px,
                        0,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(None),
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MIN_FILTER,
                        glow::LINEAR as i32,
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D,
                        glow::TEXTURE_MAG_FILTER,
                        glow::LINEAR as i32,
                    );
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    gl.framebuffer_texture_2d(
                        glow::FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(tex),
                        0,
                    );
                    let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    gl.bind_texture(glow::TEXTURE_2D, None);

                    if status == glow::FRAMEBUFFER_COMPLETE {
                        state.fbo = Some(GlFbo {
                            fbo,
                            tex,
                            width: vp.width_px,
                            height: vp.height_px,
                        });
                    } else {
                        gl.delete_framebuffer(fbo);
                        gl.delete_texture(tex);
                    }
                }
            }
        }

        let (Some(render_ctx), Some(ref fbo)) = (state.render_ctx, &state.fbo) else {
            return;
        };

        // 3. Render mpv frame into offscreen FBO if a new frame is ready (or resized)
        let should_render = state
            .trigger
            .as_ref()
            .map(|t| t.needs_redraw.swap(false, Ordering::AcqRel))
            .unwrap_or(true)
            || need_resize;

        if should_render {
            let flags = unsafe { (self.lib.render_context_update)(render_ctx) };
            if (flags & MPV_RENDER_UPDATE_FRAME) != 0 || need_resize {
                let mut mpv_fbo = mpv_opengl_fbo {
                    fbo: fbo.fbo.0.get() as c_int,
                    w: fbo.width,
                    h: fbo.height,
                    internal_format: glow::RGBA8 as c_int,
                };
                let mut flip_y: c_int = 1;
                let mut params = [
                    mpv_render_param {
                        param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                        data: (&mut mpv_fbo as *mut mpv_opengl_fbo).cast(),
                    },
                    mpv_render_param {
                        param_type: MPV_RENDER_PARAM_FLIP_Y,
                        data: (&mut flip_y as *mut c_int).cast(),
                    },
                    mpv_render_param {
                        param_type: MPV_RENDER_PARAM_INVALID,
                        data: std::ptr::null_mut(),
                    },
                ];
                unsafe {
                    (self.lib.render_context_render)(render_ctx, params.as_mut_ptr());
                }
            }
        }

        // 4. Blit offscreen FBO into the exact egui viewport rect on the default framebuffer
        unsafe {
            let was_scissor = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo.fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.blit_framebuffer(
                0,
                0,
                fbo.width,
                fbo.height,
                vp.left_px,
                vp.from_bottom_px,
                vp.left_px + vp.width_px,
                vp.from_bottom_px + vp.height_px,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if was_scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
        }
    }

    pub fn destroy_gl(&self, gl: &glow::Context) {
        if let Ok(mut state) = self.render.lock() {
            if let Some(ctx) = state.render_ctx.take() {
                unsafe {
                    (self.lib.render_context_set_update_callback)(ctx, None, std::ptr::null_mut());
                    (self.lib.render_context_free)(ctx);
                }
            }
            if let Some(fbo) = state.fbo.take() {
                unsafe {
                    gl.delete_framebuffer(fbo.fbo);
                    gl.delete_texture(fbo.tex);
                }
            }
            state.trigger = None;
        }
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        if let Ok(mut state) = self.render.lock() {
            if let Some(ctx) = state.render_ctx.take() {
                unsafe {
                    (self.lib.render_context_set_update_callback)(ctx, None, std::ptr::null_mut());
                    (self.lib.render_context_free)(ctx);
                }
            }
            state.trigger = None;
        }
        unsafe {
            (self.lib.terminate_destroy)(self.handle);
        }
    }
}
