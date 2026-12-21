use gtk4::glib::object::ObjectType;
use gtk4::prelude::*;
use gtk4::{gdk, glib};

pub(crate) fn set_desktop_app_id(window: &gtk4::ApplicationWindow) {
    let Some(surface) = window.surface() else {
        return;
    };
    let Some(wayland_toplevel) = glib::Type::from_name("GdkWaylandToplevel") else {
        return;
    };
    if !surface.type_().is_a(wayland_toplevel) {
        return;
    }

    // Resolve the public Wayland API from the loaded GTK library so builds without
    // the Wayland backend can still run on X11.
    let gtk = libloading::os::unix::Library::this();
    type SetAppId = unsafe extern "C" fn(*mut gdk::ffi::GdkToplevel, *const libc::c_char);
    // SAFETY: the symbol has the public GDK signature above. The live surface was
    // checked to be a GdkWaylandToplevel, and GDK consumes the string during this call.
    unsafe {
        if let Ok(set_app_id) = gtk.get::<SetAppId>(b"gdk_wayland_toplevel_set_application_id\0") {
            let app_id = glib::GString::from(crate::APP_ID);
            set_app_id(surface.as_ptr().cast(), app_id.as_ptr());
        }
    }
}
