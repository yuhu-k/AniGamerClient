//! Runtime dynamic FFI bindings for `libmpv.so.2` and OpenGL proc address resolution.

#![allow(non_camel_case_types, dead_code)]

use anyhow::{anyhow, Result};
use libloading::{Library, Symbol};
use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::sync::OnceLock;

pub enum mpv_handle {}
pub enum mpv_render_context {}

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;

pub const MPV_RENDER_UPDATE_FRAME: u64 = 1;

pub const MPV_EVENT_NONE: c_int = 0;

#[repr(C)]
pub struct mpv_event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_render_param {
    pub param_type: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_init_params {
    pub get_proc_address: Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_fbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub type MpvRenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

pub struct MpvLib {
    _lib: Library,
    pub create: unsafe extern "C" fn() -> *mut mpv_handle,
    pub initialize: unsafe extern "C" fn(*mut mpv_handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut mpv_handle),
    pub set_option_string:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
    pub set_property_string:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
    pub set_property:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property:
        unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub command: unsafe extern "C" fn(*mut mpv_handle, *const *const c_char) -> c_int,
    pub command_async:
        unsafe extern "C" fn(*mut mpv_handle, u64, *const *const c_char) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut mpv_handle, c_double) -> *mut mpv_event,
    pub render_context_create: unsafe extern "C" fn(
        *mut *mut mpv_render_context,
        *mut mpv_handle,
        *mut mpv_render_param,
    ) -> c_int,
    pub render_context_set_update_callback:
        unsafe extern "C" fn(*mut mpv_render_context, Option<MpvRenderUpdateFn>, *mut c_void),
    pub render_context_update: unsafe extern "C" fn(*mut mpv_render_context) -> u64,
    pub render_context_render:
        unsafe extern "C" fn(*mut mpv_render_context, *mut mpv_render_param) -> c_int,
    pub render_context_report_swap: unsafe extern "C" fn(*mut mpv_render_context),
    pub render_context_free: unsafe extern "C" fn(*mut mpv_render_context),
}

// Safety: libmpv function pointers are immutable for the lifetime of the loaded library.
unsafe impl Send for MpvLib {}
unsafe impl Sync for MpvLib {}

impl MpvLib {
    pub fn load() -> Result<&'static Self> {
        static INSTANCE: OnceLock<Result<MpvLib, String>> = OnceLock::new();
        let res = INSTANCE.get_or_init(|| unsafe { Self::load_inner().map_err(|e| e.to_string()) });
        match res {
            Ok(lib) => Ok(lib),
            Err(msg) => Err(anyhow!("{msg}")),
        }
    }

    unsafe fn load_inner() -> Result<Self> {
        let lib = Library::new("libmpv.so.2")
            .or_else(|_| Library::new("libmpv.so"))
            .map_err(|e| anyhow!("無法載入 libmpv.so.2（請確認已安裝 mpv-libs）：{e}"))?;

        let create: Symbol<unsafe extern "C" fn() -> *mut mpv_handle> = lib.get(b"mpv_create\0")?;
        let initialize: Symbol<unsafe extern "C" fn(*mut mpv_handle) -> c_int> =
            lib.get(b"mpv_initialize\0")?;
        let terminate_destroy: Symbol<unsafe extern "C" fn(*mut mpv_handle)> =
            lib.get(b"mpv_terminate_destroy\0")?;
        let set_option_string: Symbol<
            unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
        > = lib.get(b"mpv_set_option_string\0")?;
        let set_property_string: Symbol<
            unsafe extern "C" fn(*mut mpv_handle, *const c_char, *const c_char) -> c_int,
        > = lib.get(b"mpv_set_property_string\0")?;
        let set_property: Symbol<
            unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
        > = lib.get(b"mpv_set_property\0")?;
        let get_property: Symbol<
            unsafe extern "C" fn(*mut mpv_handle, *const c_char, c_int, *mut c_void) -> c_int,
        > = lib.get(b"mpv_get_property\0")?;
        let command: Symbol<unsafe extern "C" fn(*mut mpv_handle, *const *const c_char) -> c_int> =
            lib.get(b"mpv_command\0")?;
        let command_async: Symbol<
            unsafe extern "C" fn(*mut mpv_handle, u64, *const *const c_char) -> c_int,
        > = lib.get(b"mpv_command_async\0")?;
        let wait_event: Symbol<unsafe extern "C" fn(*mut mpv_handle, c_double) -> *mut mpv_event> =
            lib.get(b"mpv_wait_event\0")?;
        let render_context_create: Symbol<
            unsafe extern "C" fn(
                *mut *mut mpv_render_context,
                *mut mpv_handle,
                *mut mpv_render_param,
            ) -> c_int,
        > = lib.get(b"mpv_render_context_create\0")?;
        let render_context_set_update_callback: Symbol<
            unsafe extern "C" fn(*mut mpv_render_context, Option<MpvRenderUpdateFn>, *mut c_void),
        > = lib.get(b"mpv_render_context_set_update_callback\0")?;
        let render_context_update: Symbol<unsafe extern "C" fn(*mut mpv_render_context) -> u64> =
            lib.get(b"mpv_render_context_update\0")?;
        let render_context_render: Symbol<
            unsafe extern "C" fn(*mut mpv_render_context, *mut mpv_render_param) -> c_int,
        > = lib.get(b"mpv_render_context_render\0")?;
        let render_context_report_swap: Symbol<unsafe extern "C" fn(*mut mpv_render_context)> =
            lib.get(b"mpv_render_context_report_swap\0")?;
        let render_context_free: Symbol<unsafe extern "C" fn(*mut mpv_render_context)> =
            lib.get(b"mpv_render_context_free\0")?;

        Ok(Self {
            create: *create,
            initialize: *initialize,
            terminate_destroy: *terminate_destroy,
            set_option_string: *set_option_string,
            set_property_string: *set_property_string,
            set_property: *set_property,
            get_property: *get_property,
            command: *command,
            command_async: *command_async,
            wait_event: *wait_event,
            render_context_create: *render_context_create,
            render_context_set_update_callback: *render_context_set_update_callback,
            render_context_update: *render_context_update,
            render_context_render: *render_context_render,
            render_context_report_swap: *render_context_report_swap,
            render_context_free: *render_context_free,
            _lib: lib,
        })
    }

    pub unsafe fn get_double(&self, handle: *mut mpv_handle, name: &str) -> Option<f64> {
        let c_name = CString::new(name).ok()?;
        let mut val: c_double = 0.0;
        let rc = (self.get_property)(
            handle,
            c_name.as_ptr(),
            MPV_FORMAT_DOUBLE,
            (&mut val as *mut c_double).cast(),
        );
        if rc == 0 {
            Some(val)
        } else {
            None
        }
    }

    pub unsafe fn get_flag(&self, handle: *mut mpv_handle, name: &str) -> Option<bool> {
        let c_name = CString::new(name).ok()?;
        let mut val: c_int = 0;
        let rc = (self.get_property)(
            handle,
            c_name.as_ptr(),
            MPV_FORMAT_FLAG,
            (&mut val as *mut c_int).cast(),
        );
        if rc == 0 {
            Some(val != 0)
        } else {
            None
        }
    }
}

struct GlProcLoader {
    _egl: Option<Library>,
    _gl: Option<Library>,
    egl_get_proc: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>,
    glx_get_proc: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>,
}

unsafe impl Send for GlProcLoader {}
unsafe impl Sync for GlProcLoader {}

impl GlProcLoader {
    fn get() -> &'static Self {
        static LOADER: OnceLock<GlProcLoader> = OnceLock::new();
        LOADER.get_or_init(|| unsafe {
            let egl = Library::new("libEGL.so.1").or_else(|_| Library::new("libEGL.so")).ok();
            let egl_get_proc = egl.as_ref().and_then(|l| {
                l.get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(b"eglGetProcAddress\0")
                    .ok()
                    .map(|s| *s)
            });

            let gl = Library::new("libGL.so.1").or_else(|_| Library::new("libGL.so")).ok();
            let glx_get_proc = gl.as_ref().and_then(|l| {
                l.get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(
                    b"glXGetProcAddressARB\0",
                )
                .or_else(|_| {
                    l.get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(
                        b"glXGetProcAddress\0",
                    )
                })
                .ok()
                .map(|s| *s)
            });

            GlProcLoader {
                _egl: egl,
                _gl: gl,
                egl_get_proc,
                glx_get_proc,
            }
        })
    }
}

/// Callback passed to `mpv_opengl_init_params.get_proc_address`.
pub unsafe extern "C" fn gl_get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    let loader = GlProcLoader::get();
    if let Some(f) = loader.egl_get_proc {
        let p = f(name);
        if !p.is_null() {
            return p;
        }
    }
    if let Some(f) = loader.glx_get_proc {
        let p = f(name);
        if !p.is_null() {
            return p;
        }
    }
    if let Ok(name_str) = CStr::from_ptr(name).to_str() {
        if let Some(ref gl) = loader._gl {
            if let Ok(sym) = gl.get::<*mut c_void>(format!("{name_str}\0").as_bytes()) {
                return *sym;
            }
        }
    }
    std::ptr::null_mut()
}
