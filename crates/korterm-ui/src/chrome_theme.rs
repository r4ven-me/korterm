//! The colours of the window's own parts (tab strip, side panels, bars, menus). They come from
//! the GTK theme of the desktop, or from the theme of the default profile (`interface-colors`).
//!
//! Each module keeps its CSS as a constant written with Nord colours. This module recolours that
//! text for the active theme and keeps one provider for each module, replacing the providers when
//! the theme changes. For Kornord Dark in `terminal` mode the text does not change.

use std::cell::RefCell;

use alacritty_terminal::vte::ansi::Rgb;
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use korterm_render::Theme;

use crate::settings::InterfaceColors;

/// Nord's accent colours and the ANSI slot of the active theme that replaces each one.
const NORD_ACCENTS: [(&str, usize); 9] = [
    ("#bf616a", 1),
    ("#a3be8c", 2),
    ("#b5d49b", 10),
    ("#ebcb8b", 3),
    ("#81a1c1", 4),
    ("#b48ead", 5),
    ("#88c0d0", 6),
    ("#8fbcbb", 14),
    ("#ff7b72", 9),
];
const CONTRAST_TEXT_TOKEN: &str = "#fdfdfd";
const CONTRAST_ERROR_TOKEN: &str = "#fdfdfe";
const CONTRAST_ERROR_HOVER_TOKEN: &str = "#fdfdff";
const CONTRAST_SELECTION_TOKEN: &str = "#fcfdfd";
const SESSION_GREEN_TOKEN: &str = "#fcfcfc";
const SESSION_GREEN_TEXT_TOKEN: &str = "#fcfcfb";
const TAB_ACTIVE_TEXT_TOKEN: &str = "#fbfdff";
const TAB_INACTIVE_TEXT_TOKEN: &str = "#fbfdfe";
const TAB_HOVER_TEXT_TOKEN: &str = "#fbfdfd";
const TAB_ACTIVE_CLOSE_TOKEN: &str = "#fbfdfc";
const TAB_INACTIVE_CLOSE_TOKEN: &str = "#fbfdfb";
const TAB_CLOSE_HOVER_BG_TOKEN: &str = "#fbfdfa";
const TAB_CLOSE_HOVER_ACTIVE_BG_TOKEN: &str = "#fbfdf9";
const TAB_CLOSE_HOVER_FG_TOKEN: &str = "#fbfdf8";
const CONFIRM_RUN_TEXT_TOKEN: &str = "#fbfdf7";
const CONFIRM_BADGE_ICON_TOKEN: &str = "#fbfdf6";
const CONFIRM_TEXT_TOKEN: &str = "#fbfdf5";
const CONFIRM_DESTRUCTIVE_TEXT_TOKEN: &str = "#fbfdf4";
const MODAL_DIM_TEXT_TOKEN: &str = "#fbfdf3";
const MODAL_HEADING_TEXT_TOKEN: &str = "#fbfdf2";
const CONFIRM_RUN_HOVER_TEXT_TOKEN: &str = "#fbfdf1";
const MODAL_ERROR_TEXT_TOKEN: &str = "#fbfdf0";
const MODAL_DESTRUCTIVE_HOVER_TEXT_TOKEN: &str = "#fbfcee";
const AI_AGENT_TOGGLE_TEXT_TOKEN: &str = "#fbfced";
const AI_AGENT_TOGGLE_HOVER_TEXT_TOKEN: &str = "#fbfcec";
const AI_RUN_ACCENT_TOKEN: &str = "#fbfceb";
const AI_RUN_TEXT_TOKEN: &str = "#fbfcea";
const HEADER_HOVER_TEXT_TOKEN: &str = "#fbfce9";
const HEADER_CHECKED_TEXT_TOKEN: &str = "#fbfce8";
const SWITCH_OFF_TRACK_TOKEN: &str = "#fbfce7";
const SWITCH_OFF_HOVER_TOKEN: &str = "#fbfce6";
const SWITCH_ON_TRACK_TOKEN: &str = "#fbfce5";
const SWITCH_ON_HOVER_TOKEN: &str = "#fbfce4";
const SWITCH_KNOB_TOKEN: &str = "#fbfce3";
const AI_BUBBLE_TEXT_TOKEN: &str = "#fbfce2";
const QUICK_DROP_TEXT_TOKEN: &str = "#fbfce1";
const PANEL_DIM_TEXT_TOKEN: &str = "#fbfce0";
const PANEL_ERROR_TEXT_TOKEN: &str = "#fbfcdf";
const GTK_PANEL_OPEN_BG_TOKEN: &str = "#fbfcde";
const GTK_ACTIVE_TAB_BG_TOKEN: &str = "#fbfcdd";
const GTK_ACTIVE_TAB_BORDER_TOKEN: &str = "#fbfcdc";
const GTK_ACTIVE_TAB_HOVER_BG_TOKEN: &str = "#fbfcdb";
const GTK_ACTIVE_TAB_HOVER_BORDER_TOKEN: &str = "#fbfcda";
const MODAL_WARNING_TEXT_TOKEN: &str = "#fbfcd9";

struct Registered {
    css: &'static str,
    provider: gtk4::CssProvider,
    /// Whether the module is coloured from the terminal theme in every `interface-colors` mode.
    terminal_palette: bool,
}

struct State {
    /// The theme of the default profile.
    terminal: Theme,
    /// The terminal theme the installed modules were last coloured from.
    applied_terminal: Theme,
    mode: InterfaceColors,
    /// Whether new windows and dialogs use the desktop's native window frame instead of CSD.
    native_frame: bool,
    /// What the modules are coloured from now.
    effective: Theme,
    modules: Vec<Registered>,
    watching: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        terminal: Theme::kornord_dark(),
        applied_terminal: Theme::kornord_dark(),
        mode: InterfaceColors::Terminal,
        native_frame: false,
        effective: Theme::kornord_dark(),
        modules: Vec::new(),
        watching: false,
    });
}

/// The colours of the GTK theme that the interface needs. A colour the theme does not define is
/// `None`, and the terminal theme supplies it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GtkColors {
    pub background: Option<Rgb>,
    pub foreground: Option<Rgb>,
    pub error: Option<Rgb>,
    pub success: Option<Rgb>,
    pub warning: Option<Rgb>,
    pub selected: Option<Rgb>,
}

/// A theme for the interface made of `terminal` with the GTK theme's colours put over it: its
/// background and foreground are the ends of the ramp the surfaces sit on, and its accents
/// (red, green, yellow, blue and cyan) are the theme's error, success, warning and selection
/// colours.
pub fn gtk_theme(terminal: &Theme, colors: &GtkColors) -> Theme {
    let mut theme = terminal.clone();
    if let Some(colour) = colors.background {
        theme.background = colour;
    }
    if let Some(colour) = colors.foreground {
        theme.foreground = colour;
    }
    for (slots, colour) in [
        (&[1, 9][..], colors.error),
        (&[2][..], colors.success),
        (&[3][..], colors.warning),
        (&[4, 6][..], colors.selected),
    ] {
        if let Some(colour) = colour {
            for &slot in slots {
                theme.ansi[slot] = colour;
            }
        }
    }
    theme
}

/// Reads the colours from the GTK theme that is in force now. `None` without a display.
#[allow(deprecated)]
fn read_gtk_colors() -> Option<GtkColors> {
    gdk::Display::default()?;
    let probe = gtk4::Label::new(None);
    let context = probe.style_context();
    let look = |name: &str| context.lookup_color(name);
    let background = look("theme_bg_color")
        .or_else(|| look("bg_color"))
        .map(|c| rgba_to_rgb(c, None));
    let over = |name: &str| look(name).map(|c| rgba_to_rgb(c, background));
    Some(GtkColors {
        background,
        foreground: over("theme_fg_color")
            .or_else(|| over("fg_color"))
            .or_else(|| over("theme_text_color")),
        error: over("error_color"),
        success: over("success_color"),
        warning: over("warning_color"),
        selected: over("theme_selected_bg_color"),
    })
}

/// The opaque colour of `colour`. A translucent colour is blended over `backdrop`, so that
/// `rgba(0, 0, 0, 0.87)` on a light theme reads as the dark grey it looks like on screen.
/// Without a backdrop the colour is taken as it is.
fn rgba_to_rgb(colour: gdk::RGBA, backdrop: Option<Rgb>) -> Rgb {
    let channel = |v: f32, under: Option<u8>| -> u8 {
        let under = f32::from(under.unwrap_or(0));
        let a = if backdrop.is_some() {
            colour.alpha()
        } else {
            1.0
        };
        ((v * 255.0) * a + under * (1.0 - a))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb {
        r: channel(colour.red(), backdrop.map(|b| b.r)),
        g: channel(colour.green(), backdrop.map(|b| b.g)),
        b: channel(colour.blue(), backdrop.map(|b| b.b)),
    }
}

fn effective_theme(terminal: &Theme, mode: InterfaceColors) -> Theme {
    match mode {
        InterfaceColors::Gtk => read_gtk_colors()
            .map_or_else(|| terminal.clone(), |colors| gtk_theme(terminal, &colors)),
        _ => terminal.clone(),
    }
}

/// `css` with each `#rrggbb` colour replaced by the colour that plays its part in `theme`.
/// A bright accent of Nord becomes the theme's ANSI colour of the same hue, and any other colour
/// (a surface, a border, text) is put on the theme's ramp from background to foreground.
pub fn recolor(css: &str, theme: &Theme) -> String {
    let mut out = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && i + 7 <= bytes.len() {
            let digits = &css[i + 1..i + 7];
            let boundary = bytes.get(i + 7).is_none_or(|b| !b.is_ascii_hexdigit());
            if boundary && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                if let Ok(value) = u32::from_str_radix(digits, 16) {
                    let colour = replacement(&digits.to_ascii_lowercase(), value, theme);
                    out.push_str(&format!(
                        "#{:02x}{:02x}{:02x}",
                        colour.r, colour.g, colour.b
                    ));
                    i += 7;
                    continue;
                }
            }
        }
        let ch = css[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8().max(1);
    }
    out
}

fn replacement(digits: &str, value: u32, theme: &Theme) -> Rgb {
    let hex = format!("#{digits}");
    let panel_surfaces = ["#343b49", "#434c5e", "#3b4252"]
        .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
    let tab_inactive_surfaces = ["#2e3440", "#343b49", "#3a4252", "#3b4252"]
        .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
    let tab_active_surfaces = ["#4c566a", "#556076", "#434c5e", "#5b6780"]
        .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
    let tab_hover_surfaces = ["#3c4454", "#4c566a", "#556076", "#434c5e"]
        .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
    let white = Rgb {
        r: 255,
        g: 255,
        b: 255,
    };
    let neutral = |hex| theme.from_nord_neutral(parse_rgb(hex));
    let canonical =
        theme.background == parse_rgb("#2e3440") && theme.foreground == parse_rgb("#d8dee9");
    let reference_gtk =
        theme.background == parse_rgb("#434c5e") && theme.foreground == parse_rgb("#d8dee9");
    let reference_tints = canonical || reference_gtk;
    // These GTK-only states keep the shades previously rendered on Kornord-dark.
    // Other desktop palettes still use the neutral ramp, including on light GTK themes.
    let gtk_state = |nord, previous| {
        if reference_gtk {
            parse_rgb(previous)
        } else {
            neutral(nord)
        }
    };
    let tint = |hex, slot: usize, opacity| {
        if reference_tints {
            parse_rgb(hex)
        } else {
            blend_rgb(theme.ansi[slot], neutral("#3b4252"), opacity)
        }
    };
    let bubbles = || [tint("#466c59", 2, 0.24), tint("#486278", 4, 0.24)];
    let drop_bg = || tint("#526b7a", 6, 0.35);
    match hex.as_str() {
        GTK_PANEL_OPEN_BG_TOKEN => return gtk_state("#434c5e", "#556177"),
        GTK_ACTIVE_TAB_BG_TOKEN => return gtk_state("#4c566a", "#5d6981"),
        GTK_ACTIVE_TAB_BORDER_TOKEN => return gtk_state("#6e7b94", "#7b89a3"),
        GTK_ACTIVE_TAB_HOVER_BG_TOKEN => return gtk_state("#556076", "#65728a"),
        GTK_ACTIVE_TAB_HOVER_BORDER_TOKEN => return gtk_state("#7b89a4", "#8695b0"),
        "#5e81ac" if !canonical => return blend_rgb(theme.ansi[4], neutral("#4c566a"), 0.5),
        "#466c59" => return bubbles()[0],
        "#486278" => return bubbles()[1],
        "#668f77" => return tint("#668f77", 2, 0.45),
        "#6987a0" => return tint("#6987a0", 4, 0.45),
        "#c5dfce" | "#c8d9e8" => {
            let user = hex == "#c5dfce";
            let base = if reference_tints {
                parse_rgb(&hex)
            } else {
                theme.ansi[if user { 2 } else { 4 }]
            };
            return contrast_color(base, &[bubbles()[usize::from(!user)]], 4.5);
        }
        "#526b7a" => return drop_bg(),
        AI_BUBBLE_TEXT_TOKEN => return contrast_color(theme.foreground, &bubbles(), 4.5),
        PANEL_DIM_TEXT_TOKEN => return contrast_color(neutral("#c5ccd9"), &panel_surfaces, 4.5),
        PANEL_ERROR_TEXT_TOKEN => return contrast_color(theme.ansi[1], &panel_surfaces, 4.5),
        QUICK_DROP_TEXT_TOKEN => return contrast_color(theme.foreground, &[drop_bg()], 4.5),
        SWITCH_OFF_TRACK_TOKEN | SWITCH_OFF_HOVER_TOKEN => {
            let base = neutral(if hex == SWITCH_OFF_TRACK_TOKEN {
                "#5b667e"
            } else {
                "#66738e"
            });
            return contrast_color(base, &[neutral("#343b49")], 1.2);
        }
        SWITCH_ON_TRACK_TOKEN | SWITCH_ON_HOVER_TOKEN => {
            let accent = theme.ansi[if hex == SWITCH_ON_TRACK_TOKEN { 4 } else { 6 }];
            // Some ANSI palettes straddle middle grey. Tune the track rather than making
            // the same knob alternate between light and dark as the pointer moves.
            return contrast_color(accent, &[theme.background], 3.0);
        }
        SWITCH_KNOB_TOKEN => return theme.background,
        CONTRAST_TEXT_TOKEN => {
            let dialog_surfaces = ["#3b4252", "#4c566a", "#434c5e"]
                .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
            return contrast_color(theme.foreground, &dialog_surfaces, 4.5);
        }
        CONTRAST_ERROR_TOKEN => {
            return contrast_color(theme.ansi[1], &panel_surfaces, 3.0);
        }
        CONTRAST_ERROR_HOVER_TOKEN => {
            return contrast_color(theme.ansi[1], &[panel_surfaces[1]], 3.0);
        }
        CONTRAST_SELECTION_TOKEN => {
            let surfaces = ["#002b36", "#3b4252", "#434c5e", "#4c566a"]
                .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
            return contrast_color(theme.ansi[4], &surfaces, 4.5);
        }
        SESSION_GREEN_TOKEN => return theme.ansi[2],
        SESSION_GREEN_TEXT_TOKEN => {
            let green = theme.ansi[2];
            let black = Rgb { r: 0, g: 0, b: 0 };
            return if korterm_render::contrast_ratio(black, green)
                >= korterm_render::contrast_ratio(white, green)
            {
                black
            } else {
                white
            };
        }
        TAB_ACTIVE_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#f2f5fa"));
            return contrast_color(base, &tab_active_surfaces, 4.5);
        }
        TAB_INACTIVE_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#aeb7c6"));
            return contrast_color(base, &tab_inactive_surfaces, 4.5);
        }
        TAB_HOVER_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#eceff4"));
            return contrast_color(base, &tab_hover_surfaces, 4.5);
        }
        TAB_ACTIVE_CLOSE_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#dce2ec"));
            return contrast_color(base, &tab_active_surfaces, 3.5);
        }
        TAB_INACTIVE_CLOSE_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#96a0b2"));
            return contrast_color(base, &tab_inactive_surfaces, 3.0);
        }
        TAB_CLOSE_HOVER_BG_TOKEN => {
            return contrast_color(theme.ansi[1], &[white], 3.5);
        }
        TAB_CLOSE_HOVER_ACTIVE_BG_TOKEN => {
            let hover = contrast_color(theme.ansi[1], &[white], 3.5);
            return scale_rgb(hover, 0.86);
        }
        TAB_CLOSE_HOVER_FG_TOKEN => {
            return white;
        }
        CONFIRM_RUN_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[6]], 4.5);
        }
        CONFIRM_BADGE_ICON_TOKEN => {
            let surfaces =
                ["#343b49", "#2e3440"].map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
            return contrast_color(theme.ansi[6], &surfaces, 3.0);
        }
        CONFIRM_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#d8dee9"));
            let surfaces =
                ["#2e3440", "#343b49"].map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
            return contrast_color(base, &surfaces, 4.5);
        }
        CONFIRM_DESTRUCTIVE_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[1]], 4.5);
        }
        MODAL_DIM_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#c5ccd9"));
            let surfaces = ["#2e3440", "#343b49", "#3b4252", "#434c5e"]
                .map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
            return contrast_color(base, &surfaces, 4.5);
        }
        MODAL_HEADING_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#eceff4"));
            let surfaces =
                ["#2e3440", "#343b49"].map(|surface| theme.from_nord_neutral(parse_rgb(surface)));
            return contrast_color(base, &surfaces, 4.5);
        }
        CONFIRM_RUN_HOVER_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[14]], 4.5);
        }
        MODAL_ERROR_TEXT_TOKEN => {
            return contrast_color(theme.ansi[1], &panel_surfaces, 4.5);
        }
        MODAL_WARNING_TEXT_TOKEN => {
            return contrast_color(theme.ansi[3], &panel_surfaces, 4.5);
        }
        MODAL_DESTRUCTIVE_HOVER_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[9]], 4.5);
        }
        AI_AGENT_TOGGLE_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[2]], 4.5);
        }
        AI_AGENT_TOGGLE_HOVER_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[10]], 4.5);
        }
        AI_RUN_ACCENT_TOKEN => {
            return blend_rgb(theme.ansi[1], theme.ansi[3], 0.60);
        }
        AI_RUN_TEXT_TOKEN => {
            let accent = blend_rgb(theme.ansi[1], theme.ansi[3], 0.60);
            let card_bg = theme.from_nord_neutral(parse_rgb("#2e3440"));
            let idle_bg = blend_rgb(accent, card_bg, 0.22);
            let hover_bg = blend_rgb(accent, card_bg, 0.34);
            return contrast_color(theme.foreground, &[idle_bg, hover_bg], 4.5);
        }
        HEADER_HOVER_TEXT_TOKEN => {
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[theme.ansi[4]], 4.5);
        }
        HEADER_CHECKED_TEXT_TOKEN => {
            let header_bg = theme.from_nord_neutral(parse_rgb("#2b313c"));
            let checked_bg = blend_rgb(theme.ansi[4], header_bg, 0.85);
            let base = theme.from_nord_neutral(parse_rgb("#2e3440"));
            return contrast_color(base, &[checked_bg], 4.5);
        }
        _ => {}
    }
    if let Some((_, slot)) = NORD_ACCENTS.iter().find(|(nord, _)| *nord == hex) {
        return theme.ansi[*slot];
    }
    theme.from_nord_neutral(Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    })
}

fn blend_rgb(fg: Rgb, bg: Rgb, alpha: f32) -> Rgb {
    let a = alpha.clamp(0.0, 1.0);
    let mix = |f: u8, b: u8| -> u8 {
        (f32::from(f) * a + f32::from(b) * (1.0 - a))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb {
        r: mix(fg.r, bg.r),
        g: mix(fg.g, bg.g),
        b: mix(fg.b, bg.b),
    }
}

fn scale_rgb(colour: Rgb, factor: f32) -> Rgb {
    Rgb {
        r: (f32::from(colour.r) * factor).round().clamp(0.0, 255.0) as u8,
        g: (f32::from(colour.g) * factor).round().clamp(0.0, 255.0) as u8,
        b: (f32::from(colour.b) * factor).round().clamp(0.0, 255.0) as u8,
    }
}

fn parse_rgb(hex: &str) -> Rgb {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or_default();
    Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

fn contrast_color(base: Rgb, surfaces: &[Rgb], ratio: f32) -> Rgb {
    let weakest = |candidate| {
        surfaces
            .iter()
            .map(|&surface| korterm_render::contrast_ratio(candidate, surface))
            .fold(f32::INFINITY, f32::min)
    };
    if weakest(base) >= ratio {
        return base;
    }
    let adjusted = surfaces
        .iter()
        .map(|&surface| korterm_render::with_contrast(base, surface, ratio))
        .max_by(|&a, &b| weakest(a).total_cmp(&weakest(b)))
        .unwrap_or(base);
    if weakest(adjusted) >= ratio {
        return adjusted;
    }
    [adjusted, parse_rgb("#000000"), parse_rgb("#ffffff")]
        .into_iter()
        .max_by(|&a, &b| weakest(a).total_cmp(&weakest(b)))
        .unwrap_or(base)
}

/// Sets whether newly created windows and dialogs use the desktop's native window frame.
pub fn set_native_frame(enabled: bool) {
    STATE.with(|state| state.borrow_mut().native_frame = enabled);
}

/// Returns whether newly created windows and dialogs should use the desktop's native window frame.
pub fn native_frame() -> bool {
    STATE.with(|state| state.borrow().native_frame)
}

/// The theme the interface is coloured from now. Code blocks take their colours from it.
pub fn active_theme() -> Theme {
    STATE.with(|state| state.borrow().effective.clone())
}

/// The terminal theme in either `interface-colors` mode. Assistant Markdown and code highlights
/// take their colours from it, because their surfaces follow the built-in terminal palette even in
/// GTK mode; dialogs, header and the rest of the chrome keep [`active_theme`].
pub fn terminal_theme() -> Theme {
    STATE.with(|state| state.borrow().terminal.clone())
}

/// Installs the CSS of one module for the display, once, in the colours of the active theme.
pub fn register(css: &'static str) {
    register_module(css, false);
}

/// Installs the CSS of one module for the display, once, in the colours of the terminal theme in
/// either `interface-colors` mode. The inner side panels and the command bar use this so they keep
/// the built-in palette when the window chrome follows the desktop GTK theme.
pub fn register_terminal(css: &'static str) {
    register_module(css, true);
}

fn register_module(css: &'static str, terminal_palette: bool) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if state.modules.iter().any(|m| std::ptr::eq(m.css, css)) {
            return;
        }
        let theme = module_theme(terminal_palette, &state.terminal, &state.effective);
        let provider = gtk4::CssProvider::new();
        provider.load_from_data(&recolor(css, theme));
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        state.modules.push(Registered {
            css,
            provider,
            terminal_palette,
        });
    });
}

/// The theme a module's CSS is recoloured from.
fn module_theme<'a>(
    terminal_palette: bool,
    terminal: &'a Theme,
    effective: &'a Theme,
) -> &'a Theme {
    if terminal_palette {
        terminal
    } else {
        effective
    }
}

/// Sets where the window's parts take their colours from, and recolours every module already
/// installed. `terminal` is the theme of the default profile.
pub fn set_theme(terminal: &Theme, mode: InterfaceColors) {
    watch_gtk_theme();
    let effective = effective_theme(terminal, mode);
    let changed = STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.terminal = terminal.clone();
        state.mode = mode;
        apply(&mut state, effective)
    });
    if changed {
        crate::ai_markdown::refresh_theme();
    }
    mark_all_windows();
}

/// Recolours the modules when the GTK theme of the desktop has changed.
fn refresh() {
    let (terminal, mode) = STATE.with(|state| {
        let state = state.borrow();
        (state.terminal.clone(), state.mode)
    });
    let effective = effective_theme(&terminal, mode);
    let changed = STATE.with(|state| apply(&mut state.borrow_mut(), effective));
    if changed {
        crate::ai_markdown::refresh_theme();
    }
}

/// The class of a window whose own parts take the terminal theme's colours.
const OWN_COLORS_CLASS: &str = "korterm-own-colors";

/// Puts the class on `window`, or takes it off, to match the current `interface-colors`.
pub fn mark_window(window: &impl IsA<gtk4::Widget>) {
    if STATE.with(|state| state.borrow().mode == InterfaceColors::Terminal) {
        window.add_css_class(OWN_COLORS_CLASS);
    } else {
        window.remove_css_class(OWN_COLORS_CLASS);
    }
}

fn mark_all_windows() {
    for window in gtk4::Window::list_toplevels() {
        mark_window(&window);
    }
}

/// Makes `effective` the colours of the modules. Returns whether they changed. The caller
/// refreshes the code blocks after the state is released, because they read the active theme.
fn apply(state: &mut State, effective: Theme) -> bool {
    let terminal_changed = state.applied_terminal != state.terminal;
    if state.effective == effective && !terminal_changed {
        return false;
    }
    state.effective = effective;
    state.applied_terminal = state.terminal.clone();
    let Some(display) = gdk::Display::default() else {
        return true;
    };
    for module in &mut state.modules {
        // Do not reload a provider that GTK may currently be using to snapshot a widget. GTK
        // 4.24 can retain a computed style from it until the end of the frame and crash while
        // drawing its outline. Install a complete replacement first, then detach the old object.
        let theme = module_theme(module.terminal_palette, &state.terminal, &state.effective);
        let replacement = gtk4::CssProvider::new();
        replacement.load_from_data(&recolor(module.css, theme));
        gtk4::style_context_add_provider_for_display(
            &display,
            &replacement,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk4::style_context_remove_provider_for_display(&display, &module.provider);
        module.provider = replacement;
    }
    true
}

/// Follows the GTK theme: a new theme, or a switch between its light and dark variant.
fn watch_gtk_theme() {
    if STATE.with(|state| std::mem::replace(&mut state.borrow_mut().watching, true)) {
        return;
    }
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    // GTK loads the new theme in its own handler; the colours are read once that is done.
    let later = || {
        glib::idle_add_local_once(refresh);
    };
    settings.connect_gtk_theme_name_notify(move |_| later());
    settings.connect_gtk_application_prefer_dark_theme_notify(move |_| later());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kornord_dark_keeps_the_css_as_written() {
        let css = ".a { color: #D8DEE9; background-color: #3b4252; border: 1px solid #88c0d0; }\n\
                   .b:hover { background-color: alpha(#bf616a, 0.85); } /* #2e3440 */";
        let same = css.replace("#D8DEE9", "#d8dee9");
        assert_eq!(recolor(css, &Theme::kornord_dark()), same);
    }

    #[test]
    fn other_text_is_left_alone() {
        let css = ".x { color: white; margin: 2px; } id#abc ##12345 #1234567";
        assert_eq!(recolor(css, &Theme::kornord_dark()), css);
    }

    #[test]
    fn tab_colours_stay_neutral_and_meet_contrast_with_gtk_themes() {
        let terminal = Theme::kornord_dark();
        let gtk_variants = [
            // Typical Nord/Kornord dark GTK theme with blue selection accent
            GtkColors {
                background: Some(Rgb {
                    r: 0x43,
                    g: 0x4c,
                    b: 0x5e,
                }),
                foreground: Some(Rgb {
                    r: 0xd8,
                    g: 0xde,
                    b: 0xe9,
                }),
                selected: Some(Rgb {
                    r: 0x81,
                    g: 0xa1,
                    b: 0xc1,
                }),
                ..GtkColors::default()
            },
            // Dark GTK theme with bright blue selection accent
            GtkColors {
                background: Some(Rgb {
                    r: 0x2d,
                    g: 0x32,
                    b: 0x3c,
                }),
                foreground: Some(Rgb {
                    r: 0xe6,
                    g: 0xe9,
                    b: 0xef,
                }),
                error: Some(Rgb {
                    r: 0xff,
                    g: 0x6b,
                    b: 0x6b,
                }),
                selected: Some(Rgb {
                    r: 0x35,
                    g: 0x84,
                    b: 0xe4,
                }),
                ..GtkColors::default()
            },
            // Light GTK theme with blue selection accent
            GtkColors {
                background: Some(Rgb {
                    r: 0xf6,
                    g: 0xf5,
                    b: 0xf4,
                }),
                foreground: Some(Rgb {
                    r: 0x2e,
                    g: 0x34,
                    b: 0x36,
                }),
                error: Some(Rgb {
                    r: 0xc0,
                    g: 0x1c,
                    b: 0x28,
                }),
                selected: Some(Rgb {
                    r: 0x35,
                    g: 0x84,
                    b: 0xe4,
                }),
                ..GtkColors::default()
            },
        ];

        for gtk in gtk_variants {
            let theme = gtk_theme(&terminal, &gtk);
            let selected = gtk.selected.unwrap();
            let active_bg = theme.from_nord_neutral(parse_rgb("#4c566a"));
            let active_hover_bg = theme.from_nord_neutral(parse_rgb("#556076"));
            let active_press_bg = theme.from_nord_neutral(parse_rgb("#434c5e"));
            let inactive_bg = theme.from_nord_neutral(parse_rgb("#2e3440"));
            let current_bg = theme.from_nord_neutral(parse_rgb("#3a4252"));
            let inactive_hover_bg = theme.from_nord_neutral(parse_rgb("#3c4454"));

            // Active tab surface follows the theme's neutral ramp, never the blue selection accent.
            assert_ne!(active_bg, selected);
            assert_ne!(active_hover_bg, selected);

            let active_text = replacement(&TAB_ACTIVE_TEXT_TOKEN[1..], 0, &theme);
            let inactive_text = replacement(&TAB_INACTIVE_TEXT_TOKEN[1..], 0, &theme);
            let hover_text = replacement(&TAB_HOVER_TEXT_TOKEN[1..], 0, &theme);
            let active_close = replacement(&TAB_ACTIVE_CLOSE_TOKEN[1..], 0, &theme);
            let inactive_close = replacement(&TAB_INACTIVE_CLOSE_TOKEN[1..], 0, &theme);
            let close_hover_bg = replacement(&TAB_CLOSE_HOVER_BG_TOKEN[1..], 0, &theme);
            let close_hover_active_bg =
                replacement(&TAB_CLOSE_HOVER_ACTIVE_BG_TOKEN[1..], 0, &theme);
            let close_hover_fg = replacement(&TAB_CLOSE_HOVER_FG_TOKEN[1..], 0, &theme);

            assert!(korterm_render::contrast_ratio(active_text, active_bg) >= 4.5);
            assert!(korterm_render::contrast_ratio(active_text, active_hover_bg) >= 4.5);
            assert!(korterm_render::contrast_ratio(active_text, active_press_bg) >= 4.5);
            assert!(korterm_render::contrast_ratio(inactive_text, inactive_bg) >= 4.5);
            assert!(korterm_render::contrast_ratio(inactive_text, current_bg) >= 4.5);
            assert!(korterm_render::contrast_ratio(hover_text, inactive_hover_bg) >= 4.5);
            assert!(korterm_render::contrast_ratio(active_close, active_bg) >= 3.5);
            assert!(korterm_render::contrast_ratio(active_close, active_press_bg) >= 3.5);
            assert!(korterm_render::contrast_ratio(inactive_close, inactive_bg) >= 3.0);
            assert!(korterm_render::contrast_ratio(inactive_close, current_bg) >= 3.0);
            assert!(korterm_render::contrast_ratio(close_hover_fg, close_hover_bg) >= 3.5);
            assert!(korterm_render::contrast_ratio(close_hover_fg, close_hover_active_bg) >= 3.5);
        }
    }

    #[test]
    fn contrast_tokens_meet_their_surface_targets_for_every_builtin_theme() {
        for theme in Theme::builtin() {
            let text = replacement(&CONTRAST_TEXT_TOKEN[1..], 0, &theme);
            for surface in ["#3b4252", "#4c566a", "#434c5e"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(
                    korterm_render::contrast_ratio(text, surface) >= 4.5,
                    "{} confirmation text: {:.2}",
                    theme.name,
                    korterm_render::contrast_ratio(text, surface)
                );
            }
            let error = replacement(&CONTRAST_ERROR_TOKEN[1..], 0, &theme);
            let error_hover = replacement(&CONTRAST_ERROR_HOVER_TOKEN[1..], 0, &theme);
            let selection = replacement(&CONTRAST_SELECTION_TOKEN[1..], 0, &theme);
            let session_green = replacement(&SESSION_GREEN_TOKEN[1..], 0, &theme);
            let session_green_text = replacement(&SESSION_GREEN_TEXT_TOKEN[1..], 0, &theme);
            let tab_active_text = replacement(&TAB_ACTIVE_TEXT_TOKEN[1..], 0, &theme);
            let tab_inactive_text = replacement(&TAB_INACTIVE_TEXT_TOKEN[1..], 0, &theme);
            let tab_hover_text = replacement(&TAB_HOVER_TEXT_TOKEN[1..], 0, &theme);
            let tab_active_close = replacement(&TAB_ACTIVE_CLOSE_TOKEN[1..], 0, &theme);
            let tab_inactive_close = replacement(&TAB_INACTIVE_CLOSE_TOKEN[1..], 0, &theme);
            let tab_close_hover_bg = replacement(&TAB_CLOSE_HOVER_BG_TOKEN[1..], 0, &theme);
            let tab_close_hover_active_bg =
                replacement(&TAB_CLOSE_HOVER_ACTIVE_BG_TOKEN[1..], 0, &theme);
            let tab_close_hover_fg = replacement(&TAB_CLOSE_HOVER_FG_TOKEN[1..], 0, &theme);
            for surface in ["#343b49", "#434c5e"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(korterm_render::contrast_ratio(error, surface) >= 3.0);
            }
            let hover = theme.from_nord_neutral(parse_rgb("#434c5e"));
            assert!(korterm_render::contrast_ratio(error_hover, hover) >= 3.0);
            for surface in ["#3b4252", "#434c5e", "#4c566a"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(korterm_render::contrast_ratio(selection, surface) >= 4.5);
            }
            assert!(korterm_render::contrast_ratio(session_green_text, session_green) >= 4.5);
            for surface in ["#4c566a", "#556076", "#434c5e", "#5b6780"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(
                    korterm_render::contrast_ratio(tab_active_text, surface) >= 4.5,
                    "{} active tab text: {:.2}",
                    theme.name,
                    korterm_render::contrast_ratio(tab_active_text, surface)
                );
                assert!(
                    korterm_render::contrast_ratio(tab_active_close, surface) >= 3.5,
                    "{} active tab close: {:.2}",
                    theme.name,
                    korterm_render::contrast_ratio(tab_active_close, surface)
                );
            }
            for surface in ["#2e3440", "#343b49", "#3a4252", "#3b4252"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(
                    korterm_render::contrast_ratio(tab_inactive_text, surface) >= 4.5,
                    "{} inactive tab text: {:.2}",
                    theme.name,
                    korterm_render::contrast_ratio(tab_inactive_text, surface)
                );
                assert!(
                    korterm_render::contrast_ratio(tab_inactive_close, surface) >= 3.0,
                    "{} inactive tab close: {:.2}",
                    theme.name,
                    korterm_render::contrast_ratio(tab_inactive_close, surface)
                );
            }
            for surface in ["#3c4454", "#4c566a", "#556076", "#434c5e"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(
                    korterm_render::contrast_ratio(tab_hover_text, surface) >= 4.5,
                    "{} hover tab text: {:.2}",
                    theme.name,
                    korterm_render::contrast_ratio(tab_hover_text, surface)
                );
            }
            assert!(korterm_render::contrast_ratio(tab_close_hover_fg, tab_close_hover_bg) >= 3.5);
            assert!(
                korterm_render::contrast_ratio(tab_close_hover_fg, tab_close_hover_active_bg)
                    >= 3.5
            );
            assert!(tab_close_hover_bg.r > tab_close_hover_bg.g);
            assert!(tab_close_hover_bg.r > tab_close_hover_bg.b);

            let modal_dim = replacement(&MODAL_DIM_TEXT_TOKEN[1..], 0, &theme);
            let modal_heading = replacement(&MODAL_HEADING_TEXT_TOKEN[1..], 0, &theme);
            let run_hover = replacement(&CONFIRM_RUN_HOVER_TEXT_TOKEN[1..], 0, &theme);
            let modal_error = replacement(&MODAL_ERROR_TEXT_TOKEN[1..], 0, &theme);
            let destructive_hover =
                replacement(&MODAL_DESTRUCTIVE_HOVER_TEXT_TOKEN[1..], 0, &theme);
            for surface in ["#2e3440", "#343b49", "#3b4252"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(korterm_render::contrast_ratio(modal_dim, surface) >= 4.5);
            }
            for surface in ["#2e3440", "#343b49"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(korterm_render::contrast_ratio(modal_heading, surface) >= 4.5);
            }
            assert!(korterm_render::contrast_ratio(run_hover, theme.ansi[14]) >= 4.5);
            for surface in ["#343b49", "#434c5e"] {
                let surface = theme.from_nord_neutral(parse_rgb(surface));
                assert!(korterm_render::contrast_ratio(modal_error, surface) >= 4.5);
            }
            assert!(korterm_render::contrast_ratio(destructive_hover, theme.ansi[9]) >= 4.5);
            let agent_toggle_fg = replacement(&AI_AGENT_TOGGLE_TEXT_TOKEN[1..], 0, &theme);
            let agent_toggle_hover_fg =
                replacement(&AI_AGENT_TOGGLE_HOVER_TEXT_TOKEN[1..], 0, &theme);
            assert!(
                korterm_render::contrast_ratio(agent_toggle_fg, theme.ansi[2]) >= 4.5,
                "{} AI agent toggle text: {:.2}",
                theme.name,
                korterm_render::contrast_ratio(agent_toggle_fg, theme.ansi[2])
            );
            assert!(
                korterm_render::contrast_ratio(agent_toggle_hover_fg, theme.ansi[10]) >= 4.5,
                "{} AI agent toggle hover text: {:.2}",
                theme.name,
                korterm_render::contrast_ratio(agent_toggle_hover_fg, theme.ansi[10])
            );
            let header_hover_text = replacement(&HEADER_HOVER_TEXT_TOKEN[1..], 0, &theme);
            let header_checked_text = replacement(&HEADER_CHECKED_TEXT_TOKEN[1..], 0, &theme);
            let header_bg = theme.from_nord_neutral(parse_rgb("#2b313c"));
            let checked_bg = blend_rgb(theme.ansi[4], header_bg, 0.85);
            assert!(
                korterm_render::contrast_ratio(header_hover_text, theme.ansi[4]) >= 4.5,
                "{} header hover text: {:.2}",
                theme.name,
                korterm_render::contrast_ratio(header_hover_text, theme.ansi[4])
            );
            assert!(
                korterm_render::contrast_ratio(header_checked_text, checked_bg) >= 4.5,
                "{} header checked text: {:.2}",
                theme.name,
                korterm_render::contrast_ratio(header_checked_text, checked_bg)
            );
        }
    }

    #[test]
    fn tinted_surfaces_and_switches_keep_semantic_colors() {
        let nord = Theme::kornord_dark();
        let mint = gtk_theme(
            &nord,
            &GtkColors {
                background: Some(parse_rgb("#f8f8f9")),
                foreground: Some(rgba_to_rgb(
                    gdk::RGBA::new(0.0, 0.0, 0.0, 0.87),
                    Some(parse_rgb("#f8f8f9")),
                )),
                error: Some(parse_rgb("#fc4138")),
                selected: Some(parse_rgb("#1f9ede")),
                ..GtkColors::default()
            },
        );
        assert_eq!(mint.foreground, parse_rgb("#202020"));
        let kornord_gtk = gtk_theme(
            &nord,
            &GtkColors {
                background: Some(parse_rgb("#434c5e")),
                ..GtkColors::default()
            },
        );
        for theme in Theme::builtin().into_iter().chain([mint, kornord_gtk]) {
            let color = |hex: &str| {
                replacement(
                    &hex[1..],
                    u32::from_str_radix(&hex[1..], 16).unwrap(),
                    &theme,
                )
            };
            let contrast = korterm_render::contrast_ratio;
            for (fg, bg) in [
                ("#c5dfce", "#466c59"),
                ("#c8d9e8", "#486278"),
                (AI_BUBBLE_TEXT_TOKEN, "#466c59"),
                (AI_BUBBLE_TEXT_TOKEN, "#486278"),
                (QUICK_DROP_TEXT_TOKEN, "#526b7a"),
            ] {
                assert!(
                    contrast(color(fg), color(bg)) >= 4.5,
                    "{}: {fg} on {bg}",
                    theme.name
                );
            }
            for track in [SWITCH_ON_TRACK_TOKEN, SWITCH_ON_HOVER_TOKEN] {
                assert!(
                    contrast(color(SWITCH_KNOB_TOKEN), color(track)) >= 3.0,
                    "{}: {track}",
                    theme.name
                );
            }
            assert!(
                contrast(color(SWITCH_OFF_TRACK_TOKEN), color("#343b49")) >= 1.2,
                "{}: off track",
                theme.name
            );
            if theme == nord {
                for tint in [
                    "#5e81ac", "#466c59", "#668f77", "#486278", "#6987a0", "#526b7a",
                ] {
                    assert_eq!(color(tint), parse_rgb(tint));
                }
                assert_eq!(color(SWITCH_KNOB_TOKEN), nord.background);
            }
        }
    }

    #[test]
    fn accents_take_the_ansi_colour_of_the_theme() {
        let theme = Theme::dracula();
        let out = recolor("a { color: #88c0d0; }", &theme);
        let c = theme.ansi[6];
        assert_eq!(
            out,
            format!("a {{ color: #{:02x}{:02x}{:02x}; }}", c.r, c.g, c.b)
        );
    }

    #[test]
    fn the_real_style_sheets_have_no_colour_the_theme_cannot_change() {
        // Every colour in the sheets is either an accent or goes through the ramp, so a light
        // theme never keeps a dark-only value.
        let mut theme = Theme::kornord_dark();
        theme.background = Rgb {
            r: 0xe5,
            g: 0xe9,
            b: 0xf0,
        };
        theme.foreground = Rgb {
            r: 0x3b,
            g: 0x42,
            b: 0x52,
        };
        let out = recolor("a { color: #d8dee9; background: #3b4252; }", &theme);
        assert!(out.contains("color: #3b4252"));
        assert!(!out.contains("background: #3b4252"));
    }

    #[test]
    fn terminal_theme_accessor_uses_terminal_scheme_not_effective_gtk_palette() {
        let terminal = Theme::kornord_dark();
        let gtk = gtk_theme(
            &terminal,
            &GtkColors {
                background: Some(parse_rgb("#f8f8f9")),
                foreground: Some(parse_rgb("#202020")),
                selected: Some(parse_rgb("#1f9ede")),
                ..GtkColors::default()
            },
        );
        let previous = STATE.with(|state| {
            let mut state = state.borrow_mut();
            let previous = (state.terminal.clone(), state.effective.clone());
            state.terminal = terminal.clone();
            state.effective = gtk.clone();
            previous
        });
        let terminal_colours = terminal_theme();
        let active_colours = active_theme();
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.terminal = previous.0;
            state.effective = previous.1;
        });
        assert_eq!(terminal_colours, terminal);
        assert_eq!(active_colours, gtk);
        assert_ne!(terminal_colours, active_colours);
    }

    #[test]
    fn terminal_palette_modules_keep_nord_in_gtk_mode() {
        let terminal = Theme::kornord_dark();
        let gtk = gtk_theme(
            &terminal,
            &GtkColors {
                background: Some(parse_rgb("#f8f8f9")),
                foreground: Some(parse_rgb("#202020")),
                selected: Some(parse_rgb("#1f9ede")),
                ..GtkColors::default()
            },
        );
        let css = ".hosts-panel { background-color: #3b4252; }\n\
                   .ai-composer { background-color: #2e3440; }";
        assert_eq!(
            recolor(css, module_theme(true, &terminal, &gtk)),
            css,
            "terminal-palette modules must keep the built-in Nord surfaces in GTK mode"
        );
        assert_ne!(recolor(css, module_theme(false, &terminal, &gtk)), css);
    }

    #[test]
    fn gtk_colours_replace_the_ends_of_the_ramp_and_the_accents() {
        let terminal = Theme::kornord_dark();
        let colors = GtkColors {
            background: Some(Rgb {
                r: 0xd8,
                g: 0xde,
                b: 0xe9,
            }),
            foreground: Some(Rgb {
                r: 0x3b,
                g: 0x42,
                b: 0x52,
            }),
            error: Some(Rgb { r: 1, g: 2, b: 3 }),
            selected: Some(Rgb { r: 4, g: 5, b: 6 }),
            ..GtkColors::default()
        };
        let theme = gtk_theme(&terminal, &colors);
        assert_eq!(theme.background, colors.background.unwrap());
        assert_eq!(theme.foreground, colors.foreground.unwrap());
        assert_eq!(theme.ansi[1], Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(theme.ansi[9], Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(theme.ansi[4], Rgb { r: 4, g: 5, b: 6 });
        assert_eq!(theme.ansi[6], Rgb { r: 4, g: 5, b: 6 });
        // A colour the GTK theme lacks stays as the terminal theme has it.
        assert_eq!(theme.ansi[2], terminal.ansi[2]);
        assert_eq!(theme.ansi[3], terminal.ansi[3]);
        // The surface of the strip sits near the GTK background; text is the GTK foreground.
        let css = recolor("a { color: #d8dee9; background: #3b4252; }", &theme);
        assert!(css.contains("color: #3b4252"), "{css}");
    }

    #[test]
    fn missing_gtk_colours_leave_the_terminal_theme_whole() {
        let terminal = Theme::dracula();
        assert_eq!(gtk_theme(&terminal, &GtkColors::default()), terminal);
    }
}
