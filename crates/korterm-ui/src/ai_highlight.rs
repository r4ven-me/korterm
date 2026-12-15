//! Syntax highlighting for the code blocks of assistant messages. A small hand-written scanner
//! splits the text into tokens. The colours come from the ANSI palette of the active theme, so
//! a block looks like the terminal next to it. An unknown language gets no colours.

use alacritty_terminal::vte::ansi::Rgb;
use korterm_render::Theme;

/// Longest text that gets Pango markup. A longer block stays plain, so one huge reply cannot
/// stall the interface.
const MAX_HIGHLIGHT_BYTES: usize = 20_000;

/// Longest shell buffer prefix that gets syntax tags in interactive editors (twice
/// `korterm_quick::TEXT_MAX`, covering multi-byte UTF-8 scripts cleanly).
pub const MAX_SHELL_BUFFER_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Comment,
    String,
    Number,
    Keyword,
    Function,
    Variable,
    Flag,
    Key,
    Type,
    Added,
    Removed,
    Hunk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Shell,
    Json,
    Yaml,
    Toml,
    Rust,
    Python,
    Diff,
}

impl Lang {
    fn from_name(name: &str) -> Option<Lang> {
        match name.trim().to_ascii_lowercase().as_str() {
            "sh" | "bash" | "zsh" | "shell" | "console" | "shell-session" | "fish" => {
                Some(Lang::Shell)
            }
            "json" | "jsonc" | "json5" => Some(Lang::Json),
            "yaml" | "yml" => Some(Lang::Yaml),
            "toml" => Some(Lang::Toml),
            "rust" | "rs" => Some(Lang::Rust),
            "python" | "py" | "python3" => Some(Lang::Python),
            "diff" | "patch" => Some(Lang::Diff),
            _ => None,
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Lang::Shell => &[
                "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case",
                "esac", "in", "function", "select", "time", "return", "exit", "export", "local",
                "set", "unset", "source", "alias", "cd", "echo", "read", "shift", "trap",
            ],
            Lang::Json | Lang::Yaml | Lang::Toml => {
                &["true", "false", "null", "yes", "no", "True", "False"]
            }
            Lang::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct",
                "super", "trait", "true", "type", "unsafe", "use", "where", "while",
            ],
            Lang::Python => &[
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "finally", "for", "from", "global", "if",
                "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
                "try", "while", "with", "yield", "True", "False", "None", "self",
            ],
            Lang::Diff => &[],
        }
    }
}

/// Pango markup for `text` in `language`, coloured from `theme`. `None` when the language is
/// unknown or the text is too long; the caller then shows plain text.
pub fn markup(language: &str, text: &str, theme: &Theme) -> Option<String> {
    if text.len() > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    let lang = Lang::from_name(language)?;
    let mut out = String::with_capacity(text.len() * 2);
    for (kind, piece) in tokens(lang, text) {
        let escaped = gtk4::glib::markup_escape_text(piece);
        match color(kind, theme) {
            Some(rgb) => out.push_str(&format!(
                "<span foreground=\"#{:02x}{:02x}{:02x}\">{escaped}</span>",
                rgb.r, rgb.g, rgb.b
            )),
            None => out.push_str(&escaped),
        }
    }
    Some(out)
}

/// Tokenizes `text` as shell tokens, highlighting up to `MAX_SHELL_BUFFER_BYTES` (split on a line
/// or UTF-8 boundary) and leaving any trailing remainder plain.
pub fn shell_tokens(text: &str) -> Vec<(Kind, &str)> {
    if text.len() <= MAX_SHELL_BUFFER_BYTES {
        return tokens(Lang::Shell, text);
    }
    let cap = text.floor_char_boundary(MAX_SHELL_BUFFER_BYTES);
    let split = text[..cap].rfind('\n').map_or(cap, |nl| nl + 1);
    let mut out = tokens(Lang::Shell, &text[..split]);
    if split < text.len() {
        out.push((Kind::Plain, &text[split..]));
    }
    out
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

/// Collects tokens as byte ranges of one text and joins neighbours of the same kind.
struct Out<'a> {
    text: &'a str,
    ranges: Vec<(Kind, usize, usize)>,
}

impl<'a> Out<'a> {
    fn push(&mut self, kind: Kind, start: usize, end: usize) {
        if start >= end {
            return;
        }
        if let Some(last) = self.ranges.last_mut() {
            if last.0 == kind && last.2 == start {
                last.2 = end;
                return;
            }
        }
        self.ranges.push((kind, start, end));
    }

    fn finish(self) -> Vec<(Kind, &'a str)> {
        self.ranges
            .into_iter()
            .map(|(kind, start, end)| (kind, &self.text[start..end]))
            .collect()
    }
}

fn tokens(lang: Lang, text: &str) -> Vec<(Kind, &str)> {
    if lang == Lang::Diff {
        return diff_tokens(text);
    }
    scan(lang, text)
}

fn diff_tokens(text: &str) -> Vec<(Kind, &str)> {
    let mut out = Out {
        text,
        ranges: Vec::new(),
    };
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let kind = if line.starts_with("+++")
            || line.starts_with("---")
            || line.starts_with("diff ")
            || line.starts_with("index ")
        {
            Kind::Key
        } else if line.starts_with("@@") {
            Kind::Hunk
        } else if line.starts_with('+') {
            Kind::Added
        } else if line.starts_with('-') {
            Kind::Removed
        } else {
            Kind::Plain
        };
        out.push(kind, start, start + line.len());
        start += line.len();
    }
    out.finish()
}

fn char_at(text: &str, at: usize) -> Option<char> {
    text.get(at..)?.chars().next()
}

fn prev_char(text: &str, at: usize) -> Option<char> {
    text.get(..at)?.chars().next_back()
}

/// End of the run that starts at `at` and holds only chars that match `keep`.
fn run_end(text: &str, at: usize, keep: impl Fn(char) -> bool) -> usize {
    text[at..]
        .char_indices()
        .find(|(_, ch)| !keep(*ch))
        .map_or(text.len(), |(offset, _)| at + offset)
}

fn line_end(text: &str, at: usize) -> usize {
    run_end(text, at, |ch| ch != '\n')
}

fn starts_word(text: &str, at: usize) -> bool {
    prev_char(text, at).is_none_or(char::is_whitespace)
}

fn only_blank_before_on_line(text: &str, at: usize) -> bool {
    text[..at]
        .rsplit('\n')
        .next()
        .is_some_and(|before| before.trim().is_empty())
}

/// End of the string that opens at `at`, quotes included. A string without a closing quote
/// ends at the end of its line; a triple-quoted Python string may span lines.
fn string_end(text: &str, at: usize, lang: Lang) -> usize {
    let quote = char_at(text, at).unwrap_or('"');
    let rest = &text[at..];
    let triple: String = std::iter::repeat_n(quote, 3).collect();
    if lang == Lang::Python && rest.starts_with(&triple) {
        return rest[3..]
            .find(&triple)
            .map_or(text.len(), |found| at + 3 + found + 3);
    }
    let mut chars = text[at + quote.len_utf8()..].char_indices();
    let base = at + quote.len_utf8();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '\\' if !(lang == Lang::Shell && quote == '\'') => {
                chars.next();
            }
            '\n' => return base + offset,
            _ if ch == quote => return base + offset + ch.len_utf8(),
            _ => {}
        }
    }
    text.len()
}

fn is_ident(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn scan(lang: Lang, text: &str) -> Vec<(Kind, &str)> {
    let mut out = Out {
        text,
        ranges: Vec::new(),
    };
    let keywords = lang.keywords();
    let mut at = 0;
    let mut at_command = true;
    while let Some(c) = char_at(text, at) {
        let next = at + c.len_utf8();

        // Comments.
        let hash_comment = c == '#'
            && matches!(lang, Lang::Shell | Lang::Yaml | Lang::Toml | Lang::Python)
            && starts_word(text, at);
        let slash_comment = c == '/' && lang == Lang::Rust && text[at..].starts_with("//");
        if hash_comment || slash_comment {
            let end = line_end(text, at);
            out.push(Kind::Comment, at, end);
            at = end;
            continue;
        }
        if lang == Lang::Rust && text[at..].starts_with("/*") {
            let end = text[at + 2..]
                .find("*/")
                .map_or(text.len(), |found| at + 2 + found + 2);
            out.push(Kind::Comment, at, end);
            at = end;
            continue;
        }
        // Rust attributes such as `#[derive(Debug)]`.
        if lang == Lang::Rust && c == '#' && matches!(char_at(text, next), Some('[' | '!')) {
            let end = line_end(text, at);
            out.push(Kind::Type, at, end);
            at = end;
            continue;
        }
        // TOML table headers.
        if lang == Lang::Toml && c == '[' && only_blank_before_on_line(text, at) {
            let end = line_end(text, at);
            out.push(Kind::Type, at, end);
            at = end;
            continue;
        }

        // Strings. A Rust quote that closes within a few chars is a char literal; otherwise it
        // is a lifetime.
        if c == '"' || (c == '\'' && lang != Lang::Json) || (c == '`' && lang == Lang::Shell) {
            let is_lifetime = lang == Lang::Rust && c == '\'' && {
                let end = string_end(text, at, lang);
                end - at > 5 || !text[at..end].ends_with('\'') || end == at + 1
            };
            if is_lifetime {
                let end = run_end(text, next, is_ident);
                out.push(Kind::Type, at, end);
                at = end;
                continue;
            }
            let end = string_end(text, at, lang);
            let after = run_end(text, end, |ch| ch == ' ' || ch == '\t');
            let key_sep = match lang {
                Lang::Json | Lang::Yaml => ':',
                Lang::Toml => '=',
                _ => '\0',
            };
            let kind = if char_at(text, after) == Some(key_sep) {
                Kind::Key
            } else {
                Kind::String
            };
            out.push(kind, at, end);
            at = end;
            at_command = false;
            continue;
        }

        // Shell expansions: `$name`, `${name}`, `$(`, `$?`.
        if lang == Lang::Shell && c == '$' {
            match char_at(text, next) {
                Some('{') => {
                    let end = text[next..]
                        .find('}')
                        .map_or(line_end(text, at), |found| next + found + 1);
                    out.push(Kind::Variable, at, end);
                    at = end;
                    continue;
                }
                Some(ch) if is_ident(ch) => {
                    let end = run_end(text, next, is_ident);
                    out.push(Kind::Variable, at, end);
                    at = end;
                    continue;
                }
                Some('(' | '?' | '!' | '@' | '*' | '#' | '$') => {
                    let end = next + 1;
                    out.push(Kind::Variable, at, end);
                    at = end;
                    continue;
                }
                _ => {
                    out.push(Kind::Plain, at, next);
                    at = next;
                    continue;
                }
            }
        }

        // Shell structure: after these chars a new command starts.
        if lang == Lang::Shell && matches!(c, '|' | '&' | ';' | '(' | '\n' | '{' | '}') {
            out.push(Kind::Plain, at, next);
            at_command = true;
            at = next;
            continue;
        }
        if c.is_whitespace() {
            out.push(Kind::Plain, at, next);
            at = next;
            continue;
        }

        // Numbers.
        if c.is_ascii_digit() && prev_char(text, at).is_none_or(|p| !is_ident(p) && p != '-') {
            let end = run_end(text, at, |ch| {
                ch.is_alphanumeric() || ch == '.' || ch == '_'
            });
            out.push(Kind::Number, at, end);
            at = end;
            at_command = false;
            continue;
        }

        // Shell words.
        if lang == Lang::Shell {
            let end = run_end(text, at, |ch| {
                !ch.is_whitespace()
                    && !matches!(
                        ch,
                        '|' | '&' | ';' | '(' | ')' | '<' | '>' | '"' | '\'' | '$' | '`'
                    )
            });
            let end = end.max(next);
            let word = &text[at..end];
            if at_command {
                let name_end = run_end(word, 0, is_ident);
                if name_end > 0 && word[name_end..].starts_with('=') {
                    out.push(Kind::Variable, at, at + name_end);
                    out.push(Kind::Plain, at + name_end, end);
                } else if keywords.contains(&word) {
                    out.push(Kind::Keyword, at, end);
                    at_command = matches!(
                        word,
                        "then" | "do" | "else" | "if" | "elif" | "while" | "until" | "time"
                    );
                } else {
                    out.push(Kind::Function, at, end);
                    at_command = false;
                }
            } else if keywords.contains(&word) && !word.starts_with('-') {
                out.push(Kind::Keyword, at, end);
                at_command = matches!(word, "then" | "do" | "else");
            } else if word.starts_with('-') && word.len() > 1 {
                out.push(Kind::Flag, at, end);
            } else {
                out.push(Kind::Plain, at, end);
            }
            at = end;
            continue;
        }

        // Identifiers and bare keys of the other languages.
        if is_ident(c) {
            let bare_key = matches!(lang, Lang::Yaml | Lang::Toml);
            let end = run_end(text, at, |ch| {
                is_ident(ch) || (bare_key && (ch == '-' || ch == '.'))
            });
            let word = &text[at..end];
            let after = run_end(text, end, |ch| ch == ' ' || ch == '\t');
            let following = char_at(text, after);
            let kind = if bare_key
                && match lang {
                    Lang::Yaml => {
                        following == Some(':')
                            && char_at(text, after + 1).is_none_or(char::is_whitespace)
                    }
                    _ => following == Some('='),
                } {
                Kind::Key
            } else if keywords.contains(&word) {
                Kind::Keyword
            } else if after == end
                && ((lang == Lang::Rust && following == Some('!'))
                    || (matches!(lang, Lang::Rust | Lang::Python) && following == Some('(')))
            {
                Kind::Function
            } else if matches!(lang, Lang::Rust | Lang::Python)
                && word.chars().next().is_some_and(char::is_uppercase)
            {
                Kind::Type
            } else {
                Kind::Plain
            };
            out.push(kind, at, end);
            at = end;
            continue;
        }

        out.push(Kind::Plain, at, next);
        at = next;
    }
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(language: &str, text: &str) -> Vec<(Kind, String)> {
        tokens(Lang::from_name(language).unwrap(), text)
            .into_iter()
            .filter(|(kind, _)| *kind != Kind::Plain)
            .map(|(kind, piece)| (kind, piece.to_string()))
            .collect()
    }

    fn has(language: &str, text: &str, kind: Kind, piece: &str) -> bool {
        kinds(language, text)
            .iter()
            .any(|(k, p)| *k == kind && p == piece)
    }

    #[test]
    fn tokens_cover_the_whole_text_in_order() {
        let samples = [
            (
                "bash",
                "$ sudo apt install -y \"a b\" | grep 'x' # done\necho $HOME ${A}\n",
            ),
            ("json", "{\"a\": [1, 2.5, true, null], \"b\": \"é\"}"),
            ("yaml", "key: value\nlist:\n  - a: 1\n# note\n"),
            ("toml", "[pkg]\nname = \"x\"\nn = 3\n"),
            (
                "rust",
                "#[derive(Debug)]\nfn main<'a>() { let c = 'x'; println!(\"hi\"); /* c */ }",
            ),
            (
                "python",
                "def f(x):\n    \"\"\"doc\n    more\"\"\"\n    return x  # c\n",
            ),
            ("diff", "--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n ctx\n"),
            ("bash", "echo \"unterminated\nnext"),
            ("rust", "let s = \"unterminated"),
            ("python", "'''never closed"),
            ("bash", "é$é ü | ö"),
        ];
        for (language, text) in samples {
            let joined: String = tokens(Lang::from_name(language).unwrap(), text)
                .into_iter()
                .map(|(_, piece)| piece)
                .collect();
            assert_eq!(joined, text, "{language}");
        }
    }

    #[test]
    fn shell_marks_commands_flags_variables_and_strings() {
        let text = "$ sudo apt install -y \"a b\" | grep 'x' # note\nFOO=1 make $HOME";
        assert!(has("bash", text, Kind::Function, "sudo"));
        assert!(has("bash", text, Kind::Function, "grep"));
        assert!(has("bash", text, Kind::Flag, "-y"));
        assert!(has("bash", text, Kind::String, "\"a b\""));
        assert!(has("bash", text, Kind::String, "'x'"));
        assert!(has("bash", text, Kind::Comment, "# note"));
        assert!(has("bash", text, Kind::Variable, "FOO"));
        assert!(has("bash", text, Kind::Function, "make"));
        assert!(has("bash", text, Kind::Variable, "$HOME"));
        // `apt` and `install` are arguments, not commands.
        assert!(!has("bash", text, Kind::Function, "apt"));
    }

    #[test]
    fn shell_hash_inside_a_word_is_not_a_comment() {
        assert!(kinds("sh", "echo a#b")
            .iter()
            .all(|(k, _)| *k != Kind::Comment));
    }

    #[test]
    fn json_separates_keys_from_values() {
        let text = "{\"name\": \"korterm\", \"n\": 12, \"ok\": true}";
        assert!(has("json", text, Kind::Key, "\"name\""));
        assert!(has("json", text, Kind::String, "\"korterm\""));
        assert!(has("json", text, Kind::Number, "12"));
        assert!(has("json", text, Kind::Keyword, "true"));
    }

    #[test]
    fn yaml_and_toml_find_keys_and_tables() {
        assert!(has("yaml", "name: x\nurl: http://a", Kind::Key, "name"));
        assert!(has("yaml", "name: x\nurl: http://a", Kind::Key, "url"));
        assert!(!has("yaml", "a: http://b", Kind::Key, "http"));
        assert!(has(
            "toml",
            "[package]\nname = \"x\"",
            Kind::Type,
            "[package]"
        ));
        assert!(has("toml", "[package]\nname = \"x\"", Kind::Key, "name"));
        assert!(has("toml", "a.b = 1", Kind::Key, "a.b"));
    }

    #[test]
    fn rust_marks_keywords_macros_types_and_lifetimes() {
        let text = "fn main() { let v: Vec<&'a str> = vec![]; println!(\"x\"); }";
        assert!(has("rust", text, Kind::Keyword, "fn"));
        assert!(has("rust", text, Kind::Keyword, "let"));
        assert!(has("rust", text, Kind::Function, "main"));
        assert!(has("rust", text, Kind::Function, "println"));
        assert!(has("rust", text, Kind::Type, "Vec"));
        assert!(has("rust", text, Kind::Type, "'a"));
        assert!(has("rust", "let c = 'x';", Kind::String, "'x'"));
        assert!(has("rust", "// hi\nx", Kind::Comment, "// hi"));
    }

    #[test]
    fn python_handles_triple_quotes_and_comments() {
        let text = "def f():\n    \"\"\"a\n    b\"\"\"  # c";
        assert!(has("python", text, Kind::Keyword, "def"));
        assert!(has("python", text, Kind::String, "\"\"\"a\n    b\"\"\""));
        assert!(has("python", text, Kind::Comment, "# c"));
    }

    #[test]
    fn diff_marks_added_removed_and_hunks() {
        let text = "--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n ctx";
        assert!(has("diff", text, Kind::Removed, "-old\n"));
        assert!(has("diff", text, Kind::Added, "+new\n"));
        assert!(has("diff", text, Kind::Hunk, "@@ -1 +1 @@\n"));
        // The two file header lines have the same kind, so they form one token.
        assert!(has("diff", text, Kind::Key, "--- a\n+++ b\n"));
    }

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
    fn shell_highlights_quoted_heredoc_script_header() {
        let text = concat!(
            "sudo tee /root/kexec-wipe-run.sh >/dev/null <<'KEXEC_WIPE_SCRIPT_EOF'\n",
            "#!/usr/bin/env bash\n",
            "set -euo pipefail\n",
            "TARGET_DISKS=(\"/dev/sda\" \"/dev/sdb\")\n",
        );
        assert!(has("bash", text, Kind::Function, "sudo"));
        assert!(has("bash", text, Kind::String, "'KEXEC_WIPE_SCRIPT_EOF'"));
        assert!(has("bash", text, Kind::Comment, "#!/usr/bin/env bash"));
        assert!(has("bash", text, Kind::Keyword, "set"));
        assert!(has("bash", text, Kind::Flag, "-euo"));
        assert!(has("bash", text, Kind::Variable, "TARGET_DISKS"));
        assert!(has("bash", text, Kind::String, "\"/dev/sda\""));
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

        // Exceed MAX_SHELL_BUFFER_BYTES with a multi-byte UTF-8 boundary spanning the cap.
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
