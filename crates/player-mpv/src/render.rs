//! mpv render API over OpenGL (ADR-0002 rules 3 to 5).
//!
//! No GTK here: the surface (`src-tauri`) owns the GL context and calls
//! `create_renderer`, `render` and drops the renderer with that context current.
//! libmpv2's `RenderContext<'a>` borrows the `Mpv` that lives on the `mpv`
//! thread, hence the raw `libmpv2_sys` calls.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::mpsc;

use libmpv2::Mpv;
use libmpv2_sys::{
    mpv_handle, mpv_opengl_fbo, mpv_opengl_init_params, mpv_render_context, mpv_render_param,
    mpv_render_param_type, mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE as API_TYPE,
    mpv_render_param_type_MPV_RENDER_PARAM_FLIP_Y as FLIP_Y,
    mpv_render_param_type_MPV_RENDER_PARAM_INVALID as END,
    mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_FBO as OPENGL_FBO,
    mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_INIT_PARAMS as OPENGL_INIT_PARAMS,
    mpv_render_param_type_MPV_RENDER_PARAM_WL_DISPLAY as WL_DISPLAY,
    mpv_render_param_type_MPV_RENDER_PARAM_X11_DISPLAY as X11_DISPLAY,
};

use crate::engine::{Msg, VideoSignal};
use crate::{RenderError, StartError};

const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;

/// A second client handle on the engine's mpv core, used only to create the
/// render context. mpv requires the render context to be freed before the core
/// is destroyed, and the core lives as long as one handle does: owning this
/// handle keeps that order whichever of the engine and the renderer goes first.
pub(crate) struct RenderClient(NonNull<mpv_handle>);

// SAFETY: an `mpv_handle` may be used from any thread; this one is only used
// to create a render context and to be destroyed.
unsafe impl Send for RenderClient {}
unsafe impl Sync for RenderClient {}

impl RenderClient {
    /// Called on the `mpv` thread, like every client API call.
    pub(crate) fn create(mpv: &Mpv) -> Result<Self, StartError> {
        // SAFETY: `mpv.ctx` is a live, initialised handle.
        let raw = unsafe { libmpv2_sys::mpv_create_client(mpv.ctx.as_ptr(), c"render".as_ptr()) };
        NonNull::new(raw)
            .map(Self)
            .ok_or_else(|| StartError::Init("client de rendu".into()))
    }
}

impl Drop for RenderClient {
    fn drop(&mut self) {
        // Detaches this handle. If it is the last one (engine already gone),
        // this also shuts the core down.
        // SAFETY: the handle is live and nothing else uses it any more.
        unsafe { libmpv2_sys::mpv_destroy(self.0.as_ptr()) }
    }
}

/// The display the GL context belongs to. Given to mpv for hardware decoding
/// interop (VAAPI zero-copy, ADR-0002 rule 5).
#[derive(Debug, Clone, Copy)]
pub enum NativeDisplay {
    /// `struct wl_display *`.
    Wayland(*mut c_void),
    /// Xlib `Display *`.
    X11(*mut c_void),
    /// Unknown backend: mpv renders, without hardware decoding interop.
    Other,
}

/// Right to draw the engine's video, handed to the video surface.
///
/// While it exists and no renderer is ready, `PlayerCommand::Load` is deferred
/// by the engine: the render context must exist before `loadfile` (ADR-0002
/// rule 3). Dropping it releases a deferred load, which then plays without
/// video.
pub struct VideoOutput {
    client: Arc<RenderClient>,
    tx: mpsc::Sender<Msg>,
}

impl VideoOutput {
    pub(crate) fn new(client: Arc<RenderClient>, tx: mpsc::Sender<Msg>) -> Self {
        let _ = tx.send(Msg::Video(VideoSignal::OutputTaken));
        Self { client, tx }
    }

    /// Creates the render context and releases a deferred load.
    ///
    /// `on_update` is called by mpv's threads when a frame should be drawn: it
    /// must only ask the GL thread to redraw, never call mpv (ADR-0002 rule 4).
    ///
    /// # Safety
    ///
    /// The GL context the video will be drawn with must be current on the
    /// calling thread, and stay the one used by `render` and by the drop of the
    /// returned renderer. A display pointer must be the live display of that
    /// context.
    pub unsafe fn create_renderer<F>(
        &self,
        display: NativeDisplay,
        on_update: F,
    ) -> Result<VideoRenderer, RenderError>
    where
        F: Fn() + Send + 'static,
    {
        let loader = Box::new(GlLoader::new(matches!(display, NativeDisplay::X11(_))));
        let mut init = mpv_opengl_init_params {
            get_proc_address: Some(get_proc_address),
            get_proc_address_ctx: ptr::from_ref::<GlLoader>(&loader).cast_mut().cast(),
        };
        let mut params = vec![
            param(
                API_TYPE,
                libmpv2_sys::MPV_RENDER_API_TYPE_OPENGL
                    .as_ptr()
                    .cast_mut()
                    .cast(),
            ),
            param(OPENGL_INIT_PARAMS, ptr::from_mut(&mut init).cast()),
        ];
        match display {
            NativeDisplay::Wayland(wl) if !wl.is_null() => params.push(param(WL_DISPLAY, wl)),
            NativeDisplay::X11(x11) if !x11.is_null() => params.push(param(X11_DISPLAY, x11)),
            _ => {}
        }
        params.push(param(END, ptr::null_mut()));

        let mut raw: *mut mpv_render_context = ptr::null_mut();
        // SAFETY: the parameter array is terminated and every pointer in it is
        // valid for the call; the GL context is current (caller contract).
        let code = unsafe {
            libmpv2_sys::mpv_render_context_create(
                &mut raw,
                self.client.0.as_ptr(),
                params.as_mut_ptr(),
            )
        };
        let ctx = match NonNull::new(raw) {
            Some(ctx) if code >= 0 => ctx,
            _ => return Err(RenderError(libmpv2::Error::Raw(code).to_string())),
        };

        let callback: *mut Callback = Box::into_raw(Box::new(Box::new(on_update)));
        // SAFETY: `ctx` is live; `callback` stays allocated until the drop of
        // the renderer, which unregisters it first.
        unsafe {
            libmpv2_sys::mpv_render_context_set_update_callback(
                ctx.as_ptr(),
                Some(on_update_trampoline),
                callback.cast(),
            );
        }
        let _ = self.tx.send(Msg::Video(VideoSignal::RendererReady));
        Ok(VideoRenderer {
            ctx,
            callback,
            loader,
            tx: self.tx.clone(),
            _client: self.client.clone(),
        })
    }
}

impl Drop for VideoOutput {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Video(VideoSignal::OutputDropped));
    }
}

type Callback = Box<dyn Fn() + Send>;

/// The mpv render context. Not `Send`: it lives on the GL thread.
pub struct VideoRenderer {
    ctx: NonNull<mpv_render_context>,
    callback: *mut Callback,
    loader: Box<GlLoader>,
    tx: mpsc::Sender<Msg>,
    // Last field: dropped after the render context is freed.
    _client: Arc<RenderClient>,
}

impl VideoRenderer {
    /// Draws the current frame into the framebuffer bound on the GL context,
    /// queried on every call (ADR-0002 rule 5). `width` and `height` are in
    /// device pixels.
    ///
    /// # Safety
    ///
    /// The GL context of `create_renderer` must be current.
    pub unsafe fn render(&self, width: i32, height: i32) -> Result<(), RenderError> {
        let mut fbo = mpv_opengl_fbo {
            fbo: self.loader.framebuffer_binding(),
            w: width,
            h: height,
            internal_format: 0,
        };
        // OpenGL's origin is bottom-left, video rows start at the top.
        let mut flip: c_int = 1;
        let mut params = [
            param(OPENGL_FBO, ptr::from_mut(&mut fbo).cast()),
            param(FLIP_Y, ptr::from_mut(&mut flip).cast()),
            param(END, ptr::null_mut()),
        ];
        // SAFETY: live context, terminated parameter array, GL context current.
        let code = unsafe {
            let code =
                libmpv2_sys::mpv_render_context_render(self.ctx.as_ptr(), params.as_mut_ptr());
            libmpv2_sys::mpv_render_context_report_swap(self.ctx.as_ptr());
            code
        };
        if code < 0 {
            return Err(RenderError(libmpv2::Error::Raw(code).to_string()));
        }
        Ok(())
    }
}

impl Drop for VideoRenderer {
    /// Must run with the GL context current (see `create_renderer`).
    fn drop(&mut self) {
        // SAFETY: the context is live. mpv calls the update callback under the
        // lock taken to replace it, so once unregistered no call is in flight
        // and the closure can be freed before the context.
        unsafe {
            libmpv2_sys::mpv_render_context_set_update_callback(
                self.ctx.as_ptr(),
                None,
                ptr::null_mut(),
            );
            drop(Box::from_raw(self.callback));
            libmpv2_sys::mpv_render_context_free(self.ctx.as_ptr());
        }
        let _ = self.tx.send(Msg::Video(VideoSignal::RendererDropped));
    }
}

unsafe extern "C" fn on_update_trampoline(ctx: *mut c_void) {
    // SAFETY: `ctx` is the `Callback` registered with this trampoline, freed
    // only after being unregistered.
    let callback = unsafe { &*ctx.cast::<Callback>() };
    // Unwinding into mpv's C thread would abort the whole process.
    let _ = catch_unwind(AssertUnwindSafe(callback));
}

fn param(type_: mpv_render_param_type, data: *mut c_void) -> mpv_render_param {
    mpv_render_param { type_, data }
}

type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type GlGetIntegerv = unsafe extern "C" fn(u32, *mut i32);

/// Resolves GL functions for mpv through the loader of the GDK backend:
/// `eglGetProcAddress` (Wayland) or `glXGetProcAddressARB` (X11), the other one
/// next, then `dlsym` (ADR-0002 rule 5).
struct GlLoader {
    loaders: [Option<GetProcAddress>; 2],
    get_integerv: Option<GlGetIntegerv>,
}

impl GlLoader {
    /// Needs the GL context current, for `glGetIntegerv`.
    fn new(prefer_glx: bool) -> Self {
        // SAFETY: well-known entry points with the `GetProcAddress` signature.
        let (egl, glx) = unsafe {
            (
                library_symbol(c"libEGL.so.1", c"eglGetProcAddress"),
                library_symbol(c"libGL.so.1", c"glXGetProcAddressARB"),
            )
        };
        let mut loader = Self {
            loaders: if prefer_glx { [glx, egl] } else { [egl, glx] },
            get_integerv: None,
        };
        let address = loader.resolve(c"glGetIntegerv");
        // SAFETY: `glGetIntegerv` has this signature; a null pointer is `None`.
        loader.get_integerv =
            unsafe { std::mem::transmute::<*mut c_void, Option<GlGetIntegerv>>(address) };
        loader
    }

    fn resolve(&self, name: &CStr) -> *mut c_void {
        for get in self.loaders.iter().flatten() {
            // SAFETY: `name` is a valid C string.
            let address = unsafe { get(name.as_ptr()) };
            if !address.is_null() {
                return address;
            }
        }
        // SAFETY: as above.
        unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) }
    }

    /// The framebuffer GTK bound for this draw (not always 0 in a `GtkGLArea`).
    fn framebuffer_binding(&self) -> i32 {
        let mut fbo = 0;
        if let Some(get_integerv) = self.get_integerv {
            // SAFETY: resolved `glGetIntegerv`, GL context current (callers).
            unsafe { get_integerv(GL_FRAMEBUFFER_BINDING, &mut fbo) };
        }
        fbo
    }
}

/// `dlopen` without `dlclose`: GL libraries stay loaded for the process.
unsafe fn library_symbol(library: &CStr, symbol: &CStr) -> Option<GetProcAddress> {
    // SAFETY: valid C strings; a null handle or symbol is handled.
    unsafe {
        let handle = libc::dlopen(library.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if handle.is_null() {
            return None;
        }
        let address = libc::dlsym(handle, symbol.as_ptr());
        std::mem::transmute::<*mut c_void, Option<GetProcAddress>>(address)
    }
}

unsafe extern "C" fn get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `ctx` is the boxed `GlLoader` owned by the renderer being
    // created; `name` is a C string from mpv.
    unsafe { (*ctx.cast::<GlLoader>()).resolve(CStr::from_ptr(name)) }
}
