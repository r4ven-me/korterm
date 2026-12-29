//! Wayland desktop app-id helper backed by `kor_desktop::wayland`.

pub(crate) fn set_desktop_app_id(window: &gtk4::ApplicationWindow) {
    kor_desktop::wayland::set_desktop_app_id(window, crate::APP_ID);
}
