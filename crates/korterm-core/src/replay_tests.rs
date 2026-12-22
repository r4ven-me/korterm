use super::*;

fn output(at: u64, bytes: &[u8]) -> ReplayEvent {
    ReplayEvent {
        at: Duration::from_secs(at),
        action: ReplayAction::Output(bytes.to_vec()),
    }
}

#[test]
fn replay_preserves_lf_cr_cursor_unicode_and_ansi() {
    let session = Session::replay(
        SessionOptions::default(),
        b"ab\nX\rY\x1b[3;1H\x1b[31m\xe7\x95\x8c\x1b[0m".to_vec(),
    )
    .unwrap();
    assert_eq!(session.viewport_line(0).trim_end(), "ab");
    assert_eq!(session.viewport_line(1).trim_end(), "Y X");
    assert!(session.viewport_line(2).starts_with('界'));
    session.with_term(|term| {
        assert_eq!(
            term.grid()[Line(2)][Column(0)].fg,
            alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Red
            )
        );
    });
}

#[test]
fn replay_timing_split_parser_resize_pause_and_restart() {
    let session = Session::replay_events(
        SessionOptions::default(),
        vec![
            output(0, b"\xe7"),
            output(1, b"\x95\x8c\x1b["),
            output(2, b"2;1HX"),
            ReplayEvent {
                at: Duration::from_secs(3),
                action: ReplayAction::Resize(TermSize::new(40, 10)),
            },
            output(3, b"\x1b[?1049h\x1b[HTUI"),
            output(4, b"\x1b[?1049l"),
            ReplayEvent {
                at: Duration::from_secs(5),
                action: ReplayAction::Resize(TermSize::new(60, 12)),
            },
        ],
    )
    .unwrap();
    session.advance_replay(Duration::ZERO).unwrap();
    session.advance_replay(Duration::from_secs(1)).unwrap();
    assert!(session.viewport_line(0).starts_with('界'));
    session.pause_replay(true).unwrap();
    assert_eq!(
        session
            .advance_replay(Duration::from_secs(100))
            .unwrap()
            .position,
        Duration::from_secs(1)
    );
    session.pause_replay(false).unwrap();
    session.advance_replay(Duration::from_secs(1)).unwrap();
    assert!(session.viewport_line(1).starts_with('X'));
    session.advance_replay(Duration::from_secs(1)).unwrap();
    assert!(session.viewport_line(0).contains("TUI"));
    session.resize(TermSize::new(100, 30), (10, 10));
    assert_eq!(session.with_term(|term| term.columns()), 40);
    session.advance_replay(Duration::from_secs(1)).unwrap();
    assert!(session.viewport_line(0).starts_with('界'));
    assert!(session.advance_replay(Duration::MAX).unwrap().finished);
    assert_eq!(session.with_term(|term| term.columns()), 60);
    session.select_all();
    assert!(session.selected_text().unwrap().contains('界'));
    session.restart_replay().unwrap();
    assert_eq!(session.with_term(|term| term.columns()), 80);
    assert!(session.selected_text().is_none());
    assert!(session.viewport_line(0).trim().is_empty());
    session.advance_replay(Duration::MAX).unwrap();
    assert!(session.viewport_line(0).starts_with('界'));
}

struct ForbiddenTap;
impl OutputTap for ForbiddenTap {
    fn start(&mut self, _: Screen) {
        panic!("replay must not be recorded");
    }
    fn output(&mut self, _: &[u8]) {
        panic!("replay must not be recorded");
    }
    fn resize(&mut self, _: TermSize) {
        panic!("replay must not be recorded");
    }
}

#[test]
fn replay_is_readonly_without_host_or_protocol_side_effects() {
    let session = Session::replay(SessionOptions {
        shell: Some(("/nonexistent/replay-must-not-spawn".into(), vec![])),
        ..SessionOptions::default()
    }, b"safe\x07\x1b]0;hostile title\x07\x1b]52;c;c2VjcmV0\x07\x1b]52;c;?\x07\x1b[5n\x1b[6n\x1b[c\x1b[14t\x1b[18t".to_vec()).unwrap();
    assert!(session.is_replay());
    assert!(session.loop_tx.is_none());
    assert!(session.io_thread.is_none());
    session.set_output_tap(Some(Box::new(ForbiddenTap)));
    let before = session.viewport_line(0);
    session.write(b"injected paste\r\n".to_vec());
    assert!(!session.write_if_unchanged(
        b"secret".to_vec(),
        session.output_generation(),
        session.input_generation()
    ));
    session.kill();
    assert_eq!(session.input_generation(), 0);
    assert_eq!(session.viewport_line(0), before);
    assert!(session.working_directory().is_none());
    assert!(session.ssh_destination().is_none());
    assert!(!session.echo_off_line_input());
    assert!(lock_tap(&session.tap).is_none());
    assert!(session
        .try_events()
        .into_iter()
        .all(|e| e == SessionEvent::Wakeup));
}

#[test]
fn replay_validates_geometry_and_event_order_before_playback() {
    for size in [
        TermSize::new(0, 24),
        TermSize::new(1, 1),
        TermSize::new(80, 0),
        TermSize::new(4096, 4096),
        TermSize::new(usize::MAX, 2),
    ] {
        assert!(Session::replay(
            SessionOptions {
                size: Some(size),
                ..SessionOptions::default()
            },
            vec![]
        )
        .is_err());
        assert!(Session::replay_events(
            SessionOptions::default(),
            vec![ReplayEvent {
                at: Duration::ZERO,
                action: ReplayAction::Resize(size),
            }]
        )
        .is_err());
    }
    assert!(Session::replay_events(
        SessionOptions::default(),
        vec![output(2, b"x"), output(1, b"y")]
    )
    .is_err());
    let empty = Session::replay(SessionOptions::default(), vec![]).unwrap();
    assert!(empty.replay_status().unwrap().finished);
}

#[test]
fn an_update_that_is_never_closed_is_released_after_150_ms() {
    let session = Session::replay_events(
        SessionOptions::default(),
        vec![
            output(0, b"\x1b[?2026hheld"),
            ReplayEvent {
                at: Duration::from_secs(5),
                action: ReplayAction::Resize(TermSize::new(80, 24)),
            },
        ],
    )
    .unwrap();
    session.advance_replay(Duration::from_millis(10)).unwrap();
    assert_eq!(session.viewport_line(0).trim_end(), "");
    session.advance_replay(Duration::from_millis(200)).unwrap();
    assert_eq!(session.viewport_line(0).trim_end(), "held");
}
