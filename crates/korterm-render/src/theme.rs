//! Color themes backed by `kor_theme`.

pub use kor_theme::{theme_name_index, Accents, Theme};

#[cfg(test)]
mod tests {
    use super::*;
    use kor_theme::{contrast_ratio, luminance};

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
            assert!(
                contrast_ratio(theme.foreground, theme.background) >= 4.5,
                "{}: {:.2}",
                theme.name,
                contrast_ratio(theme.foreground, theme.background)
            );
        }
    }

    #[test]
    fn all_light_themes_keep_light_prompt_plates_and_readable_ansi() {
        for theme in light_themes() {
            assert!(
                luminance(theme.ansi[0]) > 0.5,
                "{}: ansi[0] should stay light",
                theme.name
            );
            let plate = contrast_ratio(theme.ansi[0], theme.background);
            assert!(
                (1.20..=1.35).contains(&plate),
                "{}: ansi[0] vs bg = {plate:.2}",
                theme.name
            );
            for index in 1..=15 {
                let ratio = contrast_ratio(theme.ansi[index], theme.background);
                assert!(
                    ratio >= 4.5,
                    "{} ansi {index} vs bg: {ratio:.2}",
                    theme.name
                );
            }
            for index in 1..=6 {
                let ratio = contrast_ratio(theme.ansi[index], theme.ansi[0]);
                assert!(
                    ratio >= 4.5,
                    "{} ansi {index} vs ansi[0]: {ratio:.2}",
                    theme.name
                );
            }
            let time_ratio = contrast_ratio(theme.ansi[0], theme.ansi[7]);
            assert!(
                time_ratio >= 4.5,
                "{} ansi[0] vs ansi[7]: {time_ratio:.2}",
                theme.name
            );
        }
    }

    #[test]
    fn all_dark_themes_keep_raised_prompt_plates_and_readable_elements() {
        let dark_themes = [
            Theme::kornord_dark(),
            Theme::solarized_dark(),
            Theme::dracula(),
            Theme::gruvbox_dark(),
        ];
        for theme in dark_themes {
            assert!(
                luminance(theme.ansi[0]) > luminance(theme.background),
                "{}: ansi[0] should sit above background",
                theme.name
            );
            let plate = contrast_ratio(theme.ansi[0], theme.background);
            assert!(
                (1.20..=1.40).contains(&plate),
                "{}: ansi[0] vs bg = {plate:.2}",
                theme.name
            );
            assert!(contrast_ratio(theme.ansi[3], theme.ansi[0]) >= 5.0);
            assert!(contrast_ratio(theme.ansi[0], theme.ansi[7]) >= 6.5);
            if theme.name != "Kornord Dark" {
                assert!(contrast_ratio(theme.ansi[8], theme.background) >= 2.5);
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

    #[test]
    fn legacy_names_resolve_and_exact_user_names_win() {
        let mut themes = Theme::builtin();
        assert_eq!(Theme::find(&themes, "Nord").unwrap().name, "Kornord Dark");
        assert_eq!(
            Theme::find(&themes, "KorNord Light").unwrap().name,
            "Kornord Light"
        );
        assert_eq!(
            Theme::find(&themes, "Dracula").unwrap().name,
            "Dracula Dark"
        );
        let mut custom = Theme::dracula();
        custom.name = "Nord".to_string();
        themes.push(custom.clone());
        assert_eq!(Theme::find(&themes, "Nord").unwrap(), &custom);
    }
}
