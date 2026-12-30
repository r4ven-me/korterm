//! Caller-clocked playback. No process, IO thread, filesystem or protocol response sink.
use super::*;
use alacritty_terminal::vte::ansi::Processor;

/// An already-decoded recording event. Input events must not be passed as output.
#[derive(Debug, Clone)]
pub struct ReplayEvent {
    pub at: Duration,
    pub action: ReplayAction,
}

#[derive(Debug, Clone)]
pub enum ReplayAction {
    Output(Vec<u8>),
    Resize(TermSize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayStatus {
    pub position: Duration,
    pub duration: Duration,
    pub paused: bool,
    pub finished: bool,
    pub next_event: usize,
}

pub(super) struct ReplayState {
    events: Vec<ReplayEvent>,
    parser: Processor,
    scrollback_filter: ScrollbackClearFilter,
    /// When the parser began holding output for a synchronized update (`CSI ? 2026 h`).
    sync_since: Option<Duration>,
    options: SessionOptions,
    status: ReplayStatus,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

// Bound individual grid allocations, including malicious recorded resize events.
fn validate_size(size: TermSize) -> io::Result<()> {
    if size.columns < 2
        || size.lines == 0
        || size.columns > 4096
        || size.lines > 4096
        || size.columns.saturating_mul(size.lines) > 1_048_576
    {
        return Err(invalid(
            "replay geometry must be 2..=4096 columns, 1..=4096 rows and at most 1048576 cells",
        ));
    }
    Ok(())
}

fn terminal(options: &SessionOptions, listener: Listener) -> Term<Listener> {
    Term::new(
        TermConfig {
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
        },
        &options.size.unwrap_or(TermSize::new(80, 24)),
        listener,
    )
}

impl Session {
    /// Creates timed playback at position zero. Call `advance_replay(Duration::ZERO)` to apply
    /// time-zero events. The caller supplies playback-time deltas (and implements speed scaling),
    /// keeping timer ownership and expensive archive decoding outside this backend.
    /// Events must be ordered; equal timestamps retain file order. All sizes are validated before
    /// any output is parsed. This API does not validate an archive/asciicast header or decode JSON.
    pub fn replay_events(options: SessionOptions, events: Vec<ReplayEvent>) -> io::Result<Self> {
        let size = options.size.unwrap_or(TermSize::new(80, 24));
        validate_size(size)?;
        let mut duration = Duration::ZERO;
        for event in &events {
            if event.at < duration {
                return Err(invalid("replay timestamps must be nondecreasing"));
            }
            if let ReplayAction::Resize(size) = event.action {
                validate_size(size)?;
            }
            duration = event.at;
        }
        let queue = Arc::new(Mutex::new(EventQueue::default()));
        let protocol_replies = Arc::new(Mutex::new(ProtocolReplyQueue::default()));
        let colors = Arc::new(Mutex::new(options.colors.clone().unwrap_or_default()));
        let notifier = Arc::new(Mutex::new(options.event_notifier.clone()));
        let markers = Arc::new(Mutex::new(VecDeque::new()));
        let listener = Listener {
            events: queue.clone(),
            protocol_replies: protocol_replies.clone(),
            notifier: notifier.clone(),
            pty_tx: Arc::new(OnceLock::new()),
            write_markers: markers.clone(),
            replay: true,
            capture: capture::shared(),
        };
        Ok(Self {
            term: Arc::new(FairMutex::new(terminal(&options, listener))),
            loop_tx: None,
            io_thread: None,
            events: queue,
            protocol_replies,
            colors,
            notifier,
            tap: Arc::new(Mutex::new(None)),
            output_generation: Arc::new(AtomicU64::new(0)),
            input_generation: Arc::new(AtomicU64::new(0)),
            write_markers: markers,
            child_pid: 0,
            last_window_size: Mutex::new(WindowSize {
                num_lines: size.lines.clamp(1, usize::from(u16::MAX)) as u16,
                num_cols: size.columns.clamp(1, usize::from(u16::MAX)) as u16,
                cell_width: 1,
                cell_height: 1,
            }),
            identity: capture::next_identity(),
            capture: capture::shared(),
            protect_scrollback: Arc::new(AtomicBool::new(options.protect_scrollback)),
            replay: Some(Mutex::new(ReplayState {
                events,
                parser: Processor::new(),
                scrollback_filter: ScrollbackClearFilter::default(),
                sync_since: None,
                options,
                status: ReplayStatus {
                    position: Duration::ZERO,
                    duration,
                    paused: false,
                    finished: false,
                    next_event: 0,
                },
            })),
        })
    }

    pub fn replay_status(&self) -> Option<ReplayStatus> {
        self.replay
            .as_ref()
            .map(|state| state.lock().unwrap_or_else(|p| p.into_inner()).status)
    }

    /// Pausing freezes both playback position and event delivery, including time-zero events.
    pub fn pause_replay(&self, paused: bool) -> io::Result<()> {
        let mut state = self
            .replay
            .as_ref()
            .ok_or_else(|| invalid("not a replay session"))?
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.status.paused = paused;
        Ok(())
    }

    /// Applies all events due at the new playback time. Completion is not a child exit.
    /// Parser state survives event boundaries, including split UTF-8 and escape sequences.
    pub fn advance_replay(&self, elapsed: Duration) -> io::Result<ReplayStatus> {
        let (status, should_notify) = {
            let mut state = self
                .replay
                .as_ref()
                .ok_or_else(|| invalid("not a replay session"))?
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if state.status.paused || state.status.finished {
                return Ok(state.status);
            }
            state.status.position = state
                .status
                .position
                .saturating_add(elapsed)
                .min(state.status.duration);
            let mut term = self.term.lock();
            let ReplayState {
                events,
                parser,
                scrollback_filter,
                sync_since,
                status,
                ..
            } = &mut *state;
            let start = status.next_event;
            while let Some(event) = events
                .get(status.next_event)
                .filter(|e| e.at <= status.position)
            {
                match &event.action {
                    ReplayAction::Output(bytes) => {
                        const REPLAY_FILTER_CHUNK: usize = 64 * 1024;
                        let protect = self.protect_scrollback.load(Ordering::Relaxed);
                        if protect || scrollback_filter.has_buffered() {
                            let mut filtered =
                                Vec::with_capacity(bytes.len().min(REPLAY_FILTER_CHUNK));
                            for chunk in bytes.chunks(REPLAY_FILTER_CHUNK) {
                                filtered.clear();
                                scrollback_filter.filter(protect, chunk, &mut filtered);
                                if !filtered.is_empty() {
                                    parser.advance(&mut *term, &filtered);
                                }
                            }
                        } else {
                            parser.advance(&mut *term, bytes);
                        }
                        if parser.sync_timeout().sync_timeout().is_some() {
                            sync_since.get_or_insert(event.at);
                        } else {
                            *sync_since = None;
                        }
                        if !bytes.is_empty() {
                            self.output_generation.fetch_add(1, Ordering::Release);
                        }
                    }
                    ReplayAction::Resize(size) => term.resize(*size),
                }
                status.next_event += 1;
            }
            status.finished = status.next_event == events.len();
            if status.finished && scrollback_filter.has_buffered() {
                let mut tail = Vec::new();
                scrollback_filter.flush(&mut tail);
                if !tail.is_empty() {
                    parser.advance(&mut *term, &tail);
                }
            }
            // A live terminal releases held output after 150 ms. Recorded time does the same, so an
            // update that was never closed does not leave the screen out of date.
            let mut released = false;
            if parser.sync_timeout().sync_timeout().is_some()
                && (status.finished
                    || sync_since
                        .is_some_and(|since| status.position >= since + Duration::from_millis(150)))
            {
                parser.stop_sync(&mut *term);
                *sync_since = None;
                released = true;
                self.output_generation.fetch_add(1, Ordering::Release);
            }
            let should_notify = start != status.next_event || released;
            if should_notify {
                self.events
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(SessionEvent::Wakeup);
            }
            (*status, should_notify)
        };
        if should_notify {
            let notifier = self
                .notifier
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            notifier.notify();
        }
        Ok(status)
    }

    /// Clears screen, history, selection and parser state; restores recorded initial geometry.
    /// Playback resumes from zero; time-zero events are delivered by the next advance call.
    pub fn restart_replay(&self) -> io::Result<()> {
        let result = {
            let mut state = self
                .replay
                .as_ref()
                .ok_or_else(|| invalid("not a replay session"))?
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let listener = Listener {
                events: self.events.clone(),
                protocol_replies: self.protocol_replies.clone(),
                notifier: self.notifier.clone(),
                pty_tx: Arc::new(OnceLock::new()),
                write_markers: self.write_markers.clone(),
                replay: true,
                capture: capture::shared(),
            };
            *self.term.lock() = terminal(&state.options, listener);
            state.parser = Processor::new();
            state.scrollback_filter = ScrollbackClearFilter::default();
            state.sync_since = None;
            state.status.position = Duration::ZERO;
            state.status.next_event = 0;
            state.status.paused = false;
            state.status.finished = false;
            self.output_generation.fetch_add(1, Ordering::Release);
            self.protocol_replies
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pending
                .clear();
            let mut queue = self.events.lock().unwrap_or_else(|p| p.into_inner());
            queue.pending.clear();
            queue.push(SessionEvent::Wakeup);
            Ok(())
        };
        let notifier = self
            .notifier
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        notifier.notify();
        result
    }
}
