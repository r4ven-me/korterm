//! Maps `alacritty_terminal` colors to concrete RGB values.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

use crate::theme::Theme;

fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

/// 60% of `red` and 40% of `yellow`: an orange between the two.
fn mix(red: Rgb, yellow: Rgb) -> Rgb {
    let blend = |a: u8, b: u8| (f32::from(a) * 0.6 + f32::from(b) * 0.4).round() as u8;
    rgb(
        blend(red.r, yellow.r),
        blend(red.g, yellow.g),
        blend(red.b, yellow.b),
    )
}

/// Default colors used when the program has not set its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    /// The 256 indexed colors: 16 ANSI, a 6x6x6 cube, and a grayscale ramp.
    indexed: [Rgb; 256],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// Background of selected text. `None` inverts the selected cells, so each keeps its own
    /// colours swapped.
    pub selection_background: Option<Rgb>,
    /// Text color of selected cells when `selection_background` is set; `None` keeps each
    /// cell's own color.
    pub selection_foreground: Option<Rgb>,
    /// Background of the matches of an open search: the theme's ANSI yellow.
    pub search_match: Rgb,
    /// Background of the match the search is on: orange, mixed from the theme's ANSI bright red
    /// and yellow, so it stays in the theme.
    pub search_current: Rgb,
    /// Track of the scrollbar shown when the pointer is over its pane.
    pub scrollbar_track: Rgb,
    /// Thumb of the scrollbar, and the same thumb under the pointer.
    pub scrollbar_thumb: Rgb,
    pub scrollbar_hot: Rgb,
    /// Lines between panes.
    pub divider: Rgb,
    /// The lowest contrast ratio (WCAG, 1 to 21) between the text and the background of a cell.
    /// Text with less contrast is darkened or lightened until it reaches the ratio. 1 keeps the
    /// colours of the program as they are.
    pub minimum_contrast: f32,
}

/// Relative luminance of an sRGB colour (WCAG), from 0 (black) to 1 (white).
fn luminance(c: Rgb) -> f32 {
    static LINEAR: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let table = LINEAR.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    0.2126 * table[c.r as usize] + 0.7152 * table[c.g as usize] + 0.0722 * table[c.b as usize]
}

/// The contrast ratio of two colours, from 1 (equal) to 21 (black on white).
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `fg` moved away from `bg`, darker on a light background and lighter on a dark one, by the
/// smallest step that gives `ratio` of contrast. `fg` itself when it has enough. The hue and
/// the saturation stay, so a green text is still a vivid green, only deeper.
pub fn with_contrast(fg: Rgb, bg: Rgb, ratio: f32) -> Rgb {
    if ratio <= 1.0 || fg == bg || contrast_ratio(fg, bg) >= ratio {
        return fg;
    }
    let (hue, saturation, lightness) = to_hsl(fg);
    let towards = if luminance(bg) > 0.18 { 0.0 } else { 1.0 };
    let at = |t: f32| from_hsl(hue, saturation, lightness + (towards - lightness) * t);
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..8 {
        let mid = (low + high) / 2.0;
        if contrast_ratio(at(mid), bg) >= ratio {
            high = mid;
        } else {
            low = mid;
        }
    }
    at(high)
}

/// Hue (0 to 6), saturation and lightness (0 to 1) of a colour.
fn to_hsl(c: Rgb) -> (f32, f32, f32) {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    if delta == 0.0 {
        return (0.0, 0.0, lightness);
    }
    let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs());
    let hue = if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (hue, saturation, lightness)
}

fn from_hsl(hue: f32, saturation: f32, lightness: f32) -> Rgb {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hue as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma / 2.0;
    let byte = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    rgb(byte(r), byte(g), byte(b))
}

impl Default for Palette {
    fn default() -> Self {
        Self::from_theme(&Theme::kornord_dark())
    }
}

impl Palette {
    /// `fg` as it is drawn in a cell with `c` on `bg`: lifted to the minimum contrast of the
    /// palette. Only text on the background of the terminal is lifted. A cell with a background
    /// of its own is a coloured segment (a prompt, a status line), and the program chose its
    /// colours as a pair. Box, block and powerline glyphs are shapes, not text; they keep their
    /// colours, so a prompt's fade and arrows stay joined to the segment next to them.
    pub fn readable(&self, fg: Rgb, bg: Rgb, c: char) -> Rgb {
        if bg != self.background || matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0a0}'..='\u{e0d7}') {
            return fg;
        }
        with_contrast(fg, bg, self.minimum_contrast)
    }

    /// Warps the xterm cube continuously through the theme's bright ANSI corners.
    /// Intermediate shades remain distinct instead of snapping to ANSI slots.
    /// On light themes, preserve dark-to-light polarity so xterm whites stay light
    /// on colored prompt badges and the grayscale ramp runs from dark ink to background.
    pub fn adapt_extended_colors(&mut self) {
        let light_theme = luminance(self.background) > luminance(self.foreground);
        let dark_anchor = if light_theme {
            if luminance(self.indexed[0]) <= luminance(self.indexed[15]) {
                self.indexed[0]
            } else {
                self.indexed[15]
            }
        } else {
            self.indexed[0]
        };
        let light_anchor = if light_theme {
            self.background
        } else {
            self.indexed[15]
        };
        let anchors = [
            dark_anchor,
            self.indexed[12],
            self.indexed[10],
            self.indexed[14],
            self.indexed[9],
            self.indexed[13],
            self.indexed[11],
            light_anchor,
        ];
        for color in &mut self.indexed[16..] {
            let weights = [color.r, color.g, color.b].map(|v| f32::from(v) / 255.0);
            let channel = |get: fn(Rgb) -> u8| {
                anchors
                    .iter()
                    .enumerate()
                    .map(|(corner, anchor)| {
                        let weight = weights.iter().enumerate().fold(1.0, |weight, (axis, v)| {
                            weight
                                * if corner & (4 >> axis) != 0 {
                                    *v
                                } else {
                                    1.0 - v
                                }
                        });
                        f32::from(get(*anchor)) * weight
                    })
                    .sum::<f32>()
                    .round() as u8
            };
            // Keep neutral colors on a neutral theme ramp, including cube grays.
            *color = if color.r == color.g && color.g == color.b {
                let t = weights[0];
                let blend =
                    |a: u8, b: u8| (f32::from(a) * (1.0 - t) + f32::from(b) * t).round() as u8;
                rgb(
                    blend(anchors[0].r, anchors[7].r),
                    blend(anchors[0].g, anchors[7].g),
                    blend(anchors[0].b, anchors[7].b),
                )
            } else {
                rgb(channel(|c| c.r), channel(|c| c.g), channel(|c| c.b))
            };
        }
    }

    /// Builds the palette for a theme.
    pub fn from_theme(theme: &Theme) -> Self {
        let mut palette = Self::xterm();
        palette.indexed[..16].copy_from_slice(&theme.ansi);
        palette.foreground = theme.foreground;
        palette.background = theme.background;
        palette.cursor = theme.cursor;
        // Selection is the theme's frost colour (ANSI cyan, Nord's #88c0d0) with dark text: the
        // theme background, so the selected text stays readable.
        palette.selection_background = Some(theme.ansi[6]);
        palette.selection_foreground = Some(theme.background);
        palette.search_match = theme.ansi[3];
        palette.search_current = mix(theme.ansi[9], theme.ansi[3]);
        // The scrollbar is drawn for Nord; on another theme it sits on that theme's ramp.
        palette.scrollbar_track = theme.from_nord_neutral(palette.scrollbar_track);
        palette.scrollbar_thumb = theme.from_nord_neutral(palette.scrollbar_thumb);
        palette.scrollbar_hot = theme.from_nord_neutral(palette.scrollbar_hot);
        let accents = theme.accents;
        if let Some(colour) = accents.selection_background {
            palette.selection_background = Some(colour);
        }
        if let Some(colour) = accents.selection_foreground {
            palette.selection_foreground = Some(colour);
        }
        for (slot, value) in [
            (&mut palette.search_match, accents.search_match),
            (&mut palette.search_current, accents.search_current),
            (&mut palette.scrollbar_track, accents.scrollbar_track),
            (&mut palette.scrollbar_thumb, accents.scrollbar_thumb),
            (&mut palette.scrollbar_hot, accents.scrollbar_hot),
            (&mut palette.divider, accents.divider),
        ] {
            if let Some(colour) = value {
                *slot = colour;
            }
        }
        if let Some(ratio) = accents.minimum_contrast {
            palette.minimum_contrast = ratio;
        }
        palette
    }

    /// The xterm defaults, which most programs expect.
    pub fn xterm() -> Self {
        const ANSI: [(u8, u8, u8); 16] = [
            (0x00, 0x00, 0x00),
            (0xcd, 0x00, 0x00),
            (0x00, 0xcd, 0x00),
            (0xcd, 0xcd, 0x00),
            (0x00, 0x00, 0xee),
            (0xcd, 0x00, 0xcd),
            (0x00, 0xcd, 0xcd),
            (0xe5, 0xe5, 0xe5),
            (0x7f, 0x7f, 0x7f),
            (0xff, 0x00, 0x00),
            (0x00, 0xff, 0x00),
            (0xff, 0xff, 0x00),
            (0x5c, 0x5c, 0xff),
            (0xff, 0x00, 0xff),
            (0x00, 0xff, 0xff),
            (0xff, 0xff, 0xff),
        ];
        let mut indexed = [rgb(0, 0, 0); 256];
        for (slot, (r, g, b)) in indexed.iter_mut().zip(ANSI) {
            *slot = rgb(r, g, b);
        }
        const LEVELS: [u8; 6] = [0, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
        for i in 0..216 {
            indexed[16 + i] = rgb(LEVELS[i / 36], LEVELS[(i / 6) % 6], LEVELS[i % 6]);
        }
        for i in 0..24 {
            let v = 8 + 10 * i as u8;
            indexed[232 + i] = rgb(v, v, v);
        }
        let (search_match, search_current) = (indexed[3], mix(indexed[9], indexed[3]));
        Self {
            indexed,
            foreground: rgb(0xd8, 0xd8, 0xd8),
            background: rgb(0x18, 0x18, 0x18),
            cursor: rgb(0xd8, 0xd8, 0xd8),
            selection_background: Some(rgb(0x88, 0xc0, 0xd0)),
            selection_foreground: None,
            search_match,
            search_current,
            // Nord1 track, nord3 thumb, and a further-lightened hot thumb: the idle thumb used
            // to sit one Nord step above the track (nord2), too close to it to find at a glance
            // in a thin strip against a dark background, so it now sits two steps up.
            scrollbar_track: rgb(0x3b, 0x42, 0x52),
            scrollbar_thumb: rgb(0x4c, 0x56, 0x6a),
            scrollbar_hot: rgb(0x55, 0x60, 0x76),
            divider: rgb(0x88, 0xc0, 0xd0),
            minimum_contrast: 1.0,
        }
    }

    /// Resolves a cell color. `overrides` holds colors the running program set
    /// with OSC sequences; they win over the palette.
    pub fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb,
            Color::Indexed(index) => {
                overrides[index as usize].unwrap_or(self.indexed[index as usize])
            }
            Color::Named(named) => {
                if let Some(rgb) = overrides[named as usize] {
                    return rgb;
                }
                self.named(named)
            }
        }
    }

    fn named(&self, named: NamedColor) -> Rgb {
        match named {
            NamedColor::Background => self.background,
            NamedColor::Cursor => self.cursor,
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => {
                self.foreground
            }
            // Remaining names map onto the 16 ANSI slots, then the 256-color table.
            other => self.indexed[(other as usize).min(255)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_adaptation_preserves_ansi_rgb_and_osc() {
        let theme = Theme::kornord_dark();
        let mut p = Palette::from_theme(&theme);
        let mut overrides = Colors::default();
        assert_eq!(p.indexed[16..], Palette::xterm().indexed[16..]);
        assert_eq!(p.resolve(Color::Indexed(21), &overrides), rgb(0, 0, 255));
        p.adapt_extended_colors();
        assert_eq!(p.resolve(Color::Indexed(21), &overrides), theme.ansi[12]);
        for index in 0..16 {
            assert_eq!(
                p.resolve(Color::Indexed(index), &overrides),
                theme.ansi[index as usize]
            );
        }
        let explicit = rgb(1, 2, 255);
        assert_eq!(p.resolve(Color::Spec(explicit), &overrides), explicit);
        overrides[21] = Some(explicit);
        assert_eq!(p.resolve(Color::Indexed(21), &overrides), explicit);
        overrides[244] = Some(explicit);
        assert_eq!(p.resolve(Color::Indexed(244), &overrides), explicit);
        overrides[NamedColor::Foreground as usize] = Some(explicit);
        assert_eq!(
            p.resolve(Color::Named(NamedColor::Foreground), &overrides),
            explicit
        );
    }

    #[test]
    fn adapted_ramps_keep_brightness_and_intermediate_shades() {
        for theme in Theme::builtin() {
            let mut p = Palette::from_theme(&theme);
            p.adapt_extended_colors();
            // The gray ramp always rises monotonically from dark ink to light background/white.
            for pair in p.indexed[232..].windows(2) {
                let (from, to) = (pair[0], pair[1]);
                assert!(to.r >= from.r, "{}", theme.name);
                assert!(to.g >= from.g, "{}", theme.name);
                assert!(to.b >= from.b, "{}", theme.name);
                assert_ne!(from, to);
            }
            let distinct: std::collections::HashSet<_> =
                p.indexed[16..].iter().map(|c| (c.r, c.g, c.b)).collect();
            assert!(distinct.len() > 200, "{} collapses shades", theme.name);
            assert_ne!(p.indexed[20], p.indexed[21]);
        }
    }

    #[test]
    fn adapted_light_extended_whites_stay_readable_on_accent_badges() {
        for theme in [
            Theme::kornord_light(),
            Theme::solarized_light(),
            Theme::dracula_light(),
            Theme::gruvbox_light(),
        ] {
            let mut p = Palette::from_theme(&theme);
            p.adapt_extended_colors();
            let ratio = contrast_ratio(p.indexed[254], p.indexed[4]);
            assert!(
                ratio >= 4.5,
                "{}: extended 254 on ansi[4] contrast {ratio:.2}",
                theme.name
            );
        }
    }

    #[test]
    fn adapted_blue_is_more_readable_on_nord_background() {
        fn luminance(c: Rgb) -> f32 {
            let linear = |v| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        }
        let mut p = Palette::default();
        let background = luminance(p.background);
        let contrast = |c| {
            let value = luminance(c);
            (value.max(background) + 0.05) / (value.min(background) + 0.05)
        };
        let original = contrast(p.indexed[21]);
        p.adapt_extended_colors();
        assert!(contrast(p.indexed[21]) > original);
        assert!(contrast(p.indexed[21]) >= 4.5);
    }

    #[test]
    fn indexed_cube_and_grayscale_follow_xterm_layout() {
        let p = Palette::xterm();
        let overrides = Colors::default();
        assert_eq!(p.resolve(Color::Indexed(16), &overrides), rgb(0, 0, 0));
        assert_eq!(
            p.resolve(Color::Indexed(231), &overrides),
            rgb(0xff, 0xff, 0xff)
        );
        assert_eq!(p.resolve(Color::Indexed(232), &overrides), rgb(8, 8, 8));
    }

    #[test]
    fn spec_color_is_used_as_is() {
        let p = Palette::xterm();
        let value = rgb(1, 2, 3);
        assert_eq!(p.resolve(Color::Spec(value), &Colors::default()), value);
    }

    #[test]
    fn pale_text_on_a_light_background_is_darkened_to_the_ratio() {
        let bg = rgb(0xe5, 0xe9, 0xf0);
        let pale = rgb(0xd8, 0xde, 0xe9);
        let fixed = with_contrast(pale, bg, 4.5);
        assert!(contrast_ratio(fixed, bg) >= 4.5);
        assert!(contrast_ratio(pale, bg) < 1.5);
        // Enough contrast, a ratio of 1 and a hidden cell stay as they are.
        let dark = rgb(0x3b, 0x42, 0x52);
        assert_eq!(with_contrast(dark, bg, 4.5), dark);
        assert_eq!(with_contrast(pale, bg, 1.0), pale);
        assert_eq!(with_contrast(bg, bg, 4.5), bg);
    }

    #[test]
    fn dim_text_on_a_dark_background_is_lightened() {
        let bg = rgb(0x2e, 0x34, 0x40);
        let dim = rgb(0x3b, 0x42, 0x52);
        let fixed = with_contrast(dim, bg, 4.5);
        assert!(contrast_ratio(fixed, bg) >= 4.5);
        assert!(fixed.r > dim.r);
    }

    #[test]
    fn all_light_themes_ask_for_contrast() {
        for theme in [
            Theme::kornord_light(),
            Theme::solarized_light(),
            Theme::dracula_light(),
            Theme::gruvbox_light(),
        ] {
            assert_eq!(
                Palette::from_theme(&theme).minimum_contrast,
                4.0,
                "{}",
                theme.name
            );
        }
        for theme in [
            Theme::kornord_dark(),
            Theme::solarized_dark(),
            Theme::dracula(),
            Theme::gruvbox_dark(),
        ] {
            assert_eq!(
                Palette::from_theme(&theme).minimum_contrast,
                1.0,
                "{}",
                theme.name
            );
        }
    }

    #[test]
    fn contrast_lifts_only_text_on_the_terminal_background() {
        let mut p = Palette::from_theme(&Theme::kornord_light());
        p.minimum_contrast = 4.5;
        let pale = rgb(0xd8, 0xde, 0xe9);
        let bg = p.background;
        assert_ne!(p.readable(pale, bg, 'a'), pale);
        // A segment with its own background, and shapes such as the fade of a prompt.
        assert_eq!(p.readable(pale, rgb(0x32, 0x57, 0x85), 'a'), pale);
        for shape in ['\u{2592}', '\u{2593}', '\u{2500}', '\u{e0b0}', '\u{e0b2}'] {
            assert_eq!(p.readable(pale, bg, shape), pale);
        }
    }

    #[test]
    fn lifted_colours_keep_their_hue_and_stay_vivid() {
        let bg = rgb(0xe5, 0xe9, 0xf0);
        let cyan = rgb(0x88, 0xc0, 0xd0);
        let fixed = with_contrast(cyan, bg, 4.0);
        assert!(contrast_ratio(fixed, bg) >= 4.0);
        let (hue_a, sat_a, _) = to_hsl(cyan);
        let (hue_b, sat_b, _) = to_hsl(fixed);
        assert!((hue_a - hue_b).abs() < 0.1);
        assert!((sat_a - sat_b).abs() < 0.1);
    }

    #[test]
    fn adapted_conventional_light_theme_keeps_dark_anchor() {
        let mut theme = Theme::kornord_light();
        theme.background = rgb(0xff, 0xff, 0xff);
        theme.foreground = rgb(0x1f, 0x1f, 0x1f);
        theme.ansi[0] = rgb(0x1f, 0x1f, 0x1f);
        theme.ansi[15] = rgb(0xf4, 0xf4, 0xf4);
        let mut palette = Palette::from_theme(&theme);
        palette.adapt_extended_colors();
        assert!(
            luminance(palette.indexed[232]) < 0.2,
            "dark end of grayscale ramp collapsed: {:?}",
            palette.indexed[232]
        );
        assert!(
            luminance(palette.indexed[255]) > 0.7,
            "light end of grayscale ramp collapsed: {:?}",
            palette.indexed[255]
        );
    }

    #[test]
    fn default_foreground_and_background_come_from_palette() {
        let p = Palette::xterm();
        let overrides = Colors::default();
        assert_eq!(
            p.resolve(Color::Named(NamedColor::Foreground), &overrides),
            p.foreground
        );
        assert_eq!(
            p.resolve(Color::Named(NamedColor::Background), &overrides),
            p.background
        );
    }
}
