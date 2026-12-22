//! X11 desktop support: a window is given the desktop the user is on before it is shown, and
//! the desktop a window lives on can be read. Elsewhere, and when libX11 is missing, these do
//! nothing.

use std::ffi::{c_char, c_int, c_long, c_ulong, c_void, CString};
use std::sync::OnceLock;

use gdk4_x11::prelude::*;
use gtk4::prelude::*;
use libloading::Library;

type XDisplay = c_void;
type XAtom = c_ulong;
type XWindow = c_ulong;

const CARDINAL: XAtom = 6;
const PROP_MODE_REPLACE: c_int = 0;
const FORMAT_32: c_int = 32;
const CLIENT_MESSAGE: c_int = 33;
/// The event masks the window manager listens on for client messages sent to the root window.
const SUBSTRUCTURE_REDIRECT_AND_NOTIFY: c_long = (1 << 19) | (1 << 20);
/// Source indication of a client message from a pager or a tool, not an application.
const SOURCE_PAGER: c_long = 2;

/// `XClientMessageEvent`, laid out the way Xlib reads it inside `XEvent`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ClientMessage {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut XDisplay,
    window: XWindow,
    message_type: XAtom,
    format: c_int,
    data: [c_long; 5],
}

/// Full `XEvent` union padded to `long pad[24]` so `XSendEvent` receives a full C `XEvent`.
#[repr(C)]
union XEvent {
    client: ClientMessage,
    pad: [c_long; 24],
}

/// The Xlib functions this module calls, loaded from the already-present libX11.
struct Xlib {
    _library: Library,
    intern_atom: unsafe extern "C" fn(*mut XDisplay, *const c_char, c_int) -> XAtom,
    change_property: unsafe extern "C" fn(
        *mut XDisplay,
        XWindow,
        XAtom,
        XAtom,
        c_int,
        c_int,
        *const u8,
        c_int,
    ) -> c_int,
    flush: unsafe extern "C" fn(*mut XDisplay) -> c_int,
    get_window_property: unsafe extern "C" fn(
        *mut XDisplay,
        XWindow,
        XAtom,
        c_long,
        c_long,
        c_int,
        XAtom,
        *mut XAtom,
        *mut c_int,
        *mut c_ulong,
        *mut c_ulong,
        *mut *mut u8,
    ) -> c_int,
    free: unsafe extern "C" fn(*mut c_void) -> c_int,
    send_event: unsafe extern "C" fn(*mut XDisplay, XWindow, c_int, c_long, *mut c_void) -> c_int,
}

fn xlib() -> Option<&'static Xlib> {
    static XLIB: OnceLock<Option<Xlib>> = OnceLock::new();
    XLIB.get_or_init(|| load_xlib().ok()).as_ref()
}

fn load_xlib() -> Result<Xlib, libloading::Error> {
    // SAFETY: libX11 is already mapped by GDK's X11 backend, so this only adds a reference.
    let library = unsafe { Library::new("libX11.so.6")? };
    // SAFETY: each symbol is looked up by its documented name and its signature matches Xlib.
    // The fn pointers are copied out while `library` is alive, and `library` is stored in the
    // struct, so they stay valid for the whole process.
    let (intern_atom, change_property, flush, get_window_property, free, send_event) = unsafe {
        (
            *library.get(b"XInternAtom\0")?,
            *library.get(b"XChangeProperty\0")?,
            *library.get(b"XFlush\0")?,
            *library.get(b"XGetWindowProperty\0")?,
            *library.get(b"XFree\0")?,
            *library.get(b"XSendEvent\0")?,
        )
    };
    Ok(Xlib {
        _library: library,
        intern_atom,
        change_property,
        flush,
        get_window_property,
        free,
        send_event,
    })
}

/// Runs `f` with the display, the root window and the X window of `window`. Does nothing when
/// the window is not on X11 or has no X window yet.
fn with_x11(window: &gtk4::Window, f: impl FnOnce(&Xlib, *mut XDisplay, XWindow, XWindow)) {
    let Some(xlib) = xlib() else {
        return;
    };
    let Some(surface) = window.surface() else {
        return;
    };
    if surface.is_destroyed() {
        return;
    }
    let Ok(x11_surface) = surface.downcast::<gdk4_x11::X11Surface>() else {
        return;
    };
    let Ok(x11_display) = x11_surface.display().downcast::<gdk4_x11::X11Display>() else {
        return;
    };
    // SAFETY: `xdisplay()` is the connection GDK uses for this display. It stays open for as long
    // as the GTK main loop runs, and `f` runs on that loop's thread.
    let connection = unsafe { x11_display.xdisplay() as *mut XDisplay };
    let root = x11_display.xrootwindow();
    let xid = x11_surface.xid();
    if connection.is_null() || root == 0 || xid == 0 {
        return;
    }
    x11_display.error_trap_push();
    f(xlib, connection, root, xid);
    x11_display.error_trap_pop_ignored();
}

/// The atom called `name`.
///
/// # Safety
/// `connection` must be a live Xlib display.
unsafe fn intern(xlib: &Xlib, connection: *mut XDisplay, name: &str) -> XAtom {
    let name = CString::new(name).expect("atom names contain no NUL bytes");
    (xlib.intern_atom)(connection, name.as_ptr(), 0)
}

/// Reads one 32-bit cardinal from property `property` of `window`, if it has one.
///
/// # Safety
/// `connection` must be a live Xlib display and `window` a window on it.
unsafe fn read_cardinal(
    xlib: &Xlib,
    connection: *mut XDisplay,
    window: XWindow,
    property: XAtom,
) -> Option<c_long> {
    let mut actual_type: XAtom = 0;
    let mut actual_format: c_int = 0;
    let mut count: c_ulong = 0;
    let mut after: c_ulong = 0;
    let mut data: *mut u8 = std::ptr::null_mut();
    let status = (xlib.get_window_property)(
        connection,
        window,
        property,
        0,
        1,
        0,
        CARDINAL,
        &mut actual_type,
        &mut actual_format,
        &mut count,
        &mut after,
        &mut data,
    );
    let value = if status == 0
        && actual_type == CARDINAL
        && actual_format == FORMAT_32
        && count > 0
        && !data.is_null()
    {
        // Format 32 properties hold one C `long` per item.
        Some(*(data as *const c_long))
    } else {
        None
    };
    if !data.is_null() {
        (xlib.free)(data.cast());
    }
    value
}

/// The desktop that is current now, or `None` when it cannot be read.
pub fn current_desktop(window: &gtk4::Window) -> Option<c_long> {
    let mut desktop = None;
    with_x11(window, |xlib, connection, root, _window_id| unsafe {
        let property = intern(xlib, connection, "_NET_CURRENT_DESKTOP");
        desktop = read_cardinal(xlib, connection, root, property);
    });
    desktop
}

/// The desktop `window` lives on, or `None` when it has none (or cannot be read). A window on
/// every desktop reports the all-desktops value, which is not a desktop number.
pub fn window_desktop(window: &gtk4::Window) -> Option<c_long> {
    let mut desktop = None;
    with_x11(window, |xlib, connection, _root, window_id| unsafe {
        let property = intern(xlib, connection, "_NET_WM_DESKTOP");
        desktop = read_cardinal(xlib, connection, window_id, property);
    });
    desktop.filter(|value| (0..0xFFFF_FFFF).contains(value))
}

/// Whether `window` is on the desktop the user is on. A window that has no desktop, or whose
/// desktop cannot be read, counts as being there.
pub fn on_current_desktop(window: &gtk4::Window) -> bool {
    match (window_desktop(window), current_desktop(window)) {
        (Some(on), Some(current)) => on == current,
        _ => true,
    }
}

/// Asks the window manager to move `window` to the desktop that is current now. Unlike changing
/// the property, this works on a window that is already mapped. Activating a window on another
/// desktop would make the window manager switch to that desktop, so the window is moved first.
pub fn move_to_current_desktop(window: &gtk4::Window) {
    let Some(desktop) = current_desktop(window) else {
        return;
    };
    with_x11(window, |xlib, connection, root, window_id| unsafe {
        let mut event = XEvent { pad: [0; 24] };
        event.client = ClientMessage {
            kind: CLIENT_MESSAGE,
            serial: 0,
            send_event: 1,
            display: connection,
            window: window_id,
            message_type: intern(xlib, connection, "_NET_WM_DESKTOP"),
            format: FORMAT_32,
            data: [desktop, SOURCE_PAGER, 0, 0, 0],
        };
        (xlib.send_event)(
            connection,
            root,
            0,
            SUBSTRUCTURE_REDIRECT_AND_NOTIFY,
            (&mut event as *mut XEvent).cast(),
        );
        (xlib.flush)(connection);
    });
}

/// Gives `window` the desktop that is current now. The window manager reads this property when
/// it maps the window, so the window shows up where the user is, rather than on the desktop it
/// was last on. Call it before showing the window.
pub fn assign_current_desktop(window: &gtk4::Window) {
    let Some(desktop) = current_desktop(window) else {
        return;
    };
    with_x11(window, |xlib, connection, _root, window_id| unsafe {
        let property = intern(xlib, connection, "_NET_WM_DESKTOP");
        (xlib.change_property)(
            connection,
            window_id,
            property,
            CARDINAL,
            FORMAT_32,
            PROP_MODE_REPLACE,
            (&desktop as *const c_long).cast(),
            1,
        );
        (xlib.flush)(connection);
    });
}
