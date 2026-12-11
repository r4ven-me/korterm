//! Text transforms for a paste that the user reviewed in the Advanced Paste dialog. Pure functions,
//! no GTK: the dialog calls `prepare` whenever an option changes.

use serde::{Deserialize, Serialize};

/// How the indentation of pasted lines is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Indent {
    Keep,
    TabsToSpaces,
    SpacesToTabs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub indent: Indent,
    /// Columns per tab stop, and the number of spaces that make one tab.
    pub width: usize,
    pub crlf_to_lf: bool,
}

/// The text to paste for `text` under `options`.
pub fn prepare(text: &str, options: Options) -> String {
    let text = if options.crlf_to_lf {
        normalize_newlines(text)
    } else {
        text.to_string()
    };
    match options.indent {
        Indent::Keep => text,
        Indent::TabsToSpaces => tabs_to_spaces(&text, options.width),
        Indent::SpacesToTabs => spaces_to_tabs(&text, options.width),
    }
}

/// CRLF and a lone CR become LF. Windows text otherwise makes a shell run every line twice.
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Expands every tab to the next tab stop. Columns count characters and restart on each line.
pub fn tabs_to_spaces(text: &str, width: usize) -> String {
    let width = width.max(1);
    let mut out = String::with_capacity(text.len());
    let mut column = 0;
    for ch in text.chars() {
        match ch {
            '\n' => {
                out.push(ch);
                column = 0;
            }
            '\t' => {
                let spaces = width - column % width;
                out.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            _ => {
                out.push(ch);
                column += 1;
            }
        }
    }
    out
}

/// Replaces each run of `width` leading spaces with a tab. Spaces inside a line are kept, so
/// aligned text does not move.
pub fn spaces_to_tabs(text: &str, width: usize) -> String {
    let width = width.max(1);
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let indent = line.len() - line.trim_start_matches(' ').len();
        out.extend(std::iter::repeat_n('\t', indent / width));
        out.extend(std::iter::repeat_n(' ', indent % width));
        out.push_str(&line[indent..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: Options = Options {
        indent: Indent::Keep,
        width: 4,
        crlf_to_lf: false,
    };

    #[test]
    fn crlf_and_lone_cr_become_lf() {
        assert_eq!(normalize_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_newlines("plain"), "plain");
    }

    #[test]
    fn tabs_expand_to_the_next_stop_of_their_column() {
        assert_eq!(tabs_to_spaces("\tx", 4), "    x");
        assert_eq!(tabs_to_spaces("ab\tx", 4), "ab  x");
        assert_eq!(tabs_to_spaces("abcd\tx", 4), "abcd    x");
    }

    #[test]
    fn tab_columns_count_characters_and_restart_per_line() {
        // Cyrillic letters are two bytes each but one column each.
        assert_eq!(tabs_to_spaces("ИИ\tx", 4), "ИИ  x");
        assert_eq!(tabs_to_spaces("abc\n\tx", 4), "abc\n    x");
    }

    #[test]
    fn spaces_become_tabs_only_at_the_start_of_a_line() {
        assert_eq!(spaces_to_tabs("        x", 4), "\t\tx");
        assert_eq!(spaces_to_tabs("      x", 4), "\t  x");
        assert_eq!(spaces_to_tabs("a    b", 4), "a    b");
        assert_eq!(spaces_to_tabs("    a\n  b\n", 4), "\ta\n  b\n");
    }

    #[test]
    fn width_of_one_and_sixteen_are_accepted() {
        assert_eq!(tabs_to_spaces("\tx", 1), " x");
        assert_eq!(spaces_to_tabs("  x", 1), "\t\tx");
        assert_eq!(tabs_to_spaces("\tx", 16), "                x");
    }

    #[test]
    fn prepare_applies_the_chosen_options_in_order() {
        let text = "\tone\r\n\ttwo\r\n";
        let out = prepare(
            text,
            Options {
                indent: Indent::TabsToSpaces,
                width: 4,
                crlf_to_lf: true,
            },
        );
        assert_eq!(out, "    one\n    two\n");
        assert_eq!(prepare(text, KEEP), text);
    }
}
