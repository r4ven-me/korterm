//! Syntax highlighting adapter backed by `kor_ui::highlight` and KorTerm's active palette.

use alacritty_terminal::vte::ansi::Rgb;
use korterm_render::Theme;

pub use kor_ui::highlight::Kind;

/// Longest text that gets Pango markup. A longer block stays plain, so one huge reply cannot
/// stall the interface.
const MAX_HIGHLIGHT_BYTES: usize = 20_000;

/// Longest shell buffer prefix that gets syntax tags in interactive editors (twice
/// `korterm_quick::TEXT_MAX`, covering multi-byte UTF-8 scripts cleanly).
pub const MAX_SHELL_BUFFER_BYTES: usize = 128 * 1024;

/// Pango markup for `text` in `language`, coloured from `theme`. `None` when the language is
/// unknown or the text is too long; the caller then shows plain text.
pub fn markup(language: &str, text: &str, theme: &Theme) -> Option<String> {
    kor_ui::highlight::markup_with_palette(language, text, MAX_HIGHLIGHT_BYTES, |kind| {
        color(kind, theme).map(|rgb| [rgb.r, rgb.g, rgb.b])
    })
}

/// Tokenizes `text` as shell tokens, highlighting up to `MAX_SHELL_BUFFER_BYTES` (split on a line
/// or UTF-8 boundary) and leaving any trailing remainder plain.
pub fn shell_tokens(text: &str) -> Vec<(Kind, &str)> {
    kor_ui::highlight::shell_tokens(text, MAX_SHELL_BUFFER_BYTES)
}

/// Colour of a token kind under `theme`, if distinct from plain foreground text.
pub fn token_color(kind: Kind, theme: &Theme) -> Option<Rgb> {
    color(kind, theme)
}

/// Colour of a token. Comments sit between the background and the foreground, because the
/// "bright black" of many themes is too faint to read.
fn color(kind: Kind, theme: &Theme) -> Option<Rgb> {
    let ansi = |index: usize| Some(theme.ansi[index]);
    match kind {
        Kind::Plain => None,
        Kind::Comment => Some(mix(theme.background, theme.foreground, 0.55)),
        Kind::String | Kind::Added => ansi(2),
        Kind::Number | Kind::Type => ansi(3),
        Kind::Function | Kind::Key => ansi(4),
        Kind::Keyword => ansi(5),
        Kind::Variable | Kind::Flag | Kind::Hunk => ansi(6),
        Kind::Removed => ansi(1),
    }
}

fn mix(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let part = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
    Rgb {
        r: part(from.r, to.r),
        g: part(from.g, to.g),
        b: part(from.b, to.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_escapes_text_and_uses_theme_colours() {
        let theme = Theme::kornord_dark();
        let marked = markup("bash", "echo \"<b>&\"", &theme).unwrap();
        assert!(marked.contains("&lt;b&gt;&amp;"));
        assert!(!marked.contains("<b>"));
        let green = theme.ansi[2];
        assert!(marked.contains(&format!(
            "foreground=\"#{:02x}{:02x}{:02x}\"",
            green.r, green.g, green.b
        )));
    }

    #[test]
    fn unknown_language_and_huge_text_stay_plain() {
        let theme = Theme::kornord_dark();
        assert!(markup("", "x", &theme).is_none());
        assert!(markup("brainfuck", "+-", &theme).is_none());
        assert!(markup("bash", &"a".repeat(MAX_HIGHLIGHT_BYTES + 1), &theme).is_none());
    }

    #[test]
    fn comment_colour_differs_from_background_and_foreground() {
        let theme = Theme::kornord_dark();
        let comment = color(Kind::Comment, &theme).unwrap();
        assert_ne!(comment, theme.background);
        assert_ne!(comment, theme.foreground);
    }

    #[test]
    fn shell_tokens_highlights_large_scripts_and_caps_at_utf8_boundary() {
        let header = "sudo tee /root/kexec-wipe-run.sh >/dev/null <<'KEXEC_WIPE_SCRIPT_EOF'\n#!/usr/bin/env bash\nset -euo pipefail\n";
        let comment = "# Проверка дисков перед запуском скрипта на русском языке\n";
        let mut medium = String::from(header);
        while medium.len() < 40 * 1024 {
            medium.push_str(comment);
        }
        medium.push_str("TARGET_DISKS=(\"/dev/sda\")\n");
        assert!(medium.len() > MAX_HIGHLIGHT_BYTES);
        assert!(medium.len() <= MAX_SHELL_BUFFER_BYTES);

        let med_tokens = shell_tokens(&medium);
        assert!(med_tokens
            .iter()
            .any(|(k, p)| *k == Kind::Function && *p == "sudo"));
        assert!(med_tokens
            .iter()
            .any(|(k, p)| *k == Kind::Variable && *p == "TARGET_DISKS"));
        let rejoined_medium: String = med_tokens.iter().map(|(_, p)| *p).collect();
        assert_eq!(rejoined_medium, medium);

        let mut huge = String::from(header);
        while huge.len() < MAX_SHELL_BUFFER_BYTES - 1 {
            huge.push('ы');
        }
        huge.push_str(" # after-cap\necho done\n");
        let huge_tokens = shell_tokens(&huge);
        assert!(huge_tokens
            .iter()
            .any(|(k, p)| *k == Kind::Function && *p == "sudo"));
        assert_eq!(huge_tokens.last().map(|(k, _)| *k), Some(Kind::Plain));
        let rejoined_huge: String = huge_tokens.iter().map(|(_, p)| *p).collect();
        assert_eq!(rejoined_huge, huge);
    }
}
