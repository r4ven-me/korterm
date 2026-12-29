//! Syntax highlighting adapter backed by `kor_ui::highlight` and KorTerm's active palette.

use kor_theme::Rgb;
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
        token_color(kind, theme).map(|rgb| [rgb.r, rgb.g, rgb.b])
    })
}

/// Tokenizes `text` as shell tokens, highlighting up to `MAX_SHELL_BUFFER_BYTES` (split on a line
/// or UTF-8 boundary) and leaving any trailing remainder plain.
pub fn shell_tokens(text: &str) -> Vec<(Kind, &str)> {
    kor_ui::highlight::shell_tokens(text, MAX_SHELL_BUFFER_BYTES)
}

/// Colour of a token kind under `theme`, if distinct from plain foreground text.
pub fn token_color(kind: Kind, theme: &Theme) -> Option<Rgb> {
    kor_ui::highlight::token_color(kind, theme)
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
        let comment = token_color(Kind::Comment, &theme).unwrap();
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
