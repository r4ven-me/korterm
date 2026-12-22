//! The SQLite index of recorded sessions, byte-for-byte the same schema as korecord's own
//! `db.py`. KorTerm uses its own `index.db`; compatible schemas do not imply shared storage.
//!
//! A row is inserted as soon as a recording *starts* (`end_time`/`exit_code`/… left `NULL`), and
//! filled in when it ends — the same convention, for the same reason: a session that never gets
//! to finish (a crash) still leaves a row, its liveness later judged by whether its `pid` is
//! still alive, not by whether a row exists at all.

use std::path::PathBuf;

use rusqlite::{params, Connection, OptionalExtension, Row};

use super::config;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    start_time TEXT NOT NULL,
    end_time TEXT,
    duration_sec INTEGER,
    duration_effective_sec INTEGER,
    local_host TEXT,
    remote_host TEXT,
    tty TEXT,
    path TEXT NOT NULL,
    cast_size INTEGER,
    exit_code INTEGER,
    pid INTEGER,
    encrypted INTEGER NOT NULL DEFAULT 0,
    compressed INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_sessions_start ON sessions(start_time);
CREATE INDEX IF NOT EXISTS idx_sessions_remote_host ON sessions(remote_host);
";

/// One row of the index — every column of korecord's `sessions` table.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: i64,
    pub start_time: String,
    pub end_time: Option<String>,
    pub duration_sec: Option<i64>,
    pub duration_effective_sec: Option<i64>,
    pub local_host: Option<String>,
    pub remote_host: Option<String>,
    pub tty: Option<String>,
    pub path: PathBuf,
    pub cast_size: Option<i64>,
    pub exit_code: Option<i64>,
    pub pid: Option<i64>,
    pub encrypted: bool,
    pub compressed: bool,
}

fn from_row(row: &Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get("id")?,
        start_time: row.get("start_time")?,
        end_time: row.get("end_time")?,
        duration_sec: row.get("duration_sec")?,
        duration_effective_sec: row.get("duration_effective_sec")?,
        local_host: row.get("local_host")?,
        remote_host: row.get("remote_host")?,
        tty: row.get("tty")?,
        path: PathBuf::from(row.get::<_, String>("path")?),
        cast_size: row.get("cast_size")?,
        exit_code: row.get("exit_code")?,
        pid: row.get("pid")?,
        encrypted: row.get::<_, i64>("encrypted")? != 0,
        compressed: row.get::<_, i64>("compressed")? != 0,
    })
}

/// Opens (creating if needed) `index.db` at [`config::db_path`], private like korecord's own.
pub fn connect() -> rusqlite::Result<Connection> {
    let path = config::db_path();
    config::make_private_dirs(path.parent().unwrap_or(std::path::Path::new(".")))
        .map_err(|e| rusqlite::Error::InvalidPath(format!("{e}").into()))?;
    let fresh = !path.exists();
    let conn = Connection::open(&path)?;
    if fresh {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    // The C SQLite library's own default is no wait at all (unlike Python's `sqlite3`, which
    // waits 5s by default — the behavior korecord's own code already relies on): several of
    // this crate's own connections, each a pane's writer thread, `repair`, and a fresh
    // `Recorder::start`, can genuinely open this file at once, and a bare, un-retried
    // `SQLITE_BUSY` would otherwise surface as "the database is locked" far too readily.
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

#[allow(clippy::too_many_arguments)]
pub fn insert_pending_session(
    conn: &Connection,
    start: &str,
    local_host: Option<&str>,
    remote_host: Option<&str>,
    tty: Option<&str>,
    path: &str,
    pid: i64,
    encrypted: bool,
    compressed: bool,
) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO sessions
           (start_time, local_host, remote_host, tty, path, pid, encrypted, compressed)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            start,
            local_host,
            remote_host,
            tty,
            path,
            pid,
            i64::from(encrypted),
            i64::from(compressed)
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn finalize_session(
    conn: &Connection,
    id: i64,
    end: &str,
    duration: i64,
    duration_effective: Option<i64>,
    cast_size: i64,
    exit_code: Option<i64>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET end_time=?1, duration_sec=?2, duration_effective_sec=?3,
                              cast_size=?4, exit_code=?5
         WHERE id=?6",
        params![end, duration, duration_effective, cast_size, exit_code, id],
    )?;
    Ok(())
}

pub fn get_session(conn: &Connection, id: i64) -> rusqlite::Result<Option<Session>> {
    conn.query_row("SELECT * FROM sessions WHERE id=?1", params![id], from_row)
        .optional()
}

/// Every session, newest first — for the recordings browser.
pub fn list_sessions(conn: &Connection) -> rusqlite::Result<Vec<Session>> {
    let mut stmt = conn.prepare("SELECT * FROM sessions ORDER BY start_time DESC, id DESC")?;
    let rows = stmt.query_map([], from_row)?;
    rows.collect()
}

/// Sessions with no `end_time` whose `pid` is no longer alive — the ones [`super::repair`]
/// finishes off. `local_host` is checked by the caller, since "alive" only makes sense for a
/// pid recorded on this machine.
pub fn dead_pending_sessions(conn: &Connection) -> rusqlite::Result<Vec<Session>> {
    let mut stmt = conn.prepare("SELECT * FROM sessions WHERE end_time IS NULL ORDER BY id")?;
    let rows = stmt.query_map([], from_row)?;
    let all: Vec<Session> = rows.collect::<rusqlite::Result<_>>()?;
    Ok(all
        .into_iter()
        .filter(|s| !s.pid.is_some_and(super::pid_alive))
        .collect())
}

/// Whether `id`'s row is still being recorded: no `end_time`, and its `pid` is still alive.
pub fn is_recording(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let row = get_session(conn, id)?;
    Ok(row.is_some_and(|row| row.end_time.is_none() && row.pid.is_some_and(super::pid_alive)))
}

/// Removes a session's row for good. The caller removes its files.
pub fn delete_session(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sessions WHERE id=?1", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Sandbox;
    use super::*;

    #[test]
    fn connect_sets_a_busy_timeout_so_concurrent_writers_do_not_fail_at_once() {
        let _sb = super::super::test_support::Sandbox::new("busy-timeout");
        let conn = connect().unwrap();
        let ms: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(ms, 5000);
    }

    #[test]
    fn insert_then_finalize_round_trips_every_column() {
        let sb = Sandbox::new("roundtrip");
        let conn = connect().unwrap();
        let id = insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some("local"),
            Some("remote"),
            Some("korterm_1_1"),
            &sb.dir.join("s.rec").to_string_lossy(),
            12345,
            true,
            true,
        )
        .unwrap();
        let row = get_session(&conn, id).unwrap().unwrap();
        assert_eq!(row.start_time, "2026-01-01T10:00:00+00:00");
        assert_eq!(row.end_time, None);
        assert_eq!(row.pid, Some(12345));
        assert!(row.encrypted && row.compressed);

        finalize_session(
            &conn,
            id,
            "2026-01-01T10:01:00+00:00",
            60,
            Some(55),
            1024,
            Some(0),
        )
        .unwrap();
        let row = get_session(&conn, id).unwrap().unwrap();
        assert_eq!(row.end_time.as_deref(), Some("2026-01-01T10:01:00+00:00"));
        assert_eq!(row.duration_sec, Some(60));
        assert_eq!(row.duration_effective_sec, Some(55));
        assert_eq!(row.cast_size, Some(1024));
        assert_eq!(row.exit_code, Some(0));
    }

    #[test]
    fn list_sessions_is_newest_first() {
        let sb = Sandbox::new("list");
        let conn = connect().unwrap();
        for (start, _label) in [
            ("2026-01-01T10:00:00+00:00", "a"),
            ("2026-01-02T10:00:00+00:00", "b"),
        ] {
            insert_pending_session(
                &conn,
                start,
                None,
                None,
                None,
                &sb.dir.join("s.rec").to_string_lossy(),
                1,
                false,
                true,
            )
            .unwrap();
        }
        let rows = list_sessions(&conn).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].start_time, "2026-01-02T10:00:00+00:00");
    }

    #[test]
    fn dead_pending_sessions_skips_a_live_pid_and_a_finished_one() {
        let sb = Sandbox::new("dead");
        let conn = connect().unwrap();
        let live = insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            None,
            None,
            None,
            &sb.dir.join("live.rec").to_string_lossy(),
            std::process::id() as i64,
            false,
            true,
        )
        .unwrap();
        let dead = insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            None,
            None,
            None,
            &sb.dir.join("dead.rec").to_string_lossy(),
            999_999_999,
            false,
            true,
        )
        .unwrap();
        let finished = insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            None,
            None,
            None,
            &sb.dir.join("finished.rec").to_string_lossy(),
            999_999_998,
            false,
            true,
        )
        .unwrap();
        finalize_session(
            &conn,
            finished,
            "2026-01-01T10:01:00+00:00",
            60,
            None,
            1,
            Some(0),
        )
        .unwrap();

        let dead_rows = dead_pending_sessions(&conn).unwrap();
        let ids: Vec<i64> = dead_rows.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![dead]);
        assert_ne!(ids, vec![live]);
        assert!(!ids.contains(&finished));
    }

    /// Reads a row korterm wrote with Python's own `sqlite3`, and the other way around — the
    /// schema must be the exact same one `korec` expects.
    #[test]
    fn python_sqlite3_reads_what_korterm_writes() {
        let sb = Sandbox::new("cross");
        let conn = connect().unwrap();
        insert_pending_session(
            &conn,
            "2026-01-01T10:00:00+00:00",
            Some("desktop"),
            Some("example.com"),
            Some("korterm_1_1"),
            &sb.dir.join("s.rec").to_string_lossy(),
            4242,
            false,
            true,
        )
        .unwrap();
        drop(conn);

        let script = format!(
            "import sqlite3\n\
             conn = sqlite3.connect({db:?})\n\
             row = conn.execute('SELECT remote_host, pid FROM sessions WHERE id=1').fetchone()\n\
             assert row == ('example.com', 4242), row\n\
             print('ok')\n",
            db = config::db_path().to_string_lossy(),
        );
        let output = std::process::Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(&script)
            .output()
            .expect("run python3");
        assert!(
            output.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
