//! Recover from broken X11 EGL vendors before creating terminal sessions.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use gtk4::prelude::*;
use gtk4::{gdk, GLArea, Window};

const FALLBACK_MARKER: &str = "KORTERM_EGL_MESA_FALLBACK";
const VENDOR_DIRS: &str = "__EGL_VENDOR_LIBRARY_DIRS";
const VENDOR_FILES: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
const MESA_MANIFESTS: [&str; 2] = [
    "/etc/glvnd/egl_vendor.d/50_mesa.json",
    "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
];
static FALLBACK_ATTEMPTED: AtomicBool = AtomicBool::new(false);
static EGL_LIBRARY: OnceLock<libloading::Library> = OnceLock::new();

fn owns_fallback_environment(marker: &str, manifest: &str, pid: u32) -> bool {
    MESA_MANIFESTS.contains(&manifest) && marker == format!("{pid}:{manifest}")
}

/// Consume the private exec handoff before GTK or any worker threads start.
///
/// # Safety
/// Call only at single-threaded process startup, before any other code can read the
/// environment concurrently. This function removes the internally injected variables.
pub unsafe fn prepare_gl_fallback() -> Result<(), String> {
    let (Ok(marker), Ok(manifest)) = (std::env::var(FALLBACK_MARKER), std::env::var(VENDOR_FILES))
    else {
        return Ok(());
    };
    if std::env::var_os(VENDOR_DIRS).is_some()
        || !owns_fallback_environment(&marker, &manifest, std::process::id())
    {
        // The marker is private to KorTerm; a stale or foreign one must not reach child shells.
        // The vendor list may be the user's own setting and stays untouched.
        std::env::remove_var(FALLBACK_MARKER);
        return Ok(());
    }
    FALLBACK_ATTEMPTED.store(true, Ordering::Relaxed);
    // libglvnd's __eglLoadVendors uses pthread_once. Force vendor loading while the
    // override is present, and retain libEGL so that later GTK initialization uses
    // that same cached list. No display/context initialization or GTK threads here.
    let result = (|| {
        let library = unsafe { libloading::Library::new("libEGL.so.1") }
            .map_err(|error| error.to_string())?;
        let get_display = unsafe {
            library.get::<unsafe extern "C" fn(*mut std::ffi::c_void) -> *mut std::ffi::c_void>(
                b"eglGetDisplay\0",
            )
        }
        .map_err(|error| error.to_string())?;
        // Even a failed display lookup loads the vendor list; normal GTK probing
        // remains responsible for reporting whether the GL context actually works.
        unsafe { get_display(std::ptr::null_mut()) };
        let _ = EGL_LIBRARY.set(library);
        Ok(())
    })();
    std::env::remove_var(VENDOR_FILES);
    std::env::remove_var(FALLBACK_MARKER);
    result
}

fn fallback_allowed(x11: bool, attempted: bool, dirs_set: bool, files_set: bool) -> bool {
    x11 && !attempted && !dirs_set && !files_set
}

/// Check before publishing our application name: exec must not interrupt forwarded calls.
/// If an owner disappears afterwards, GTK can still start normally without this optional
/// fallback probe. A competing new owner is resolved by normal GApplication registration.
pub(crate) fn ensure_gl_backend(app_id: &str, quit_requested: bool) {
    if quit_requested {
        return;
    }
    let Some(display) = gdk::Display::default() else {
        return;
    };
    if !fallback_allowed(
        matches!(display.backend(), gdk::Backend::X11),
        FALLBACK_ATTEMPTED.load(Ordering::Relaxed) || std::env::var_os(FALLBACK_MARKER).is_some(),
        std::env::var_os(VENDOR_DIRS).is_some(),
        std::env::var_os(VENDOR_FILES).is_some(),
    ) {
        return;
    }
    if existing_instance_or_unknown(app_id) {
        return;
    }
    if let Err(error) = probe() {
        eprintln!("korterm: X11 OpenGL 3.3 probe failed: {error}");
    } else {
        return;
    }

    // Use the distribution's ICD manifest instead of guessing architecture-specific library
    // paths or writing a vendor manifest into the user's configuration directory.
    let Some(manifest) = MESA_MANIFESTS
        .into_iter()
        .find(|path| Path::new(path).is_file())
    else {
        eprintln!("korterm: Mesa EGL manifest unavailable; keeping the original GL backend");
        return;
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            eprintln!("korterm: cannot locate executable for Mesa EGL fallback: {error}");
            return;
        }
    };
    eprintln!("korterm: retrying with Mesa EGL ({manifest})");
    // Replace rather than spawn: preserve PID, exit status and supervision, and never leave
    // two application processes competing for the primary-instance registration.
    let error = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(VENDOR_FILES, manifest)
        .env(
            FALLBACK_MARKER,
            format!("{}:{manifest}", std::process::id()),
        )
        .exec();
    eprintln!("korterm: cannot restart with Mesa EGL: {error}");
}

fn existing_instance_or_unknown(app_id: &str) -> bool {
    use gtk4::{gio, glib};

    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
        // Without a session bus GApplication starts locally rather than forwarding.
        return false;
    };
    let result = bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(app_id,).to_variant()),
        Some(glib::VariantTy::new("(b)").expect("boolean tuple signature")),
        gio::DBusCallFlags::NONE,
        2000,
        None::<&gio::Cancellable>,
    );
    match result {
        Ok(reply) => reply.get::<(bool,)>().map(|(owned,)| owned).unwrap_or(true),
        Err(error) => {
            // Do not risk probing a forwarding invocation when ownership is unknown.
            eprintln!(
                "korterm: skipping optional GL probe: cannot query application owner: {error}"
            );
            true
        }
    }
}

fn probe() -> Result<(), String> {
    let area = GLArea::new();
    area.set_use_es(false);
    area.set_required_version(3, 3);
    area.set_auto_render(false);
    // A standalone, unrooted GLArea cannot reliably realize. Realize its toplevel first,
    // without presenting/mapping a window, so the probe has a real native GDK surface.
    let window = Window::new();
    window.set_child(Some(&area));
    WidgetExt::realize(&window);
    area.realize();
    let result = bind_context(&area);
    gdk::GLContext::clear_current();
    window.destroy();
    result
}

/// Makes the area's desktop GL context current and validates it before issuing GL calls.
pub(crate) fn bind_context(area: &GLArea) -> Result<(), String> {
    area.make_current();
    if let Some(error) = area.error() {
        return Err(error.to_string());
    }
    let context = area.context().ok_or("GLArea did not create a GL context")?;
    if gdk::GLContext::current().as_ref() != Some(&context) {
        return Err("could not make the terminal GL context current".into());
    }
    if context.is_legacy() || context.uses_es() || context.version() < (3, 3) {
        return Err("driver did not provide desktop OpenGL 3.3 core".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_handoff_is_bound_to_process_and_system_manifest() {
        let manifest = MESA_MANIFESTS[0];
        assert!(owns_fallback_environment(
            &format!("42:{manifest}"),
            manifest,
            42
        ));
        assert!(!owns_fallback_environment(
            &format!("42:{manifest}"),
            manifest,
            43
        ));
        assert!(!owns_fallback_environment("1", manifest, 42));
        assert!(!owns_fallback_environment(
            "42:/tmp/vendor.json",
            "/tmp/vendor.json",
            42
        ));
        assert!(!owns_fallback_environment(
            &format!("42:{manifest}"),
            MESA_MANIFESTS[1],
            42
        ));
    }

    #[test]
    fn mesa_fallback_only_for_unconfigured_fresh_x11_launch() {
        for x11 in [false, true] {
            for attempted in [false, true] {
                for dirs in [false, true] {
                    for files in [false, true] {
                        assert_eq!(
                            fallback_allowed(x11, attempted, dirs, files),
                            x11 && !attempted && !dirs && !files,
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires GTK display; run individually on the test VM"]
    fn gtk_gl_probe_has_a_native_surface() {
        gtk4::init().expect("GTK display");
        probe().expect("desktop OpenGL 3.3 core context");
    }
}
