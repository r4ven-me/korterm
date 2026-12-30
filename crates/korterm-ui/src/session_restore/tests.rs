//! Headless integration tests: every session is a replay, never a PTY or SSH process.
use super::*;

fn terminal() -> Terminal {
    let mut settings = Settings::default();
    settings.shortcuts = shortcut::ACTIONS
        .iter()
        .map(|(_, name, _, _)| (name.to_string(), String::new()))
        .collect();
    let themes = Theme::builtin();
    let palette = settings.resolved_palette(&themes).unwrap();
    let options = SessionOptions {
        shell: Some(("/must-not-start-a-process".into(), Vec::new())),
        ..Default::default()
    };
    let session = Session::replay(options.clone(), Vec::new()).unwrap();
    Terminal {
        behavior: Behavior::from_settings(&settings),
        bindings: shortcut::Bindings::from_settings(
            &settings.shortcuts,
            settings.pass_function_keys_to_terminal,
        ),
        tab_names: tab_title::Names::new(&settings.tab_title),
        cwd_polled: Instant::now(),
        font: settings.font.clone(),
        settings,
        themes,
        tabs: vec![Tab::new(0, session, 12.0)],
        next_tab_id: 1,
        tab_stacks: tab_stacks::StackStore::default(),
        active: 0,
        groups: vec![TabGroup {
            id: 0,
            ..Default::default()
        }],
        focus: 0,
        arrangement: layout::Node::leaf(0),
        zoomed_group: false,
        next_group: 1,
        workspaces: vec![Workspace::slot(0)],
        session_names: Default::default(),
        recorded_sessions: Default::default(),
        current: 0,
        popup_open: false,
        pointer_at: None,
        session_options: options,
        palette,
        atlases: HashMap::new(),
        renderer: None,
        scale: 2.0,
        default_points: 12.0,
        viewport: [1600.0, 1000.0],
        blink_on: true,
        blink_started: Instant::now(),
        search: find::Search::default(),
        hovered_pane: None,
        group_hint: None,
        bar_pane: None,
        bar_alpha: 0.0,
        bar_fading: false,
        bar_hot: false,
        bar_dragging: Cell::new(false),
        divider_dragging: Cell::new(None),
        selection_drag: None,
        bar_motion_at: Instant::now(),
        trace_key: None,
        trace_wakeup: None,
    }
}

#[test]
fn single_tab_bar_reclaims_space_and_returns_for_multiple_tabs_or_groups() {
    let mut t = terminal();
    let top = |t: &Terminal| t.group_areas()[0].panes.y;
    assert_eq!(top(&t), 0.0);
    t.settings.hide_single_tab_bar = false;
    assert!(top(&t) > 0.0);
    t.settings.hide_single_tab_bar = true;
    assert_eq!(top(&t), 0.0);
    assert!(!t.tab_row_at(1.0, 1.0));
    assert_eq!(t.group_at(1.0, 1.0), Some(0));

    let replay = Session::replay(t.session_options.clone(), Vec::new()).unwrap();
    t.tabs.push(Tab::new(1, replay, 12.0));
    assert!(top(&t) > 0.0);
    assert!(t.tab_row_at(1.0, 1.0));

    let second = t.tabs.pop().unwrap();
    assert_eq!(top(&t), 0.0);
    assert!(t.arrangement.split(0, true, 1));
    t.groups.push(TabGroup {
        id: 1,
        tabs: vec![second],
        active: 0,
    });
    assert!(t
        .group_areas()
        .iter()
        .all(|group| group.panes.y > group.area.y));
}

fn saved_fixture() -> SavedWindow {
    SavedWindow {
        current: 1,
        workspaces: (0..2)
            .map(|ws| SavedWorkspace {
                name: Some(format!("Workspace {ws}")),
                focus: ws,
                arrangement: SavedLayout::Split {
                    vertical: true,
                    ratio: 0.4,
                    first: Box::new(SavedLayout::Leaf(0)),
                    second: Box::new(SavedLayout::Leaf(1)),
                },
                areas: (0..2)
                    .map(|area| {
                        let name = format!("Stack {ws}-{area}");
                        let color = if area == 0 { "#88c0d0" } else { "#bf616a" };
                        SavedArea {
                            id: area,
                            active: if ws == 0 && area == 1 { 2 } else { 1 },
                            tabs: (0..3)
                                .map(|index| {
                                    let alias = format!("host-{ws}-{area}-{index}");
                                    SavedTab {
                                        title: Some(format!("Tab {ws}-{area}-{index}")),
                                        directory: None,
                                        accent: Some(color.into()),
                                        ssh: Some(format!("alice@{alias}")),
                                        alias: Some(alias.clone()),
                                        host: Some(korterm_ssh::Host {
                                            name: alias.clone(),
                                            host: alias,
                                            user: Some("alice".into()),
                                            port: Some(2222),
                                            jump: Some("bastion".into()),
                                            identity_file: Some("/nonexistent/test-key".into()),
                                            ..Default::default()
                                        }),
                                        ssh_group: Some(name.clone()),
                                        stack: (index < 2).then(|| SavedStack {
                                            // Reuse saved keys across areas to test area-local restoration.
                                            key: 7,
                                            name: name.clone(),
                                            color: color.into(),
                                            ssh_group: Some(name.clone()),
                                        }),
                                    }
                                })
                                .collect(),
                        }
                    })
                    .collect(),
            })
            .collect(),
    }
}

#[test]
fn failed_ssh_remains_a_connection_placeholder_after_another_restart() {
    let mut original = terminal();
    original.restore_window(validated(saved_fixture())).unwrap();
    let alias = original.tabs[0].ssh_alias.clone();
    original.tabs[0].pending_ssh = None;
    original.tabs[0].ssh_pinned = false;
    original.tabs[0].ssh = None;
    original.tabs[0].panes[0].exited = Some(255);
    let saved = validated(original.saved_window().unwrap());
    let mut restored = terminal();
    restored.restore_window(saved).unwrap();
    assert_eq!(restored.tabs[0].pending_ssh, alias);
    assert_eq!(restored.tabs[0].ssh, alias);
    assert!(restored.tabs[0].active().is_replay());
}

fn validated(window: SavedWindow) -> SavedWindow {
    let state = SavedState {
        version: VERSION,
        windows: vec![window],
    };
    state.validate().unwrap();
    let yaml = serde_yaml_ng::to_string(&state).unwrap();
    let decoded: SavedState = serde_yaml_ng::from_str(&yaml).unwrap();
    decoded.validate().unwrap();
    decoded.windows.into_iter().next().unwrap()
}

fn normalized(mut saved: SavedWindow) -> serde_yaml_ng::Value {
    // Runtime stack identities can change after restore; metadata and membership cannot.
    for ws in &mut saved.workspaces {
        for area in &mut ws.areas {
            for tab in &mut area.tabs {
                if let Some(stack) = &mut tab.stack {
                    stack.key = 0;
                }
            }
        }
    }
    serde_yaml_ng::to_value(saved).unwrap()
}

fn restored_terminal() -> Terminal {
    let mut terminal = terminal();
    terminal.restore_window(validated(saved_fixture())).unwrap();
    terminal
}

#[test]
fn session_restore_roundtrip_preserves_workspaces_areas_and_stack_metadata() {
    let terminal = restored_terminal();
    assert_eq!(terminal.current_id(), 1);
    assert_eq!(terminal.focus, 1);
    assert_eq!(terminal.active, 1);
    assert_eq!(terminal.workspaces.len(), 2);
    assert_eq!(terminal.all_group_tabs().len(), 4);
    assert_eq!(terminal.tab_stacks.stacks.len(), 4);
    let mut identities = HashSet::new();
    for (ws, area, tabs) in terminal.all_group_tabs() {
        assert_eq!(tabs.len(), 3);
        for tab in tabs {
            assert!(identities.insert(tab.id));
        }
        let stack = terminal.tab_stacks.stack_for(tabs[0].id).unwrap();
        assert_eq!(stack.members, vec![tabs[0].id, tabs[1].id]);
        assert_eq!(stack.name, format!("Stack {ws}-{area}"));
        assert_eq!(stack.color, if area == 0 { "#88c0d0" } else { "#bf616a" });
        assert_eq!(stack.ssh_group.as_deref(), Some(stack.name.as_str()));
        assert!(terminal.tab_stacks.stack_for(tabs[2].id).is_none());
    }
    let saved = validated(terminal.saved_window().unwrap());
    assert_eq!(normalized(saved.clone()), normalized(saved_fixture()));
    let mut second = self::terminal();
    second.restore_window(saved).unwrap();
    assert_eq!(
        normalized(second.saved_window().unwrap()),
        normalized(saved_fixture())
    );
}

#[test]
fn session_restore_pending_ssh_never_starts_a_process_or_restores_secrets() {
    let terminal = restored_terminal();
    for (_, _, tabs) in terminal.all_group_tabs() {
        for tab in tabs {
            assert_eq!(tab.pending_ssh, tab.ssh_alias);
            assert!(tab.ssh_pinned);
            assert!(!tab.playback);
            assert!(tab.password.is_none());
            assert!(tab.identity_passphrase.is_none());
            let host = tab.ssh_host.as_ref().unwrap();
            assert_eq!(host.port, Some(2222));
            assert_eq!(host.jump.as_deref(), Some("bastion"));
            assert_eq!(
                host.identity_file.as_deref(),
                Some(std::path::Path::new("/nonexistent/test-key"))
            );
            for pane in &tab.panes {
                assert!(pane.session.is_replay());
                assert!(pane.session.ssh_process().is_none());
                assert!(pane.session.ssh_destination().is_none());
                pane.session.write(b"must not reach a process".as_slice());
                assert!(pane
                    .session
                    .try_events()
                    .iter()
                    .all(|event| !matches!(event, SessionEvent::ChildExit(_))));
            }
        }
    }
}

#[test]
fn session_restore_switching_workspace_and_focus_preserves_active_indices() {
    let mut terminal = restored_terminal();
    let before = normalized(terminal.saved_window().unwrap());
    terminal.switch_workspace(0);
    assert_eq!((terminal.focus, terminal.active), (0, 1));
    terminal.focus_group(1);
    assert_eq!(terminal.active, 2);
    terminal.focus_group(0);
    assert_eq!(terminal.active, 1);
    terminal.switch_workspace(1);
    assert_eq!((terminal.focus, terminal.active), (1, 1));
    terminal.focus_group(0);
    assert_eq!(terminal.active, 1);
    terminal.focus_group(1);
    assert_eq!(normalized(terminal.saved_window().unwrap()), before);
}

#[test]
fn session_restore_merge_groups_preserves_stack_metadata_and_order() {
    let mut terminal = restored_terminal();
    terminal.switch_workspace(0);
    let before = terminal.tab_stacks.stacks.clone();
    let expected: Vec<_> = [0, 1]
        .into_iter()
        .flat_map(|area| {
            terminal
                .tabs_ref(area)
                .unwrap()
                .iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>()
        })
        .collect();
    terminal.merge_groups();
    assert_eq!(terminal.arrangement.leaves(), vec![0]);
    assert_eq!(
        terminal.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
        expected
    );
    let areas: Vec<Vec<_>> = terminal
        .all_group_tabs()
        .iter()
        .map(|(_, _, tabs)| tabs.iter().map(|tab| tab.id).collect())
        .collect();
    terminal.tab_stacks.prune(&areas);
    assert_eq!(terminal.tab_stacks.stacks, before);
    let snapshot = validated(terminal.saved_window().unwrap());
    assert_eq!(snapshot.workspaces[0].areas.len(), 1);
    let tabs = &snapshot.workspaces[0].areas[0].tabs;
    assert_eq!(tabs[0].stack.as_ref().unwrap().name, "Stack 0-0");
    assert_eq!(tabs[3].stack.as_ref().unwrap().name, "Stack 0-1");
    assert_eq!(tabs[3].stack.as_ref().unwrap().color, "#bf616a");
}

#[test]
fn session_restore_removing_member_dissolves_only_its_singleton_stack() {
    let mut terminal = restored_terminal();
    let removed = terminal.tabs[0].id;
    let survivor = terminal.tabs[1].id;
    let stack = terminal.tab_stacks.stack_of(removed).unwrap();
    assert!(terminal.take_tab(terminal.focus, 0).is_some());
    let areas: Vec<Vec<_>> = terminal
        .all_group_tabs()
        .iter()
        .map(|(_, _, tabs)| tabs.iter().map(|tab| tab.id).collect())
        .collect();
    terminal.tab_stacks.prune(&areas);
    assert!(terminal.tab_stacks.get(stack).is_none());
    assert!(terminal.tab_stacks.stack_of(survivor).is_none());
    assert_eq!(terminal.tab_stacks.stacks.len(), 3);
    assert_eq!(terminal.active, 0);
    let saved = validated(terminal.saved_window().unwrap());
    let area = saved.workspaces[1]
        .areas
        .iter()
        .find(|area| area.id == 1)
        .unwrap();
    assert!(area.tabs[0].stack.is_none());
    assert_eq!(area.tabs[0].alias.as_deref(), Some("host-1-1-1"));
}

#[test]
fn session_restore_geometry_adds_second_row_only_for_active_stack() {
    let mut terminal = restored_terminal();
    terminal.switch_workspace(0);
    let check = |terminal: &Terminal, id, rows: f32| {
        let area = terminal
            .group_areas()
            .into_iter()
            .find(|area| area.id == id)
            .unwrap();
        let expected = ((chrome::tab_rows_total_height(terminal.scale, rows > 1.0) + ROW_GAP)
            * terminal.scale)
            .round();
        assert!((area.panes.y - area.area.y - expected).abs() < 0.001);
        assert!((area.area.h - area.panes.h - expected).abs() < 0.001);
    };
    check(&terminal, 0, 2.0);
    check(&terminal, 1, 1.0);
    terminal.set_active_of(0, 2);
    terminal.set_active_of(1, 0);
    check(&terminal, 0, 1.0);
    check(&terminal, 1, 2.0);
    terminal.focus_group(1);
    check(&terminal, 0, 1.0);
    check(&terminal, 1, 2.0);
}
