//! Shared rounded modal window styling, confirmations, and alerts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, glib};

use crate::i18n::text;

type ConfirmWindowEntry = (glib::WeakRef<gtk4::Window>, glib::WeakRef<gtk4::Window>);

thread_local! {
    static OPEN_COMMAND_CONFIRMS: RefCell<Vec<ConfirmWindowEntry>> =
        const { RefCell::new(Vec::new()) };
}

fn find_command_confirm(parent: &gtk4::Window) -> Option<gtk4::Window> {
    OPEN_COMMAND_CONFIRMS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(p, d)| p.upgrade().is_some() && d.upgrade().is_some());
        dialogs
            .iter()
            .find(|(p, _)| p.upgrade().as_ref() == Some(parent))
            .and_then(|(_, d)| d.upgrade())
    })
}

fn remove_command_confirm(window: &gtk4::Window) {
    OPEN_COMMAND_CONFIRMS.with_borrow_mut(|dialogs| {
        dialogs.retain(|(_, d)| d.upgrade().is_some_and(|w| w != *window));
    });
}

/// Returns `true` when `parent` currently has an open non-modal command confirmation dialog.
pub(crate) fn is_command_confirm_active(parent: &gtk4::Window) -> bool {
    find_command_confirm(parent).is_some()
}

/// Returns `true` when `parent` currently has any visible modal transient dialog open.
pub(crate) fn has_modal_transient(parent: &gtk4::Window) -> bool {
    gtk4::Window::list_toplevels().into_iter().any(|w| {
        w.downcast::<gtk4::Window>().is_ok_and(|win| {
            win.is_visible() && win.is_modal() && win.transient_for().as_ref() == Some(parent)
        })
    })
}

/// Brings any visible modal transient dialog for `parent` to front, returning `true` if found.
pub(crate) fn present_modal_transient(parent: &gtk4::Window) -> bool {
    let found = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk4::Window>().ok())
        .find(|win| {
            win.is_visible() && win.is_modal() && win.transient_for().as_ref() == Some(parent)
        });
    if let Some(win) = found {
        win.present();
        true
    } else {
        false
    }
}

/// Brings an open command confirmation dialog for `parent` to front, returning `true` if found.
pub(crate) fn present_command_confirm(parent: &gtk4::Window) -> bool {
    if let Some(dialog) = find_command_confirm(parent) {
        dialog.present();
        true
    } else {
        false
    }
}

const STYLE: &str = r#"
window.korterm-modal-window:not(.korterm-native-frame),
window.korterm-modal-window:not(.korterm-native-frame).background,
window.korterm-modal-window:not(.korterm-native-frame).csd,
window.korterm-modal-window:not(.korterm-native-frame).dialog {
    border-radius: 14px;
}
/* Colours only in the built-in look: with the GTK theme the desktop paints the dialog. */
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame),
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).background,
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).csd,
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).dialog {
    background-image: none;
    background-color: #343b49;
    color: #fbfdf5;
    border: 1px solid #5e81ac;
    border-image: none;
    outline: none;
}
/* In native-frame mode paint only the inner body so GTK's default Wayland titlebar keeps the desktop look. */
window.korterm-modal-window.korterm-own-colors.korterm-native-frame .korterm-modal-body {
    background-image: none;
    background-color: #343b49;
    color: #fbfdf5;
}
window.korterm-modal-window:not(.korterm-native-frame).csd,
window.korterm-modal-window:not(.korterm-native-frame).background.csd,
window.korterm-modal-window:not(.korterm-native-frame).dialog.csd {
    box-shadow: 0 3px 9px 1px rgba(0, 0, 0, 0.5);
    margin: 0;
    transition: none;
}
window.korterm-modal-window:not(.korterm-native-frame).csd:backdrop,
window.korterm-modal-window:not(.korterm-native-frame).background.csd:backdrop,
window.korterm-modal-window:not(.korterm-native-frame).dialog.csd:backdrop {
    box-shadow: 0 3px 9px 1px rgba(0, 0, 0, 0.35);
    margin: 0;
    transition: none;
}
window.korterm-modal-window:not(.korterm-native-frame).maximized.csd,
window.korterm-modal-window:not(.korterm-native-frame).tiled.csd,
window.korterm-modal-window:not(.korterm-native-frame).fullscreen.csd,
window.korterm-modal-window:not(.korterm-native-frame).maximized.csd:backdrop,
window.korterm-modal-window:not(.korterm-native-frame).tiled.csd:backdrop,
window.korterm-modal-window:not(.korterm-native-frame).fullscreen.csd:backdrop {
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame) decoration,
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).csd decoration {
    background-image: none;
    background-color: transparent;
    border-radius: 14px;
    border: none;
    border-image: none;
    outline: none;
    box-shadow: none;
}
window.korterm-modal-window:not(.korterm-native-frame).maximized,
window.korterm-modal-window:not(.korterm-native-frame).maximized decoration,
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).maximized headerbar.korterm-modal-header,
window.korterm-modal-window:not(.korterm-native-frame).maximized .korterm-modal-body,
window.korterm-modal-window:not(.korterm-native-frame).tiled,
window.korterm-modal-window:not(.korterm-native-frame).tiled decoration,
window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).tiled headerbar.korterm-modal-header,
window.korterm-modal-window:not(.korterm-native-frame).tiled .korterm-modal-body {
    border-radius: 0;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header {
    background-image: none;
    background-color: #2e3440;
    color: #fbfdf2;
    border: none;
    border-bottom: 1px solid #4c566a;
    border-radius: 13px 13px 0 0;
    box-shadow: inset 0 1px 0 alpha(#eceff4, 0.06);
    min-height: 36px;
    padding: 0 6px;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header label,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header .title {
    color: #fbfdf2;
    font-weight: 600;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header button:not(.titlebutton):not(.close):not(.minimize):not(.maximize) {
    background-image: none;
    background-color: transparent;
    color: #fbfdf5;
    border: 1px solid transparent;
    border-radius: 6px;
    box-shadow: none;
    min-width: 28px;
    min-height: 28px;
    margin: 3px 2px;
    padding: 0;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header button:not(.titlebutton):not(.close):not(.minimize):not(.maximize):hover {
    background-color: #434c5e;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.minimize,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.maximize,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close {
    background-image: none;
    background-color: transparent;
    color: #fbfdf5;
    border: 1px solid transparent;
    border-radius: 9999px;
    box-shadow: none;
    outline: none;
    -gtk-icon-shadow: none;
    min-width: 28px;
    min-height: 28px;
    margin: 4px 2px;
    padding: 0;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button image {
    background-image: none;
    background-color: transparent;
    color: #fbfdf5;
    border: 0;
    border-radius: 0;
    box-shadow: none;
    outline: none;
    margin: 0;
    padding: 0;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.minimize:hover,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.minimize:active,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.maximize:hover,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.maximize:active {
    background-image: none;
    background-color: #434c5e;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:hover,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:active {
    background-image: none;
    background-color: #bf616a;
    color: #fbfdf4;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button:hover image,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button:active image {
    background-image: none;
    background-color: transparent;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:hover image,
window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:active image {
    color: #fbfdf4;
}
window.korterm-modal-window:not(.korterm-native-frame) .korterm-modal-body {
    border-radius: 0 0 13px 13px;
}
window.korterm-own-colors .korterm-modal-body label {
    color: #fbfdf5;
}
window.korterm-own-colors .korterm-modal-body label.dim-label {
    color: #fbfdf3;
}
window.korterm-modal-window.korterm-own-colors label.error {
    background: transparent;
    border: none;
    box-shadow: none;
    color: #fbfdf0;
}
window.korterm-own-colors .korterm-modal-body button:not(.color) label,
window.korterm-own-colors .korterm-modal-body button:not(.color) image {
    color: inherit;
}
window.korterm-modal-window.korterm-own-colors entry,
window.korterm-modal-window.korterm-own-colors entry:backdrop,
window.korterm-modal-window.korterm-own-colors entry:disabled,
window.korterm-modal-window.korterm-own-colors spinbutton,
window.korterm-modal-window.korterm-own-colors spinbutton:backdrop,
window.korterm-modal-window.korterm-own-colors spinbutton:disabled,
window.korterm-modal-window.korterm-own-colors passwordentry:backdrop,
window.korterm-modal-window.korterm-own-colors passwordentry:disabled,
window.korterm-modal-window.korterm-own-colors passwordentry {
    background-image: none;
    background-color: #2e3440;
    color: #fbfdf5;
    border: 1px solid #4c566a;
    border-radius: 8px;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors entry:focus-within,
window.korterm-modal-window.korterm-own-colors spinbutton:focus-within,
window.korterm-modal-window.korterm-own-colors passwordentry:focus-within {
    border-color: #88c0d0;
}
window.korterm-modal-window.korterm-own-colors entry > text,
window.korterm-modal-window.korterm-own-colors entry > text:focus-within,
window.korterm-modal-window.korterm-own-colors entry > text:disabled,
window.korterm-modal-window.korterm-own-colors spinbutton > text,
window.korterm-modal-window.korterm-own-colors passwordentry > text,
window.korterm-modal-window.korterm-own-colors passwordentry > text:focus-within,
window.korterm-modal-window.korterm-own-colors passwordentry > text:disabled,
window.korterm-modal-window.korterm-own-colors spinbutton text,
window.korterm-modal-window.korterm-own-colors spinbutton text:focus-within,
window.korterm-modal-window.korterm-own-colors spinbutton text:disabled {
    background-image: none;
    background-color: transparent;
    border: none;
    border-radius: 0;
    box-shadow: none;
    color: #fbfdf5;
    caret-color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors entry selection,
window.korterm-modal-window.korterm-own-colors entry selection:focus,
window.korterm-modal-window.korterm-own-colors entry > text > selection,
window.korterm-modal-window.korterm-own-colors entry > text > selection:focus,
window.korterm-modal-window.korterm-own-colors entry:focus-within > text > selection,
window.korterm-modal-window.korterm-own-colors spinbutton selection,
window.korterm-modal-window.korterm-own-colors spinbutton selection:focus,
window.korterm-modal-window.korterm-own-colors spinbutton > text > selection,
window.korterm-modal-window.korterm-own-colors spinbutton > text > selection:focus,
window.korterm-modal-window.korterm-own-colors passwordentry selection,
window.korterm-modal-window.korterm-own-colors passwordentry selection:focus,
window.korterm-modal-window.korterm-own-colors passwordentry > text > selection,
window.korterm-modal-window.korterm-own-colors passwordentry > text > selection:focus {
    background-color: #434c5e;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors textview,
window.korterm-modal-window.korterm-own-colors textview text {
    background-color: #2e3440;
    color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors notebook,
window.korterm-modal-window.korterm-own-colors notebook > stack,
window.korterm-modal-window.korterm-own-colors scrolledwindow,
window.korterm-modal-window.korterm-own-colors viewport,
window.korterm-modal-window.korterm-own-colors list,
window.korterm-modal-window.korterm-own-colors listview,
window.korterm-modal-window.korterm-own-colors gridview {
    background-image: none;
    background-color: #343b49;
    color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors list > row,
window.korterm-modal-window.korterm-own-colors listview > row,
window.korterm-modal-window.korterm-own-colors gridview > child {
    background-image: none;
    background-color: transparent;
    color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors list > row:selected,
window.korterm-modal-window.korterm-own-colors listview > row:selected,
window.korterm-modal-window.korterm-own-colors gridview > child:selected {
    background-color: #434c5e;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors frame:not(.korterm-code-frame) {
    background-color: transparent;
    border-color: #4c566a;
}
window.korterm-modal-window.korterm-own-colors checkbutton,
window.korterm-modal-window.korterm-own-colors checkbutton label,
window.korterm-modal-window.korterm-own-colors expander > title {
    background: transparent;
    border: none;
    box-shadow: none;
    outline: none;
    color: #fbfdf5;
}
window.korterm-modal-window checkbutton {
    min-width: 26px;
    min-height: 28px;
}
window.korterm-modal-window.korterm-own-colors checkbutton check,
window.korterm-modal-window.korterm-own-colors checkbutton radio {
    background-image: none;
    background-color: #2e3440;
    border: 1px solid #5b6780;
    border-image: none;
    border-radius: 5px;
    box-shadow: none;
    outline: none;
    -gtk-icon-shadow: none;
    color: #fbfdf7;
    min-width: 16px;
    min-height: 16px;
    padding: 0;
}
window.korterm-modal-window.korterm-own-colors checkbutton radio {
    border-radius: 9999px;
}
window.korterm-modal-window.korterm-own-colors checkbutton:hover check,
window.korterm-modal-window.korterm-own-colors checkbutton:hover radio {
    background-image: none;
    background-color: #3b4252;
    border-color: #81a1c1;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors checkbutton check:checked,
window.korterm-modal-window.korterm-own-colors checkbutton radio:checked {
    background-image: none;
    background-color: #88c0d0;
    border-color: #88c0d0;
    color: #fbfdf7;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors checkbutton:hover check:checked,
window.korterm-modal-window.korterm-own-colors checkbutton:hover radio:checked {
    background-image: none;
    background-color: #8fbcbb;
    border-color: #8fbcbb;
    color: #fbfdf1;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors notebook.frame {
    background-image: none;
    background-color: #343b49;
    border: 1px solid #4c566a;
    border-radius: 8px;
}
window.korterm-modal-window.korterm-own-colors notebook > stack,
window.korterm-modal-window.korterm-own-colors notebook > stack:backdrop {
    background-image: none;
    background-color: #343b49;
    border: none;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors notebook > header,
window.korterm-modal-window.korterm-own-colors notebook > header.top,
window.korterm-modal-window.korterm-own-colors notebook > header:backdrop {
    background-image: none;
    background-color: #2e3440;
    border: none;
    border-bottom: 1px solid #4c566a;
    box-shadow: none;
    padding: 3px 4px 0 4px;
}
window.korterm-modal-window.korterm-own-colors notebook > header > tabs > tab,
window.korterm-modal-window.korterm-own-colors notebook > header.top > tabs > tab {
    background-image: none;
    background-color: transparent;
    border: 1px solid transparent;
    border-bottom: none;
    border-radius: 6px 6px 0 0;
    box-shadow: none;
    color: #fbfdf3;
    padding: 5px 12px;
}
window.korterm-modal-window.korterm-own-colors notebook > header > tabs > tab label { color: inherit; }
window.korterm-modal-window.korterm-own-colors notebook > header > tabs > tab:hover:not(:checked),
window.korterm-modal-window.korterm-own-colors notebook > header.top > tabs > tab:hover:not(:checked) {
    background-color: #3b4252;
    color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors notebook > header > tabs > tab:checked,
window.korterm-modal-window.korterm-own-colors notebook > header.top > tabs > tab:checked,
window.korterm-modal-window.korterm-own-colors notebook > header.top > tabs > tab:checked:hover {
    background-color: #343b49;
    border-color: #4c566a;
    border-bottom-color: transparent;
    box-shadow: inset 0 -2px #88c0d0;
    color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors notebook > header > tabs > arrow,
window.korterm-modal-window.korterm-own-colors notebook > header > tabs > arrow:hover {
    background: transparent;
    color: #fbfdf3;
}
window.korterm-modal-window.korterm-own-colors button:not(.up):not(.down):not(.toggle):not(.titlebutton):not(.close):not(.minimize):not(.maximize):not(.flat):not(.color):not(.suggested-action):not(.destructive-action):not(.korterm-copy-button):not(.korterm-modal-cancel):not(.confirm-copy-button):not(.confirm-cancel) {
    background-image: none;
    background-color: #3b4252;
    color: #fdfdfd;
    border: 1px solid #5b6780;
    border-image: none;
    border-radius: 8px;
    box-shadow: none;
    outline: none;
}
window.korterm-modal-window.korterm-own-colors button:not(.up):not(.down):not(.toggle):not(.titlebutton):not(.close):not(.minimize):not(.maximize):not(.flat):not(.color):not(.suggested-action):not(.destructive-action):not(.korterm-copy-button):not(.korterm-modal-cancel):not(.confirm-copy-button):not(.confirm-cancel):hover,
window.korterm-modal-window.korterm-own-colors button:not(.up):not(.down):not(.toggle):not(.titlebutton):not(.close):not(.minimize):not(.maximize):not(.flat):not(.color):not(.suggested-action):not(.destructive-action):not(.korterm-copy-button):not(.korterm-modal-cancel):not(.confirm-copy-button):not(.confirm-cancel):active {
    background-image: none;
    background-color: #4c566a;
    border-color: #81a1c1;
    border-image: none;
    box-shadow: none;
    outline: none;
}
window.korterm-modal-window.korterm-own-colors button:not(.up):not(.down):not(.toggle):not(.titlebutton):not(.close):not(.minimize):not(.maximize):not(.flat):not(.color):not(.suggested-action):not(.destructive-action):not(.korterm-copy-button):not(.korterm-modal-cancel):not(.confirm-copy-button):not(.confirm-cancel):focus:not(:focus-visible) {
    background-image: none;
    border-image: none;
    box-shadow: none;
    outline: none;
}
window.korterm-own-colors .korterm-modal-body button.flat {
    background-image: none;
    background-color: transparent;
    border: 1px solid transparent;
    border-image: none;
    border-radius: 8px;
    box-shadow: none;
    color: #fbfdf5;
}
window.korterm-own-colors .korterm-modal-body button.flat:hover {
    background-color: #434c5e;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors spinbutton > button {
    background: transparent;
    color: #fbfdf5;
    border: none;
    border-left: 1px solid #4c566a;
    border-radius: 0;
    min-width: 28px;
    min-height: 28px;
    margin: 0;
    padding: 0;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors spinbutton > button:last-child { border-radius: 0 7px 7px 0; }
window.korterm-modal-window.korterm-own-colors spinbutton > button:hover { background-color: #434c5e; }
window.korterm-modal-window.korterm-own-colors spinbutton > button:active { background-color: #4c566a; }
window.korterm-modal-window.korterm-own-colors entry > image,
window.korterm-modal-window.korterm-own-colors passwordentry > image,
window.korterm-modal-window.korterm-own-colors entry > text > placeholder,
window.korterm-modal-window.korterm-own-colors passwordentry > text > placeholder { color: #fbfdf3; }
window.korterm-modal-window.korterm-own-colors dropdown > button {
    background-image: none;
    background-color: #3b4252;
    border: 1px solid #4c566a;
    border-radius: 8px;
    box-shadow: none;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors dropdown > button:hover,
window.korterm-modal-window.korterm-own-colors dropdown > button:active,
window.korterm-modal-window.korterm-own-colors dropdown > button:checked {
    background-color: #434c5e;
    border-color: #81a1c1;
}
window.korterm-modal-window.korterm-own-colors dropdown > button > box > stack > row:hover { background: transparent; box-shadow: none; }
window.korterm-modal-window.korterm-own-colors dropdown popover > contents,
window.korterm-modal-window.korterm-own-colors dropdown popover > arrow {
    background-image: none;
    background-color: #3b4252;
    border: 1px solid #4c566a;
    border-radius: 10px;
}
window.korterm-modal-window.korterm-own-colors dropdown popover listview.view > row:hover,
window.korterm-modal-window.korterm-own-colors dropdown popover listview.view > row:selected,
window.korterm-modal-window.korterm-own-colors dropdown popover listview.view > row:selected:hover {
    background-image: none;
    background-color: #434c5e;
    box-shadow: none;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors dropdown popover listview.view > row:selected,
window.korterm-modal-window.korterm-own-colors dropdown popover listview.view > row:selected:hover { background-color: #4c566a; }
window.korterm-modal-window.korterm-own-colors dropdown popover listview.view > row label { color: inherit; }
window.korterm-modal-window.korterm-own-colors menubutton > button:not(.flat):not(.suggested-action):not(.destructive-action) {
    background-image: none;
    background-color: #3b4252;
    border: 1px solid #5b6780;
    border-radius: 8px;
    box-shadow: none;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors menubutton > button:not(.flat):not(.suggested-action):not(.destructive-action):hover,
window.korterm-modal-window.korterm-own-colors menubutton > button:not(.flat):not(.suggested-action):not(.destructive-action):active,
window.korterm-modal-window.korterm-own-colors menubutton > button:not(.flat):not(.suggested-action):not(.destructive-action):checked {
    background-image: none;
    background-color: #4c566a;
    border-color: #81a1c1;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors menubutton > button label,
window.korterm-modal-window.korterm-own-colors menubutton > button image,
window.korterm-modal-window.korterm-own-colors menubutton > button arrow {
    color: inherit;
}
window.korterm-modal-window.korterm-own-colors menubutton popover > contents,
window.korterm-modal-window.korterm-own-colors menubutton popover > arrow {
    background-image: none;
    background-color: #3b4252;
    border: 1px solid #4c566a;
    border-radius: 10px;
    color: #fdfdfd;
}
window.korterm-modal-window.korterm-own-colors menubutton popover label,
window.korterm-modal-window.korterm-own-colors menubutton popover label:backdrop {
    color: inherit;
}
window.korterm-modal-window.korterm-own-colors scrolledwindow scrollbar,
window.korterm-modal-window.korterm-own-colors scrolledwindow scrollbar trough { background: transparent; border: none; }
window.korterm-modal-window.korterm-own-colors scrolledwindow scrollbar slider { background-image: none; background-color: #4c566a; border: none; }
window.korterm-modal-window.korterm-own-colors scrolledwindow scrollbar slider:hover { background-color: #556076; }
window.korterm-modal-window.korterm-own-colors separator { background-image: none; background-color: #4c566a; }
/* The pill of the reference GTK theme `Kornord-dark`: a solid 40 x 20 px capsule with a 16 px knob
   inset by 2 px. The transparent 4 px border widens the clickable area to 48 x 28 px. */
window.korterm-modal-window.korterm-own-colors switch {
    background-image: none;
    background-color: #fbfce7;
    background-clip: padding-box;
    border: 4px solid transparent;
    border-image: none;
    border-radius: 9999px;
    box-shadow: none;
    outline: none;
    padding: 0;
    min-width: 40px;
    min-height: 20px;
    color: transparent;
    transition: background-color 140ms ease-out;
}
window.korterm-modal-window.korterm-own-colors switch:hover {
    background-color: #fbfce6;
}
window.korterm-modal-window.korterm-own-colors switch:checked {
    background-image: none;
    background-color: #fbfce5;
    border-color: transparent;
    box-shadow: none;
}
window.korterm-modal-window.korterm-own-colors switch:checked:hover {
    background-color: #fbfce4;
}
window.korterm-modal-window.korterm-own-colors switch > slider {
    background-image: none;
    background-color: #fbfce3;
    border: none;
    border-radius: 9999px;
    box-shadow: none;
    min-width: 16px;
    min-height: 16px;
    margin: 2px;
}
window.korterm-modal-window.korterm-own-colors switch:checked > slider {
    background-color: #fbfce3;
}
window.korterm-modal-window.korterm-own-colors switch > image {
    color: transparent;
    opacity: 0;
}
window.korterm-modal-window.korterm-own-colors switch:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: -2px;
}
window.korterm-modal-window button.suggested-action {
    background-image: none;
    background-color: #88c0d0;
    color: #fbfdf7;
    border: 1px solid #88c0d0;
    border-radius: 8px;
    box-shadow: none;
}
window.korterm-modal-window button.suggested-action:hover {
    background-color: #8fbcbb;
    border-color: #8fbcbb;
    color: #fbfdf1;
}
window.korterm-modal-window button.suggested-action label,
window.korterm-modal-window button.suggested-action image {
    color: inherit;
}
window.korterm-modal-window button.destructive-action {
    background-image: none;
    background-color: #bf616a;
    color: #fbfdf4;
    border: 1px solid #bf616a;
    border-radius: 8px;
    box-shadow: none;
}
window.korterm-modal-window button.destructive-action:hover {
    background-color: #ff7b72;
    border-color: #ff7b72;
    color: #fbfcee;
    box-shadow: inset 0 1px 0 alpha(#eceff4, 0.16);
}
window.korterm-modal-window button.destructive-action label,
window.korterm-modal-window button.destructive-action image {
    color: inherit;
}
window.korterm-modal-window button.suggested-action:disabled,
window.korterm-modal-window button.destructive-action:disabled,
.korterm-modal-actions button.korterm-modal-cancel:disabled,
window.korterm-modal-window.korterm-own-colors button:disabled,
window.korterm-modal-window.korterm-own-colors switch:disabled,
window.korterm-modal-window.korterm-own-colors checkbutton:disabled,
window.korterm-modal-window.korterm-own-colors entry:disabled,
window.korterm-modal-window.korterm-own-colors spinbutton:disabled,
window.korterm-modal-window.korterm-own-colors passwordentry:disabled {
    opacity: 0.45;
}
window.korterm-modal-window button:focus-visible,
window.korterm-modal-window.korterm-own-colors button:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: 2px;
}
window.korterm-modal-window checkbutton:focus-visible check,
window.korterm-modal-window checkbutton:focus-visible radio {
    outline: 2px solid #88c0d0;
    outline-offset: 2px;
}
.korterm-modal-dialog-body {
    padding: 16px 20px 18px 20px;
}
.korterm-modal-accent {
    min-height: 3px;
    border-radius: 2px;
    background-image: linear-gradient(to right, #88c0d0, #81a1c1);
    margin-bottom: 2px;
}
.korterm-modal-accent.destructive {
    background-image: linear-gradient(to right, #bf616a, #ebcb8b);
}
.korterm-modal-badge {
    min-width: 34px;
    min-height: 34px;
    border-radius: 10px;
    background-color: alpha(#88c0d0, 0.16);
    border: 1px solid alpha(#88c0d0, 0.35);
    color: #fbfdf6;
}
.korterm-modal-badge.destructive {
    background-color: alpha(#bf616a, 0.18);
    border-color: alpha(#bf616a, 0.42);
    color: #fdfdfe;
}
window.korterm-modal-window label.korterm-modal-title,
.korterm-modal-title {
    font-weight: 700;
    font-size: 1.06em;
    color: #fbfdf2;
}
window.korterm-modal-window label.korterm-modal-detail,
.korterm-modal-detail {
    font-size: 0.92em;
    color: #fbfdf3;
}
.korterm-modal-actions button {
    min-height: 30px;
    min-width: 84px;
    padding: 4px 14px;
    border-radius: 8px;
    border-image: none;
    outline: none;
    font-weight: 600;
    background-image: none;
    box-shadow: none;
}
.korterm-modal-actions button.korterm-modal-cancel {
    background-color: #3b4252;
    color: #fdfdfd;
    border: 1px solid #5b6780;
}
.korterm-modal-actions button.korterm-modal-cancel:hover {
    background-color: #4c566a;
    border-color: #81a1c1;
}
.korterm-code-frame {
    background-color: #2e3440;
    color: #fbfdf5;
    border: 1px solid #4c566a;
    border-radius: 8px;
}
.korterm-code-header {
    background-color: alpha(#3b4252, 0.65);
    border-bottom: 1px solid #4c566a;
    border-radius: 7px 7px 0 0;
    padding: 4px 6px 4px 10px;
}
window.korterm-modal-window label.korterm-code-lang,
.korterm-code-lang {
    font-size: 0.85em;
    font-weight: 600;
    color: #fbfdf3;
}
window.korterm-modal-window button.korterm-copy-button,
.korterm-copy-button {
    min-height: 28px;
    min-width: 28px;
    padding: 2px 8px;
    border-radius: 6px;
    background-image: none;
    background-color: #3b4252;
    color: #fbfdf5;
    border: 1px solid #62728a;
    box-shadow: none;
}
window.korterm-modal-window button.korterm-copy-button label {
    color: inherit;
}
window.korterm-modal-window button.korterm-copy-button:hover,
.korterm-copy-button:hover {
    background-color: #434c5e;
    color: #fdfdfd;
}
.korterm-code-text,
.korterm-code-text text {
    background-color: transparent;
    color: #fbfdf5;
}
window.korterm-modal-window.korterm-own-colors scrolledwindow.korterm-code-scroll,
scrolledwindow.korterm-code-scroll {
    background-color: transparent;
}
.korterm-code-text selection {
    background-color: #434c5e;
    color: #fdfdfd;
}
.korterm-code-scroll scrollbar,
.korterm-code-scroll scrollbar:backdrop {
    background: transparent;
    border: none;
}
.korterm-code-scroll scrollbar.vertical { min-width: 10px; }
.korterm-code-scroll scrollbar.horizontal { min-height: 10px; }
.korterm-code-scroll scrollbar trough,
.korterm-code-scroll scrollbar trough:backdrop {
    background: transparent;
    border: none;
}
.korterm-code-scroll scrollbar.vertical slider {
    min-width: 4px;
    min-height: 24px;
    margin: 3px;
    border-radius: 4px;
    background-color: #4c566a;
    background-image: none;
}
.korterm-code-scroll scrollbar.horizontal slider {
    min-height: 4px;
    min-width: 24px;
    margin: 3px;
    border-radius: 4px;
    background-color: #4c566a;
    background-image: none;
}
.korterm-code-scroll scrollbar slider:hover {
    background-color: #556076;
}
window.korterm-modal-window scrolledwindow > junction,
window.korterm-modal-window scrolledwindow > junction:backdrop,
window.korterm-modal-window.korterm-own-colors scrolledwindow > junction,
window.korterm-modal-window.korterm-own-colors scrolledwindow > junction:backdrop,
scrolledwindow.korterm-code-scroll > junction,
scrolledwindow.korterm-code-scroll > junction:backdrop,
.korterm-code-scroll junction,
.korterm-code-scroll junction:backdrop {
    background-image: none;
    background-color: transparent;
    border: none;
    border-image: none;
    box-shadow: none;
}
.korterm-wrap-toggle {
    color: #fbfdf5;
    font-size: 0.9em;
    min-height: 28px;
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfirmStyle {
    Primary,
    Destructive,
}

/// Ensures the unified modal stylesheet is registered on the default display.
pub(crate) fn install_style() {
    crate::chrome_theme::register(STYLE);
}

fn apply_body_style(window: &gtk4::Window) {
    if let Some(child) = window.child() {
        child.add_css_class("korterm-modal-body");
        if !window.has_css_class("korterm-native-frame") {
            child.set_overflow(gtk4::Overflow::Hidden);
        }
    }
}

/// Wraps `content` in an unmargined container for `window.set_child` so the rounded
/// `.korterm-modal-body` clip hugs the outer window border rather than `content`'s margins.
pub(crate) fn wrap_body(content: &impl IsA<gtk4::Widget>) -> gtk4::Box {
    let shell = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    shell.append(content);
    shell
}

/// Applies KorTerm's modal styling and theme class to `window`.
/// Uses the native window frame when `native-window-frame` is enabled, otherwise rounded CSD.
///
/// Preserves any existing `HeaderBar` titlebar if already set (such as the recordings browser).
pub(crate) fn style_window(window: &impl IsA<gtk4::Window>, resizable: bool) {
    let window = window.as_ref();
    let already_styled = window.has_css_class("korterm-modal-window");
    let native_frame = crate::chrome_theme::native_frame();
    install_style();
    window.add_css_class("korterm-modal-window");
    if native_frame {
        window.add_css_class("korterm-native-frame");
    } else {
        window.remove_css_class("korterm-native-frame");
    }
    crate::chrome_theme::mark_window(window);

    if !native_frame {
        if let Some(existing) = window.titlebar() {
            existing.add_css_class("korterm-modal-header");
            if existing.has_css_class("korterm-modal-own-header") {
                if let Ok(header) = existing.downcast::<gtk4::HeaderBar>() {
                    header.set_decoration_layout(Some(if resizable {
                        ":minimize,maximize,close"
                    } else {
                        ":close"
                    }));
                }
            }
        } else {
            let header = gtk4::HeaderBar::new();
            header.set_show_title_buttons(true);
            header.set_decoration_layout(Some(if resizable {
                ":minimize,maximize,close"
            } else {
                ":close"
            }));
            header.add_css_class("korterm-modal-header");
            header.add_css_class("korterm-modal-own-header");
            window.set_titlebar(Some(&header));
        }
    }

    apply_body_style(window);
    if !already_styled {
        window.connect_child_notify(apply_body_style);
    }
}

/// Closes `window` when the user presses `Escape`.
pub(crate) fn install_escape(window: &impl IsA<gtk4::Window>) {
    let window = window.as_ref();
    let keys = gtk4::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
}

/// Options for [`confirm_command`].
pub(crate) struct CommandConfirm<'a> {
    pub parent: Option<&'a gtk4::Window>,
    pub title: &'a str,
    pub detail: Option<&'a str>,
    pub command: &'a str,
    pub font: Option<(&'a str, f32)>,
    pub cancel_label: &'a str,
    pub accept_label: &'a str,
    pub style: ConfirmStyle,
    pub require_non_empty: bool,
}

struct ConfirmSpec<'a> {
    parent: Option<&'a gtk4::Window>,
    title: &'a str,
    detail: Option<&'a str>,
    command: Option<&'a str>,
    font: Option<(&'a str, f32)>,
    cancel_label: &'a str,
    accept_label: &'a str,
    style: ConfirmStyle,
    require_non_empty: bool,
}

fn command_body_non_empty(text: &str) -> bool {
    !text.trim_end_matches(['\r', '\n']).is_empty()
}

fn has_command_body(buf: &gtk4::TextBuffer) -> bool {
    let (start, end) = buf.bounds();
    command_body_non_empty(&buf.text(&start, &end, false))
}

enum ConfirmOutcome {
    Once(Box<dyn FnOnce(Option<String>)>),
    Checked {
        on_accept: Box<dyn FnMut(String) -> Result<(), String>>,
        on_closed: Option<Box<dyn FnOnce()>>,
    },
}

impl ConfirmOutcome {
    fn cancel(self) {
        match self {
            Self::Once(cb) => cb(None),
            Self::Checked {
                on_closed: Some(cb),
                ..
            } => cb(),
            Self::Checked {
                on_closed: None, ..
            } => {}
        }
    }
}

/// Presents a rounded KorTerm confirmation dialog and invokes `on_done(true)` when accepted or
/// `on_done(false)` on Cancel, Escape, or window close.
pub(crate) fn confirm(
    parent: Option<&gtk4::Window>,
    title: &str,
    detail: &str,
    cancel_label: &str,
    accept_label: &str,
    style: ConfirmStyle,
    on_done: impl FnOnce(bool) + 'static,
) {
    confirm_inner(
        ConfirmSpec {
            parent,
            title,
            detail: Some(detail),
            command: None,
            font: None,
            cancel_label,
            accept_label,
            style,
            require_non_empty: false,
        },
        ConfirmOutcome::Once(Box::new(move |res| on_done(res.is_some()))),
    );
}

/// Presents a resizable confirmation dialog with an editable shell command block.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn confirm_command(
    options: CommandConfirm<'_>,
    on_done: impl FnOnce(Option<String>) + 'static,
) {
    confirm_inner(
        ConfirmSpec {
            parent: options.parent,
            title: options.title,
            detail: options.detail,
            command: Some(options.command),
            font: options.font,
            cancel_label: options.cancel_label,
            accept_label: options.accept_label,
            style: options.style,
            require_non_empty: options.require_non_empty,
        },
        ConfirmOutcome::Once(Box::new(on_done)),
    );
}

/// Presents a non-modal, resizable command confirmation dialog whose accept handler may reject
/// delivery (keeping the dialog open and showing an inline error) when the bound target moved or
/// closed.
pub(crate) fn confirm_command_checked(
    options: CommandConfirm<'_>,
    on_accept: impl FnMut(String) -> Result<(), String> + 'static,
    on_closed: impl FnOnce() + 'static,
) {
    confirm_inner(
        ConfirmSpec {
            parent: options.parent,
            title: options.title,
            detail: options.detail,
            command: Some(options.command),
            font: options.font,
            cancel_label: options.cancel_label,
            accept_label: options.accept_label,
            style: options.style,
            require_non_empty: options.require_non_empty,
        },
        ConfirmOutcome::Checked {
            on_accept: Box::new(on_accept),
            on_closed: Some(Box::new(on_closed)),
        },
    );
}

fn confirm_inner(spec: ConfirmSpec<'_>, outcome: ConfirmOutcome) {
    if gdk::Display::default().is_none() {
        outcome.cancel();
        return;
    }
    let is_command = spec.command.is_some();
    if is_command && spec.parent.is_some_and(present_command_confirm) {
        outcome.cancel();
        return;
    }
    let (default_w, default_h) = if is_command {
        crate::plugins::scaled_dialog_size(
            spec.parent,
            720,
            340,
            crate::settings::interface_scale_percent(),
        )
    } else {
        (430, -1)
    };
    let window = gtk4::Window::builder()
        .title(spec.title)
        .modal(!is_command)
        .resizable(is_command)
        .default_width(default_w)
        .default_height(default_h)
        .build();
    if let Some(parent) = spec.parent {
        window.set_transient_for(Some(parent));
        window.set_destroy_with_parent(true);
        if is_command {
            OPEN_COMMAND_CONFIRMS.with_borrow_mut(|dialogs| {
                dialogs.retain(|(p, d)| p.upgrade().is_some() && d.upgrade().is_some());
                dialogs.push((parent.downgrade(), window.downgrade()));
            });
        }
    }
    style_window(&window, is_command);

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    body.add_css_class("korterm-modal-dialog-body");

    let accent = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    accent.add_css_class("korterm-modal-accent");
    if spec.style == ConfirmStyle::Destructive {
        accent.add_css_class("destructive");
    }
    body.append(&accent);

    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let badge = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    badge.add_css_class("korterm-modal-badge");
    if spec.style == ConfirmStyle::Destructive {
        badge.add_css_class("destructive");
    }
    badge.set_hexpand(false);
    badge.set_halign(gtk4::Align::Start);
    badge.set_valign(gtk4::Align::Start);
    let badge_icon = crate::tabler_icons::named_image(match spec.style {
        ConfirmStyle::Primary => "korterm-tabler-alert-triangle-symbolic",
        ConfirmStyle::Destructive => "korterm-tabler-trash-symbolic",
    });
    badge_icon.set_pixel_size(18);
    badge_icon.set_halign(gtk4::Align::Center);
    badge_icon.set_valign(gtk4::Align::Center);
    badge_icon.set_hexpand(true);
    badge.append(&badge_icon);
    header.append(&badge);

    let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    text_col.set_hexpand(true);
    let heading = gtk4::Label::new(Some(spec.title));
    heading.set_xalign(0.0);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    heading.set_max_width_chars(46);
    heading.add_css_class("korterm-modal-title");
    text_col.append(&heading);

    if let Some(detail) = spec.detail.filter(|d| !d.is_empty()) {
        let subtitle = gtk4::Label::new(Some(detail));
        subtitle.set_xalign(0.0);
        subtitle.set_direction(gtk4::TextDirection::Ltr);
        subtitle.set_wrap(true);
        subtitle.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        subtitle.set_max_width_chars(50);
        subtitle.add_css_class("korterm-modal-detail");
        text_col.append(&subtitle);
    }
    header.append(&text_col);
    body.append(&header);

    let (command_buffer, error_label): (Option<gtk4::TextBuffer>, Option<gtk4::Label>) =
        if let Some(command) = spec.command {
            let view = gtk4::TextView::new();
            view.set_monospace(true);
            view.set_wrap_mode(gtk4::WrapMode::None);
            view.set_accepts_tab(false);
            view.set_left_margin(10);
            view.set_right_margin(10);
            view.set_top_margin(8);
            view.set_bottom_margin(10);
            view.add_css_class("korterm-code-text");
            view.update_property(&[gtk4::accessible::Property::Label(text(
                "Command to send",
                "Команда для отправки",
            ))]);
            if let Some((family, points)) = spec.font {
                crate::paste_dialog::apply_font(&view, family, points);
            }
            let buffer = view.buffer();
            buffer.set_text(command);
            crate::ai_markdown::apply_shell_buffer(&buffer);

            let code_frame = gtk4::Frame::new(None);
            code_frame.add_css_class("korterm-code-frame");
            code_frame.set_hexpand(true);
            code_frame.set_vexpand(true);
            let code_col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            code_col.set_hexpand(true);
            code_col.set_vexpand(true);

            let code_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            code_header.add_css_class("korterm-code-header");
            let lang_label = gtk4::Label::new(Some("shell"));
            lang_label.set_xalign(0.0);
            lang_label.set_hexpand(true);
            lang_label.add_css_class("korterm-code-lang");
            code_header.append(&lang_label);
            code_col.append(&code_header);

            let scroll = gtk4::ScrolledWindow::builder()
                .child(&view)
                .hscrollbar_policy(gtk4::PolicyType::Automatic)
                .vscrollbar_policy(gtk4::PolicyType::Automatic)
                .overlay_scrolling(false)
                .propagate_natural_height(true)
                .propagate_natural_width(false)
                .hexpand(true)
                .vexpand(true)
                .min_content_width(240)
                .min_content_height(120)
                .max_content_height(360)
                .build();
            scroll.add_css_class("korterm-code-scroll");
            code_col.append(&scroll);
            code_frame.set_child(Some(&code_col));
            body.append(&code_frame);

            let wrap_check = gtk4::CheckButton::with_label(text("Wrap lines", "Переносить строки"));
            wrap_check.add_css_class("korterm-wrap-toggle");
            wrap_check.set_halign(gtk4::Align::Start);
            wrap_check.set_active(false);
            {
                let view_weak = view.downgrade();
                let scroll_weak = scroll.downgrade();
                wrap_check.connect_toggled(move |check| {
                    let wrap = check.is_active();
                    if let Some(view) = view_weak.upgrade() {
                        view.set_wrap_mode(if wrap {
                            gtk4::WrapMode::WordChar
                        } else {
                            gtk4::WrapMode::None
                        });
                    }
                    if let Some(scroll) = scroll_weak.upgrade() {
                        scroll.set_hscrollbar_policy(if wrap {
                            gtk4::PolicyType::Never
                        } else {
                            gtk4::PolicyType::Automatic
                        });
                    }
                });
            }
            body.append(&wrap_check);

            let error = gtk4::Label::new(None);
            error.set_xalign(0.0);
            error.set_wrap(true);
            error.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            error.set_width_chars(1);
            error.set_max_width_chars(76);
            error.add_css_class("error");
            error.set_visible(false);
            error.connect_label_notify(|label| label.set_visible(!label.label().is_empty()));
            {
                let error_weak = error.downgrade();
                buffer.connect_changed(move |_| {
                    if let Some(label) = error_weak.upgrade() {
                        label.set_label("");
                    }
                });
            }
            body.append(&error);
            (Some(buffer), Some(error))
        } else {
            (None, None)
        };

    let require_non_empty = spec.require_non_empty;
    let done: Rc<RefCell<Option<ConfirmOutcome>>> = Rc::new(RefCell::new(Some(outcome)));
    let completed = Rc::new(Cell::new(false));
    let cancel_pending = {
        let done = Rc::clone(&done);
        let completed = Rc::clone(&completed);
        Rc::new(move || {
            if completed.replace(true) {
                return;
            }
            if let Some(pending) = done.borrow_mut().take() {
                pending.cancel();
            }
        })
    };
    let finish = {
        let done = Rc::clone(&done);
        let completed = Rc::clone(&completed);
        let window_weak = window.downgrade();
        let command_buffer = command_buffer.clone();
        let error_label = error_label.clone();
        Rc::new(move |accepted: bool| {
            if completed.get() {
                return;
            }
            if accepted {
                if require_non_empty
                    && command_buffer
                        .as_ref()
                        .is_some_and(|buf| !has_command_body(buf))
                {
                    return;
                }
                let text = command_buffer.as_ref().map_or_else(String::new, |buf| {
                    let (start, end) = buf.bounds();
                    buf.text(&start, &end, false).to_string()
                });
                let taken = done.borrow_mut().take();
                match taken {
                    Some(ConfirmOutcome::Checked {
                        mut on_accept,
                        mut on_closed,
                    }) => match on_accept(text) {
                        Ok(()) => {
                            completed.set(true);
                            let closed_cb = on_closed.take();
                            if let Some(window) = window_weak.upgrade() {
                                remove_command_confirm(&window);
                                window.close();
                            }
                            if let Some(cb) = closed_cb {
                                cb();
                            }
                        }
                        Err(msg) => {
                            if completed.get() {
                                if let Some(cb) = on_closed.take() {
                                    cb();
                                }
                            } else {
                                *done.borrow_mut() = Some(ConfirmOutcome::Checked {
                                    on_accept,
                                    on_closed,
                                });
                                if let Some(label) = error_label.as_ref() {
                                    label.set_label(&msg);
                                }
                            }
                        }
                    },
                    Some(ConfirmOutcome::Once(cb)) => {
                        completed.set(true);
                        if let Some(window) = window_weak.upgrade() {
                            remove_command_confirm(&window);
                            window.close();
                        }
                        cb(Some(text));
                    }
                    None => {
                        completed.set(true);
                    }
                }
            } else {
                let taken = if completed.replace(true) {
                    None
                } else {
                    done.borrow_mut().take()
                };
                if let Some(window) = window_weak.upgrade() {
                    remove_command_confirm(&window);
                    window.close();
                }
                if let Some(pending) = taken {
                    pending.cancel();
                }
            }
        })
    };

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    buttons.add_css_class("korterm-modal-actions");
    buttons.set_halign(gtk4::Align::End);
    buttons.set_margin_top(4);

    let cancel = gtk4::Button::with_label(spec.cancel_label);
    cancel.add_css_class("korterm-modal-cancel");
    {
        let finish = Rc::clone(&finish);
        cancel.connect_clicked(move |_| finish(false));
    }

    let accept = gtk4::Button::with_label(spec.accept_label);
    accept.add_css_class(match spec.style {
        ConfirmStyle::Primary => "suggested-action",
        ConfirmStyle::Destructive => "destructive-action",
    });
    if require_non_empty {
        if let Some(buf) = &command_buffer {
            accept.set_sensitive(has_command_body(buf));
            let accept_btn = accept.clone();
            buf.connect_changed(move |buf| {
                accept_btn.set_sensitive(has_command_body(buf));
            });
        }
    }
    {
        let finish = Rc::clone(&finish);
        accept.connect_clicked(move |_| finish(true));
    }

    buttons.append(&cancel);
    buttons.append(&accept);
    body.append(&buttons);

    window.set_child(Some(&body));
    {
        let cancel_pending = Rc::clone(&cancel_pending);
        window.connect_close_request(move |win| {
            remove_command_confirm(win);
            cancel_pending();
            glib::Propagation::Proceed
        });
    }
    {
        let cancel_pending = Rc::clone(&cancel_pending);
        window.connect_destroy(move |win| {
            remove_command_confirm(win);
            cancel_pending();
        });
    }
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let finish = Rc::clone(&finish);
        let accept = accept.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            if key == gdk::Key::Escape {
                finish(false);
                return glib::Propagation::Stop;
            }
            if is_command
                && (key == gdk::Key::Return || key == gdk::Key::KP_Enter)
                && state.contains(gdk::ModifierType::CONTROL_MASK)
            {
                if accept.is_sensitive() {
                    finish(true);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    window.set_default_widget(Some(&cancel));
    window.present();
    cancel.grab_focus();
}

/// Presents a rounded KorTerm alert/error modal window.
pub(crate) fn alert(parent: Option<&gtk4::Window>, title: &str, detail: &str) {
    if gdk::Display::default().is_none() {
        return;
    }
    let window = gtk4::Window::builder()
        .title(title)
        .modal(true)
        .resizable(false)
        .default_width(430)
        .build();
    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
        window.set_destroy_with_parent(true);
    }
    style_window(&window, false);

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    body.add_css_class("korterm-modal-dialog-body");

    let accent = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    accent.add_css_class("korterm-modal-accent");
    accent.add_css_class("destructive");
    body.append(&accent);

    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let badge = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    badge.add_css_class("korterm-modal-badge");
    badge.add_css_class("destructive");
    badge.set_hexpand(false);
    badge.set_halign(gtk4::Align::Start);
    badge.set_valign(gtk4::Align::Start);
    let badge_icon = crate::tabler_icons::named_image("korterm-tabler-alert-triangle-symbolic");
    badge_icon.set_pixel_size(18);
    badge_icon.set_halign(gtk4::Align::Center);
    badge_icon.set_valign(gtk4::Align::Center);
    badge_icon.set_hexpand(true);
    badge.append(&badge_icon);
    header.append(&badge);

    let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    text_col.set_hexpand(true);
    let heading = gtk4::Label::new(Some(title));
    heading.set_xalign(0.0);
    heading.set_wrap(true);
    heading.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    heading.set_max_width_chars(46);
    heading.add_css_class("korterm-modal-title");
    text_col.append(&heading);

    let mut detail_label: Option<gtk4::Label> = None;
    if !detail.is_empty() {
        let subtitle = gtk4::Label::new(Some(detail));
        subtitle.set_xalign(0.0);
        subtitle.set_wrap(true);
        subtitle.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        subtitle.set_selectable(true);
        subtitle.set_max_width_chars(52);
        subtitle.add_css_class("korterm-modal-detail");
        text_col.append(&subtitle);
        detail_label = Some(subtitle);
    }
    header.append(&text_col);
    body.append(&header);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    buttons.add_css_class("korterm-modal-actions");
    buttons.set_halign(gtk4::Align::End);
    buttons.set_margin_top(4);

    let ok = gtk4::Button::with_label(text("OK", "ОК"));
    ok.add_css_class("suggested-action");
    {
        let weak = window.downgrade();
        ok.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
    }
    buttons.append(&ok);
    body.append(&buttons);

    window.set_child(Some(&body));
    install_escape(&window);
    window.set_default_widget(Some(&ok));
    window.present();
    if let Some(subtitle) = detail_label {
        subtitle.select_region(0, 0);
    }
    ok.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::Rgb;

    fn hex_rgb(hex: u32) -> Rgb {
        Rgb {
            r: (hex >> 16) as u8,
            g: (hex >> 8) as u8,
            b: hex as u8,
        }
    }

    fn extract_recolored(recolored: &str, selector: &str, prop: &str) -> Rgb {
        let block_start = recolored.find(selector).expect("selector present");
        let block_end = recolored[block_start..]
            .find('}')
            .map(|end| block_start + end)
            .expect("closing brace");
        let block = &recolored[block_start..block_end];
        let line = block
            .lines()
            .find(|line| line.trim_start().starts_with(prop))
            .expect("property present");
        let hex_pos = line.find('#').expect("hex color");
        let hex = &line[hex_pos + 1..hex_pos + 7];
        hex_rgb(u32::from_str_radix(hex, 16).expect("valid hex"))
    }

    #[test]
    fn modal_colors_keep_contrast_in_dark_and_light() {
        for theme in korterm_render::Theme::builtin() {
            let recolored = crate::chrome_theme::recolor(STYLE, &theme);
            let modal_bg = theme.from_nord_neutral(hex_rgb(0x343b49));
            let header_bg = theme.from_nord_neutral(hex_rgb(0x2e3440));
            let body_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window.korterm-own-colors:not(.korterm-native-frame).dialog {",
                "color:",
            );
            let header_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header {",
                "color:",
            );
            let heading_fg = extract_recolored(&recolored, ".korterm-modal-title {", "color:");
            let dim_fg = extract_recolored(&recolored, ".korterm-modal-detail {", "color:");
            let lang_fg = extract_recolored(&recolored, ".korterm-code-lang {", "color:");
            let code_fg = extract_recolored(
                &recolored,
                ".korterm-code-text,\n.korterm-code-text text {",
                "color:",
            );
            let error_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window.korterm-own-colors label.error {",
                "color:",
            );
            let copy_fg = extract_recolored(&recolored, ".korterm-copy-button {", "color:");
            let cancel_bg = theme.from_nord_neutral(hex_rgb(0x3b4252));
            let cancel_fg = extract_recolored(
                &recolored,
                ".korterm-modal-actions button.korterm-modal-cancel {",
                "color:",
            );
            let suggested_bg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.suggested-action {",
                "background-color:",
            );
            let suggested_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.suggested-action {",
                "color:",
            );
            let suggested_hover_bg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.suggested-action:hover {",
                "background-color:",
            );
            let suggested_hover_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.suggested-action:hover {",
                "color:",
            );
            let destructive_bg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.destructive-action {",
                "background-color:",
            );
            let destructive_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.destructive-action {",
                "color:",
            );
            let destructive_hover_bg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.destructive-action:hover {",
                "background-color:",
            );
            let destructive_hover_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window button.destructive-action:hover {",
                "color:",
            );
            let close_hover_bg = extract_recolored(
                &recolored,
                "window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:hover,\nwindow.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:active {",
                "background-color:",
            );
            let close_hover_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:hover,\nwindow.korterm-modal-window.korterm-own-colors headerbar.korterm-modal-header windowcontrols button.close:active {",
                "color:",
            );
            let badge_fg = extract_recolored(&recolored, ".korterm-modal-badge {", "color:");

            assert!(
                korterm_render::contrast_ratio(body_fg, modal_bg) >= 4.5,
                "{}: modal body contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(header_fg, header_bg) >= 4.5,
                "{}: modal header contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(heading_fg, modal_bg) >= 4.5,
                "{}: modal heading contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(dim_fg, modal_bg) >= 4.5,
                "{}: modal detail contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(lang_fg, header_bg) >= 4.5,
                "{}: code language label contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(code_fg, header_bg) >= 4.5,
                "{}: code text contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(error_fg, modal_bg) >= 4.5,
                "{}: error label contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(copy_fg, header_bg) >= 4.5,
                "{}: copy button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(cancel_fg, cancel_bg) >= 4.5,
                "{}: cancel button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(suggested_fg, suggested_bg) >= 4.5,
                "{}: suggested button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(suggested_hover_fg, suggested_hover_bg) >= 4.5,
                "{}: suggested hover button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(destructive_fg, destructive_bg) >= 4.5,
                "{}: destructive button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(destructive_hover_fg, destructive_hover_bg) >= 4.5,
                "{}: destructive hover button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(close_hover_fg, close_hover_bg) >= 4.5,
                "{}: close hover button contrast too low",
                theme.name
            );
            assert!(
                korterm_render::contrast_ratio(badge_fg, modal_bg) >= 3.0,
                "{}: badge icon contrast too low",
                theme.name
            );
        }
        assert!(
            !command_body_non_empty("")
                && !command_body_non_empty("\n")
                && !command_body_non_empty("\r\n\r\n")
        );
        assert!(command_body_non_empty("ls\n"));
        assert!(STYLE.contains("window.korterm-modal-window button.suggested-action:disabled"));
    }

    #[test]
    fn preference_switch_style_keeps_hit_target_and_rounded_border() {
        let block = |selector: &str| -> &str {
            let start = STYLE.find(selector).expect("selector in CSS");
            let open = STYLE[start..].find('{').expect("opening brace") + start;
            let end = STYLE[open..].find('}').expect("closing brace") + open;
            &STYLE[open..end]
        };
        let track = block("window.korterm-modal-window.korterm-own-colors switch {");
        assert!(track.contains("min-width: 40px;"));
        assert!(track.contains("min-height: 20px;"));
        assert!(track.contains("border: 4px solid transparent;"));
        assert!(track.contains("border-radius: 9999px;"));
        assert!(track.contains("background-image: none;"));
        assert!(track.contains("background-clip: padding-box;"));
        assert!(!track.contains("background-size:"));
        let hover = block("window.korterm-modal-window.korterm-own-colors switch:hover {");
        assert!(hover.contains("background-color: #fbfce6;"));
        let checked = block("window.korterm-modal-window.korterm-own-colors switch:checked {");
        assert!(checked.contains("background-color: #fbfce5;"));
        let checked_hover =
            block("window.korterm-modal-window.korterm-own-colors switch:checked:hover {");
        assert!(checked_hover.contains("background-color: #fbfce4;"));
        assert!(STYLE.find("switch:checked:hover {") > STYLE.find("switch:checked {"));
        let slider = block("window.korterm-modal-window.korterm-own-colors switch > slider {");
        assert!(slider.contains("min-width: 16px;"));
        assert!(slider.contains("min-height: 16px;"));
        assert!(slider.contains("margin: 2px;"));
        // Visible capsule 40 x 20 px; the transparent 4 px border gives a 48 x 28 px hit area.
        assert_eq!(20.0 + 2.0 * 4.0, 28.0);
        assert_eq!(40.0 + 2.0 * 4.0, 48.0);
        // The knob (16 px) sits inside the capsule with 2 px on each side.
        assert_eq!(40.0 - 2.0 * 2.0 - 16.0, 20.0);
    }

    #[test]
    fn native_frame_modal_scopes_frame_and_preserves_body_contrast() {
        assert!(STYLE.contains(
            "window.korterm-modal-window.korterm-own-colors.korterm-native-frame .korterm-modal-body {"
        ));
        assert!(STYLE.contains("window.korterm-own-colors .korterm-modal-body label {"));
        assert!(STYLE.contains("window.korterm-own-colors .korterm-modal-body button.flat {"));
        for theme in korterm_render::Theme::builtin() {
            let recolored = crate::chrome_theme::recolor(STYLE, &theme);
            let modal_bg = theme.from_nord_neutral(hex_rgb(0x343b49));
            let body_fg = extract_recolored(
                &recolored,
                "window.korterm-modal-window.korterm-own-colors.korterm-native-frame .korterm-modal-body {",
                "color:",
            );
            assert!(
                korterm_render::contrast_ratio(body_fg, modal_bg) >= 4.5,
                "{}: native-frame modal body contrast too low",
                theme.name
            );
        }
    }

    #[test]
    #[ignore = "requires a GTK display; run on test VM"]
    fn gtk_builtin_preference_controls_render_without_desktop_colors() {
        use gtk4::{gdk::prelude::*, graphene};

        gtk4::init().unwrap();
        let theme = korterm_render::Theme::kornord_dark();
        crate::chrome_theme::set_theme(&theme, crate::settings::InterfaceColors::Terminal);
        let win = gtk4::Window::new();
        style_window(&win, false);
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        let make_switch = |active| {
            let switch = gtk4::Switch::new();
            switch.set_active(active);
            switch.set_halign(gtk4::Align::Center);
            body.append(&switch);
            switch
        };
        let off = make_switch(false);
        let on = make_switch(true);
        let spin = gtk4::SpinButton::with_range(50.0, 200.0, 1.0);
        spin.set_halign(gtk4::Align::Center);
        spin.set_value(100.0);
        body.append(&spin);
        win.set_child(Some(&wrap_body(&body)));
        win.set_default_size(260, 160);
        win.present();
        // Wait for allocation, focus and switch transitions before sampling pixels.
        let main = gtk4::glib::MainLoop::new(None, false);
        let quit = main.clone();
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            quit.quit()
        });
        main.run();
        let render = |widget: &gtk4::Widget| {
            let paintable = gtk4::WidgetPaintable::new(Some(widget));
            let (w, h) = (paintable.intrinsic_width(), paintable.intrinsic_height());
            let snapshot = gtk4::Snapshot::new();
            paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
            let texture = win.renderer().unwrap().render_texture(
                snapshot.to_node().unwrap(),
                Some(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32)),
            );
            let stride = w as usize * 4;
            let mut pixels = vec![0; stride * h as usize];
            #[allow(deprecated)]
            texture.download(&mut pixels, stride);
            let pixels = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&p| u32::from_ne_bytes(p))
                .collect::<Vec<_>>();
            (w, h, pixels)
        };
        for (switch, track) in [(off, 0xff5b667e), (on, 0xff81a1c1)] {
            let (width, height, pixels) = render(switch.upcast_ref());
            assert!(
                width >= 48 && height >= 28,
                "switch target {width}×{height}"
            );
            let layer_bounds = |matches: &dyn Fn(u32) -> bool| {
                let mut bounds = (width, height, 0, 0);
                for (i, &pixel) in pixels.iter().enumerate() {
                    if matches(pixel) {
                        let (x, y) = (i as i32 % width, i as i32 / width);
                        bounds = (
                            bounds.0.min(x),
                            bounds.1.min(y),
                            bounds.2.max(x),
                            bounds.3.max(y),
                        );
                    }
                }
                (bounds.2 - bounds.0 + 1, bounds.3 - bounds.1 + 1)
            };
            // The outermost curve pixels can be antialiased (not exact track RGB).
            assert_eq!(layer_bounds(&|pixel| pixel >> 24 > 16), (40, 20));
            let (w, h) = layer_bounds(&|pixel| pixel == track);
            assert!((38..=40).contains(&w) && h == 20, "solid track {w}×{h}");
            let (w, h) = layer_bounds(&|pixel| pixel == 0xff2e3440);
            assert!(
                (14..=16).contains(&w) && (14..=16).contains(&h),
                "solid knob {w}×{h}"
            );
        }
        let text = spin.first_child().expect("spinbutton text node");
        let (_, _, pixels) = render(&text);
        let background = pixels
            .iter()
            .filter(|&&p| p == 0xff2e3440 || p == 0)
            .count();
        assert!(
            background > pixels.len() / 2,
            "spin text has a desktop-theme background"
        );
        win.close();
    }

    #[test]
    #[ignore = "requires a GTK display; run on test VM"]
    fn gtk_confirm_command_uses_korterm_code_frame_supports_editing_and_blocks_empty() {
        gtk4::init().unwrap();
        crate::tabler_icons::init();
        crate::chrome_theme::set_theme(
            &korterm_render::Theme::kornord_dark(),
            crate::settings::InterfaceColors::Terminal,
        );
        let parent = gtk4::Window::new();
        parent.present();

        let result: Rc<RefCell<Option<Option<String>>>> = Rc::new(RefCell::new(None));
        confirm_command(
            CommandConfirm {
                parent: Some(&parent),
                title: "Run command?",
                detail: Some("Target: local"),
                command: "echo initial\n",
                font: Some(("Monospace", 12.0)),
                cancel_label: "Cancel",
                accept_label: "Run",
                style: ConfirmStyle::Primary,
                require_non_empty: true,
            },
            {
                let result = Rc::clone(&result);
                move |edited| *result.borrow_mut() = Some(edited)
            },
        );

        let dialog = gtk4::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Window>().ok())
            .find(|w| w.transient_for().as_ref() == Some(&parent))
            .expect("confirm_command dialog");
        assert!(dialog.is_resizable());
        assert!(!dialog.is_modal(), "confirm_command must be non-modal");
        let (mon_w, _) = crate::plugins::monitor_work_bounds(Some(&parent));
        if mon_w >= 800 {
            assert!(
                dialog.default_width() >= 700,
                "confirm_command default width should be widened, got {}",
                dialog.default_width()
            );
        }
        let header = dialog
            .titlebar()
            .and_downcast::<gtk4::HeaderBar>()
            .expect("modal headerbar");
        assert_eq!(
            header.decoration_layout().as_deref(),
            Some(":minimize,maximize,close")
        );

        fn walk(widget: &gtk4::Widget, f: &mut impl FnMut(&gtk4::Widget)) {
            f(widget);
            let mut child = widget.first_child();
            while let Some(current) = child {
                walk(&current, f);
                child = current.next_sibling();
            }
        }
        let mut has_frame = false;
        let mut has_foreign = false;
        let mut has_detail = false;
        let mut text_view: Option<gtk4::TextView> = None;
        let mut wrap_check: Option<gtk4::CheckButton> = None;
        let mut accept_btn: Option<gtk4::Button> = None;
        walk(dialog.upcast_ref(), &mut |w| {
            if w.has_css_class("korterm-code-frame") {
                has_frame = true;
            }
            if w.has_css_class("confirm-code-text") || w.has_css_class("confirm-code-scroll") {
                has_foreign = true;
            }
            if w.has_css_class("korterm-modal-detail") {
                if let Some(label) = w.downcast_ref::<gtk4::Label>() {
                    has_detail = label.text() == "Target: local";
                }
            }
            if w.has_css_class("korterm-code-text") {
                text_view = w.clone().downcast::<gtk4::TextView>().ok();
            }
            if w.has_css_class("korterm-wrap-toggle") {
                wrap_check = w.clone().downcast::<gtk4::CheckButton>().ok();
            }
            if w.has_css_class("suggested-action") {
                accept_btn = w.clone().downcast::<gtk4::Button>().ok();
            }
        });
        assert!(has_frame, "confirm_command must use .korterm-code-frame");
        assert!(
            !has_foreign,
            "confirm_command must not use confirm_overlay CSS classes"
        );
        assert!(has_detail, "confirm_command must show optional detail");

        let view = text_view.expect("TextView");
        assert!(!view.accepts_tab());
        assert_eq!(view.wrap_mode(), gtk4::WrapMode::None);
        let scroll = view
            .ancestor(gtk4::ScrolledWindow::static_type())
            .and_downcast::<gtk4::ScrolledWindow>()
            .expect("ScrolledWindow");
        assert!(scroll.has_css_class("korterm-code-scroll"));

        let wrap = wrap_check.expect("wrap toggle");
        wrap.set_active(true);
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(view.wrap_mode(), gtk4::WrapMode::WordChar);
        assert_eq!(scroll.hscrollbar_policy(), gtk4::PolicyType::Never);

        let accept = accept_btn.expect("accept button");
        assert!(accept.is_sensitive());
        let buffer = view.buffer();
        buffer.set_text("\n");
        while glib::MainContext::default().iteration(false) {}
        assert!(!accept.is_sensitive());

        buffer.set_text("echo edited\n");
        while glib::MainContext::default().iteration(false) {}
        assert!(accept.is_sensitive());
        accept.emit_clicked();
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(*result.borrow(), Some(Some("echo edited\n".to_string())));

        // Verify window close / cancel path yields Some(None).
        let cancel_result: Rc<RefCell<Option<Option<String>>>> = Rc::new(RefCell::new(None));
        confirm_command(
            CommandConfirm {
                parent: Some(&parent),
                title: "Paste?",
                detail: None,
                command: "ls",
                font: None,
                cancel_label: "Cancel",
                accept_label: "Paste",
                style: ConfirmStyle::Primary,
                require_non_empty: true,
            },
            {
                let cancel_result = Rc::clone(&cancel_result);
                move |edited| *cancel_result.borrow_mut() = Some(edited)
            },
        );
        let dialog2 = gtk4::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Window>().ok())
            .find(|w| w.transient_for().as_ref() == Some(&parent))
            .expect("second dialog");
        dialog2.close();
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(*cancel_result.borrow(), Some(None));

        // Verify checked confirmation stays open with an inline error on rejection, then closes
        // once delivery succeeds.
        let closed_count = Rc::new(Cell::new(0usize));
        let attempts = Rc::new(Cell::new(0usize));
        let rejected_once: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        confirm_command_checked(
            CommandConfirm {
                parent: Some(&parent),
                title: "Run checked?",
                detail: Some("Target: tab 1 · pane 1"),
                command: "echo checked\n",
                font: None,
                cancel_label: "Cancel",
                accept_label: "Run",
                style: ConfirmStyle::Primary,
                require_non_empty: true,
            },
            {
                let attempts = Rc::clone(&attempts);
                let rejected_once = Rc::clone(&rejected_once);
                move |edited| {
                    let n = attempts.get() + 1;
                    attempts.set(n);
                    if n == 1 {
                        Err("Switch back to the confirmed tab".into())
                    } else {
                        *rejected_once.borrow_mut() = Some(edited);
                        Ok(())
                    }
                }
            },
            {
                let closed_count = Rc::clone(&closed_count);
                move || closed_count.set(closed_count.get() + 1)
            },
        );
        let dialog3 = gtk4::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Window>().ok())
            .find(|w| w.transient_for().as_ref() == Some(&parent))
            .expect("checked dialog");
        assert!(!dialog3.is_modal());
        assert!(is_command_confirm_active(&parent));
        let mut accept3: Option<gtk4::Button> = None;
        let mut error3: Option<gtk4::Label> = None;
        walk(dialog3.upcast_ref(), &mut |w| {
            if w.has_css_class("suggested-action") {
                accept3 = w.clone().downcast::<gtk4::Button>().ok();
            }
            if w.has_css_class("error") {
                error3 = w.clone().downcast::<gtk4::Label>().ok();
            }
        });
        let accept3 = accept3.expect("accept3");
        let error3 = error3.expect("error3");
        accept3.emit_clicked();
        while glib::MainContext::default().iteration(false) {}
        assert!(dialog3.is_visible());
        assert_eq!(closed_count.get(), 0);
        assert_eq!(error3.label(), "Switch back to the confirmed tab");
        assert!(rejected_once.borrow().is_none());

        accept3.emit_clicked();
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(closed_count.get(), 1);
        assert_eq!(rejected_once.borrow().as_deref(), Some("echo checked\n"));
        assert!(!is_command_confirm_active(&parent));

        parent.close();
    }
}
