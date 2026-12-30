//! Pattern search over the scrollback, on top of the regex engine of `alacritty_terminal`.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::TermMode;

use crate::Session;

/// A bounded plain-text source around one search hit. Grid lines are meaningful only while the
/// session output generation remains unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchExcerpt {
    pub start_line: i32,
    pub end_line: i32,
    pub output_generation: u64,
    pub text: String,
}

/// How the user asked for a pattern to be matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    /// Treat the text as a regular expression instead of a literal string.
    pub regex: bool,
    /// Match letter case exactly. Otherwise `A` also matches `a`.
    pub case_sensitive: bool,
}

/// A compiled search pattern. Compiling is the expensive step, so keep it while the text is
/// unchanged.
#[derive(Clone, Debug)]
pub struct Pattern {
    regex: RegexSearch,
}

impl Pattern {
    /// Compiles `text`. The error describes what the regex engine rejected.
    pub fn new(text: &str, options: SearchOptions) -> Result<Self, String> {
        let body = if options.regex {
            text.to_string()
        } else {
            escape(text)
        };
        // An explicit flag overrides the engine's smart case, which ignores case unless the
        // text contains an uppercase letter.
        let flag = if options.case_sensitive {
            "(?-i)"
        } else {
            "(?i)"
        };
        RegexSearch::new(&format!("{flag}{body}"))
            .map(|regex| Self { regex })
            .map_err(|err| err.to_string())
    }
}

/// Escapes the characters that have a meaning in regular expressions.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

impl Session {
    /// The next match after `current` (or the previous one when `forward` is false). Without a
    /// current match the search starts at the top of the view. Searching wraps around the
    /// scrollback, so `None` means there is no match at all.
    pub fn find(
        &self,
        pattern: &mut Pattern,
        current: Option<&Match>,
        forward: bool,
    ) -> Option<Match> {
        let term = self.term.lock();
        let history = term.grid().history_size() as i32;
        let lines = term.screen_lines() as i32;
        let last_col = term.columns().saturating_sub(1);
        let offset = term.grid().display_offset() as i32;
        let oldest = Point::new(Line(-history), Column(0));
        let newest = Point::new(Line(lines - 1), Column(last_col));
        let top_of_view = Point::new(Line(-offset), Column(0));
        let bottom_of_view = Point::new(Line(lines - 1 - offset), Column(last_col));

        let (origin, direction) = match (current, forward) {
            (Some(m), true) => (step_forward(*m.end(), oldest, newest), Direction::Right),
            (Some(m), false) => (step_backward(*m.start(), oldest, newest), Direction::Left),
            (None, true) => (top_of_view, Direction::Right),
            (None, false) => (bottom_of_view, Direction::Left),
        };

        // `alacritty_terminal::Term::search_next` with `max_lines = None` already wraps across
        // the entire grid (scrollback + viewport) in a single pass.
        term.search_next(&mut pattern.regex, origin, direction, Side::Left, None)
    }

    /// Every match that touches the visible rows, for highlighting.
    pub fn visible_matches(&self, pattern: &mut Pattern) -> Vec<Match> {
        let term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        let lines = term.screen_lines() as i32;
        let last_col = term.columns().saturating_sub(1);
        let start = Point::new(Line(-offset), Column(0));
        let end = Point::new(Line(lines - 1 - offset), Column(last_col));
        RegexIter::new(start, end, Direction::Right, &term, &mut pattern.regex).collect()
    }

    /// Finds at most `limit` non-overlapping excerpts in the complete main-screen buffer.
    /// `context_lines` rows are included around each match. Nothing leaves the process here.
    pub fn search_excerpts(
        &self,
        pattern: &mut Pattern,
        context_lines: usize,
        limit: usize,
    ) -> Vec<SearchExcerpt> {
        if limit == 0 {
            return Vec::new();
        }
        let generation = self.output_generation();
        let term = self.term.lock();
        // In vim/less/another TUI the active grid is an application screen, not shell history.
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return Vec::new();
        }
        let history = term.grid().history_size() as i32;
        let screen_lines = term.screen_lines() as i32;
        let last_col = term.columns().saturating_sub(1);
        let oldest = -history;
        let newest = screen_lines - 1;
        let start = Point::new(Line(oldest), Column(0));
        let end = Point::new(Line(newest), Column(last_col));
        let matches: Vec<_> =
            RegexIter::new(start, end, Direction::Right, &term, &mut pattern.regex)
                .take(limit.saturating_mul(4))
                .collect();
        let max_excerpt_lines = (context_lines.saturating_mul(2) + 1).max(2) as i32;
        let mut ranges: Vec<(i32, i32)> = Vec::new();
        for found in matches {
            let start_line = (found.start().line.0 - context_lines as i32).max(oldest);
            let end_line = (found.end().line.0 + context_lines as i32).min(newest);
            if let Some((previous_start, previous_end)) = ranges.last_mut() {
                let merged_end = (*previous_end).max(end_line);
                if start_line <= previous_end.saturating_add(1)
                    && merged_end - *previous_start < max_excerpt_lines
                {
                    *previous_end = merged_end;
                    *previous_start = (*previous_start).min(start_line);
                    continue;
                }
            }
            ranges.push((start_line, end_line));
            if ranges.len() == limit {
                break;
            }
        }
        let mut excerpts = Vec::with_capacity(ranges.len());
        for (start_line, end_line) in ranges {
            let text = (start_line..=end_line)
                .map(|line| {
                    let row = &term.grid()[Line(line)];
                    let mut text: String = (0..term.columns())
                        .map(|column| &row[Column(column)])
                        .filter(|cell| {
                            !cell.flags.intersects(
                                Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER,
                            )
                        })
                        .map(|cell| cell.c)
                        .collect();
                    text.truncate(text.trim_end().len());
                    text
                })
                .collect::<Vec<_>>()
                .join("\n");
            excerpts.push(SearchExcerpt {
                start_line,
                end_line,
                output_generation: generation,
                text,
            });
        }
        excerpts
    }

    /// Scrolls the view so that grid row `line` is shown, centred when it was off screen.
    pub fn reveal(&self, line: i32) {
        let mut term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        let lines = term.screen_lines() as i32;
        if (-offset..lines - offset).contains(&line) {
            return;
        }
        let history = term.grid().history_size() as i32;
        let wanted = (lines / 2 - line).clamp(0, history);
        term.scroll_display(Scroll::Delta(wanted - offset));
    }
}

fn step_forward(point: Point, oldest: Point, newest: Point) -> Point {
    if point.line < oldest.line
        || point.line > newest.line
        || (point.line == newest.line && point.column.0 >= newest.column.0)
    {
        oldest
    } else if point.column.0 < newest.column.0 {
        Point::new(point.line, Column(point.column.0 + 1))
    } else {
        Point::new(point.line + 1, Column(0))
    }
}

fn step_backward(point: Point, oldest: Point, newest: Point) -> Point {
    if point.line < oldest.line
        || point.line > newest.line
        || (point.line == oldest.line && point.column.0 == 0)
    {
        newest
    } else if point.column.0 > newest.column.0 {
        Point::new(point.line, newest.column)
    } else if point.column.0 > 0 {
        Point::new(point.line, Column(point.column.0 - 1))
    } else {
        Point::new(point.line - 1, newest.column)
    }
}

#[cfg(test)]
fn next_cell(point: Point, last_col: usize) -> Point {
    if point.column.0 < last_col {
        Point::new(point.line, Column(point.column.0 + 1))
    } else {
        Point::new(point.line + 1, Column(0))
    }
}

#[cfg(test)]
fn prev_cell(point: Point, last_col: usize) -> Point {
    if point.column.0 > 0 {
        Point::new(point.line, Column(point.column.0 - 1))
    } else {
        Point::new(point.line - 1, Column(last_col))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_is_escaped() {
        let pattern = Pattern::new("a.b(c)*", SearchOptions::default());
        assert!(pattern.is_ok());
        assert_eq!(escape("a.b(c)*"), r"a\.b\(c\)\*");
    }

    #[test]
    fn invalid_regex_is_reported() {
        let error = Pattern::new(
            "(unclosed",
            SearchOptions {
                regex: true,
                ..Default::default()
            },
        );
        assert!(error.is_err());
        // The same text is fine as a literal.
        assert!(Pattern::new("(unclosed", SearchOptions::default()).is_ok());
    }

    #[test]
    fn cell_steps_wrap_at_line_edges() {
        assert_eq!(
            next_cell(Point::new(Line(0), Column(4)), 4),
            Point::new(Line(1), Column(0))
        );
        assert_eq!(
            prev_cell(Point::new(Line(1), Column(0)), 4),
            Point::new(Line(0), Column(4))
        );
    }

    fn spawn(script: &str) -> crate::Session {
        crate::Session::spawn(crate::SessionOptions {
            shell: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
            size: Some(crate::TermSize::new(40, 10)),
            scrollback_lines: Some(100),
            ..crate::SessionOptions::default()
        })
        .unwrap()
    }

    /// Waits until the screen shows `expected` matches for `text`, or gives up after a few seconds.
    fn wait_for_matches(session: &crate::Session, text: &str, expected: usize) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut pattern = Pattern::new(text, SearchOptions::default()).unwrap();
        while std::time::Instant::now() < deadline {
            session.try_events();
            if session.visible_matches(&mut pattern).len() == expected {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn case_sensitivity_is_respected() {
        let session = spawn("printf 'alpha foo\\nbeta\\nFOO gamma\\n'; sleep 5");
        assert!(wait_for_matches(&session, "foo", 2));
        let mut exact = Pattern::new(
            "foo",
            SearchOptions {
                case_sensitive: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(session.visible_matches(&mut exact).len(), 1);
    }

    #[test]
    fn next_and_previous_wrap_around_the_buffer() {
        let session = spawn("printf 'alpha foo\\nbeta\\nFOO gamma\\n'; sleep 5");
        assert!(wait_for_matches(&session, "foo", 2));
        let mut pattern = Pattern::new("foo", SearchOptions::default()).unwrap();
        let first = session.find(&mut pattern, None, true).unwrap();
        let second = session.find(&mut pattern, Some(&first), true).unwrap();
        assert_ne!(first, second);
        let wrapped = session.find(&mut pattern, Some(&second), true).unwrap();
        assert_eq!(wrapped, first);
        let back = session.find(&mut pattern, Some(&first), false).unwrap();
        assert_eq!(back, second);
    }

    #[test]
    fn excerpts_are_bounded_and_include_context() {
        let session =
            spawn("printf 'before\\nERROR root cause\\nafter\\nother\\nERROR second\\n'; sleep 5");
        assert!(wait_for_matches(&session, "ERROR", 2));
        let mut pattern = Pattern::new("ERROR", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 1, 1);
        assert_eq!(excerpts.len(), 1);
        assert!(excerpts[0].text.contains("before"));
        assert!(excerpts[0].text.contains("ERROR root cause"));
        assert!(excerpts[0].text.contains("after"));
        assert_eq!(excerpts[0].output_generation, session.output_generation());
    }

    #[test]
    fn regex_alternatives_find_error_lines_ignoring_case() {
        let session =
            spawn("printf 'ok\\nBuild FAILED here\\nfine\\nthread panic at x\\n'; sleep 5");
        assert!(wait_for_matches(&session, "panic", 1));
        let options = SearchOptions {
            regex: true,
            case_sensitive: false,
        };
        let mut pattern = Pattern::new("error|failed|panic", options).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 0, 5);
        assert_eq!(excerpts.len(), 2);
        assert_eq!(excerpts[0].text, "Build FAILED here");
        assert_eq!(excerpts[1].text, "thread panic at x");
    }

    #[test]
    fn adjacent_matches_are_combined_into_one_excerpt() {
        let session = spawn("printf 'ERROR first\\nERROR second\\n'; sleep 5");
        assert!(wait_for_matches(&session, "ERROR", 2));
        let mut pattern = Pattern::new("ERROR", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 0, 5);
        assert_eq!(excerpts.len(), 1);
        assert_eq!(excerpts[0].start_line, excerpts[0].end_line - 1);
        assert!(excerpts[0].text.contains("ERROR first"));
        assert!(excerpts[0].text.contains("ERROR second"));
    }

    fn wait_until(session: &crate::Session, mut done: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            session.try_events();
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn unicode_and_wide_characters_are_found_and_not_duplicated() {
        let session = spawn("printf 'привет ERROR мир\\n日本語エラー done\\n'; sleep 5");
        assert!(wait_for_matches(&session, "エラー", 1));
        let mut wide = Pattern::new("エラー", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut wide, 0, 5);
        assert_eq!(excerpts.len(), 1);
        assert_eq!(excerpts[0].text, "日本語エラー done");
        let mut cyrillic = Pattern::new("ПРИВЕТ", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut cyrillic, 0, 5);
        assert_eq!(excerpts.len(), 1);
        assert_eq!(excerpts[0].text, "привет ERROR мир");
    }

    #[test]
    fn soft_wrapped_line_is_matched_across_the_wrap() {
        // 38 + 6 + 20 characters on a 40-column screen: NEEDLE straddles the wrap.
        let script = format!(
            "printf '%s\\n' '{}NEEDLE{}'; sleep 5",
            "a".repeat(38),
            "b".repeat(20)
        );
        let session = spawn(&script);
        assert!(wait_until(&session, || {
            let mut pattern = Pattern::new("NEEDLE", SearchOptions::default()).unwrap();
            session.visible_matches(&mut pattern).len() == 1
        }));
        let mut pattern = Pattern::new("NEEDLE", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 0, 5);
        assert_eq!(excerpts.len(), 1);
        assert_eq!(excerpts[0].end_line - excerpts[0].start_line, 1);
        let joined = excerpts[0].text.replace('\n', "");
        assert!(joined.contains("NEEDLE"), "{:?}", excerpts[0].text);
    }

    #[test]
    fn alternate_screen_is_not_searched_as_history() {
        let session =
            spawn("printf 'main-secret\\n'; printf '\\033[?1049h'; printf 'alt-text\\n'; sleep 5");
        assert!(wait_for_matches(&session, "alt-text", 1));
        let mut alt = Pattern::new("alt-text", SearchOptions::default()).unwrap();
        assert!(session.search_excerpts(&mut alt, 0, 5).is_empty());
        let mut main = Pattern::new("main-secret", SearchOptions::default()).unwrap();
        assert!(session.search_excerpts(&mut main, 0, 5).is_empty());
    }

    #[test]
    fn evicted_lines_are_gone_and_generation_moves_on() {
        // Scrollback is 100 lines on a 10-row screen, so the first lines fall out.
        let session = spawn("printf 'first-line\\n'; seq 1 300; sleep 5");
        assert!(wait_for_matches(&session, "300", 1));
        let mut first = Pattern::new("first-line", SearchOptions::default()).unwrap();
        assert!(session.search_excerpts(&mut first, 0, 5).is_empty());
        let mut recent = Pattern::new("299", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut recent, 0, 5);
        assert_eq!(excerpts.len(), 1);
        assert_eq!(excerpts[0].output_generation, session.output_generation());
    }

    #[test]
    fn reveal_scrolls_an_offscreen_excerpt_into_view() {
        let session = spawn("seq 1 60; sleep 5");
        assert!(wait_for_matches(&session, "60", 1));
        let mut pattern = Pattern::new("20", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 0, 1);
        assert_eq!(excerpts.len(), 1);
        let line = excerpts[0].start_line;
        assert!(line < 0, "line 20 should be in history, got {line}");
        session.reveal(line);
        let offset = session.with_term(|t| t.grid().display_offset() as i32);
        let rows = session.with_term(|t| t.screen_lines() as i32);
        assert!((-offset..rows - offset).contains(&line));
    }

    #[test]
    fn new_output_changes_the_generation_that_guards_a_source_link() {
        let session = spawn("cat");
        session.write(&b"alpha\n"[..]);
        assert!(wait_for_matches(&session, "alpha", 2));
        let mut pattern = Pattern::new("alpha", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 0, 5);
        assert!(!excerpts.is_empty());
        let stale = excerpts[0].output_generation;
        session.write(&b"beta\n"[..]);
        assert!(wait_for_matches(&session, "beta", 2));
        assert_ne!(session.output_generation(), stale);
    }

    #[test]
    fn large_scrollback_search_respects_the_limit() {
        let session = spawn("seq 1 5000 | sed 's/^/ERROR /'; sleep 5");
        assert!(wait_for_matches(&session, "ERROR 5000", 1));
        let mut pattern = Pattern::new("ERROR", SearchOptions::default()).unwrap();
        let excerpts = session.search_excerpts(&mut pattern, 2, 5);
        // Adjacent matches share context, so fewer than `limit` windows can come back.
        assert!(!excerpts.is_empty() && excerpts.len() <= 5);
        assert!(excerpts.iter().all(|e| e.text.lines().count() <= 5));
    }

    #[test]
    fn no_match_is_none() {
        let session = spawn("printf 'alpha\\n'; sleep 5");
        assert!(wait_for_matches(&session, "alpha", 1));
        let mut pattern = Pattern::new("zzz", SearchOptions::default()).unwrap();
        assert!(session.find(&mut pattern, None, true).is_none());
    }

    #[test]
    fn step_helpers_wrap_at_grid_boundaries() {
        let oldest = Point::new(Line(-5), Column(0));
        let newest = Point::new(Line(9), Column(39));
        assert_eq!(step_forward(newest, oldest, newest), oldest);
        assert_eq!(step_backward(oldest, oldest, newest), newest);
        assert_eq!(
            step_forward(Point::new(Line(2), Column(39)), oldest, newest),
            Point::new(Line(3), Column(0))
        );
        assert_eq!(
            step_backward(Point::new(Line(3), Column(0)), oldest, newest),
            Point::new(Line(2), Column(39))
        );
        assert_eq!(
            step_forward(Point::new(Line(12), Column(0)), oldest, newest),
            oldest
        );
        assert_eq!(
            step_backward(Point::new(Line(-9), Column(0)), oldest, newest),
            newest
        );
        // Shrunk 1-column grid must clamp without underflowing usize.
        let one_col_newest = Point::new(Line(9), Column(0));
        assert_eq!(
            step_backward(Point::new(Line(4), Column(5)), oldest, one_col_newest),
            Point::new(Line(4), Column(0))
        );
        // Shrunk multi-column grid clamps onto newest.column without skipping it.
        assert_eq!(
            step_backward(Point::new(Line(4), Column(50)), oldest, newest),
            Point::new(Line(4), Column(39))
        );
    }

    #[test]
    fn single_match_wraps_back_to_itself_in_both_directions() {
        let session = spawn("printf 'alpha\\nonly-one\\nomega\\n'; sleep 5");
        assert!(wait_for_matches(&session, "only-one", 1));
        let mut pattern = Pattern::new("only-one", SearchOptions::default()).unwrap();
        let first = session.find(&mut pattern, None, true).unwrap();
        assert_eq!(
            session.find(&mut pattern, Some(&first), true),
            Some(first.clone())
        );
        assert_eq!(session.find(&mut pattern, Some(&first), false), Some(first));
    }
}
