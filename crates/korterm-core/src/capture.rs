//! Explicit, in-memory PTY episodes. This is a linear transcript, not command tracking.
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::{Params, Parser, Perform};

pub const DEFAULT_LIMIT: usize = 64 * 1024;
pub const MAX_LIMIT: usize = 4 * 1024 * 1024;
/// Reservations include completed, unconsumed episodes. No rolling tail or silent eviction.
pub const GLOBAL_LIMIT: usize = 8 * 1024 * 1024;
pub const CAPTURE_TTL: Duration = Duration::from_secs(10 * 60);
pub const MAX_CAPTURE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub const RESULT_TTL: Duration = Duration::from_secs(15 * 60);
static RESERVED: AtomicUsize = AtomicUsize::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_identity() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Starting,
    Unavailable,
    Capturing,
    Completed,
    LimitReached,
    SessionClosed,
    TimeLimit,
    Expired,
}

#[derive(Debug, Clone)]
pub struct Episode {
    pub episode_id: u64,
    pub state: State,
    pub text: String,
    pub bytes: usize,
}

pub(crate) type SharedCapture = Arc<Mutex<Capture>>;
#[derive(Clone)]
pub struct Handle(pub(crate) SharedCapture);

impl Handle {
    /// Lightweight UI polling; does not copy an episode on every frame.
    pub fn status(&self) -> (State, usize) {
        let (state, bytes, _) = self.activity();
        (state, bytes)
    }

    /// Lightweight UI polling with a monotonic output counter (catches equal-length `\r` redraws).
    pub fn activity(&self) -> (State, usize, u64) {
        let mut capture = self.0.lock().unwrap_or_else(|p| p.into_inner());
        capture.expire();
        (
            capture.body.state,
            capture.body.bytes(),
            capture.activity_seq,
        )
    }

    pub fn snapshot(&self) -> Episode {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).snapshot()
    }

    pub fn discard(&self) -> bool {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).discard()
    }

    /// Atomically cancels any queued/active capture, scrubs buffered bytes, and returns to `Idle`.
    pub fn cancel_and_discard(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .cancel_and_discard()
    }
}
pub(crate) fn shared() -> SharedCapture {
    Arc::new(Mutex::new(Capture::default()))
}

/// Always keep the parser running, including before Start and during alternate screens.
#[derive(Default)]
pub(crate) struct Capture {
    parser: Parser,
    body: Body,
    string_filter: StringFilter,
    active_token: Option<u64>,
    activity_seq: u64,
    closed: bool,
}

#[derive(Default)]
enum StringFilter {
    #[default]
    Normal,
    Escape,
    String(bool),
}

struct Body {
    episode_id: u64,
    state: State,
    text: String,
    line: Vec<char>,
    line_bytes: usize,
    column: usize,
    erased_prefix: usize,
    limit: usize,
    reserved: usize,
    alt: bool,
    started: Option<Instant>,
    capture_ttl: Duration,
    ended: Option<Instant>,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            episode_id: 0,
            state: State::Idle,
            text: String::new(),
            line: Vec::new(),
            line_bytes: 0,
            column: 0,
            erased_prefix: 0,
            limit: 0,
            reserved: 0,
            alt: false,
            started: None,
            capture_ttl: CAPTURE_TTL,
            ended: None,
        }
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        RESERVED.fetch_sub(self.reserved, Ordering::Relaxed);
    }
}

impl Capture {
    pub(crate) fn active_token(&self) -> Option<u64> {
        self.active_token
    }

    pub(crate) fn queue_start(&mut self, timeout: Duration) -> bool {
        if self.closed || self.body.state != State::Idle {
            return false;
        }
        self.active_token = Some(next_identity());
        self.activity_seq = 0;
        self.body.state = State::Starting;
        self.body.capture_ttl = timeout.clamp(Duration::from_secs(1), MAX_CAPTURE_TTL);
        self.body.started = Some(Instant::now());
        true
    }

    pub(crate) fn close(&mut self) {
        self.closed = true;
        self.stop(State::SessionClosed);
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.expire();
        if self.body.state == State::Capturing && !bytes.is_empty() {
            self.activity_seq = self.activity_seq.wrapping_add(1);
        }
        // OSC/DCS/APC strings have no transcript meaning. Strip them before VTE's std parser
        // (which otherwise grows an OSC Vec without a bound), even outside an active episode.
        for &byte in bytes {
            match self.string_filter {
                StringFilter::Normal if byte == 0x1b => self.string_filter = StringFilter::Escape,
                StringFilter::Escape if matches!(byte, b']' | b'P' | b'X' | b'^' | b'_') => {
                    self.parser.advance(&mut self.body, &[0x18]);
                    self.string_filter = StringFilter::String(false);
                }
                StringFilter::Escape if byte == 0x1b => (),
                StringFilter::Escape => {
                    self.parser.advance(&mut self.body, &[0x1b, byte]);
                    self.string_filter = StringFilter::Normal;
                }
                StringFilter::String(escaped) => {
                    self.string_filter =
                        if matches!(byte, 7 | 0x18 | 0x1a) || (escaped && byte == b'\\') {
                            StringFilter::Normal
                        } else if escaped && byte != 0x1b {
                            // ESC without ST ends the string and starts a new sequence, as in VTE.
                            if matches!(byte, b']' | b'P' | b'X' | b'^' | b'_') {
                                StringFilter::String(false)
                            } else {
                                self.parser.advance(&mut self.body, &[0x1b, byte]);
                                StringFilter::Normal
                            }
                        } else {
                            StringFilter::String(byte == 0x1b)
                        };
                }
                StringFilter::Normal => self.parser.advance(&mut self.body, &[byte]),
            }
        }
    }

    pub(crate) fn start(&mut self, limit: usize) -> bool {
        if self.closed || !matches!(self.body.state, State::Idle | State::Starting) {
            return false;
        }
        let limit = limit.clamp(1024, MAX_LIMIT);
        if RESERVED
            .try_update(Ordering::AcqRel, Ordering::Acquire, |total| {
                total.checked_add(limit).filter(|sum| *sum <= GLOBAL_LIMIT)
            })
            .is_err()
        {
            self.body.state = State::Unavailable;
            self.body.ended = Some(Instant::now());
            return false;
        }
        self.body.limit = limit;
        self.body.episode_id = next_identity();
        self.body.reserved = limit;
        self.body.state = State::Capturing;
        self.body.started = Some(Instant::now());
        if self.body.alt {
            self.body
                .note("[alternate screen already active; output omitted]");
        }
        true
    }

    pub(crate) fn start_token(&mut self, token: u64, limit: usize) -> bool {
        if self.active_token != Some(token) {
            return false;
        }
        self.start(limit)
    }

    pub(crate) fn stop(&mut self, state: State) {
        if matches!(self.body.state, State::Capturing | State::Starting) {
            self.body.state = state;
            self.body.ended = Some(Instant::now());
        }
    }

    pub(crate) fn stop_token(&mut self, token: u64, state: State) {
        if self.active_token == Some(token) {
            self.stop(state);
        }
    }

    pub(crate) fn snapshot(&mut self) -> Episode {
        self.expire();
        let mut text = self.body.text.clone();
        text.extend(self.body.line.iter());
        Episode {
            episode_id: self.body.episode_id,
            state: self.body.state,
            bytes: text.len(),
            text,
        }
    }

    fn expire(&mut self) {
        if matches!(self.body.state, State::Capturing | State::Starting)
            && self
                .body
                .started
                .is_some_and(|start| start.elapsed() >= self.body.capture_ttl)
        {
            self.stop(State::TimeLimit);
        }
        if self.body.state == State::LimitReached && self.body.ended.is_none() {
            self.body.ended = Some(Instant::now());
        }
        if self
            .body
            .ended
            .is_some_and(|end| end.elapsed() >= RESULT_TTL)
        {
            self.discard();
            self.body.state = State::Expired;
        }
    }

    pub(crate) fn discard(&mut self) -> bool {
        if matches!(self.body.state, State::Capturing | State::Starting) {
            return false;
        }
        self.cancel_and_discard()
    }

    pub(crate) fn cancel_and_discard(&mut self) -> bool {
        self.active_token = None;
        self.activity_seq = 0;
        let alt = self.body.alt;
        self.body = Body::default();
        self.body.alt = alt;
        true
    }
}

impl Body {
    fn bytes(&self) -> usize {
        self.text.len() + self.line_bytes
    }

    fn room(&mut self, extra: usize) -> bool {
        if self.bytes().saturating_add(extra) > self.limit {
            self.state = State::LimitReached;
            false
        } else {
            true
        }
    }

    fn newline(&mut self) {
        if self.room(1) {
            self.text.extend(self.line.drain(..));
            self.line_bytes = 0;
            self.text.push('\n');
            self.column = 0;
        }
    }

    fn note(&mut self, note: &str) {
        if !self.line.is_empty() {
            self.newline();
        }
        if self.state == State::Capturing && self.room(note.len() + 1) {
            self.text.push_str(note);
            self.text.push('\n');
        }
    }
}

impl Perform for Body {
    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if byte == b'c' && !ignore && intermediates.is_empty() && self.alt {
            if self.state == State::Capturing {
                self.note("[terminal reset; alternate screen left]");
            }
            self.alt = false;
        }
    }

    fn print(&mut self, c: char) {
        if self.state != State::Capturing || self.alt || c.is_control() {
            return;
        }
        // Bound both cursor padding and Unicode storage before allocating.
        let old = self.line.get(self.column).map_or(0, |c| c.len_utf8());
        let padding = self.column.saturating_sub(self.line.len());
        if !self.room(padding + c.len_utf8().saturating_sub(old)) {
            return;
        }
        self.line_bytes = self.line_bytes + padding + c.len_utf8() - old;
        self.erased_prefix = 0;
        self.line.resize(self.column.max(self.line.len()), ' ');
        if self.column == self.line.len() {
            self.line.push(c);
        } else {
            self.line[self.column] = c;
        }
        self.column += 1;
    }

    fn execute(&mut self, byte: u8) {
        if self.state != State::Capturing || self.alt {
            return;
        }
        match byte {
            b'\n' => self.newline(),
            b'\r' => {
                self.column = 0;
                self.erased_prefix = 0;
            }
            8 => self.column = self.column.saturating_sub(1),
            b'\t' => {
                let end = (self.column / 8 + 1) * 8;
                while self.column < end && self.state == State::Capturing {
                    self.print(' ');
                }
            }
            _ => (),
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        if intermediates == b"?" && matches!(action, 'h' | 'l') {
            if params.iter().any(|p| matches!(p[0], 47 | 1047 | 1049)) {
                let entering = action == 'h';
                if self.alt != entering && self.state == State::Capturing {
                    self.note(if entering {
                        "[alternate screen entered; output omitted]"
                    } else {
                        "[alternate screen left; capture resumed]"
                    });
                }
                self.alt = entering;
            }
            return;
        }
        if self.state != State::Capturing || self.alt || !intermediates.is_empty() {
            return;
        }
        let n = params.iter().next().map_or(0, |p| usize::from(p[0]));
        match action {
            // Erase below the cursor leaves the cursor in place: only the line tail changes.
            'J' if n == 0 => {
                let keep = self.column.min(self.line.len());
                self.line_bytes -= self.line[keep..]
                    .iter()
                    .map(|c| c.len_utf8())
                    .sum::<usize>();
                self.line.truncate(keep);
                self.erased_prefix = 0;
            }
            'J' => {
                self.note("[screen redraw; cursor motion omitted]");
                self.column = 0;
            }
            'K' => match n {
                0 => {
                    let keep = self.column.min(self.line.len());
                    self.line_bytes -= self.line[keep..]
                        .iter()
                        .map(|c| c.len_utf8())
                        .sum::<usize>();
                    self.line.truncate(keep);
                    self.erased_prefix = 0;
                }
                1 => {
                    let end = (self.column + 1).min(self.line.len());
                    let start = self.erased_prefix.min(end);
                    for cell in &mut self.line[start..end] {
                        self.line_bytes = self.line_bytes - cell.len_utf8() + 1;
                        *cell = ' ';
                    }
                    self.erased_prefix = self.erased_prefix.max(end);
                }
                2 => {
                    self.line.clear();
                    self.line_bytes = 0;
                    self.erased_prefix = 0;
                }
                _ => (),
            },
            'G' | '`' => self.column = n.max(1).saturating_sub(1).min(self.limit),
            'C' => self.column = self.column.saturating_add(n.max(1)).min(self.limit),
            'D' => self.column = self.column.saturating_sub(n.max(1)),
            // Colours and modes do not add transcript text. Screen motion cannot be reconstructed.
            'A' | 'B' | 'E' | 'F' | 'H' | 'f' => {
                self.note("[screen redraw; cursor motion omitted]");
                self.column = 0;
            }
            _ => (),
        }
    }
}

/// One visible line only. Unicode Cc/Cf, separators and combining format characters are rejected.
pub fn transfer_text_is_allowed(text: &str) -> bool {
    if text.is_empty() || text.len() > 4096 {
        return false;
    }
    use regex_syntax::hir::{Class, ClassUnicode, HirKind};
    static VISIBLE: std::sync::LazyLock<ClassUnicode> = std::sync::LazyLock::new(|| {
        let hir = regex_syntax::Parser::new()
            .parse(r"[\p{L}\p{N}]")
            .expect("static Unicode categories");
        match hir.kind() {
            HirKind::Class(Class::Unicode(class)) => class.clone(),
            _ => unreachable!(),
        }
    });
    text.chars().all(|c| {
        if (' '..='~').contains(&c) {
            return true;
        }
        let ranges = VISIBLE.ranges();
        let index = ranges.partition_point(|range| range.end() < c);
        ranges.get(index).is_some_and(|range| range.start() <= c)
            && !matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(bytes: &[u8], split: usize) -> Episode {
        let mut capture = Capture::default();
        assert!(capture.start(4096));
        capture.feed(&bytes[..split]);
        capture.feed(&bytes[split..]);
        capture.stop(State::Completed);
        capture.snapshot()
    }

    #[test]
    fn streaming_utf8_ansi_cr_backspace_and_no_final_newline() {
        let bytes =
            "prompt> \u{1b}[31mé中\u{1b}[0m\nprogress 99%\rOK\u{1b}[K\nabc\u{8}d".as_bytes();
        for split in 0..=bytes.len() {
            let result = episode(bytes, split);
            assert_eq!(result.text, "prompt> é中\nOK\nabd", "split {split}");
        }
        let mut capture = Capture::default();
        capture.feed(b"old prompt without newline");
        assert!(capture.start(4096));
        capture.feed(b"new");
        assert_eq!(capture.snapshot().text, "new");
        let mut capture = Capture::default();
        capture.feed(&[0xc3]);
        assert!(capture.start(4096));
        capture.feed(&[0xa9]);
        assert_eq!(capture.snapshot().text, "é");
        capture.feed(b"\x1b[2Jafter-clear");
        let result = capture.snapshot();
        assert!(result.text.starts_with("é\n"));
        assert!(result.text.contains("redraw"));
        assert!(result.text.ends_with("after-clear"));
    }

    #[test]
    fn osc_strings_are_streamed_without_storage_or_side_effects() {
        let bytes = b"a\x1b]8;;https://invalid/\x1b\\link\x1b]8;;\x1b\\\x1b]52;c;secret\x07b";
        for split in 0..=bytes.len() {
            assert_eq!(episode(bytes, split).text, "alinkb");
        }
        let mut capture = Capture::default();
        assert!(capture.start(1024));
        capture.feed(b"\x1b]");
        for _ in 0..1000 {
            capture.feed(&[b'x'; 8192]);
        }
        capture.feed(b"\x07visible");
        assert_eq!(capture.snapshot().text, "visible");
    }

    #[test]
    fn unterminated_string_ends_at_the_next_escape_and_erase_below_adds_no_line() {
        let result = episode(b"a\x1b]0;title\x1b[31mred\x1b[0m b", 5);
        assert_eq!(result.text, "ared b");
        let result = episode(b"prompt$ \x1b[Jnext", 3);
        assert_eq!(result.text, "prompt$ next");
    }

    #[test]
    fn long_line_with_many_sgr_sequences_is_linear() {
        let mut capture = Capture::default();
        assert!(capture.start(MAX_LIMIT));
        let chunk = "x\x1b[m".repeat(50_000);
        let begin = Instant::now();
        for _ in 0..10 {
            capture.feed(chunk.as_bytes());
        }
        assert!(begin.elapsed() < Duration::from_secs(5));
        assert_eq!(capture.snapshot().text.len(), 500_000);
    }

    #[test]
    fn alternate_intervals_are_omitted_even_when_capture_starts_inside_one() {
        let bytes = b"before\x1b[?1049hSECRET TUI\x1b[?1049lafter";
        for split in 0..=bytes.len() {
            let result = episode(bytes, split);
            assert!(!result.text.contains("SECRET"));
            assert!(result.text.contains("alternate screen entered"));
            assert!(result.text.ends_with("after"));
        }
        let mut capture = Capture::default();
        capture.feed(b"\x1b[?1049h");
        assert!(capture.start(4096));
        capture.feed(b"hidden\x1b[?1049lshown");
        let result = capture.snapshot();
        assert!(result.text.contains("already active"));
        assert!(!result.text.contains("hidden"));
        assert!(result.text.ends_with("shown"));
    }

    #[test]
    fn limits_keep_the_beginning_and_refuse_overwrite_until_discarded() {
        let mut capture = Capture::default();
        assert!(capture.start(1024));
        capture.feed(&[b'a'; 1025]);
        let result = capture.snapshot();
        assert_eq!(result.state, State::LimitReached);
        assert_eq!(result.text, "a".repeat(1024));
        assert!(!capture.start(4096));
        capture.feed(b"new text");
        assert_eq!(capture.snapshot().text, result.text);
        assert!(capture.discard());
        assert!(capture.start(1024));
        capture.stop(State::Completed);
        assert_eq!(capture.snapshot().text, "");
    }

    #[test]
    #[ignore = "global reservation boundary; run alone with --test-threads=1"]
    fn global_budget_includes_completed_episodes_and_releases_on_drop() {
        let mut captures = Vec::new();
        loop {
            let mut capture = Capture::default();
            if !capture.start(MAX_LIMIT) {
                assert_eq!(capture.snapshot().state, State::Unavailable);
                break;
            }
            capture.stop(State::Completed);
            captures.push(capture);
        }
        assert!(captures.len() <= GLOBAL_LIMIT / MAX_LIMIT);
        drop(captures);
        let mut capture = Capture::default();
        assert!(capture.start(MAX_LIMIT));
    }

    #[test]
    fn configured_timeout_allows_longer_recording_and_expires_without_output() {
        let mut capture = Capture::default();
        let timeout = Duration::from_secs(30 * 60);
        assert!(capture.queue_start(timeout));
        assert!(capture.start(1024));
        capture.body.started = Some(Instant::now() - Duration::from_secs(11 * 60));
        assert_eq!(capture.snapshot().state, State::Capturing);
        capture.body.started = Some(Instant::now() - timeout);
        assert_eq!(capture.snapshot().state, State::TimeLimit);
        assert!(capture.discard());
        assert!(capture.start(1024));
        assert_eq!(capture.body.capture_ttl, CAPTURE_TTL);
    }

    #[test]
    fn queued_capture_timeout_is_bounded_and_expires() {
        for (requested, expected) in [
            (Duration::ZERO, Duration::from_secs(1)),
            (Duration::MAX, MAX_CAPTURE_TTL),
        ] {
            let mut capture = Capture::default();
            assert!(capture.queue_start(requested));
            assert_eq!(capture.body.capture_ttl, expected);
            assert!(!capture.queue_start(CAPTURE_TTL));
            assert_eq!(capture.body.capture_ttl, expected);
            capture.body.started = Some(Instant::now() - expected);
            assert_eq!(capture.snapshot().state, State::TimeLimit);
        }
    }

    #[test]
    fn lifecycle_closes_and_expires_without_a_new_read() {
        let mut capture = Capture::default();
        assert!(capture.start(1024));
        capture.body.started = Some(Instant::now() - CAPTURE_TTL);
        assert_eq!(capture.snapshot().state, State::TimeLimit);
        capture.body.ended = Some(Instant::now() - RESULT_TTL);
        assert_eq!(capture.snapshot().state, State::Expired);
        assert_eq!(capture.body.reserved, 0);
        assert!(capture.discard());
        assert!(capture.start(1024));
        capture.stop(State::SessionClosed);
        assert_eq!(capture.snapshot().state, State::SessionClosed);
    }

    #[test]
    fn transfer_rejects_all_control_ranges_bidi_and_invisible_unicode() {
        assert!(transfer_text_is_allowed("printf 'é中!' && echo value"));
        for code in (0..=31).chain(127..=159) {
            assert!(!transfer_text_is_allowed(&format!(
                "a{}b",
                char::from_u32(code).unwrap()
            )));
        }
        for code in [
            0xad, 0x34f, 0x61c, 0x115f, 0x200b, 0x200c, 0x200d, 0x200e, 0x200f, 0x2028, 0x2029,
            0x202a, 0x202b, 0x202c, 0x202d, 0x202e, 0x2066, 0x2069, 0xfeff,
        ] {
            assert!(!transfer_text_is_allowed(&format!(
                "a{}b",
                char::from_u32(code).unwrap()
            )));
        }
        assert!(!transfer_text_is_allowed(""));
        assert!(!transfer_text_is_allowed(&"x".repeat(4097)));
        assert!(transfer_text_is_allowed(&"x".repeat(4096)));
    }

    #[test]
    fn cancel_and_discard_resets_state_and_ignores_stale_token_controls() {
        let mut capture = Capture::default();
        assert!(capture.queue_start(CAPTURE_TTL));
        let token1 = capture.active_token().unwrap();
        assert!(capture.start_token(token1, 2048));
        capture.feed(b"secret output");
        assert!(capture.cancel_and_discard());
        assert_eq!(capture.snapshot().state, State::Idle);
        assert!(capture.snapshot().text.is_empty());

        // Stale Stop or Start for token1 must be ignored once cancelled.
        assert!(!capture.start_token(token1, 2048));
        capture.stop_token(token1, State::Completed);
        assert_eq!(capture.snapshot().state, State::Idle);

        // A subsequent capture starts immediately and isn't closed by stale token1 Stop.
        assert!(capture.queue_start(CAPTURE_TTL));
        let token2 = capture.active_token().unwrap();
        assert_ne!(token1, token2);
        assert!(capture.start_token(token2, 2048));
        capture.stop_token(token1, State::Completed);
        assert_eq!(capture.snapshot().state, State::Capturing);
        capture.stop_token(token2, State::Completed);
        assert_eq!(capture.snapshot().state, State::Completed);
        assert!(capture.cancel_and_discard());
    }

    #[test]
    fn activity_counter_advances_on_equal_length_cr_redraws() {
        let shared = shared();
        let handle = Handle(shared.clone());
        {
            let mut capture = shared.lock().unwrap();
            assert!(capture.start(2048));
            capture.feed(b"progress 10%");
        }
        let (_, bytes1, act1) = handle.activity();
        {
            let mut capture = shared.lock().unwrap();
            capture.feed(b"\rprogress 20%");
        }
        let (_, bytes2, act2) = handle.activity();
        assert_eq!(bytes1, bytes2);
        assert!(act2 > act1);
        assert!(handle.cancel_and_discard());
    }
}
