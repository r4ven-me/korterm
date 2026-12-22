//! ANSI snapshot of the active grid, not a complete terminal checkpoint.
//!
//! Preserve drawing attributes and cursor state for subsequent output. Scrollback, saved
//! cursors, inactive grids, custom palettes, hyperlinks and arbitrary terminal modes are omitted.
//! Deleted wide-character halves require separate reconstruction. Orphan spacers become ordinary
//! blanks; their internal layout flags and later editing semantics can differ. Historical wrap
//! flags around damaged rows can also normalize. A one-column grid cannot display wide glyphs.

use std::fmt::Write;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

const ATTRIBUTES: Flags = Flags::from_bits_retain(
    Flags::INVERSE.bits()
        | Flags::BOLD.bits()
        | Flags::DIM.bits()
        | Flags::ITALIC.bits()
        | Flags::HIDDEN.bits()
        | Flags::STRIKEOUT.bits()
        | Flags::ALL_UNDERLINES.bits(),
);

type Style = (Color, Color, Flags, Option<Color>);

fn style(cell: &Cell) -> Style {
    (
        cell.fg,
        cell.bg,
        cell.flags & ATTRIBUTES,
        cell.underline_color(),
    )
}

fn color(out: &mut String, value: Color, background: bool) {
    let selector = if background { 48 } else { 38 };
    match value {
        Color::Spec(rgb) => {
            let _ = write!(out, ";{selector};2;{};{};{}", rgb.r, rgb.g, rgb.b);
        }
        Color::Indexed(index) => {
            let _ = write!(out, ";{selector};5;{index}");
        }
        Color::Named(named) => {
            let index = named as usize;
            let code = match named {
                NamedColor::Foreground => 39,
                NamedColor::Background => 49,
                _ if index < 8 => 30 + index + usize::from(background) * 10,
                _ if index < 16 => 90 + index - 8 + usize::from(background) * 10,
                // These renderer-only names cannot be assigned by SGR in the active grid.
                _ => {
                    if background {
                        49
                    } else {
                        39
                    }
                }
            };
            let _ = write!(out, ";{code}");
        }
    }
}

fn sgr(out: &mut String, cell: &Cell) {
    out.push_str("\x1b[0");
    color(out, cell.fg, false);
    color(out, cell.bg, true);
    for (flag, code) in [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
        (Flags::UNDERLINE, "4"),
        (Flags::DOUBLE_UNDERLINE, "4:2"),
        (Flags::UNDERCURL, "4:3"),
        (Flags::DOTTED_UNDERLINE, "4:4"),
        (Flags::DASHED_UNDERLINE, "4:5"),
    ] {
        if cell.flags.contains(flag) {
            out.push(';');
            out.push_str(code);
        }
    }
    if let Some(underline) = cell.underline_color() {
        match underline {
            Color::Spec(rgb) => {
                let _ = write!(out, ";58:2::{}:{}:{}", rgb.r, rgb.g, rgb.b);
            }
            Color::Indexed(index) => {
                let _ = write!(out, ";58:5:{index}");
            }
            _ => {}
        }
    }
    out.push('m');
}

fn glyph(out: &mut String, cell: &Cell) {
    // Tabs already occupy their expanded grid cells. Never execute cell controls.
    out.push(if cell.c.is_control() { ' ' } else { cell.c });
    if let Some(combining) = cell.zerowidth() {
        out.extend(combining.iter().copied().filter(|c| !c.is_control()));
    }
}

fn wide_pair<T>(term: &Term<T>, row: usize, column: usize) -> bool {
    let line = &term.grid()[Line(row as i32)];
    column + 1 < term.columns()
        && line[Column(column)].flags.contains(Flags::WIDE_CHAR)
        && !line[Column(column)]
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        && line[Column(column + 1)]
            .flags
            .contains(Flags::WIDE_CHAR_SPACER)
        && !line[Column(column + 1)]
            .flags
            .intersects(Flags::WIDE_CHAR | Flags::LEADING_WIDE_CHAR_SPACER)
}

fn intact_row<T>(term: &Term<T>, row: usize) -> bool {
    let line = &term.grid()[Line(row as i32)];
    (0..term.columns()).all(|column| {
        let flags = line[Column(column)].flags;
        (!flags.contains(Flags::WIDE_CHAR) || wide_pair(term, row, column))
            && (!flags.contains(Flags::WIDE_CHAR_SPACER)
                || (column > 0 && wide_pair(term, row, column - 1)))
            && (!flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
                || (column + 1 == term.columns()
                    && flags.contains(Flags::WRAPLINE)
                    && row + 1 < term.screen_lines()
                    && wide_pair(term, row + 1, 0)))
    })
}

/// Position damaged cells explicitly instead of assuming skipped spacers consumed a column.
/// ECH removes a generated spacer without clearing its surviving wide lead.
fn damaged_row<T>(out: &mut String, term: &Term<T>, row: usize) {
    let line = &term.grid()[Line(row as i32)];
    let last = term.columns() - 1;
    let clipped_wide = line[Column(last)].flags.contains(Flags::WIDE_CHAR);
    if clipped_wide && last > 0 {
        // ICH can leave a wide lead in the final column. Recreate it before painting its
        // neighbors, since printing that glyph directly in the final column would wrap.
        let _ = write!(out, "\x1b[{};{}H", row + 1, last);
        sgr(out, &line[Column(last)]);
        glyph(out, &line[Column(last)]);
        let _ = write!(out, "\x1b[{};{}H\x1b[@", row + 1, last);
    }
    let mut column = 0;
    while column < term.columns() {
        let cell = &line[Column(column)];
        if clipped_wide && column == last && last > 0 {
            break;
        }
        let pair = wide_pair(term, row, column);
        let _ = write!(out, "\x1b[{};{}H", row + 1, column + 1);
        sgr(out, cell);
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            || (term.columns() == 1 && cell.flags.contains(Flags::WIDE_CHAR))
        {
            out.push(' ');
        } else {
            glyph(out, cell);
            if !pair && cell.flags.contains(Flags::WIDE_CHAR) {
                let _ = write!(out, "\x1b[{};{}H\x1b[X", row + 1, column + 2);
            }
        }
        column += if pair { 2 } else { 1 };
    }
}

pub(super) fn serialize<T: EventListener>(term: &Term<T>) -> String {
    // Explicit positioning avoids LF-induced scrolling, including the lower-right cell.
    // ED 2 moves even a blank screen into alacritty's history. ED 0 from home does not.
    let mut out = String::new();
    if term.mode().contains(TermMode::ALT_SCREEN) {
        // The grid below is the alternate screen. Entering it first lets a later leave work.
        out.push_str("\x1b[?1049h");
    }
    out.push_str("\x1b[0m\x1b[?6l\x1b[4l\x1b[r\x1b[?7h\x1b[H\x1b[J");
    let grid = term.grid();
    let cursor = &grid.cursor;
    if cursor.input_needs_wrap {
        // Save pending wrap before drawing. Repainting a damaged final glyph could wrap or
        // destroy its neighbor. Rendering below replaces this temporary space before DECRC.
        let _ = write!(
            out,
            "\x1b[{};{}H \x1b7",
            cursor.point.line.0 + 1,
            cursor.point.column.0 + 1
        );
    }
    let mut previous = None;
    let mut previous_intact = true;
    for row in 0..term.screen_lines() {
        if !intact_row(term, row) {
            damaged_row(&mut out, term, row);
            previous = None;
            previous_intact = false;
            continue;
        }
        let wrapped = row > 0
            && previous_intact
            && grid[Line(row as i32 - 1)][Column(term.columns() - 1)]
                .flags
                .contains(Flags::WRAPLINE);
        if !wrapped {
            let _ = write!(out, "\x1b[{};1H", row + 1);
        }
        for column in 0..term.columns() {
            let cell = &grid[Line(row as i32)][Column(column)];
            // The next wide glyph recreates both spacers, including a wrap placeholder.
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let current = style(cell);
            if previous != Some(current) {
                sgr(&mut out, cell);
                previous = Some(current);
            }
            glyph(&mut out, cell);
        }
        previous_intact = true;
    }

    if cursor.input_needs_wrap {
        out.push_str("\x1b8");
    } else {
        let _ = write!(
            out,
            "\x1b[{};{}H",
            cursor.point.line.0 + 1,
            cursor.point.column.0 + 1
        );
    }
    sgr(&mut out, &cursor.template);

    let cursor_style = term.cursor_style();
    let shape = match cursor_style.shape {
        CursorShape::Underline => 3,
        CursorShape::Beam => 5,
        _ => 1,
    } + usize::from(!cursor_style.blinking);
    let _ = write!(out, "\x1b[{shape} q");
    out.push_str(
        if term.mode().contains(TermMode::SHOW_CURSOR) && cursor_style.shape != CursorShape::Hidden
        {
            "\x1b[?25h"
        } else {
            "\x1b[?25l"
        },
    );
    if !term.mode().contains(TermMode::LINE_WRAP) {
        out.push_str("\x1b[?7l");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{screen_of, ReplayAction, ReplayEvent, Session, SessionOptions, TermSize};
    use alacritty_terminal::event::Event;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;
    use std::time::Duration;

    #[derive(Clone)]
    struct Sink;
    impl EventListener for Sink {
        fn send_event(&self, _: Event) {}
    }

    fn terminal(columns: usize, lines: usize) -> Term<Sink> {
        Term::new(Config::default(), &TermSize::new(columns, lines), Sink)
    }

    fn assert_grid<T: EventListener>(left: &Term<Sink>, right: &Term<T>) {
        assert_grid_except(left, right, Flags::empty());
    }

    fn assert_grid_except<T: EventListener>(left: &Term<Sink>, right: &Term<T>, ignored: Flags) {
        for row in 0..left.screen_lines() {
            for col in 0..left.columns() {
                let a = &left.grid()[Line(row as i32)][Column(col)];
                let b = &right.grid()[Line(row as i32)][Column(col)];
                assert_eq!(
                    (a.c, a.fg, a.bg, a.flags - ignored),
                    (b.c, b.fg, b.bg, b.flags - ignored),
                    "cell {row},{col}"
                );
                assert_eq!(
                    a.zerowidth().unwrap_or_default(),
                    b.zerowidth().unwrap_or_default()
                );
                assert_eq!(a.underline_color(), b.underline_color());
            }
        }
        assert_eq!(left.grid().cursor.point, right.grid().cursor.point);
        assert_eq!(
            left.grid().cursor.input_needs_wrap,
            right.grid().cursor.input_needs_wrap
        );
        assert_eq!(
            style(&left.grid().cursor.template),
            style(&right.grid().cursor.template)
        );
        assert_eq!(
            left.mode().contains(TermMode::SHOW_CURSOR),
            right.mode().contains(TermMode::SHOW_CURSOR)
        );
        assert_eq!(left.cursor_style(), right.cursor_style());
    }

    fn roundtrip(initial: &str, continuation: &str, columns: usize, lines: usize) {
        let mut original = terminal(columns, lines);
        let mut source: Processor = Processor::new();
        source.advance(&mut original, initial.as_bytes());
        let mut restored = terminal(columns, lines);
        let mut target: Processor = Processor::new();
        target.advance(&mut restored, serialize(&original).as_bytes());
        assert_grid(&original, &restored);
        assert_eq!(
            restored.grid().history_size(),
            0,
            "snapshot must not scroll"
        );
        source.advance(&mut original, continuation.as_bytes());
        target.advance(&mut restored, continuation.as_bytes());
        assert_grid(&original, &restored);
    }

    #[test]
    fn colors_attributes_combining_and_painted_spaces() {
        roundtrip(
            "\x1b[31;44;1;2;3;4;7;8;9mAé\u{301}界\x1b[0m\x1b[38;5;173;48;5;24m Z  \x1b[2;1H\x1b[38;2;1;2;3;48;2;4;5;6;4:3;58:2::7:8:9m    \x1b[3;1H\x1b[91;107;4:2mD\x1b[4:4mE\x1b[4:5mF\x1b[?25l\x1b[6 q",
            "next\x1b[0m!", 16, 4,
        );
        for index in 0..8 {
            roundtrip(
                &format!(
                    "\x1b[{};{}mA\x1b[{};{}mB",
                    30 + index,
                    40 + index,
                    90 + index,
                    100 + index
                ),
                "C",
                8,
                3,
            );
        }
    }

    #[test]
    fn blank_screen_preserves_current_sgr_and_cursor() {
        roundtrip("\x1b[3;4H\x1b[32;45;1m\x1b[?25l", "X", 8, 3);
        roundtrip("\x1b[48;5;22m\x1b[2J\x1b[2;3H", "X", 8, 3);
    }

    #[test]
    fn pending_wrap_and_lower_right_do_not_add_scroll() {
        roundtrip("12345678", "X", 8, 3);
        roundtrip("\x1b[3;1H\x1b[31;46m12345678", "Y", 8, 3);
        roundtrip("\x1b[3;1H123456界\u{301}", "Z", 8, 3);
    }

    #[test]
    fn wrapped_rows_and_wide_wrap_placeholder() {
        roundtrip("12345678ABCDE", "more", 8, 3);
        roundtrip("1234567界\u{301}X", "more", 8, 3);
        roundtrip("\x1b[?7l123456789", "Z", 8, 3);
    }

    fn damaged_roundtrip(initial: &str, continuation: &str) {
        let mut original = terminal(8, 3);
        let mut source: Processor = Processor::new();
        source.advance(&mut original, initial.as_bytes());
        assert!((0..3).any(|row| !intact_row(&original, row)));
        let mut restored = terminal(8, 3);
        let mut target: Processor = Processor::new();
        target.advance(&mut restored, serialize(&original).as_bytes());
        // Spacer and historical wrap flags can normalize. Compare characters in every actual
        // column, wide leads, colors, drawing attributes, combining data and cursor state.
        let normalized =
            Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::WRAPLINE;
        assert_grid_except(&original, &restored, normalized);
        assert_eq!(
            restored.grid().history_size(),
            0,
            "snapshot must not scroll"
        );
        let history_before = original.grid().history_size();
        source.advance(&mut original, continuation.as_bytes());
        target.advance(&mut restored, continuation.as_bytes());
        assert_grid_except(&original, &restored, normalized);
        assert_eq!(
            restored.grid().history_size(),
            original.grid().history_size() - history_before
        );
    }

    #[test]
    fn dch_orphan_spacer_and_lead_keep_actual_columns() {
        damaged_roundtrip("界AB\r\x1b[P", "Z");
        damaged_roundtrip("界AB\x1b[1;2H\x1b[P", "Z");
        damaged_roundtrip("\x1b[3;1H\x1b[31;44m界AB\r\x1b[P", "Z");
        damaged_roundtrip("\x1b[3;1H界AB\x1b[3;2H\x1b[P", "Z");
    }

    #[test]
    fn ech_orphan_lead_does_not_shift_text_or_scroll_at_lower_right() {
        damaged_roundtrip("界AB\x1b[1;2H\x1b[X", "Z");
        damaged_roundtrip("\x1b[3;1H界AB\x1b[3;2H\x1b[X", "Z");
        damaged_roundtrip("\x1b[3;1H123456界\x1b[3;8H\x1b[X", "Z");
        // ECH does not clear pending wrap. Subsequent output must scroll exactly once.
        damaged_roundtrip("\x1b[3;1H123456界\x1b[X", "Z");
    }

    #[test]
    fn orphan_leading_wide_spacer_does_not_shift_following_rows() {
        damaged_roundtrip("1234567界AB\x1b[2;1H\x1b[2X", "Z");
        damaged_roundtrip("1234567界AB\x1b[2;1H\x1b[P", "Z");
        damaged_roundtrip("\x1b[2;1H1234567界AB\x1b[3;1H\x1b[2X", "Z");
    }

    #[test]
    fn ich_clipped_wide_lead_stays_in_last_column() {
        damaged_roundtrip("\x1b[3;7H界\x1b[3;7H\x1b[@", "Z");
    }

    #[test]
    fn snapshot_uses_active_grid_despite_scrollback_view() {
        let mut original = terminal(8, 3);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(&mut original, b"history\r\nactive\r\nrows\r\nlast");
        original.scroll_display(alacritty_terminal::grid::Scroll::Top);
        let mut restored = terminal(8, 3);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(&mut restored, serialize(&original).as_bytes());
        assert_grid(&original, &restored);
    }

    #[test]
    fn recording_snapshot_survives_safe_replay_and_restart() {
        let options = || SessionOptions {
            size: Some(TermSize::new(8, 3)),
            ..SessionOptions::default()
        };
        let source = Session::replay(options(), b"\x1b[31;44m12345678".to_vec()).unwrap();
        let snapshot = source.with_term(screen_of).ansi.unwrap();
        let replay = Session::replay_events(
            options(),
            vec![
                ReplayEvent {
                    at: Duration::ZERO,
                    action: ReplayAction::Output(snapshot.into_bytes()),
                },
                ReplayEvent {
                    at: Duration::from_secs(1),
                    action: ReplayAction::Output(b"X".to_vec()),
                },
            ],
        )
        .unwrap();
        let mut expected = terminal(8, 3);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(&mut expected, b"\x1b[31;44m12345678X");
        replay.advance_replay(Duration::from_secs(2)).unwrap();
        replay.with_term(|term| assert_grid(&expected, term));
        replay.restart_replay().unwrap();
        replay.advance_replay(Duration::from_secs(2)).unwrap();
        replay.with_term(|term| assert_grid(&expected, term));
    }
}
