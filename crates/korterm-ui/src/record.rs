//! The session recording plugin: which panes are recorded, and starting and stopping their
//! recorders (`korterm_record`) to match.
//!
//! What is recorded is kept where it belongs: a tab's own switch on the tab, so it moves with
//! the tab between groups, sessions and windows; a session's in its window's `Terminal`; the
//! switch for everything here, shared by every window. Each pane covered by one of them has its
//! own recorder, and so its own recording, in korecord's own format. A pane opened inside a
//! recorded tab or session is recorded from its start.

use std::cell::Cell;
use std::sync::Once;

use korterm_record::{label_for, next_tty_name, Recorder};

use crate::{Pane, Tab, Terminal};

thread_local! {
    /// Whether "Record everything" is on. Every window is on the GTK thread and shares it.
    static RECORD_ALL: Cell<bool> = const { Cell::new(false) };
}

/// Finishes off, once per run, the sessions a past crash (of KorTerm or of `korec`) left
/// pending — see `korterm_record::repair_orphaned_sessions`. Off the GTK thread: it touches
/// the index and, for an encrypted session, packs and encrypts a plain `.cast`, neither of
/// which should hold up a frame.
fn repair_once() {
    static DONE: Once = Once::new();
    DONE.call_once(|| {
        std::thread::spawn(|| {
            for line in korterm_record::repair_orphaned_sessions() {
                eprintln!("korterm: {line}");
            }
        });
    });
}

pub fn record_all() -> bool {
    RECORD_ALL.with(Cell::get)
}

pub fn set_record_all(on: bool) {
    RECORD_ALL.with(|all| all.set(on));
}

/// Calls `f` with every tab of every session of `t`, and the id of the session it is in.
fn for_each_tab(t: &mut Terminal, mut f: impl FnMut(usize, &mut Tab)) {
    let current = t.current_id();
    let current_pos = t.current;
    let focus = t.focus;
    for tab in &mut t.tabs {
        f(current, tab);
    }
    for group in t.groups.iter_mut().filter(|group| group.id != focus) {
        for tab in &mut group.tabs {
            f(current, tab);
        }
    }
    for (pos, ws) in t.workspaces.iter_mut().enumerate() {
        if pos == current_pos {
            continue;
        }
        let ws_focus = ws.focus;
        let id = ws.id;
        for tab in &mut ws.tabs {
            f(id, tab);
        }
        for group in ws.groups.iter_mut().filter(|group| group.id != ws_focus) {
            for tab in &mut group.tabs {
                f(id, tab);
            }
        }
    }
}

/// Starts a recorder for every pane that should be recorded and has none, and stops those of
/// panes that should not. Returns why recordings could not start. A pane whose recording failed
/// is not tried again until it stops being covered, so a reason such as a full disk is reported
/// once, not at every refresh.
pub fn sync(t: &mut Terminal) -> Vec<String> {
    let enabled = t.settings.session_recording;
    if !enabled {
        // Turning the plugin off ends every recording and forgets what was switched on.
        set_record_all(false);
        t.recorded_sessions.clear();
    }
    let all = enabled && (t.settings.record_always || record_all());
    let sessions = t.recorded_sessions.clone();
    let mut errors = Vec::new();
    for_each_tab(t, |ws, tab| {
        if !enabled {
            tab.record = false;
        }
        let wanted = recording_wanted(
            enabled,
            all,
            sessions.contains(&ws),
            tab.record,
            tab.playback || tab.pending_ssh.is_some(),
        );
        let pinned_ssh = tab.ssh_pinned.then(|| tab.ssh.clone()).flatten();
        for pane in &mut tab.panes {
            if !wanted {
                stop(pane);
                pane.record_failed = false;
                continue;
            }
            if pane.recorder.is_some() || pane.record_failed {
                continue;
            }
            repair_once();
            // A tab opened from the SSH panel runs ssh itself; it is its first pane.
            let destination = pane
                .session
                .ssh_destination()
                .or_else(|| (pane.id == 0).then(|| pinned_ssh.clone()).flatten());
            match Recorder::start(&label_for(destination.as_deref()), &next_tty_name()) {
                Ok(recorder) => {
                    pane.session.set_output_tap(Some(recorder.tap()));
                    pane.recorder = Some(recorder);
                }
                Err(err) => {
                    pane.record_failed = true;
                    errors.push(if crate::i18n::is_russian() {
                        format!("Не удалось записать эту панель: {err}")
                    } else {
                        format!("Cannot record this pane: {err}")
                    });
                }
            }
        }
    });
    errors
}

/// Lets the panes whose recording failed try again at the next `sync`: after a setting or a
/// switch was changed.
pub fn retry(t: &mut Terminal) {
    for_each_tab(t, |_, tab| {
        for pane in &mut tab.panes {
            pane.record_failed = false;
        }
    });
}

/// Ends every recording of `t`, for the end of the process. The taps stay set: a pane whose
/// program just exited (the last shell, which is what made KorTerm quit) may still have output
/// on its way, and the recorder takes it until the output goes quiet.
pub fn stop_all(t: &mut Terminal) {
    for_each_tab(t, |_, tab| {
        for pane in &mut tab.panes {
            pane.recorder = None;
        }
    });
}

/// Stops the recordings that failed while running, such as from a full disk, and returns why.
pub fn failures(t: &mut Terminal) -> Vec<String> {
    let mut errors = Vec::new();
    for_each_tab(t, |_, tab| {
        for pane in &mut tab.panes {
            if let Some(why) = pane.recorder.as_ref().and_then(Recorder::failure) {
                stop(pane);
                pane.record_failed = true;
                errors.push(why);
            }
        }
    });
    errors
}

/// Ends a pane's recording. The tap goes first, so the recorder sees its input close and ends
/// at once instead of waiting for the output to go quiet.
fn stop(pane: &mut Pane) {
    if pane.recorder.is_some() {
        pane.session.set_output_tap(None);
        pane.recorder = None;
    }
}

fn recording_wanted(enabled: bool, all: bool, session: bool, tab: bool, playback: bool) -> bool {
    !playback && enabled && (all || session || tab)
}

#[cfg(test)]
mod tests {
    use super::recording_wanted;

    #[test]
    fn playback_is_excluded_from_every_recording_scope() {
        for enabled in [false, true] {
            for all in [false, true] {
                for session in [false, true] {
                    for tab in [false, true] {
                        assert!(!recording_wanted(enabled, all, session, tab, true));
                        assert_eq!(
                            recording_wanted(enabled, all, session, tab, false),
                            enabled && (all || session || tab)
                        );
                    }
                }
            }
        }
    }
}
