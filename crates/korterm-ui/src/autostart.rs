//! XDG autostart desktop entry management backed by `kor_desktop::autostart`.

use std::io;

use kor_core::AppIdentity;
use kor_desktop::autostart::AutostartOptions;

use crate::settings::Settings;

fn identity() -> AppIdentity {
    AppIdentity::new(
        crate::APP_ID,
        "korterm",
        "KorTerm",
        "Terminal emulator with GPU rendering, profiles and themes",
    )
}

fn options(settings: &Settings) -> AutostartOptions {
    let extra_args = if settings.autostart_hidden {
        vec!["--hidden".into()]
    } else {
        Vec::new()
    };
    AutostartOptions {
        enabled: settings.autostart,
        extra_args,
    }
}

/// Synchronizes the XDG autostart entry with the saved settings.
pub(crate) fn sync(settings: &Settings) -> io::Result<()> {
    kor_desktop::autostart::sync(&identity(), &options(settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn options_and_sync_at_match_korterm_desktop_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.autostart = true;
        settings.autostart_hidden = true;
        kor_desktop::autostart::sync_at(
            dir.path(),
            &identity(),
            Path::new("/usr/bin/korterm"),
            &options(&settings),
        )
        .unwrap();

        let entry = fs::read_to_string(dir.path().join("me.r4ven.KorTerm.desktop")).unwrap();
        assert!(entry.contains("Name=KorTerm\n"));
        assert!(entry.contains("Icon=me.r4ven.KorTerm\n"));
        assert!(entry.contains("Exec=\"/usr/bin/korterm\" \"--hidden\"\n"));
    }
}
