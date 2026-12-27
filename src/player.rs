//! Safe Rust wrapper around `libmpv` + OpenGL FBO rendering into `egui_glow`.

use crate::api::{ANI_ORIGIN, ANI_REFERER};
use crate::enhance::{resolve_shader_paths, InterpMode, TargetFps, TargetResolution, UpscaleMode};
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

#[derive(Debug, Clone, Default)]
pub struct PlaybackStats {
    pub source_w: i32,
    pub source_h: i32,
    pub fbo_w: i32,
    pub fbo_h: i32,
    pub container_fps: f64,
    pub vf_fps: f64,
    pub frame_drops: i64,
    #[allow(dead_code)]
    pub decoder_drops: i64,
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
    target_resolution: TargetResolution,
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
                target_resolution: TargetResolution::Native,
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

    /// Apply GPU upscaling (Anime4K / CAS / EWA Lanczos), target resolution, debanding, and frame interpolation live.
    pub fn apply_enhancement(
        &self,
        upscale: UpscaleMode,
        target_res: TargetResolution,
        interp: InterpMode,
        target_fps: TargetFps,
        deband: bool,
    ) -> Result<()> {
        // 0. Update FBO target resolution for supersampling (1080p / 2K / 4K)
        if let Ok(mut state) = self.render.lock() {
            state.target_resolution = target_res;
        }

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

        // 3. Frame interpolation / target FPS (60 / 90 / 120fps)
        let effective_interp = if target_fps == TargetFps::Native && interp == InterpMode::Off {
            InterpMode::Off
        } else if target_fps != TargetFps::Native && interp == InterpMode::Off {
            InterpMode::SmoothGpu
        } else {
            interp
        };

        let fps_num = target_fps.numeric().unwrap_or(60);

        match effective_interp {
            InterpMode::Off => {
                let _ = self.set_property_string("vf", "");
                let _ = self.set_property_string("interpolation", "no");
                let _ = self.set_property_string("video-sync", "audio");
                let _ = self.set_property_string("override-display-fps", "0");
            }
            InterpMode::SmoothGpu => {
                let _ = self.set_property_string("vf", "");
                let _ = self.set_property_string("video-sync", "display-resample");
                let _ = self.set_property_string("override-display-fps", &fps_num.to_string());
                let _ = self.set_property_string("interpolation", "yes");
                let _ = self.set_property_string("tscale", "linear");
            }
            InterpMode::UltraSmoothGpu => {
                let _ = self.set_property_string("vf", "");
                let _ = self.set_property_string("video-sync", "display-resample");
                let _ = self.set_property_string("override-display-fps", &fps_num.to_string());
                let _ = self.set_property_string("interpolation", "yes");
                let _ = self.set_property_string("tscale", "sphinx");
                let _ = self.set_property_string("tscale-blur", "0.6991556596428412");
                let _ = self.set_property_string("tscale-radius", "1.05");
            }
            InterpMode::FramerateBlend => {
                let _ = self.set_property_string("interpolation", "no");
                let _ = self.set_property_string("video-sync", "audio");
                let _ = self.set_property_string("override-display-fps", "0");
                let _ = self.set_property_string(
                    "vf",
                    &format!("lavfi=[framerate=fps={fps_num}:interp_start=0:interp_end=255:scene=8.2]"),
                );
            }
            InterpMode::MotionFast => {
                let _ = self.set_property_string("interpolation", "no");
                let _ = self.set_property_string("video-sync", "audio");
                let _ = self.set_property_string("override-display-fps", "0");
                // Downscale to 720p before single-threaded MCI motion interpolation so mid-range
                // CPUs sustain smooth 60fps without drops, then let Anime4K GPU-upscale to 1080p/2K/4K.
                if let Err(e) = self.set_property_string(
                    "vf",
                    &format!(
                        "lavfi=[scale=-2:720,minterpolate=fps={fps_num}:mi_mode=mci:mc_mode=obmc:me_mode=bilat:me=epzs:mb_size=16:search_param=8:scd=fdiff:scd_threshold=10]"
                    ),
                ) {
                    eprintln!("[ani-player] MotionFast vf error: {e}");
                }
            }
        }

        Ok(())
    }

    pub fn stats(&self) -> PlaybackStats {
        let (fbo_w, fbo_h) = self
            .render
            .lock()
            .ok()
            .and_then(|s| s.fbo.as_ref().map(|f| (f.width, f.height)))
            .unwrap_or((0, 0));

        unsafe {
            PlaybackStats {
                source_w: self.lib.get_double(self.handle, "video-params/w").unwrap_or(0.0) as i32,
                source_h: self.lib.get_double(self.handle, "video-params/h").unwrap_or(0.0) as i32,
                fbo_w,
                fbo_h,
                container_fps: self.lib.get_double(self.handle, "container-fps").unwrap_or(0.0),
                vf_fps: self
                    .lib
                    .get_double(self.handle, "estimated-vf-fps")
                    .unwrap_or(0.0),
                frame_drops: self
                    .lib
                    .get_double(self.handle, "frame-drop-count")
                    .unwrap_or(0.0) as i64,
                decoder_drops: self
                    .lib
                    .get_double(self.handle, "decoder-frame-drop-count")
                    .unwrap_or(0.0) as i64,
            }
        }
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
        if vp.width_px < 16 || vp.height_px < 16 || vp.width_px > 8192 || vp.height_px > 8192 {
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

        // 2. Ensure offscreen FBO matches target supersampling resolution (Native / 1080p / 2K / 4K)
        let (fbo_w, fbo_h) = state
            .target_resolution
            .compute_fbo_size(vp.width_px, vp.height_px);
        let need_resize = match &state.fbo {
            Some(f) => f.width != fbo_w || f.height != fbo_h,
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
                        fbo_w,
                        fbo_h,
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
                            width: fbo_w,
                            height: fbo_h,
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

        // 3. Always poll mpv_render_context_update so libmpv's interpolation clock advances smoothly
        if let Some(ref t) = state.trigger {
            t.needs_redraw.store(false, Ordering::Release);
        }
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
            // Required by libmpv for `interpolation=yes` & `video-sync=display-resample` timing
            (self.lib.render_context_report_swap)(render_ctx);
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
