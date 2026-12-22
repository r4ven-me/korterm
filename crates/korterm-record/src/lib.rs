//! Session recording for KorTerm: a pane's output, packed and indexed on disk in
//! [korecord](https://git.r4ven.me/ivan/korecord)'s own format ([`format`]) — the same `.rec`
//! archive, the same `index.db`, the same `config.json` korecord's own `korec` CLI reads and
//! writes. KorTerm no longer spawns `korec`; it does the recording itself, so `korec` installed
//! or not makes no difference to whether a pane can be recorded. A session either program wrote
//! stays readable (and, with `korec` installed, searchable from a shell) by the other.
//!
//! This crate has no GTK dependency; the UI decides which panes are recorded.

mod format;

use std::io::{self, BufWriter, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use korterm_core::{OutputTap, Screen, TermSize};

pub use format::config::{
    config_file, env_password, inspect_config, inspect_legacy_password_kind, read_legacy_password,
    set_encryption_enabled, strip_legacy_password, LegacyPassword, LegacyPasswordKind,
    RecordingConfigError, RecordingSettings,
};
pub use format::index::Session;

/// Returned when recording encryption is enabled but neither `$KORTERM_RECORDINGS_PASSWORD`
/// nor a caller-provided password (for example from the system keyring) is available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingRecordingPasswordError;

impl std::fmt::Display for MissingRecordingPasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "encryption is enabled for KorTerm recordings, but no password is available \
             (set one in Preferences → Plugins → Session recording, or set KORTERM_RECORDINGS_PASSWORD)"
        )
    }
}

impl std::error::Error for MissingRecordingPasswordError {}

/// How often the writer thread wakes up with nothing to do, just to notice an overflow promptly.
const IDLE_CHECK: Duration = Duration::from_millis(500);
/// After the end of a recording whose tap is still set, how long the output must stay quiet
/// before the recording is closed, and how long it may go on at most.
const DRAIN_QUIET: Duration = Duration::from_millis(100);
const DRAIN_LIMIT: Duration = Duration::from_secs(1);
/// Most output, in bytes, waiting to be written at once. Output that comes faster than it can
/// be written (`yes`, a huge `cat`) would otherwise pile up in memory without end; past this the
/// recording stops instead.
const MAX_QUEUED: usize = 64 << 20;
const TRUNCATED: &str = "The recording reached its size limit, so its end was not recorded.";
const OVERFLOWED: &str = "The output came faster than it could be written, so recording stopped.";

/// Connects to the shared `index.db` and finishes off every session a past crash (of korterm or
/// of `korec`) left pending with no end time and a pid that is no longer alive. Safe to call
/// often — nothing to do is the common case, and it also catches up with anything `korec` or
/// another korterm process left behind. Returns a line per thing actually done.
pub fn repair_orphaned_sessions() -> Vec<String> {
    repair_orphaned_sessions_with_password(None)
}

/// Same as [`repair_orphaned_sessions`], also supplying an optional password (for example from
/// Secret Service) used for pending encrypted sessions when `$KORTERM_RECORDINGS_PASSWORD` is
/// not set and the configuration is valid.
pub fn repair_orphaned_sessions_with_password(
    password: Option<zeroize::Zeroizing<String>>,
) -> Vec<String> {
    if let Err(err) = format::config::checked_config() {
        return vec![format!("refused repair: {err}")];
    }
    match format::index::connect() {
        Ok(conn) => format::session::repair_with_password(&conn, password),
        Err(err) => vec![format!("could not open the recordings index: {err}")],
    }
}

/// Every recorded session, newest first, for a recordings browser.
pub fn list_sessions() -> Result<Vec<Session>, String> {
    let conn = format::index::connect().map_err(|e| e.to_string())?;
    format::index::list_sessions(&conn).map_err(|e| e.to_string())
}

/// `session`'s own output: decrypted (`password`, needed exactly when `session.encrypted` is
/// true) and decompressed. Asciicast v2 text — the same bytes a pane's recorder wrote, escape
/// sequences and all, as `korec cat`/`play` work from.
pub fn read_session_output(session: &Session, password: Option<&str>) -> Result<Vec<u8>, String> {
    if !format::session::path_in_data_dir(&session.path) {
        return Err("this session's own file is not in the recordings directory".to_string());
    }
    let packed = format::archive::read_member(&session.path, "cast")
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "this recording has nothing in it yet".to_string())?;
    format::compress::unpack_bytes(&packed, session.compressed, password).map_err(|e| {
        if session.encrypted {
            "wrong password, or the recording is corrupted".to_string()
        } else {
            e.to_string()
        }
    })
}

/// Permanently deletes a session: its files and its index row — what `korec rm` does. Refuses
/// one that is still being recorded (its pid is alive), unless `force`.
pub fn delete_session(session: &Session, force: bool) -> Result<(), String> {
    if !format::session::path_in_data_dir(&session.path) {
        return Err("this session's own file is not in the recordings directory".to_string());
    }
    let conn = format::index::connect().map_err(|e| e.to_string())?;
    if !force && format::index::is_recording(&conn, session.id).map_err(|e| e.to_string())? {
        return Err("this session is still being recorded".to_string());
    }
    let boundary = format::boundary::Parent::open(&session.path).map_err(|e| e.to_string())?;
    let path = boundary.path();
    for file in [&path, &format::session::raw_cast_path(&path)] {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not delete {}: {e}", file.display())),
        }
    }
    format::index::delete_session(&conn, session.id).map_err(|e| e.to_string())
}

/// The label a recording is filed under in korecord (`korec ls --host`): the host of the ssh
/// destination the pane is connected to, as `korec record -- ssh user@host` would name it, or
/// `korterm` for a local shell.
pub fn label_for(destination: Option<&str>) -> String {
    destination
        .map(|destination| destination.rsplit('@').next().unwrap_or(destination))
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or("korterm")
        .to_string()
}

/// A name for the tty column of korecord's index, unique among the panes this process records:
/// `korterm_<pid>_<n>`.
pub fn next_tty_name() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    format!(
        "korterm_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Writer threads not yet done packing and indexing their recording, for `wait_for_writers`.
static WRITERS: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// Counts one writer thread in `WRITERS` while it lives, panics included.
struct Writing;

impl Writing {
    fn begin() -> Self {
        *WRITERS
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += 1;
        Self
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        let mut writers = WRITERS
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *writers = writers.saturating_sub(1);
        WRITERS.1.notify_all();
    }
}

/// Waits until every recording that was ended has been fully packed and indexed, for up to
/// `timeout`; `true` if they all were. For the end of the process, whose exit would otherwise
/// cut the writer threads off mid-write — there is no longer a separate process to finish the
/// job afterwards; a recording still unfinished past `timeout` is only picked up by the next
/// [`repair_orphaned_sessions`] (korterm's own, next start, or `korec repair`).
pub fn wait_for_writers(timeout: Duration) -> bool {
    let (writers, done) = &WRITERS;
    let writers = writers
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (writers, _) = done
        .wait_timeout_while(writers, timeout, |count| *count > 0)
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *writers == 0
}

/// What the tap hands the writer thread.
enum Message {
    Start(Instant, Screen),
    Output(Instant, Vec<u8>),
    Resize(Instant, TermSize),
    /// The recording ends; the exit code of the pane's program, if it exited.
    End(Option<i32>),
}

/// One pane's recording: the thread packing and indexing it. Dropping it ends the recording;
/// the thread keeps running briefly after that to finish packing and indexing it (see
/// [`wait_for_writers`]), since there is no longer a separate process to do that once KorTerm
/// has moved on.
pub struct Recorder {
    tx: Sender<Message>,
    exit_code: Option<i32>,
    queue: Arc<Queue>,
    failure: Arc<Mutex<Option<String>>>,
}

/// How much output waits for the writer thread, shared with the tap.
#[derive(Default)]
struct Queue {
    bytes: AtomicUsize,
    /// Set once the limit was reached; the tap passes nothing on after that.
    overflowed: AtomicBool,
}

impl Recorder {
    /// Starts recording a pane under `label` (korecord's `remote_host`) and `tty` — no external
    /// process; a session row is inserted at once, as `korec record`'s own does. Its output
    /// reaches the recording once [`Recorder::tap`] is set on the pane's session. Fails at once
    /// when encryption is wanted without `$KORTERM_RECORDINGS_PASSWORD` (see
    /// [`Self::start_with_password`] to provide a keyring password).
    pub fn start(label: &str, tty: &str) -> io::Result<Self> {
        Self::start_with_password(label, tty, None)
    }

    /// Starts recording a pane like [`Self::start`], falling back to `password` when
    /// encryption is enabled and `$KORTERM_RECORDINGS_PASSWORD` is unset. Invalid configurations
    /// (including legacy plaintext `encryption.password` in `config.json`) still fail closed.
    pub fn start_with_password(
        label: &str,
        tty: &str,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> io::Result<Self> {
        let settings = format::config::checked_config()?;
        let encrypted = settings
            .get("encryption")
            .and_then(|v| v.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let password = if encrypted {
            Some(
                format::config::resolve_password_from(&settings)
                    .or_else(|| password.filter(|p| !p.is_empty()))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            MissingRecordingPasswordError,
                        )
                    })?,
            )
        } else {
            None
        };
        let compressed = settings
            .get("compression")
            .and_then(|v| v.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let start = format::session::now();
        let paths = format::session::new_session_paths(label, tty, std::process::id(), start)?;

        // The index row goes first: `repair` only ever looks at rows, so a raw file that fails
        // to get created right after would otherwise be an orphan nothing cleans up. A row
        // with no file, the other way around, is already an ordinary case `repair` handles
        // (`finalize`d as "nothing was recorded") — and is undone below if creating the file
        // fails, so this still leaves no residue either way.
        let conn = format::index::connect().map_err(io::Error::other)?;
        let session_id = format::index::insert_pending_session(
            &conn,
            &format::session::iso_seconds(start),
            Some(&format::session::local_host()),
            Some(label),
            Some(tty),
            &paths.rec.to_string_lossy(),
            i64::from(std::process::id()),
            encrypted,
            compressed,
        )
        .map_err(io::Error::other)?;
        let raw_file = match format::config::create_private_new(&paths.raw_cast) {
            Ok(file) => file,
            Err(err) => {
                let _ = format::index::delete_session(&conn, session_id);
                return Err(err);
            }
        };

        let (tx, rx) = mpsc::channel();
        let queue = Arc::new(Queue::default());
        let failure = Arc::new(Mutex::new(None));
        {
            let queue = Arc::clone(&queue);
            let failure = Arc::clone(&failure);
            let writing = Writing::begin();
            std::thread::Builder::new()
                .name("korterm-record".into())
                .spawn(move || {
                    write_recording(
                        raw_file, rx, writing, &queue, &failure, conn, session_id, start, paths,
                        compressed, password,
                    )
                })?;
        }
        Ok(Self {
            tx,
            exit_code: None,
            queue,
            failure,
        })
    }

    /// The tap to set on the pane's session (`Session::set_output_tap`).
    pub fn tap(&self) -> Box<dyn OutputTap> {
        Box::new(Tap {
            tx: self.tx.clone(),
            queue: Arc::clone(&self.queue),
        })
    }

    /// Keeps the exit code of the pane's program, stored when the recording ends.
    pub fn set_exit_code(&mut self, code: i32) {
        self.exit_code = Some(code);
    }

    /// Why the recording could not be packed or indexed, such as a full disk; `None` while it
    /// runs normally.
    pub fn failure(&self) -> Option<String> {
        // Known at once, even while the writer thread is still busy packing the recording.
        if self.queue.overflowed.load(Ordering::Relaxed) {
            return Some(OVERFLOWED.to_string());
        }
        self.failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::End(self.exit_code));
    }
}

/// Runs on the PTY reader thread: only timestamps the data and passes it on.
struct Tap {
    tx: Sender<Message>,
    queue: Arc<Queue>,
}

impl OutputTap for Tap {
    fn start(&mut self, screen: Screen) {
        let _ = self.tx.send(Message::Start(Instant::now(), screen));
    }

    fn output(&mut self, bytes: &[u8]) {
        if self.queue.overflowed.load(Ordering::Relaxed) {
            return;
        }
        if self.queue.bytes.fetch_add(bytes.len(), Ordering::Relaxed) + bytes.len() > MAX_QUEUED {
            self.queue.bytes.fetch_sub(bytes.len(), Ordering::Relaxed);
            self.queue.overflowed.store(true, Ordering::Relaxed);
            return;
        }
        let _ = self
            .tx
            .send(Message::Output(Instant::now(), bytes.to_vec()));
    }

    fn resize(&mut self, size: TermSize) {
        let _ = self.tx.send(Message::Resize(Instant::now(), size));
    }
}

/// The writer thread: turns messages into asciicast lines in the raw `.cast` file until the
/// recording ends or writing to it fails, then packs it into the session's `.rec` archive,
/// deletes the raw file, and finalizes its index row. [`Writing`] (and so
/// [`wait_for_writers`]) covers all of this, not just the raw write — there is no longer a
/// separate process to finish the job once this thread is done.
#[allow(clippy::too_many_arguments)]
fn write_recording(
    raw_file: std::fs::File,
    rx: Receiver<Message>,
    writing: Writing,
    queue: &Queue,
    failure: &Mutex<Option<String>>,
    conn: rusqlite::Connection,
    session_id: i64,
    start: DateTime<Local>,
    paths: format::session::SessionPaths,
    compressed: bool,
    password: Option<zeroize::Zeroizing<String>>,
) {
    let mut cast = Cast::new(BufWriter::new(raw_file));
    let mut written = Ok(());
    let mut exit_code = None;
    loop {
        if queue.overflowed.load(Ordering::Relaxed) {
            break;
        }
        match rx.recv_timeout(IDLE_CHECK) {
            Ok(Message::Start(at, screen)) => written = cast.start(at, &screen),
            Ok(Message::Output(at, bytes)) => {
                queue.bytes.fetch_sub(bytes.len(), Ordering::Relaxed);
                written = cast.output(at, &bytes);
            }
            Ok(Message::Resize(at, size)) => written = cast.resize(at, size),
            Ok(Message::End(code)) => {
                drain(&mut cast, &rx, queue);
                exit_code = code;
                written = cast
                    .finish_output(Instant::now())
                    .and_then(|()| cast.exit(code));
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if written.is_err() {
            break;
        }
    }
    let truncated = cast.truncated;
    if written.is_ok() {
        written = cast.finish_output(Instant::now());
    }
    if let Err(err) = cast.into_inner().flush() {
        written = Err(err);
    }
    let overflowed = queue.overflowed.load(Ordering::Relaxed);
    let message = if overflowed {
        Some(OVERFLOWED.to_string())
    } else if let Err(err) = written {
        Some(format!("could not write the recording: {err}"))
    } else {
        finalize(
            &conn,
            session_id,
            start,
            &paths,
            compressed,
            password.as_ref().map(|p| p.as_str()),
            exit_code,
        )
        .err()
        .map(|err| format!("could not finish the recording: {err}"))
        .or_else(|| truncated.then(|| TRUNCATED.to_string()))
    };
    drop(writing);
    if let Some(message) = message {
        *failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(message);
    }
}

/// Packs the raw `.cast` file into the session's `.rec` archive, removes the raw file, and
/// fills in its index row — the same steps `korec repair` takes for a session left unfinished,
/// run here as the ordinary way a recording ends instead.
fn finalize(
    conn: &rusqlite::Connection,
    session_id: i64,
    start: DateTime<Local>,
    paths: &format::session::SessionPaths,
    compressed: bool,
    password: Option<&str>,
    exit_code: Option<i32>,
) -> io::Result<()> {
    let boundary = format::boundary::Parent::open(&paths.rec)?;
    let paths = format::session::SessionPaths {
        rec: boundary.path(),
        raw_cast: format::session::raw_cast_path(&boundary.path()),
    };
    let raw = format::boundary::read(&paths.raw_cast, format::MAX_INPUT)?;
    let packed =
        format::compress::pack_bytes(&raw, compressed, password).map_err(io::Error::other)?;
    format::archive::create(&paths.rec, "cast", &packed)?;
    std::fs::remove_file(&paths.raw_cast)?;
    let cast_size = std::fs::metadata(&paths.rec)?.len();
    let end = format::session::now();
    let duration = (end - start).num_seconds().max(0);
    format::index::finalize_session(
        conn,
        session_id,
        &format::session::iso_seconds(end),
        duration,
        None,
        cast_size as i64,
        exit_code.map(i64::from),
    )
    .map_err(io::Error::other)
}

/// Writes what still comes after the end of a recording: when KorTerm exits, the tap stays on a
/// session whose program may just have exited, and the reader may still be handing over its last
/// output. Returns at once when the tap is gone, which is the usual case.
fn drain<W: Write>(cast: &mut Cast<W>, rx: &Receiver<Message>, queue: &Queue) {
    let deadline = Instant::now() + DRAIN_LIMIT;
    while Instant::now() < deadline {
        match rx.recv_timeout(DRAIN_QUIET) {
            Ok(Message::Output(at, bytes)) => {
                queue.bytes.fetch_sub(bytes.len(), Ordering::Relaxed);
                if cast.output(at, &bytes).is_err() {
                    return;
                }
            }
            Ok(Message::Resize(at, size)) => {
                if cast.resize(at, size).is_err() {
                    return;
                }
            }
            Ok(Message::Start(..) | Message::End(_)) => {}
            Err(_) => return,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Osc133State {
    Ground,
    Prefix,
    Osc,
    OscEsc,
}

/// Removes OSC 133 from recorded bytes without changing the bytes sent to the terminal.
/// A possible prefix stays pending between reads. Other OSC sequences remain byte-exact.
struct Osc133Filter {
    state: Osc133State,
    pending: Vec<u8>,
}

impl Default for Osc133Filter {
    fn default() -> Self {
        Self {
            state: Osc133State::Ground,
            pending: Vec::new(),
        }
    }
}

impl Osc133Filter {
    const PREFIX: &'static [u8] = b"\x1b]133;";

    fn filter(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            match self.state {
                Osc133State::Ground => {
                    if byte == 0x1b {
                        self.pending.push(byte);
                        self.state = Osc133State::Prefix;
                    } else {
                        output.push(byte);
                    }
                }
                Osc133State::Prefix => {
                    if byte == 0x1b {
                        // A new ESC restarts recognition. The old candidate is ordinary output.
                        output.append(&mut self.pending);
                        self.pending.push(byte);
                        continue;
                    }
                    self.pending.push(byte);
                    if self.pending == Self::PREFIX {
                        self.pending.clear();
                        self.state = Osc133State::Osc;
                    } else if !Self::PREFIX.starts_with(&self.pending) {
                        output.append(&mut self.pending);
                        self.state = Osc133State::Ground;
                    }
                }
                Osc133State::Osc => match byte {
                    0x07 | 0x18 | 0x1a => self.state = Osc133State::Ground,
                    0x1b => self.state = Osc133State::OscEsc,
                    _ => {}
                },
                Osc133State::OscEsc => match byte {
                    b'\\' | 0x07 | 0x18 | 0x1a => self.state = Osc133State::Ground,
                    0x1b => self.state = Osc133State::OscEsc,
                    _ => {
                        // VTE terminates OSC on ESC even when the next byte is not '\'.
                        // Reconsider that ESC and this byte as a new sequence.
                        self.pending.push(0x1b);
                        self.pending.push(byte);
                        if Self::PREFIX.starts_with(&self.pending) {
                            self.state = Osc133State::Prefix;
                        } else {
                            output.append(&mut self.pending);
                            self.state = Osc133State::Ground;
                        }
                    }
                },
            }
        }
        output
    }

    /// Releases an incomplete non-OSC-133 prefix. A confirmed, unterminated OSC 133 stays hidden.
    fn finish(&mut self) -> Vec<u8> {
        if self.state == Osc133State::Prefix {
            self.state = Osc133State::Ground;
            std::mem::take(&mut self.pending)
        } else {
            Vec::new()
        }
    }
}

/// Writes one recording as asciicast v2: a header line, then one JSON array per event, each
/// line flushed at once so `korec grep` sees it while the pane is still recorded.
struct Cast<W: Write> {
    out: W,
    /// When the recording started; the times of the events count from it. `None` until the
    /// header is written.
    origin: Option<Instant>,
    osc133: Osc133Filter,
    utf8: Utf8Decoder,
    size: Option<TermSize>,
    /// Bytes written so far. Events stop at `CAST_LIMIT`, so the file can still be packed.
    written: u64,
    truncated: bool,
}

/// The largest raw cast. It stays below the limit that packing accepts, with room for the
/// header and the exit line.
const CAST_LIMIT: u64 = format::MAX_INPUT - 4096;

impl<W: Write> Cast<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            origin: None,
            osc133: Osc133Filter::default(),
            utf8: Utf8Decoder::default(),
            size: None,
            written: 0,
            truncated: false,
        }
    }

    /// The writer underneath, so its own `flush` (a `BufWriter`'s, in particular) can be
    /// called, and any error from it seen — dropping it the ordinary way flushes it too, but
    /// silently discards a failure.
    fn into_inner(self) -> W {
        self.out
    }

    /// The header, and the screen as it was when recording started as the first frame, so a
    /// recording begun in the middle of a session does not play from an empty screen.
    fn start(&mut self, at: Instant, screen: &Screen) -> io::Result<()> {
        if self.origin.is_some() {
            return Ok(());
        }
        let header = format!(
            "{{\"version\": 2, \"width\": {}, \"height\": {}}}\n",
            screen.size.columns, screen.size.lines
        );
        self.written += header.len() as u64;
        self.out.write_all(header.as_bytes())?;
        self.origin = Some(at);
        self.size = Some(screen.size);
        match first_frame(screen) {
            Some(frame) => self.event(at, "o", &frame),
            None => self.out.flush(),
        }
    }

    fn output(&mut self, at: Instant, bytes: &[u8]) -> io::Result<()> {
        let filtered = self.osc133.filter(bytes);
        self.output_filtered(at, &filtered)
    }

    fn finish_output(&mut self, at: Instant) -> io::Result<()> {
        let tail = self.osc133.finish();
        self.output_filtered(at, &tail)
    }

    fn output_filtered(&mut self, at: Instant, bytes: &[u8]) -> io::Result<()> {
        let text = self.utf8.decode(bytes);
        if text.is_empty() {
            return Ok(());
        }
        self.event(at, "o", &text)
    }

    /// A resize event, only when the size really changed: KorTerm resizes its panes far more
    /// often than their size changes.
    fn resize(&mut self, at: Instant, size: TermSize) -> io::Result<()> {
        if self.size == Some(size) {
            return Ok(());
        }
        self.size = Some(size);
        self.event(at, "r", &format!("{}x{}", size.columns, size.lines))
    }

    /// The last line: the exit code of the pane's program, which `korec ingest` stores.
    fn exit(&mut self, code: Option<i32>) -> io::Result<()> {
        if let (Some(code), Some(_)) = (code, self.origin) {
            writeln!(self.out, "{{\"exit\": {code}}}")?;
        }
        self.out.flush()
    }

    fn event(&mut self, at: Instant, kind: &str, data: &str) -> io::Result<()> {
        let Some(origin) = self.origin else {
            return Ok(());
        };
        let time = at.saturating_duration_since(origin).as_secs_f64();
        let line = format!("[{time:.6}, \"{kind}\", {}]\n", json_string(data));
        if self.written + line.len() as u64 > CAST_LIMIT {
            // Keep what is recorded: a file over the limit could never be packed.
            self.truncated = true;
            return Ok(());
        }
        self.written += line.len() as u64;
        self.out.write_all(line.as_bytes())?;
        self.out.flush()
    }
}

/// Prefer the styled snapshot, including blank screens with drawing state.
/// Legacy text-only screens retain their original rendering.
fn first_frame(screen: &Screen) -> Option<String> {
    if let Some(ansi) = &screen.ansi {
        return Some(ansi.clone());
    }
    let used = screen.lines.iter().rposition(|line| !line.is_empty())?;
    let mut frame = String::from("\x1b[2J\x1b[H");
    frame.push_str(&screen.lines[..=used].join("\r\n"));
    frame.push_str(&format!(
        "\x1b[{};{}H",
        screen.cursor.0 + 1,
        screen.cursor.1 + 1
    ));
    Some(frame)
}

/// `text` as a JSON string literal.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04x}", u32::from(c)))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Turns the PTY's bytes into text a chunk at a time. A character split between two reads is
/// held back until its last byte arrives; bytes that are not UTF-8 become U+FFFD, as a terminal
/// shows them.
#[derive(Default)]
struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(err) => {
                    let (valid, after) = rest.split_at(err.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    match err.error_len() {
                        Some(bad) => {
                            text.push(char::REPLACEMENT_CHARACTER);
                            rest = &after[bad..];
                        }
                        // The end of the chunk is the start of a character.
                        None => {
                            rest = after;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(lines: &[&str], cursor: (usize, usize)) -> Screen {
        Screen {
            size: TermSize::new(80, 24),
            lines: lines.iter().map(|line| line.to_string()).collect(),
            cursor,
            ansi: None,
        }
    }

    fn written(cast: Cast<Vec<u8>>) -> String {
        String::from_utf8(cast.out).unwrap()
    }

    #[test]
    fn first_frame_prefers_ansi_even_for_blank_text() {
        let mut screen = screen(&[""], (0, 0));
        screen.ansi = Some("\x1b[32;44m\x1b[?25l".to_string());
        assert_eq!(first_frame(&screen), screen.ansi);
        let mut cast = Cast::new(Vec::new());
        cast.start(Instant::now(), &screen).unwrap();
        let text = written(cast);
        let event: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
        assert_eq!(event[2], screen.ansi.unwrap());
    }

    #[test]
    fn partial_delete_keeps_the_row_and_can_be_retried() {
        let _sb = Sandbox::new("partial-delete");
        let recorder = Recorder::start("host", "partial").unwrap();
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(10)));
        let row = sessions().remove(0);
        let raw = format::session::raw_cast_path(&row.path);
        std::fs::create_dir(&raw).unwrap();
        assert!(delete_session(&row, true).is_err());
        assert!(!row.path.exists());
        assert!(sessions().iter().any(|s| s.id == row.id));
        std::fs::remove_dir(raw).unwrap();
        delete_session(&row, true).unwrap();
        assert!(sessions().is_empty());
    }

    #[test]
    fn json_strings_escape_quotes_backslashes_and_control_characters() {
        assert_eq!(json_string("plain"), "\"plain\"");
        assert_eq!(json_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(json_string("\r\n\t"), "\"\\r\\n\\t\"");
        assert_eq!(json_string("\x1b[0m\x7f"), "\"\\u001b[0m\\u007f\"");
        assert_eq!(json_string("привет 🙂"), "\"привет 🙂\"");
    }

    #[test]
    fn a_character_split_between_reads_is_kept_whole() {
        let mut decoder = Utf8Decoder::default();
        let bytes = "ж🙂".as_bytes();
        assert_eq!(decoder.decode(&bytes[..1]), "");
        assert_eq!(decoder.decode(&bytes[1..3]), "ж");
        assert_eq!(decoder.decode(&bytes[3..]), "🙂");
    }

    #[test]
    fn bytes_that_are_not_utf8_become_replacement_characters() {
        let mut decoder = Utf8Decoder::default();
        assert_eq!(decoder.decode(b"a\xffb\xc3"), "a\u{fffd}b");
        assert_eq!(decoder.decode(b"("), "\u{fffd}(");
    }

    #[test]
    fn osc_133_is_removed_at_every_split_without_losing_other_output() {
        let input = b"before\x1b[31mred\x1b[0m\x1b]133;Q;0;nonce;1;token\x07\
                      middle\x1b]133;B;token\x1b\\after\x1b]0;title\x07!";
        let expected = b"before\x1b[31mred\x1b[0mmiddleafter\x1b]0;title\x07!";
        for split in 0..=input.len() {
            let mut filter = Osc133Filter::default();
            let mut output = filter.filter(&input[..split]);
            output.extend(filter.filter(&input[split..]));
            output.extend(filter.finish());
            assert_eq!(output, expected, "split at {split}");
        }

        let mut filter = Osc133Filter::default();
        let mut output = Vec::new();
        for byte in input {
            output.extend(filter.filter(&[*byte]));
        }
        output.extend(filter.finish());
        assert_eq!(output, expected);
    }

    #[test]
    fn osc_133_filter_finishes_only_unconfirmed_prefixes() {
        let mut incomplete = Osc133Filter::default();
        assert_eq!(incomplete.filter(b"text\x1b]133;A;nonce"), b"text");
        assert!(incomplete.finish().is_empty());

        let mut ordinary = Osc133Filter::default();
        assert_eq!(ordinary.filter(b"text\x1b]13"), b"text");
        assert_eq!(ordinary.finish(), b"\x1b]13");
    }

    #[test]
    fn osc_133_ends_on_esc_before_another_sequence() {
        let mut filter = Osc133Filter::default();
        let mut output = filter.filter(b"\x1b]133;A\x1b[31mred");
        output.extend(filter.finish());
        assert_eq!(output, b"\x1b[31mred");

        let mut split = Osc133Filter::default();
        let mut output = split.filter(b"\x1b]133;A\x1b");
        output.extend(split.filter(b"[31mred"));
        output.extend(split.finish());
        assert_eq!(output, b"\x1b[31mred");
    }

    #[test]
    fn cast_writes_filtered_output() {
        let start = Instant::now();
        let mut cast = Cast::new(Vec::new());
        cast.start(start, &screen(&[], (0, 0))).unwrap();
        cast.output(start, b"left\x1b]133;A;token\x07").unwrap();
        cast.output(start, b"right\x1b]133;Q;0;nonce;1;token\x1b\\")
            .unwrap();
        cast.finish_output(start).unwrap();
        let text = written(cast);
        // Each `output` call writes its own cast event, so the two chunks stay separate lines.
        assert!(text.contains("left"));
        assert!(text.contains("right"));
        assert!(!text.contains("133;"));
        assert!(!text.contains("nonce"));
        assert!(!text.contains("token"));
    }

    #[test]
    fn the_recording_starts_with_a_header_and_the_screen() {
        let start = Instant::now();
        let mut cast = Cast::new(Vec::new());
        cast.start(start, &screen(&["$ ls", "a  b", "$", ""], (2, 2)))
            .unwrap();
        cast.output(start + Duration::from_millis(1500), b"x\r\n")
            .unwrap();
        let text = written(cast);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], r#"{"version": 2, "width": 80, "height": 24}"#);
        assert_eq!(
            lines[1],
            r#"[0.000000, "o", "\u001b[2J\u001b[H$ ls\r\na  b\r\n$\u001b[3;3H"]"#
        );
        assert_eq!(lines[2], r#"[1.500000, "o", "x\r\n"]"#);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn a_blank_screen_gives_no_first_frame() {
        let mut cast = Cast::new(Vec::new());
        cast.start(Instant::now(), &screen(&["", ""], (0, 0)))
            .unwrap();
        assert_eq!(written(cast).lines().count(), 1);
    }

    #[test]
    fn a_cast_stops_before_the_size_limit_and_stays_valid() {
        let mut cast = Cast::new(Vec::new());
        let now = Instant::now();
        cast.start(now, &screen(&["x"], (0, 0))).unwrap();
        let chunk = vec![b'a'; 1 << 20];
        for _ in 0..70 {
            cast.output(now, &chunk).unwrap();
        }
        assert!(cast.truncated);
        assert!(cast.written <= CAST_LIMIT);
        assert!((cast.into_inner().len() as u64) < format::MAX_INPUT);
    }

    #[test]
    fn only_real_size_changes_are_recorded() {
        let start = Instant::now();
        let mut cast = Cast::new(Vec::new());
        cast.start(start, &screen(&[], (0, 0))).unwrap();
        cast.resize(start, TermSize::new(80, 24)).unwrap();
        cast.resize(start + Duration::from_secs(1), TermSize::new(100, 30))
            .unwrap();
        cast.resize(start + Duration::from_secs(2), TermSize::new(100, 30))
            .unwrap();
        let text = written(cast);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1..], [r#"[1.000000, "r", "100x30"]"#]);
    }

    #[test]
    fn the_exit_code_ends_the_recording() {
        let mut cast = Cast::new(Vec::new());
        let now = Instant::now();
        cast.start(now, &screen(&[], (0, 0))).unwrap();
        cast.output(now, b"tail\x1b]13").unwrap();
        cast.finish_output(now).unwrap();
        cast.exit(Some(3)).unwrap();
        cast.exit(None).unwrap();
        let text = written(cast);
        assert!(text.contains(r#""tail""#));
        assert!(text.contains(r#""\u001b]13""#));
        assert_eq!(text.lines().last(), Some(r#"{"exit": 3}"#));
    }

    #[test]
    fn nothing_is_written_before_the_start() {
        let mut cast = Cast::new(Vec::new());
        cast.output(Instant::now(), b"early").unwrap();
        cast.exit(Some(0)).unwrap();
        assert_eq!(written(cast), "");
    }

    #[test]
    fn labels_are_the_host_of_the_destination() {
        assert_eq!(
            label_for(Some("ivan@build.example.com")),
            "build.example.com"
        );
        assert_eq!(label_for(Some("router")), "router");
        assert_eq!(label_for(Some("")), "korterm");
        assert_eq!(label_for(None), "korterm");
    }

    #[test]
    fn tty_names_differ() {
        assert_ne!(next_tty_name(), next_tty_name());
        assert!(next_tty_name().starts_with(&format!("korterm_{}_", std::process::id())));
    }

    use format::test_support::Sandbox;

    fn eventually(check: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        check()
    }

    /// Every recorded session in the sandbox's index, newest first.
    fn sessions() -> Vec<Session> {
        let conn = format::index::connect().unwrap();
        format::index::list_sessions(&conn).unwrap()
    }

    #[test]
    fn colored_live_snapshot_survives_encrypted_archive_and_replay() {
        let sb = Sandbox::new("colored-snapshot-e2e");
        format::config::make_private_dirs(&format::config::config_dir()).unwrap();
        std::fs::write(
            format::config::config_file(),
            r#"{"encryption":{"enabled":true},"compression":{"enabled":true}}"#,
        )
        .unwrap();
        // SAFETY: `Sandbox` holds the environment lock and restores the variable on drop.
        unsafe { std::env::set_var("KORTERM_RECORDINGS_PASSWORD", "snapshot-test-secret") };
        let size = TermSize::new(16, 4);
        let session = korterm_core::Session::spawn(korterm_core::SessionOptions {
            shell: Some((
                "/bin/sh".into(),
                vec![
                    "-c".into(),
                    "stty -echo; printf '\\033[31;44;1mA\\033[0m \\033[38;2;1;2;3mB'; exec cat"
                        .into(),
                ],
            )),
            size: Some(size),
            ..Default::default()
        })
        .unwrap();
        assert!(eventually(|| session.with_term(|term| {
            term.grid().display_iter().any(|cell| cell.c == 'B')
        })));
        let expected = session.with_term(|term| {
            term.grid()
                .display_iter()
                .map(|cell| (cell.point, cell.c, cell.fg, cell.bg, cell.flags))
                .collect::<Vec<_>>()
        });
        let recorder = Recorder::start("snapshot-host", "snapshot-tty").unwrap();
        session.set_output_tap(Some(recorder.tap()));
        session.set_output_tap(None);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(10)));
        let rows = sessions();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].path.starts_with(&sb.dir));
        assert!(rows[0].encrypted && rows[0].compressed);
        let cast = read_session_output(&rows[0], Some("snapshot-test-secret")).unwrap();
        let mut output = Vec::new();
        for line in std::str::from_utf8(&cast).unwrap().lines().skip(1) {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            if event.get(1).and_then(|v| v.as_str()) == Some("o") {
                output.extend_from_slice(event[2].as_str().unwrap().as_bytes());
            }
        }
        assert!(!output.is_empty());
        let replay = korterm_core::Session::replay(
            korterm_core::SessionOptions {
                size: Some(size),
                ..Default::default()
            },
            output,
        )
        .unwrap();
        let actual = replay.with_term(|term| {
            term.grid()
                .display_iter()
                .map(|cell| (cell.point, cell.c, cell.fg, cell.bg, cell.flags))
                .collect::<Vec<_>>()
        });
        assert_eq!(actual, expected);
        delete_session(&rows[0], false).unwrap();
        assert!(sessions().is_empty());
    }

    #[test]
    fn a_recording_is_packed_and_indexed_with_the_exit_code() {
        let _sb = Sandbox::new("feed");
        let mut recorder = Recorder::start("host", "korterm_1_1").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&["$"], (0, 2)));
        tap.output("ok ж\r\n".as_bytes());
        tap.resize(TermSize::new(90, 20));
        recorder.set_exit_code(7);
        drop(tap);
        drop(recorder);

        assert!(wait_for_writers(Duration::from_secs(20)));
        let rows = sessions();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.remote_host.as_deref(), Some("host"));
        assert_eq!(row.tty.as_deref(), Some("korterm_1_1"));
        assert_eq!(row.exit_code, Some(7));
        assert!(row.end_time.is_some());
        assert!(!row.encrypted && row.compressed);
        assert!(row.path.exists());
        assert!(!format::session::raw_cast_path(&row.path).exists());

        let packed = format::archive::read_member(&row.path, "cast")
            .unwrap()
            .unwrap();
        let raw = format::compress::unpack_bytes(&packed, true, None).unwrap();
        let text = String::from_utf8(raw).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], r#"{"version": 2, "width": 80, "height": 24}"#);
        assert!(lines[2].ends_with(r#", "o", "ok ж\r\n"]"#), "{}", lines[2]);
        assert!(lines[3].ends_with(r#", "r", "90x20"]"#), "{}", lines[3]);
        assert_eq!(lines[4], r#"{"exit": 7}"#);
    }

    #[test]
    fn output_that_follows_the_end_while_the_tap_is_set_is_kept() {
        let _sb = Sandbox::new("drain");
        let mut recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        recorder.set_exit_code(1);
        drop(recorder);
        tap.output(b"drained\r\n");
        drop(tap);
        assert!(wait_for_writers(Duration::from_secs(20)));
        let row = &sessions()[0];
        let packed = format::archive::read_member(&row.path, "cast")
            .unwrap()
            .unwrap();
        let raw = format::compress::unpack_bytes(&packed, true, None).unwrap();
        assert!(String::from_utf8(raw).unwrap().contains("drained"));
    }

    #[test]
    fn encryption_without_a_password_fails_to_start() {
        let sb = Sandbox::new("no-password");
        format::config::make_private_dirs(&format::config::config_dir()).unwrap();
        std::fs::write(
            format::config::config_file(),
            r#"{"encryption": {"enabled": true}}"#,
        )
        .unwrap();
        let err = Recorder::start("host", "t")
            .err()
            .expect("missing password");
        assert!(err
            .get_ref()
            .and_then(|e| e.downcast_ref::<MissingRecordingPasswordError>())
            .is_some());
        assert!(sessions().is_empty());
        drop(sb);
    }

    #[test]
    fn start_with_password_uses_keyring_fallback_and_prefers_env_var() {
        let _sb = Sandbox::new("start-with-pw");
        format::config::make_private_dirs(&format::config::config_dir()).unwrap();
        std::fs::write(
            format::config::config_file(),
            r#"{"encryption": {"enabled": true}}"#,
        )
        .unwrap();

        let recorder = Recorder::start_with_password(
            "host",
            "t1",
            Some(zeroize::Zeroizing::new("keyring-secret".to_string())),
        )
        .unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        tap.output(b"from-keyring\r\n");
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));

        let row = &sessions()[0];
        assert!(row.encrypted);
        assert!(
            String::from_utf8(read_session_output(row, Some("keyring-secret")).unwrap())
                .unwrap()
                .contains("from-keyring")
        );

        // When env var is set, it overrides the caller-supplied password.
        // SAFETY: `Sandbox` holds the environment lock and restores the variable on drop.
        unsafe { std::env::set_var("KORTERM_RECORDINGS_PASSWORD", "env-override-secret") };
        let recorder = Recorder::start_with_password(
            "host",
            "t2",
            Some(zeroize::Zeroizing::new("keyring-secret".to_string())),
        )
        .unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        tap.output(b"from-env\r\n");
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));

        let row = &sessions()[0];
        assert!(read_session_output(row, Some("keyring-secret")).is_err());
        assert!(
            String::from_utf8(read_session_output(row, Some("env-override-secret")).unwrap())
                .unwrap()
                .contains("from-env")
        );
    }

    #[test]
    fn start_with_password_still_refuses_legacy_plaintext_config() {
        let sb = Sandbox::new("legacy-still-fails");
        format::config::make_private_dirs(&format::config::config_dir()).unwrap();
        std::fs::write(
            format::config::config_file(),
            r#"{"encryption": {"enabled": true, "password": "legacy-plaintext"}}"#,
        )
        .unwrap();
        let err = Recorder::start_with_password(
            "host",
            "t",
            Some(zeroize::Zeroizing::new("keyring-secret".to_string())),
        )
        .err()
        .expect("legacy config must fail closed");
        assert!(matches!(
            err.get_ref()
                .and_then(|e| e.downcast_ref::<RecordingConfigError>()),
            Some(RecordingConfigError::PlaintextPasswordForbidden { .. })
        ));
        assert_eq!(std::fs::read_dir(&sb.dir).unwrap().count(), 0);
        assert!(sessions().is_empty());
    }

    #[test]
    fn a_failure_after_the_index_row_is_inserted_does_not_leave_it_behind() {
        let _sb = Sandbox::new("raw-file-fails");
        // Pre-create the raw cast file for the current second (and a few seconds ahead in case
        // the clock ticks before `Recorder::start` runs). `new_session_paths` still succeeds and
        // inserts the index row, then `create_private_new` fails with EEXIST even when tests run
        // as root.
        let now = format::session::now();
        let pid = std::process::id();
        for offset in 0..=5 {
            let at = now + chrono::Duration::seconds(offset);
            let paths = format::session::new_session_paths("host", "t", pid, at).unwrap();
            std::fs::write(&paths.raw_cast, b"").unwrap();
        }

        let Err(err) = Recorder::start("host", "t") else {
            panic!("expected Recorder::start to fail when raw cast already exists");
        };
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(sessions().is_empty());
    }

    #[test]
    fn an_encrypted_recording_round_trips_with_the_environment_password() {
        let _sb = Sandbox::new("encrypted");
        format::config::make_private_dirs(&format::config::config_dir()).unwrap();
        std::fs::write(
            format::config::config_file(),
            r#"{"encryption": {"enabled": true}}"#,
        )
        .unwrap();
        // SAFETY: `Sandbox` holds the environment lock and restores the variable on drop.
        unsafe { std::env::set_var("KORTERM_RECORDINGS_PASSWORD", "hunter2") };
        let recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        tap.output(b"a secret\r\n");
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));

        let row = &sessions()[0];
        assert!(row.encrypted);
        let packed = format::archive::read_member(&row.path, "cast")
            .unwrap()
            .unwrap();
        assert!(!packed.windows(b"a secret".len()).any(|w| w == b"a secret"));
        let raw = format::compress::unpack_bytes(&packed, true, Some("hunter2")).unwrap();
        assert!(String::from_utf8(raw).unwrap().contains("a secret"));
    }

    #[test]
    fn a_missing_raw_file_at_the_end_does_not_falsely_finalize_the_session() {
        let _sb = Sandbox::new("missing-raw");
        let mut recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        // The raw file this pane was writing to is gone before the recording ends: finalize's
        // own read of it fails, and the session's row must stay pending, not wrongly marked as
        // done, like a korecord session `korec repair` has not gotten to yet.
        let row = &sessions()[0];
        std::fs::remove_file(format::session::raw_cast_path(&row.path)).unwrap();
        recorder.set_exit_code(0);
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));
        assert_eq!(sessions()[0].end_time, None);
    }

    #[test]
    fn output_faster_than_it_can_be_written_stops_the_recording() {
        let _sb = Sandbox::new("overflow");
        let recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        let chunk = vec![b'y'; 1 << 20];
        for _ in 0..(MAX_QUEUED >> 20) + 8 {
            tap.output(&chunk);
        }
        assert!(recorder.queue.overflowed.load(Ordering::Relaxed));
        assert!(recorder.queue.bytes.load(Ordering::Relaxed) <= MAX_QUEUED);
        assert!(eventually(|| recorder
            .failure()
            .is_some_and(|why| why.contains("faster"))));
    }

    #[test]
    fn read_session_output_returns_what_was_recorded() {
        let _sb = Sandbox::new("read-output");
        let recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        tap.output(b"readable output\r\n");
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));

        let row = &sessions()[0];
        let out = read_session_output(row, None).unwrap();
        assert!(String::from_utf8(out).unwrap().contains("readable output"));
    }

    #[test]
    fn read_session_output_needs_the_right_password() {
        let _sb = Sandbox::new("read-output-enc");
        format::config::make_private_dirs(&format::config::config_dir()).unwrap();
        std::fs::write(
            format::config::config_file(),
            r#"{"encryption": {"enabled": true}}"#,
        )
        .unwrap();
        // SAFETY: `Sandbox` holds the environment lock and restores the variable on drop.
        unsafe { std::env::set_var("KORTERM_RECORDINGS_PASSWORD", "hunter2") };
        let recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        tap.output(b"shh\r\n");
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));

        let row = &sessions()[0];
        assert!(read_session_output(row, None).is_err());
        assert!(read_session_output(row, Some("wrong")).is_err());
        let out = read_session_output(row, Some("hunter2")).unwrap();
        assert!(String::from_utf8(out).unwrap().contains("shh"));
    }

    #[test]
    fn delete_session_removes_the_files_and_the_row() {
        let _sb = Sandbox::new("delete");
        let recorder = Recorder::start("host", "t").unwrap();
        let mut tap = recorder.tap();
        tap.start(screen(&[], (0, 0)));
        drop(tap);
        drop(recorder);
        assert!(wait_for_writers(Duration::from_secs(20)));

        let row = sessions().remove(0);
        assert!(row.path.exists());
        delete_session(&row, false).unwrap();
        assert!(!row.path.exists());
        assert!(sessions().is_empty());
    }

    #[test]
    fn delete_session_refuses_a_session_still_being_recorded() {
        let _sb = Sandbox::new("delete-live");
        let recorder = Recorder::start("host", "t").unwrap();
        let tap = recorder.tap();
        let row = sessions().remove(0);
        assert!(delete_session(&row, false).is_err());
        assert!(row.path.exists() || format::session::raw_cast_path(&row.path).exists());
        drop(tap);
        drop(recorder);
    }

    /// A row whose own `path` points outside the data directory — a poisoned `index.db` row,
    /// shared with another machine, say — must not be read or deleted just because it says so.
    #[test]
    fn a_session_whose_path_escapes_the_data_dir_is_refused() {
        let _sb = Sandbox::new("escapes");
        let outside = std::env::temp_dir().join(format!(
            "korterm-record-escapes-target-{}",
            std::process::id()
        ));
        std::fs::write(&outside, b"not a recording").unwrap();
        let poisoned = Session {
            id: 1,
            start_time: "2026-01-01T00:00:00+00:00".to_string(),
            end_time: Some("2026-01-01T00:00:01+00:00".to_string()),
            duration_sec: Some(1),
            duration_effective_sec: None,
            local_host: None,
            remote_host: Some("host".to_string()),
            tty: None,
            path: outside.clone(),
            cast_size: Some(16),
            exit_code: Some(0),
            pid: None,
            encrypted: false,
            compressed: true,
        };

        assert!(read_session_output(&poisoned, None).is_err());
        assert!(delete_session(&poisoned, true).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"not a recording");
        let _ = std::fs::remove_file(&outside);
    }
}
