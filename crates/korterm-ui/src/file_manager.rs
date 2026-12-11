//! The file manager the system would open an `sftp://` address with.
//!
//! Most file managers are registered as the handler of directories (`inode/directory`), and only
//! some of them, as that of `sftp://` links: Nemo is the first kind, so asking for the link's
//! handler alone finds nothing on Cinnamon. The two are tried in turn.

use gtk4::gio::{self, prelude::*};

/// The application that handles `sftp://` links, else the one that handles directories.
pub fn system_default() -> Option<gio::AppInfo> {
    gio::AppInfo::default_for_uri_scheme("sftp")
        .or_else(|| gio::AppInfo::default_for_type("inode/directory", false))
}

/// What to tell the user about it, for the settings window.
pub fn describe() -> String {
    match system_default() {
        Some(app) if crate::i18n::is_russian() => format!(
            "Система открывает ссылки sftp:// с помощью {}.",
            app.display_name()
        ),
        Some(app) => format!(
            "The system opens sftp:// links with {}.",
            app.display_name()
        ),
        None => crate::i18n::text(
            "No file manager is registered with the system: choose one above.",
            "В системе не зарегистрирован файловый менеджер: выберите его выше.",
        )
        .to_string(),
    }
}

/// Opens `uri` with the system's file manager.
pub fn open(uri: &str, context: Option<&impl IsA<gio::AppLaunchContext>>) -> Result<(), String> {
    let app = system_default().ok_or_else(|| {
        crate::i18n::text(
            "no file manager is registered with the system",
            "в системе не зарегистрирован файловый менеджер",
        )
        .to_string()
    })?;
    app.launch_uris(&[uri], context).map_err(|err| {
        if crate::i18n::is_russian() {
            format!("{} не смог открыть {uri}: {err}", app.display_name())
        } else {
            format!("{} could not open {uri}: {err}", app.display_name())
        }
    })
}
