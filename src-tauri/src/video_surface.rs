//! Video surface, plan A of ADR-0002: `GtkOverlay { GtkGLArea, WebKitWebView }`.
//!
//! The GL area is drawn by mpv's render API (`player_mpv::VideoRenderer`); the
//! transparent webview above it keeps the keyboard and the mouse. Everything
//! here runs on the GTK main thread, which never calls mpv's client API.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use player_mpv::{NativeDisplay, VideoOutput, VideoRenderer};
use tauri::{Runtime, WebviewWindow};
use tokio::sync::Notify;
use webkit2gtk::WebViewExt;

/// Rebuilds the window content as overlay. On failure the window keeps
/// Tauri's layout and `output` is dropped: a deferred load then plays
/// without video. The same goes for any later failure to get a renderer
/// (`video_area`): while `output` lives, the engine holds every `Load` back.
pub fn install<R: Runtime>(window: &WebviewWindow<R>, output: VideoOutput) {
    if let Err(e) = try_install(window, output) {
        eprintln!("surface vidéo indisponible : {e}");
    }
}

fn try_install<R: Runtime>(window: &WebviewWindow<R>, output: VideoOutput) -> Result<(), String> {
    let gtk_window = window.gtk_window().map_err(|e| e.to_string())?;
    let vbox = window.default_vbox().map_err(|e| e.to_string())?;
    let webview = vbox
        .children()
        .into_iter()
        .find_map(|child| child.downcast::<webkit2gtk::WebView>().ok())
        .ok_or("webview introuvable dans la fenêtre")?;

    vbox.remove(&webview);
    // ADR-0002 rule 7: only what the page paints hides the video.
    webview.set_background_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
    let area = video_area(output);
    vbox.pack_start(&compose_overlay(&area, &webview), true, true, 0);
    toggle_fullscreen_on_f11(&gtk_window);

    gtk_window.show_all();
    webview.grab_focus();
    Ok(())
}

/// The only place that knows the composition plan (plan B would be a
/// `GtkStack` here, see ADR-0002).
fn compose_overlay(area: &gtk::GLArea, webview: &webkit2gtk::WebView) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.add(area);
    overlay.add_overlay(webview);
    // The webview receives keyboard and mouse, the video never does.
    overlay.set_overlay_pass_through(webview, false);
    overlay
}

fn video_area(output: VideoOutput) -> gtk::GLArea {
    let area = gtk::GLArea::new();
    area.set_has_depth_buffer(false);
    area.set_has_stencil_buffer(false);
    area.set_auto_render(false);
    area.set_required_version(3, 2);
    area.set_hexpand(true);
    area.set_vexpand(true);

    let renderer: Rc<RefCell<Option<VideoRenderer>>> = Rc::default();
    // Dropped as soon as no renderer can come from it any more.
    let output = Rc::new(RefCell::new(Some(output)));
    // mpv's update callback only wakes this up; bursts collapse into one
    // permit (ADR-0002 rule 4).
    let redraw = Arc::new(Notify::new());
    {
        let area = area.downgrade();
        let redraw = redraw.clone();
        glib::MainContext::default().spawn_local(async move {
            loop {
                redraw.notified().await;
                match area.upgrade() {
                    Some(area) => area.queue_render(),
                    None => return,
                }
            }
        });
    }

    {
        let renderer = renderer.clone();
        let output = output.clone();
        area.connect_realize(move |area| {
            area.make_current();
            if let Some(e) = area.error() {
                eprintln!("contexte GL de la surface vidéo : {e}");
                output.borrow_mut().take();
                return;
            }
            let redraw = redraw.clone();
            let created = match output.borrow().as_ref() {
                // SAFETY: the GL context of `area` was just made current; the
                // display pointer comes from the live default GDK display.
                Some(output) => unsafe {
                    output.create_renderer(native_display(), move || redraw.notify_one())
                },
                None => return,
            };
            match created {
                Ok(created) => *renderer.borrow_mut() = Some(created),
                Err(e) => {
                    eprintln!("{e}");
                    output.borrow_mut().take();
                }
            }
        });
    }
    {
        let renderer = renderer.clone();
        area.connect_unrealize(move |area| {
            // The render context is freed with the GL context current.
            area.make_current();
            renderer.borrow_mut().take();
            // This layout never realizes the area twice (unrealize means the
            // window is going away): without the output too, a later `Load`
            // would wait for a renderer that never comes.
            output.borrow_mut().take();
        });
    }
    area.connect_render(move |area, _| {
        if let Some(renderer) = renderer.borrow().as_ref() {
            let scale = area.scale_factor();
            let (width, height) = (
                area.allocated_width() * scale,
                area.allocated_height() * scale,
            );
            // SAFETY: GTK makes the area's GL context current before `render`.
            if let Err(e) = unsafe { renderer.render(width, height) } {
                eprintln!("{e}");
            }
        }
        glib::Propagation::Stop
    });
    area
}

/// The display mpv needs for hardware decoding interop, asked only of the
/// active backend (asking the Wayland one under X11 logs a `Gdk-CRITICAL`).
fn native_display() -> NativeDisplay {
    let Some(display) = gdk::Display::default() else {
        return NativeDisplay::Other;
    };
    let raw: *mut gdk::ffi::GdkDisplay = glib::translate::ToGlibPtr::to_glib_none(&display).0;
    match display.type_().name() {
        // SAFETY: `raw` is a live display of the matching backend type.
        "GdkWaylandDisplay" => NativeDisplay::Wayland(unsafe {
            gdk_wayland_sys::gdk_wayland_display_get_wl_display(raw.cast())
        }),
        "GdkX11Display" => NativeDisplay::X11(unsafe {
            gdk_x11_sys::gdk_x11_display_get_xdisplay(raw.cast()).cast()
        }),
        _ => NativeDisplay::Other,
    }
}

/// F11 toggles fullscreen whatever has the focus; every other key goes on to
/// the webview.
fn toggle_fullscreen_on_f11(window: &gtk::ApplicationWindow) {
    window.connect_key_press_event(|window, event| {
        if event.keyval() != gdk::keys::constants::F11 {
            return glib::Propagation::Proceed;
        }
        let fullscreen = window
            .window()
            .is_some_and(|w| w.state().contains(gdk::WindowState::FULLSCREEN));
        if fullscreen {
            window.unfullscreen();
        } else {
            window.fullscreen();
        }
        glib::Propagation::Stop
    });
}
