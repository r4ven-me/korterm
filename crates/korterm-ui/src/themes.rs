//! Theme lookup backed by `kor_theme::yaml`: built-in themes plus `*.yaml` files in
//! `$XDG_CONFIG_HOME/korterm/themes`.
//!
//! A user theme with the same name as a built-in one replaces it. Invalid
//! files are reported and skipped, so one bad file does not hide the others.

use std::path::Path;

use kor_theme::Rgb;
use korterm_render::Theme;

use crate::settings::SettingsError;

/// Largest theme file accepted; real themes are a few hundred bytes.
const MAX_THEME_BYTES: u64 = kor_theme::yaml::MAX_THEME_BYTES;

fn map_theme_error(err: kor_theme::ThemeError) -> SettingsError {
    match err {
        kor_theme::ThemeError::Io(io_err) => SettingsError::Read(io_err),
        kor_theme::ThemeError::Read(kor_core::files::ReadBoundedError::Io(io_err)) => {
            SettingsError::Read(io_err)
        }
        kor_theme::ThemeError::Read(kor_core::files::ReadBoundedError::NotRegularFile) => {
            SettingsError::Invalid(
                crate::i18n::text("not a regular file", "не является обычным файлом").into(),
            )
        }
        kor_theme::ThemeError::Read(kor_core::files::ReadBoundedError::TooLarge { max_bytes }) => {
            SettingsError::Invalid(if crate::i18n::is_russian() {
                format!("размер файла превышает {max_bytes} байт")
            } else {
                format!("file is larger than {max_bytes} bytes")
            })
        }
        kor_theme::ThemeError::Parse(err) => SettingsError::Parse(err),
        kor_theme::ThemeError::Invalid(msg) => SettingsError::Invalid(msg),
    }
}

/// The theme as a file, with every color written out, so that it reads back the same.
pub fn to_yaml(theme: &Theme) -> Result<String, SettingsError> {
    kor_theme::yaml::to_yaml(theme).map_err(map_theme_error)
}

/// Built-in themes overridden or extended by user files in `dir`.
/// Returns the themes and one message per file that could not be used.
pub fn load(dir: &Path) -> (Vec<Theme>, Vec<String>) {
    kor_theme::yaml::load_dir(dir)
}

/// Reads a regular theme file of at most `MAX_THEME_BYTES` without blocking on FIFOs or devices.
pub(crate) fn read_theme_file(path: &Path) -> Result<String, SettingsError> {
    crate::settings::read_bounded_regular_file(path, MAX_THEME_BYTES)
}

/// Parses one theme file.
pub fn parse(text: &str) -> Result<Theme, SettingsError> {
    kor_theme::yaml::parse(text).map_err(map_theme_error)
}

/// Writes `theme` as `<name>.yaml` in `dir`, creating the directory. Characters that do not fit a
/// file name become underscores.
pub fn write_user_theme(dir: &Path, theme: &Theme) -> Result<std::path::PathBuf, SettingsError> {
    kor_theme::yaml::write_user_theme(dir, theme).map_err(map_theme_error)
}

/// Parses `#rrggbb` (the `#` is optional).
pub fn parse_hex(key: &str, value: &str) -> Result<Rgb, SettingsError> {
    kor_theme::parse_hex(value).map_err(|_| {
        SettingsError::Invalid(if crate::i18n::is_russian() {
            format!("{key} должен быть цветом #rrggbb, получено {value:?}")
        } else {
            format!("{key} must be a #rrggbb color, got {value:?}")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use korterm_render::theme::Accents;

    const VALID: &str = r##"
name: Test
foreground: "#ffffff"
background: "#000000"
cursor: "#ff0000"
ansi: ["#000000","#010101","#020202","#030303","#040404","#050505","#060606","#070707","#080808","#090909","#0a0a0a","#0b0b0b","#0c0c0c","#0d0d0d","#0e0e0e","#0f0f0f"]
"##;

    #[test]
    fn accents_are_read_and_default_to_none() {
        let plain = parse(VALID).unwrap();
        assert_eq!(plain.accents, Accents::default());
        let with = parse(&format!(
            "{}divider: \"#112233\"\nscrollbar-hot: \"#445566\"\n",
            VALID
        ))
        .unwrap();
        assert_eq!(with.accents.divider, Some(Rgb::new(0x11, 0x22, 0x33)));
        assert_eq!(with.accents.scrollbar_hot, Some(Rgb::new(0x44, 0x55, 0x66)));
        assert_eq!(with.accents.search_match, None);
    }

    #[test]
    fn a_theme_exports_and_imports_unchanged() {
        for theme in korterm_render::Theme::builtin() {
            let text = to_yaml(&theme).unwrap();
            assert_eq!(parse(&text).unwrap(), theme, "round trip of {}", theme.name);
        }
        let mut theme = korterm_render::Theme::kornord_dark();
        theme.accents.divider = Some(Rgb::new(1, 2, 3));
        theme.accents.selection_background = Some(Rgb::new(9, 8, 7));
        let text = to_yaml(&theme).unwrap();
        assert_eq!(parse(&text).unwrap(), theme);
    }

    #[test]
    fn valid_theme_parses() {
        let theme = parse(VALID).unwrap();
        assert_eq!(theme.name, "Test");
        assert_eq!(theme.ansi[15], Rgb::new(0x0f, 0x0f, 0x0f));
    }

    #[test]
    fn wrong_ansi_count_is_rejected() {
        let text = VALID.replace(",\"#0f0f0f\"]", "]");
        assert!(parse(&text).is_err());
    }

    #[test]
    fn unknown_key_and_bad_color_are_rejected() {
        assert!(parse(&format!("{VALID}extra: 1\n")).is_err());
        assert!(parse(&VALID.replace("#ffffff", "white")).is_err());
    }

    #[test]
    fn user_theme_replaces_builtin_with_same_name() {
        let dir = std::env::temp_dir().join("korterm-themes-test-replace");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("nord.yaml"),
            VALID.replace("name: Test", "name: Nord"),
        )
        .unwrap();
        let (themes, warnings) = load(&dir);
        assert!(warnings.is_empty());
        let nord = themes.iter().find(|t| t.name == "Nord").unwrap();
        assert_eq!(nord.background, Rgb::BLACK);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_file_is_reported_and_others_still_load() {
        let dir = std::env::temp_dir().join("korterm-themes-test-broken");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bad.yaml"), "name: [").unwrap();
        std::fs::write(dir.join("good.yaml"), VALID).unwrap();
        let (themes, warnings) = load(&dir);
        assert_eq!(warnings.len(), 1);
        assert!(themes.iter().any(|t| t.name == "Test"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_user_theme_is_private_and_read_theme_file_rejects_oversized_or_dir() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let themes_dir = dir.path().join("themes");
        let theme = parse(VALID).unwrap();
        let path = write_user_theme(&themes_dir, &theme).unwrap();
        assert_eq!(
            std::fs::metadata(&themes_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(read_theme_file(&themes_dir).is_err());

        let big = themes_dir.join("big.yaml");
        std::fs::write(&big, vec![b'#'; (MAX_THEME_BYTES as usize) + 1]).unwrap();
        assert!(read_theme_file(&big).is_err());
    }
}
