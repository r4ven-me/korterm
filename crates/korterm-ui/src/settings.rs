//! User settings from `$XDG_CONFIG_HOME/korterm/config.yaml` (or an active profile).
//!
//! A missing default file means defaults. Unknown keys and invalid values are errors,
//! so typos do not silently fall back to defaults.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use korterm_render::{Palette, Theme};
use serde::{Deserialize, Serialize};

use crate::themes::parse_hex;

const MIN_FONT_SIZE: f32 = 4.0;
const MAX_FONT_SIZE: f32 = 72.0;
/// Allowed extra spacing in pixels at 1x scale: rows may be tightened, but not overlapped badly.
const LINE_SPACING_RANGE: std::ops::RangeInclusive<f32> = -10.0..=40.0;
const LETTER_SPACING_RANGE: std::ops::RangeInclusive<f32> = -5.0..=20.0;
const MAX_SCROLLBACK_LINES: usize = 100_000;
const DEFAULT_SCROLLBACK_LINES: usize = 10_000;
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const DEFAULT_THEME: &str = "Kornord Dark";
const DEFAULT_PADDING: u32 = 8;
const DEFAULT_PASTE_TAB_WIDTH: u32 = 4;
const PASTE_TAB_WIDTH_RANGE: std::ops::RangeInclusive<u32> = 1..=16;
const MAX_PADDING: u32 = 64;
/// The default font family. The `.deb` installs it; where it is missing, the renderer asks
/// fontconfig for a monospace font instead.
const DEFAULT_FONT_FAMILY: &str = "Hack Nerd Font Mono";
const FALLBACK_FONT_SIZE: f32 = 14.0;
/// Desktop schemas that hold the monospace font, in order of preference.
const MONOSPACE_SCHEMAS: [&str; 2] = [
    "org.cinnamon.desktop.interface",
    "org.gnome.desktop.interface",
];
/// Characters that end a word for double-click selection.
const DEFAULT_WORD_CHARS: &str = " \t'\"│`|:;,()[]{}<>$=@";
/// Nord snow storm; lighter than the default background.
const DEFAULT_DIVIDER_COLOR: &str = "#88c0d0";
/// Half period of the cursor blink, in milliseconds.
const DEFAULT_CURSOR_BLINK_MS: u32 = 700;
const CURSOR_BLINK_RANGE: std::ops::RangeInclusive<u32> = 100..=2000;
const INTERFACE_SCALE_RANGE: std::ops::RangeInclusive<u32> = 75..=200;
const MAX_GTK_DPI: i64 = 1024 * 1024;

thread_local! {
    static GTK_XFT_DPI_BASELINE: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    static GTK_XFT_DPI_APPLIED: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    static INTERFACE_SCALE_PERCENT: std::cell::Cell<u32> = const { std::cell::Cell::new(100) };
}

/// Applies the interface scale through GTK's per-display font resolution.
/// The original value is retained so 100% restores the desktop setting.
pub(crate) fn apply_interface_scale(percent: u32) {
    INTERFACE_SCALE_PERCENT.with(|scale| scale.set(percent));
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    if percent == 100 {
        let changed = GTK_XFT_DPI_APPLIED.with(|applied| applied.take().is_some());
        if changed {
            settings.reset_property("gtk-xft-dpi");
            GTK_XFT_DPI_BASELINE.with(|baseline| baseline.set(None));
            GTK_XFT_DPI_APPLIED.with(|applied| applied.set(None));
        }
        return;
    }
    let baseline = GTK_XFT_DPI_BASELINE.with(|baseline| match baseline.get() {
        Some(value) => value,
        None => {
            let value = settings.gtk_xft_dpi();
            baseline.set(Some(value));
            value
        }
    });
    apply_scaled_dpi(&settings, baseline, percent);
}

fn apply_scaled_dpi(settings: &gtk4::Settings, baseline: i32, percent: u32) {
    let dpi = interface_dpi(baseline, percent);
    GTK_XFT_DPI_APPLIED.with(|applied| applied.set(Some(dpi)));
    settings.set_gtk_xft_dpi(dpi);
}

pub(crate) fn interface_scale_factor() -> f32 {
    INTERFACE_SCALE_PERCENT.with(|scale| scale.get() as f32 / 100.0)
}

pub(crate) fn interface_scale_percent() -> u32 {
    INTERFACE_SCALE_PERCENT.with(std::cell::Cell::get)
}

fn dpi_scale_percent(dpi: i32) -> u32 {
    if dpi <= 0 {
        return 100;
    }
    ((i64::from(dpi) * 100 + 96 * 512) / (96 * 1024)).clamp(100, 400) as u32
}

/// Effective UI scale percent, honoring both KorTerm's `interface-scale` setting and any larger
/// desktop GTK font DPI scaling (`gtk-xft-dpi`).
pub(crate) fn effective_interface_scale_percent(configured_scale: u32) -> u32 {
    let dpi_scale = gtk4::Settings::default()
        .map(|settings| dpi_scale_percent(settings.gtk_xft_dpi()))
        .unwrap_or(100);
    configured_scale.max(dpi_scale).max(100)
}

fn interface_dpi(baseline: i32, percent: u32) -> i32 {
    let base = if baseline > 0 { baseline } else { 96 * 1024 };
    ((i64::from(base) * i64::from(percent)) / 100).clamp(1, MAX_GTK_DPI) as i32
}

/// Language used after the next application start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
pub enum LanguagePreference {
    /// Follow the system locale; unsupported languages fall back to English.
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ru")]
    Russian,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayIconStyle {
    Color,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayBadgeColor {
    None,
    Blue,
    Green,
    Yellow,
    Orange,
    Red,
    Purple,
}

impl TrayBadgeColor {
    pub(crate) fn rgb(self) -> Option<[u8; 3]> {
        match self {
            Self::None => None,
            Self::Blue => Some([136, 192, 208]),
            Self::Green => Some([163, 190, 140]),
            Self::Yellow => Some([235, 203, 139]),
            Self::Orange => Some([208, 135, 112]),
            Self::Red => Some([191, 97, 106]),
            Self::Purple => Some([180, 142, 173]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowGrid {
    pub columns: u16,
    pub rows: u16,
}

impl WindowGrid {
    pub(crate) const COLUMNS: std::ops::RangeInclusive<u16> = 20..=500;
    pub(crate) const ROWS: std::ops::RangeInclusive<u16> = 5..=200;
}

impl Default for WindowGrid {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub language: LanguagePreference,
    /// Scale of GTK interface text, in percent.
    #[serde(
        rename = "interface-scale",
        skip_serializing_if = "is_default_interface_scale"
    )]
    pub interface_scale: u32,
    pub font: FontSettings,
    #[serde(
        rename = "initial-window-grid",
        skip_serializing_if = "Option::is_none"
    )]
    pub initial_window_grid: Option<WindowGrid>,
    /// Name of a built-in or user theme.
    pub theme: String,
    /// Whether indexed colors 16–255 are adapted to the theme.
    #[serde(rename = "adapt-extended-colors")]
    pub adapt_extended_colors: bool,
    /// The lowest contrast ratio (1 to 21) of text against its background; darker or lighter
    /// text is moved until it has this much. Unset takes the value of the theme (4 for
    /// light themes, 1 for dark themes); 1 turns the adjustment off.
    #[serde(rename = "minimum-contrast", skip_serializing_if = "Option::is_none")]
    pub minimum_contrast: Option<f32>,
    /// Program and its arguments for new shells. Unset means `$SHELL`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Must be absolute. Unset means the current directory.
    #[serde(
        rename = "working-directory",
        alias = "working_directory",
        skip_serializing_if = "Option::is_none"
    )]
    pub working_directory: Option<PathBuf>,
    #[serde(
        rename = "scrollback-lines",
        alias = "scrollback_lines",
        skip_serializing_if = "Option::is_none"
    )]
    pub scrollback_lines: Option<usize>,
    /// Ignore `CSI 3 J` (erase saved lines, e.g. from `clear`) so programs cannot wipe scrollback.
    #[serde(rename = "protect-scrollback")]
    pub protect_scrollback: bool,
    /// Legacy colour overrides. They are moved into themes at startup (see
    /// `migrate_legacy_colors`) and are not written back, so old files keep loading.
    #[serde(default, skip_serializing_if = "ColorSettings::is_unset")]
    pub colors: ColorSettings,
    /// Legacy nested profiles from older configs. Folded into top-level settings and
    /// `profiles/<name>.yaml` at load time; never written back.
    #[serde(
        rename = "default_profile",
        alias = "default-profile",
        default,
        skip_serializing
    )]
    legacy_default_profile: Option<String>,
    #[serde(rename = "profiles", default, skip_serializing)]
    legacy_profiles: Vec<LegacyProfileSettings>,

    /// Whether the application exposes its system tray icon.
    #[serde(rename = "tray-icon")]
    pub tray_icon: bool,
    #[serde(rename = "tray-icon-style")]
    pub tray_icon_style: TrayIconStyle,
    #[serde(rename = "tray-badge-color")]
    pub tray_badge_color: TrayBadgeColor,
    /// Whether KorTerm starts with the desktop session.
    #[serde(rename = "autostart")]
    pub autostart: bool,
    /// Whether an autostarted KorTerm starts without showing its window.
    #[serde(rename = "autostart-hidden")]
    pub autostart_hidden: bool,
    /// Whether closing a terminal requires confirmation.
    #[serde(rename = "confirm-close")]
    pub confirm_close: bool,
    /// Whether startup restores sessions and tab groups, without processes or output.
    #[serde(rename = "restore-tabs")]
    pub restore_tabs: bool,
    /// Whether double-clicking empty tab-bar space opens a tab in that group.
    #[serde(rename = "double-click-empty-tab-bar-new-tab")]
    pub double_click_empty_tab_bar_new_tab: bool,
    /// Whether middle-clicking a tab closes it.
    #[serde(rename = "middle-click-tab-close")]
    pub middle_click_tab_close: bool,
    /// Whether a session with only one terminal tab uses the full height.
    #[serde(rename = "hide-single-tab-bar")]
    pub hide_single_tab_bar: bool,
    /// Whether the SSH host list (header button and side panel) is available.
    #[serde(rename = "ssh-manager")]
    pub ssh_manager: bool,
    /// Whether new windows show the enabled SSH host panel.
    #[serde(rename = "ssh-manager-panel-visible")]
    pub ssh_manager_panel_visible: bool,
    /// Whether SSH connections use tab groups based on their host groups.
    #[serde(rename = "ssh-auto-group")]
    pub ssh_auto_group: bool,
    /// The command (a program and its options) that opens an `sftp://` address for "Open SFTP in file manager" (a name on the
    /// path, or a path); empty is whatever the system uses for such addresses.
    #[serde(rename = "ssh-file-manager")]
    pub ssh_file_manager: String,
    /// Whether the quick commands bar is available. The commands are in `quick-commands.yaml`.
    #[serde(rename = "quick-commands")]
    pub quick_commands: bool,
    /// Whether new windows initially show the quick commands bar.
    #[serde(rename = "quick-commands-bar-visible")]
    pub quick_commands_bar_visible: bool,
    /// Whether session recording (the header button, recordings kept by korecord) is available.
    #[serde(rename = "session-recording")]
    pub session_recording: bool,
    /// Whether every pane of every window is recorded, always, while session recording is on.
    #[serde(rename = "record-always")]
    pub record_always: bool,
    /// Whether the AI assistant (a chat panel; providers and models in `ai.yaml`) is available.
    #[serde(rename = "ai-assistant")]
    pub ai_assistant: bool,
    /// Whether new windows show the enabled AI assistant panel.
    #[serde(rename = "ai-assistant-panel-visible")]
    pub ai_assistant_panel_visible: bool,

    /// Keys of the removed quick terminal mode, and of `korec-path` (the recording plugin no
    /// longer spawns `korec`, so there is nothing left to point at). They still load, so an old
    /// file keeps working, and they are never written back.
    #[serde(
        rename = "quick-terminal-animation-duration",
        default,
        skip_serializing
    )]
    legacy_quick_terminal_animation: Option<serde::de::IgnoredAny>,
    #[serde(rename = "quick-terminal", default, skip_serializing)]
    legacy_quick_terminal: Option<serde::de::IgnoredAny>,
    #[serde(rename = "quick-terminal-height", default, skip_serializing)]
    legacy_quick_terminal_height: Option<serde::de::IgnoredAny>,
    #[serde(rename = "korec-path", default, skip_serializing)]
    legacy_korec_path: Option<serde::de::IgnoredAny>,
    /// Ctrl+click opens URLs in the default browser. Accepted now; not implemented yet.
    #[serde(rename = "link-url")]
    pub link_url: bool,
    /// Accepted now; takes effect when new windows and tabs exist.
    #[serde(rename = "window-inherit-working-directory")]
    pub window_inherit_working_directory: bool,
    /// Accepted now; takes effect when new windows and tabs exist.
    #[serde(rename = "window-inherit-font-size")]
    pub window_inherit_font_size: bool,
    #[serde(rename = "clipboard-trim-trailing-spaces")]
    pub clipboard_trim_trailing_spaces: bool,
    #[serde(rename = "mouse-hide-while-typing")]
    pub mouse_hide_while_typing: bool,
    /// Characters that separate words for double-click selection.
    #[serde(rename = "selection-word-chars")]
    pub selection_word_chars: String,
    /// Name of each tab, as a template; empty means the shell's title. See `tab_title`.
    #[serde(rename = "tab-title")]
    pub tab_title: String,
    /// Whether a multi-line paste is reviewed in the Advanced Paste dialog first.
    #[serde(rename = "paste-confirm")]
    pub paste_confirm: bool,
    /// Starting choice for the indentation in the Advanced Paste dialog.
    #[serde(rename = "paste-indent")]
    pub paste_indent: crate::paste::Indent,
    /// Columns per tab, as the dialog starts with it.
    #[serde(rename = "paste-tab-width")]
    pub paste_tab_width: u32,
    /// Starting choice for CRLF and CR to LF in the Advanced Paste dialog.
    #[serde(rename = "paste-crlf-to-lf")]
    pub paste_crlf_to_lf: bool,
    /// Accepted now; takes effect when splits exist.
    #[serde(rename = "split-divider-color")]
    pub split_divider_color: String,
    /// Show a scrollbar in the pane under the pointer.
    pub scrollbar: bool,
    /// Width of the divider between panes, in pixels.
    #[serde(rename = "split-divider-width")]
    pub split_divider_width: f32,
    #[serde(rename = "copy-on-select")]
    pub copy_on_select: CopyOnSelect,
    /// Where the colours of the window's own parts (tab strip, panels, bars) come from: the GTK
    /// theme of the desktop, or the colour scheme of the terminal.
    #[serde(rename = "interface-colors")]
    pub interface_colors: InterfaceColors,
    /// Use the desktop's native window frame and titlebar instead of client-side decorations.
    #[serde(rename = "native-window-frame")]
    pub native_window_frame: bool,
    #[serde(rename = "cursor-style")]
    pub cursor_style: CursorStyle,
    #[serde(rename = "cursor-style-blink")]
    pub cursor_style_blink: bool,
    /// Half period of the cursor blink, in milliseconds: how long each phase lasts.
    #[serde(rename = "cursor-blink-interval")]
    pub cursor_blink_interval: u32,
    /// Blank space around the text, in logical pixels.
    pub padding: u32,
    /// Typing jumps back to the live screen when it was scrolled up.
    #[serde(rename = "scroll-on-keystroke")]
    pub scroll_on_keystroke: bool,
    /// What the terminal bell does.
    pub bell: BellStyle,
    /// Pass F1–F12 directly to terminal programs by ignoring KorTerm shortcuts bound to them.
    #[serde(rename = "pass-function-keys-to-terminal")]
    pub pass_function_keys_to_terminal: bool,
    /// Accelerators by action name, replacing the defaults of those actions.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shortcuts: BTreeMap<String, String>,
}

fn is_default_interface_scale(value: &u32) -> bool {
    *value == 100
}

/// What the terminal bell does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BellStyle {
    None,
    Audible,
}

/// Where a finished mouse selection is copied.
/// YAML accepts `false` (off), `clipboard` or `primary`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOnSelect {
    Off,
    Clipboard,
    Primary,
}

impl Serialize for CopyOnSelect {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Off => serializer.serialize_bool(false),
            Self::Clipboard => serializer.serialize_str("clipboard"),
            Self::Primary => serializer.serialize_str("primary"),
        }
    }
}

impl<'de> Deserialize<'de> for CopyOnSelect {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let value = serde_yaml_ng::Value::deserialize(deserializer)?;
        match value {
            serde_yaml_ng::Value::Bool(false) => Ok(Self::Off),
            serde_yaml_ng::Value::String(s) => match s.as_str() {
                "clipboard" => Ok(Self::Clipboard),
                "primary" => Ok(Self::Primary),
                other => Err(D::Error::custom(format!(
                    "copy-on-select must be false, clipboard or primary, got {other:?}"
                ))),
            },
            other => Err(D::Error::custom(format!(
                "copy-on-select must be false, clipboard or primary, got {other:?}"
            ))),
        }
    }
}

/// The source of the colours of the window's own parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InterfaceColors {
    /// The GTK theme of the desktop.
    Gtk,
    /// The colour scheme of the terminal profile.
    Terminal,
}

/// Shape of the text cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyle {
    Block,
    Bar,
    Underline,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontSettings {
    /// Font family name as known to fontconfig. Defaults to Hack Nerd Font Mono.
    pub family: String,
    /// Font size in points at 1x scale.
    pub size: f32,
    /// Extra space between rows, in pixels at 1x scale. Negative values tighten the rows.
    #[serde(rename = "line-spacing")]
    pub line_spacing: f32,
    /// Extra space between characters, in pixels at 1x scale.
    #[serde(rename = "letter-spacing")]
    pub letter_spacing: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColorSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Background of selected text. Unset keeps the default blue.
    #[serde(
        rename = "selection-background",
        skip_serializing_if = "Option::is_none"
    )]
    pub selection_background: Option<String>,
    /// Text color of selected text. Unset keeps each cell's own color.
    #[serde(
        rename = "selection-foreground",
        skip_serializing_if = "Option::is_none"
    )]
    pub selection_foreground: Option<String>,
}

/// Legacy nested profile shape kept only so existing `config.yaml` files migrate seamlessly.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LegacyProfileSettings {
    name: String,
    command: Option<Vec<String>>,
    #[serde(alias = "working-directory")]
    working_directory: Option<PathBuf>,
    #[serde(alias = "scrollback-lines")]
    scrollback_lines: Option<usize>,
    font: LegacyProfileFont,
    theme: Option<String>,
    #[serde(rename = "adapt-extended-colors")]
    adapt_extended_colors: Option<bool>,
    #[serde(rename = "minimum-contrast")]
    minimum_contrast: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LegacyProfileFont {
    family: Option<String>,
    size: Option<f32>,
}

#[derive(Debug)]
pub enum SettingsError {
    Read(std::io::Error),
    Parse(serde_yaml_ng::Error),
    Invalid(String),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => write!(
                f,
                "{}: {e}",
                crate::i18n::text("cannot read file", "не удалось прочитать файл")
            ),
            Self::Parse(e) => write!(
                f,
                "{}: {e}",
                crate::i18n::text("invalid YAML", "некорректный YAML")
            ),
            Self::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: LanguagePreference::System,
            interface_scale: 100,
            font: FontSettings::default(),
            initial_window_grid: None,
            theme: DEFAULT_THEME.to_string(),
            adapt_extended_colors: false,
            minimum_contrast: None,
            command: None,
            working_directory: None,
            scrollback_lines: None,
            protect_scrollback: true,
            colors: ColorSettings::default(),
            legacy_default_profile: None,
            legacy_profiles: Vec::new(),
            tray_icon: false,
            tray_icon_style: TrayIconStyle::Color,
            tray_badge_color: TrayBadgeColor::None,
            autostart: false,
            autostart_hidden: false,
            confirm_close: true,
            restore_tabs: false,
            double_click_empty_tab_bar_new_tab: false,
            middle_click_tab_close: false,
            hide_single_tab_bar: true,
            ssh_manager: false,
            ssh_manager_panel_visible: false,
            ssh_auto_group: false,
            ssh_file_manager: String::new(),
            quick_commands: false,
            quick_commands_bar_visible: false,
            session_recording: false,
            record_always: false,
            ai_assistant: false,
            ai_assistant_panel_visible: false,
            legacy_quick_terminal_animation: None,
            legacy_quick_terminal: None,
            legacy_quick_terminal_height: None,
            legacy_korec_path: None,
            link_url: true,
            window_inherit_working_directory: true,
            window_inherit_font_size: true,
            clipboard_trim_trailing_spaces: true,
            mouse_hide_while_typing: true,
            selection_word_chars: DEFAULT_WORD_CHARS.to_string(),
            tab_title: String::new(),
            paste_confirm: false,
            paste_indent: crate::paste::Indent::Keep,
            paste_tab_width: DEFAULT_PASTE_TAB_WIDTH,
            paste_crlf_to_lf: true,
            split_divider_color: DEFAULT_DIVIDER_COLOR.to_string(),
            scrollbar: true,
            split_divider_width: crate::layout::DIVIDER,
            copy_on_select: CopyOnSelect::Off,
            interface_colors: InterfaceColors::Terminal,
            native_window_frame: false,
            cursor_style: CursorStyle::Block,
            cursor_style_blink: true,
            cursor_blink_interval: DEFAULT_CURSOR_BLINK_MS,
            padding: DEFAULT_PADDING,
            scroll_on_keystroke: true,
            bell: BellStyle::Audible,
            pass_function_keys_to_terminal: false,
            shortcuts: BTreeMap::new(),
        }
    }
}

impl Default for FontSettings {
    /// The default family, at the size the desktop's monospace font setting gives, or the
    /// fallback size.
    fn default() -> Self {
        let size = system_monospace().map_or(FALLBACK_FONT_SIZE, |(_, size)| size);
        Self {
            family: DEFAULT_FONT_FAMILY.to_string(),
            size,
            line_spacing: 0.0,
            letter_spacing: 0.0,
        }
    }
}

/// Monospace family and size from the desktop schemas, if the desktop provides them.
fn system_monospace() -> Option<(String, f32)> {
    let source = gtk4::gio::SettingsSchemaSource::default()?;
    for id in MONOSPACE_SCHEMAS {
        let Some(schema) = source.lookup(id, true) else {
            continue;
        };
        if !schema.has_key("monospace-font-name")
            || schema.key("monospace-font-name").value_type().as_str() != "s"
        {
            continue;
        }
        use gtk4::gio::prelude::SettingsExt;
        let value = gtk4::gio::Settings::new(id).string("monospace-font-name");
        return parse_font_name(&value);
    }
    None
}

/// Splits a desktop font description such as `DejaVu Sans Mono 11` into family and size.
/// A missing or unusable size falls back to the default size.
pub fn parse_font_name(value: &str) -> Option<(String, f32)> {
    let value = value.trim();
    let (family, size) = match value.rsplit_once(' ') {
        Some((family, size)) => match size.parse::<f32>() {
            Ok(size) if (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size) => (family.trim(), size),
            _ => (value, FALLBACK_FONT_SIZE),
        },
        None => (value, FALLBACK_FONT_SIZE),
    };
    (!family.is_empty()).then(|| (family.to_string(), size))
}

/// Appended to the name of a theme that a legacy `colors:` block was moved into.
const MIGRATED_SUFFIX: &str = " (migrated)";

impl ColorSettings {
    fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// Opens `path` non-blockingly (`O_NONBLOCK` prevents stalling on a FIFO), verifies on the open
/// file descriptor that it is a regular file, and reads at most `max_bytes` UTF-8 bytes.
pub(crate) fn read_bounded_regular_file(
    path: &Path,
    max_bytes: u64,
) -> Result<String, SettingsError> {
    kor_core::files::read_bounded_regular_file(path, max_bytes).map_err(|err| match err {
        kor_core::files::ReadBoundedError::Io(io_err) => SettingsError::Read(io_err),
        kor_core::files::ReadBoundedError::NotRegularFile => SettingsError::Invalid(
            crate::i18n::text("not a regular file", "не является обычным файлом").into(),
        ),
        kor_core::files::ReadBoundedError::TooLarge { max_bytes } => {
            SettingsError::Invalid(if crate::i18n::is_russian() {
                format!("размер файла превышает {max_bytes} байт")
            } else {
                format!("file is larger than {max_bytes} bytes")
            })
        }
    })
}

fn read_config_file(path: &Path) -> Result<String, SettingsError> {
    read_bounded_regular_file(path, MAX_CONFIG_BYTES)
}

impl Settings {
    pub fn resolved_command(&self) -> Option<(String, Vec<String>)> {
        self.command.as_ref().map(|argv| {
            let mut argv = argv.iter().cloned();
            let program = argv.next().unwrap_or_default();
            (program, argv.collect())
        })
    }

    pub fn resolved_scrollback(&self) -> usize {
        self.scrollback_lines.unwrap_or(DEFAULT_SCROLLBACK_LINES)
    }

    /// Resolves the active colour palette from `self.theme`, extended adaptation,
    /// contrast minimum, and divider color.
    pub fn resolved_palette(&self, themes: &[Theme]) -> Result<Palette, SettingsError> {
        let theme = Theme::find(themes, &self.theme).ok_or_else(|| {
            SettingsError::Invalid(if crate::i18n::is_russian() {
                format!("неизвестная тема {:?}", self.theme)
            } else {
                format!("unknown theme {:?}", self.theme)
            })
        })?;
        let mut palette = Palette::from_theme(theme);
        if self.adapt_extended_colors {
            palette.adapt_extended_colors();
        }
        if let Some(ratio) = self.minimum_contrast {
            if !(1.0..=21.0).contains(&ratio) {
                return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("minimum-contrast {ratio} должен быть от 1 до 21")
                } else {
                    format!("minimum-contrast {ratio} is not between 1 and 21")
                }));
            }
            palette.minimum_contrast = ratio;
        }
        // A theme's own divider colour wins; otherwise the config setting applies.
        let divider = match theme.accents.divider {
            Some(colour) => colour,
            None => parse_hex("split-divider-color", &self.split_divider_color)?,
        };
        palette.divider = alacritty_terminal::vte::ansi::Rgb {
            r: divider.r,
            g: divider.g,
            b: divider.b,
        };
        Ok(palette)
    }

    /// Moves the legacy top-level `colors:` block into a theme, where colours live now.
    pub fn migrate_legacy_colors(
        &mut self,
        themes: &mut Vec<Theme>,
    ) -> Result<Vec<Theme>, SettingsError> {
        if self.colors.is_unset() {
            return Ok(Vec::new());
        }
        let old = self.theme.clone();
        let new = format!("{old}{MIGRATED_SUFFIX}");
        let mut written = Vec::new();
        if !themes.iter().any(|t| t.name == new) {
            let base = Theme::find(themes, &old).ok_or_else(|| {
                SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("неизвестная тема {old:?}")
                } else {
                    format!("unknown theme {old:?}")
                })
            })?;
            let mut theme = base.clone();
            theme.name = new.clone();
            apply_legacy_colors(&self.colors, &mut theme)?;
            themes.push(theme.clone());
            written.push(theme);
        }
        self.theme = new;
        self.colors = ColorSettings::default();
        Ok(written)
    }

    /// Writes the settings to `path`. An existing file is kept as `<name>.yaml.bak`, since
    /// writing the whole file drops comments and key order from a hand-written one.
    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        // A file that the next start would reject must not be written.
        self.validate()?;
        let text = serde_yaml_ng::to_string(self).map_err(SettingsError::Parse)?;
        // Symlinks are followed: the file that changes is the one they point to.
        let target = match std::fs::canonicalize(path) {
            Ok(target) => target,
            // A dangling link must not be replaced by a plain file: that would cut the link.
            Err(_) if std::fs::symlink_metadata(path).is_ok() => {
                return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("{} — повреждённая символическая ссылка", path.display())
                } else {
                    format!("{} is a broken symlink", path.display())
                }));
            }
            Err(_) => path.to_path_buf(),
        };
        if let Some(dir) = target.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(SettingsError::Read)?;
        }
        let parent = target
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        // NamedTempFile creates exclusive, unpredictable owner-only files. Persist
        // replaces a destination symlink rather than following it.
        let mut pending = tempfile::Builder::new()
            .prefix("config_")
            .tempfile_in(parent)
            .map_err(SettingsError::Read)?;
        pending
            .write_all(text.as_bytes())
            .map_err(SettingsError::Read)?;
        pending.as_file().sync_all().map_err(SettingsError::Read)?;
        match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&target)
        {
            Ok(original) => {
                if !original.metadata().map_err(SettingsError::Read)?.is_file() {
                    return Err(SettingsError::Invalid(
                        crate::i18n::text("not a regular file", "не является обычным файлом")
                            .into(),
                    ));
                }
                let mut backup = tempfile::Builder::new()
                    .prefix("config_backup_")
                    .tempfile_in(parent)
                    .map_err(SettingsError::Read)?;
                let copied = std::io::copy(&mut original.take(MAX_CONFIG_BYTES + 1), &mut backup)
                    .map_err(SettingsError::Read)?;
                if copied > MAX_CONFIG_BYTES {
                    return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                        format!("размер файла превышает {MAX_CONFIG_BYTES} байт")
                    } else {
                        format!("file is larger than {MAX_CONFIG_BYTES} bytes")
                    }));
                }
                backup.as_file().sync_all().map_err(SettingsError::Read)?;
                backup
                    .persist(target.with_extension("yaml.bak"))
                    .map_err(|error| SettingsError::Read(error.error))?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(SettingsError::Read(err)),
        }
        pending
            .persist(&target)
            .map_err(|error| SettingsError::Read(error.error))?;
        Ok(())
    }

    /// Loads settings from `path`. A missing file yields defaults.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        Self::load_with_legacy(path).map(|(settings, _)| settings)
    }

    /// Loads settings from `path`, returning defaults when missing, plus any extra legacy
    /// nested profiles that were present in an older config file.
    pub(crate) fn load_with_legacy(
        path: &Path,
    ) -> Result<(Self, Vec<(String, Self)>), SettingsError> {
        let text = match read_config_file(path) {
            Ok(text) => text,
            Err(SettingsError::Read(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::default(), Vec::new()));
            }
            Err(e) => return Err(e),
        };
        Self::parse_with_legacy(&text)
    }

    /// Loads settings from an existing regular file at `path`. Missing files fail with an error.
    pub(crate) fn load_existing_with_legacy(
        path: &Path,
    ) -> Result<(Self, Vec<(String, Self)>), SettingsError> {
        let text = read_config_file(path)?;
        Self::parse_with_legacy(&text)
    }

    /// Parses and validates YAML text.
    pub fn parse(text: &str) -> Result<Self, SettingsError> {
        Self::parse_with_legacy(text).map(|(settings, _)| settings)
    }

    pub(crate) fn parse_with_legacy(
        text: &str,
    ) -> Result<(Self, Vec<(String, Self)>), SettingsError> {
        let mut settings: Self = if text.trim().is_empty() {
            Self::default()
        } else {
            serde_yaml_ng::from_str(text).map_err(SettingsError::Parse)?
        };
        // Keep older configs valid after removing the in-app window toggle.
        settings.shortcuts.remove("toggle-window");
        let extra = settings.fold_legacy_profiles()?;
        settings.validate()?;
        for (_, profile) in &extra {
            profile.validate()?;
        }
        Ok((settings, extra))
    }

    fn fold_legacy_profiles(&mut self) -> Result<Vec<(String, Self)>, SettingsError> {
        let legacy_default = self.legacy_default_profile.take();
        let legacy_profiles = std::mem::take(&mut self.legacy_profiles);
        if legacy_profiles.is_empty() {
            return Ok(Vec::new());
        }
        let mut names = std::collections::HashSet::new();
        for profile in &legacy_profiles {
            if profile.name.trim().is_empty() {
                return Err(SettingsError::Invalid(
                    crate::i18n::text(
                        "profile name must not be empty",
                        "имя профиля не должно быть пустым",
                    )
                    .into(),
                ));
            }
            if !names.insert(profile.name.as_str()) {
                return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("повторяющееся имя профиля {:?}", profile.name)
                } else {
                    format!("duplicate profile name {:?}", profile.name)
                }));
            }
        }
        let default_index = match legacy_default.as_deref() {
            Some(wanted) => legacy_profiles
                .iter()
                .position(|p| p.name == wanted)
                .ok_or_else(|| {
                    SettingsError::Invalid(if crate::i18n::is_russian() {
                        format!("default_profile {wanted:?} отсутствует в profiles")
                    } else {
                        format!("default_profile {wanted:?} is not in profiles")
                    })
                })?,
            None => 0,
        };
        let base = self.clone();
        let mut extra = Vec::new();
        for (index, legacy) in legacy_profiles.into_iter().enumerate() {
            let name = legacy.name.clone();
            let mut materialized = base.clone();
            apply_legacy_profile(&mut materialized, legacy);
            if index == default_index {
                *self = materialized;
            } else {
                extra.push((name, materialized));
            }
        }
        Ok(extra)
    }

    pub(crate) fn validate(&self) -> Result<(), SettingsError> {
        if !INTERFACE_SCALE_RANGE.contains(&self.interface_scale) {
            return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                format!(
                    "interface-scale должен быть в диапазоне {}..={}, получено {}",
                    INTERFACE_SCALE_RANGE.start(),
                    INTERFACE_SCALE_RANGE.end(),
                    self.interface_scale
                )
            } else {
                format!(
                    "interface-scale must be {}..={}, got {}",
                    INTERFACE_SCALE_RANGE.start(),
                    INTERFACE_SCALE_RANGE.end(),
                    self.interface_scale
                )
            }));
        }
        if let Some(grid) = self.initial_window_grid {
            for (name, value, range) in [
                ("columns", grid.columns, WindowGrid::COLUMNS),
                ("rows", grid.rows, WindowGrid::ROWS),
            ] {
                if !range.contains(&value) {
                    return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                        format!(
                            "initial-window-grid.{name}: допустимо {}..={}, получено {value}",
                            range.start(),
                            range.end()
                        )
                    } else {
                        format!(
                            "initial-window-grid.{name} must be {}..={}, got {value}",
                            range.start(),
                            range.end()
                        )
                    }));
                }
            }
        }
        validate_font_size(self.font.size)?;
        validate_font_spacing(&self.font)?;
        if let Some(ratio) = self.minimum_contrast {
            if !(1.0..=21.0).contains(&ratio) {
                return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("minimum-contrast {ratio} должен быть от 1 до 21")
                } else {
                    format!("minimum-contrast {ratio} is not between 1 and 21")
                }));
            }
        }
        if let Some(argv) = &self.command {
            if argv.first().is_none_or(|program| program.trim().is_empty()) {
                return Err(SettingsError::Invalid(
                    crate::i18n::text(
                        "command must start with a program name",
                        "command должна начинаться с имени программы",
                    )
                    .into(),
                ));
            }
        }
        if let Some(dir) = &self.working_directory {
            if !dir.is_absolute() {
                return Err(SettingsError::Invalid(
                    crate::i18n::text(
                        "working-directory must be absolute",
                        "working-directory должен быть абсолютным",
                    )
                    .into(),
                ));
            }
        }
        if let Some(lines) = self.scrollback_lines {
            if lines > MAX_SCROLLBACK_LINES {
                return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("scrollback-lines должен быть не больше {MAX_SCROLLBACK_LINES}")
                } else {
                    format!("scrollback-lines must be at most {MAX_SCROLLBACK_LINES}")
                }));
            }
        }
        if !PASTE_TAB_WIDTH_RANGE.contains(&self.paste_tab_width) {
            return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                format!(
                    "paste-tab-width должен быть в диапазоне {}..={}, получено {}",
                    PASTE_TAB_WIDTH_RANGE.start(),
                    PASTE_TAB_WIDTH_RANGE.end(),
                    self.paste_tab_width
                )
            } else {
                format!(
                    "paste-tab-width must be {}..={}, got {}",
                    PASTE_TAB_WIDTH_RANGE.start(),
                    PASTE_TAB_WIDTH_RANGE.end(),
                    self.paste_tab_width
                )
            }));
        }
        crate::tab_title::check(&self.tab_title).map_err(|err| {
            SettingsError::Invalid(if crate::i18n::is_russian() {
                format!("ошибка tab-title: {err}")
            } else {
                format!("tab-title: {err}")
            })
        })?;
        if !CURSOR_BLINK_RANGE.contains(&self.cursor_blink_interval) {
            return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                format!(
                    "cursor-blink-interval должен быть от 100 до 2000, получено {}",
                    self.cursor_blink_interval
                )
            } else {
                format!(
                    "cursor-blink-interval must be between 100 and 2000, got {}",
                    self.cursor_blink_interval
                )
            }));
        }
        if self.autostart_hidden && (!self.tray_icon || !self.autostart) {
            return Err(SettingsError::Invalid(
                crate::i18n::text(
                    "autostart-hidden requires tray-icon and autostart to be enabled",
                    "для autostart-hidden необходимо включить tray-icon и autostart",
                )
                .into(),
            ));
        }
        parse_hex("split-divider-color", &self.split_divider_color)?;
        if !(1.0..=16.0).contains(&self.split_divider_width) {
            return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                format!(
                    "split-divider-width должен быть от 1 до 16, получено {}",
                    self.split_divider_width
                )
            } else {
                format!(
                    "split-divider-width must be between 1 and 16, got {}",
                    self.split_divider_width
                )
            }));
        }
        if self.ssh_file_manager.len() > 512 || self.ssh_file_manager.chars().any(char::is_control)
        {
            return Err(SettingsError::Invalid(
                crate::i18n::text(
                    "ssh-file-manager must be a command, without control characters",
                    "ssh-file-manager должен быть командой без управляющих символов",
                )
                .to_string(),
            ));
        }
        for name in self.shortcuts.keys() {
            if !crate::shortcut::is_action_name(name) {
                return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                    format!("неизвестное действие сочетания клавиш {name:?}")
                } else {
                    format!("unknown shortcut action {name:?}")
                }));
            }
        }
        if self.padding > MAX_PADDING {
            return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
                format!(
                    "padding должен быть не больше {MAX_PADDING}, получено {}",
                    self.padding
                )
            } else {
                format!(
                    "padding must be at most {MAX_PADDING}, got {}",
                    self.padding
                )
            }));
        }
        for (key, value) in [
            ("colors.foreground", &self.colors.foreground),
            ("colors.background", &self.colors.background),
            ("colors.cursor", &self.colors.cursor),
            (
                "colors.selection-background",
                &self.colors.selection_background,
            ),
            (
                "colors.selection-foreground",
                &self.colors.selection_foreground,
            ),
        ] {
            if let Some(value) = value {
                parse_hex(key, value)?;
            }
        }
        Ok(())
    }
}

fn apply_legacy_profile(settings: &mut Settings, legacy: LegacyProfileSettings) {
    if let Some(command) = legacy.command {
        settings.command = Some(command);
    }
    if let Some(dir) = legacy.working_directory {
        settings.working_directory = Some(dir);
    }
    if let Some(lines) = legacy.scrollback_lines {
        settings.scrollback_lines = Some(lines);
    }
    if let Some(family) = legacy.font.family {
        settings.font.family = family;
    }
    if let Some(size) = legacy.font.size {
        settings.font.size = size;
    }
    if let Some(theme) = legacy.theme {
        settings.theme = theme;
    }
    if let Some(adapt) = legacy.adapt_extended_colors {
        settings.adapt_extended_colors = adapt;
    }
    if let Some(contrast) = legacy.minimum_contrast {
        settings.minimum_contrast = Some(contrast);
    }
}

fn validate_font_spacing(font: &FontSettings) -> Result<(), SettingsError> {
    if !LINE_SPACING_RANGE.contains(&font.line_spacing) {
        return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
            format!(
                "font.line-spacing должен быть от -10 до 40, получено {}",
                font.line_spacing
            )
        } else {
            format!(
                "font.line-spacing must be between -10 and 40, got {}",
                font.line_spacing
            )
        }));
    }
    if !LETTER_SPACING_RANGE.contains(&font.letter_spacing) {
        return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
            format!(
                "font.letter-spacing должен быть от -5 до 20, получено {}",
                font.letter_spacing
            )
        } else {
            format!(
                "font.letter-spacing must be between -5 and 20, got {}",
                font.letter_spacing
            )
        }));
    }
    Ok(())
}

fn validate_font_size(size: f32) -> Result<(), SettingsError> {
    if !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size) {
        return Err(SettingsError::Invalid(if crate::i18n::is_russian() {
            format!(
                "размер шрифта должен быть от {MIN_FONT_SIZE} до {MAX_FONT_SIZE}, получено {size}"
            )
        } else {
            format!("font size must be between {MIN_FONT_SIZE} and {MAX_FONT_SIZE}, got {size}")
        }));
    }
    Ok(())
}

/// `$XDG_CONFIG_HOME/korterm/config.yaml`, or `~/.config/korterm/config.yaml`.
/// Relative values are ignored, as the XDG base directory spec requires.
pub fn default_path() -> Option<PathBuf> {
    Some(config_dir()?.join("config.yaml"))
}

/// Directory holding `config.yaml`, `profiles/`, and the `themes/` folder.
pub fn config_dir() -> Option<PathBuf> {
    Some(config_home()?.join("korterm"))
}

pub(crate) fn config_home() -> Option<PathBuf> {
    kor_core::paths::config_home()
}

/// Sets the colours of the legacy `colors:` block on `theme`. The values were checked when the
/// file was read, so a bad value here is not expected.
fn apply_legacy_colors(colors: &ColorSettings, theme: &mut Theme) -> Result<(), SettingsError> {
    if let Some(value) = &colors.foreground {
        theme.foreground = parse_hex("colors.foreground", value)?;
    }
    if let Some(value) = &colors.background {
        theme.background = parse_hex("colors.background", value)?;
    }
    if let Some(value) = &colors.cursor {
        theme.cursor = parse_hex("colors.cursor", value)?;
    }
    if let Some(value) = &colors.selection_background {
        theme.accents.selection_background = Some(parse_hex("colors.selection-background", value)?);
    }
    if let Some(value) = &colors.selection_foreground {
        theme.accents.selection_foreground = Some(parse_hex("colors.selection-foreground", value)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::Rgb;

    fn themes() -> Vec<Theme> {
        Theme::builtin()
    }

    fn to_ansi(c: kor_theme::Rgb) -> Rgb {
        Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }

    #[test]
    fn extended_palette_defaults_resolves_and_round_trips() {
        use alacritty_terminal::{term::color::Colors, vte::ansi::Color};
        let color = |s: &Settings| {
            s.resolved_palette(&themes())
                .unwrap()
                .resolve(Color::Indexed(21), &Colors::default())
        };
        let mut settings = Settings::default();
        assert_eq!(color(&settings), Rgb { r: 0, g: 0, b: 255 });
        settings.adapt_extended_colors = true;
        assert_eq!(color(&settings), to_ansi(Theme::kornord_dark().ansi[12]));
        settings.theme = Theme::dracula().name;
        assert_eq!(color(&settings), to_ansi(Theme::dracula().ansi[12]));
        let saved = serde_yaml_ng::to_string(&settings).unwrap();
        let loaded = Settings::parse(&saved).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(color(&loaded), to_ansi(Theme::dracula().ansi[12]));
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Settings::parse("").unwrap(), Settings::default());
    }

    #[test]
    fn tab_group_settings_default_to_disabled() {
        let settings = Settings::default();
        assert!(!settings.ssh_auto_group);
        assert!(!settings.restore_tabs);
    }

    #[test]
    fn startup_panel_visibility_is_opt_in_and_round_trips() {
        let old = Settings::parse("ssh-manager: true\nai-assistant: true\n").unwrap();
        assert!(!old.ssh_manager_panel_visible);
        assert!(!old.ai_assistant_panel_visible);

        let settings =
            Settings::parse("ssh-manager-panel-visible: true\nai-assistant-panel-visible: true\n")
                .unwrap();
        let saved = serde_yaml_ng::to_string(&settings).unwrap();
        let loaded = Settings::parse(&saved).unwrap();
        assert!(loaded.ssh_manager_panel_visible);
        assert!(loaded.ai_assistant_panel_visible);
        assert!(!loaded.ssh_manager);
        assert!(!loaded.ai_assistant);
    }

    #[test]
    fn old_configuration_keeps_tab_group_settings_disabled() {
        let settings = Settings::parse(
            "theme: Dracula\nssh-manager: true\nssh-file-manager: nautilus\nconfirm-close: false\n",
        )
        .unwrap();
        assert!(!settings.ssh_auto_group);
        assert!(!settings.restore_tabs);
        assert_eq!(settings.theme, "Dracula");
        assert_eq!(settings.ssh_file_manager, "nautilus");
        assert!(!settings.confirm_close);
    }

    #[test]
    fn tab_group_settings_round_trip_independently() {
        for ssh_auto_group in [false, true] {
            for restore_tabs in [false, true] {
                let text =
                    format!("ssh-auto-group: {ssh_auto_group}\nrestore-tabs: {restore_tabs}\n");
                let settings = Settings::parse(&text).unwrap();
                assert_eq!(settings.ssh_auto_group, ssh_auto_group);
                assert_eq!(settings.restore_tabs, restore_tabs);
                let saved = serde_yaml_ng::to_string(&settings).unwrap();
                assert!(saved.contains(&format!("ssh-auto-group: {ssh_auto_group}\n")));
                assert!(saved.contains(&format!("restore-tabs: {restore_tabs}\n")));
                assert_eq!(Settings::parse(&saved).unwrap(), settings);
            }
        }
    }

    #[test]
    fn default_theme_is_kornord_dark() {
        assert_eq!(
            Settings::default()
                .resolved_palette(&themes())
                .unwrap()
                .background,
            to_ansi(Theme::kornord_dark().background)
        );
    }

    #[test]
    fn partial_file_overrides_only_given_keys() {
        let s = Settings::parse("font:\n  size: 18\n").unwrap();
        assert_eq!(s.font.size, 18.0);
        assert_eq!(s.font.family, FontSettings::default().family);
        assert_eq!(s.theme, "Kornord Dark");
    }

    #[test]
    fn minimum_contrast_overrides_the_theme_and_is_checked() {
        let themes = Theme::builtin();
        let s = Settings::parse("theme: Kornord Dark\nminimum-contrast: 3\n").unwrap();
        let palette = s.resolved_palette(&themes).unwrap();
        assert_eq!(palette.minimum_contrast, 3.0);
        let s = Settings::parse("theme: Kornord Light\n").unwrap();
        let palette = s.resolved_palette(&themes).unwrap();
        assert_eq!(palette.minimum_contrast, 4.0);
        assert!(Settings::parse("minimum-contrast: 30\n").is_err());
    }

    #[test]
    fn language_defaults_to_system_and_accepts_explicit_choices() {
        assert_eq!(Settings::default().language, LanguagePreference::System);
        assert_eq!(
            Settings::parse("").unwrap().language,
            LanguagePreference::System
        );
        assert_eq!(
            Settings::parse("language: ru\n").unwrap().language,
            LanguagePreference::Russian
        );
        assert_eq!(
            Settings::parse("language: en\n").unwrap().language,
            LanguagePreference::English
        );
        assert!(Settings::parse("language: french\n").is_err());
    }

    #[test]
    fn ai_assistant_can_be_enabled() {
        let settings = Settings::parse("ai-assistant: true\n").unwrap();
        assert!(settings.ai_assistant);
    }

    #[test]
    fn interface_colors_default_to_the_terminal_theme() {
        assert_eq!(
            Settings::default().interface_colors,
            InterfaceColors::Terminal
        );
        assert_eq!(
            Settings::parse("").unwrap().interface_colors,
            InterfaceColors::Terminal
        );
        let s = Settings::parse("interface-colors: gtk\n").unwrap();
        let saved = serde_yaml_ng::to_string(&s).unwrap();
        assert_eq!(
            Settings::parse(&saved).unwrap().interface_colors,
            InterfaceColors::Gtk
        );
        assert!(Settings::parse("interface-colors: dark\n").is_err());
    }

    #[test]
    fn the_old_name_nord_finds_kornord_dark() {
        let text = "theme: Nord\nprofiles:\n  - name: a\n    theme: Nord\n";
        let settings = Settings::parse(text).unwrap();
        let themes = themes();
        let palette = settings.resolved_palette(&themes).unwrap();
        assert_eq!(
            palette.background,
            to_ansi(Theme::kornord_dark().background)
        );
        let plain = Settings::parse("theme: Nord\n").unwrap();
        let palette = plain.resolved_palette(&themes).unwrap();
        assert_eq!(
            palette.background,
            to_ansi(Theme::kornord_dark().background)
        );
    }

    #[test]
    fn color_overrides_apply_on_top_of_theme() {
        let text = "theme: Dracula\ncolors:\n  background: \"#102030\"\n";
        let mut settings = Settings::parse(text).unwrap();
        let mut themes = themes();
        settings.migrate_legacy_colors(&mut themes).unwrap();
        let palette = settings.resolved_palette(&themes).unwrap();
        assert_eq!(
            palette.background,
            Rgb {
                r: 0x10,
                g: 0x20,
                b: 0x30
            }
        );
        assert_eq!(palette.foreground, to_ansi(Theme::dracula().foreground));
    }

    #[test]
    fn unknown_theme_is_an_error_when_resolving() {
        let s = Settings::parse("theme: Missing\n").unwrap();
        assert!(s.resolved_palette(&themes()).is_err());
    }

    #[test]
    fn legacy_profiles_fold_default_and_extract_extra_profiles() {
        let text = "\
font:
  size: 12
theme: Nord
default_profile: Work
profiles:
  - name: Plain
    scrollback_lines: 2500
  - name: Work
    working_directory: /srv/work
    theme: Dracula
    font:
      size: 16
";
        let (main, extra) = Settings::parse_with_legacy(text).unwrap();
        assert_eq!(main.font.size, 16.0);
        assert_eq!(main.font.family, FontSettings::default().family);
        assert_eq!(
            main.resolved_palette(&themes()).unwrap().background,
            to_ansi(Theme::dracula().background)
        );
        assert_eq!(main.working_directory, Some(PathBuf::from("/srv/work")));

        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].0, "Plain");
        assert_eq!(extra[0].1.font.size, 12.0);
        assert_eq!(extra[0].1.scrollback_lines, Some(2500));
        assert_eq!(
            extra[0].1.resolved_palette(&themes()).unwrap().background,
            to_ansi(Theme::kornord_dark().background)
        );

        let serialized = serde_yaml_ng::to_string(&main).unwrap();
        assert!(!serialized.contains("profiles:"));
        assert!(!serialized.contains("default_profile"));
    }

    #[test]
    fn command_splits_into_program_and_arguments() {
        let top = Settings::parse(
            "command: [bash, -l]\nworking-directory: /srv/app\nscrollback-lines: 5000\n",
        )
        .unwrap();
        assert_eq!(
            top.resolved_command(),
            Some(("bash".into(), vec!["-l".into()]))
        );
        assert_eq!(top.working_directory, Some(PathBuf::from("/srv/app")));
        assert_eq!(top.resolved_scrollback(), 5000);

        let legacy =
            Settings::parse("profiles:\n  - name: Login\n    command: [zsh, -l]\n").unwrap();
        assert_eq!(
            legacy.resolved_command(),
            Some(("zsh".into(), vec!["-l".into()]))
        );
    }

    #[test]
    fn duplicate_or_empty_legacy_profile_names_are_rejected() {
        assert!(Settings::parse("profiles:\n  - name: A\n  - name: A\n").is_err());
        assert!(Settings::parse("profiles:\n  - name: \" \"\n").is_err());
    }

    #[test]
    fn unknown_legacy_default_profile_is_rejected() {
        assert!(Settings::parse("default_profile: Nope\nprofiles:\n  - name: A\n").is_err());
    }

    #[test]
    fn relative_working_directory_is_rejected() {
        assert!(Settings::parse("working-directory: src\n").is_err());
        assert!(Settings::parse("profiles:\n  - name: A\n    working_directory: src\n").is_err());
    }

    #[test]
    fn the_file_manager_is_a_plain_program_name() {
        for bad in ["a\nb", "x\u{7}", &"x".repeat(600)] {
            let text = format!("ssh-file-manager: {bad:?}\n");
            assert!(Settings::parse(&text).is_err(), "{bad:?}");
        }
        assert!(Settings::parse("ssh-file-manager: nautilus\n").is_ok());
    }

    #[test]
    fn a_shortcut_can_be_given_empty_to_turn_it_off() {
        let s = Settings::parse("shortcuts:\n  toggle-hosts: ''\n  about: F3\n").unwrap();
        assert_eq!(s.shortcuts["toggle-hosts"], "");
        assert!(Settings::parse("shortcuts:\n  no-such-action: F3\n").is_err());
    }

    #[test]
    fn a_legacy_window_toggle_is_ignored_without_losing_other_shortcuts() {
        let s = Settings::parse("shortcuts:\n  toggle-window: '<Primary>grave'\n  about: F3\n")
            .unwrap();
        assert_eq!(s.shortcuts, BTreeMap::from([("about".into(), "F3".into())]));
    }

    #[test]
    fn the_quick_commands_bar_can_be_given_a_key() {
        let s = Settings::parse("shortcuts:\n  toggle-quick-bar: F4\n").unwrap();
        assert_eq!(s.shortcuts["toggle-quick-bar"], "F4");
    }

    #[test]
    fn pass_function_keys_defaults_false_and_parses_true() {
        assert!(!Settings::default().pass_function_keys_to_terminal);
        let s = Settings::parse("pass-function-keys-to-terminal: true\n").unwrap();
        assert!(s.pass_function_keys_to_terminal);
    }

    #[test]
    fn unknown_key_is_rejected() {
        assert!(Settings::parse("fnot:\n  size: 14\n").is_err());
        assert!(Settings::parse("font:\n  sise: 14\n").is_err());
        assert!(Settings::parse("profiles:\n  - name: A\n    shel: x\n").is_err());
    }

    #[test]
    fn legacy_colors_move_into_copies_of_the_themes_in_use() {
        let text = "theme: Dracula\nprofiles:\n  - name: a\n    theme: Nord\n  - name: b\ncolors:\n  background: \"#102030\"\n";
        let (mut settings, mut extra) = Settings::parse_with_legacy(text).unwrap();
        let mut themes = themes();
        let mut written = settings.migrate_legacy_colors(&mut themes).unwrap();
        for (_, profile) in &mut extra {
            written.extend(profile.migrate_legacy_colors(&mut themes).unwrap());
        }

        let mut names: Vec<&str> = written.iter().map(|t| t.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Dracula (migrated)", "Nord (migrated)"]);
        assert!(written
            .iter()
            .all(|t| t.background == kor_theme::Rgb::new(0x10, 0x20, 0x30)));
    }

    #[test]
    fn non_regular_and_oversized_config_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Settings::load_existing_with_legacy(dir.path()).is_err());
        let missing = dir.path().join("missing.yaml");
        assert!(Settings::load_existing_with_legacy(&missing).is_err());
        let big = dir.path().join("big.yaml");
        std::fs::write(&big, vec![b' '; (MAX_CONFIG_BYTES + 1) as usize]).unwrap();
        assert!(Settings::load_existing_with_legacy(&big).is_err());
    }

    #[test]
    fn advanced_paste_settings_round_trip() {
        let set = Settings::parse(
            "paste-confirm: true\npaste-indent: spaces-to-tabs\npaste-tab-width: 8\npaste-crlf-to-lf: false\n",
        )
        .unwrap();
        assert!(set.paste_confirm);
        assert_eq!(set.paste_indent, crate::paste::Indent::SpacesToTabs);
        assert_eq!(set.paste_tab_width, 8);
        assert!(!set.paste_crlf_to_lf);
    }

    #[test]
    fn advanced_paste_rejects_unknown_indent_and_bad_width() {
        assert!(Settings::parse("paste-indent: both\n").is_err());
        assert!(Settings::parse("paste-tab-width: 0\n").is_err());
        assert!(Settings::parse("paste-tab-width: 17\n").is_err());
    }

    #[test]
    fn tab_title_template_is_checked_on_load() {
        let settings = Settings::parse("tab-title: \"{cwd-name}\"\n").unwrap();
        assert_eq!(settings.tab_title, "{cwd-name}");
        assert!(Settings::parse("tab-title: \"{nope}\"\n").is_err());
    }

    #[test]
    fn copy_on_select_accepts_false_and_rejects_unknown() {
        assert_eq!(
            Settings::parse("copy-on-select: false\n")
                .unwrap()
                .copy_on_select,
            CopyOnSelect::Off
        );
        assert_eq!(
            Settings::parse("copy-on-select: primary\n")
                .unwrap()
                .copy_on_select,
            CopyOnSelect::Primary
        );
        assert!(Settings::parse("copy-on-select: yes\n").is_err());
        assert!(Settings::parse("copy-on-select: true\n").is_err());
    }

    #[test]
    fn cursor_style_rejects_unknown_shape() {
        assert!(Settings::parse("cursor-style: beam\n").is_err());
    }

    #[test]
    fn negative_animation_and_bad_divider_color_are_rejected() {
        assert!(Settings::parse("split-divider-color: \"#zzz\"\n").is_err());
        assert!(Settings::parse("split-divider-width: 0\n").is_err());
        assert!(Settings::parse("split-divider-width: 17\n").is_err());
        assert!(Settings::parse("split-divider-width: 6\n").is_ok());
    }

    #[test]
    fn removed_quick_terminal_keys_still_load_and_are_not_written_back() {
        let s = Settings::parse(
            "quick-terminal: true\nquick-terminal-height: 35\nquick-terminal-animation-duration: 0\n",
        )
        .unwrap();
        let text = serde_yaml_ng::to_string(&s).unwrap();
        assert!(!text.contains("quick-terminal"));
    }

    #[test]
    fn defaults_match_the_agreed_values() {
        let s = Settings::default();
        assert!(!s.tray_icon);
        assert!(!s.autostart);
        assert!(!s.autostart_hidden);
        assert!(s.confirm_close);
        assert!(!s.double_click_empty_tab_bar_new_tab);
        assert!(!s.middle_click_tab_close);
        assert!(!s.ssh_manager);
        assert_eq!(s.ssh_file_manager, "");
        assert!(!s.quick_commands);
        assert!(!s.quick_commands_bar_visible);
        assert!(!s.session_recording);
        assert!(!s.record_always);
        assert!(!s.ai_assistant);
        assert_eq!(s.copy_on_select, CopyOnSelect::Off);
        assert_eq!(s.cursor_style, CursorStyle::Block);
        assert!(s.cursor_style_blink);
        assert_eq!(s.split_divider_color, "#88c0d0");
        assert!(s.selection_word_chars.contains(' '));
        assert!(s.selection_word_chars.contains('='));
        assert!(s.selection_word_chars.contains('@'));
    }

    #[test]
    fn missing_file_gives_defaults() {
        let path = std::env::temp_dir().join("korterm-missing-config-test.yaml");
        let _ = std::fs::remove_file(&path);
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    }

    #[test]
    fn non_finite_or_out_of_range_sizes_use_the_fallback() {
        assert_eq!(
            parse_font_name("Mono NaN"),
            Some(("Mono NaN".to_string(), 14.0))
        );
        assert_eq!(
            parse_font_name("Mono inf"),
            Some(("Mono inf".to_string(), 14.0))
        );
        assert_eq!(
            parse_font_name("Mono 200"),
            Some(("Mono 200".to_string(), 14.0))
        );
    }

    #[test]
    fn desktop_font_description_is_split_into_family_and_size() {
        assert_eq!(
            parse_font_name("DejaVu Sans Mono 11"),
            Some(("DejaVu Sans Mono".to_string(), 11.0))
        );
        assert_eq!(
            parse_font_name("Monospace"),
            Some(("Monospace".to_string(), 14.0))
        );
        assert_eq!(
            parse_font_name("Mono 500"),
            Some(("Mono 500".to_string(), 14.0))
        );
        assert_eq!(parse_font_name("   "), None);
    }

    #[test]
    fn invalid_settings_are_not_saved() {
        let path = std::env::temp_dir().join("korterm-save-invalid-test.yaml");
        let _ = std::fs::remove_file(&path);
        let mut settings = Settings::default();
        settings.font.size = f32::NAN;
        assert!(settings.save(&path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn saved_settings_load_back_unchanged() {
        let dir = std::env::temp_dir().join("korterm-save-roundtrip-test");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.yaml");
        let settings = Settings {
            copy_on_select: CopyOnSelect::Primary,
            font: FontSettings {
                size: 11.5,
                ..FontSettings::default()
            },
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_through_a_symlink_updates_the_target_and_keeps_the_link() {
        let dir = std::env::temp_dir().join("korterm-save-symlink-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("dotfiles-config.yaml");
        let link = dir.join("config.yaml");
        std::fs::write(&target, "font:\n  size: 9\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let settings = Settings {
            font: FontSettings {
                size: 12.0,
                ..FontSettings::default()
            },
            ..Settings::default()
        };
        settings.save(&link).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(Settings::load(&target).unwrap().font.size, 12.0);
        assert!(target.with_extension("yaml.bak").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn padding_bell_and_scrolling_keys_parse() {
        let s = Settings::parse("padding: 8\nbell: none\nscroll-on-keystroke: false\n").unwrap();
        assert_eq!(s.padding, 8);
        assert_eq!(s.bell, BellStyle::None);
        assert!(!s.scroll_on_keystroke);
        assert!(Settings::parse("padding: 100\n").is_err());
        assert!(Settings::parse("bell: loud\n").is_err());
    }

    #[test]
    fn hide_single_tab_bar_defaults_on_and_respects_opt_out() {
        assert!(Settings::parse("{}").unwrap().hide_single_tab_bar);
        let settings = Settings::parse("hide-single-tab-bar: false\n").unwrap();
        let saved = serde_yaml_ng::to_string(&settings).unwrap();
        assert!(!Settings::parse(&saved).unwrap().hide_single_tab_bar);
    }

    #[test]
    fn tray_badge_defaults_to_none_and_round_trips() {
        assert_eq!(
            Settings::parse("tray-icon: true\n")
                .unwrap()
                .tray_badge_color,
            TrayBadgeColor::None
        );
        for (name, color) in [
            ("none", TrayBadgeColor::None),
            ("blue", TrayBadgeColor::Blue),
            ("green", TrayBadgeColor::Green),
            ("yellow", TrayBadgeColor::Yellow),
            ("orange", TrayBadgeColor::Orange),
            ("red", TrayBadgeColor::Red),
            ("purple", TrayBadgeColor::Purple),
        ] {
            let settings = Settings::parse(&format!("tray-badge-color: {name}\n")).unwrap();
            assert_eq!(settings.tray_badge_color, color);
            let saved = serde_yaml_ng::to_string(&settings).unwrap();
            assert_eq!(Settings::parse(&saved).unwrap().tray_badge_color, color);
        }
        assert!(Settings::parse("tray-badge-color: invalid\n").is_err());
    }

    #[test]
    fn tray_icon_style_defaults_to_color_and_round_trips() {
        let legacy = Settings::parse("tray-icon: true\n").unwrap();
        assert_eq!(legacy.tray_icon_style, TrayIconStyle::Color);
        for (value, style) in [
            ("color", TrayIconStyle::Color),
            ("light", TrayIconStyle::Light),
            ("dark", TrayIconStyle::Dark),
        ] {
            let settings = Settings::parse(&format!("tray-icon-style: {value}\n")).unwrap();
            assert_eq!(settings.tray_icon_style, style);
            let saved = serde_yaml_ng::to_string(&settings).unwrap();
            assert!(saved.contains(&format!("tray-icon-style: {value}\n")));
            let reloaded = Settings::parse(&saved).unwrap();
            assert_eq!(reloaded.tray_icon_style, style);
            assert!(!reloaded.tray_icon);
        }
        assert!(Settings::parse("tray-icon-style: auto\n").is_err());
    }

    #[test]
    fn initial_window_grid_defaults_validates_and_round_trips() {
        let defaults = Settings::parse("{}").unwrap();
        assert_eq!(defaults.initial_window_grid, None);
        assert!(!serde_yaml_ng::to_string(&defaults)
            .unwrap()
            .contains("initial-window-grid"));
        let settings = Settings::parse("initial-window-grid: {columns: 120, rows: 35}").unwrap();
        assert_eq!(
            settings.initial_window_grid,
            Some(WindowGrid {
                columns: 120,
                rows: 35
            })
        );
        assert_eq!(
            Settings::parse(&serde_yaml_ng::to_string(&settings).unwrap()).unwrap(),
            settings
        );
        for (columns, rows) in [(19, 24), (501, 24), (80, 4), (80, 201)] {
            assert!(Settings::parse(&format!(
                "initial-window-grid: {{columns: {columns}, rows: {rows}}}"
            ))
            .is_err());
        }
    }

    #[test]
    fn interface_scale_defaults_and_validates() {
        assert_eq!(Settings::default().interface_scale, 100);
        assert_eq!(interface_dpi(600 * 1024, 200), 1024 * 1024);
        assert_eq!(interface_dpi(-1, 150), 144 * 1024);
        assert_eq!(dpi_scale_percent(-1), 100);
        assert_eq!(dpi_scale_percent(0), 100);
        assert_eq!(dpi_scale_percent(96 * 1024), 100);
        assert_eq!(dpi_scale_percent(120 * 1024), 125);
        assert_eq!(dpi_scale_percent(144 * 1024), 150);
        assert_eq!(dpi_scale_percent(192 * 1024), 200);
        assert!(!serde_yaml_ng::to_string(&Settings::default())
            .unwrap()
            .contains("interface-scale"));
        assert_eq!(
            Settings::parse("interface-scale: 75\n")
                .unwrap()
                .interface_scale,
            75
        );
        assert_eq!(
            Settings::parse("interface-scale: 125\n")
                .unwrap()
                .interface_scale,
            125
        );
        assert_eq!(
            Settings::parse("interface-scale: 200\n")
                .unwrap()
                .interface_scale,
            200
        );
        assert!(Settings::parse("interface-scale: 74\n").is_err());
        assert!(Settings::parse("interface-scale: 201\n").is_err());
    }

    #[test]
    fn native_window_frame_defaults_false_and_round_trips() {
        let defaults = Settings::parse("{}").unwrap();
        assert!(!defaults.native_window_frame);
        let settings = Settings::parse("native-window-frame: true\n").unwrap();
        assert!(settings.native_window_frame);
        let serialized = serde_yaml_ng::to_string(&settings).unwrap();
        assert!(serialized.contains("native-window-frame: true"));
        assert_eq!(Settings::parse(&serialized).unwrap(), settings);
    }

    #[test]
    fn protect_scrollback_defaults_true_and_round_trips() {
        let defaults = Settings::parse("{}").unwrap();
        assert!(defaults.protect_scrollback);
        assert!(Settings::default().protect_scrollback);
        let settings = Settings::parse("protect-scrollback: false\n").unwrap();
        assert!(!settings.protect_scrollback);
        let serialized = serde_yaml_ng::to_string(&settings).unwrap();
        assert!(serialized.contains("protect-scrollback: false"));
        assert_eq!(Settings::parse(&serialized).unwrap(), settings);
    }

    #[test]
    fn save_creates_private_parent_dir_and_bounded_reader_rejects_oversized_and_dir() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("private/sub");
        let path = nested.join("config.yaml");
        Settings::default().save(&path).unwrap();
        let mode = std::fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);

        assert!(read_bounded_regular_file(&nested, 1024).is_err());

        let oversized = dir.path().join("huge.yaml");
        std::fs::write(&oversized, vec![b'a'; 128]).unwrap();
        assert!(read_bounded_regular_file(&oversized, 64).is_err());
    }
}
