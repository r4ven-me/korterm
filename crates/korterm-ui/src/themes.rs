//! Theme lookup: built-in themes plus `*.yaml` files in `$XDG_CONFIG_HOME/korterm/themes`.
//!
//! A user theme with the same name as a built-in one replaces it. Invalid
//! files are reported and skipped, so one bad file does not hide the others.

use std::path::Path;

use alacritty_terminal::vte::ansi::Rgb;
use korterm_render::theme::Accents;
use korterm_render::Theme;
use serde::{Deserialize, Serialize};

use crate::settings::SettingsError;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct ThemeFile {
    name: String,
    foreground: String,
    background: String,
    cursor: String,
    ansi: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection_foreground: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search_match: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search_current: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scrollbar_track: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scrollbar_thumb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scrollbar_hot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    divider: Option<String>,
    #[serde(
        default,
        rename = "minimum-contrast",
        skip_serializing_if = "Option::is_none"
    )]
    minimum_contrast: Option<f32>,
}

fn optional_colour(key: &str, value: &Option<String>) -> Result<Option<Rgb>, SettingsError> {
    value
        .as_deref()
        .map(|text| parse_hex(key, text))
        .transpose()
}

/// The theme as a file, with every color written out, so that it reads back the same.
pub fn to_yaml(theme: &Theme) -> Result<String, SettingsError> {
    let hex = |colour: Rgb| format!("#{:02x}{:02x}{:02x}", colour.r, colour.g, colour.b);
    let accent = |colour: Option<Rgb>| colour.map(hex);
    let accents = theme.accents;
    let file = ThemeFile {
        name: theme.name.clone(),
        foreground: hex(theme.foreground),
        background: hex(theme.background),
        cursor: hex(theme.cursor),
        ansi: theme.ansi.iter().map(|colour| hex(*colour)).collect(),
        selection_background: accent(accents.selection_background),
        selection_foreground: accent(accents.selection_foreground),
        search_match: accent(accents.search_match),
        search_current: accent(accents.search_current),
        scrollbar_track: accent(accents.scrollbar_track),
        scrollbar_thumb: accent(accents.scrollbar_thumb),
        scrollbar_hot: accent(accents.scrollbar_hot),
        divider: accent(accents.divider),
        minimum_contrast: accents.minimum_contrast,
    };
    serde_yaml_ng::to_string(&file).map_err(SettingsError::Parse)
}

/// Built-in themes overridden or extended by user files in `dir`.
/// Returns the themes and one message per file that could not be used.
pub fn load(dir: &Path) -> (Vec<Theme>, Vec<String>) {
    let mut themes = Theme::builtin();
    let mut warnings = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (themes, warnings);
    };
    let mut paths: Vec<_> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let is_yaml = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("yaml" | "yml")
        );
        if !is_yaml {
            continue;
        }
        match read_theme_file(&path).and_then(|text| parse(&text)) {
            Ok(theme) => match themes.iter_mut().find(|t| t.name == theme.name) {
                Some(existing) => *existing = theme,
                None => themes.push(theme),
            },
            // Debug formatting escapes control characters, so a hostile file name
            // cannot inject terminal sequences into stderr.
            Err(err) => warnings.push(format!("{path:?}: {err}")),
        }
    }
    (themes, warnings)
}

/// Largest theme file accepted; real themes are a few hundred bytes.
const MAX_THEME_BYTES: u64 = 64 * 1024;

/// Reads a regular theme file of at most `MAX_THEME_BYTES` without blocking on FIFOs or devices.
pub(crate) fn read_theme_file(path: &Path) -> Result<String, SettingsError> {
    crate::settings::read_bounded_regular_file(path, MAX_THEME_BYTES)
}

/// Parses one theme file.
pub fn parse(text: &str) -> Result<Theme, SettingsError> {
    let file: ThemeFile = serde_yaml_ng::from_str(text).map_err(SettingsError::Parse)?;
    if file.name.trim().is_empty() {
        return Err(SettingsError::Invalid(
            crate::i18n::text(
                "theme name must not be empty",
                "название темы не должно быть пустым",
            )
            .into(),
        ));
    }
    if file.ansi.len() != 16 {
        return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
            format!(
                "ansi должен содержать 16 цветов, получено {}",
                file.ansi.len()
            )
        } else {
            format!("ansi must list 16 colors, got {}", file.ansi.len())
        }));
    }
    let mut ansi = [Rgb { r: 0, g: 0, b: 0 }; 16];
    for (slot, value) in ansi.iter_mut().zip(&file.ansi) {
        *slot = parse_hex("ansi", value)?;
    }
    let accents = Accents {
        selection_background: optional_colour("selection-background", &file.selection_background)?,
        selection_foreground: optional_colour("selection-foreground", &file.selection_foreground)?,
        search_match: optional_colour("search-match", &file.search_match)?,
        search_current: optional_colour("search-current", &file.search_current)?,
        scrollbar_track: optional_colour("scrollbar-track", &file.scrollbar_track)?,
        scrollbar_thumb: optional_colour("scrollbar-thumb", &file.scrollbar_thumb)?,
        scrollbar_hot: optional_colour("scrollbar-hot", &file.scrollbar_hot)?,
        divider: optional_colour("divider", &file.divider)?,
        minimum_contrast: file.minimum_contrast,
    };
    Ok(Theme {
        name: file.name,
        foreground: parse_hex("foreground", &file.foreground)?,
        background: parse_hex("background", &file.background)?,
        cursor: parse_hex("cursor", &file.cursor)?,
        ansi,
        accents,
    })
}

/// Writes `theme` as `<name>.yaml` in `dir`, creating the directory. Characters that do not fit a
/// file name become underscores.
pub fn write_user_theme(dir: &Path, theme: &Theme) -> Result<std::path::PathBuf, SettingsError> {
    let text = to_yaml(theme)?;
    let stem: String = theme
        .name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{stem}.yaml"));
    korterm_core::files::write_private(&path, &text).map_err(SettingsError::Read)?;
    Ok(path)
}

/// Parses `#rrggbb` (the `#` is optional).
pub fn parse_hex(key: &str, value: &str) -> Result<Rgb, SettingsError> {
    let digits = value.strip_prefix('#').unwrap_or(value);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
            format!("{key} должен быть цветом #rrggbb, получено {value:?}")
        } else {
            format!("{key} must be a #rrggbb color, got {value:?}")
        }));
    }
    let channel = |range: std::ops::Range<usize>| {
        u8::from_str_radix(&digits[range], 16).expect("validated hex digits")
    };
    Ok(Rgb {
        r: channel(0..2),
        g: channel(2..4),
        b: channel(4..6),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(
            with.accents.divider,
            Some(Rgb {
                r: 0x11,
                g: 0x22,
                b: 0x33
            })
        );
        assert_eq!(
            with.accents.scrollbar_hot,
            Some(Rgb {
                r: 0x44,
                g: 0x55,
                b: 0x66
            })
        );
        assert_eq!(with.accents.search_match, None);
    }

    #[test]
    fn a_theme_exports_and_imports_unchanged() {
        for theme in korterm_render::Theme::builtin() {
            let text = to_yaml(&theme).unwrap();
            assert_eq!(parse(&text).unwrap(), theme, "round trip of {}", theme.name);
        }
        let mut theme = korterm_render::Theme::kornord_dark();
        theme.accents.divider = Some(Rgb { r: 1, g: 2, b: 3 });
        theme.accents.selection_background = Some(Rgb { r: 9, g: 8, b: 7 });
        let text = to_yaml(&theme).unwrap();
        assert_eq!(parse(&text).unwrap(), theme);
    }

    #[test]
    fn valid_theme_parses() {
        let theme = parse(VALID).unwrap();
        assert_eq!(theme.name, "Test");
        assert_eq!(
            theme.ansi[15],
            Rgb {
                r: 0x0f,
                g: 0x0f,
                b: 0x0f
            }
        );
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
        assert_eq!(nord.background, Rgb { r: 0, g: 0, b: 0 });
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
