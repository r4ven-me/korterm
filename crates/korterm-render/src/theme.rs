//! Color themes: foreground, background, cursor and the 16 ANSI colors.

use alacritty_terminal::vte::ansi::Rgb;

use crate::palette::contrast_ratio;

/// A complete color scheme. Converted into a [`crate::Palette`] for rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// Normal colors 0..8 followed by bright colors 8..16.
    pub ansi: [Rgb; 16],
    /// Colors beyond the set above. Each one that is `None` keeps the palette's default.
    pub accents: Accents,
}

/// Colors a theme may set beyond the foreground, background, cursor and ANSI colors.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Accents {
    pub selection_background: Option<Rgb>,
    pub selection_foreground: Option<Rgb>,
    pub search_match: Option<Rgb>,
    pub search_current: Option<Rgb>,
    pub scrollbar_track: Option<Rgb>,
    pub scrollbar_thumb: Option<Rgb>,
    pub scrollbar_hot: Option<Rgb>,
    pub divider: Option<Rgb>,
    /// The lowest contrast ratio of text against its background (see
    /// [`crate::Palette::minimum_contrast`]).
    pub minimum_contrast: Option<f32>,
}

/// What the default theme was called before it became Kornord Dark. Old configuration files
/// still use this name.
const LEGACY_NORD_NAME: &str = "Nord";

/// The index of the theme called `wanted` in `names`. An exact name wins, so a user theme using a
/// legacy name stays itself. Otherwise old built-in names resolve to their current counterparts.
pub fn theme_name_index<'a>(
    names: impl Iterator<Item = &'a str> + Clone,
    wanted: &str,
) -> Option<usize> {
    names.clone().position(|name| name == wanted).or_else(|| {
        let renamed = match wanted {
            LEGACY_NORD_NAME | "KorNord Dark" => KORNORD_DARK_NAME,
            "KorNord Light" => KORNORD_LIGHT_NAME,
            "Dracula" => DRACULA_DARK_NAME,
            _ => return None,
        };
        names.clone().position(|name| name == renamed)
    })
}

const KORNORD_DARK_NAME: &str = "Kornord Dark";
const KORNORD_LIGHT_NAME: &str = "Kornord Light";
const DRACULA_DARK_NAME: &str = "Dracula Dark";
/// Nord's background and foreground, the two ends of the ramp the interface colours sit on.
const NORD_BACKGROUND: Rgb = rgb(0x2e3440);
const NORD_FOREGROUND: Rgb = rgb(0xd8dee9);
/// The least contrast a mapped neutral keeps against the background. Nord's own surfaces sit
/// between about 1.1 and 2.0 contrast on Kornord Dark, so this lifts only colours that a theme
/// would make almost indistinguishable from the background.
const SURFACE_CONTRAST: f32 = 1.2;
/// The Nord surface whose contrast against the background [`Theme::calibrated_surface_t`] keeps.
const NORD_SURFACE_REF: Rgb = rgb(0x3b4252);

const fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}

/// Where `colour` sits between Nord's background and foreground, by Rec. 709 luma.
fn ramp_position(colour: Rgb) -> f64 {
    let luma = |c: Rgb| 0.2126 * f64::from(c.r) + 0.7152 * f64::from(c.g) + 0.0722 * f64::from(c.b);
    (luma(colour) - luma(NORD_BACKGROUND)) / (luma(NORD_FOREGROUND) - luma(NORD_BACKGROUND))
}

impl Theme {
    /// Kornord Dark: the Nord palette (https://www.nordtheme.com), the default theme.
    pub fn kornord_dark() -> Self {
        Self {
            name: KORNORD_DARK_NAME.to_string(),
            accents: Accents::default(),
            foreground: rgb(0xd8dee9),
            background: rgb(0x2e3440),
            cursor: rgb(0xd8dee9),
            ansi: [
                rgb(0x3b4252),
                rgb(0xbf616a),
                rgb(0xa3be8c),
                rgb(0xebcb8b),
                rgb(0x81a1c1),
                rgb(0xb48ead),
                rgb(0x88c0d0),
                rgb(0xe5e9f0),
                rgb(0x4c566a),
                rgb(0xbf616a),
                rgb(0xa3be8c),
                rgb(0xebcb8b),
                rgb(0x81a1c1),
                rgb(0xb48ead),
                rgb(0x8fbcbb),
                rgb(0xeceff4),
            ],
        }
    }

    /// Kornord Light: the light counterpart of Kornord Dark. The background and foreground are
    /// the base and text colours of the Kornord-light GTK theme; the ANSI colours are the Nord
    /// hues, made dark enough to read on the light background. As in Gruvbox Light and Dracula
    /// Light, ANSI black is a blue-gray a little darker than the background (so a prompt segment
    /// drawn on "black" shows as a plate) and bright white is the darkest colour: the colours
    /// swap roles, so text that a program draws in "white" stays readable.
    pub fn kornord_light() -> Self {
        Self {
            name: KORNORD_LIGHT_NAME.to_string(),
            accents: Accents {
                divider: Some(rgb(0x5e81ac)),
                // Programs such as bat draw Nord's light text in exact RGB; on this background
                // it would vanish.
                minimum_contrast: Some(4.0),
                ..Accents::default()
            },
            foreground: rgb(0x3b4252),
            background: rgb(0xe5e9f0),
            cursor: rgb(0x3b4252),
            ansi: [
                rgb(0xd8dee9),
                rgb(0x9e4049),
                rgb(0x2f6b3f),
                rgb(0x7b5915),
                rgb(0x446184),
                rgb(0x7b5273),
                rgb(0x2f6777),
                rgb(0x4c566a),
                rgb(0x5b6780),
                rgb(0xac4650),
                rgb(0x367044),
                rgb(0x866117),
                rgb(0x4a6990),
                rgb(0x86597d),
                rgb(0x326f80),
                rgb(0x2e3440),
            ],
        }
    }

    /// Solarized Light (https://ethanschoonover.com/solarized/): the ANSI colours are those of
    /// Solarized Dark.
    pub fn solarized_light() -> Self {
        Self {
            name: "Solarized Light".to_string(),
            foreground: rgb(0x657b83),
            background: rgb(0xfdf6e3),
            cursor: rgb(0x586e75),
            ..Self::solarized_dark()
        }
    }

    /// Dracula Light, the Alucard palette of https://draculatheme.com/spec.
    pub fn dracula_light() -> Self {
        Self {
            name: "Dracula Light".to_string(),
            accents: Accents::default(),
            foreground: rgb(0x1f1f1f),
            background: rgb(0xfffbeb),
            cursor: rgb(0x1f1f1f),
            ansi: [
                rgb(0xfffbeb),
                rgb(0xcb3a2a),
                rgb(0x14710a),
                rgb(0x846e15),
                rgb(0x644ac9),
                rgb(0xa3144d),
                rgb(0x036a96),
                rgb(0x1f1f1f),
                rgb(0x6c664b),
                rgb(0xd74c3d),
                rgb(0x198d0c),
                rgb(0x9e841a),
                rgb(0x7862d0),
                rgb(0xbf185a),
                rgb(0x047fb4),
                rgb(0x2c2b31),
            ],
        }
    }

    /// Gruvbox Light (https://github.com/morhetz/gruvbox), medium contrast.
    pub fn gruvbox_light() -> Self {
        Self {
            name: "Gruvbox Light".to_string(),
            accents: Accents::default(),
            foreground: rgb(0x3c3836),
            background: rgb(0xfbf1c7),
            cursor: rgb(0x3c3836),
            ansi: [
                rgb(0xfbf1c7),
                rgb(0xcc241d),
                rgb(0x98971a),
                rgb(0xd79921),
                rgb(0x458588),
                rgb(0xb16286),
                rgb(0x689d6a),
                rgb(0x7c6f64),
                rgb(0x928374),
                rgb(0x9d0006),
                rgb(0x79740e),
                rgb(0xb57614),
                rgb(0x076678),
                rgb(0x8f3f71),
                rgb(0x427b58),
                rgb(0x3c3836),
            ],
        }
    }

    pub fn solarized_dark() -> Self {
        Self {
            name: "Solarized Dark".to_string(),
            accents: Accents::default(),
            foreground: rgb(0x839496),
            background: rgb(0x002b36),
            cursor: rgb(0x93a1a1),
            ansi: [
                rgb(0x073642),
                rgb(0xdc322f),
                rgb(0x859900),
                rgb(0xb58900),
                rgb(0x268bd2),
                rgb(0xd33682),
                rgb(0x2aa198),
                rgb(0xeee8d5),
                rgb(0x002b36),
                rgb(0xcb4b16),
                rgb(0x586e75),
                rgb(0x657b83),
                rgb(0x839496),
                rgb(0x6c71c4),
                rgb(0x93a1a1),
                rgb(0xfdf6e3),
            ],
        }
    }

    pub fn dracula() -> Self {
        Self {
            name: DRACULA_DARK_NAME.to_string(),
            accents: Accents::default(),
            foreground: rgb(0xf8f8f2),
            background: rgb(0x282a36),
            cursor: rgb(0xf8f8f2),
            ansi: [
                rgb(0x21222c),
                rgb(0xff5555),
                rgb(0x50fa7b),
                rgb(0xf1fa8c),
                rgb(0xbd93f9),
                rgb(0xff79c6),
                rgb(0x8be9fd),
                rgb(0xf8f8f2),
                rgb(0x6272a4),
                rgb(0xff6e6e),
                rgb(0x69ff94),
                rgb(0xffffa5),
                rgb(0xd6acff),
                rgb(0xff92df),
                rgb(0xa4ffff),
                rgb(0xffffff),
            ],
        }
    }

    pub fn gruvbox_dark() -> Self {
        Self {
            name: "Gruvbox Dark".to_string(),
            accents: Accents::default(),
            foreground: rgb(0xebdbb2),
            background: rgb(0x282828),
            cursor: rgb(0xebdbb2),
            ansi: [
                rgb(0x282828),
                rgb(0xcc241d),
                rgb(0x98971a),
                rgb(0xd79921),
                rgb(0x458588),
                rgb(0xb16286),
                rgb(0x689d6a),
                rgb(0xa89984),
                rgb(0x928374),
                rgb(0xfb4934),
                rgb(0xb8bb26),
                rgb(0xfabd2f),
                rgb(0x83a598),
                rgb(0xd3869b),
                rgb(0x8ec07c),
                rgb(0xebdbb2),
            ],
        }
    }

    /// Puts a neutral Nord colour on this theme's ramp from background to foreground.
    ///
    /// The interface colours were drawn for Nord (a dark surface a little lighter than the
    /// background, text near the foreground, and so on). The position of such a colour between
    /// Nord's background and foreground is taken from its luma, and the same position is used for
    /// all three channels between this theme's background and foreground. Using one scalar keeps
    /// the hue: a cold slate stays cold and a neutral grey stays neutral on a light theme, instead
    /// of turning yellow when the blue channel is inverted. For Kornord Dark the result is the
    /// colour itself. Nord's background maps to this theme's background.
    ///
    /// A non-background surface that would sit too close to the background is pushed along the
    /// ramp; see [`Self::calibrated_surface_t`].
    pub fn from_nord_neutral(&self, nord: Rgb) -> Rgb {
        if self.background == NORD_BACKGROUND && self.foreground == NORD_FOREGROUND {
            return nord;
        }
        if nord == NORD_BACKGROUND {
            return self.background;
        }
        self.ramp_colour(self.calibrated_surface_t(ramp_position(nord)))
    }

    /// Bends a ramp position so that Nord's reference surface keeps [`SURFACE_CONTRAST`] against
    /// this theme's background. The curve is `t^gamma` with `gamma < 1` only when the reference
    /// surface would otherwise be too close to the background, so `0` and `1` stay fixed and the
    /// order of positions is preserved.
    fn calibrated_surface_t(&self, t: f64) -> f64 {
        let t_ref = ramp_position(NORD_SURFACE_REF);
        let contrast = |position| contrast_ratio(self.ramp_colour(position), self.background);
        let mut t_need: f64 = 0.25;
        if !(0.0 < t && t < 1.0)
            || contrast(t_ref) >= SURFACE_CONTRAST
            || contrast(t_need) < SURFACE_CONTRAST
        {
            return t;
        }
        let mut lo = t_ref;
        for _ in 0..12 {
            let mid = f64::midpoint(lo, t_need);
            if contrast(mid) >= SURFACE_CONTRAST {
                t_need = mid;
            } else {
                lo = mid;
            }
        }
        let gamma = t_need.ln() / t_ref.ln();
        t.powf(gamma)
    }

    fn ramp_colour(&self, t: f64) -> Rgb {
        let lerp = |from: u8, to: u8| -> u8 {
            (f64::from(from) + t * (f64::from(to) - f64::from(from)))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgb {
            r: lerp(self.background.r, self.foreground.r),
            g: lerp(self.background.g, self.foreground.g),
            b: lerp(self.background.b, self.foreground.b),
        }
    }

    /// The theme called `name`, by the rule of [`theme_name_index`].
    pub fn find<'a>(themes: &'a [Theme], name: &str) -> Option<&'a Theme> {
        theme_name_index(themes.iter().map(|t| t.name.as_str()), name).map(|i| &themes[i])
    }

    /// Themes shipped with KorTerm, Kornord Dark first.
    pub fn builtin() -> Vec<Self> {
        vec![
            Self::kornord_dark(),
            Self::kornord_light(),
            Self::solarized_dark(),
            Self::solarized_light(),
            Self::dracula(),
            Self::dracula_light(),
            Self::gruvbox_dark(),
            Self::gruvbox_light(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kornord_dark_uses_the_nord_background_and_foreground() {
        let nord = Theme::kornord_dark();
        assert_eq!(
            nord.background,
            Rgb {
                r: 0x2e,
                g: 0x34,
                b: 0x40
            }
        );
        assert_eq!(
            nord.foreground,
            Rgb {
                r: 0xd8,
                g: 0xde,
                b: 0xe9
            }
        );
    }

    #[test]
    fn builtin_names_are_unique_and_kornord_dark_is_first() {
        let themes = Theme::builtin();
        assert_eq!(themes[0].name, "Kornord Dark");
        let mut names: Vec<_> = themes.iter().map(|t| t.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), themes.len());
    }

    #[test]
    fn old_builtin_theme_names_still_resolve() {
        let themes = Theme::builtin();
        assert_eq!(Theme::find(&themes, "Nord").unwrap().name, "Kornord Dark");
        assert_eq!(
            Theme::find(&themes, "KorNord Dark").unwrap().name,
            "Kornord Dark"
        );
        assert_eq!(
            Theme::find(&themes, "KorNord Light").unwrap().name,
            "Kornord Light"
        );
        assert_eq!(
            Theme::find(&themes, "Dracula").unwrap().name,
            "Dracula Dark"
        );
        assert!(Theme::find(&themes, "No such theme").is_none());
    }

    #[test]
    fn a_user_theme_with_a_legacy_name_wins() {
        let mut themes = Theme::builtin();
        let mut own_nord = Theme::dracula();
        own_nord.name = "Nord".to_string();
        themes.push(own_nord.clone());
        let mut own_dracula = Theme::kornord_dark();
        own_dracula.name = "Dracula".to_string();
        themes.push(own_dracula.clone());
        assert_eq!(Theme::find(&themes, "Nord").unwrap(), &own_nord);
        assert_eq!(Theme::find(&themes, "Dracula").unwrap(), &own_dracula);
    }

    #[test]
    fn nord_neutrals_are_unchanged_on_kornord_dark() {
        let theme = Theme::kornord_dark();
        for hex in [
            0x2e3440, 0x343b49, 0x3b4252, 0x434c5e, 0x4c566a, 0x556076, 0x6b7385, 0xd8dee9,
            0xeceff4,
        ] {
            assert_eq!(theme.from_nord_neutral(rgb(hex)), rgb(hex), "{hex:06x}");
        }
    }

    #[test]
    fn nord_neutrals_follow_a_light_theme() {
        let mut light = Theme::kornord_dark();
        light.background = rgb(0xe5e9f0);
        light.foreground = rgb(0x3b4252);
        // Text on the dark surface becomes the dark foreground; the surface stays near the background.
        assert_eq!(light.from_nord_neutral(rgb(0xd8dee9)), rgb(0x3b4252));
        let surface = light.from_nord_neutral(rgb(0x3b4252));
        assert!(surface.r > 0xd0 && surface.r < 0xe5);
    }

    #[test]
    fn nord_background_maps_to_each_theme_background() {
        for theme in Theme::builtin() {
            assert_eq!(
                theme.from_nord_neutral(NORD_BACKGROUND),
                theme.background,
                "{}",
                theme.name
            );
        }
    }

    #[test]
    fn light_theme_surfaces_stay_visible_against_the_background() {
        for theme in light_themes() {
            for (hex, minimum) in [(0x343b49, 1.09), (0x3b4252, 1.2), (0x434c5e, 1.3)] {
                let surface = theme.from_nord_neutral(rgb(hex));
                let ratio = contrast_ratio(surface, theme.background);
                assert!(
                    ratio >= minimum,
                    "{} {hex:06x}: contrast {ratio:.2}",
                    theme.name
                );
            }
        }
    }

    #[test]
    fn surfaces_keep_their_order_on_every_builtin_theme() {
        let order = [0x343b49, 0x3b4252, 0x434c5e, 0x4c566a, 0x556076];
        for theme in Theme::builtin() {
            let contrasts: Vec<f32> = order
                .iter()
                .map(|&hex| contrast_ratio(theme.from_nord_neutral(rgb(hex)), theme.background))
                .collect();
            for pair in contrasts.windows(2) {
                assert!(pair[0] < pair[1], "{}: {contrasts:?}", theme.name);
            }
        }
    }

    #[test]
    fn neutral_light_theme_has_no_yellow_cast() {
        let mut mint = Theme::kornord_dark();
        mint.background = rgb(0xf8f8f9);
        mint.foreground = rgb(0x202020);
        let mut adwaita = Theme::kornord_dark();
        adwaita.background = rgb(0xfafafa);
        adwaita.foreground = rgb(0x3d3846);
        for theme in [mint, adwaita] {
            for hex in [0x343b49, 0x3b4252, 0x434c5e, 0x4c566a, 0x556076, 0x7b89a4] {
                let c = theme.from_nord_neutral(rgb(hex));
                assert!(
                    i16::from(c.r) - i16::from(c.b) <= 2,
                    "{hex:06x} -> {c:?} on {:?}",
                    theme.background
                );
            }
        }
    }

    fn luminance(c: Rgb) -> f64 {
        let lin = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    /// The light themes. Each is compared with its own background.
    fn light_themes() -> [Theme; 4] {
        [
            Theme::kornord_light(),
            Theme::solarized_light(),
            Theme::dracula_light(),
            Theme::gruvbox_light(),
        ]
    }

    #[test]
    fn light_themes_have_a_dark_foreground_on_a_light_background() {
        for theme in light_themes() {
            assert!(
                luminance(theme.background) > 0.5 && luminance(theme.foreground) < 0.3,
                "{}",
                theme.name
            );
            // Solarized Light publishes a foreground of about 4.1:1; the others reach 4.5:1.
            assert!(
                contrast(theme.foreground, theme.background) >= 4.0,
                "{}",
                theme.name
            );
        }
    }

    #[test]
    fn kornord_light_colours_read_on_its_background() {
        let theme = Theme::kornord_light();
        // The six hues, "white", bright black, the bright hues and bright white. Black is the
        // background colour on this theme.
        for index in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
            let ratio = contrast(theme.ansi[index], theme.background);
            assert!(ratio >= 4.5, "ansi {index}: {ratio:.2}");
        }
    }

    #[test]
    fn official_light_themes_keep_their_published_colours() {
        // These palettes are published as they are, and some of their colours are paler than
        // 4.5:1 on the background (Gruvbox's green and yellow, for one). They stay as published;
        // this only guards against an unreadable value, such as a typing mistake.
        for theme in [
            Theme::solarized_light(),
            Theme::dracula_light(),
            Theme::gruvbox_light(),
        ] {
            for index in [1, 2, 3, 4, 5, 6] {
                let ratio = contrast(theme.ansi[index], theme.background);
                assert!(ratio >= 2.0, "{} ansi {index}: {ratio:.2}", theme.name);
            }
        }
    }

    #[test]
    fn light_theme_names_are_listed_after_their_dark_pairs() {
        let names: Vec<_> = Theme::builtin().into_iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            [
                "Kornord Dark",
                "Kornord Light",
                "Solarized Dark",
                "Solarized Light",
                "Dracula Dark",
                "Dracula Light",
                "Gruvbox Dark",
                "Gruvbox Light",
            ]
        );
    }
}
