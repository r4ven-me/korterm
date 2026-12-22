//! Where a session's files live, and finishing off the ones a crash left behind — matches
//! korecord's own `recorder.py`: `sanitize`, `local_host`, the `<data-dir>/<label>/<year>/
//! <month>/<day>/<timestamp>_<tty>_<pid>.rec` layout, and `repair()`.

use std::path::PathBuf;

use chrono::{DateTime, Local};
use rusqlite::Connection;

use super::{archive, compress, config, index};

/// Keeps only what is safe in a path component: letters, digits, `.`, `_`, `-`; anything else
/// becomes `_`. A label or tty made only of dots (`"."`, `".."`) would otherwise be a path
/// component that escapes the data directory, so that becomes `"unknown"` instead — but a dot
/// anywhere else in an otherwise-fine name is kept as it is, exactly as korecord's own
/// `sanitize()` does.
pub fn sanitize(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.trim_matches('.').is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

/// This machine's name, as the index stores it for each session — `gethostname(2)` directly,
/// the same thing korecord's own `local_host()` gets from shelling out to the `hostname`
/// command. Empty if it cannot be read.
pub fn local_host() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is a valid, large enough buffer for the call to write into.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) == 0 };
    if !ok {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// Where a new session's files go: the `.rec` archive (not yet written) and, next to it, the
/// plain file its output is written to while recording (`raw_cast_path` in korecord).
pub struct SessionPaths {
    pub rec: PathBuf,
    pub raw_cast: PathBuf,
}

/// `raw_cast_path`: the plain file a recording's output goes to while it runs, kept (and read
/// live, by `korec grep`/`cat`, or korterm's own recordings browser) until the session ends and
/// it is packed into `rec`'s `"cast"` member.
pub fn raw_cast_path(rec: &std::path::Path) -> PathBuf {
    rec.with_extension("cast")
}

/// Whether `path` is inside the data directory. `index.db` can be on a synced or shared data
/// directory (that is the whole reason a session records `local_host`); a `path` column there
/// is not otherwise checked before this acts on it — reading, packing, or deleting a file
/// outside the data directory just because a row says to is refused instead.
///
/// `Path::starts_with` alone is not enough: it compares components lexically, so
/// `<data-dir>/../elsewhere` already "starts with" `<data-dir>` even though resolving it (as
/// the kernel does, the moment anything actually opens the path) leaves the data directory
/// entirely. A `..` component anywhere is refused outright — a path this crate builds itself
/// never has one.
pub fn path_in_data_dir(path: &std::path::Path) -> bool {
    use std::path::Component;
    if path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    path.starts_with(config::data_dir()) && super::boundary::Parent::open(path).is_ok()
}

/// Builds the paths a new recording's files go to, and makes the directories for them —
/// `<data-dir>/<label>/<year>/<month>/<day>/<start>_<tty>_<pid>.rec`, sanitizing `label` and
/// `tty` first.
pub fn new_session_paths(
    label: &str,
    tty: &str,
    pid: u32,
    start: DateTime<Local>,
) -> std::io::Result<SessionPaths> {
    let label = sanitize(label);
    let tty = sanitize(tty);
    let root = config::data_dir()
        .join(&label)
        .join(start.format("%Y").to_string())
        .join(start.format("%m").to_string())
        .join(start.format("%d").to_string());
    config::make_private_dirs(&root)?;
    let base = format!("{}_{tty}_{pid}", start.format("%Y-%m-%d_%H%M%S"));
    let rec = root.join(format!("{base}.rec"));
    Ok(SessionPaths {
        raw_cast: raw_cast_path(&rec),
        rec,
    })
}

/// `start_time`/`end_time`, in the same format korecord's own `datetime.isoformat(timespec=
/// "seconds")` writes: e.g. `2026-01-01T10:00:00+03:00`.
pub fn iso_seconds(at: DateTime<Local>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Files `repair()` renamed a raw `.cast` to while packing it (`repair_claims` in korecord):
/// `<name>.repair.<pid>`. Normally gone again within moments; one whose repair died stays until
/// the next `repair()` takes it over.
fn repair_claims(raw: &std::path::Path) -> Vec<PathBuf> {
    let Some(parent) = raw.parent() else {
        return Vec::new();
    };
    let Some(name) = raw.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let prefix = format!("{name}.repair.");
    let mut claims: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|n| n.to_string_lossy().starts_with(&prefix))
                .unwrap_or(false)
        })
        .collect();
    claims.sort();
    claims
}

fn claim_pid(claim: &std::path::Path) -> Option<i64> {
    claim
        .file_name()?
        .to_str()?
        .rsplit('.')
        .next()?
        .parse()
        .ok()
}

fn finalize_at(
    conn: &Connection,
    session: &index::Session,
    end: DateTime<Local>,
    cast_size: i64,
) -> rusqlite::Result<()> {
    let start: DateTime<Local> = session.start_time.parse().unwrap_or_else(|_| Local::now());
    let duration = (end - start).num_seconds().max(0);
    index::finalize_session(
        conn,
        session.id,
        &iso_seconds(end),
        duration,
        None,
        cast_size,
        None,
    )
}

fn mtime_of(path: &std::path::Path) -> DateTime<Local> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| DateTime::<Local>::from(t).into())
        .unwrap_or_else(Local::now)
}

/// Finishes one session whose recorder died (see [`repair`]): what was done, or `None` if there
/// was nothing to do. Mirrors korecord's own `_repair_session`.
fn repair_session(
    conn: &Connection,
    session: &index::Session,
    password: Option<&str>,
    host: &str,
) -> std::io::Result<Option<String>> {
    // Its pid means nothing if it was recorded on another machine sharing this data dir.
    if !host.is_empty() {
        if let Some(local) = &session.local_host {
            if local != host {
                return Ok(None);
            }
        }
    }
    if session.path.extension().and_then(|e| e.to_str()) != Some("rec") {
        return Ok(None);
    }
    // A row's `path` is only ever trusted this far, for a session recorded on this machine: a
    // shared `index.db` is itself part of the threat model this format defends against (see
    // the module doc of `crypto.rs`), and nothing else checks this before acting on it.
    if !path_in_data_dir(&session.path) {
        return Ok(None);
    }
    let boundary = super::boundary::Parent::open(&session.path)?;
    let mut anchored_session = session.clone();
    anchored_session.path = boundary.path();
    let session = &anchored_session;
    let password = if session.encrypted { password } else { None };
    let raw = raw_cast_path(&session.path);
    let claims = repair_claims(&raw);
    if claims
        .iter()
        .any(|claim| claim_pid(claim).is_some_and(super::pid_alive))
    {
        return Ok(None); // another repair is working on it right now
    }

    if session.path.exists() {
        if session.encrypted && password.is_none() {
            // The archive cannot be checked without the password, so the plain file stays
            // until a later start that has it. This is not an error that stops other repairs.
            return Ok(Some(format!(
                "session {}: needs the recording password to finish repair",
                session.id
            )));
        }
        let packed = archive::read_member(&session.path, "cast")?
            .ok_or_else(|| std::io::Error::other("missing cast"))?;
        let verified = compress::unpack_bytes(&packed, session.compressed, password)
            .map_err(std::io::Error::other)?;
        for source in std::iter::once(&raw).chain(claims.iter()) {
            if source.exists() && super::boundary::read(source, super::MAX_INPUT)? != verified {
                return Err(std::io::Error::other(
                    "existing archive does not match repair source",
                ));
            }
        }
        // Killed between packing the archive (written atomically, so it is complete) and
        // removing the plain file.
        match std::fs::remove_file(&raw) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        for claim in &claims {
            std::fs::remove_file(claim)?;
        }
        let size = std::fs::metadata(&session.path)
            .map(|m| m.len())
            .unwrap_or(0);
        let end = mtime_of(&session.path);
        finalize_at(conn, session, end, size as i64)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        return Ok(Some(format!(
            "session {}: finalized (its archive was already written)",
            session.id
        )));
    }

    let source = if raw.exists() {
        Some(raw.clone())
    } else {
        claims.first().cloned()
    };
    let Some(source) = source else {
        finalize_at(conn, session, Local::now(), 0)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        return Ok(Some(format!(
            "session {}: finalized (nothing was recorded)",
            session.id
        )));
    };

    if session.encrypted && password.is_none() {
        return Ok(Some(format!(
            "session {}: skipped — it is encrypted and no password is available",
            session.id
        )));
    }

    let claimed = raw.with_file_name(format!(
        "{}.repair.{}",
        raw.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    if std::fs::rename(&source, &claimed).is_err() {
        return Ok(None); // another repair just took it
    }
    let end = mtime_of(&claimed);
    let result = (|| -> std::io::Result<i64> {
        let raw_bytes = super::boundary::read(&claimed, super::MAX_INPUT)?;
        let packed = compress::pack_bytes(&raw_bytes, session.compressed, password)
            .map_err(std::io::Error::other)?;
        archive::create(&session.path, "cast", &packed)?;
        let verified = archive::read_member(&session.path, "cast")?
            .ok_or_else(|| std::io::Error::other("missing cast"))?;
        if compress::unpack_bytes(&verified, session.compressed, password)
            .map_err(std::io::Error::other)?
            != raw_bytes
        {
            return Err(std::io::Error::other("repair verification failed"));
        }
        std::fs::remove_file(&claimed)?;
        Ok(std::fs::metadata(&session.path)?.len() as i64)
    })();
    match result {
        Ok(size) => {
            finalize_at(conn, session, end, size)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            Ok(Some(format!(
                "session {}: packed{} and finalized",
                session.id,
                if session.encrypted {
                    " and encrypted"
                } else {
                    ""
                }
            )))
        }
        Err(err) => {
            // Back where the next repair looks for it, rather than lost.
            if claimed.exists() && !raw.exists() {
                let _ = std::fs::rename(&claimed, &raw);
            }
            Err(err)
        }
    }
}

#[cfg(test)]
pub(crate) fn repair(conn: &Connection) -> Vec<String> {
    repair_with_password(conn, None)
}

/// Finishes every session whose recorder died before it could — `kill -9`, a crash, a power
/// cut — so its plain `.cast` (plain even when the session is meant to be encrypted: see
/// [`raw_cast_path`]) does not stay on disk: it is packed, compressed and encrypted as the
/// session was meant to be, and the index row gets an end time. A session recorded on another
/// machine sharing this data dir, or one still alive, is left alone; an encrypted one is only
/// packed when `$KORTERM_RECORDINGS_PASSWORD` is set (or `password` is supplied and the recording
/// configuration is valid).
/// Returns a line per thing done, same as korecord's own `repair()`.
pub fn repair_with_password(
    conn: &Connection,
    password: Option<zeroize::Zeroizing<String>>,
) -> Vec<String> {
    if let Err(err) = config::checked_config() {
        return vec![format!("refused repair: {err}")];
    }
    let dead = match index::dead_pending_sessions(conn) {
        Ok(rows) => rows,
        Err(err) => return vec![format!("could not read the index: {err}")],
    };
    let password = if dead.iter().any(|s| s.encrypted) {
        config::resolve_password().or_else(|| password.filter(|p| !p.is_empty()))
    } else {
        None
    };
    let host = local_host();
    let mut report = Vec::new();
    for session in &dead {
        match repair_session(conn, session, password.as_ref().map(|p| p.as_str()), &host) {
            Ok(Some(line)) => report.push(line),
            Ok(None) => {}
            Err(err) => report.push(format!("session {}: failed — {err}", session.id)),
        }
    }
    report
}

/// A moment in time, for building a session's paths and timestamps. A thin wrapper so the
/// recorder (and its tests) can use something other than the real clock.
pub fn now() -> DateTime<Local> {
    Local::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_raw_repair_keeps_the_source_and_pending_row() {
        let sb = DataDirSandbox::new("oversized-repair");
        let conn = index::connect().unwrap();
        let rec = sb.dir.join("large.rec");
        let raw = raw_cast_path(&rec);
        std::fs::File::create(&raw)
            .unwrap()
            .set_len(super::super::MAX_INPUT + 1)
            .unwrap();
        let id = index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some(&local_host()),
            None,
            None,
            &rec.to_string_lossy(),
            dead_pid(),
            false,
            false,
        )
        .unwrap();
        assert!(repair(&conn)[0].contains("failed"));
        assert!(raw.exists());
        assert!(!rec.exists());
        assert!(index::get_session(&conn, id)
            .unwrap()
            .unwrap()
            .end_time
            .is_none());
    }

    #[test]
    fn mixed_repair_obeys_each_rows_encryption_and_verifies_existing_archives() {
        let sb = DataDirSandbox::new("mixed");
        let conn = index::connect().unwrap();
        unsafe {
            std::env::set_var("KORTERM_RECORDINGS_PASSWORD", "mixed-password");
        }
        for encrypted in [false, true] {
            let rec = sb.dir.join(format!("{encrypted}.rec"));
            std::fs::write(raw_cast_path(&rec), b"original output").unwrap();
            index::insert_pending_session(
                &conn,
                "2026-01-01T10:00:00+00:00",
                Some(&local_host()),
                None,
                None,
                &rec.to_string_lossy(),
                dead_pid(),
                encrypted,
                true,
            )
            .unwrap();
        }
        let report = repair(&conn);
        assert!(report.iter().all(|s| s.contains("packed")), "{report:?}");
        for row in index::list_sessions(&conn).unwrap() {
            assert_eq!(
                crate::read_session_output(
                    &row,
                    if row.encrypted {
                        Some("mixed-password")
                    } else {
                        None
                    }
                )
                .unwrap(),
                b"original output"
            );
            assert!(!raw_cast_path(&row.path).exists());
        }
        unsafe {
            std::env::remove_var("KORTERM_RECORDINGS_PASSWORD");
        }
    }

    #[test]
    fn corrupt_existing_archive_preserves_the_only_source() {
        let sb = DataDirSandbox::new("corrupt-existing");
        let conn = index::connect().unwrap();
        let rec = sb.dir.join("broken.rec");
        std::fs::write(&rec, b"not tar").unwrap();
        std::fs::write(raw_cast_path(&rec), b"keep me").unwrap();
        let id = index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some(&local_host()),
            None,
            None,
            &rec.to_string_lossy(),
            dead_pid(),
            false,
            false,
        )
        .unwrap();
        assert!(repair(&conn)[0].contains("failed"));
        assert_eq!(std::fs::read(raw_cast_path(&rec)).unwrap(), b"keep me");
        assert!(index::get_session(&conn, id)
            .unwrap()
            .unwrap()
            .end_time
            .is_none());
    }

    #[test]
    fn path_in_data_dir_refuses_anything_outside_it() {
        let sb = super::super::test_support::Sandbox::new("contain");
        std::fs::create_dir_all(sb.dir.join("h/2026/01/01")).unwrap();
        assert!(path_in_data_dir(&sb.dir.join("h/2026/01/01/s.rec")));
        assert!(!path_in_data_dir(std::path::Path::new("/etc/passwd")));
        assert!(!path_in_data_dir(&sb.dir.join("../outside.rec")));
    }

    #[test]
    fn sanitize_turns_unsafe_characters_into_underscores() {
        assert_eq!(sanitize("my host!@# name"), "my_host____name");
        assert_eq!(sanitize("host-1.example_com"), "host-1.example_com");
    }

    #[test]
    fn sanitize_rejects_dot_only_names_but_keeps_a_dot_elsewhere() {
        assert_eq!(sanitize(""), "unknown");
        assert_eq!(sanitize("."), "unknown");
        assert_eq!(sanitize(".."), "unknown");
        assert_eq!(sanitize("..a.."), "..a..");
        assert_eq!(sanitize(".hidden"), ".hidden");
    }

    #[test]
    fn local_host_matches_the_hostname_command() {
        let expected = String::from_utf8(
            std::process::Command::new("hostname")
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        assert_eq!(local_host(), expected);
    }

    #[test]
    fn new_session_paths_follow_korecords_own_layout() {
        use chrono::TimeZone;
        let sb = DataDirSandbox::new("layout");
        // Local wall-clock time, so the expected path holds in any time zone.
        let start = Local.with_ymd_and_hms(2026, 3, 4, 5, 6, 7).unwrap();
        let paths = new_session_paths("my host", "korterm_1_1", 4242, start).unwrap();
        assert_eq!(
            paths.rec,
            sb.dir
                .join("my_host")
                .join("2026")
                .join("03")
                .join("04")
                .join("2026-03-04_050607_korterm_1_1_4242.rec")
        );
        assert_eq!(paths.raw_cast, paths.rec.with_extension("cast"));
        assert!(paths.rec.parent().unwrap().is_dir());
    }

    use super::super::test_support::Sandbox as DataDirSandbox;

    fn dead_pid() -> i64 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        i64::from(pid)
    }

    #[test]
    fn repair_packs_a_dead_sessions_plain_cast_and_finalizes_it() {
        let sb = DataDirSandbox::new("basic");
        let conn = index::connect().unwrap();
        let rec = sb.dir.join("h").join("s.rec");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        let raw = raw_cast_path(&rec);
        std::fs::write(&raw, b"{\"version\": 2}\n[0.1, \"o\", \"secret output\"]\n").unwrap();
        let id = index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some(&local_host()),
            Some("h"),
            Some("t"),
            &rec.to_string_lossy(),
            dead_pid(),
            false,
            true,
        )
        .unwrap();

        let report = repair(&conn);
        assert_eq!(report.len(), 1);
        assert!(report[0].contains("packed"), "{}", report[0]);
        assert!(!raw.exists());
        assert!(rec.exists());
        let row = index::get_session(&conn, id).unwrap().unwrap();
        assert!(row.end_time.is_some());

        let packed = archive::read_member(&rec, "cast").unwrap().unwrap();
        let unpacked = compress::unpack_bytes(&packed, true, None).unwrap();
        assert!(String::from_utf8(unpacked)
            .unwrap()
            .contains("secret output"));
    }

    #[test]
    fn repair_skips_an_encrypted_session_without_a_password() {
        let sb = DataDirSandbox::new("enc");
        let conn = index::connect().unwrap();
        let rec = sb.dir.join("h").join("s.rec");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        std::fs::write(raw_cast_path(&rec), b"{\"version\": 2}\n").unwrap();
        index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some(&local_host()),
            Some("h"),
            Some("t"),
            &rec.to_string_lossy(),
            dead_pid(),
            true,
            true,
        )
        .unwrap();

        let report = repair(&conn);
        assert!(report[0].contains("skipped"), "{}", report[0]);
        assert!(raw_cast_path(&rec).exists());
    }

    #[test]
    fn repair_with_password_packs_encrypted_session_without_env_var() {
        let sb = DataDirSandbox::new("enc-with-pw");
        let conn = index::connect().unwrap();
        let rec = sb.dir.join("h").join("s.rec");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        std::fs::write(
            raw_cast_path(&rec),
            b"{\"version\": 2}\n[0,\"o\",\"secret\"]\n",
        )
        .unwrap();
        index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some(&local_host()),
            Some("h"),
            Some("t"),
            &rec.to_string_lossy(),
            dead_pid(),
            true,
            true,
        )
        .unwrap();

        let report = repair_with_password(
            &conn,
            Some(zeroize::Zeroizing::new("keyring-secret".to_string())),
        );
        assert_eq!(report.len(), 1);
        assert!(report[0].contains("packed and encrypted"), "{}", report[0]);
        assert!(!raw_cast_path(&rec).exists());
        let rows = index::list_sessions(&conn).unwrap();
        let out = crate::read_session_output(&rows[0], Some("keyring-secret")).unwrap();
        assert!(String::from_utf8(out).unwrap().contains("secret"));
    }

    #[test]
    fn repair_with_password_refuses_all_sessions_when_config_is_invalid() {
        let _sb = DataDirSandbox::new("invalid-cfg-repair");
        let conn = index::connect().unwrap();
        let rec = _sb.dir.join("h").join("plain.rec");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        std::fs::write(raw_cast_path(&rec), b"{\"version\": 2}\n").unwrap();
        index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some(&local_host()),
            Some("h"),
            Some("t"),
            &rec.to_string_lossy(),
            dead_pid(),
            false,
            true,
        )
        .unwrap();

        config::make_private_dirs(&config::config_dir()).unwrap();
        std::fs::write(
            config::config_file(),
            r#"{"encryption":{"enabled":true,"password":"legacy-plaintext"}}"#,
        )
        .unwrap();

        let report = repair_with_password(
            &conn,
            Some(zeroize::Zeroizing::new("keyring-secret".to_string())),
        );
        assert_eq!(report.len(), 1);
        assert!(report[0].contains("refused repair"), "{report:?}");
        assert!(raw_cast_path(&rec).exists());
        assert!(!rec.exists());
    }

    #[test]
    fn repair_leaves_a_session_from_another_machine_alone() {
        let sb = DataDirSandbox::new("other-host");
        let conn = index::connect().unwrap();
        let rec = sb.dir.join("h").join("s.rec");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        std::fs::write(raw_cast_path(&rec), b"{\"version\": 2}\n").unwrap();
        index::insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some("some-other-machine"),
            Some("h"),
            Some("t"),
            &rec.to_string_lossy(),
            dead_pid(),
            false,
            true,
        )
        .unwrap();

        assert_eq!(repair(&conn), Vec::<String>::new());
        assert!(raw_cast_path(&rec).exists());
    }

    #[test]
    fn iso_seconds_matches_pythons_own_isoformat() {
        let start: DateTime<Local> = "2026-03-04T05:06:07+03:00".parse().unwrap();
        let script = format!(
            "from datetime import datetime\n\
             print(datetime.fromisoformat({s:?}).isoformat(timespec='seconds'))\n",
            s = iso_seconds(start)
        );
        let output = std::process::Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(&script)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            iso_seconds(start)
        );
    }
}
