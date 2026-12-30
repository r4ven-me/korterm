//! Terminal session core: spawns a shell on a PTY, feeds its output into
//! `alacritty_terminal`'s VT state and reports terminal events to the UI.
//!
//! This crate has no GTK dependency; the UI layer drives it through [`Session`].

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSendError, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term};
use alacritty_terminal::tty::{
    self, ChildEvent, EventedPty, EventedReadWrite, Options as PtyOptions, Shell,
};
pub use alacritty_terminal::vte::ansi::Rgb;
use alacritty_terminal::vte::ansi::{ClearMode, CursorShape, CursorStyle, Handler, NamedColor};

pub mod capture;
pub mod files;
pub mod lists;
mod replay;
#[cfg(test)]
mod replay_tests;
mod scrollback_filter;
mod search;
mod snapshot;
pub use replay::{ReplayAction, ReplayEvent, ReplayStatus};
use scrollback_filter::ScrollbackClearFilter;

pub use alacritty_terminal::term::search::Match;
pub use search::{Pattern, SearchExcerpt, SearchOptions};

/// Terminal size in cells, as seen by the VT state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub columns: usize,
    pub lines: usize,
}

impl TermSize {
    pub fn new(columns: usize, lines: usize) -> Self {
        Self { columns, lines }
    }
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// Grid point for a cell in the visible area. Rows above the screen are negative lines.
fn viewport_point(term: &Term<Listener>, row: usize, col: usize) -> Point {
    let display_offset = term.grid().display_offset() as i32;
    let last_col = term.columns().saturating_sub(1);
    Point::new(Line(row as i32 - display_offset), Column(col.min(last_col)))
}

const EVENT_QUEUE_CAPACITY: usize = 4;
const MAX_TITLE_BYTES: usize = 4096;
const MAX_PENDING_PROTOCOL_REPLIES: usize = 512;
const SHUTDOWN_THREAD_GRACE: Duration = Duration::from_millis(200);
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Default RGB palette used to answer OSC 4/10/11/12 color queries when the VT state has no
/// runtime OSC override for that slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermColors {
    pub indexed: [Rgb; 256],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
}

impl Default for TermColors {
    fn default() -> Self {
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
        let mut indexed = [Rgb { r: 0, g: 0, b: 0 }; 256];
        for (slot, (r, g, b)) in indexed.iter_mut().zip(ANSI) {
            *slot = Rgb { r, g, b };
        }
        const LEVELS: [u8; 6] = [0, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
        for i in 0..216 {
            indexed[16 + i] = Rgb {
                r: LEVELS[i / 36],
                g: LEVELS[(i / 6) % 6],
                b: LEVELS[i % 6],
            };
        }
        for i in 0..24 {
            let v = 8 + 10 * i as u8;
            indexed[232 + i] = Rgb { r: v, g: v, b: v };
        }
        Self {
            indexed,
            foreground: Rgb {
                r: 0xd8,
                g: 0xd8,
                b: 0xd8,
            },
            background: Rgb {
                r: 0x18,
                g: 0x18,
                b: 0x18,
            },
            cursor: Rgb {
                r: 0xd8,
                g: 0xd8,
                b: 0xd8,
            },
        }
    }
}

impl TermColors {
    /// Returns the default RGB color for an `alacritty_terminal` color slot index.
    pub fn color_at(&self, index: usize) -> Option<Rgb> {
        match index {
            0..=255 => Some(self.indexed[index]),
            i if i == NamedColor::Foreground as usize
                || i == NamedColor::BrightForeground as usize
                || i == NamedColor::DimForeground as usize =>
            {
                Some(self.foreground)
            }
            i if i == NamedColor::Background as usize => Some(self.background),
            i if i == NamedColor::Cursor as usize => Some(self.cursor),
            i if i >= NamedColor::DimBlack as usize && i <= NamedColor::DimWhite as usize => {
                Some(self.indexed[i - NamedColor::DimBlack as usize])
            }
            _ => None,
        }
    }
}

/// Non-blocking wakeup hook invoked when session events or protocol replies need draining.
#[derive(Clone, Default)]
pub struct EventNotifier(Option<Arc<dyn Fn() + Send + Sync>>);

impl EventNotifier {
    pub fn new(callback: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(callback)))
    }

    fn notify(&self) {
        if let Some(callback) = &self.0 {
            callback();
        }
    }
}

impl std::fmt::Debug for EventNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("EventNotifier")
            .field(&self.0.is_some())
            .finish()
    }
}

type ColorFormatter = Arc<dyn Fn(Rgb) -> String + Sync + Send + 'static>;

enum ProtocolReply {
    PtyWrite(String),
    ColorRequest(usize, ColorFormatter),
}

#[derive(Default)]
struct ProtocolReplyQueue {
    pending: VecDeque<ProtocolReply>,
    flushing: bool,
}

type SharedProtocolReplies = Arc<Mutex<ProtocolReplyQueue>>;

/// Events the UI cares about, forwarded from `alacritty_terminal`.
#[derive(Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// Terminal content changed; the UI should redraw.
    Wakeup,
    Title(String),
    ResetTitle,
    Bell,
    /// Bytes the terminal wants to send back to the PTY (e.g. device status replies).
    ///
    /// Kept for API compatibility. Sessions handle these replies internally and losslessly, so
    /// the event queue produced by [`Session::try_events`] does not contain this variant.
    PtyWrite(String),
    /// The child process exited.
    ChildExit(i32),
}

#[derive(Default)]
struct EventQueue {
    pending: VecDeque<SessionEvent>,
}

impl EventQueue {
    fn push(&mut self, mut event: SessionEvent) {
        if let SessionEvent::Title(title) = &mut event {
            truncate_utf8(title, MAX_TITLE_BYTES);
        }

        let existing = self.pending.iter().position(|pending| {
            matches!(
                (pending, &event),
                (SessionEvent::Wakeup, SessionEvent::Wakeup)
                    | (
                        SessionEvent::Title(_) | SessionEvent::ResetTitle,
                        SessionEvent::Title(_)
                    )
                    | (
                        SessionEvent::Title(_) | SessionEvent::ResetTitle,
                        SessionEvent::ResetTitle
                    )
                    | (SessionEvent::Bell, SessionEvent::Bell)
                    | (SessionEvent::ChildExit(_), SessionEvent::ChildExit(_))
            )
        });

        if let Some(index) = existing {
            self.pending[index] = event;
        } else {
            debug_assert!(
                !matches!(event, SessionEvent::PtyWrite(_)),
                "PtyWrite must bypass the UI event queue"
            );
            if self.pending.len() < EVENT_QUEUE_CAPACITY {
                self.pending.push_back(event);
            }
        }
    }

    fn drain(&mut self, budget: usize) -> Vec<SessionEvent> {
        let count = budget.min(self.pending.len());
        self.pending.drain(..count).collect()
    }
}

fn truncate_utf8(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }

    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
}

/// Coalesces `alacritty_terminal` events into a small queue the UI drains.
#[derive(Clone)]
pub struct Listener {
    events: Arc<Mutex<EventQueue>>,
    protocol_replies: SharedProtocolReplies,
    notifier: Arc<Mutex<EventNotifier>>,
    pty_tx: Arc<OnceLock<EventLoopSender>>,
    write_markers: WriteMarkers,
    replay: bool,
    capture: capture::SharedCapture,
}

impl Listener {
    fn notify_ui(&self) {
        let notifier = self
            .notifier
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        notifier.notify();
    }
}

fn send_marked_input(
    tx: &EventLoopSender,
    markers: &WriteMarkers,
    marker: Option<WriteGuard>,
    bytes: Cow<'static, [u8]>,
) -> bool {
    if bytes.is_empty() {
        return true;
    }
    // Keep marker and channel order identical even when protocol replies and UI input originate
    // on different threads.
    let mut queue = markers
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    queue.push_back(marker);
    match tx.send(Msg::Input(bytes)) {
        Ok(()) => true,
        // The channel rejected the message, so its marker must go too.
        Err(EventLoopSendError::Send(_)) => {
            queue.pop_back();
            false
        }
        // `send` enqueues before notifying the poller. On a notify failure the message still
        // exists and may be drained on the next PTY event, so its marker must stay queued.
        Err(EventLoopSendError::Io(_)) => true,
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        // Replay may change VT state, but must never request host/protocol side effects.
        if self.replay && !matches!(event, Event::Wakeup) {
            return;
        }
        let mapped = match event {
            Event::Wakeup => SessionEvent::Wakeup,
            Event::Title(title) => SessionEvent::Title(title),
            Event::ResetTitle => SessionEvent::ResetTitle,
            Event::Bell => SessionEvent::Bell,
            Event::PtyWrite(text) => {
                // Keep strict FIFO order whenever color queries are queued or being flushed so
                // DSR/DA1 sentinels never overtake OSC 4/10/11/12 replies. When idle, write
                // directly so callers without a UI drain loop still get immediate replies.
                let direct = {
                    let mut replies = self
                        .protocol_replies
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if !replies.flushing && replies.pending.is_empty() {
                        Some(text)
                    } else {
                        if replies.pending.len() >= MAX_PENDING_PROTOCOL_REPLIES {
                            replies.pending.pop_front();
                        }
                        replies.pending.push_back(ProtocolReply::PtyWrite(text));
                        None
                    }
                };
                if let Some(text) = direct {
                    if let Some(tx) = self.pty_tx.get() {
                        send_marked_input(tx, &self.write_markers, None, text.into_bytes().into());
                    }
                }
                return;
            }
            Event::ColorRequest(index, formatter) => {
                // Never lock `term` here: `alacritty_terminal` holds its mutex during `advance`.
                let should_notify = {
                    let mut replies = self
                        .protocol_replies
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let should_notify = !replies.flushing && replies.pending.is_empty();
                    if replies.pending.len() >= MAX_PENDING_PROTOCOL_REPLIES {
                        replies.pending.pop_front();
                    }
                    replies
                        .pending
                        .push_back(ProtocolReply::ColorRequest(index, formatter));
                    should_notify
                };
                if should_notify {
                    self.notify_ui();
                }
                return;
            }
            Event::ChildExit(status) => {
                self.capture
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .close();
                SessionEvent::ChildExit(status.code().unwrap_or(-1))
            }
            _ => return,
        };

        {
            self.events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(mapped);
        }
        self.notify_ui();
    }
}

/// Watches what a session's program prints, for a recording. It runs on the session's PTY reader
/// thread, before the bytes reach the VT state, so it must not block: hand the data on to another
/// thread.
pub trait OutputTap: Send {
    /// Called once, as the tap is installed, with the screen as it is at that moment.
    fn start(&mut self, screen: Screen);
    /// Bytes read from the PTY, exactly as the program wrote them.
    fn output(&mut self, bytes: &[u8]);
    /// The terminal was resized. Called when the PTY window size changes.
    fn resize(&mut self, size: TermSize);
}

/// The active screen shown first by a recording started during a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub size: TermSize,
    /// One string per screen row, top first, trailing blanks trimmed.
    pub lines: Vec<String>,
    /// Row and column of the cursor.
    pub cursor: (usize, usize),
    /// ANSI rendering and current drawing state. `None` supports legacy text-only producers.
    pub ansi: Option<String>,
}

type SharedTap = Arc<Mutex<Option<Box<dyn OutputTap>>>>;

#[derive(Debug, Clone, Copy)]
enum CaptureControl {
    Start { token: u64, limit: usize },
    Stop { token: u64 },
}

#[derive(Debug, Clone, Copy)]
struct WriteGuard {
    output_generation: u64,
    input_generation: u64,
    capture_control: Option<CaptureControl>,
}

type WriteMarkers = Arc<Mutex<VecDeque<Option<WriteGuard>>>>;

fn lock_tap(tap: &SharedTap) -> std::sync::MutexGuard<'_, Option<Box<dyn OutputTap>>> {
    tap.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads the PTY for alacritty's event loop and shows every chunk to the tap, if one is set.
struct TapReader {
    /// A duplicate of the PTY's descriptor: the same open file, so it is non-blocking like the
    /// original and is ready whenever the poller says the original is.
    file: std::fs::File,
    tap: SharedTap,
    output_generation: Arc<AtomicU64>,
    capture: capture::SharedCapture,
    protect_scrollback: Arc<AtomicBool>,
    scrollback_filter: ScrollbackClearFilter,
    pending_out: Vec<u8>,
    pending_offset: usize,
}

const MAX_EMPTY_FILTER_READ_BYTES: usize = 64 * 1024;

impl Read for TapReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut empty_read_bytes = 0usize;
        loop {
            if self.pending_offset < self.pending_out.len() {
                let avail = &self.pending_out[self.pending_offset..];
                let count = avail.len().min(buf.len());
                buf[..count].copy_from_slice(&avail[..count]);
                self.pending_offset += count;
                if self.pending_offset == self.pending_out.len() {
                    self.pending_out.clear();
                    self.pending_offset = 0;
                }
                return Ok(count);
            }

            let buffered = self.scrollback_filter.buffered_len();
            if buf.len() < buffered + 2 {
                std::thread::yield_now();
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let max_read = (buf.len() - buffered) / 2;
            match self.file.read(&mut buf[..max_read]) {
                Ok(0) => {
                    self.pending_out.clear();
                    self.pending_offset = 0;
                    self.scrollback_filter.flush(&mut self.pending_out);
                    if self.pending_out.is_empty() {
                        return Ok(0);
                    }
                }
                Err(err) => {
                    if err.raw_os_error() == Some(libc::EIO)
                        && self.scrollback_filter.has_buffered()
                    {
                        self.pending_out.clear();
                        self.pending_offset = 0;
                        self.scrollback_filter.flush(&mut self.pending_out);
                        continue;
                    }
                    return Err(err);
                }
                Ok(read) => {
                    self.output_generation.fetch_add(1, Ordering::Relaxed);
                    self.capture
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .feed(&buf[..read]);
                    if let Some(tap) = lock_tap(&self.tap).as_mut() {
                        tap.output(&buf[..read]);
                    }
                    let protect = self.protect_scrollback.load(Ordering::Relaxed);
                    if !protect && !self.scrollback_filter.has_buffered() {
                        if self.pending_out.capacity() > 0 {
                            self.pending_out.shrink_to_fit();
                        }
                        return Ok(read);
                    }
                    self.pending_out.clear();
                    self.pending_offset = 0;
                    self.scrollback_filter
                        .filter(protect, &buf[..read], &mut self.pending_out);
                    if !self.pending_out.is_empty() {
                        let count = self.pending_out.len().min(buf.len());
                        buf[..count].copy_from_slice(&self.pending_out[..count]);
                        if count == self.pending_out.len() {
                            self.pending_out.clear();
                            self.pending_offset = 0;
                        } else {
                            self.pending_offset = count;
                        }
                        return Ok(count);
                    }
                    empty_read_bytes = empty_read_bytes.saturating_add(read);
                    if empty_read_bytes >= MAX_EMPTY_FILTER_READ_BYTES {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                }
            }
        }
    }
}

impl Drop for TapReader {
    fn drop(&mut self) {
        self.capture
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .close();
    }
}

/// Writes queued event-loop input and evaluates guarded writes on the PTY thread, after any
/// readable output from the same poll iteration has been consumed.
struct TapWriter {
    file: std::fs::File,
    markers: WriteMarkers,
    output_generation: Arc<AtomicU64>,
    input_generation: Arc<AtomicU64>,
    capture: capture::SharedCapture,
    /// Whether the current possibly-partial message may be written.
    current_allowed: Option<bool>,
}

impl Write for TapWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let allowed = match self.current_allowed {
            Some(allowed) => allowed,
            None => {
                let marker = self
                    .markers
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .pop_front();
                if let Some(Some(guard)) = marker {
                    if let Some(control) = guard.capture_control {
                        let mut capture = self.capture.lock().unwrap_or_else(|p| p.into_inner());
                        match control {
                            CaptureControl::Start { token, limit } => {
                                capture.start_token(token, limit);
                            }
                            CaptureControl::Stop { token } => {
                                capture.stop_token(token, capture::State::Completed);
                            }
                        }
                        return Ok(buf.len());
                    }
                }
                // Missing metadata is an invariant violation and must fail closed: treating it as
                // ordinary input could bypass a lost sensitive-input guard.
                let allowed = match marker {
                    Some(None) => true,
                    Some(Some(guard)) => {
                        self.output_generation.load(Ordering::Acquire) == guard.output_generation
                            && self.input_generation.load(Ordering::Acquire)
                                == guard.input_generation
                    }
                    None => false,
                };
                if matches!(marker, Some(Some(_))) && allowed {
                    self.input_generation.fetch_add(1, Ordering::Release);
                }
                self.current_allowed = Some(allowed);
                allowed
            }
        };
        if !allowed {
            self.current_allowed = None;
            return Ok(buf.len());
        }
        match self.file.write(buf) {
            Ok(written) => {
                if written == buf.len() {
                    self.current_allowed = None;
                }
                Ok(written)
            }
            Err(err) => Err(err),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// alacritty's PTY with its output and resizes passed through a tap. Everything else goes
/// straight to the PTY.
struct TappedPty {
    pty: tty::Pty,
    reader: TapReader,
    writer: TapWriter,
    tap: SharedTap,
}

impl TappedPty {
    fn new(
        mut pty: tty::Pty,
        tap: SharedTap,
        output_generation: Arc<AtomicU64>,
        input_generation: Arc<AtomicU64>,
        write_markers: WriteMarkers,
        capture: capture::SharedCapture,
        protect_scrollback: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let file = pty.reader().try_clone()?;
        let writer = pty.writer().try_clone()?;
        Ok(Self {
            pty,
            reader: TapReader {
                file,
                tap: Arc::clone(&tap),
                output_generation: Arc::clone(&output_generation),
                capture: capture.clone(),
                protect_scrollback,
                scrollback_filter: ScrollbackClearFilter::default(),
                pending_out: Vec::new(),
                pending_offset: 0,
            },
            writer: TapWriter {
                file: writer,
                markers: write_markers,
                output_generation,
                input_generation,
                capture,
                current_allowed: None,
            },
            tap,
        })
    }
}

impl EventedReadWrite for TappedPty {
    type Reader = TapReader;
    type Writer = TapWriter;

    unsafe fn register(
        &mut self,
        poll: &Arc<polling::Poller>,
        interest: polling::Event,
        mode: polling::PollMode,
    ) -> io::Result<()> {
        // SAFETY: the PTY's sources live in `self.pty`, which the event loop keeps until it
        // deregisters them, as it would with the bare PTY.
        unsafe { self.pty.register(poll, interest, mode) }
    }

    fn reregister(
        &mut self,
        poll: &Arc<polling::Poller>,
        interest: polling::Event,
        mode: polling::PollMode,
    ) -> io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<polling::Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut TapReader {
        &mut self.reader
    }

    fn writer(&mut self) -> &mut TapWriter {
        &mut self.writer
    }
}

impl EventedPty for TappedPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for TappedPty {
    fn on_resize(&mut self, window_size: WindowSize) {
        self.pty.on_resize(window_size);
        if let Some(tap) = lock_tap(&self.tap).as_mut() {
            tap.resize(TermSize::new(
                usize::from(window_size.num_cols),
                usize::from(window_size.num_lines),
            ));
        }
    }
}

/// The active screen of `term`, with styled ANSI and legacy text for `OutputTap::start`.
fn screen_of(term: &Term<Listener>) -> Screen {
    let grid = term.grid();
    let lines = (0..term.screen_lines())
        .map(|row| {
            let line = &grid[Line(row as i32)];
            let mut text: String = (0..term.columns())
                .map(|column| &line[Column(column)])
                // The second half of a wide character is a blank of its own in the grid.
                .filter(|cell| {
                    !cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                })
                .map(|cell| cell.c)
                .collect();
            text.truncate(text.trim_end().len());
            text
        })
        .collect();
    let cursor = grid.cursor.point;
    Screen {
        size: TermSize::new(term.columns(), term.screen_lines()),
        lines,
        cursor: (cursor.line.0.max(0) as usize, cursor.column.0),
        ansi: Some(snapshot::serialize(term)),
    }
}

/// Options for starting a session.
#[derive(Debug, Clone, Default)]
pub struct SessionOptions {
    /// Program to run instead of `$SHELL`.
    pub shell: Option<(String, Vec<String>)>,
    pub working_directory: Option<std::path::PathBuf>,
    pub env: HashMap<String, String>,
    pub size: Option<TermSize>,
    /// Initial cell size in pixels for TIOCGWINSZ before the first resize.
    pub cell_size: Option<(u16, u16)>,
    /// Lines kept above the screen. `None` uses alacritty's default.
    pub scrollback_lines: Option<usize>,
    /// Ignore `CSI 3 J` (erase saved lines, e.g. from `clear`) so programs cannot wipe scrollback.
    pub protect_scrollback: bool,
    /// Characters that end a word for double-click selection. `None` keeps alacritty's default.
    pub word_chars: Option<String>,
    /// Cursor shape until the program asks for another with DECSCUSR (vim does, for insert mode).
    pub cursor_shape: CursorShape,
    /// Default RGB palette for OSC 4/10/11/12 queries when no runtime override is set.
    pub colors: Option<TermColors>,
    /// Optional non-blocking wakeup callback for event-driven UI draining.
    pub event_notifier: EventNotifier,
}

/// A live PTY terminal or a read-only replay with a private VT parser.
pub struct Session {
    term: Arc<FairMutex<Term<Listener>>>,
    loop_tx: Option<EventLoopSender>,
    replay: Option<Mutex<replay::ReplayState>>,
    io_thread: Option<
        JoinHandle<(
            EventLoop<TappedPty, Listener>,
            alacritty_terminal::event_loop::State,
        )>,
    >,
    events: Arc<Mutex<EventQueue>>,
    protocol_replies: SharedProtocolReplies,
    colors: Arc<Mutex<TermColors>>,
    notifier: Arc<Mutex<EventNotifier>>,
    /// Where a recording taps the output; `None` while nothing records this session.
    tap: SharedTap,
    /// Increments for every non-empty PTY read, allowing async credential flows to reject a
    /// prompt that changed while Secret Service was being queried.
    output_generation: Arc<AtomicU64>,
    /// Increments for writes requested through the public input API.
    input_generation: Arc<AtomicU64>,
    /// One marker per `Msg::Input`, in exactly the same order as the event-loop channel.
    write_markers: WriteMarkers,
    /// Process id of the shell, read before the PTY moves into the event loop.
    child_pid: u32,
    /// Last PTY window size applied at spawn or via `resize`, to suppress redundant TIOCSWINSZ.
    last_window_size: Mutex<WindowSize>,
    identity: u64,
    capture: capture::SharedCapture,
    protect_scrollback: Arc<AtomicBool>,
}

impl Session {
    /// Unique instance identity; never a pane index, PID, host or prompt claim.
    pub fn identity(&self) -> u64 {
        self.identity
    }

    pub fn capture_handle(&self) -> capture::Handle {
        capture::Handle(self.capture.clone())
    }

    /// Commands enter the same PTY queue as input, but their sentinel never reaches the program.
    pub fn start_capture(&self, limit: usize) -> bool {
        self.start_capture_with_timeout(limit, capture::CAPTURE_TTL)
    }

    /// The timeout is fixed for this episode and does not change while it is recording.
    pub fn start_capture_with_timeout(&self, limit: usize, timeout: std::time::Duration) -> bool {
        let token = {
            let mut capture = self.capture.lock().unwrap_or_else(|p| p.into_inner());
            if self.is_replay() || !capture.queue_start(timeout) {
                return false;
            }
            capture.active_token()
        };
        let Some(token) = token else {
            return false;
        };
        if self.capture_control(CaptureControl::Start { token, limit }) {
            return true;
        }
        self.capture
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .close();
        false
    }

    pub fn stop_capture(&self) -> bool {
        let token = self
            .capture
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active_token();
        let Some(token) = token else {
            return false;
        };
        self.capture_control(CaptureControl::Stop { token })
    }

    fn capture_control(&self, control: CaptureControl) -> bool {
        let Some(tx) = &self.loop_tx else {
            return false;
        };
        send_marked_input(
            tx,
            &self.write_markers,
            Some(WriteGuard {
                output_generation: 0,
                input_generation: 0,
                capture_control: Some(control),
            }),
            vec![0].into(),
        )
    }

    /// Explicit confirmed text transfer. No shell checks, Enter, execution or retry.
    pub fn transfer_text(&self, expected_identity: u64, text: &str) -> bool {
        if !capture::transfer_text_is_allowed(text) {
            return false;
        }
        self.send_user_text(expected_identity, text.as_bytes().to_vec())
    }

    /// Explicit confirmed command transfer. The terminal receives one carriage return.
    pub fn run_text(&self, expected_identity: u64, text: &str) -> bool {
        if !capture::transfer_text_is_allowed(text) {
            return false;
        }
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(b'\r');
        self.send_user_text(expected_identity, bytes)
    }

    fn send_user_text(&self, expected_identity: u64, bytes: Vec<u8>) -> bool {
        if self.identity != expected_identity {
            return false;
        }
        let Some(tx) = &self.loop_tx else {
            return false;
        };
        if self
            .io_thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
        {
            return false;
        }
        self.input_generation.fetch_add(1, Ordering::Release);
        send_marked_input(tx, &self.write_markers, None, bytes.into())
    }

    pub fn spawn(options: SessionOptions) -> io::Result<Self> {
        let size = options.size.unwrap_or(TermSize::new(80, 24));
        let cell = options.cell_size.unwrap_or((1, 1));
        let window_size = WindowSize {
            num_lines: size.lines.clamp(1, usize::from(u16::MAX)) as u16,
            num_cols: size.columns.clamp(1, usize::from(u16::MAX)) as u16,
            cell_width: cell.0.max(1),
            cell_height: cell.1.max(1),
        };
        let clamped_size = TermSize::new(
            usize::from(window_size.num_cols),
            usize::from(window_size.num_lines),
        );
        let events = Arc::new(Mutex::new(EventQueue::default()));
        let protocol_replies = Arc::new(Mutex::new(ProtocolReplyQueue::default()));
        let colors = Arc::new(Mutex::new(options.colors.unwrap_or_default()));
        let notifier = Arc::new(Mutex::new(options.event_notifier));
        let pty_tx = Arc::new(OnceLock::new());
        let write_markers = Arc::new(Mutex::new(VecDeque::new()));
        let capture = capture::shared();
        let listener = Listener {
            events: Arc::clone(&events),
            protocol_replies: Arc::clone(&protocol_replies),
            notifier: Arc::clone(&notifier),
            pty_tx: Arc::clone(&pty_tx),
            write_markers: Arc::clone(&write_markers),
            replay: false,
            capture: capture.clone(),
        };

        let term_config = TermConfig {
            default_cursor_style: CursorStyle {
                shape: options.cursor_shape,
                blinking: false,
            },
            scrolling_history: options
                .scrollback_lines
                .unwrap_or(TermConfig::default().scrolling_history),
            semantic_escape_chars: options
                .word_chars
                .clone()
                .unwrap_or_else(|| TermConfig::default().semantic_escape_chars),
            ..TermConfig::default()
        };
        let term = Term::new(term_config, &clamped_size, listener.clone());
        let term = Arc::new(FairMutex::new(term));

        let pty_options = PtyOptions {
            shell: options
                .shell
                .map(|(program, args)| Shell::new(program, args)),
            working_directory: options.working_directory,
            drain_on_exit: true,
            env: options.env,
            #[cfg(target_os = "windows")]
            escape_args: false,
        };
        let pty = tty::new(&pty_options, window_size, 0)?;
        let child_pid = pty.child().id();
        let tap: SharedTap = Arc::new(Mutex::new(None));
        let output_generation = Arc::new(AtomicU64::new(0));
        let input_generation = Arc::new(AtomicU64::new(0));
        let protect_scrollback = Arc::new(AtomicBool::new(options.protect_scrollback));
        let pty = TappedPty::new(
            pty,
            Arc::clone(&tap),
            Arc::clone(&output_generation),
            Arc::clone(&input_generation),
            Arc::clone(&write_markers),
            capture.clone(),
            Arc::clone(&protect_scrollback),
        )?;

        let event_loop = EventLoop::new(Arc::clone(&term), listener, pty, true, false)?;
        let loop_tx = event_loop.channel();
        // This is installed before the parser thread starts, so every PtyWrite can be routed
        // directly back to the PTY without entering the bounded UI queue.
        pty_tx
            .set(loop_tx.clone())
            .map_err(|_| io::Error::other("PTY event-loop sender was already initialized"))?;
        let io_thread = event_loop.spawn();

        Ok(Self {
            term,
            loop_tx: Some(loop_tx),
            replay: None,
            io_thread: Some(io_thread),
            events,
            protocol_replies,
            colors,
            notifier,
            tap,
            output_generation,
            input_generation,
            write_markers,
            child_pid,
            last_window_size: Mutex::new(window_size),
            identity: capture::next_identity(),
            capture,
            protect_scrollback,
        })
    }

    /// Generation of PTY output seen so far. Any change means an async prompt observation is stale.
    pub fn output_generation(&self) -> u64 {
        self.output_generation.load(Ordering::Relaxed)
    }

    /// Generation of input sent through [`Session::write`].
    pub fn input_generation(&self) -> u64 {
        self.input_generation.load(Ordering::Relaxed)
    }

    /// Opens a byte-exact, instantaneous, read-only snapshot without a PTY or helper.
    /// For timed playback use [`Session::replay_events`]. Shell, cwd and env are ignored.
    pub fn replay(options: SessionOptions, bytes: Vec<u8>) -> io::Result<Self> {
        let session = Self::replay_events(
            options,
            vec![ReplayEvent {
                at: Duration::ZERO,
                action: ReplayAction::Output(bytes),
            }],
        )?;
        session.advance_replay(Duration::ZERO)?;
        Ok(session)
    }

    /// Whether this session is a read-only replay rather than a live process.
    pub fn is_replay(&self) -> bool {
        self.replay.is_some()
    }

    /// Starts showing the output to `tap`, or stops with `None`. A tap that is set is told the
    /// current screen first. The screen is read under the lock the reader thread parses output
    /// under, so output parsed before it is in the screen and output read after it reaches the
    /// tap. A chunk read just before, but parsed just after, is in neither: starting while output
    /// streams can drop that one chunk.
    pub fn set_output_tap(&self, tap: Option<Box<dyn OutputTap>>) {
        if self.is_replay() {
            return;
        }
        let mut tap = tap;
        let term = self.term.lock();
        if let Some(tap) = tap.as_mut() {
            tap.start(screen_of(&term));
        }
        let old = std::mem::replace(&mut *lock_tap(&self.tap), tap);
        drop(term);
        // A tap may do some work when dropped; not under the locks.
        drop(old);
    }

    /// The directory the shell is in now, read from the kernel. `None` once the shell has
    /// exited, or when the platform has no `/proc`.
    pub fn working_directory(&self) -> Option<std::path::PathBuf> {
        if self.is_replay() {
            return None;
        }
        std::fs::read_link(format!("/proc/{}/cwd", self.child_pid)).ok()
    }

    /// Process identity of the shell that owns this session.
    pub fn process_id(&self) -> u32 {
        self.child_pid
    }

    /// The destination of the `ssh` in the foreground of the terminal (the shell's job, or the
    /// session's own process when it was started as `ssh`), such as `user@host`, or `None` when no
    /// ssh is running there or the platform has no `/proc`.
    pub fn ssh_destination(&self) -> Option<String> {
        self.ssh_process().map(|(_, destination)| destination)
    }

    /// The foreground SSH process and destination. The PID distinguishes reconnects when
    /// matching shell-reported titles to the process that produced them.
    pub fn ssh_process(&self) -> Option<(u32, String)> {
        if self.is_replay() {
            return None;
        }
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.child_pid)).ok()?;
        // After the command name, which is in parentheses and may hold spaces: state, ppid,
        // pgrp, session, tty, then the foreground process group of the terminal.
        let after_name = &stat[stat.rfind(')')? + 1..];
        let foreground: u32 = after_name.split_whitespace().nth(5)?.parse().ok()?;
        // When the shell itself is in the foreground its command line is a shell's and says
        // nothing; when the session was started as `ssh` (a host from the SSH panel) there is no
        // shell, and the session's own process is the ssh.
        let cmdline = std::fs::read(format!("/proc/{foreground}/cmdline")).ok()?;
        let args: Vec<String> = cmdline
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        let local_user = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .ok();
        ssh_destination_of(&args, local_user.as_deref())
            .map(|destination| (foreground, destination))
    }

    /// Whether an `ssh` process is currently running inside this session, either in the
    /// foreground of the terminal or as a live descendant of the session's shell (covering
    /// subshells, pipelines, wrappers such as `sshpass`/`autossh`/`sudo`, and suspended jobs).
    /// Returns `false` for replay sessions, exited or replaced shells, or when `/proc` is
    /// unavailable.
    pub fn has_active_ssh(&self) -> bool {
        if self.is_replay() || self.io_thread.as_ref().is_some_and(|t| t.is_finished()) {
            return false;
        }
        let Some(child_stat) = read_proc_stat(self.child_pid) else {
            return false;
        };
        if child_stat.ppid != std::process::id() || !child_stat.is_live() {
            return false;
        }
        // Fast path 1: foreground process group leader (covers `ssh host` in a local shell and
        // direct SSH tabs).
        if let Some(fg) = child_stat.tpgid.filter(|&fg| fg > 1) {
            if read_proc_stat(fg).is_some_and(|s| s.is_live() && s.sid == child_stat.sid)
                && pid_cmdline_is_ssh(fg)
            {
                return true;
            }
        }
        // Fast path 2: direct `ssh` child whose foreground PGID moved (for example ProxyCommand
        // or askpass).
        if pid_cmdline_is_ssh(self.child_pid) {
            return true;
        }
        // Bounded BFS over live descendants verified by parent PID.
        const MAX_PIDS: usize = 64;
        const MAX_DEPTH: usize = 8;
        let mut visited = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        visited.insert(self.child_pid);
        queue.push_back((self.child_pid, 0usize));
        while let Some((pid, depth)) = queue.pop_front() {
            if depth >= MAX_DEPTH {
                continue;
            }
            for child in proc_children(pid, MAX_PIDS.saturating_sub(visited.len())) {
                if visited.contains(&child) {
                    continue;
                }
                if visited.len() >= MAX_PIDS {
                    return false;
                }
                visited.insert(child);
                let Some(st) = read_proc_stat(child) else {
                    continue;
                };
                if !st.is_live() || st.ppid != pid {
                    continue;
                }
                if pid_cmdline_is_ssh(child) {
                    return true;
                }
                queue.push_back((child, depth + 1));
            }
        }
        false
    }

    /// Whether the terminal is set the way a program leaves it while it asks for a secret: echo
    /// off, input read a line at a time. ssh does this for a password (`readpassphrase`); during
    /// an interactive session it is raw instead, so text that merely looks like a prompt, sent by
    /// the remote side, does not count. `false` when the state cannot be read.
    pub fn echo_off_line_input(&self) -> bool {
        if self.is_replay() {
            return false;
        }
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        // The session's own standard input is the terminal's slave side.
        let Ok(tty) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOCTTY)
            .open(format!("/proc/{}/fd/0", self.child_pid))
        else {
            return false;
        };
        let mut state = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: `tty` is open for the whole call, and `tcgetattr` fills `state` when it
        // returns 0, which is the only case in which it is read.
        let state = unsafe {
            if libc::tcgetattr(tty.as_raw_fd(), state.as_mut_ptr()) != 0 {
                return false;
            }
            state.assume_init()
        };
        state.c_lflag & libc::ECHO == 0 && state.c_lflag & libc::ICANON != 0
    }

    /// The text of the line the cursor is on, without trailing spaces: where a prompt that the
    /// program in the foreground is waiting at shows up.
    pub fn cursor_line_text(&self) -> String {
        self.with_term(|term| {
            let line = term.grid().cursor.point.line;
            let row = &term.grid()[line];
            let mut text: String = (0..term.columns())
                .map(|column| row[alacritty_terminal::index::Column(column)].c)
                .collect();
            text.truncate(text.trim_end().len());
            text
        })
    }

    /// Kills the shell and the job it is running in the foreground with SIGKILL, for a session
    /// that hangs and ignores hangup. Does nothing unless the shell is still our own child: a
    /// child that is already gone and reaped could leave its number to an unrelated process.
    pub fn kill(&self) {
        if self.is_replay() {
            return;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", self.child_pid)) else {
            return;
        };
        let Some(after_name) = stat.rfind(')').map(|at| &stat[at + 1..]) else {
            return;
        };
        // State, parent, process group, session, tty, foreground process group of the terminal.
        let field =
            |n: usize| -> Option<u32> { after_name.split_whitespace().nth(n)?.parse().ok() };
        if field(1) != Some(std::process::id()) {
            return;
        }
        // SAFETY: `kill` only sends a signal. The numbers are those of our own live child and of
        // the process group it put in the foreground of its terminal.
        unsafe {
            if let Some(job) = field(5).filter(|job| *job != self.child_pid && *job > 1) {
                libc::kill(-(job as i32), libc::SIGKILL);
            }
            libc::kill(self.child_pid as i32, libc::SIGKILL);
        }
    }

    /// Writes raw bytes (keyboard input, paste) to the child process.
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let Some(tx) = &self.loop_tx else {
            return;
        };
        self.input_generation.fetch_add(1, Ordering::Release);
        send_marked_input(tx, &self.write_markers, None, bytes.into());
    }

    /// Queues sensitive input only while both generations still match. The generations are
    /// checked again by `TapWriter` on the PTY event-loop thread, after readable output from that
    /// poll iteration and immediately before the operating-system write.
    pub fn write_if_unchanged(
        &self,
        bytes: impl Into<Cow<'static, [u8]>>,
        output_generation: u64,
        input_generation: u64,
    ) -> bool {
        let Some(tx) = &self.loop_tx else {
            return false;
        };
        if self.output_generation.load(Ordering::Acquire) != output_generation
            || self.input_generation.load(Ordering::Acquire) != input_generation
        {
            return false;
        }
        send_marked_input(
            tx,
            &self.write_markers,
            Some(WriteGuard {
                output_generation,
                input_generation,
                capture_control: None,
            }),
            bytes.into(),
        )
    }

    /// Resizes both the PTY and the VT state.
    /// `cell` is the cell size in pixels. Programs read it through TIOCGWINSZ, so images and
    /// pixel-based protocols need the real value.
    pub fn resize(&self, size: TermSize, cell: (u16, u16)) {
        let Some(tx) = &self.loop_tx else {
            return;
        };
        let next = WindowSize {
            num_lines: size.lines.clamp(1, usize::from(u16::MAX)) as u16,
            num_cols: size.columns.clamp(1, usize::from(u16::MAX)) as u16,
            cell_width: cell.0.max(1),
            cell_height: cell.1.max(1),
        };
        let mut last = self
            .last_window_size
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if last.num_lines == next.num_lines
            && last.num_cols == next.num_cols
            && last.cell_width == next.cell_width
            && last.cell_height == next.cell_height
        {
            return;
        }
        *last = next;
        self.term.lock().resize(TermSize::new(
            usize::from(next.num_cols),
            usize::from(next.num_lines),
        ));
        let _ = tx.send(Msg::Resize(next));
    }

    /// Starts a selection at a viewport cell. `ty` picks character, word or line granularity.
    pub fn start_selection(&self, ty: SelectionType, row: usize, col: usize, side: Side) {
        let mut term = self.term.lock();
        let point = viewport_point(&term, row, col);
        term.selection = Some(Selection::new(ty, point, side));
    }

    /// Extends the active selection to a viewport cell while the mouse is dragged.
    pub fn update_selection(&self, row: usize, col: usize, side: Side) {
        let mut term = self.term.lock();
        let point = viewport_point(&term, row, col);
        if let Some(selection) = term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    /// Selects the whole scrollback and screen.
    pub fn select_all(&self) {
        let mut term = self.term.lock();
        let history = term.grid().history_size() as i32;
        let lines = term.screen_lines() as i32;
        let last_col = term.columns().saturating_sub(1);
        let start = Point::new(Line(-history), Column(0));
        let end = Point::new(Line(lines - 1), Column(last_col));
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        term.selection = Some(selection);
    }

    /// Text of one visible row, `row` counted from the top of the screen.
    pub fn viewport_line(&self, row: usize) -> String {
        self.with_term(|term| {
            let line = Line(row as i32 - term.grid().display_offset() as i32);
            (0..term.columns())
                .map(|col| term.grid()[line][Column(col)].c)
                .collect()
        })
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    /// Whether a non-empty selection is active inside the grid.
    pub fn has_selection(&self) -> bool {
        self.with_term(|term| {
            term.selection
                .as_ref()
                .and_then(|selection| selection.to_range(term))
                .is_some()
        })
    }

    /// Plain text of the rows the viewport shows, one string per row, trailing blanks removed.
    /// While the view is scrolled up these are the scrollback rows on the screen; in the
    /// alternate screen (vim, less, another TUI) they are the application's screen, not the
    /// shell's history. Meant for the AI assistant's "visible area" attachment.
    pub fn visible_text(&self) -> Vec<String> {
        self.with_term(|term| {
            let grid = term.grid();
            let offset = grid.display_offset() as i32;
            (0..term.screen_lines())
                .map(|row| {
                    let line = &grid[Line(row as i32 - offset)];
                    let mut text: String = (0..term.columns())
                        .map(|column| &line[Column(column)])
                        // The second half of a wide character is a blank of its own in the grid.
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
                .collect()
        })
    }

    /// Plain text of the last `max_lines` logical lines of the screen and scrollback, ending at
    /// the bottom of the screen whatever the scroll position. Wrapped rows are joined, trailing
    /// blanks and blank lines at the end are removed. It reads only the terminal grid, so it
    /// works for any program in the pane: a nested `sudo -i`, `su`, a container shell or tmux.
    /// Reads at most 256 Ki cells. If this cuts a logical line, omits that whole line.
    pub fn tail_text(&self, max_lines: usize) -> String {
        if max_lines == 0 {
            return String::new();
        }
        self.with_term(|term| {
            let grid = term.grid();
            let columns = term.columns();
            let top = -(grid.history_size() as i32);
            let bottom = term.screen_lines() as i32 - 1;
            let wraps = |row: i32| {
                columns > 0
                    && grid[Line(row)][Column(columns - 1)]
                        .flags
                        .contains(Flags::WRAPLINE)
            };
            let mut lines: Vec<String> = Vec::new();
            let mut parts = Vec::new();
            let mut remaining_cells: usize = 256 * 1024;
            for row in (top..=bottom).rev() {
                if columns > remaining_cells {
                    // Never attach a partial logical line: its missing prefix may identify a secret.
                    lines.push("[… terminal tail omitted: capture limit …]".to_string());
                    break;
                }
                remaining_cells -= columns;
                let line = &grid[Line(row)];
                let mut text: String = (0..columns)
                    .map(|column| &line[Column(column)])
                    // The second half of a wide character is a blank of its own in the grid.
                    .filter(|cell| {
                        !cell
                            .flags
                            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    })
                    .map(|cell| cell.c)
                    .collect();
                if !wraps(row) {
                    text.truncate(text.trim_end().len());
                }
                parts.push(text);
                if row == top || !wraps(row - 1) {
                    parts.reverse();
                    let finished = parts.concat();
                    parts.clear();
                    // Blank lines at the end of the screen are not part of the output.
                    if !lines.is_empty() || !finished.trim().is_empty() {
                        lines.push(finished);
                        if lines.len() >= max_lines {
                            break;
                        }
                    }
                }
            }
            lines.reverse();
            lines.join("\n")
        })
    }

    /// Text of the active selection, or `None` if nothing is selected.
    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    /// Moves the view through the scrollback. Does not touch the child process.
    pub fn scroll(&self, scroll: Scroll) {
        self.term.lock().scroll_display(scroll);
    }

    /// Enables or disables ignoring `CSI 3 J` (erase saved lines) for this session.
    pub fn set_protect_scrollback(&self, protect: bool) {
        self.protect_scrollback.store(protect, Ordering::Relaxed);
    }

    /// Clears the scrollback history explicitly, leaving the visible screen intact.
    pub fn clear_scrollback(&self) {
        if self.is_replay() {
            return;
        }
        self.term.lock().clear_screen(ClearMode::Saved);
    }

    /// Runs `f` with the locked VT state. Keep the closure short: the IO thread
    /// needs the same lock to apply output.
    pub fn with_term<R>(&self, f: impl FnOnce(&Term<Listener>) -> R) -> R {
        f(&self.term.lock())
    }

    /// Updates the default RGB palette used to answer OSC 4/10/11/12 color queries.
    pub fn set_colors(&self, colors: TermColors) {
        *self
            .colors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = colors;
    }

    /// Installs or replaces the non-blocking event wakeup callback. If events or color queries
    /// are already pending, notifies immediately so nothing queued before installation is lost.
    pub fn set_event_notifier(&self, notifier: EventNotifier) {
        {
            *self
                .notifier
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = notifier.clone();
        }
        let has_events = !self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .is_empty();
        let has_replies = !self
            .protocol_replies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .is_empty();
        if has_events || has_replies {
            notifier.notify();
        }
    }

    fn flush_protocol_replies(&self) {
        if self.is_replay() {
            return;
        }
        let Some(tx) = &self.loop_tx else {
            return;
        };
        struct FlushGuard<'a>(&'a SharedProtocolReplies);
        impl Drop for FlushGuard<'_> {
            fn drop(&mut self) {
                self.0
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .flushing = false;
            }
        }
        let mut _guard = None;
        let mut needs_renotify = false;
        // Cap per-drain iterations so continuous protocol floods cannot starve the UI loop.
        for _ in 0..4 {
            let pending: Vec<_> = {
                let mut queue = self
                    .protocol_replies
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if queue.pending.is_empty() {
                    queue.flushing = false;
                    return;
                }
                queue.flushing = true;
                if _guard.is_none() {
                    _guard = Some(FlushGuard(&self.protocol_replies));
                }
                queue.pending.drain(..).collect()
            };
            let needs_colors = pending
                .iter()
                .any(|item| matches!(item, ProtocolReply::ColorRequest(..)));
            let mut combined = Vec::new();
            if needs_colors {
                let term = self.term.lock();
                let colors = self
                    .colors
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let overrides = term.colors();
                for item in pending {
                    match item {
                        ProtocolReply::PtyWrite(text) => {
                            combined.extend_from_slice(text.as_bytes());
                        }
                        ProtocolReply::ColorRequest(index, formatter) => {
                            let override_color = if index < alacritty_terminal::term::color::COUNT {
                                overrides[index]
                            } else {
                                None
                            };
                            if let Some(rgb) = override_color.or_else(|| colors.color_at(index)) {
                                combined.extend_from_slice(formatter(rgb).as_bytes());
                            }
                        }
                    }
                }
            } else {
                for item in pending {
                    if let ProtocolReply::PtyWrite(text) = item {
                        combined.extend_from_slice(text.as_bytes());
                    }
                }
            }
            if !combined.is_empty() {
                let _ = send_marked_input(tx, &self.write_markers, None, combined.into());
            }
            needs_renotify = {
                let mut queue = self
                    .protocol_replies
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if queue.pending.is_empty() {
                    queue.flushing = false;
                    false
                } else {
                    true
                }
            };
            if !needs_renotify {
                std::mem::forget(_guard.take());
                return;
            }
        }
        drop(_guard);
        if needs_renotify {
            let notifier = self
                .notifier
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            notifier.notify();
        }
    }

    /// Drains up to `budget` pending events without blocking.
    ///
    /// The queue contains at most one event of each coalescing class, but a budget lets callers
    /// make their per-frame work explicit. A zero budget is a no-op.
    pub fn drain_events(&self, budget: usize) -> Vec<SessionEvent> {
        if budget == 0 {
            return Vec::new();
        }
        self.flush_protocol_replies();
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain(budget)
    }

    /// Drains all pending events without blocking.
    ///
    /// This compatibility helper is bounded by the queue's fixed capacity.
    pub fn try_events(&self) -> Vec<SessionEvent> {
        self.drain_events(EVENT_QUEUE_CAPACITY)
    }

    fn wait_for_io_thread(handle: &JoinHandle<impl Send>, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(SHUTDOWN_POLL_INTERVAL);
        }
        handle.is_finished()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(tx) = &self.loop_tx {
            let _ = tx.send(Msg::Shutdown);
        }
        let Some(handle) = self.io_thread.take() else {
            return;
        };

        if Self::wait_for_io_thread(&handle, SHUTDOWN_THREAD_GRACE) {
            let _ = handle.join();
        } else {
            // Pinned alacritty_terminal 0.26 owns the child inside EventLoop. On Unix its
            // `Pty::drop` sends SIGHUP and then performs an unbounded `Child::wait`, but exposes
            // neither a safe process handle nor a timed wait. Signaling a saved numeric PID here
            // would race PID reuse after the dependency reaps the child. Detaching is therefore
            // the only safe, strictly bounded fallback: no extra reaper thread is created, and
            // the dependency-owned state is released if its event-loop thread later completes.
            drop(handle);
        }
    }
}

/// The destination in the command line of an `ssh`, or `None` if `args` is not one. Without an
/// explicit user (`-l`, or `user@host`), ssh itself connects as `local_user`, so that is the name
/// shown rather than the bare host.
fn ssh_destination_of(args: &[String], local_user: Option<&str>) -> Option<String> {
    // Options that take a separate value, which must not be mistaken for the destination.
    const WITH_VALUE: &str = "bcDEeFIiJLlmOopQRSWw";
    let program = args.first()?;
    if program.rsplit('/').next()? != "ssh" {
        return None;
    }
    let mut login = None;
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        let Some(flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            let destination = arg.strip_prefix("ssh://").unwrap_or(arg);
            return Some(match login.as_deref().or(local_user) {
                Some(user) if !destination.contains('@') => format!("{user}@{destination}"),
                _ => destination.to_string(),
            });
        };
        // `-p22` carries its value; `-p 22` takes the next argument. Flags can be bundled.
        for (at, flag) in flags.char_indices() {
            if WITH_VALUE.contains(flag) {
                let value = &flags[at + flag.len_utf8()..];
                let value = if value.is_empty() {
                    rest.next().map(String::as_str)
                } else {
                    Some(value)
                };
                if flag == 'l' {
                    login = value.map(str::to_string);
                }
                break;
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcStat {
    state: char,
    ppid: u32,
    sid: u32,
    tpgid: Option<u32>,
}

impl ProcStat {
    fn is_live(self) -> bool {
        !matches!(self.state, 'Z' | 'X' | 'x')
    }
}

fn parse_proc_stat(stat: &str) -> Option<ProcStat> {
    let after_name = &stat[stat.rfind(')')? + 1..];
    let mut fields = after_name.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid: u32 = fields.next()?.parse().ok()?;
    let _pgrp = fields.next()?;
    let sid: u32 = fields.next()?.parse().ok()?;
    let _tty_nr = fields.next()?;
    let tpgid = fields
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&p| p > 0);
    Some(ProcStat {
        state,
        ppid,
        sid,
        tpgid,
    })
}

fn read_proc_bytes(path: &str, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn read_proc_stat(pid: u32) -> Option<ProcStat> {
    let bytes = read_proc_bytes(&format!("/proc/{pid}/stat"), 4096)?;
    parse_proc_stat(&String::from_utf8_lossy(&bytes))
}

fn pid_cmdline_is_ssh(pid: u32) -> bool {
    let Some(cmdline) = read_proc_bytes(&format!("/proc/{pid}/cmdline"), 8192) else {
        return false;
    };
    let Some(program) = cmdline.split(|&byte| byte == 0).next() else {
        return false;
    };
    let basename = program
        .rsplit(|&byte| byte == b'/')
        .next()
        .unwrap_or(program);
    if basename != b"ssh" {
        return false;
    }
    let args: Vec<String> = cmdline
        .split(|&byte| byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    ssh_destination_of(&args, None).is_some()
}

fn proc_children(pid: u32, limit: usize) -> Vec<u32> {
    use std::io::Read;
    if limit == 0 {
        return Vec::new();
    }
    const MAX_TASKS: usize = 64;
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for entry in entries.take(MAX_TASKS).flatten() {
        let Ok(file) = std::fs::File::open(entry.path().join("children")) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.take(4096).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let raw = String::from_utf8_lossy(&bytes);
        for token in raw.split_whitespace() {
            if children.len() >= limit {
                return children;
            }
            if let Ok(child) = token.parse::<u32>() {
                if !children.contains(&child) {
                    children.push(child);
                }
            }
        }
    }
    children
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line};
    use std::time::{Duration, Instant};

    fn row_text(session: &Session, row: usize) -> String {
        session.with_term(|term| {
            (0..term.columns())
                .map(|col| term.grid()[Line(row as i32)][Column(col)].c)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
    }

    /// Waits until some screen row equals `expected`, or fails after `timeout`.
    fn wait_for_row(session: &Session, expected: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            session.try_events();
            let found = (0..24).any(|row| row_text(session, row) == expected);
            if found {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn sh(script: &str) -> SessionOptions {
        SessionOptions {
            shell: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
            ..SessionOptions::default()
        }
    }

    #[test]
    fn event_queue_coalesces_storms_and_preserves_child_exit() {
        let mut queue = EventQueue::default();
        queue.push(SessionEvent::ChildExit(23));

        for index in 0..10_000 {
            queue.push(SessionEvent::Wakeup);
            queue.push(SessionEvent::Title(format!("title-{index}")));
            queue.push(SessionEvent::Bell);
        }

        assert_eq!(queue.pending.len(), EVENT_QUEUE_CAPACITY);
        let events = queue.drain(usize::MAX);
        assert!(events.contains(&SessionEvent::ChildExit(23)));
        assert!(events.contains(&SessionEvent::Wakeup));
        assert!(events.contains(&SessionEvent::Bell));
        assert!(events.contains(&SessionEvent::Title("title-9999".into())));
    }

    #[test]
    fn title_memory_and_drain_work_are_bounded() {
        let mut queue = EventQueue::default();
        queue.push(SessionEvent::Title("é".repeat(MAX_TITLE_BYTES)));
        queue.push(SessionEvent::Wakeup);
        queue.push(SessionEvent::Bell);
        queue.push(SessionEvent::ChildExit(0));

        let first = queue.drain(2);
        assert_eq!(first.len(), 2);
        let SessionEvent::Title(title) = &first[0] else {
            panic!("title should retain its queue position");
        };
        assert!(title.len() <= MAX_TITLE_BYTES);
        assert!(title.is_char_boundary(title.len()));
        assert_eq!(queue.drain(2).len(), 2);
        assert!(queue.drain(0).is_empty());
    }

    #[test]
    fn child_output_reaches_the_grid() {
        let session = Session::spawn(sh("printf hello")).expect("spawn");
        assert!(wait_for_row(&session, "hello", Duration::from_secs(5)));
    }

    fn await_capture(session: &Session, state: capture::State) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if session.capture_handle().snapshot().state == state {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("capture did not enter {state:?}");
    }

    #[test]
    fn pty_capture_uses_the_requested_timeout_without_new_output() {
        let session = Session::spawn(sh("stty -echo; printf READY; read gate")).unwrap();
        assert!(wait_for_row(&session, "READY", Duration::from_secs(5)));
        assert!(session.start_capture_with_timeout(4096, Duration::from_secs(1)));
        await_capture(&session, capture::State::Capturing);
        assert!(!session.start_capture_with_timeout(4096, Duration::from_secs(60)));
        await_capture(&session, capture::State::TimeLimit);
        let replay = Session::replay(SessionOptions::default(), vec![]).unwrap();
        assert!(!replay.start_capture_with_timeout(4096, Duration::from_secs(1)));
    }

    #[test]
    fn pty_capture_controls_delimit_only_new_output_and_never_replay_history() {
        let session = Session::spawn(sh("stty -echo; printf READY; read gate; printf '\\033[31mnew\\033[0m\\r\\n'; read gate; printf AFTER; read gate")).unwrap();
        assert!(wait_for_row(&session, "READY", Duration::from_secs(5)));
        assert!(session.start_capture(4096));
        await_capture(&session, capture::State::Capturing);
        assert!(!session.start_capture(4096));
        session.write(b"\n".to_vec());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !session.capture_handle().snapshot().text.contains("new") && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(session.stop_capture());
        await_capture(&session, capture::State::Completed);
        let result = session.capture_handle().snapshot();
        assert_eq!(result.text, "new\n");
        session.write(b"\n".to_vec());
        assert!(wait_for_row(&session, "AFTER", Duration::from_secs(5)));
        assert_eq!(session.capture_handle().snapshot().text, result.text);
        assert!(!result.text.contains("READY"));
    }

    #[test]
    fn text_transfer_is_bound_to_one_instance_and_does_not_append_enter() {
        let session = Session::spawn(sh(
            "printf READY; read line; printf 'GOT:%s' \"$line\"; read gate",
        ))
        .unwrap();
        let other = Session::spawn(sh("read line")).unwrap();
        assert!(wait_for_row(&session, "READY", Duration::from_secs(5)));
        assert_ne!(session.identity(), other.identity());
        assert!(!session.transfer_text(other.identity(), "abc"));
        assert!(!session.transfer_text(session.identity(), "abc\n"));
        assert!(session.transfer_text(session.identity(), "abc"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!session.visible_text().join("\n").contains("GOT:"));
        session.write(b"\n".to_vec());
        assert!(wait_for_row(&session, "GOT:abc", Duration::from_secs(5)));
        let replay = Session::replay(SessionOptions::default(), vec![]).unwrap();
        assert!(!replay.transfer_text(replay.identity(), "abc"));
    }

    #[test]
    fn run_text_is_bound_to_one_instance_and_appends_one_enter() {
        let session = Session::spawn(sh(
            "printf READY; read line; printf 'GOT:%s' \"$line\"; read gate",
        ))
        .unwrap();
        assert!(wait_for_row(&session, "READY", Duration::from_secs(5)));
        assert!(session.run_text(session.identity(), "abc"));
        assert!(wait_for_row(&session, "GOT:abc", Duration::from_secs(5)));
        assert!(!session.run_text(session.identity(), "abc\n"));
        let replay = Session::replay(SessionOptions::default(), vec![]).unwrap();
        assert!(!replay.run_text(replay.identity(), "abc"));
        let identity = session.identity();
        let replacement = Session::spawn(sh("read gate")).unwrap();
        assert_ne!(replacement.identity(), identity);
        assert!(!replacement.run_text(identity, "stale"));
    }

    #[test]
    fn closed_session_finishes_its_episode_without_binding_a_replacement() {
        let session = Session::spawn(sh("printf READY; read gate")).unwrap();
        assert!(wait_for_row(&session, "READY", Duration::from_secs(5)));
        let identity = session.identity();
        let episode = session.capture_handle();
        assert!(session.start_capture(4096));
        await_capture(&session, capture::State::Capturing);
        drop(session);
        assert_eq!(episode.snapshot().state, capture::State::SessionClosed);
        let replacement = Session::spawn(sh("read gate")).unwrap();
        assert_ne!(replacement.identity(), identity);
        assert!(!replacement.transfer_text(identity, "stale"));
        assert_eq!(
            replacement.capture_handle().snapshot().state,
            capture::State::Idle
        );
    }

    #[test]
    fn input_without_metadata_fails_closed() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut writer = TapWriter {
            file: file.reopen().unwrap(),
            markers: Arc::new(Mutex::new(VecDeque::new())),
            output_generation: Arc::new(AtomicU64::new(0)),
            input_generation: Arc::new(AtomicU64::new(0)),
            capture: capture::shared(),
            current_allowed: None,
        };
        assert_eq!(writer.write(b"not authorized").unwrap(), 14);
        assert!(std::fs::read(file.path()).unwrap().is_empty());
    }

    #[test]
    fn capture_controls_are_consumed_by_the_pty_writer_without_writing_a_byte() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let capture = capture::shared();
        assert!(capture.lock().unwrap().queue_start(capture::CAPTURE_TTL));
        let token = capture.lock().unwrap().active_token().unwrap();
        let markers = Arc::new(Mutex::new(VecDeque::from([
            Some(WriteGuard {
                output_generation: 0,
                input_generation: 0,
                capture_control: Some(CaptureControl::Start { token, limit: 1024 }),
            }),
            Some(WriteGuard {
                output_generation: 0,
                input_generation: 0,
                capture_control: Some(CaptureControl::Stop { token }),
            }),
        ])));
        let mut writer = TapWriter {
            file: file.reopen().unwrap(),
            markers,
            output_generation: Arc::new(AtomicU64::new(0)),
            input_generation: Arc::new(AtomicU64::new(0)),
            capture: capture.clone(),
            current_allowed: None,
        };
        assert_eq!(writer.write(&[0]).unwrap(), 1);
        assert_eq!(
            capture.lock().unwrap().snapshot().state,
            capture::State::Capturing
        );
        assert_eq!(writer.write(&[0]).unwrap(), 1);
        assert_eq!(
            capture.lock().unwrap().snapshot().state,
            capture::State::Completed
        );
        assert!(std::fs::read(file.path()).unwrap().is_empty());
        assert_eq!(writer.input_generation.load(Ordering::Acquire), 0);
    }

    #[test]
    fn normal_shell_startup_preserves_arguments_and_environment_without_injection() {
        let mut options =
            sh("printf '%s|%s|%s|%s' \"$ENV\" \"$ZDOTDIR\" \"$1\" \"${KORTERM_MARK_TOKEN-unset}\"");
        options
            .shell
            .as_mut()
            .unwrap()
            .1
            .extend(["argv0".into(), "argument".into()]);
        options
            .env
            .insert("ENV".into(), "/nonexistent/user-env".into());
        options
            .env
            .insert("ZDOTDIR".into(), "/nonexistent/user-zdot".into());
        options
            .env
            .insert("KORTERM_MARK_TOKEN".into(), "synthetic-existing".into());
        let session = Session::spawn(options).unwrap();
        assert!(wait_for_row(
            &session,
            "/nonexistent/user-env|/nonexistent/user-zdot|argument|synthetic-existing",
            Duration::from_secs(5)
        ));
    }

    #[test]
    #[ignore = "requires the test VM named by KORTERM_TEST_VM, with authorized SSH and passwordless sudo; not a GUI test"]
    fn ssh_sudo_nested_shell_episode_without_hooks() {
        let Ok(vm) = std::env::var("KORTERM_TEST_VM") else {
            panic!("KORTERM_TEST_VM must name the SSH alias of the test VM");
        };
        assert!(
            !vm.is_empty()
                && !vm.starts_with('-')
                && vm
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "invalid test VM alias"
        );
        let session = Session::spawn(SessionOptions {
            shell: Some(("ssh".into(), vec!["-tt".into(), "-oBatchMode=yes".into(),
                "-oConnectTimeout=10".into(), "--".into(), vm,
                "stty -echo; printf SSH_READY; read gate; sudo -n /bin/bash --noprofile --norc -c '/bin/sh -c '\\''printf \"synthetic-nested-output\\n\"'\\'''; read gate".into()])),
            ..SessionOptions::default()
        }).unwrap();
        assert!(wait_for_row(&session, "SSH_READY", Duration::from_secs(15)));
        assert!(session.start_capture(4096));
        await_capture(&session, capture::State::Capturing);
        session.write(b"\n".to_vec());
        let deadline = Instant::now() + Duration::from_secs(15);
        while !session
            .capture_handle()
            .snapshot()
            .text
            .contains("synthetic-nested-output")
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(session.stop_capture());
        await_capture(&session, capture::State::Completed);
        let result = session.capture_handle().snapshot();
        assert!(
            result.text.contains("synthetic-nested-output"),
            "{}",
            result.text
        );
        assert!(!result.text.contains("SSH_READY"));
    }

    #[test]
    fn written_input_is_echoed_back_through_pty() {
        let session = Session::spawn(sh("read line; printf 'got:%s' \"$line\"")).expect("spawn");
        session.write(&b"abc\n"[..]);
        assert!(wait_for_row(&session, "got:abc", Duration::from_secs(5)));
    }

    #[test]
    fn guarded_input_is_dropped_when_output_changed_before_the_pty_write() {
        let path =
            std::env::temp_dir().join(format!("korterm-guarded-write-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let file = std::fs::File::create(&path).unwrap();
        let output_generation = Arc::new(AtomicU64::new(2));
        let input_generation = Arc::new(AtomicU64::new(4));
        let markers = Arc::new(Mutex::new(VecDeque::from([Some(WriteGuard {
            capture_control: None,
            output_generation: 1,
            input_generation: 4,
        })])));
        let mut writer = TapWriter {
            file,
            markers,
            output_generation,
            input_generation,
            capture: capture::shared(),
            current_allowed: None,
        };
        assert_eq!(writer.write(b"secret\r").unwrap(), 7);
        writer.flush().unwrap();
        assert!(std::fs::read(&path).unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn replay_streams_bytes_through_the_terminal_parser() {
        let session = Session::replay(
            SessionOptions::default(),
            b"\x1b[31mrecorded output\x1b[0m\r\n".to_vec(),
        )
        .expect("replay session");
        assert!(wait_for_row(
            &session,
            "recorded output",
            Duration::from_secs(5)
        ));
    }

    fn wait_for_exit(session: &Session, timeout: Duration) -> Option<i32> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            for event in session.try_events() {
                if let SessionEvent::ChildExit(code) = event {
                    return Some(code);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn child_exit_is_reported() {
        let session = Session::spawn(sh("exit 3")).expect("spawn");
        assert_eq!(wait_for_exit(&session, Duration::from_secs(5)), Some(3));
    }

    #[test]
    fn pty_write_is_forwarded_without_ui_polling() {
        let script = r#"stty raw -echo; printf '\033[5n'; response=$(dd bs=1 count=4 2>/dev/null); [ "$response" = "$(printf '\033[0n')" ]"#;
        let session = Session::spawn(sh(script)).expect("spawn");
        assert_eq!(wait_for_exit(&session, Duration::from_secs(5)), Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn kill_ends_a_child_that_ignores_hangup() {
        let session = Session::spawn(sh("trap '' HUP; printf ready; sleep 30")).expect("spawn");
        assert!(wait_for_row(&session, "ready", Duration::from_secs(5)));

        session.kill();
        assert!(
            wait_for_exit(&session, Duration::from_secs(5)).is_some(),
            "the child survived a kill"
        );
    }

    #[test]
    fn drop_is_bounded_when_child_ignores_hangup() {
        // The child exits by itself so the detached dependency thread is eventually reclaimed.
        let session = Session::spawn(sh("trap '' HUP; printf ready; sleep 1")).expect("spawn");
        assert!(wait_for_row(&session, "ready", Duration::from_secs(5)));

        let started = Instant::now();
        drop(session);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "Session::drop exceeded its bounded shutdown window: {:?}",
            started.elapsed()
        );
        std::thread::sleep(Duration::from_secs(1));
    }

    #[test]
    fn scroll_moves_view_through_history() {
        let session = Session::spawn(sh("seq 1 100")).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.with_term(|t| t.grid().history_size()) == 0 && Instant::now() < deadline {
            session.try_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 0);
        session.scroll(Scroll::Delta(5));
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 5);
        session.scroll(Scroll::Bottom);
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 0);
    }

    #[test]
    fn scrollback_limit_is_respected() {
        let options = SessionOptions {
            scrollback_lines: Some(10),
            ..sh("seq 1 200")
        };
        let session = Session::spawn(options).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.with_term(|t| t.grid().history_size()) < 10 && Instant::now() < deadline {
            session.try_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(session.with_term(|t| t.grid().history_size()), 10);
    }

    #[test]
    fn selection_copies_the_selected_text() {
        let session = Session::spawn(sh("printf 'hello world'; sleep 5")).expect("spawn");
        assert!(wait_for_row(
            &session,
            "hello world",
            Duration::from_secs(5)
        ));
        session.start_selection(SelectionType::Simple, 0, 0, Side::Left);
        session.update_selection(0, 4, Side::Right);
        assert_eq!(session.selected_text().as_deref(), Some("hello"));
        session.clear_selection();
        assert_eq!(session.selected_text(), None);
    }

    #[test]
    fn has_selection_distinguishes_empty_anchor_from_active_selection() {
        let session = Session::spawn(sh("printf 'hello world'; sleep 5")).expect("spawn");
        assert!(wait_for_row(
            &session,
            "hello world",
            Duration::from_secs(5)
        ));
        assert!(!session.has_selection());
        session.start_selection(SelectionType::Simple, 0, 0, Side::Left);
        assert!(!session.has_selection());
        session.update_selection(0, 4, Side::Right);
        assert!(session.has_selection());
        session.clear_selection();
        assert!(!session.has_selection());
    }

    #[test]
    fn selection_extends_across_scrollback_when_scrolled() {
        let lines = (1..=80)
            .map(|n| format!("line-{n:02}"))
            .collect::<Vec<_>>()
            .join("\\n");
        let session = Session::spawn(sh(&format!("printf '{lines}\\n'; sleep 5"))).expect("spawn");
        assert!(wait_for_row(&session, "line-80", Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.with_term(|t| t.grid().history_size()) < 10 && Instant::now() < deadline {
            session.try_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        let history = session.with_term(|t| t.grid().history_size());
        assert!(history >= 10, "expected scrollback, got {history}");
        let bottom_row = session
            .visible_text()
            .iter()
            .position(|row| row == "line-80")
            .expect("line-80 visible at bottom");
        session.start_selection(SelectionType::Simple, bottom_row, 6, Side::Right);
        session.scroll(Scroll::Delta(10));
        assert_eq!(session.with_term(|t| t.grid().display_offset()), 10);
        session.update_selection(0, 0, Side::Left);
        let text = session.selected_text().expect("selected text");
        assert!(
            text.contains("line-80"),
            "expected anchor line-80 in selection, got {text:?}"
        );
        let top_line = session.viewport_line(0);
        let top_trimmed = top_line.trim_end();
        assert!(
            text.contains(top_trimmed),
            "expected scrolled top line {top_trimmed:?} in selection, got {text:?}"
        );
    }

    #[test]
    fn viewport_line_returns_row_text() {
        let session = Session::spawn(sh("printf 'see https://a.b/c'; sleep 5")).expect("spawn");
        assert!(wait_for_row(
            &session,
            "see https://a.b/c",
            Duration::from_secs(5)
        ));
        assert!(session.viewport_line(0).starts_with("see https://a.b/c"));
    }

    #[test]
    fn select_all_covers_screen_text() {
        let session = Session::spawn(sh("printf 'abc'; sleep 5")).expect("spawn");
        assert!(wait_for_row(&session, "abc", Duration::from_secs(5)));
        session.select_all();
        let text = session.selected_text().unwrap_or_default();
        assert!(text.contains("abc"));
    }

    #[test]
    fn visible_text_returns_the_viewport_rows_trimmed() {
        let session = Session::spawn(sh("printf 'first\\nsecond   \\n'; sleep 5")).expect("spawn");
        assert!(wait_for_row(&session, "second", Duration::from_secs(5)));
        let rows = session.visible_text();
        assert_eq!(rows.len(), session.with_term(|t| t.screen_lines()));
        assert_eq!(rows[0], "first");
        assert_eq!(rows[1], "second", "trailing blanks are removed");
        assert!(rows[2..].iter().all(|row| row.is_empty()));
    }

    #[test]
    fn tail_text_reaches_into_scrollback_and_ignores_the_scroll_position() {
        let lines = (1..=80)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\\n");
        let session = Session::spawn(sh(&format!("printf '{lines}\\n'; sleep 5"))).expect("spawn");
        assert!(wait_for_row(&session, "80", Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(200));
        session.try_events();
        session.scroll(Scroll::Top);
        let tail = session.tail_text(50);
        let expected = (31..=80)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(tail, expected);
        assert!(session.tail_text(1000).starts_with("1\n2\n"));
    }

    #[test]
    fn tail_text_omits_an_oversized_logical_line_without_exposing_its_suffix() {
        let session = Session::spawn(sh(
            "head -c 300000 /dev/zero | tr '\\000' x; printf '\\nend\\n'; sleep 5",
        ))
        .expect("spawn");
        assert!(wait_for_row(&session, "end", Duration::from_secs(5)));
        assert_eq!(
            session.tail_text(200),
            "[… terminal tail omitted: capture limit …]\nend"
        );
    }

    #[test]
    fn tail_text_with_no_lines_is_empty() {
        let session = Session::spawn(sh("printf 'text\\n'; sleep 5")).expect("spawn");
        assert!(wait_for_row(&session, "text", Duration::from_secs(5)));
        assert_eq!(session.tail_text(0), "");
    }

    #[test]
    fn tail_text_joins_wrapped_rows_and_drops_trailing_blank_lines() {
        let long = "x".repeat(130);
        let mut options = sh(&format!(
            "printf 'start\\n{long}\\nend   \\n\\n\\n'; sleep 5"
        ));
        options.size = Some(TermSize::new(40, 10));
        let session = Session::spawn(options).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !session.visible_text().iter().any(|row| row == "end") && Instant::now() < deadline {
            session.try_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        let tail = session.tail_text(100);
        assert_eq!(tail, format!("start\n{long}\nend"));
        assert_eq!(session.tail_text(1), "end");
    }

    #[test]
    fn visible_text_follows_the_scrolled_view() {
        let lines = (1..=80)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\\n");
        let session = Session::spawn(sh(&format!("printf '{lines}\\n'; sleep 5"))).expect("spawn");
        assert!(wait_for_row(&session, "80", Duration::from_secs(5)));
        // Let the event loop apply the rest of the output before scrolling, so the scrollback
        // has its final shape.
        std::thread::sleep(Duration::from_millis(200));
        session.try_events();
        session.scroll(Scroll::Top);
        let rows = session.visible_text();
        assert!(
            rows.iter()
                .any(|row| row == "1" || row == "2" || row == "3"),
            "scrolled up, the view shows scrollback rows: {rows:?}"
        );
        assert!(rows.iter().all(|row| row != "80"));
        session.scroll(Scroll::Bottom);
        let rows = session.visible_text();
        assert!(rows.iter().any(|row| row == "80"));
    }

    #[test]
    fn resize_updates_vt_dimensions() {
        let session = Session::spawn(sh("sleep 5")).expect("spawn");
        session.resize(TermSize::new(100, 30), (8, 16));
        assert_eq!(session.with_term(|t| t.columns()), 100);
        assert_eq!(session.with_term(|t| t.screen_lines()), 30);
    }

    /// With a TERM whose `clear` capability erases everything (the "xterm-256color" korterm
    /// configures at startup via `alacritty_terminal::tty::setup_env`), a Ctrl+L that races with
    /// still-unscrolled output must not drop it: alacritty_terminal scrolls the visible screen
    /// into history before erasing it. A TERM like "screen"'s, whose `clear` only erases below
    /// the cursor, skips that scroll and silently loses whatever was still on screen.
    #[test]
    fn ctrl_l_does_not_lose_output_racing_with_it() {
        let mut env = std::collections::HashMap::new();
        env.insert("PS1".to_string(), "$ ".to_string());
        env.insert("HISTFILE".to_string(), "/dev/null".to_string());
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        let options = SessionOptions {
            shell: Some((
                "/bin/bash".into(),
                vec!["--norc".into(), "--noprofile".into(), "-i".into()],
            )),
            env,
            ..SessionOptions::default()
        };
        let session = Session::spawn(options).expect("spawn");
        assert!(wait_for_row(&session, "$", Duration::from_secs(5)));

        // Each round prints more lines than fit on screen, then sends Ctrl+L immediately
        // afterwards with no delay, racing it against bash reading the still-queued output.
        for round in 1..=5 {
            let lo = round * 100 + 1;
            let hi = round * 100 + 60;
            session.write(format!("seq {lo} {hi}\n").into_bytes());
            session.write(&b"\x0c"[..]);
        }
        assert!(wait_for_row(&session, "$", Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(200));
        session.try_events();

        session.select_all();
        let text = session.selected_text().unwrap_or_default();
        for round in 1..=5 {
            let hi = (round * 100 + 60).to_string();
            assert!(
                text.contains(&hi),
                "round {round}: output up to {hi} should have scrolled into history, got:\n{text}"
            );
        }
    }

    #[test]
    fn ssh_destination_skips_options_and_their_values() {
        let args = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert_eq!(
            ssh_destination_of(&args("ssh user@box"), Some("ivan")),
            Some("user@box".to_string())
        );
        assert_eq!(
            ssh_destination_of(
                &args("/usr/bin/ssh -p 2222 -i key -o X=y -A box uptime"),
                None
            ),
            Some("box".to_string())
        );
        assert_eq!(
            ssh_destination_of(&args("ssh -p2222 -l root box"), Some("ivan")),
            Some("root@box".to_string())
        );
        assert_eq!(ssh_destination_of(&args("ssh -V"), Some("ivan")), None);
        assert_eq!(
            ssh_destination_of(&args("vim notes.txt"), Some("ivan")),
            None
        );
    }

    #[test]
    fn ssh_destination_defaults_to_the_local_user_as_ssh_itself_does() {
        let args = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        // `ssh host` with no `-l` and no `user@` connects as the local account, same as ssh.
        assert_eq!(
            ssh_destination_of(&args("ssh 4bode"), Some("alice")),
            Some("alice@4bode".to_string())
        );
        // Still bare when the local user cannot be read.
        assert_eq!(
            ssh_destination_of(&args("ssh 4bode"), None),
            Some("4bode".to_string())
        );
    }

    #[test]
    fn parse_proc_stat_handles_spaces_parens_and_negative_tpgid() {
        let parsed =
            parse_proc_stat("123 (my (ssh) proc) S 100 123 123 0 -1 4194304").expect("stat");
        assert_eq!(
            parsed,
            ProcStat {
                state: 'S',
                ppid: 100,
                sid: 123,
                tpgid: None,
            }
        );
        assert!(parsed.is_live());

        let stopped = parse_proc_stat("456 (ssh) T 100 456 123 34816 123 0").expect("stopped stat");
        assert_eq!(stopped.tpgid, Some(123));
        assert!(stopped.is_live());

        let zombie = parse_proc_stat("789 (ssh) Z 100 789 123 0 123 0").expect("zombie stat");
        assert!(!zombie.is_live());
    }

    #[test]
    fn has_active_ssh_is_false_for_plain_shell_and_replay() {
        let session = Session::spawn(sh("sleep 2")).expect("spawn plain shell");
        assert!(!session.has_active_ssh());
        drop(session);

        let replay =
            Session::replay(SessionOptions::default(), b"ssh user@host\r\n".to_vec()).unwrap();
        assert!(!replay.has_active_ssh());
    }

    #[test]
    fn has_active_ssh_detects_foreground_and_nested_ssh_process() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let dir = TempDir(std::env::temp_dir().join(format!(
            "korterm-ssh-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )));
        std::fs::create_dir(&dir.0).expect("create temp dir");
        // Symlink `/bin/sh` so Linux keeps `.../ssh` as argv[0] without hitting multicall
        // executable-name checks (such as uutils `sleep`), and `-s` keeps it open on stdin while
        // `ssh_destination_of` still parses the destination argument.
        let fake_ssh = dir.0.join("ssh");
        std::os::unix::fs::symlink("/bin/sh", &fake_ssh).expect("symlink fake ssh");

        let wait_ssh = |session: &Session| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if session.has_active_ssh() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            false
        };

        let direct = Session::spawn(SessionOptions {
            shell: Some((
                fake_ssh.to_string_lossy().into_owned(),
                vec!["-s".into(), "user@example.invalid".into()],
            )),
            ..SessionOptions::default()
        })
        .expect("spawn direct fake ssh");
        assert!(wait_ssh(&direct), "direct ssh should be detected");
        drop(direct);

        let quoted = format!(
            "'{}'",
            fake_ssh.display().to_string().replace('\'', "'\\''")
        );
        let fg = Session::spawn(sh(&format!("{quoted} -s user@example.invalid; true")))
            .expect("spawn foreground fake ssh");
        assert!(wait_ssh(&fg), "foreground ssh should be detected");
        drop(fg);

        let nested = Session::spawn(sh(&format!(
            "exec 3<&0; ({quoted} -s user@example.invalid <&3) & wait"
        )))
        .expect("spawn nested fake ssh");
        assert!(wait_ssh(&nested), "nested ssh should be detected");
        drop(nested);
    }

    /// What a test tap was shown.
    #[derive(Default)]
    struct Seen {
        screens: Vec<Screen>,
        output: Vec<u8>,
        sizes: Vec<TermSize>,
    }

    struct TestTap(Arc<Mutex<Seen>>);

    impl OutputTap for TestTap {
        fn start(&mut self, screen: Screen) {
            self.0.lock().unwrap().screens.push(screen);
        }
        fn output(&mut self, bytes: &[u8]) {
            self.0.lock().unwrap().output.extend_from_slice(bytes);
        }
        fn resize(&mut self, size: TermSize) {
            self.0.lock().unwrap().sizes.push(size);
        }
    }

    fn seen_output(seen: &Arc<Mutex<Seen>>) -> String {
        String::from_utf8_lossy(&seen.lock().unwrap().output).into_owned()
    }

    #[test]
    fn a_tap_is_shown_the_screen_then_the_output_that_follows() {
        let session = Session::spawn(sh("echo before; read line; echo \"got $line\"; sleep 5"))
            .expect("spawn");
        assert!(wait_for_row(&session, "before", Duration::from_secs(5)));

        let seen = Arc::new(Mutex::new(Seen::default()));
        session.set_output_tap(Some(Box::new(TestTap(Arc::clone(&seen)))));
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.screens.len(), 1);
            let screen = &seen.screens[0];
            assert_eq!(screen.size, TermSize::new(80, 24));
            assert_eq!(screen.lines.len(), 24);
            assert_eq!(screen.lines[0], "before");
            assert_eq!(screen.cursor, (1, 0));
        }

        session.write(&b"tapped\r"[..]);
        assert!(eventually(|| seen_output(&seen).contains("got tapped")));
    }

    #[test]
    fn a_removed_tap_is_shown_nothing_more() {
        let session = Session::spawn(sh(
            "read a; echo \"first $a\"; read b; echo \"second $b\"; sleep 5",
        ))
        .expect("spawn");
        let seen = Arc::new(Mutex::new(Seen::default()));
        session.set_output_tap(Some(Box::new(TestTap(Arc::clone(&seen)))));
        session.write(&b"one\r"[..]);
        assert!(eventually(|| seen_output(&seen).contains("first one")));

        session.set_output_tap(None);
        session.write(&b"two\r"[..]);
        assert!(wait_for_row(&session, "second two", Duration::from_secs(5)));
        assert!(!seen_output(&seen).contains("second"));
    }

    #[test]
    fn a_tap_hears_of_resizes() {
        let session = Session::spawn(sh("sleep 5")).expect("spawn");
        let seen = Arc::new(Mutex::new(Seen::default()));
        session.set_output_tap(Some(Box::new(TestTap(Arc::clone(&seen)))));
        session.resize(TermSize::new(100, 30), (8, 16));
        assert!(eventually(|| seen
            .lock()
            .unwrap()
            .sizes
            .contains(&TermSize::new(100, 30))));
    }

    #[test]
    fn spawn_honors_initial_size_and_cell_size_and_deduplicates_resize() {
        let mut options = sh("sleep 5");
        options.size = Some(TermSize::new(112, 34));
        options.cell_size = Some((9, 18));
        let session = Session::spawn(options).expect("spawn");
        session.with_term(|term| {
            assert_eq!(term.columns(), 112);
            assert_eq!(term.screen_lines(), 34);
        });
        let seen = Arc::new(Mutex::new(Seen::default()));
        session.set_output_tap(Some(Box::new(TestTap(Arc::clone(&seen)))));
        session.resize(TermSize::new(112, 34), (9, 18));
        std::thread::sleep(Duration::from_millis(80));
        assert!(
            seen.lock().unwrap().sizes.is_empty(),
            "identical size and cell must not emit a redundant resize"
        );
        session.resize(TermSize::new(112, 34), (10, 18));
        assert!(eventually(|| seen
            .lock()
            .unwrap()
            .sizes
            .contains(&TermSize::new(112, 34))));
        session.kill();
    }

    /// Waits until `check` holds, for up to two seconds.
    fn eventually(check: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if check() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        check()
    }

    #[test]
    fn a_terminal_waiting_for_a_secret_is_told_from_one_in_use() {
        // Echo off, lines read at a time: what ssh does for a password.
        let asking = Session::spawn(sh("stty -echo icanon; sleep 5")).expect("spawn");
        assert!(eventually(|| asking.echo_off_line_input()));
        // Raw, as an interactive ssh session leaves it.
        let raw = Session::spawn(sh("stty raw -echo; sleep 5")).expect("spawn");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!raw.echo_off_line_input());
        // An ordinary terminal: echo on.
        let ordinary = Session::spawn(sh("sleep 5")).expect("spawn");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!ordinary.echo_off_line_input());
        for session in [&asking, &raw, &ordinary] {
            session.kill();
        }
    }

    #[test]
    fn protect_scrollback_ignores_csi_3_j_while_preserving_clear_screen() {
        let mut options = sh("seq 1 60; printf '\\033[H\\033[2J\\033[3Jafter\\r\\n'; sleep 5");
        options.protect_scrollback = true;
        let session = Session::spawn(options).expect("spawn");
        assert!(wait_for_row(&session, "after", Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(100));
        session.try_events();
        assert!(session.with_term(|t| t.grid().history_size()) > 0);
        session.select_all();
        let text = session.selected_text().unwrap_or_default();
        assert!(text.contains("60"), "history lost: {text}");
        assert!(text.contains("after"), "screen output lost: {text}");
        session.kill();
    }

    #[test]
    fn explicit_clear_scrollback_and_runtime_toggle_work() {
        let mut options =
            sh("seq 1 60; printf 'READY\\r\\n'; read gate; printf '\\033[3JAFTER1\\r\\n'; read gate; printf '\\033[H\\033[2J\\033[3JAFTER2'; sleep 5");
        options.protect_scrollback = true;
        let session = Session::spawn(options).expect("spawn");
        assert!(wait_for_row(&session, "READY", Duration::from_secs(5)));
        assert!(session.with_term(|t| t.grid().history_size()) > 0);

        // Protected: CSI 3 J is ignored.
        session.write(b"\n".to_vec());
        assert!(wait_for_row(&session, "AFTER1", Duration::from_secs(5)));
        assert!(session.with_term(|t| t.grid().history_size()) > 0);

        // Explicit user clear always works even while protected.
        session.clear_scrollback();
        assert_eq!(session.with_term(|t| t.grid().history_size()), 0);
        assert!(session.visible_text().iter().any(|r| r == "AFTER1"));

        // Disable protection at runtime so CSI 3 J clears history.
        session.set_protect_scrollback(false);
        session.write(b"\n".to_vec());
        assert!(wait_for_row(&session, "AFTER2", Duration::from_secs(5)));
        assert_eq!(session.with_term(|t| t.grid().history_size()), 0);
        session.kill();
    }

    #[test]
    fn replay_respects_protect_scrollback() {
        let mut data = Vec::new();
        for n in 1..=60 {
            data.extend_from_slice(format!("{n}\r\n").as_bytes());
        }
        data.extend_from_slice(b"\x1b[H\x1b[2J\x1b[3Jafter\r\n");

        let protected = Session::replay(
            SessionOptions {
                protect_scrollback: true,
                ..SessionOptions::default()
            },
            data.clone(),
        )
        .expect("protected replay");
        let before = protected.with_term(|t| t.grid().history_size());
        assert!(before > 0);
        protected.clear_scrollback();
        assert_eq!(protected.with_term(|t| t.grid().history_size()), before);
        protected.select_all();
        assert!(protected.selected_text().unwrap_or_default().contains("60"));

        let unprotected = Session::replay(
            SessionOptions {
                protect_scrollback: false,
                ..SessionOptions::default()
            },
            data,
        )
        .expect("unprotected replay");
        assert_eq!(unprotected.with_term(|t| t.grid().history_size()), 0);
    }

    #[test]
    fn protect_scrollback_blocks_long_and_padded_csi_3_j_variants() {
        let mut base = Vec::new();
        for n in 1..=60 {
            base.extend_from_slice(format!("{n}\r\n").as_bytes());
        }

        let mut trailing_zeros = b"\x1b[3;".to_vec();
        trailing_zeros.extend(std::iter::repeat_n(b'0', 200));
        trailing_zeros.push(b'J');

        let params_32 = format!("\x1b[3;{}10000J", "10000;".repeat(30));
        let params_33 = format!("\x1b[3;{}0J", "0;".repeat(31));

        let mut del_after_three = b"\x1b[3".to_vec();
        del_after_three.extend(std::iter::repeat_n(0x7F, 200));
        del_after_three.push(b'J');

        let mut del_before_three = b"\x1b[".to_vec();
        del_before_three.extend(std::iter::repeat_n(0x7F, 200));
        del_before_three.extend_from_slice(b"003J");

        let mut nul_in_esc = b"\x1b".to_vec();
        nul_in_esc.extend(std::iter::repeat_n(0x00, 200));
        nul_in_esc.extend_from_slice(b"[3J");

        let mut bel_in_esc = b"\x1b".to_vec();
        bel_in_esc.extend(std::iter::repeat_n(0x07, 200));
        bel_in_esc.extend_from_slice(b"[3J");

        for (label, seq) in [
            ("trailing_zeros", trailing_zeros.as_slice()),
            ("params_32", params_32.as_bytes()),
            ("params_33", params_33.as_bytes()),
            ("del_after_three", del_after_three.as_slice()),
            ("del_before_three", del_before_three.as_slice()),
            ("nul_in_esc", nul_in_esc.as_slice()),
            ("bel_in_esc", bel_in_esc.as_slice()),
            ("two_semi_three", &b"\x1b[2;3J"[..]),
            ("zero_semi_three", &b"\x1b[0;3J"[..]),
        ] {
            let mut stream = base.clone();
            stream.extend_from_slice(seq);
            let session = Session::replay(
                SessionOptions {
                    protect_scrollback: true,
                    ..SessionOptions::default()
                },
                stream,
            )
            .expect("replay");
            assert!(
                session.with_term(|t| t.grid().history_size()) > 0,
                "variant {label} wiped scrollback"
            );
        }
    }

    #[test]
    fn leading_zero_flood_does_not_starve_shutdown() {
        let mut options = sh("printf '\\033[0'; exec tr '\\000' '0' < /dev/zero");
        options.protect_scrollback = true;
        let session = Session::spawn(options).expect("spawn");
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        drop(session);
        assert!(
            started.elapsed() < Duration::from_millis(180),
            "Session::drop hit shutdown detach window during zero flood: {:?}",
            started.elapsed()
        );
    }

    fn wait_for_screen_contains(session: &Session, expected: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            session.try_events();
            if session.visible_text().join("\n").contains(expected) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn osc_color_queries_reply_with_theme_palette_and_runtime_overrides() {
        let mut colors = TermColors {
            foreground: Rgb {
                r: 0xaa,
                g: 0xbb,
                b: 0xcc,
            },
            background: Rgb {
                r: 0x10,
                g: 0x20,
                b: 0x30,
            },
            cursor: Rgb {
                r: 0x44,
                g: 0x55,
                b: 0x66,
            },
            ..TermColors::default()
        };
        colors.indexed[1] = Rgb {
            r: 0xde,
            g: 0xad,
            b: 0xbe,
        };
        // Query OSC 10, 11, 12, 4;1, then OSC 11 + DA1 together (verifies FIFO reply order),
        // then wait for a gate byte after `set_colors`, query OSC 11 again, and finally test
        // a runtime OSC 10 override.
        let script = concat!(
            "python3 -c 'import os,select,sys,termios,time,tty\n",
            "def read_until(fd, check, timeout=3.0):\n",
            "  buf=b\"\"; end=time.monotonic()+timeout\n",
            "  while time.monotonic()<end:\n",
            "    r,_,_=select.select([fd],[],[],0.02)\n",
            "    if r: buf+=os.read(fd,4096)\n",
            "    if check(buf): break\n",
            "  return buf\n",
            "def show(tag, b):\n",
            "  sys.stdout.write(tag+\":\"+b.decode(\"latin1\").replace(\"\\x1b\",\"E\").replace(\"\\x07\",\"B\")+\"\\r\\n\")\n",
            "  sys.stdout.flush()\n",
            "fd=0; old=termios.tcgetattr(fd); tty.setraw(fd)\n",
            "try:\n",
            "  os.write(1, b\"\\x1b]10;?\\x07\\x1b]11;?\\x07\\x1b]12;?\\x07\\x1b]4;1;?\\x07\\x1b[c\")\n",
            "  b1=read_until(fd, lambda b: b.count(b\"\\x07\")>=4 and b\"\\x1b[?\" in b and b\"c\" in b.split(b\"\\x1b[?\")[-1])\n",
            "  show(\"P1\", b1)\n",
            "  sys.stdout.write(\"GATE\\r\\n\"); sys.stdout.flush()\n",
            "  read_until(fd, lambda b: b\"!\" in b)\n",
            "  os.write(1, b\"\\x1b]11;?\\x07\")\n",
            "  b2=read_until(fd, lambda b: b\"\\x07\" in b)\n",
            "  show(\"P2\", b2)\n",
            "  os.write(1, b\"\\x1b]10;rgb:11/22/33\\x07\\x1b]10;?\\x07\")\n",
            "  b3=read_until(fd, lambda b: b\"\\x07\" in b)\n",
            "  show(\"P3\", b3)\n",
            "finally:\n",
            "  termios.tcsetattr(fd, termios.TCSADRAIN, old)\n",
            "'; sleep 5"
        );
        let session = Session::spawn(SessionOptions {
            shell: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
            size: Some(TermSize::new(160, 24)),
            colors: Some(colors.clone()),
            ..SessionOptions::default()
        })
        .expect("spawn");
        assert!(
            wait_for_screen_contains(&session, "GATE", Duration::from_secs(5)),
            "screen:\n{}",
            session.visible_text().join("\n")
        );
        let screen1 = session.visible_text().join("\n");
        assert!(screen1.contains("E]10;rgb:aaaa/bbbb/ccccB"), "{screen1}");
        assert!(screen1.contains("E]11;rgb:1010/2020/3030B"), "{screen1}");
        assert!(screen1.contains("E]12;rgb:4444/5555/6666B"), "{screen1}");
        assert!(screen1.contains("E]4;1;rgb:dede/adad/bebeB"), "{screen1}");
        let osc11_pos = screen1.find("E]11;rgb:1010/2020/3030B").unwrap();
        let da1_pos = screen1.find("E[?6c").unwrap();
        assert!(
            osc11_pos < da1_pos,
            "DA1 overtook OSC 11 reply: {screen1:?}"
        );

        let mut updated = colors;
        updated.background = Rgb {
            r: 0x01,
            g: 0x02,
            b: 0x03,
        };
        session.set_colors(updated);
        session.write(&b"!"[..]);
        assert!(
            wait_for_screen_contains(&session, "P3:", Duration::from_secs(5)),
            "screen:\n{}",
            session.visible_text().join("\n")
        );
        let screen2 = session.visible_text().join("\n");
        assert!(screen2.contains("P2:E]11;rgb:0101/0202/0303B"), "{screen2}");
        assert!(screen2.contains("P3:E]10;rgb:1111/2222/3333B"), "{screen2}");
        session.kill();
    }

    #[test]
    fn event_notifier_fires_on_session_output() {
        let hits = Arc::new(AtomicU64::new(0));
        let hits_cb = Arc::clone(&hits);
        let session = Session::spawn(SessionOptions {
            shell: Some((
                "/bin/sh".into(),
                vec!["-c".into(), "printf 'hello\\n'; sleep 5".into()],
            )),
            event_notifier: EventNotifier::new(move || {
                hits_cb.fetch_add(1, Ordering::Relaxed);
            }),
            ..SessionOptions::default()
        })
        .expect("spawn");
        assert!(wait_for_row(&session, "hello", Duration::from_secs(5)));
        assert!(hits.load(Ordering::Relaxed) > 0);
        session.kill();
    }
}
