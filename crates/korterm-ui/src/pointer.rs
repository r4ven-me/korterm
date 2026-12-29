//! Mouse selection, copy, select-all and the right-click menu.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use alacritty_terminal::index::Side;
use alacritty_terminal::selection::SelectionType;
use gtk4::prelude::*;
use gtk4::{gdk, gio};

use crate::settings::CopyOnSelect;
use crate::{input, mouse, PasteTarget, Shared, Terminal};

/// A pane held by a reported press. The tab is kept by stable id, not by its current index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StableMouseTarget {
    group: usize,
    tab: u64,
    pane: usize,
}

/// A press that was reported to the terminal instead of starting a local selection.
#[derive(Debug, Clone, Copy)]
struct ReportedMouse {
    target: StableMouseTarget,
    button: mouse::Button,
    cell: Option<(usize, usize)>,
}

/// Installs mouse handlers on `area`, attaches the context menu to `menu_parent`, and registers
/// the copy, paste, and select-all actions on `window`.
pub fn install(
    area: &gtk4::GLArea,
    menu_parent: &impl IsA<gtk4::Widget>,
    window: &gtk4::ApplicationWindow,
    terminal: Shared,
) {
    let window_handle = window.clone();
    let origin = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
    let started = Rc::new(Cell::new(false));
    // Index of the split whose divider is being dragged, if a drag started on one.
    let dragging = Rc::new(Cell::new(None::<usize>));
    // Index of the line between two groups being dragged, if a drag started on one.
    let group_dragging = Rc::new(Cell::new(None::<usize>));
    // Pane whose scrollbar is being dragged, if the drag started on one.
    let scrolling = Rc::new(Cell::new(None::<usize>));
    // Where the thumb was held, in device pixels below its top edge.
    let grab = Rc::new(Cell::new(0.0_f32));
    // A press sent to a program that enabled mouse reporting, kept until the release.
    let mouse_press = Rc::new(Cell::new(None::<ReportedMouse>));

    let drag = gtk4::GestureDrag::new();
    drag.set_button(gdk::BUTTON_PRIMARY);
    {
        let origin = Rc::clone(&origin);
        let started = Rc::clone(&started);
        let dragging = Rc::clone(&dragging);
        let scrolling = Rc::clone(&scrolling);
        let grab = Rc::clone(&grab);
        let group_dragging = Rc::clone(&group_dragging);
        let mouse_press = Rc::clone(&mouse_press);
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        drag.connect_drag_begin(move |_, x, y| {
            origin.set((x, y));
            started.set(false);
            group_dragging.set(None);
            if mouse_press.get().is_some() {
                return;
            }
            // A line between groups is dragged to resize them without shifting focus first.
            let group_divider = {
                let t = terminal.borrow();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                let divider = crate::group_divider_at(&t, px, py);
                if let Some(divider) = divider {
                    t.divider_dragging.set(Some(divider.vertical));
                }
                divider
            };
            if let Some(divider) = group_divider {
                group_dragging.set(Some(divider.index));
                dragging.set(None);
                let cursor = if divider.vertical {
                    "col-resize"
                } else {
                    "row-resize"
                };
                area.set_cursor(gdk::Cursor::from_name(cursor, None).as_ref());
                return;
            }
            // A press in another group's area makes that group the focused one. The rows are
            // updated after the borrow of the terminal ends.
            let focus_changed = {
                let mut t = terminal.borrow_mut();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                match t.group_at(px, py) {
                    Some(group) if group != t.focus => {
                        t.focus_group(group);
                        true
                    }
                    _ => false,
                }
            };
            if focus_changed {
                gtk4::prelude::ActionGroupExt::activate_action(
                    &window_handle,
                    "refresh-rows",
                    None,
                );
            }
            let t = terminal.borrow();
            let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
            // The scrollbar strip takes the press before selection or dividers do.
            if let Some(id) = t.hovered_pane {
                if let Some(bar) = crate::scrollbar_of(&t, id) {
                    if bar.strip.contains(px, py) {
                        scrolling.set(Some(id));
                        t.bar_dragging.set(true);
                        dragging.set(None);
                        area.set_cursor(gdk::Cursor::from_name("grabbing", None).as_ref());
                        if bar.thumb.contains(px, py) {
                            // Held where it is: it follows the pointer without jumping.
                            grab.set(py - bar.thumb.y);
                        } else {
                            // A press on the track first moves the thumb under the pointer. At
                            // the ends the thumb stops short of the pointer, so the grab is
                            // measured from where it actually landed.
                            scroll_bar_to(&t, id, &bar, py - bar.thumb.h / 2.0);
                            let landed = crate::scrollbar_of(&t, id).unwrap_or(bar);
                            grab.set(py - landed.thumb.y);
                        }
                        area.queue_render();
                        return;
                    }
                }
            }
            let pane_divider = crate::divider_at(&t, px, py);
            if let Some(divider) = pane_divider {
                dragging.set(Some(divider.index));
                t.divider_dragging.set(Some(divider.vertical));
                let cursor = if divider.vertical {
                    "col-resize"
                } else {
                    "row-resize"
                };
                drop(t);
                area.set_cursor(gdk::Cursor::from_name(cursor, None).as_ref());
            } else {
                dragging.set(None);
            }
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let origin = Rc::clone(&origin);
        let started = Rc::clone(&started);
        let dragging = Rc::clone(&dragging);
        let scrolling = Rc::clone(&scrolling);
        let grab = Rc::clone(&grab);
        let group_dragging = Rc::clone(&group_dragging);
        let mouse_press = Rc::clone(&mouse_press);
        let area = area.clone();
        let window_drag = window.clone();
        drag.connect_drag_update(move |drag, dx, dy| {
            let (x0, y0) = origin.get();
            if let Some(index) = group_dragging.get() {
                let mut t = terminal.borrow_mut();
                let (px, py) = ((x0 + dx) as f32 * t.scale, (y0 + dy) as f32 * t.scale);
                crate::drag_group_divider(&mut t, index, px, py);
                drop(t);
                gtk4::prelude::ActionGroupExt::activate_action(
                    &window_drag,
                    "reposition-rows",
                    None,
                );
                area.queue_render();
                return;
            }
            if let Some(id) = scrolling.get() {
                let t = terminal.borrow();
                let y = (y0 + dy) as f32 * t.scale;
                if let Some(bar) = crate::scrollbar_of(&t, id) {
                    scroll_bar_to(&t, id, &bar, y - grab.get());
                }
                drop(t);
                area.queue_render();
                return;
            }
            if let Some(index) = dragging.get() {
                let mut t = terminal.borrow_mut();
                let (px, py) = ((x0 + dx) as f32 * t.scale, (y0 + dy) as f32 * t.scale);
                crate::drag_divider(&mut t, index, px, py);
                drop(t);
                area.queue_render();
                return;
            }
            if let Some(mut reported) = mouse_press.get() {
                let t = terminal.borrow();
                let (px, py) = ((x0 + dx) as f32 * t.scale, (y0 + dy) as f32 * t.scale);
                let Some(target) = resolve_mouse_target(&t, reported.target) else {
                    mouse_press.set(None);
                    drop(t);
                    area.queue_render();
                    return;
                };
                match mouse_cell_for_target(&t, target, px, py) {
                    Some((row, col)) => {
                        if reported.cell != Some((row, col)) {
                            if let Some(session) = t.session_of(target) {
                                if let Some(bytes) = mouse::motion_bytes(
                                    session,
                                    Some(reported.button),
                                    mouse_modifiers(drag.current_event_state()),
                                    col,
                                    row,
                                ) {
                                    session.write(bytes);
                                    reported.cell = Some((row, col));
                                    mouse_press.set(Some(reported));
                                }
                            }
                        }
                    }
                    None => mouse_press.set(None),
                }
                drop(t);
                area.queue_render();
                return;
            }
            let t = terminal.borrow();
            let Some((row, col, side)) = cell_at(&t, x0 + dx, y0 + dy) else {
                return;
            };
            if started.get() {
                t.session().update_selection(row, col, side);
            } else if let Some((r0, c0, s0)) = cell_at(&t, x0, y0) {
                t.session()
                    .start_selection(SelectionType::Simple, r0, c0, s0);
                t.session().update_selection(row, col, side);
                started.set(true);
            }
            area.queue_render();
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let origin = Rc::clone(&origin);
        let started = Rc::clone(&started);
        let dragging = Rc::clone(&dragging);
        let scrolling = Rc::clone(&scrolling);
        let group_dragging = Rc::clone(&group_dragging);
        let mouse_press = Rc::clone(&mouse_press);
        let area = area.clone();
        drag.connect_drag_end(move |drag, dx, dy| {
            if group_dragging.take().is_some() || dragging.take().is_some() {
                let (x0, y0) = origin.get();
                let mut t = terminal.borrow_mut();
                t.divider_dragging.set(None);
                let (px, py) = ((x0 + dx) as f32 * t.scale, (y0 + dy) as f32 * t.scale);
                if px >= 0.0 && py >= 0.0 && px < t.viewport[0] && py < t.viewport[1] {
                    t.pointer_at = Some((px, py));
                    crate::sync_pointer_cursor_px(&area, &t, px, py, drag.current_event_state());
                } else {
                    t.pointer_at = None;
                    area.set_cursor(gdk::Cursor::from_name("text", None).as_ref());
                }
                return;
            }
            if scrolling.take().is_some() {
                {
                    let mut t = terminal.borrow_mut();
                    t.bar_dragging.set(false);
                    t.bar_hot = false;
                }
                area.set_cursor(gdk::Cursor::from_name("pointer", None).as_ref());
                area.queue_render();
                return;
            }
            if mouse_press
                .get()
                .is_some_and(|reported| reported.button == mouse::Button::Left)
            {
                let (x0, y0) = origin.get();
                release_reported(
                    &terminal,
                    &mouse_press,
                    mouse::Button::Left,
                    drag.current_event_state(),
                    x0 + dx,
                    y0 + dy,
                );
                return;
            }
            if !started.get() {
                return;
            }
            copy_finished_selection(&area, &terminal.borrow());
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let dragging = Rc::clone(&dragging);
        let scrolling = Rc::clone(&scrolling);
        let group_dragging = Rc::clone(&group_dragging);
        let mouse_press = Rc::clone(&mouse_press);
        let area = area.clone();
        drag.connect_cancel(move |gesture, _| {
            let state = gesture.current_event_state();
            release_reported_at_pointer(&terminal, &mouse_press, mouse::Button::Left, state);
            group_dragging.set(None);
            dragging.set(None);
            let was_scrolling = scrolling.take().is_some();
            {
                let mut t = terminal.borrow_mut();
                t.bar_dragging.set(false);
                t.bar_hot = false;
                t.divider_dragging.set(None);
            }
            let t = terminal.borrow();
            if let Some((px, py)) = t.pointer_at {
                crate::sync_pointer_cursor_px(&area, &t, px, py, state);
            } else {
                area.set_cursor(gdk::Cursor::from_name("text", None).as_ref());
            }
            drop(t);
            if was_scrolling {
                crate::start_bar_fade(&area, &terminal);
            }
            area.queue_render();
        });
    }
    area.add_controller(drag);

    let window_click = window.clone();
    let click = gtk4::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        let area = area.clone();
        click.connect_pressed(move |gesture, n_press, x, y| {
            // A press focuses the pane under the pointer before anything else happens there.
            // Keyboard input follows the pointer back to the terminal, away from the search field.
            area.grab_focus();
            release_any_reported(&terminal, &mouse_press, gesture.current_event_state());
            let on_group_divider = {
                let t = terminal.borrow();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                crate::group_divider_at(&t, px, py).is_some()
            };
            if on_group_divider {
                if n_press == 2 {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    let mut t = terminal.borrow_mut();
                    t.arrangement.equalize();
                    crate::clamp_group_ratios(&mut t);
                    crate::fit_grid(&mut t);
                    drop(t);
                    gtk4::prelude::ActionGroupExt::activate_action(
                        &window_click,
                        "reposition-rows",
                        None,
                    );
                    let t = terminal.borrow();
                    crate::sync_pointer_cursor_px(
                        &area,
                        &t,
                        x as f32 * t.scale,
                        y as f32 * t.scale,
                        gesture.current_event_state(),
                    );
                    drop(t);
                    area.queue_render();
                }
                return;
            }
            // A double click on a divider equalizes every pane in its tab (focused or not).
            if n_press == 2 {
                let (on_pane_divider, focus_changed) = {
                    let mut t = terminal.borrow_mut();
                    let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                    if crate::pane_divider_at(&t, px, py).is_some() {
                        let focus_changed = match t.group_at(px, py) {
                            Some(group) if group != t.focus => {
                                t.focus_group(group);
                                true
                            }
                            _ => false,
                        };
                        let active = t.active;
                        t.tabs[active].layout.equalize();
                        crate::fit_grid(&mut t);
                        (true, focus_changed)
                    } else {
                        (false, false)
                    }
                };
                if on_pane_divider {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    if focus_changed {
                        gtk4::prelude::ActionGroupExt::activate_action(
                            &window_click,
                            "refresh-rows",
                            None,
                        );
                    }
                    let t = terminal.borrow();
                    crate::sync_pointer_cursor_px(
                        &area,
                        &t,
                        x as f32 * t.scale,
                        y as f32 * t.scale,
                        gesture.current_event_state(),
                    );
                    drop(t);
                    area.queue_render();
                    return;
                }
            }
            // The group and the pane under the press take the focus, before the press is handled.
            let focus_changed = {
                let mut t = terminal.borrow_mut();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                crate::focus_at(&mut t, px, py)
            };
            if focus_changed {
                gtk4::prelude::ActionGroupExt::activate_action(&window_click, "refresh-rows", None);
            }
            let state = gesture.current_event_state();
            if !state.contains(gdk::ModifierType::SHIFT_MASK) {
                let reported = {
                    let t = terminal.borrow();
                    let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                    if ui_chrome_at(&t, px, py) {
                        None
                    } else {
                        mouse_cell_at(&t, px, py).and_then(|(target, row, col)| {
                            let session = t.session_of(target)?;
                            let bytes = mouse::press_bytes(
                                session,
                                mouse::Button::Left,
                                mouse_modifiers(state),
                                col,
                                row,
                            )?;
                            session.write(bytes);
                            stable_mouse_target(&t, target).map(|target| (target, row, col))
                        })
                    }
                };
                if let Some((target, row, col)) = reported {
                    mouse_press.set(Some(ReportedMouse {
                        target,
                        button: mouse::Button::Left,
                        cell: Some((row, col)),
                    }));
                    return;
                }
            }
            let t = terminal.borrow();
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            if ctrl && t.behavior.link_url {
                if let Some(url) = link_at(&t, x, y) {
                    open_url(&url);
                    return;
                }
            }
            t.session().clear_selection();
            // Double click selects a word, triple click the whole line.
            if n_press == 2 || n_press == 3 {
                if let Some((row, col, side)) = cell_at(&t, x, y) {
                    let kind = if n_press == 3 {
                        SelectionType::Lines
                    } else {
                        SelectionType::Semantic
                    };
                    t.session().start_selection(kind, row, col, side);
                    t.session().update_selection(row, col, side);
                    // A double click on blank space selects nothing: no highlighted empty cells.
                    if t.session()
                        .selected_text()
                        .is_some_and(|text| text.trim().is_empty())
                    {
                        t.session().clear_selection();
                    } else {
                        copy_finished_selection(&area, &t);
                    }
                }
            }
            area.queue_render();
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        click.connect_released(move |gesture, _, x, y| {
            release_reported(
                &terminal,
                &mouse_press,
                mouse::Button::Left,
                gesture.current_event_state(),
                x,
                y,
            );
        });
    }
    area.add_controller(click);

    let menu = context_menu(menu_parent);
    {
        // While the menu is open the terminal's cursor stays steady.
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        menu.connect_closed(move |_| {
            {
                let mut t = terminal.borrow_mut();
                t.popup_open = false;
                t.blink_on = true;
                t.blink_started = Instant::now();
                // Hover events were skipped while the menu was open; the next motion refreshes.
                t.bar_hot = false;
            }
            // The scrollbar track was held hidden while the menu was open; fade it back to
            // whatever the pointer position now asks for.
            crate::start_bar_fade(&area, &terminal);
            area.queue_render();
        });
    }
    let middle = gtk4::GestureClick::new();
    middle.set_button(gdk::BUTTON_MIDDLE);
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        let area = area.clone();
        let window = window.clone();
        middle.connect_pressed(move |gesture, _, x, y| {
            let state = gesture.current_event_state();
            release_any_reported(&terminal, &mouse_press, state);
            let on_divider = {
                let t = terminal.borrow();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                crate::group_divider_at(&t, px, py).is_some()
                    || crate::pane_divider_at(&t, px, py).is_some()
            };
            if on_divider {
                return;
            }
            // The pane that is pasted into takes the focus, as with a click.
            let focus_changed = {
                let mut t = terminal.borrow_mut();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                crate::focus_at(&mut t, px, py)
            };
            if focus_changed {
                gtk4::prelude::ActionGroupExt::activate_action(&window, "refresh-rows", None);
            }
            if !state.contains(gdk::ModifierType::SHIFT_MASK) {
                let reported = {
                    let t = terminal.borrow();
                    let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                    if ui_chrome_at(&t, px, py) {
                        None
                    } else {
                        mouse_cell_at(&t, px, py).and_then(|(target, row, col)| {
                            let session = t.session_of(target)?;
                            let bytes = mouse::press_bytes(
                                session,
                                mouse::Button::Middle,
                                mouse_modifiers(state),
                                col,
                                row,
                            )?;
                            session.write(bytes);
                            stable_mouse_target(&t, target).map(|target| (target, row, col))
                        })
                    }
                };
                if let Some((target, row, col)) = reported {
                    mouse_press.set(Some(ReportedMouse {
                        target,
                        button: mouse::Button::Middle,
                        cell: Some((row, col)),
                    }));
                    return;
                }
            }
            crate::paste_primary(&area, Rc::clone(&terminal), x, y);
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        middle.connect_released(move |gesture, _, x, y| {
            release_reported(
                &terminal,
                &mouse_press,
                mouse::Button::Middle,
                gesture.current_event_state(),
                x,
                y,
            );
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        middle.connect_stopped(move |gesture| {
            release_reported_at_pointer(
                &terminal,
                &mouse_press,
                mouse::Button::Middle,
                gesture.current_event_state(),
            );
        });
    }
    area.add_controller(middle);

    let right = gtk4::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        let area = area.downgrade();
        let menu = menu.downgrade();
        let menu_parent = menu_parent.upcast_ref::<gtk4::Widget>().downgrade();
        let window = window.clone();
        right.connect_pressed(move |gesture, _, x, y| {
            let state = gesture.current_event_state();
            release_any_reported(&terminal, &mouse_press, state);
            let on_divider = {
                let t = terminal.borrow();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                crate::group_divider_at(&t, px, py).is_some()
                    || crate::pane_divider_at(&t, px, py).is_some()
            };
            if on_divider {
                return;
            }
            // The pane under the pointer takes the focus, so the menu acts on it.
            let focus_changed = {
                let mut t = terminal.borrow_mut();
                let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                crate::focus_at(&mut t, px, py)
            };
            if focus_changed {
                gtk4::prelude::ActionGroupExt::activate_action(&window, "refresh-rows", None);
            }
            if !state.contains(gdk::ModifierType::SHIFT_MASK) {
                let reported = {
                    let t = terminal.borrow();
                    let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
                    if ui_chrome_at(&t, px, py) {
                        None
                    } else {
                        mouse_cell_at(&t, px, py).and_then(|(target, row, col)| {
                            let session = t.session_of(target)?;
                            let bytes = mouse::press_bytes(
                                session,
                                mouse::Button::Right,
                                mouse_modifiers(state),
                                col,
                                row,
                            )?;
                            session.write(bytes);
                            stable_mouse_target(&t, target).map(|target| (target, row, col))
                        })
                    }
                };
                if let Some((target, row, col)) = reported {
                    mouse_press.set(Some(ReportedMouse {
                        target,
                        button: mouse::Button::Right,
                        cell: Some((row, col)),
                    }));
                    if focus_changed {
                        if let Some(area) = area.upgrade() {
                            area.queue_render();
                        }
                    }
                    return;
                }
            }
            let (Some(area), Some(menu), Some(menu_parent)) =
                (area.upgrade(), menu.upgrade(), menu_parent.upgrade())
            else {
                return;
            };
            // Filled on each press, so the profile list and the current profile are up to date.
            fill_context_menu(&menu, &window, &terminal);
            {
                let mut t = terminal.borrow_mut();
                t.popup_open = true;
                t.blink_on = true;
                t.blink_started = Instant::now();
            }
            let rect = popover_rect(&area, &menu_parent, x, y);
            menu.set_pointing_to(Some(&rect));
            area.queue_render();
            menu.popup();
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        right.connect_released(move |gesture, _, x, y| {
            release_reported(
                &terminal,
                &mouse_press,
                mouse::Button::Right,
                gesture.current_event_state(),
                x,
                y,
            );
        });
    }
    {
        let terminal = Rc::clone(&terminal);
        let mouse_press = Rc::clone(&mouse_press);
        right.connect_stopped(move |gesture| {
            release_reported_at_pointer(
                &terminal,
                &mouse_press,
                mouse::Button::Right,
                gesture.current_event_state(),
            );
        });
    }
    area.add_controller(right);

    add_action(window, "copy", {
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        move || copy_selection(&area, &terminal.borrow(), false)
    });
    add_action(window, "select-all", {
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        move || {
            terminal.borrow().session().select_all();
            area.queue_render();
        }
    });

    add_action(window, "paste", {
        let terminal = Rc::clone(&terminal);
        let area = area.clone();
        move || {
            // The context menu has closed, so GTK may have restored focus to the search field.
            // Return it synchronously, before reading the clipboard or opening a confirmation.
            area.grab_focus();
            crate::paste(&area, Rc::clone(&terminal));
        }
    });
}

pub(crate) fn mouse_modifiers(state: gdk::ModifierType) -> mouse::Modifiers {
    mouse::Modifiers {
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
    }
}

/// Mouse cell under a device-pixel point, with the pane it belongs to.
pub(crate) fn mouse_cell_at(t: &Terminal, px: f32, py: f32) -> Option<(PasteTarget, usize, usize)> {
    let target = t.pane_target_at(px, py)?;
    let (row, col) = mouse_cell_for_target(t, target, px, py)?;
    Some((target, row, col))
}

/// Mouse cell for a known pane. Points outside the pane are clamped to its edge.
pub(crate) fn mouse_cell_for_target(
    t: &Terminal,
    target: PasteTarget,
    px: f32,
    py: f32,
) -> Option<(usize, usize)> {
    let rect = pane_rect_for_target(t, target)?;
    let metrics = crate::metrics_at(t, pane_points_for_target(t, target)?)?;
    let pad = (t.behavior.padding * t.scale).round();
    let col_f = (px - rect.x - pad) / metrics.width;
    let row_f = (py - rect.y - pad) / metrics.height;
    let session = t.session_of(target)?;
    let (columns, lines) = session.with_term(|term| {
        (
            alacritty_terminal::grid::Dimensions::columns(term),
            alacritty_terminal::grid::Dimensions::screen_lines(term),
        )
    });
    let col = (col_f.max(0.0) as usize).min(columns.saturating_sub(1));
    let skip_top = crate::pane_replay_skip_top(t, target.group, target.pane, rect);
    let row = (row_f.max(0.0) as usize)
        .saturating_add(skip_top)
        .min(lines.saturating_sub(1));
    Some((row, col))
}

fn stable_mouse_target(t: &Terminal, target: PasteTarget) -> Option<StableMouseTarget> {
    let tab = t.tabs_ref(target.group)?.get(target.tab)?;
    Some(StableMouseTarget {
        group: target.group,
        tab: tab.id,
        pane: target.pane,
    })
}

fn resolve_mouse_target(t: &Terminal, target: StableMouseTarget) -> Option<PasteTarget> {
    let tabs = t.tabs_ref(target.group)?;
    let tab = tabs.iter().position(|tab| tab.id == target.tab)?;
    Some(PasteTarget {
        group: target.group,
        tab,
        pane: target.pane,
    })
}

fn pane_rect_for_target(t: &Terminal, target: PasteTarget) -> Option<crate::layout::Rect> {
    let area = t
        .group_areas()
        .into_iter()
        .find(|area| area.id == target.group)?;
    let tab = t.tabs_ref(target.group)?.get(target.tab)?;
    let (panes, _) = tab.layout.layout(area.panes, t.behavior.divider_width);
    panes
        .into_iter()
        .find(|(pane, _)| *pane == target.pane)
        .map(|(_, rect)| rect)
}

fn pane_points_for_target(t: &Terminal, target: PasteTarget) -> Option<f32> {
    t.tabs_ref(target.group)?
        .get(target.tab)?
        .panes
        .iter()
        .find(|pane| pane.id == target.pane)
        .map(|pane| pane.points)
}

/// Dividers and the scrollbar stay local even while a program reads mouse events.
pub(crate) fn ui_chrome_at(t: &Terminal, px: f32, py: f32) -> bool {
    if crate::group_divider_at(t, px, py).is_some() || crate::pane_divider_at(t, px, py).is_some() {
        return true;
    }
    crate::pane_at(t, px, py)
        .and_then(|(id, _)| crate::scrollbar_of(t, id))
        .is_some_and(|bar| bar.strip.contains(px, py))
}

/// Clears a press whose release was lost before a new press is handled.
fn release_any_reported(
    terminal: &Shared,
    reported: &Rc<Cell<Option<ReportedMouse>>>,
    state: gdk::ModifierType,
) {
    let Some(press) = reported.get() else {
        return;
    };
    release_reported_at_pointer(terminal, reported, press.button, state);
}

fn release_reported(
    terminal: &Shared,
    reported: &Rc<Cell<Option<ReportedMouse>>>,
    button: mouse::Button,
    state: gdk::ModifierType,
    x: f64,
    y: f64,
) {
    let Some(press) = take_reported(reported, button) else {
        return;
    };
    let t = terminal.borrow();
    let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
    release_reported_px(&t, press, button, state, px, py);
}

/// Releases a reported press at the last pointer position when the gesture is cancelled.
fn release_reported_at_pointer(
    terminal: &Shared,
    reported: &Rc<Cell<Option<ReportedMouse>>>,
    button: mouse::Button,
    state: gdk::ModifierType,
) {
    let Some(press) = take_reported(reported, button) else {
        return;
    };
    let t = terminal.borrow();
    let Some((px, py)) = t.pointer_at else {
        return;
    };
    release_reported_px(&t, press, button, state, px, py);
}

fn take_reported(
    reported: &Rc<Cell<Option<ReportedMouse>>>,
    button: mouse::Button,
) -> Option<ReportedMouse> {
    let press = reported.get()?;
    if press.button != button {
        return None;
    }
    reported.set(None);
    Some(press)
}

fn release_reported_px(
    t: &Terminal,
    press: ReportedMouse,
    button: mouse::Button,
    state: gdk::ModifierType,
    px: f32,
    py: f32,
) {
    let Some(target) = resolve_mouse_target(t, press.target) else {
        return;
    };
    let Some((row, col)) = mouse_cell_for_target(t, target, px, py) else {
        return;
    };
    let Some(session) = t.session_of(target) else {
        return;
    };
    if let Some(bytes) = mouse::release_bytes(session, button, mouse_modifiers(state), col, row) {
        session.write(bytes);
    }
}

fn copy_finished_selection(area: &gtk4::GLArea, t: &Terminal) {
    match t.behavior.copy_on_select {
        CopyOnSelect::Off => {}
        CopyOnSelect::Primary => copy_selection(area, t, true),
        CopyOnSelect::Clipboard => {
            // Keep the X11 primary selection useful for middle-click paste while also honoring
            // the explicit request to copy into the regular clipboard.
            copy_selection(area, t, true);
            copy_selection(area, t, false);
        }
    }
}

/// Copies the selection to the clipboard, or to the primary selection if `primary`.
pub fn copy_selection(area: &gtk4::GLArea, t: &Terminal, primary: bool) {
    let Some(text) = t.session().selected_text() else {
        return;
    };
    let text = if t.behavior.trim_trailing_spaces {
        input::trim_trailing_spaces(&text)
    } else {
        text
    };
    // An empty selection must not overwrite what is already on the clipboard.
    if text.is_empty() {
        return;
    }
    let clipboard = if primary {
        area.display().primary_clipboard()
    } else {
        area.clipboard()
    };
    clipboard.set_text(&text);
}

/// Http or https URL under a point in the widget, if any.
fn link_at(t: &Terminal, x: f64, y: f64) -> Option<String> {
    let (row, col, _) = cell_at(t, x, y)?;
    input::url_at(&t.session().viewport_line(row), col)
}

/// Opens `url` with the desktop's default handler. Failures are only logged.
fn open_url(url: &str) {
    if let Err(err) = gio::AppInfo::launch_default_for_uri(url, None::<&gio::AppLaunchContext>) {
        eprintln!(
            "korterm: {} {url:?}: {err}",
            crate::i18n::text("cannot open", "не удалось открыть")
        );
    }
}

/// Cell under a point in the widget, as viewport row, column and the side of the cell.
/// Coordinates are logical pixels relative to the `GLArea`.
fn cell_at(t: &Terminal, x: f64, y: f64) -> Option<(usize, usize, Side)> {
    let (px, py) = (x as f32 * t.scale, y as f32 * t.scale);
    let (id, rect) = crate::pane_at(t, px, py)?;
    let metrics = crate::metrics_at(t, crate::pane_points(t, id)?)?;
    let pad = (t.behavior.padding * t.scale).round();
    let col_f = (px - rect.x - pad) / metrics.width;
    let row_f = (py - rect.y - pad) / metrics.height;
    let session = t.tabs[t.active].pane(id)?;
    let (columns, lines) = session.with_term(|term| {
        (
            alacritty_terminal::grid::Dimensions::columns(term),
            alacritty_terminal::grid::Dimensions::screen_lines(term),
        )
    });
    let col = (col_f.max(0.0) as usize).min(columns.saturating_sub(1));
    let skip_top = crate::pane_replay_skip_top(t, t.focus, id, rect);
    let row = (row_f.max(0.0) as usize)
        .saturating_add(skip_top)
        .min(lines.saturating_sub(1));
    let side = if col_f.fract() < 0.5 {
        Side::Left
    } else {
        Side::Right
    };
    Some((row, col, side))
}

fn context_menu(parent: &impl IsA<gtk4::Widget>) -> gtk4::Popover {
    let menu = gtk4::Popover::new();
    menu.set_parent(parent);
    menu.set_has_arrow(false);
    menu.set_autohide(true);
    let weak = menu.downgrade();
    parent.connect_destroy(move |_| {
        if let Some(menu) = weak.upgrade() {
            if menu.parent().is_some() {
                menu.unparent();
            }
        }
    });
    menu
}

fn popover_rect(
    area: &gtk4::GLArea,
    parent: &impl IsA<gtk4::Widget>,
    x: f64,
    y: f64,
) -> gdk::Rectangle {
    let (px, py) = area
        .compute_point(parent, &gtk4::graphene::Point::new(x as f32, y as f32))
        .map(|point| (f64::from(point.x()), f64::from(point.y())))
        .unwrap_or((x, y));
    gdk::Rectangle::new(px.round() as i32, py.round() as i32, 1, 1)
}

/// One actionable entry of the terminal context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ContextItem {
    label: String,
    icon: &'static str,
    action: String,
    active: bool,
}

/// Submenus stay as direct actions while the list is short. A longer list occupies one entry in
/// the main menu and opens beside it, so the terminal menu does not grow without bound.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ContextEntry {
    Action(ContextItem),
    Submenu {
        label: String,
        items: Vec<ContextItem>,
    },
}

fn context_item(label: &str, icon: &'static str, action: &str) -> ContextEntry {
    ContextEntry::Action(ContextItem {
        label: label.to_string(),
        icon,
        action: action.to_string(),
        active: false,
    })
}

/// Pure presentation rule for submenu choices.
fn prompt_entries(prompts: &[korterm_ai::prompts::Prompt]) -> Vec<ContextEntry> {
    let items: Vec<_> = prompts
        .iter()
        .take(korterm_ai::prompts::MAX_PROMPTS)
        .enumerate()
        .map(|(index, prompt)| ContextItem {
            label: prompt.title.clone(),
            icon: "korterm-tabler-sparkles-symbolic",
            action: format!("win.ai-prompt-{index}"),
            active: false,
        })
        .collect();
    if items.len() <= 3 {
        return items.into_iter().map(ContextEntry::Action).collect();
    }
    vec![ContextEntry::Submenu {
        label: crate::i18n::text("AI prompts", "AI-промпты").to_string(),
        items,
    }]
}

/// The entries of the context menu. Profile choices are refreshed whenever the menu opens.
fn context_items(terminal: &Shared) -> Vec<ContextEntry> {
    let mut items = vec![
        context_item(
            crate::i18n::text("Copy", "Копировать"),
            "korterm-tabler-copy-symbolic",
            "win.copy",
        ),
        context_item(
            crate::i18n::text("Paste", "Вставить"),
            "korterm-tabler-clipboard-symbolic",
            "win.paste",
        ),
        context_item(
            crate::i18n::text("Select All", "Выделить всё"),
            "korterm-tabler-select-all-symbolic",
            "win.select-all",
        ),
    ];
    if !terminal.borrow().session().is_replay() {
        items.push(context_item(
            crate::i18n::text("Clear scrollback", "Очистить историю"),
            "korterm-tabler-clear-all-symbolic",
            "win.clear-scrollback",
        ));
    }
    items.extend([
        context_item(
            crate::i18n::text("New tab", "Новая вкладка"),
            "korterm-tabler-square-plus-symbolic",
            "win.new-tab",
        ),
        context_item(
            crate::i18n::text("Split one above another", "Разделить по вертикали"),
            "korterm-tabler-layout-rows-symbolic",
            "win.split-stack",
        ),
        context_item(
            crate::i18n::text("Split side by side", "Разделить по горизонтали"),
            "korterm-tabler-columns-2-symbolic",
            "win.split-side",
        ),
    ]);
    // Swapping panes only makes sense with several, and only towards a side that has a neighbour.
    for (english, russian, icon, action, side) in [
        (
            "Swap pane up",
            "Переместить панель вверх",
            "korterm-tabler-arrow-up-symbolic",
            "win.swap-pane-up",
            crate::layout::Side::Top,
        ),
        (
            "Swap pane down",
            "Переместить панель вниз",
            "korterm-tabler-arrow-down-symbolic",
            "win.swap-pane-down",
            crate::layout::Side::Bottom,
        ),
        (
            "Swap pane left",
            "Переместить панель влево",
            "korterm-tabler-arrow-left-symbolic",
            "win.swap-pane-left",
            crate::layout::Side::Left,
        ),
        (
            "Swap pane right",
            "Переместить панель вправо",
            "korterm-tabler-arrow-right-symbolic",
            "win.swap-pane-right",
            crate::layout::Side::Right,
        ),
    ] {
        if crate::has_pane_beside(&terminal.borrow(), side) {
            items.push(context_item(
                crate::i18n::text(english, russian),
                icon,
                action,
            ));
        }
    }
    // Killing is for a pane that hangs, so it is offered only where other panes keep the tab open.
    if crate::has_several_panes(&terminal.borrow()) {
        items.push(context_item(
            crate::i18n::text("Kill pane", "Завершить панель"),
            "korterm-tabler-skull-symbolic",
            "win.kill-pane",
        ));
    }
    let ai_selection = {
        let terminal = terminal.borrow();
        terminal.settings.ai_assistant
            && terminal
                .session()
                .selected_text()
                .is_some_and(|text| !text.is_empty())
    };
    if ai_selection {
        items.push(context_item(
            crate::i18n::text("Add to AI chat", "Добавить в AI-диалог"),
            "korterm-tabler-sparkles-symbolic",
            "win.ai-add-selection",
        ));
        items.push(context_item(
            crate::i18n::text("Save commands with AI", "Сохранить команды через AI"),
            "korterm-tabler-device-floppy-symbolic",
            "win.ai-save-selection-commands",
        ));
        let prompts = crate::settings::config_dir()
            .map(|dir| korterm_ai::prompts::default_path(&dir))
            .and_then(|path| {
                korterm_ai::prompts::Library::load(&path, crate::i18n::is_russian()).ok()
            })
            .unwrap_or_else(|| korterm_ai::prompts::Library::defaults(crate::i18n::is_russian()));
        items.extend(prompt_entries(&prompts.prompts));
    }
    items.push(context_item(
        crate::i18n::text("Preferences…", "Настройки…"),
        "korterm-tabler-settings-symbolic",
        "win.preferences",
    ));
    items
}

fn context_row(entry: &ContextItem) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    if !entry.icon.is_empty() {
        row.append(&crate::tabler_icons::named_image(entry.icon));
    }
    let label = gtk4::Label::new(Some(&entry.label));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    if entry.active {
        label.add_css_class("active-profile");
    }
    row.append(&label);
    row
}

fn run_context_action(
    menu: &gtk4::Popover,
    submenu: Option<&gtk4::Popover>,
    window: &gtk4::ApplicationWindow,
    action: &str,
) {
    if let Some(submenu) = submenu {
        submenu.popdown();
    }
    menu.popdown();
    // The window's own actions are named without the "win." prefix used by menus.
    let name = action.trim_start_matches("win.");
    gtk4::prelude::ActionGroupExt::activate_action(window, name, None);
}

/// Builds icon-bearing buttons and a real nested popover for a submenu list.
fn fill_context_menu(menu: &gtk4::Popover, window: &gtk4::ApplicationWindow, terminal: &Shared) {
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.set_margin_top(4);
    column.set_margin_bottom(4);
    column.set_margin_start(4);
    column.set_margin_end(4);
    for entry in context_items(terminal) {
        match entry {
            ContextEntry::Action(entry) => {
                let button = gtk4::Button::new();
                button.add_css_class("flat");
                button.set_child(Some(&context_row(&entry)));
                let menu = menu.clone();
                let window = window.clone();
                button.connect_clicked(move |_| {
                    run_context_action(&menu, None, &window, &entry.action);
                });
                column.append(&button);
            }
            ContextEntry::Submenu { label, items } => {
                let button = gtk4::MenuButton::new();
                button.add_css_class("flat");
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let label = gtk4::Label::new(Some(&label));
                label.set_xalign(0.0);
                label.set_hexpand(true);
                row.append(&label);
                row.append(&crate::tabler_icons::named_image(
                    "korterm-tabler-chevron-right-symbolic",
                ));
                button.set_child(Some(&row));

                let submenu = gtk4::Popover::new();
                submenu.set_has_arrow(false);
                // Only the outer context menu owns the autohide grab. If the nested popover owned
                // another one, a click outside would dismiss and consume only that nested layer.
                // With one grab, the MenuButton can still toggle this submenu independently, while
                // an outside click closes the outer menu and GTK unmaps the whole child chain.
                submenu.set_autohide(false);
                submenu.set_position(gtk4::PositionType::Right);
                let profiles = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
                profiles.set_margin_top(4);
                profiles.set_margin_bottom(4);
                profiles.set_margin_start(4);
                profiles.set_margin_end(4);
                for entry in items {
                    let profile = gtk4::Button::new();
                    profile.add_css_class("flat");
                    profile.set_child(Some(&context_row(&entry)));
                    let menu = menu.clone();
                    let submenu = submenu.clone();
                    let window = window.clone();
                    profile.connect_clicked(move |_| {
                        run_context_action(&menu, Some(&submenu), &window, &entry.action);
                    });
                    profiles.append(&profile);
                }
                submenu.set_child(Some(&profiles));
                button.set_popover(Some(&submenu));
                column.append(&button);
            }
        }
    }
    menu.set_child(Some(&column));
}

fn add_action(window: &gtk4::ApplicationWindow, name: &str, run: impl Fn() + 'static) {
    let action = gio::SimpleAction::new(name, None);
    action.connect_activate(move |_, _| run());
    window.add_action(&action);
}

/// Scrolls pane `id` so that the thumb's top edge is at device pixel `top`.
fn scroll_bar_to(t: &Terminal, id: usize, bar: &crate::Scrollbar, top: f32) {
    let target = bar.offset_for_top(top);
    if target != bar.offset {
        crate::scroll_pane(
            t,
            crate::PasteTarget {
                group: t.focus,
                tab: t.active,
                pane: id,
            },
            target - bar.offset,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_follow_the_three_direct_four_submenu_rule() {
        let make = |count| {
            (0..count)
                .map(|index| korterm_ai::prompts::Prompt {
                    id: format!("prompt-{index}"),
                    title: format!("Prompt {index}"),
                    text: "Inspect this".to_string(),
                })
                .collect::<Vec<_>>()
        };
        let direct = prompt_entries(&make(3));
        assert_eq!(direct.len(), 3);
        assert!(direct
            .iter()
            .all(|entry| matches!(entry, ContextEntry::Action(_))));

        let submenu = prompt_entries(&make(4));
        let [ContextEntry::Submenu { items, .. }] = submenu.as_slice() else {
            panic!("four prompts must occupy one submenu entry");
        };
        assert_eq!(items.len(), 4);
        assert_eq!(items[3].action, "win.ai-prompt-3");
    }

    fn settle() {
        let context = gtk4::glib::MainContext::default();
        let until = Instant::now() + std::time::Duration::from_millis(150);
        while Instant::now() < until {
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    #[ignore = "requires a GTK display; run separately on the test VM"]
    fn gtk_context_menu_paste_returns_focus_to_terminal() {
        gtk4::init().expect("GTK display");
        let terminal = Rc::new(std::cell::RefCell::new(crate::tests::headless_terminal()));
        let window = gtk4::ApplicationWindow::builder()
            .default_width(400)
            .default_height(300)
            .build();
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let search = gtk4::SearchEntry::new();
        let area = gtk4::GLArea::builder()
            .focusable(true)
            .vexpand(true)
            .build();
        column.append(&search);
        column.append(&area);
        window.set_child(Some(&column));
        install(&area, &column, &window, Rc::clone(&terminal));
        let menu = context_menu(&column);
        fill_context_menu(&menu, &window, &terminal);
        menu.set_pointing_to(Some(&gdk::Rectangle::new(100, 100, 1, 1)));
        window.present();
        settle();
        assert!(search.grab_focus());
        // Use an empty clipboard to verify that focus does not depend on async paste delivery.
        area.clipboard().set_text("");
        menu.popup();
        settle();
        assert!(menu.is_mapped());
        let column = menu.child().unwrap();
        let paste = std::iter::successors(column.first_child(), |row| row.next_sibling())
            .filter_map(|row| row.downcast::<gtk4::Button>().ok())
            .find(|button| {
                button
                    .child()
                    .and_then(|row| row.last_child())
                    .and_downcast::<gtk4::Label>()
                    .is_some_and(|label| label.text() == crate::i18n::text("Paste", "Вставить"))
            })
            .expect("Paste menu item");
        paste.emit_clicked();
        settle();
        assert!(!menu.is_mapped());
        assert_eq!(
            gtk4::prelude::GtkWindowExt::focus(&window),
            Some(area.upcast())
        );
        menu.unparent();
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display; run separately under Xvfb"]
    fn gtk_closing_submenu_closes_context_menu() {
        gtk4::init().expect("GTK display");
        let area = gtk4::GLArea::new();
        let window = gtk4::Window::new();
        window.set_default_size(400, 300);
        window.set_child(Some(&area));
        window.present();
        settle();

        let menu = context_menu(&area);
        let button = gtk4::MenuButton::new();
        let submenu = gtk4::Popover::new();
        submenu.set_autohide(false);
        submenu.set_child(Some(&gtk4::Label::new(Some("submenu"))));
        button.set_popover(Some(&submenu));
        menu.set_child(Some(&button));
        menu.set_pointing_to(Some(&gdk::Rectangle::new(100, 100, 1, 1)));

        menu.popup();
        settle();
        submenu.popup();
        settle();
        assert!(menu.is_mapped());
        assert!(submenu.is_mapped());

        submenu.popdown();
        settle();
        assert!(!submenu.is_mapped());
        assert!(menu.is_mapped(), "a repeated toggle keeps the parent open");

        submenu.popup();
        settle();
        menu.popdown();
        settle();
        assert!(!submenu.is_mapped());
        assert!(
            !menu.is_mapped(),
            "an outside dismiss closes the whole menu"
        );
        assert!(
            !menu.is_mapped(),
            "an outside dismiss closes the whole menu"
        );

        menu.unparent();
        window.close();
    }
}
