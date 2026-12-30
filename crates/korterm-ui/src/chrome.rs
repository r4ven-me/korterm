//! Window chrome in the Tilix style: a header bar with actions and a thin
//! session strip under it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib, pango};

const STYLE: &str = r#"
/* The rounded body clip exposes the GtkWindow below it at the lower corners and along fractional
   edges. In terminal-colour mode that root surface and its CSD border must use the same palette;
   otherwise a light desktop theme leaks through as bright strips around either dark or light
   built-in terminal themes. */
window.korterm-main-window.korterm-own-colors:not(.korterm-native-frame) {
    background-image: none;
    background-color: #2e3440;
    color: #d8dee9;
    border: none;
    outline: none;
}
window.korterm-main-window.korterm-own-colors:not(.korterm-native-frame) decoration {
    background-image: none;
    background-color: #2e3440;
    border: none;
    outline: none;
    box-shadow: none;
}
window.korterm-main-window.korterm-native-frame headerbar.korterm-main-header {
    border-radius: 0;
    box-shadow: none;
}
/* The title bar of the main window. With `interface-colors = gtk` the GTK theme draws the bar
   and all of its buttons. In `terminal` mode the window has the `korterm-own-colors` class
   (set by chrome_theme): keep the same compact, flat layout, but recolour it from the terminal
   theme. Only the window controls deliberately differ — they use ordinary symbolic icons rather
   than GTK-theme artwork such as traffic lights. */
/* Every button of the title bar and of the tab strip is the same size: a 28 px square inside a
   1 px outline (the tab buttons are as high, as wide as their text needs). */
headerbar.korterm-main-header button {
    min-width: 28px;
    min-height: 28px;
    padding: 0;
    margin: 3px 2px;
}
headerbar.korterm-main-header button:not(.titlebutton) { border-width: 1px; }
/* GtkMenuButton has an outer `menubutton` node around its real toggle button. Keep that wrapper
   invisible so header menu controls have exactly one surface, like every neighbouring action. */
headerbar.korterm-main-header button.header-panel-open {
    background-image: none;
    background-color: #fbfcde;
    color: #eceff4;
    border-radius: 6px;
}
headerbar.korterm-main-header .header-menu-button {
    background: transparent;
    border: none;
    box-shadow: none;
    margin: 0;
    padding: 0;
}
window.korterm-own-colors headerbar.korterm-main-header {
    background-image: none;
    background-color: #2b313c;
    color: #d8dee9;
    border: none;
    box-shadow: none;
}
window.korterm-own-colors headerbar.korterm-main-header label,
window.korterm-own-colors headerbar.korterm-main-header .title {
    color: inherit;
}
/* Match the current GTK header buttons: flat at rest, accented on hover and press. */
window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton) {
    background-image: none;
    background-color: transparent;
    color: #d8dee9;
    border: 1px solid transparent;
    border-radius: 6px;
    box-shadow: none;
    margin: 3px 2px;
    padding: 0;
    min-width: 28px;
    min-height: 28px;
}
window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton).header-panel-open {
    background-color: #434c5e;
    color: #eceff4;
    border-color: alpha(#d8dee9, 0.18);
}
window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):hover {
    background-color: #81a1c1;
    color: #fbfce9;
    border-color: transparent;
}
window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):active,
window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):checked {
    background-color: alpha(#81a1c1, 0.85);
    color: #fbfce8;
}
/* GTK themes may replace these icons with assets or paint both the title button and its image.
   In the built-in look, keep one circular hover surface and expose the normal symbolic icon. */
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.minimize,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.maximize,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.close {
    background-image: none;
    background-color: transparent;
    color: #d8dee9;
    border: 1px solid transparent;
    border-radius: 9999px;
    box-shadow: none;
    outline: none;
    -gtk-icon-shadow: none;
    min-width: 28px;
    min-height: 28px;
    margin: 8px 2px;
    padding: 0;
}
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button image {
    background-image: none;
    background-color: transparent;
    color: #d8dee9;
    border: 0;
    border-radius: 0;
    box-shadow: none;
    outline: none;
    margin: 0;
    padding: 0;
}
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.minimize:hover,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.minimize:active,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.maximize:hover,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.maximize:active {
    background-image: none;
    background-color: #434c5e;
    color: #eceff4;
}
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button:hover image,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button:active image {
    background-image: none;
    background-color: transparent;
    color: #eceff4;
}
/* A close action is destructive, not the desktop's generic selection action. This also avoids
   Breeze GTK painting it bright blue while the pointer is over it. Scoped to the built-in look:
   with the GTK theme the desktop draws its own close button, and a flat override here would
   replace its round hover shape with a square. */
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.close:hover,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.close:active {
    background-image: none;
    background-color: #bf616a;
    color: white;
}
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.close:hover image,
window.korterm-own-colors headerbar.korterm-main-header windowcontrols button.close:active image {
    color: white;
}
.session-strip {
    background-color: #343b49;
    padding: 3px 6px;
    /* 4px above, as the command bar has below it: the two bars float at the same distance from
       the title bar and from the window's edge. */
    margin: 4px 6px 2px 6px;
    border-radius: 10px;
}
.session-strip label {
    font-size: 0.85em;
}
.session-strip.main-row {
    background-color: #343b49;
}
.session-strip.main-row.has-lower-row {
    border-radius: 10px;
    margin: 4px 6px 0 6px;
    padding: 3px 6px;
}
.session-strip.lower-row {
    background-color: #2e3440;
    border-radius: 0 0 10px 10px;
    margin: 0 18px 2px 18px;
    padding: 2px 6px 3px 6px;
    box-shadow: inset 0 1px alpha(#81a1c1, 0.55);
    border: 1px solid alpha(#4c566a, 0.32);
    border-top: none;
}

.session-strip .linked {
    border-radius: 8px;
}
/* An outline on standalone strip buttons (such as the new-tab button), so they stay apart on a
   theme whose buttons are flat and close to the strip's colour. Scoped to direct children so it
   never competes with `.session-tab-group` inner buttons. */
.session-strip > button {
    background-image: none;
    border: 1px solid #4c566a;
    color: #d8dee9;
}
.session-strip > button image {
    color: inherit;
}
.session-strip > button:hover {
    background-image: none;
    background-color: #434c5e;
    border-color: #5b6780;
    color: #eceff4;
}
.session-strip .close-action {
    color: #d8dee9;
}
.session-strip button.strip-icon {
    min-width: 28px;
    min-height: 28px;
    padding: 0;
}
/* Keep the full click target while making the tab's close glyph quieter than toolbar actions. */
.session-strip button.tab-close image {
    -gtk-icon-size: 16px;
}
/* Fallback for any checked button in the strip: stay on the neutral elevated surface rather than
   the GTK theme's selection accent. */
.session-strip button:checked {
    background-image: none;
    background-color: #4c566a;
    color: #fbfdff;
}
/* Terminal tab pills: one unified rounded container holding the title toggle and the close button.
   Inactive tabs sit calmly recessed on the strip; the focused tab rises to an elevated neutral
   surface with a crisp edge and subtle top highlight. All tab surfaces follow the active theme's
   neutral ramp rather than the desktop selection blue. */
.session-strip .session-tab-group {
    background-image: none;
    background-color: #2e3440;
    border: 1px solid #434c5e;
    border-radius: 8px;
    box-shadow: none;
    transition: background-color 110ms ease-out, border-color 110ms ease-out, box-shadow 110ms ease-out;
}
.session-strip .session-tab-group.tab-current:not(.tab-active) {
    background-color: #3a4252;
    border-color: #4f5a6f;
}
.session-strip .session-tab-group:not(.tab-active):hover {
    background-color: #3c4454;
    border-color: #556178;
}
.session-strip .session-tab-group.tab-active {
    background-color: #4c566a;
    border-color: #6e7b94;
    box-shadow: inset 0 1px alpha(#eceff4, 0.12);
}
.session-strip .session-tab-group.tab-active:hover {
    background-color: #556076;
    border-color: #7b89a4;
    box-shadow: inset 0 1px alpha(#eceff4, 0.16);
}
/* Preserve the desktop-theme active shades without changing the built-in tab hierarchy. */
window:not(.korterm-own-colors) .session-strip .session-tab-group.tab-active {
    background-color: #fbfcdd;
    border-color: #fbfcdc;
}
window:not(.korterm-own-colors) .session-strip .session-tab-group.tab-active:hover {
    background-color: #fbfcdb;
    border-color: #fbfcda;
}
/* Strip GTK theme borders, gradients and checked fills from the inner buttons so title and close
   share one seamless tab pill. Keep `box-shadow: none` on the base selector so dynamic accent
   underlines (`.linked.accent-*`) and drop markers win cleanly. */
.session-strip .session-tab-group > button {
    background-image: none;
    background-color: transparent;
    border: 0;
    box-shadow: none;
    text-shadow: none;
    -gtk-icon-shadow: none;
    transition: background-color 110ms ease-out, color 110ms ease-out;
}
.session-strip .session-tab-group > button:hover,
.session-strip .session-tab-group > button:active,
.session-strip .session-tab-group > button:checked,
.session-strip .session-tab-group > button:checked:hover {
    background-image: none;
    background-color: transparent;
    border: 0;
}
.session-strip .session-tab-group > button:focus-visible {
    outline: 2px solid #88c0d0;
    outline-offset: -2px;
}
.session-strip .session-tab-group > button.session-tab {
    border-radius: 7px 0 0 7px;
    color: #fbfdfe;
}
.session-strip .session-tab-group > button.session-tab label,
.session-strip .session-tab-group > button.session-tab image {
    color: inherit;
}
.session-strip .session-tab-group:not(.tab-active):hover > button.session-tab {
    background-color: transparent;
    color: #fbfdfd;
}
.session-strip .session-tab-group:not(.tab-active) > button.session-tab:active {
    background-color: #363e4d;
    color: #fbfdfd;
}
.session-strip .session-tab-group.tab-active > button.session-tab,
.session-strip .session-tab-group.tab-active > button.session-tab:checked,
.session-strip .session-tab-group.tab-active > button.session-tab:checked:hover {
    background-color: transparent;
    color: #fbfdff;
}
.session-strip .session-tab-group.tab-active > button.session-tab:active,
.session-strip .session-tab-group.tab-active > button.session-tab:checked:active {
    background-color: #434c5e;
    color: #fbfdff;
}
.session-strip .session-tab-group > button.playback-action {
    border-radius: 0;
    color: #fbfdfe;
}
.session-strip .session-tab-group.tab-active > button.playback-action {
    color: #fbfdff;
}
.session-strip .session-tab-group > button.playback-action image {
    color: inherit;
}
.session-strip .session-tab-group > button.playback-action:not(:disabled) {
    background-color: alpha(#81a1c1, 0.12);
    opacity: 1;
}
.session-strip .session-tab-group > button.playback-action:not(:disabled) image {
    opacity: 1;
}
.session-strip .session-tab-group > button.playback-action:hover:not(:disabled) {
    background-color: alpha(#81a1c1, 0.26);
}
.session-strip .session-tab-group > button.playback-action:active:not(:disabled) {
    background-color: alpha(#81a1c1, 0.36);
}
.session-strip .session-tab-group > button.tab-zoom {
    border-radius: 7px 0 0 7px;
    min-height: 28px;
    min-width: 28px;
    padding: 0;
    margin: 0;
    color: #fbfdfe;
}
.session-strip .session-tab-group:not(.tab-active):hover > button.tab-zoom {
    color: #fbfdfd;
}
.session-strip .session-tab-group.tab-active > button.tab-zoom {
    color: #fbfdff;
}
.session-strip .session-tab-group > button.tab-zoom image {
    -gtk-icon-size: 16px;
    color: inherit;
}
.session-strip .session-tab-group > button.tab-zoom:hover {
    background-color: alpha(#81a1c1, 0.22);
}
.session-strip .session-tab-group > button.tab-zoom:active {
    background-color: alpha(#81a1c1, 0.34);
}
.session-strip .session-tab-group > button.tab-zoom.zoomed,
.session-strip .session-tab-group.tab-active > button.tab-zoom.zoomed,
.session-strip .session-tab-group:not(.tab-active):hover > button.tab-zoom.zoomed {
    background-color: #fbfcd8;
    color: #fbfcd6;
}
.session-strip .session-tab-group > button.tab-zoom.zoomed:hover,
.session-strip .session-tab-group > button.tab-zoom.zoomed:active,
.session-strip .session-tab-group.tab-active > button.tab-zoom.zoomed:hover,
.session-strip .session-tab-group.tab-active > button.tab-zoom.zoomed:active {
    background-color: #fbfcd7;
    color: #fbfcd6;
}
.session-strip .session-tab-group > button.tab-zoom + button.session-tab {
    border-radius: 0;
}
.session-strip .session-tab-group > button.tab-close {
    border-radius: 0 7px 7px 0;
    color: #fbfdfb;
}
.session-strip .session-tab-group > button.tab-close image {
    color: inherit;
}
.session-strip .session-tab-group:not(.tab-active):hover > button.tab-close {
    color: #fbfdfc;
}
.session-strip .session-tab-group.tab-active > button.tab-close {
    color: #fbfdfc;
}
.session-strip .session-tab-group > button.close-action.tab-close:hover {
    background-color: #fbfdfa;
    color: #fbfdf8;
}
.session-strip .session-tab-group > button.close-action.tab-close:active {
    background-color: #fbfdf9;
    color: #fbfdf8;
}
.session-strip .session-tab-group > button.session-tab {
    min-height: 28px;
    padding: 0 8px;
    margin: 0;
}
.session-strip .session-tab-group > button.tab-close {
    min-height: 28px;
    min-width: 28px;
    padding: 0;
    margin: 0;
}
.session-strip.lower-row .session-tab-group > button.session-tab {
    padding: 0 7px;
}
.session-strip.lower-row .session-tab-group,
.session-strip.lower-row .session-tab-group.tab-current:not(.tab-active) {
    border-radius: 6px;
}
.session-strip .session-numbers button.session-current {
    background-image: none;
    background-color: #fcfcfc;
    border-color: #a3be8c;
    color: #fcfcfb;
}
.session-strip .session-numbers button.session-current label { color: inherit; }
.session-strip .session-numbers button.session-current:checked {
    background-color: #fcfcfc;
}
/* In the built-in look the lower row must not merge with the terminal (#2e3440, the same colour
   as the canvas), so it sits one step above it and the main row sits above that. */
window.korterm-own-colors .session-strip.main-row {
    background-color: #434c5e;
}
window.korterm-own-colors .session-strip.lower-row {
    background-color: #3b4252;
    border: 1px solid alpha(#4c566a, 0.45);
    border-top: none;
    box-shadow: inset 0 1px alpha(#81a1c1, 0.45);
}
window.korterm-own-colors .session-strip.main-row .session-tab-group {
    background-color: #343b49;
    border-color: #4c566a;
}
window.korterm-own-colors .session-strip.lower-row .session-tab-group {
    background-color: #2e3440;
    border-color: #4c566a;
}
window.korterm-own-colors .session-strip .session-tab-group.tab-current:not(.tab-active) {
    background-color: #3b4252;
    border-color: #5b6780;
}
window.korterm-own-colors .session-strip .session-tab-group:not(.tab-active):hover {
    background-color: #4c566a;
    border-color: #6e7b94;
}
window.korterm-own-colors .session-strip .session-tab-group.tab-active {
    background-color: #556076;
    border-color: #7b89a4;
    box-shadow: inset 0 1px alpha(#eceff4, 0.14);
}
window.korterm-own-colors .session-strip .session-tab-group.tab-active:hover {
    background-color: #5b6780;
    border-color: #8896b2;
}
window.korterm-own-colors .session-strip.lower-row .session-tab-group.tab-current:not(.tab-active) {
    background-color: #343b49;
}
window.korterm-own-colors .session-strip.lower-row .session-tab-group:not(.tab-active):hover {
    background-color: #434c5e;
}
window.korterm-own-colors .session-strip > button {
    background-color: #343b49;
    border-color: #556076;
    color: #fdfdfd;
}
window.korterm-own-colors .session-strip > button:hover { background-color: #4c566a; }
/* The question dialogs (exit, close, delete). GTK draws them; a GTK theme or the user's gtk.css can
   give them a dark background and a dark text colour at once. Set both, so the text stays readable. */
/* Slightly rounded corners for every popup: menus, popovers, dialogs and the settings windows. */
popover > contents {
    border-radius: 10px;
}
popover modelbutton,
popover.menu button.model {
    border-radius: 6px;
}
/* A popover belongs to the built-in chrome too. Define both its surface and foreground, rather
   than leaving a light Ubuntu menu under text inherited from the dark header. */
window.korterm-own-colors popover > contents {
    background-image: none;
    background-color: #3b4252;
    color: #d8dee9;
    border: 1px solid #4c566a;
}
/* GtkPopover paints its pointer as a separate node; Breeze otherwise leaves it white above the
   already dark contents. */
window.korterm-own-colors popover > arrow {
    background-image: none;
    background-color: #3b4252;
    border-color: #4c566a;
    box-shadow: none;
}
window.korterm-own-colors popover modelbutton,
window.korterm-own-colors popover.menu button.model {
    background-image: none;
    background-color: transparent;
    color: #d8dee9;
}
window.korterm-own-colors popover modelbutton label,
window.korterm-own-colors popover.menu button.model label {
    color: inherit;
}
window.korterm-own-colors popover modelbutton:hover,
window.korterm-own-colors popover.menu button.model:hover {
    background-image: none;
    background-color: #434c5e;
    color: #eceff4;
}
window.korterm-own-colors popover modelbutton:disabled,
window.korterm-own-colors popover.menu button.model:disabled {
    color: alpha(#d8dee9, 0.45);
}
window.csd:not(.korterm-main-window):not(.korterm-native-frame),
window.csd:not(.korterm-main-window):not(.korterm-native-frame) decoration,
window.dialog:not(.korterm-main-window):not(.korterm-native-frame),
window.dialog:not(.korterm-main-window):not(.korterm-native-frame) decoration {
    border-radius: 10px;
}
window.csd:not(.korterm-main-window):not(.korterm-native-frame) headerbar,
window.dialog:not(.korterm-main-window):not(.korterm-native-frame) headerbar {
    border-radius: 10px 10px 0 0;
}
/* GtkAlertDialog is split into independently themed surfaces. Paint the header and action area
   together with the content; otherwise light GTK themes leave white caps around the dark body. */
window.dialog.message,
window.dialog.message headerbar,
window.dialog.message .dialog-action-area {
    background-image: none;
    background-color: #2e3440;
    color: #d8dee9;
    box-shadow: none;
}
window.dialog.message headerbar {
    border-bottom: none;
}
window.dialog.message .dialog-action-area {
    border-top: none;
}
window.dialog.message label,
window.dialog.message button,
window.dialog.message button label {
    color: #d8dee9;
}
window.dialog.message .dialog-action-area button {
    background-image: none;
    background-color: #3b4252;
    border: 1px solid #5b6780;
    border-radius: 8px;
    margin: 4px;
    box-shadow: inset 0 1px alpha(#eceff4, 0.08), 0 1px 2px rgba(0, 0, 0, 0.28);
}
window.dialog.message .dialog-action-area button label {
    color: #fdfdfd;
}
window.dialog.message .dialog-action-area button:hover {
    background-color: #4c566a;
    border-color: #81a1c1;
    color: #eceff4;
}
window.dialog.message .dialog-action-area button:active,
window.dialog.message .dialog-action-area button:checked {
    background-color: #434c5e;
    box-shadow: inset 0 2px 4px rgba(0, 0, 0, 0.28);
    color: #eceff4;
}
window.dialog.message .dialog-action-area button:hover label,
window.dialog.message .dialog-action-area button:active label,
window.dialog.message .dialog-action-area button:checked label {
    color: #fdfdfd;
}
/* Draw insertion markers on the outer edges of the tab pill so backgrounds do not cover them. */
.session-strip .session-tab-group.drop-before > button:first-child {
    box-shadow: inset 5px 0 #fcfdfd, inset 8px 0 alpha(#fcfdfd, 0.32);
}
.session-strip .session-tab-group.drop-after > button:last-child {
    box-shadow: inset -5px 0 #fcfdfd, inset -8px 0 alpha(#fcfdfd, 0.32);
}
.session-strip .session-tab-group.tab-playback > button {
    box-shadow: inset 0 -3px #88c0d0;
}
.session-strip .session-tab-group.tab-playback.drop-before > button:first-child {
    box-shadow: inset 5px 0 #fcfdfd, inset 8px 0 alpha(#fcfdfd, 0.32), inset 0 -3px #88c0d0;
}
.session-strip .session-tab-group.tab-playback.drop-after > button:last-child {
    box-shadow: inset -5px 0 #fcfdfd, inset -8px 0 alpha(#fcfdfd, 0.32), inset 0 -3px #88c0d0;
}
.session-strip .stack-pending { outline: 1px dashed #81a1c1; }
.session-strip .stack-ready { outline: 3px solid #a3be8c; background: alpha(#a3be8c, 0.25); }
/* Keep the session switchers and new-session button compact without a box background. */
headerbar.korterm-main-header .session-numbers {
    margin: 0;
    padding: 0;
    background: transparent;
    border: none;
}
headerbar.korterm-main-header .session-numbers button {
    margin: 3px 0;
    min-height: 28px;
    min-width: 28px;
    border-radius: 6px;
    padding: 0;
}
window.korterm-own-colors headerbar.korterm-main-header .session-numbers button:not(.titlebutton) {
    margin: 3px 0;
    border-radius: 6px;
}
/* The bar under the row of the group that receives keyboard input. */
.session-numbers button {
    min-height: 28px;
    min-width: 28px;
    padding: 0;
}
headerbar.korterm-main-header .session-numbers button.session-switch,
window.korterm-own-colors headerbar.korterm-main-header .session-numbers button.session-switch {
    padding: 0 8px;
}
headerbar.korterm-main-header .session-numbers button.session-number,
window.korterm-own-colors headerbar.korterm-main-header .session-numbers button.session-number {
    min-width: 28px;
    padding: 0 4px;
}
.session-numbers button.session-number label {
    font-size: 0.95em;
    font-weight: 600;
}
.group-bar {
    background-color: #a3be8c;
    border-radius: 2px;
}
.tab-drag-label {
    padding: 2px 10px;
    border-radius: 8px;
    background-color: #434c5e;
    color: #eceff4;
    opacity: 0.9;
}
/* Hints in empty fields are dimmer than typed text, so they are not taken for values. The
   theme's own placeholder colour is light, and a defined colour name does not reach it, so the
   placeholder node is set directly. */
placeholder { color: #6b7385; }
/* The record button while the focused pane is being recorded. */
.recording image { color: #bf616a; }
.ai-record-stop image { color: #fdfdfe; }
.ai-record-stop:hover image { color: #fdfdff; }
.close-action:hover {
    background-image: none;
    background-color: alpha(#bf616a, 0.85);
    color: white;
}
.close-action:active {
    background-image: none;
    background-color: #bf616a;
    color: white;
}
/* One shape for every hover hint: small, rounded, Nord colours. */
popover.header-action-preview > contents,
popover.quick-preview-popup > contents {
    background-color: #2e3440;
    background-image: none;
    border: 1px solid #4c566a;
    border-radius: 8px;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.35);
    padding: 0;
}
popover.header-action-preview > contents label,
popover.quick-preview-popup > contents label {
    color: #eceff4;
    font-size: 0.9em;
}
tooltip,
tooltip.background {
    background-color: #2e3440;
    background-image: none;
    border: 1px solid #4c566a;
    border-radius: 8px;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.35);
    color: #eceff4;
    padding: 4px 8px;
}
tooltip label,
tooltip.background label {
    color: #eceff4;
    font-size: 0.9em;
}
"#;

/// Width of a tab name, in characters, at least. Shared by the tab label and the rename field.
/// Widest the rename field gets, in characters.
const TAB_NAME_MAX_CHARS: i32 = 40;
/// Characters of a session's name its button shows.
const SESSION_LABEL_CHARS: usize = 16;

/// Smallest movement, in logical pixels, that turns a press on a tab into a drag.
const DRAG_THRESHOLD: f64 = 8.0;

/// Position and size of one group's tab row overlay, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowBounds {
    pub session: usize,
    pub group: usize,
    pub level: Option<u64>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One group's tab row, as the window lays it out: the group, its tab titles and the active
/// Split/zoom button state shown on the left side of a tab when splits exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabSplit {
    None,
    Split { current: usize, total: usize },
    Zoomed { current: usize, total: usize },
}

impl TabSplit {
    fn position(self) -> Option<(usize, usize)> {
        match self {
            Self::None => None,
            Self::Split { current, total } | Self::Zoomed { current, total } => {
                Some((current, total))
            }
        }
    }
}

/// One tab row: the tabs it holds, its active tab, the group it belongs to, whether it is the
/// focused one, and where the row goes over the terminal area (logical pixels).
pub struct RowPlacement {
    pub session: usize,
    pub indices: Vec<usize>,
    /// Real insertion boundaries before and after each visible entry.
    pub boundaries: Vec<(usize, usize)>,
    pub stacks: Vec<Option<u64>>,
    /// Member count for each visible entry; ordinary tabs have one member.
    pub counts: Vec<usize>,
    pub level: Option<u64>,
    pub group: usize,
    /// Whether this is the focused group, which keyboard input goes to.
    pub focused: bool,
    pub titles: Vec<String>,
    /// A colour (`#rrggbb`) for the stripe along the bottom of each tab, for the tabs that have
    /// one; parallel to `titles`.
    pub accents: Vec<Option<String>>,
    /// Stable IDs of read-only recording playback tabs; parallel to `titles`.
    pub playback: Vec<Option<u64>>,
    /// Split/zoom indicator button state for each visible entry; parallel to `titles`.
    pub splits: Vec<TabSplit>,
    pub active: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl RowPlacement {
    pub fn bounds(&self) -> RowBounds {
        RowBounds {
            session: self.session,
            group: self.group,
            level: self.level,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// Logical row sizes include CSS margins. Device scaling is applied by the caller.
/// Buttons remain at least 28 px high even in the subordinate row.
pub(crate) fn tab_height() -> f32 {
    28.0_f32.max(24.0 * crate::settings::interface_scale_factor() + 2.0)
}

pub(crate) fn tab_row_height(_window_scale: f32) -> f32 {
    tab_height() + 14.0 // tab border (2), padding (6), margins (6)
}

pub(crate) fn lower_tab_row_height(_window_scale: f32) -> f32 {
    tab_height() + 10.0 // tab border (2), padding (5), seam (1), bottom margin (2)
}

pub(crate) fn lower_tab_row_offset(_window_scale: f32) -> f32 {
    tab_height() + 12.0 // tab border (2), padding (6), top margin (4)
}

pub(crate) fn tab_rows_total_height(scale: f32, has_lower: bool) -> f32 {
    if has_lower {
        lower_tab_row_offset(scale) + lower_tab_row_height(scale)
    } else {
        tab_row_height(scale)
    }
}

/// Where a dragged tab was released.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drop {
    /// On a tab row: into `group`, at position `index` among its tabs.
    Row {
        group: usize,
        index: usize,
        stack: Option<u64>,
    },
    Stack {
        group: usize,
        index: usize,
    },
    /// Moves a whole stack within its spatial group's main row.
    ReorderStack {
        group: usize,
        stack: u64,
        index: usize,
    },
    /// Anywhere else: the window decides from the position, in window coordinates.
    Window {
        x: f64,
        y: f64,
    },
}

/// Callbacks for tab actions. Each takes the group and the tab index it concerns.
#[derive(Clone)]
pub struct TabActions {
    pub rename_stack: Rc<dyn Fn(usize, u64, String)>,
    pub color_stack: Rc<dyn Fn(usize, u64, String)>,
    pub ungroup_stack: Rc<dyn Fn(usize, u64)>,
    pub detach: Rc<dyn Fn(usize, usize)>,
    pub select: Rc<dyn Fn(usize, usize)>,
    pub close: Rc<dyn Fn(usize, usize)>,
    pub toggle_zoom: Rc<dyn Fn(usize, usize)>,
    pub(crate) playback: Rc<dyn Fn(usize, u64, crate::PlaybackKey)>,
    pub double_click_empty_new_tab: bool,
    pub middle_click_tab_close: bool,
    /// Group, tab index and the new name; an empty name restores the automatic title.
    pub rename: Rc<dyn Fn(usize, usize, String)>,
    /// Moves the tab (group, index) to where it was released.
    pub drop: Rc<dyn Fn(usize, usize, Drop)>,
    /// Pointer position in window coordinates while a tab is dragged, for the drop hints.
    pub drag_over: Rc<dyn Fn(usize, usize, f64, f64)>,
    /// Opens a new tab in the group, which then has the focus.
    pub new_tab: Rc<dyn Fn(usize, Option<u64>)>,
    /// Focuses the group without rebuilding the rows: a press on a row may be the start of a
    /// drag, and the tab under the pointer must survive it.
    pub focus: Rc<dyn Fn(usize)>,
    /// Rebuilds the rows from the current state, for cancelled edits.
    pub refresh: Rc<dyn Fn()>,
}

/// Shared slot holding the tab actions of the current rows, read by the drag gestures.
type ActionSlot = Rc<RefCell<Option<TabActions>>>;

/// The rows on screen, with the group each one shows.
/// What a name being edited shares with the rows: the flag that holds off rebuilds, and the
/// signatures to forget when it ends, so that the next refresh rebuilds even if nothing else
/// changed and the field is certain to go.
#[derive(Clone)]
struct EditState {
    editing: Rc<Cell<bool>>,
    signatures: Vec<Rc<RefCell<String>>>,
}

/// Per group: scroll offset of its tab list and the active tab it was last built with.
type RowKey = (usize, usize, Option<u64>);
type ScrollState = Rc<RefCell<HashMap<RowKey, (f64, usize)>>>;
#[derive(Clone)]
struct RowWidgets {
    widget: gtk4::Box,
    key: RowKey,
    indices: Vec<usize>,
    boundaries: Vec<(usize, usize)>,
    stacks: Vec<Option<u64>>,
    active: usize,
    playback: Vec<PlaybackControls>,
}
type RowList = Rc<RefCell<Vec<RowWidgets>>>;

/// Widgets the window updates: the header, one tab row per group and the drag label.
#[derive(Clone)]
pub struct Chrome {
    /// Name of the tab being dragged, drawn next to the pointer. The window puts it on top of
    /// its content.
    pub floating: gtk4::Label,
    /// Holds one tab row per group, laid over the terminal area.
    pub rows_layer: gtk4::Overlay,
    /// The rows and bars currently in `rows_layer`.
    overlays: Rc<RefCell<Vec<gtk4::Widget>>>,
    pub header: gtk4::HeaderBar,
    title: gtk4::Label,
    menu: gtk4::MenuButton,
    new_tab: gtk4::Button,
    split_side: gtk4::Button,
    split_stack: gtk4::Button,
    new_window: gtk4::Button,
    hosts: gtk4::Button,
    quick: gtk4::Button,
    /// The session recording menu.
    record: gtk4::MenuButton,
    recording_active: Cell<Option<bool>>,
    ai: gtk4::Button,
    find: gtk4::Button,
    actions: ActionSlot,
    rows: RowList,
    /// Each group's active tab, for the rows.
    actives: Rc<RefCell<Vec<(usize, usize)>>>,
    /// What the rows were last built from.
    signature: Rc<RefCell<String>>,
    /// Where the rows were last placed. A change of place alone moves the rows, it does not
    /// rebuild them: rebuilding at every step of a resize made the tabs flicker.
    geometry: Rc<RefCell<String>>,
    /// Draws the coloured stripes of ssh tabs: one rule per colour in use.
    accent_css: gtk4::CssProvider,
    accent_colors: Rc<RefCell<BTreeSet<String>>>,
    /// Per group: how far its tab list is scrolled and which tab was active when it was built.
    /// A rebuild restores the offset, or scrolls the active tab into view when it changed.
    scrolls: ScrollState,
    /// Whether a tab name is being edited. The rows are not rebuilt meanwhile, since that would
    /// remove the field.
    editing: Rc<Cell<bool>>,
    dragging: Rc<Cell<bool>>,
    /// Buttons for the sessions, numbered in the header.
    sessions: gtk4::Box,
    /// What the session buttons were last built from.
    session_signature: Rc<RefCell<String>>,
}

impl Chrome {
    pub fn new() -> Self {
        install_css();

        let header = gtk4::HeaderBar::new();
        header.set_show_title_buttons(true);
        let new_tab = flat_button(
            "korkit-tabler-plus-symbolic",
            crate::i18n::text("New tab", "Новая вкладка"),
        );
        header.pack_start(&new_tab);
        let split_stack = flat_button(
            "korkit-tabler-layout-rows-symbolic",
            crate::i18n::text("Split one above another", "Разделить по вертикали"),
        );
        header.pack_start(&split_stack);
        let split_side = flat_button(
            "korkit-tabler-columns-2-symbolic",
            crate::i18n::text("Split side by side", "Разделить по горизонтали"),
        );
        header.pack_start(&split_side);
        let find = flat_button(
            "korkit-tabler-search-symbolic",
            crate::i18n::text("Find (Ctrl+Shift+F)", "Найти (Ctrl+Shift+F)"),
        );
        header.pack_start(&find);
        let sessions = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
        sessions.add_css_class("session-numbers");
        sessions.set_valign(gtk4::Align::Center);
        header.pack_start(&sessions);

        let menu = gtk4::MenuButton::new();
        menu.set_child(Some(&crate::tabler_icons::named_image(
            "korkit-tabler-menu-2-symbolic",
        )));
        set_tooltip(&menu, crate::i18n::text("Menu", "Меню"));
        style_header_menu_button(&menu);
        // Keeps the menu apart from the window's own buttons.
        menu.set_margin_end(10);
        menu.set_menu_model(Some(&app_menu()));
        header.pack_end(&menu);
        let new_window = flat_button(
            "korkit-tabler-browser-plus-symbolic",
            crate::i18n::text("New window (Ctrl+Shift+N)", "Новое окно (Ctrl+Shift+N)"),
        );
        header.pack_end(&new_window);
        let record = gtk4::MenuButton::new();
        record.set_child(Some(&crate::tabler_icons::named_image(
            "korkit-tabler-player-record-symbolic",
        )));
        set_tooltip(
            &record,
            crate::i18n::text("Session recording", "Запись сеанса"),
        );
        style_header_menu_button(&record);
        record.set_menu_model(Some(&record_menu()));
        header.pack_end(&record);
        let hosts = flat_button(
            "korkit-tabler-server-symbolic",
            crate::i18n::text("SSH hosts", "SSH-узлы"),
        );
        hosts.set_action_name(Some("win.toggle-hosts"));
        header.pack_end(&hosts);
        let quick = flat_button(
            "korkit-tabler-terminal-2-symbolic",
            crate::i18n::text("Quick commands", "Быстрые команды"),
        );
        quick.set_action_name(Some("win.toggle-quick-bar"));
        header.pack_end(&quick);
        let ai = flat_button(
            "korkit-tabler-sparkles-symbolic",
            crate::i18n::text("AI assistant", "AI-помощник"),
        );
        ai.set_action_name(Some("win.toggle-ai-panel"));
        header.pack_end(&ai);

        let title = gtk4::Label::new(Some("KorTerm"));
        title.add_css_class("title");
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_max_width_chars(60);
        header.set_title_widget(Some(&title));

        let floating = gtk4::Label::new(None);
        floating.set_halign(gtk4::Align::Start);
        floating.set_valign(gtk4::Align::Start);
        floating.set_can_target(false);
        floating.set_visible(false);
        floating.add_css_class("tab-drag-label");

        let accent_css = gtk4::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &accent_css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }

        // Holds the rows and bars as children of the terminal area's overlay. A child only takes
        // the pointer where it is, so the rest of the area still gets its presses.
        let rows_layer = gtk4::Overlay::new();
        Self {
            floating,
            rows_layer,
            overlays: Rc::new(RefCell::new(Vec::new())),
            header,
            title,
            menu,
            new_tab,
            split_side,
            split_stack,
            new_window,
            hosts,
            quick,
            record,
            recording_active: Cell::new(None),
            ai,
            find,
            actions: Rc::new(RefCell::new(None)),
            rows: Rc::new(RefCell::new(Vec::new())),
            actives: Rc::new(RefCell::new(Vec::new())),
            signature: Rc::new(RefCell::new(String::new())),
            geometry: Rc::new(RefCell::new(String::new())),
            accent_css,
            accent_colors: Rc::new(RefCell::new(BTreeSet::new())),
            scrolls: Rc::new(RefCell::new(HashMap::new())),
            editing: Rc::new(Cell::new(false)),
            dragging: Rc::new(Cell::new(false)),
            sessions,
            session_signature: Rc::new(RefCell::new(String::new())),
        }
    }

    /// Configures the header bar as an in-window toolbar when using a native window frame,
    /// or as the window's CSD titlebar otherwise.
    pub fn set_native_frame(&self, native: bool) {
        self.header.set_show_title_buttons(!native);
        self.title.set_visible(!native);
        self.menu.set_margin_end(if native { 0 } else { 10 });
    }

    /// Shows or hides the header button of the SSH host list.
    pub fn set_hosts_button(&self, shown: bool) {
        self.hosts.set_visible(shown);
    }

    /// Highlights the SSH hosts toggle while its panel is open.
    pub fn set_hosts_active(&self, open: bool) {
        set_header_panel_open(&self.hosts, open);
    }

    pub fn set_quick_button(&self, shown: bool) {
        self.quick.set_visible(shown);
    }

    /// Highlights the quick commands toggle while its bar is open.
    pub fn set_quick_active(&self, open: bool) {
        set_header_panel_open(&self.quick, open);
    }

    /// Shows or hides the header button of session recording.
    pub fn set_record_button(&self, shown: bool) {
        self.record.set_visible(shown);
    }

    /// Shows or hides the AI assistant button.
    pub fn set_ai_button(&self, shown: bool) {
        self.ai.set_visible(shown);
    }

    /// Highlights the AI assistant toggle while its panel is open.
    pub fn set_ai_active(&self, open: bool) {
        set_header_panel_open(&self.ai, open);
    }

    #[cfg(test)]
    pub(crate) fn hosts_active(&self) -> bool {
        self.hosts.has_css_class("header-panel-open")
    }

    #[cfg(test)]
    pub(crate) fn quick_active(&self) -> bool {
        self.quick.has_css_class("header-panel-open")
    }

    #[cfg(test)]
    pub(crate) fn ai_active(&self) -> bool {
        self.ai.has_css_class("header-panel-open")
    }

    /// Marks the record button while the focused pane is being recorded.
    pub fn set_recording(&self, recording: bool) {
        if self.recording_active.replace(Some(recording)) == Some(recording) {
            return;
        }
        if recording {
            self.record.add_css_class("recording");
            self.record.set_tooltip_text(Some(crate::i18n::text(
                "Session recording: this pane is being recorded",
                "Запись сеанса: эта панель записывается",
            )));
        } else {
            self.record.remove_css_class("recording");
            self.record.set_tooltip_text(Some(crate::i18n::text(
                "Session recording",
                "Запись сеанса",
            )));
        }
    }

    /// Shows the active tab's title in the header.
    pub fn set_terminal_title(&self, title: &str) {
        self.title.set_label(title);
    }

    pub fn connect_split_side(&self, on_split: impl Fn() + 'static) {
        self.split_side.set_tooltip_text(Some(crate::i18n::text(
            "Split side by side (Ctrl+Shift+E)",
            "Разделить по горизонтали (Ctrl+Shift+E)",
        )));
        self.split_side.connect_clicked(move |_| on_split());
    }

    pub fn connect_split_stack(&self, on_split: impl Fn() + 'static) {
        self.split_stack.set_tooltip_text(Some(crate::i18n::text(
            "Split one above another (Ctrl+Shift+O)",
            "Разделить по вертикали (Ctrl+Shift+O)",
        )));
        self.split_stack.connect_clicked(move |_| on_split());
    }

    /// Runs `on_new` when the new-window button is pressed.
    pub fn connect_new_window(&self, on_new: impl Fn() + 'static) {
        self.new_window.connect_clicked(move |_| on_new());
    }

    /// Runs `on_find` when the search button is pressed.
    pub fn connect_find(&self, on_find: impl Fn() + 'static) {
        self.find.connect_clicked(move |_| on_find());
    }

    /// Runs `on_new` when the new-tab button is pressed.
    pub fn connect_new_tab(&self, on_new: impl Fn() + 'static) {
        self.new_tab.set_sensitive(true);
        self.new_tab.set_tooltip_text(Some(crate::i18n::text(
            "New tab (Ctrl+Shift+T)",
            "Новая вкладка (Ctrl+Shift+T)",
        )));
        self.new_tab.connect_clicked(move |_| on_new());
    }

    /// Shows one numbered button per session, the current one pressed, and a button for a new
    /// session. `ids` lists the sessions in their order.
    pub fn set_sessions(
        &self,
        ids: &[usize],
        names: &[Option<String>],
        current: usize,
        actions: SessionActions,
    ) {
        let SessionActions {
            select,
            new,
            rename,
            refresh,
            close,
        } = actions;
        if self.editing.get() {
            return;
        }
        // Rebuilt only when the sessions, their names or the current one change.
        let signature = format!("{ids:?}|{names:?}|{current}");
        if *self.session_signature.borrow() == signature {
            return;
        }
        *self.session_signature.borrow_mut() = signature;
        while let Some(child) = self.sessions.first_child() {
            self.sessions.remove(&child);
        }
        let state = EditState {
            editing: Rc::clone(&self.editing),
            signatures: vec![
                Rc::clone(&self.signature),
                Rc::clone(&self.session_signature),
            ],
        };
        for (number, &id) in ids.iter().enumerate() {
            let name = names.get(number).and_then(Option::as_deref);
            let button = gtk4::ToggleButton::with_label(&session_label(number, name));
            button.set_valign(gtk4::Align::Center);
            let is_current = id == current;
            button.set_active(is_current);
            button.add_css_class("flat");
            button.add_css_class("session-switch");
            if is_current {
                button.add_css_class("session-current");
            }
            if name.is_none() {
                button.add_css_class("session-number");
            }
            set_tooltip(&button, &session_tooltip(number, name));
            {
                let select = Rc::clone(&select);
                button.connect_clicked(move |button| {
                    if is_current {
                        // A toggle button turns itself off before `clicked`; the current session
                        // cannot be deselected, because there is no "no session" state.
                        button.set_active(true);
                    } else {
                        select(id);
                    }
                });
            }
            // Double-clicking a session button names the session, as with a tab.
            let click = gtk4::GestureClick::new();
            click.set_propagation_phase(gtk4::PropagationPhase::Capture);
            {
                let state = state.clone();
                let current_name = name.unwrap_or_default().to_string();
                let rename = Rc::clone(&rename);
                let refresh = Rc::clone(&refresh);
                click.connect_pressed(move |gesture, n_press, _, _| {
                    if n_press != 2 {
                        return;
                    }
                    let Some(button) = gesture.widget() else {
                        return;
                    };
                    let Some(parent) = button.parent().and_then(|w| w.downcast::<gtk4::Box>().ok())
                    else {
                        return;
                    };
                    let rename = Rc::clone(&rename);
                    let refresh = Rc::clone(&refresh);
                    // The press is ours: the button must not also toggle.
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    begin_edit(
                        &button,
                        &parent,
                        &current_name,
                        &state,
                        crate::i18n::text(
                            "Enter names the session; empty restores its number",
                            "Enter задаёт имя сеанса; пустое поле восстанавливает номер",
                        ),
                        Rc::new(move |name| match name {
                            Some(name) => rename(id, name),
                            None => refresh(),
                        }),
                    );
                });
            }
            button.add_controller(click);
            let middle = gtk4::GestureClick::new();
            middle.set_button(gdk::BUTTON_MIDDLE);
            middle.set_propagation_phase(gtk4::PropagationPhase::Capture);
            {
                let close = Rc::clone(&close);
                middle.connect_pressed(move |gesture, _, _, _| {
                    // Do not let the title bar run the desktop's middle-click action.
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    close(id);
                });
            }
            button.add_controller(middle);
            add_session_menu(&button, id, Rc::clone(&close));
            self.sessions.append(&button);
        }
        let label = crate::i18n::text("New session", "Новый сеанс");
        let add = flat_button(
            "korterm-terminal-plus-symbolic",
            crate::i18n::text(
                "New session: a clean terminal over the whole window",
                "Новый сеанс: чистый терминал на всё окно",
            ),
        );
        add.set_valign(gtk4::Align::Center);
        add.update_property(&[gtk4::accessible::Property::Label(label)]);
        add.connect_clicked(move |_| new());
        self.sessions.append(&add);
    }

    /// Marks the group `group` as the focused one: its bar under the row shows, when there is
    /// more than one group. Nothing is rebuilt.
    pub fn mark_focus(&self, group: usize) {
        for row in self.rows.borrow().iter() {
            highlight_tabs(&row.widget, row.key.1 == group, row.active);
        }
    }

    /// Whether a tab name is being edited.
    pub fn is_editing(&self) -> bool {
        self.editing.get() || self.dragging.get()
    }

    /// Cancels the current drag; row unmapping also removes its timer and pressed source.
    pub fn cancel_drag(&self) {
        self.dragging.set(false);
        self.signature.borrow_mut().clear();
        self.floating.set_visible(false);
        clear_insertion(&self.rows);
        let group = self.rows.borrow().first().map_or(0, |row| row.key.1);
        let current = self.actions.borrow().clone();
        if let Some(current) = current {
            (current.drag_over)(group, 0, -1.0, -1.0);
        }
    }

    /// Teaches the stripe stylesheet any colour it has not seen yet.
    fn ensure_accents(&self, placements: &[RowPlacement]) {
        let mut colors = self.accent_colors.borrow_mut();
        let known = colors.len();
        for color in placements.iter().flat_map(|p| p.accents.iter().flatten()) {
            if valid_color(color) {
                colors.insert(color.to_ascii_lowercase());
            }
        }
        if colors.len() != known {
            let drop =
                crate::chrome_theme::recolor("#fcfdfd", &crate::chrome_theme::active_theme());
            self.accent_css
                .load_from_data(&accent_rules_with_drop(&colors, &drop));
        }
    }

    /// Moves and resizes the rows that are on show, keeping the widgets.
    fn move_rows(&self, bounds: &[RowBounds]) {
        for widgets in self.rows.borrow().iter() {
            let row = &widgets.widget;
            if let Some(placement) = bounds
                .iter()
                .find(|p| (p.session, p.group, p.level) == widgets.key)
            {
                row.set_size_request(
                    placement.width.round() as i32,
                    placement.height.round() as i32,
                );
                row.set_margin_start(placement.x.round() as i32);
                row.set_margin_top(placement.y.round() as i32);
            }
        }
    }

    /// Repositions the existing row overlay widgets to match updated group bounds without
    /// rebuilding them.
    pub fn reposition_rows(&self, bounds: &[RowBounds]) {
        let geometry = rows_geometry_bounds(bounds);
        if *self.geometry.borrow() == geometry {
            return;
        }
        let all_present = {
            let rows = self.rows.borrow();
            rows.len() == bounds.len()
                && bounds
                    .iter()
                    .all(|b| rows.iter().any(|w| w.key == (b.session, b.group, b.level)))
        };
        if all_present {
            *self.geometry.borrow_mut() = geometry;
        } else {
            self.geometry.borrow_mut().clear();
        }
        self.move_rows(bounds);
    }

    /// Rebuilds every group's tab row at its place over the terminal area.
    pub fn set_rows(&self, placements: Vec<RowPlacement>, actions: TabActions) {
        if self.dragging.get() {
            let session = self.rows.borrow().first().map(|row| row.key.0);
            if placements.first().map(|placement| placement.session) != session {
                self.cancel_drag();
            }
        }
        if self.is_editing() {
            return;
        }
        self.ensure_accents(&placements);
        // Rebuilding while nothing changed only makes the window flicker, so it is skipped.
        let mut signature = rows_signature(&placements);
        signature.push_str(&format!(
            "interface-scale:{}|double-click:{}|middle-click:{}",
            crate::settings::interface_scale_percent(),
            actions.double_click_empty_new_tab,
            actions.middle_click_tab_close
        ));
        let bounds: Vec<RowBounds> = placements.iter().map(RowPlacement::bounds).collect();
        let geometry = rows_geometry_bounds(&bounds);
        if *self.signature.borrow() == signature {
            // The same tabs: moving or resizing the rows is all that may be left to do.
            if *self.geometry.borrow() != geometry {
                *self.geometry.borrow_mut() = geometry;
                self.move_rows(&bounds);
            }
            return;
        }
        *self.signature.borrow_mut() = signature;
        *self.geometry.borrow_mut() = geometry;
        for widget in self.overlays.borrow_mut().drain(..) {
            self.rows_layer.remove_overlay(&widget);
        }
        self.rows.borrow_mut().clear();
        *self.actions.borrow_mut() = Some(actions.clone());
        self.actives.borrow_mut().clear();
        let expanded: BTreeSet<_> = placements
            .iter()
            .filter(|p| p.level.is_some())
            .map(|p| (p.session, p.group))
            .collect();
        for placement in placements {
            self.actives
                .borrow_mut()
                .push((placement.group, placement.active));
            let (row, playback) = build_row(
                &placement,
                expanded.contains(&(placement.session, placement.group)),
                &actions,
                &self.rows,
                &self.actions,
                &self.floating,
                &self.scrolls,
                &self.dragging,
                &self.signature,
                &EditState {
                    editing: Rc::clone(&self.editing),
                    signatures: vec![
                        Rc::clone(&self.signature),
                        Rc::clone(&self.session_signature),
                    ],
                },
            );
            place_overlay(
                &self.rows_layer,
                &self.overlays,
                &row,
                placement.x,
                placement.y,
            );
            self.rows.borrow_mut().push(RowWidgets {
                widget: row,
                key: (placement.session, placement.group, placement.level),
                indices: placement.indices,
                boundaries: placement.boundaries,
                stacks: placement.stacks,
                active: placement.active,
                playback,
            });
        }
    }

    pub(crate) fn sync_playback_controls(
        &self,
        status: impl Fn(usize, u64) -> Option<korterm_core::ReplayStatus>,
    ) {
        for row in self.rows.borrow().iter() {
            for controls in &row.playback {
                controls.sync(status(row.key.1, controls.id));
            }
        }
    }
}

/// What the rows show, as text: when it changes, the rows are rebuilt. Where they are is not
/// part of it (see `rows_geometry`).
fn rows_signature(placements: &[RowPlacement]) -> String {
    let mut out = String::new();
    for placement in placements {
        let accents: Vec<&str> = placement
            .accents
            .iter()
            .map(|a| a.as_deref().unwrap_or(""))
            .collect();
        out.push_str(&format!(
            "{}|{}|{}|{}|{}\n",
            placement.group,
            placement.focused,
            placement.active,
            placement.titles.join("\u{1}"),
            accents.join("\u{1}")
        ));
        out.push_str(&format!(
            "{:?}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}\n",
            placement.indices,
            placement.stacks,
            placement.level,
            placement.session,
            placement.boundaries,
            placement.counts,
            placement.playback,
            placement.splits
        ));
    }
    out
}

/// Where the rows are, in whole pixels.
#[cfg(test)]
fn rows_geometry(placements: &[RowPlacement]) -> String {
    let bounds: Vec<RowBounds> = placements.iter().map(RowPlacement::bounds).collect();
    rows_geometry_bounds(&bounds)
}

fn rows_geometry_bounds(bounds: &[RowBounds]) -> String {
    let mut out = String::new();
    for placement in bounds {
        out.push_str(&format!(
            "{}|{}|{}|{}|{}|{:?}|{}\n",
            placement.group,
            placement.x.round(),
            placement.y.round(),
            placement.width.round(),
            placement.height.round(),
            placement.level,
            placement.session
        ));
    }
    out
}

/// Whether `text` is `#rrggbb`.
fn valid_color(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The class a tab with this stripe colour carries.
fn accent_class(color: &str) -> String {
    format!(
        "accent-{}",
        color.trim_start_matches('#').to_ascii_lowercase()
    )
}

/// The rules that draw the stripes. The title button and the close button of such a tab are one
/// rounded shape (round at its outer ends, square where they meet), and each draws the stripe as
/// an inner shadow along its own bottom edge: on top of its background (a selected tab's button
/// has one), following the rounded corners, so the stripe never reaches past the tab's outline.
/// The two buttons have no border where they meet: it would cut the stripe in two.
#[cfg(test)]
fn accent_rules(colors: &BTreeSet<String>) -> String {
    accent_rules_with_drop(colors, "#fcfdfd")
}

fn accent_rules_with_drop(colors: &BTreeSet<String>, drop: &str) -> String {
    let mut css = String::new();
    for color in colors {
        let class = accent_class(color);
        css.push_str(&format!(
            ".session-strip .linked.{class} > button {{ box-shadow: inset 0 -3px {color}; }}\n\
             .session-strip .linked.{class}.drop-before > button:first-child {{ box-shadow: inset 5px 0 {drop}, inset 8px 0 alpha({drop}, 0.32), inset 0 -3px {color}; }}\n\
             .session-strip .linked.{class}.drop-after > button:last-child {{ box-shadow: inset -5px 0 {drop}, inset -8px 0 alpha({drop}, 0.32), inset 0 -3px {color}; }}\n\
             .session-strip .linked.{class} > button:first-child {{ border-radius: 7px 0 0 7px; border-right-width: 0; }}\n\
             .session-strip .linked.{class} > button:last-child {{ border-radius: 0 7px 7px 0; border-left-width: 0; }}\n"
        ));
    }
    css
}

/// The box holding the tabs of `row`, inside the scroller that shows it.
fn tab_list(row: &gtk4::Box) -> Option<gtk4::Box> {
    row.first_child()?
        .downcast::<gtk4::ScrolledWindow>()
        .ok()?
        .child()?
        .downcast::<gtk4::Viewport>()
        .ok()?
        .child()?
        .downcast::<gtk4::Box>()
        .ok()
}

/// The `index`th tab of `list`.
fn nth_child(list: &gtk4::Box, index: usize) -> Option<gtk4::Widget> {
    let mut child = list.first_child();
    for _ in 0..index {
        child = child?.next_sibling();
    }
    child
}

/// Highlights the active tab of a row when its group is focused, and no other tab.
fn highlight_tabs(row: &gtk4::Box, focused: bool, active: usize) {
    let Some(list) = tab_list(row) else {
        return;
    };
    let mut position = 0;
    let mut child = list.first_child();
    while let Some(tab) = child {
        child = tab.next_sibling();
        if !tab.has_css_class("linked") {
            continue;
        }
        let mut inner = tab.first_child();
        let mut label = None;
        while let Some(widget) = inner {
            if let Ok(toggle) = widget.clone().downcast::<gtk4::ToggleButton>() {
                label = Some(toggle);
                break;
            }
            inner = widget.next_sibling();
        }
        if let Some(label) = label {
            let is_current = position == active;
            let selected = focused && is_current;
            label.set_active(selected);
            // The style of a tab follows these classes as well as the state of the title. Keep
            // them in sync when the focus moves to another group and the rows stay.
            if tab.has_css_class("tab-active") != selected {
                if selected {
                    tab.add_css_class("tab-active");
                } else {
                    tab.remove_css_class("tab-active");
                }
            }
            let unfocused_current = is_current && !selected;
            if tab.has_css_class("tab-current") != unfocused_current {
                if unfocused_current {
                    tab.add_css_class("tab-current");
                } else {
                    tab.remove_css_class("tab-current");
                }
            }
        }
        position += 1;
    }
}

/// Puts `widget` over the terminal area at logical position `(x, y)`, as an overlay child that
/// remembers itself so the next rebuild can remove it.
fn place_overlay(
    layer: &gtk4::Overlay,
    overlays: &Rc<RefCell<Vec<gtk4::Widget>>>,
    widget: &impl IsA<gtk4::Widget>,
    x: f64,
    y: f64,
) {
    let widget = widget.clone().upcast::<gtk4::Widget>();
    widget.set_halign(gtk4::Align::Start);
    widget.set_valign(gtk4::Align::Start);
    widget.set_margin_start(x.round() as i32);
    widget.set_margin_top(y.round() as i32);
    layer.add_overlay(&widget);
    overlays.borrow_mut().push(widget);
}

fn tab_label(
    index: usize,
    title: &str,
    stack: Option<u64>,
    count: usize,
    split: TabSplit,
) -> (String, String) {
    let prefix = match split.position() {
        Some((current, _)) => format!("{}:{current} ", index + 1),
        None => format!("{}: ", index + 1),
    };
    if stack.is_some() {
        let tooltip = if crate::i18n::is_russian() {
            format!("Группа вкладок: {title} — вкладок: {count}")
        } else {
            format!("Tab group: {title} — {count} tabs")
        };
        (format!("{prefix}{title} ({count})"), tooltip)
    } else {
        (format!("{prefix}{title}"), title.into())
    }
}

fn connect_tab_selection(
    button: &gtk4::ToggleButton,
    selected: bool,
    group: usize,
    index: usize,
    select: Rc<dyn Fn(usize, usize)>,
) {
    button.connect_clicked(move |button| {
        if selected {
            // A toggle button turns itself off before `clicked`; the selected tab cannot be
            // deselected because every focused group always has one active tab.
            button.set_active(true);
        } else {
            select(group, index);
        }
    });
}

#[derive(Clone)]
struct PlaybackControls {
    id: u64,
    pause: gtk4::Button,
    replay: gtk4::Button,
    state: Cell<Option<(bool, bool)>>,
    progress: Cell<Option<(bool, bool, u64, u64)>>,
}

impl PlaybackControls {
    fn new(group: usize, id: u64, actions: &TabActions) -> Self {
        let button = |icon, action| {
            let button =
                crate::tabler_icons::named_role_button(icon, crate::tabler_icons::Role::Action);
            button.add_css_class("flat");
            button.add_css_class("strip-icon");
            button.add_css_class("playback-action");
            button.set_size_request(28, tab_height().ceil() as i32);
            button.set_focus_on_click(false);
            let playback = Rc::clone(&actions.playback);
            button.connect_clicked(move |_| playback(group, id, action));
            button
        };
        let controls = Self {
            id,
            pause: button(
                "media-playback-pause-symbolic",
                crate::PlaybackKey::TogglePause,
            ),
            replay: button(
                "korkit-tabler-refresh-symbolic",
                crate::PlaybackKey::Restart,
            ),
            state: Cell::new(None),
            progress: Cell::new(None),
        };
        controls.pause.set_sensitive(false);
        controls.replay.set_sensitive(false);
        let hint = crate::i18n::text(
            "Replay recording from the start",
            "Проиграть запись с начала",
        );
        set_tooltip(&controls.replay, hint);
        controls
            .replay
            .update_property(&[gtk4::accessible::Property::Label(hint)]);
        controls
    }

    fn sync(&self, status: Option<korterm_core::ReplayStatus>) {
        let progress = status.map(|st| {
            (
                st.paused,
                st.finished,
                st.position.as_secs(),
                st.duration.as_secs(),
            )
        });
        if self.progress.replace(progress) != progress {
            let action = crate::i18n::text(
                "Replay recording from the start",
                "Проиграть запись с начала",
            );
            if let Some((paused, finished, position, duration)) = progress {
                let format_time = |seconds: u64| format!("{}:{:02}", seconds / 60, seconds % 60);
                let state = if finished {
                    crate::i18n::text("Finished", "Завершено")
                } else if paused {
                    crate::i18n::text("Paused", "Пауза")
                } else {
                    crate::i18n::text("Read-only playback", "Воспроизведение только для чтения")
                };
                let detail = format!(
                    "{state} · {} / {}",
                    format_time(position),
                    format_time(duration)
                );
                self.replay
                    .set_tooltip_text(Some(&format!("{action}\n{detail}")));
                self.replay
                    .update_property(&[gtk4::accessible::Property::Description(&detail)]);
            } else {
                self.replay.set_tooltip_text(Some(action));
                self.replay
                    .update_property(&[gtk4::accessible::Property::Description("")]);
            }
        }
        let state = status.map(|status| (status.paused, status.finished));
        if self.state.replace(state) == state {
            return;
        }
        self.replay.set_sensitive(state.is_some());
        let (paused, finished) = state.unwrap_or((false, true));
        self.pause.set_sensitive(!finished);
        let (icon, hint) = if paused && !finished {
            (
                "korkit-tabler-player-play-symbolic",
                crate::i18n::text("Resume playback", "Продолжить воспроизведение"),
            )
        } else {
            (
                "media-playback-pause-symbolic",
                crate::i18n::text("Pause playback", "Приостановить воспроизведение"),
            )
        };
        if let Some(image) = self.pause.child().and_downcast::<gtk4::Image>() {
            image.set_icon_name(Some(icon));
        }
        set_tooltip(&self.pause, hint);
        self.pause
            .update_property(&[gtk4::accessible::Property::Label(hint)]);
    }
}

/// One tab row: a tab per tab of the group, and a drag that moves tabs between rows.
#[allow(clippy::too_many_arguments)] // Keep the row's shared GTK state explicit.
fn build_row(
    placement: &RowPlacement,
    has_lower: bool,
    actions: &TabActions,
    rows: &RowList,
    slot: &ActionSlot,
    floating: &gtk4::Label,
    scrolls: &ScrollState,
    dragging: &Rc<Cell<bool>>,
    signature: &Rc<RefCell<String>>,
    state: &EditState,
) -> (gtk4::Box, Vec<PlaybackControls>) {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let mut playback = Vec::new();
    // The tabs sit in a list that scrolls sideways when they do not fit; the new-tab button stays
    // at the right end of the row.
    let list = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    list.add_css_class("tab-list");
    row.add_css_class("session-strip");
    row.add_css_class(if placement.level.is_some() {
        "lower-row"
    } else {
        "main-row"
    });
    if has_lower && placement.level.is_none() {
        row.add_css_class("has-lower-row");
    }
    if placement.focused {
        row.add_css_class("focused");
    }
    row.set_size_request(
        placement.width.round() as i32,
        placement.height.round() as i32,
    );
    let group = placement.group;
    let level = placement.level;
    for (visual, title) in placement.titles.iter().enumerate() {
        let Some(&index) = placement.indices.get(visual) else {
            continue;
        };
        let stack = placement.stacks.get(visual).copied().flatten();
        let tab = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        tab.add_css_class("linked");
        tab.add_css_class("session-tab-group");
        if let Some(color) = placement
            .accents
            .get(visual)
            .and_then(|a| a.as_deref())
            .filter(|c| valid_color(c))
        {
            tab.add_css_class(&accent_class(color));
        }

        let count = placement.counts.get(visual).copied().unwrap_or(1);
        let split = placement
            .splits
            .get(visual)
            .copied()
            .unwrap_or(TabSplit::None);
        let (text, tooltip) = tab_label(visual, title, stack, count, split);
        let playback_id = placement.playback.get(visual).copied().flatten();
        let label = gtk4::ToggleButton::with_label(&text);
        if stack.is_some() {
            let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
            let icon = if visual == placement.active && has_lower {
                "folder-open"
            } else {
                "folder"
            };
            content.append(
                &crate::tabler_icons::role_image(icon, crate::tabler_icons::Role::Compact)
                    .expect("bundled folder icon"),
            );
            content.append(&gtk4::Label::new(Some(&text)));
            label.set_child(Some(&content));
        } else if playback_id.is_some() {
            tab.add_css_class("tab-playback");
            let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
            content.append(
                &crate::tabler_icons::role_image("player-play", crate::tabler_icons::Role::Compact)
                    .expect("bundled play icon"),
            );
            content.append(&gtk4::Label::new(Some(&text)));
            label.set_child(Some(&content));
        }
        let is_current = visual == placement.active;
        let selected = placement.focused && is_current;
        if selected {
            tab.add_css_class("tab-active");
        }
        if is_current && !selected {
            tab.add_css_class("tab-current");
        }
        label.set_active(selected);
        label.add_css_class("flat");
        label.add_css_class("session-tab");
        if playback_id.is_some() {
            label.update_property(&[gtk4::accessible::Property::Description(crate::i18n::text(
                "Read-only playback",
                "Воспроизведение только для чтения",
            ))]);
        }
        set_tooltip(&label, &tooltip);
        connect_tab_selection(&label, selected, group, index, Rc::clone(&actions.select));
        {
            let current = title.clone();
            let click = gtk4::GestureClick::new();
            click.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let actions = actions.clone();
            let state = state.clone();
            click.connect_pressed(move |gesture, n_press, _, _| {
                if n_press == 2 {
                    if let Some(label) = gesture
                        .widget()
                        .and_then(|w| w.downcast::<gtk4::ToggleButton>().ok())
                    {
                        gesture.set_state(gtk4::EventSequenceState::Claimed);
                        if let Some(stack) = stack {
                            if let Some(parent) =
                                label.parent().and_then(|w| w.downcast::<gtk4::Box>().ok())
                            {
                                let rename = Rc::clone(&actions.rename_stack);
                                let refresh = Rc::clone(&actions.refresh);
                                begin_edit(
                                    label.upcast_ref(),
                                    &parent,
                                    &current,
                                    &state,
                                    crate::i18n::text(
                                        "Enter renames the tab group",
                                        "Enter переименовывает группу вкладок",
                                    ),
                                    Rc::new(move |name| match name {
                                        Some(name) => rename(group, stack, name),
                                        None => refresh(),
                                    }),
                                );
                            }
                        } else {
                            edit_name(&label, &current, &actions, &state, group, index);
                        }
                    }
                }
            });
            label.add_controller(click);
        }

        let close_button = crate::tabler_icons::named_role_button(
            "korkit-tabler-x-symbolic",
            crate::tabler_icons::Role::Compact,
        );
        close_button.add_css_class("flat");
        close_button.add_css_class("close-action");
        close_button.add_css_class("strip-icon");
        close_button.add_css_class("tab-close");
        set_tooltip(
            &close_button,
            crate::i18n::text("Close tab (Ctrl+Shift+W)", "Закрыть вкладку (Ctrl+Shift+W)"),
        );
        {
            let close = Rc::clone(&actions.close);
            close_button.connect_clicked(move |_| close(group, index));
        }
        if let Some((current, total)) = split.position() {
            let zoomed = matches!(split, TabSplit::Zoomed { .. });
            let icon = if zoomed {
                "korkit-tabler-viewport-narrow-symbolic"
            } else {
                "korkit-tabler-viewport-wide-symbolic"
            };
            let zoom_button =
                crate::tabler_icons::named_role_button(icon, crate::tabler_icons::Role::Compact);
            zoom_button.add_css_class("flat");
            zoom_button.add_css_class("strip-icon");
            zoom_button.add_css_class("tab-zoom");
            if zoomed {
                zoom_button.add_css_class("zoomed");
            }
            zoom_button.set_focus_on_click(false);
            let hint = if zoomed {
                if crate::i18n::is_russian() {
                    format!("Восстановить разделённый вид ({current}/{total}, Ctrl+Shift+Z)")
                } else {
                    format!("Restore split layout ({current}/{total}, Ctrl+Shift+Z)")
                }
            } else if crate::i18n::is_russian() {
                format!("Развернуть терминал ({current}/{total}, Ctrl+Shift+Z)")
            } else {
                format!("Maximize terminal ({current}/{total}, Ctrl+Shift+Z)")
            };
            set_tooltip(&zoom_button, &hint);
            zoom_button.update_property(&[gtk4::accessible::Property::Label(&hint)]);
            let toggle = Rc::clone(&actions.toggle_zoom);
            zoom_button.connect_clicked(move |_| toggle(group, index));
            tab.append(&zoom_button);
        }
        tab.append(&label);
        if let Some(id) = playback_id {
            let controls = PlaybackControls::new(group, id, actions);
            tab.append(&controls.pause);
            tab.append(&controls.replay);
            playback.push(controls);
        }
        tab.append(&close_button);
        add_tab_menu(
            &label,
            group,
            index,
            stack,
            placement.level.is_some(),
            actions,
        );
        if actions.middle_click_tab_close {
            let middle = gtk4::GestureClick::new();
            middle.set_button(gdk::BUTTON_MIDDLE);
            middle.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let close = Rc::clone(&actions.close);
            middle.connect_pressed(move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                close(group, index);
            });
            tab.add_controller(middle);
        }
        list.append(&tab);
    }
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::Never);
    scroller.set_hexpand(true);
    scroller.set_child(Some(&list));
    row.append(&scroller);
    let wheel = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
    {
        let adjustment = scroller.hadjustment();
        wheel.connect_scroll(move |_, dx, dy| {
            adjustment.set_value(clamp_scroll(
                adjustment.value() + if dx.abs() > dy.abs() { dx } else { dy } * 40.0,
                adjustment.upper(),
                adjustment.page_size(),
            ));
            glib::Propagation::Stop
        });
    }
    scroller.add_controller(wheel);
    {
        let key = (placement.session, group, placement.level);
        let (offset, previous) = scrolls
            .borrow()
            .get(&key)
            .copied()
            .unwrap_or((0.0, usize::MAX));
        let adjustment = scroller.hadjustment();
        // The size is only known once the row has been laid out.
        let active = placement.active;
        let list = list.clone();
        glib::idle_add_local_once({
            let adjustment = adjustment.clone();
            let scrolls = Rc::clone(scrolls);
            move || {
                if previous == active {
                    adjustment.set_value(offset);
                } else if let Some(tab) = nth_child(&list, active) {
                    // Bring the active tab fully into view.
                    let (start, end) = (f64::from(tab.allocation().x()), {
                        let a = tab.allocation();
                        f64::from(a.x() + a.width())
                    });
                    let page = adjustment.page_size();
                    let value = adjustment.value();
                    if start < value {
                        adjustment.set_value(start);
                    } else if end > value + page {
                        adjustment.set_value(end - page);
                    } else {
                        adjustment.set_value(offset);
                    }
                }
                scrolls
                    .borrow_mut()
                    .insert(key, (adjustment.value(), active));
            }
        });
        let scrolls = Rc::clone(scrolls);
        let active = placement.active;
        adjustment.connect_value_changed(move |adjustment| {
            scrolls
                .borrow_mut()
                .insert(key, (adjustment.value(), active));
        });
    }
    // Pressing the empty part of a row focuses its group; optionally, a double press opens a tab.
    let focus = gtk4::GestureClick::new();
    {
        let focus_group = Rc::clone(&actions.focus);
        let new_tab = Rc::clone(&actions.new_tab);
        let double_click_new_tab = actions.double_click_empty_new_tab;
        let weak_row = row.downgrade();
        focus.connect_pressed(move |_, n_press, x, y| {
            let Some(row) = weak_row.upgrade() else {
                return;
            };
            let over_button = row
                .pick(x, y, gtk4::PickFlags::DEFAULT)
                .is_some_and(|widget| {
                    widget.is::<gtk4::Button>()
                        || widget.ancestor(gtk4::Button::static_type()).is_some()
                });
            if over_button {
                return;
            }
            focus_group(group);
            if n_press == 2 && double_click_new_tab {
                new_tab(group, level);
            }
        });
    }
    row.add_controller(focus);
    let new_tab = crate::tabler_icons::named_role_button(
        "korkit-tabler-plus-symbolic",
        if level.is_some() {
            crate::tabler_icons::Role::Compact
        } else {
            crate::tabler_icons::Role::Toolbar
        },
    );
    new_tab.add_css_class("flat");
    new_tab.add_css_class("strip-icon");
    set_tooltip(
        &new_tab,
        crate::i18n::text("New tab in this group", "Новая вкладка в этой группе"),
    );
    {
        let new_tab_action = Rc::clone(&actions.new_tab);
        new_tab.connect_clicked(move |_| new_tab_action(group, level));
    }
    row.append(&new_tab);
    add_row_drag(
        &row,
        group,
        placement.indices.clone(),
        placement
            .stacks
            .iter()
            .map(|stack| if level.is_none() { *stack } else { None })
            .collect(),
        rows.clone(),
        slot.clone(),
        floating.clone(),
        dragging.clone(),
        signature.clone(),
    );
    (row, playback)
}

/// What the session buttons in the header do.
pub struct SessionActions {
    pub select: Rc<dyn Fn(usize)>,
    pub new: Rc<dyn Fn()>,
    /// Gives session `id` a name.
    pub rename: Rc<dyn Fn(usize, String)>,
    /// Redraws the window, after an edit was cancelled.
    pub refresh: Rc<dyn Fn()>,
    /// Closes session `id`, after confirmation if it holds several tabs.
    pub close: Rc<dyn Fn(usize)>,
}

/// A right-click menu on a session button, with the action to close that session.
fn add_session_menu(button: &gtk4::ToggleButton, id: usize, close: Rc<dyn Fn(usize)>) {
    let popover = gtk4::Popover::new();
    popover.set_has_arrow(false);
    popover.set_parent(button);
    let item = gtk4::Button::with_label(crate::i18n::text("Close session", "Закрыть сеанс"));
    item.add_css_class("flat");
    item.add_css_class("close-action");
    {
        let popover = popover.clone();
        item.connect_clicked(move |_| {
            popover.popdown();
            close(id);
        });
    }
    popover.set_child(Some(&item));
    let right = gtk4::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    {
        let popover = popover.clone();
        right.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            popover.popup();
        });
    }
    button.add_controller(right);
    // A popover must be detached before the button it hangs from goes away.
    button.connect_destroy(move |_| popover.unparent());
}

fn add_tab_menu(
    button: &gtk4::ToggleButton,
    group: usize,
    index: usize,
    stack: Option<u64>,
    member: bool,
    actions: &TabActions,
) {
    if stack.is_none() && !member {
        return;
    }
    let popover = gtk4::Popover::new();
    popover.set_has_arrow(false);
    popover.set_parent(button);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    if let Some(stack) = stack {
        content.append(&gtk4::Label::new(Some(crate::i18n::text(
            "Tab group color",
            "Цвет группы вкладок",
        ))));
        for (english, russian, color) in [
            ("Frost", "Ледяной", "#88c0d0"),
            ("Green", "Зелёный", "#a3be8c"),
            ("Red", "Красный", "#bf616a"),
            ("Yellow", "Жёлтый", "#ebcb8b"),
            ("Purple", "Фиолетовый", "#b48ead"),
        ] {
            let item = gtk4::Button::with_label(crate::i18n::text(english, russian));
            let action = actions.color_stack.clone();
            let popover = popover.downgrade();
            item.connect_clicked(move |_| {
                let Some(popover) = popover.upgrade() else {
                    return;
                };
                popover.popdown();
                action(group, stack, color.into());
            });
            content.append(&item);
        }
        let custom = gtk4::Entry::new();
        custom.set_placeholder_text(Some(crate::i18n::text(
            "#rrggbb · Enter",
            "#rrggbb · Enter",
        )));
        let action = actions.color_stack.clone();
        let popup = popover.downgrade();
        custom.connect_activate(move |entry| {
            let color = entry.text().to_string();
            if valid_color(&color) {
                let Some(popup) = popup.upgrade() else { return };
                popup.popdown();
                action(group, stack, color);
            } else {
                entry.add_css_class("error");
            }
        });
        content.append(&custom);
        let item =
            gtk4::Button::with_label(crate::i18n::text("Ungroup tabs", "Разгруппировать вкладки"));
        let action = actions.ungroup_stack.clone();
        let popup = popover.downgrade();
        item.connect_clicked(move |_| {
            let Some(popup) = popup.upgrade() else { return };
            popup.popdown();
            action(group, stack);
        });
        content.append(&item);
    }
    let item = gtk4::Button::with_label(crate::i18n::text(
        "Extract tab from group",
        "Извлечь вкладку из группы",
    ));
    let action = actions.detach.clone();
    let popup = popover.downgrade();
    item.connect_clicked(move |_| {
        let Some(popup) = popup.upgrade() else { return };
        popup.popdown();
        action(group, index);
    });
    content.append(&item);
    popover.set_child(Some(&content));
    let right = gtk4::GestureClick::new();
    right.set_button(gdk::BUTTON_SECONDARY);
    let popup = popover.downgrade();
    right.connect_pressed(move |gesture, _, _, _| {
        let Some(popup) = popup.upgrade() else { return };
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        popup.popup();
    });
    button.add_controller(right);
    let popover = popover.downgrade();
    button.connect_destroy(move |_| {
        if let Some(popover) = popover.upgrade() {
            popover.unparent();
        }
    });
}

/// Names shown on a session button: its name, or its number while it has none.
fn session_label(number: usize, name: Option<&str>) -> String {
    match name {
        Some(name) => name.chars().take(SESSION_LABEL_CHARS).collect(),
        None => (number + 1).to_string(),
    }
}

fn session_tooltip(number: usize, name: Option<&str>) -> String {
    let session = crate::i18n::text("Session", "Сеанс");
    match name {
        Some(name) => format!("{session} {}: {name}", number + 1),
        None => format!("{session} {}", number + 1),
    }
}

/// Replaces the label of a tab with an entry inside its row.
fn edit_name(
    label: &gtk4::ToggleButton,
    current: &str,
    actions: &TabActions,
    state: &EditState,
    group: usize,
    index: usize,
) {
    let Some(parent) = label.parent().and_then(|w| w.downcast::<gtk4::Box>().ok()) else {
        return;
    };
    let rename = Rc::clone(&actions.rename);
    let refresh = Rc::clone(&actions.refresh);
    begin_edit(
        label.upcast_ref(),
        &parent,
        current,
        state,
        crate::i18n::text(
            "Enter renames the tab; empty restores the automatic title",
            "Enter переименовывает вкладку; пустое поле восстанавливает автоматический заголовок",
        ),
        Rc::new(move |name| match name {
            Some(name) => rename(group, index, name),
            None => refresh(),
        }),
    );
}

/// Replaces `target` with an entry inside `parent`, so the text keys go to the same window as the
/// terminal. Enter, or leaving the field by a click anywhere else, applies the name; Escape
/// cancels. `done` gets the name, or `None` when cancelled.
fn begin_edit(
    target: &gtk4::Widget,
    parent: &gtk4::Box,
    current: &str,
    state: &EditState,
    tooltip: &str,
    done: Rc<dyn Fn(Option<String>)>,
) {
    // The field is as wide as its text, and follows it as it is typed.
    let width_for = |text: &str| (text.chars().count() as i32 + 1).clamp(4, TAB_NAME_MAX_CHARS);
    let entry = gtk4::Entry::new();
    entry.set_text(current);
    entry.set_hexpand(false);
    entry.set_width_chars(width_for(current));
    entry.connect_changed(move |entry| entry.set_width_chars(width_for(&entry.text())));
    set_tooltip(&entry, tooltip);
    parent.insert_child_after(&entry, target.prev_sibling().as_ref());
    target.set_visible(false);
    state.editing.set(true);
    // Focus is taken once the press that opened the field is over: the button under it takes the
    // focus itself when the press ends, which would otherwise leave the field without it.
    {
        let entry = entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            entry.select_region(0, -1);
        });
    }

    // Enter, Escape and leaving the field can all fire, some of them in the middle of a focus
    // change. Only the first one acts, and it acts once the current event has finished: a
    // rebuild removes this field, which must not happen while GTK is still using it.
    let outside_click = Rc::new(RefCell::new(None::<(gtk4::Widget, gtk4::GestureClick)>));
    let finish = {
        let flag = Rc::new(Cell::new(false));
        let state = state.clone();
        let outside_click = Rc::clone(&outside_click);
        Rc::new(move |name: Option<String>| {
            if flag.replace(true) {
                return;
            }
            let state = state.clone();
            let outside_click = Rc::clone(&outside_click);
            let done = Rc::clone(&done);
            glib::idle_add_local_once(move || {
                if let Some((root, gesture)) = outside_click.borrow_mut().take() {
                    root.remove_controller(&gesture);
                }
                state.editing.set(false);
                // The rows may look unchanged to their signatures, yet still hold this field.
                for signature in &state.signatures {
                    signature.borrow_mut().clear();
                }
                done(name);
            });
        }) as Rc<dyn Fn(Option<String>)>
    };
    let keys = gtk4::EventControllerKey::new();
    {
        let finish = Rc::clone(&finish);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                finish(None);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    entry.add_controller(keys);
    {
        let finish = Rc::clone(&finish);
        entry.connect_activate(move |entry| finish(Some(entry.text().to_string())));
    }
    let focus = gtk4::EventControllerFocus::new();
    {
        let finish = Rc::clone(&finish);
        let entry = entry.clone();
        focus.connect_leave(move |_| finish(Some(entry.text().to_string())));
    }
    entry.add_controller(focus);
    // A click on something that takes no focus, such as the header bar, also ends the edit.
    if let Some(root) = entry
        .root()
        .and_then(|root| root.dynamic_cast::<gtk4::Widget>().ok())
    {
        let gesture = gtk4::GestureClick::new();
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let entry = entry.clone();
        let target = root.clone();
        gesture.connect_pressed(move |_, _, x, y| {
            let inside = entry
                .compute_bounds(&target)
                .is_some_and(|b| b.contains_point(&gtk4::graphene::Point::new(x as f32, y as f32)));
            if !inside {
                finish(Some(entry.text().to_string()));
            }
        });
        root.add_controller(gesture.clone());
        *outside_click.borrow_mut() = Some((root, gesture));
    }
}

/// Lets the user drag a tab from its row. Over another row it is inserted there; released
/// elsewhere, the window decides what it means (a new group at an edge of the area).
#[allow(clippy::too_many_arguments)] // Keep the drag handler's captured GTK state explicit.
fn add_row_drag(
    row: &gtk4::Box,
    group: usize,
    indices: Vec<usize>,
    stacks: Vec<Option<u64>>,
    rows: RowList,
    slot: ActionSlot,
    floating: gtk4::Label,
    dragging: Rc<Cell<bool>>,
    signature: Rc<RefCell<String>>,
) {
    let pressed = Rc::new(Cell::new(None::<usize>));
    let start = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
    let pointer = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
    let hover = Rc::new(RefCell::new(None::<(Hit, std::time::Instant)>));
    let timer = Rc::new(RefCell::new(None::<glib::SourceId>));
    let cleanup: Rc<dyn Fn()> = {
        let pressed = pressed.clone();
        let dragging = dragging.clone();
        let timer = timer.clone();
        let rows = Rc::downgrade(&rows);
        let floating = floating.clone();
        let hover = hover.clone();
        let signature = signature.clone();
        let slot = slot.clone();
        let indices = indices.clone();
        Rc::new(move || {
            let source = pressed
                .take()
                .and_then(|visual| indices.get(visual).copied());
            let was_dragging = dragging.replace(false);
            if let Some(timer) = timer.borrow_mut().take() {
                timer.remove();
            }
            hover.borrow_mut().take();
            floating.set_visible(false);
            if let Some(rows) = rows.upgrade() {
                clear_insertion(&rows);
            }
            if was_dragging {
                signature.borrow_mut().clear();
            }
            let current = slot.borrow().clone();
            if let Some(current) = current {
                (current.drag_over)(group, source.unwrap_or(0), -1.0, -1.0);
            }
        })
    };
    let drag = gtk4::GestureDrag::new();
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let pressed = Rc::clone(&pressed);
        let start = Rc::clone(&start);
        let row = row.downgrade();
        drag.connect_drag_begin(move |_, x, y| {
            let Some(row) = row.upgrade() else { return };
            start.set((x, y));
            pressed.set(tab_at(&row, x, y));
        });
    }
    {
        let pressed = Rc::clone(&pressed);
        let start = Rc::clone(&start);
        let row = row.downgrade();
        let rows = Rc::downgrade(&rows);
        let slot = Rc::clone(&slot);
        let floating = floating.clone();
        let dragging = dragging.clone();
        let timer = timer.clone();
        let pointer = pointer.clone();
        let hover = hover.clone();
        let indices = indices.clone();
        let weak_row = row.clone();
        let stacks = stacks.clone();
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            let (Some(row), Some(rows)) = (row.upgrade(), rows.upgrade()) else {
                return;
            };
            let Some(visual) = pressed.get() else {
                return;
            };
            let Some(&index) = indices.get(visual) else {
                return;
            };
            let source_stack = stacks.get(visual).copied().flatten();
            let Some((x, y)) = pointer_in_window(&row, start.get(), offset_x, offset_y) else {
                return;
            };
            if offset_x.hypot(offset_y) < DRAG_THRESHOLD {
                return;
            }
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            dragging.set(true);
            pointer.set((x, y));
            if timer.borrow().is_none() {
                let rows = rows.clone();
                let hover = hover.clone();
                let pointer = pointer.clone();
                let weak_row = weak_row.clone();
                let dragging = dragging.clone();
                let pressed = pressed.clone();
                let floating = floating.clone();
                let timer_slot = timer.clone();
                let signature = signature.clone();
                *timer.borrow_mut() = Some(glib::timeout_add_local(
                    std::time::Duration::from_millis(35),
                    move || {
                        if !dragging.get() || weak_row.upgrade().is_none_or(|row| !row.is_mapped())
                        {
                            dragging.set(false);
                            pressed.set(None);
                            floating.set_visible(false);
                            clear_insertion(&rows);
                            hover.borrow_mut().take();
                            timer_slot.borrow_mut().take();
                            signature.borrow_mut().clear();
                            return glib::ControlFlow::Break;
                        }
                        let (x, y) = pointer.get();
                        autoscroll(&rows, x, y);
                        update_hover(&rows, &hover, x, y, group, index, source_stack);
                        glib::ControlFlow::Continue
                    },
                ));
            }
            floating.set_label(&tab_title_text(&row, visual));
            if position_drag_label(&floating, &row, start.get(), offset_x, offset_y) {
                floating.set_visible(true);
            }
            update_hover(&rows, &hover, x, y, group, index, source_stack);
            let current = slot.borrow().clone();
            if let Some(current) = current {
                let (hint_x, hint_y) =
                    if source_stack.is_some() || row_target(&rows, x, y).is_some() {
                        (-1.0, -1.0)
                    } else {
                        (x, y)
                    };
                (current.drag_over)(group, index, hint_x, hint_y);
            }
        });
    }
    {
        let pressed = Rc::clone(&pressed);
        let start = Rc::clone(&start);
        let row = row.downgrade();
        let rows = Rc::downgrade(&rows);
        let slot = Rc::clone(&slot);
        let cleanup = cleanup.clone();
        let hover = hover.clone();
        let indices = indices.clone();
        let dragging = dragging.clone();
        drag.connect_drag_end(move |_, offset_x, offset_y| {
            let was_dragging = dragging.get();
            let visual = pressed.get();
            let ready = hover
                .borrow()
                .as_ref()
                .filter(|(_, since)| since.elapsed().as_millis() >= 700)
                .map(|(hit, _)| *hit);
            cleanup();
            if !was_dragging {
                return;
            }
            let destination = (|| {
                let row = row.upgrade()?;
                let rows = rows.upgrade()?;
                let index = visual.and_then(|v| indices.get(v).copied())?;
                if offset_x.hypot(offset_y) < DRAG_THRESHOLD {
                    return None;
                }
                let (x, y) = pointer_in_window(&row, start.get(), offset_x, offset_y)?;
                let source_stack = visual.and_then(|v| stacks.get(v).copied().flatten());
                let drop =
                    drag_destination(group, source_stack, row_target(&rows, x, y), ready, x, y)?;
                Some((index, drop))
            })();
            // Both callbacks can rebuild rows skipped during the drag. Release the slot first.
            let current = slot.borrow().clone();
            if let Some(current) = current {
                glib::idle_add_local_once(move || match destination {
                    Some((index, drop)) => (current.drop)(group, index, drop),
                    None => (current.refresh)(),
                });
            }
        });
    }
    {
        let cleanup = cleanup.clone();
        let slot = slot.clone();
        let dragging = dragging.clone();
        drag.connect_cancel(move |_, _| {
            let was_dragging = dragging.get();
            cleanup();
            if was_dragging {
                if let Some(actions) = slot.borrow().clone() {
                    glib::idle_add_local_once(move || (actions.refresh)());
                }
            }
        });
    }
    row.connect_unmap(move |_| cleanup());
    row.add_controller(drag);
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hit {
    key: RowKey,
    visual: usize,
    index: usize,
    boundary: usize,
    after: bool,
    center: bool,
    stack: Option<u64>,
}

impl Hit {
    fn same_target(self, other: Self) -> bool {
        self.key == other.key && self.visual == other.visual && self.index == other.index
    }
}

/// Stack headers only reorder; invalid destinations cancel without moving a member.
fn drag_destination(
    source_group: usize,
    source_stack: Option<u64>,
    hit: Option<Hit>,
    ready: Option<Hit>,
    x: f64,
    y: f64,
) -> Option<Drop> {
    if let Some(stack) = source_stack {
        return hit
            .filter(|hit| {
                hit.key.1 == source_group && hit.key.2.is_none() && hit.stack != Some(stack)
            })
            .map(|hit| Drop::ReorderStack {
                group: source_group,
                stack,
                index: hit.boundary,
            });
    }
    Some(match hit {
        Some(hit) if ready.is_some_and(|ready| hit.same_target(ready)) && hit.center => {
            Drop::Stack {
                group: hit.key.1,
                index: hit.index,
            }
        }
        Some(hit) => Drop::Row {
            group: hit.key.1,
            index: hit.boundary,
            stack: hit.key.2,
        },
        None => Drop::Window { x, y },
    })
}

fn entry_hit(
    key: RowKey,
    visual: usize,
    index: usize,
    boundaries: (usize, usize),
    position: f64,
) -> Hit {
    let after = position >= 0.5;
    Hit {
        key,
        visual,
        index,
        boundary: if after { boundaries.1 } else { boundaries.0 },
        after,
        center: center_zone(position, 0.0, 1.0),
        stack: None,
    }
}

fn center_zone(x: f64, left: f64, width: f64) -> bool {
    width > 0.0 && x >= left + width * 0.25 && x < left + width * 0.75
}

fn clamp_scroll(value: f64, upper: f64, page: f64) -> f64 {
    value.clamp(0.0, (upper - page).max(0.0))
}

fn edge_speed(x: f64, left: f64, width: f64) -> f64 {
    if width <= 0.0 || x < left || x >= left + width {
        return 0.0;
    }
    let edge = 32.0_f64.min(width / 2.0);
    if x < left + edge {
        -12.0 * (1.0 - (x - left) / edge)
    } else if x > left + width - edge {
        12.0 * (1.0 - (left + width - x) / edge)
    } else {
        0.0
    }
}

fn autoscroll(rows: &RowList, x: f64, y: f64) {
    for widgets in rows.borrow().iter() {
        let row = &widgets.widget;
        let Some(root) = row.root() else { continue };
        let Some(scroller) = row
            .first_child()
            .and_then(|w| w.downcast::<gtk4::ScrolledWindow>().ok())
        else {
            continue;
        };
        let Some(bounds) = scroller.compute_bounds(&root) else {
            continue;
        };
        if y < f64::from(bounds.y()) || y >= f64::from(bounds.y() + bounds.height()) {
            continue;
        }
        let speed = edge_speed(x, f64::from(bounds.x()), f64::from(bounds.width()));
        let adjustment = scroller.hadjustment();
        adjustment.set_value(clamp_scroll(
            adjustment.value() + speed,
            adjustment.upper(),
            adjustment.page_size(),
        ));
    }
}

fn update_hover(
    rows: &RowList,
    hover: &RefCell<Option<(Hit, std::time::Instant)>>,
    x: f64,
    y: f64,
    source_group: usize,
    source_index: usize,
    source_stack: Option<u64>,
) {
    let hit = row_target(rows, x, y);
    if source_stack.is_some() {
        hover.borrow_mut().take();
        if let Some(hit) = hit.filter(|hit| {
            hit.key.1 == source_group && hit.key.2.is_none() && hit.stack != source_stack
        }) {
            mark_insertion(rows, hit);
        } else {
            clear_insertion(rows);
        }
        return;
    }
    let candidate =
        hit.filter(|hit| hit.center && !(hit.key.1 == source_group && hit.index == source_index));
    {
        let mut hover = hover.borrow_mut();
        let since = hover
            .as_ref()
            .filter(|(previous, _)| candidate.is_some_and(|hit| previous.same_target(hit)))
            .map(|(_, since)| *since);
        *hover = candidate.map(|hit| (hit, since.unwrap_or_else(std::time::Instant::now)));
    }
    if let Some((hit, since)) = hover.borrow().as_ref() {
        clear_insertion(rows);
        let rows = rows.borrow();
        if let Some(tab) = rows
            .iter()
            .find(|row| row.key == hit.key)
            .and_then(|row| tab_list(&row.widget))
            .and_then(|list| nth_child(&list, hit.visual))
        {
            tab.add_css_class(if since.elapsed().as_millis() >= 700 {
                "stack-ready"
            } else {
                "stack-pending"
            });
        }
    } else if let Some(hit) = hit {
        mark_insertion(rows, hit);
    } else {
        clear_insertion(rows);
    }
}

/// The row under window position `(x, y)` and the position a tab dropped there would take.
fn row_target(rows: &RowList, x: f64, y: f64) -> Option<Hit> {
    // The top few pixels of a row are the top edge of its group: a drop there splits.
    const EDGE: f64 = 6.0;
    let rows = rows.borrow();
    let widgets = rows.iter().find(|widgets| {
        let row = &widgets.widget;
        if !row.is_mapped() {
            return false;
        }
        row.root()
            .and_then(|root| row.compute_bounds(&root))
            .is_some_and(|b| {
                x >= f64::from(b.x())
                    && x < f64::from(b.x() + b.width())
                    && y >= f64::from(b.y()) + if widgets.key.2.is_none() { EDGE } else { 0.0 }
                    && y < f64::from(b.y() + b.height())
            })
    })?;
    let row = &widgets.widget;
    let root = row.root()?;
    let scroller = row.first_child()?;
    let clip = scroller.compute_bounds(&root)?;
    if x < f64::from(clip.x()) || x >= f64::from(clip.x() + clip.width()) {
        return None;
    }
    let list = tab_list(row)?;
    let mut position = 0;
    let mut child = list.first_child();
    let mut last = None;
    while let Some(tab) = child {
        if let Some(bounds) = tab.compute_bounds(&root) {
            let left = f64::from(bounds.x());
            let width = f64::from(bounds.width());
            if width <= 0.0 {
                child = tab.next_sibling();
                position += 1;
                continue;
            }
            let index = *widgets.indices.get(position)?;
            let boundaries = *widgets.boundaries.get(position)?;
            let hit = Hit {
                stack: widgets.stacks.get(position).copied().flatten(),
                ..entry_hit(widgets.key, position, index, boundaries, (x - left) / width)
            };
            if x < left + width
                && left < f64::from(clip.x() + clip.width())
                && left + width > f64::from(clip.x())
            {
                return Some(hit);
            }
            if left + width > f64::from(clip.x()) {
                last = Some(Hit {
                    center: false,
                    boundary: boundaries.1,
                    after: true,
                    ..hit
                });
            }
        }
        position += 1;
        child = tab.next_sibling();
    }
    last
}

/// Shows the insertion marker before position `position` of row `group`.
fn mark_insertion(rows: &RowList, hit: Hit) {
    clear_insertion(rows);
    let rows = rows.borrow();
    let Some(widgets) = rows.iter().find(|row| row.key == hit.key) else {
        return;
    };
    let Some(list) = tab_list(&widgets.widget) else {
        return;
    };
    let mut tabs = Vec::new();
    let mut child = list.first_child();
    while let Some(tab) = child {
        child = tab.next_sibling();
        tabs.push(tab);
    }
    if let Some(tab) = tabs.get(hit.visual) {
        tab.add_css_class(if !hit.after {
            "drop-before"
        } else {
            "drop-after"
        });
    }
}

fn clear_insertion(rows: &RowList) {
    for row in rows.borrow().iter() {
        let Some(list) = tab_list(&row.widget) else {
            continue;
        };
        let mut child = list.first_child();
        while let Some(tab) = child {
            tab.remove_css_class("drop-before");
            tab.remove_css_class("drop-after");
            tab.remove_css_class("stack-pending");
            tab.remove_css_class("stack-ready");
            child = tab.next_sibling();
        }
    }
}

/// The index of the tab under horizontal position `x` of the row.
fn tab_at(row: &gtk4::Box, x: f64, y: f64) -> Option<usize> {
    let picked = row.pick(x, y, gtk4::PickFlags::DEFAULT)?;
    if !picked.is::<gtk4::ToggleButton>()
        && picked.ancestor(gtk4::ToggleButton::static_type()).is_none()
    {
        return None;
    }
    let list = tab_list(row)?;
    // The list may be scrolled, so the position is taken into its coordinates first.
    let x = f64::from(
        row.compute_point(&list, &gtk4::graphene::Point::new(x as f32, 0.0))?
            .x(),
    );
    let mut child = list.first_child();
    let mut position = 0;
    while let Some(tab) = child {
        let bounds = tab.allocation();
        if x >= f64::from(bounds.x()) && x < f64::from(bounds.x() + bounds.width()) {
            return Some(position);
        }
        position += 1;
        child = tab.next_sibling();
    }
    None
}

/// The title of the tab at `index`, as its button shows it.
fn tab_title_text(row: &gtk4::Box, index: usize) -> String {
    let Some(list) = tab_list(row) else {
        return String::new();
    };
    let mut child = list.first_child();
    let mut position = 0;
    while let Some(tab) = child {
        if position == index {
            let mut inner = tab.first_child();
            while let Some(widget) = inner {
                if let Ok(button) = widget.clone().downcast::<gtk4::ToggleButton>() {
                    return button
                        .tooltip_text()
                        .map(|text| text.to_string())
                        .unwrap_or_default();
                }
                inner = widget.next_sibling();
            }
            return String::new();
        }
        position += 1;
        child = tab.next_sibling();
    }
    String::new()
}

fn pointer_in_widget(
    row: &gtk4::Box,
    target: &impl IsA<gtk4::Widget>,
    start: (f64, f64),
    offset_x: f64,
    offset_y: f64,
) -> Option<(f64, f64)> {
    let point = row.compute_point(
        target,
        &gtk4::graphene::Point::new((start.0 + offset_x) as f32, (start.1 + offset_y) as f32),
    )?;
    Some((f64::from(point.x()), f64::from(point.y())))
}

/// Pointer position at the end of a drag that began at `start` in row coordinates and moved by
/// the offset, in window coordinates. Drop targets use this common coordinate space.
fn pointer_in_window(
    row: &gtk4::Box,
    start: (f64, f64),
    offset_x: f64,
    offset_y: f64,
) -> Option<(f64, f64)> {
    pointer_in_widget(row, &row.root()?, start, offset_x, offset_y)
}

/// Places the decorative drag label in its overlay's coordinates. Window coordinates cannot be
/// used here: when the SSH panel is open, the terminal overlay begins to its right.
fn position_drag_label(
    floating: &gtk4::Label,
    row: &gtk4::Box,
    start: (f64, f64),
    offset_x: f64,
    offset_y: f64,
) -> bool {
    let Some(parent) = floating.parent() else {
        return false;
    };
    let Some((x, y)) = pointer_in_widget(row, &parent, start, offset_x, offset_y) else {
        return false;
    };
    floating.set_margin_start((x + 14.0).round() as i32);
    floating.set_margin_top((y + 12.0).round() as i32);
    true
}

/// The menu of the header button. Its entries are window actions, registered by the window.
fn app_menu() -> gio::Menu {
    let model = gio::Menu::new();
    model.append(
        Some(crate::i18n::text("Preferences…", "Настройки…")),
        Some("win.preferences"),
    );
    model.append(
        Some(crate::i18n::text(
            "Merge all tab groups",
            "Объединить все группы вкладок",
        )),
        Some("win.merge-groups"),
    );
    model.append(
        Some(crate::i18n::text(
            "Quick commands bar",
            "Панель быстрых команд",
        )),
        Some("win.toggle-quick-bar"),
    );
    model.append(
        Some(crate::i18n::text(
            "About Korvus Terminal",
            "О Korvus Terminal",
        )),
        Some("win.about"),
    );
    model.append(Some(crate::i18n::text("Quit", "Выйти")), Some("win.quit"));
    model
}

/// The record button's menu. Each item is a toggle; a tab or a session that is recorded shows it
/// checked.
fn record_menu() -> gio::Menu {
    let model = gio::Menu::new();
    model.append(
        Some(crate::i18n::text(
            "Record this tab",
            "Записывать эту вкладку",
        )),
        Some("win.record-tab"),
    );
    model.append(
        Some(crate::i18n::text(
            "Record this session",
            "Записывать этот сеанс",
        )),
        Some("win.record-session"),
    );
    model.append(
        Some(crate::i18n::text("Record everything", "Записывать всё")),
        Some("win.record-all"),
    );
    let section = gio::Menu::new();
    section.append(
        Some(crate::i18n::text("Session recordings…", "Записи сеансов…")),
        Some("win.show-recordings"),
    );
    model.append_section(None, &section);
    model
}

/// Makes a menu button use the same single flat surface as ordinary header actions.
fn style_header_menu_button(button: &gtk4::MenuButton) {
    button.add_css_class("header-menu-button");
    // `flat` belongs on GtkMenuButton's internal toggle node. Putting it on the outer
    // `menubutton` leaves Ubuntu's theme free to draw a second, slightly different surface.
    if let Some(toggle) = button.first_child() {
        toggle.add_css_class("flat");
    }
}

fn flat_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = crate::tabler_icons::named_button(icon);
    button.add_css_class("flat");
    button.set_valign(gtk4::Align::Center);
    set_tooltip(&button, tooltip);
    button
}

fn set_header_panel_open(button: &gtk4::Button, open: bool) {
    if open {
        button.add_css_class("header-panel-open");
    } else {
        button.remove_css_class("header-panel-open");
    }
}

const HOVER_PREVIEW_CLASS: &str = "korterm-has-hover-preview";

/// Set a unified hover description below `widget`.
pub(crate) fn set_tooltip(widget: &impl IsA<gtk4::Widget>, text: &str) {
    widget.set_tooltip_text(Some(text));
    attach_button_preview(widget, text.to_string());
}

/// Set a unified hover description above `widget` (used by the bottom quick bar).
pub(crate) fn set_tooltip_top(widget: &impl IsA<gtk4::Widget>, text: &str) {
    widget.set_tooltip_text(Some(text));
    attach_hover_preview(
        widget,
        text.to_string(),
        gtk4::PositionType::Top,
        "quick-preview-popup",
    );
}

/// Keep action descriptions visible when the desktop theme does not render native GTK tooltips.
pub(crate) fn attach_button_preview(widget: &impl IsA<gtk4::Widget>, text: String) {
    attach_hover_preview(
        widget,
        text,
        gtk4::PositionType::Bottom,
        "header-action-preview",
    );
}

mod passive_preview {
    use super::*;
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct Imp;

    #[glib::object_subclass]
    impl ObjectSubclass for Imp {
        const NAME: &'static str = "KortermPassivePreview";
        type Type = Preview;
        type ParentType = gtk4::Popover;
    }

    impl ObjectImpl for Imp {}
    impl PopoverImpl for Imp {}

    impl WidgetImpl for Imp {
        fn realize(&self) {
            self.parent_realize();
            self.pass_input_through();
        }

        fn map(&self) {
            self.parent_map();
            self.pass_input_through();
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            // GTK resets the popup surface's input region on allocation.
            self.pass_input_through();
        }
    }

    impl Imp {
        fn pass_input_through(&self) {
            if let Some(surface) = self.obj().surface() {
                if !surface.is_destroyed() {
                    surface.set_input_region(Some(&gtk4::cairo::Region::create()));
                }
            }
        }
    }

    glib::wrapper! {
        pub struct Preview(ObjectSubclass<Imp>) @extends gtk4::Popover, gtk4::Widget,
            @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
                gtk4::Native, gtk4::ShortcutManager;
    }
}

struct PendingPreview {
    target: glib::WeakRef<gtk4::Widget>,
    timer: glib::SourceId,
}

struct ActivePreview {
    popover: gtk4::Popover,
    target: glib::WeakRef<gtk4::Widget>,
    native: glib::WeakRef<gtk4::Widget>,
    native_motion: Option<gtk4::EventControllerMotion>,
    scroll_controller: Option<gtk4::EventControllerScroll>,
    key_controller: Option<gtk4::EventControllerKey>,
    window_active_handler: Option<(glib::WeakRef<gtk4::Window>, glib::SignalHandlerId)>,
    leave_timer: Option<glib::SourceId>,
    recheck_timer: Option<glib::SourceId>,
}

thread_local! {
    static PENDING_PREVIEW: RefCell<Option<PendingPreview>> = const { RefCell::new(None) };
    static ACTIVE_PREVIEW: RefCell<Option<ActivePreview>> = const { RefCell::new(None) };
}

fn same_weak_widget(weak: &glib::WeakRef<gtk4::Widget>, widget: &gtk4::Widget) -> bool {
    weak.upgrade().is_some_and(|other| other == *widget)
}

fn same_or_descendant(weak: &glib::WeakRef<gtk4::Widget>, widget: &gtk4::Widget) -> bool {
    weak.upgrade()
        .is_some_and(|other| other == *widget || other.is_ancestor(widget))
}

fn is_pending_for_or_descendant(widget: &gtk4::Widget) -> bool {
    PENDING_PREVIEW.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|pending| same_or_descendant(&pending.target, widget))
    })
}

fn is_active_for(widget: &gtk4::Widget) -> bool {
    ACTIVE_PREVIEW.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|active| same_weak_widget(&active.target, widget))
    })
}

fn is_active_for_or_descendant(widget: &gtk4::Widget) -> bool {
    ACTIVE_PREVIEW.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|active| same_or_descendant(&active.target, widget))
    })
}

fn cancel_pending_preview() {
    let pending = PENDING_PREVIEW.with(|slot| slot.borrow_mut().take());
    if let Some(pending) = pending {
        pending.timer.remove();
    }
}

fn cancel_pending_for(widget: &gtk4::Widget) {
    let pending = PENDING_PREVIEW.with(|slot| {
        let matches = slot.borrow().as_ref().is_some_and(|pending| {
            pending
                .target
                .upgrade()
                .is_none_or(|other| other == *widget)
        });
        if matches {
            slot.borrow_mut().take()
        } else {
            None
        }
    });
    if let Some(pending) = pending {
        pending.timer.remove();
    }
}

fn hide_active_preview() {
    cancel_pending_preview();
    // GTK can emit leave/unmap/closed synchronously from popdown. Release the borrow first.
    let active = ACTIVE_PREVIEW.with(|slot| slot.borrow_mut().take());
    let Some(active) = active else {
        return;
    };
    dismiss_taken_preview(active);
}

fn dismiss_taken_preview(mut active: ActivePreview) {
    if let Some(id) = active.leave_timer.take() {
        id.remove();
    }
    if let Some(id) = active.recheck_timer.take() {
        id.remove();
    }
    // GTK 4.14 can still be iterating the widget's controllers inside the current event.
    // Deactivate now, but remove controllers and detach the popover after dispatch.
    let anchor = active.popover.parent();
    glib::idle_add_local_once(move || {
        dispose_preview(active);
        drop(anchor);
    });
}

/// Dismisses any pending or active hover preview whose target or anchor lives inside `root`.
pub(crate) fn hide_hover_preview_for_tree(root: &gtk4::Widget) {
    let pending = PENDING_PREVIEW.with(|slot| {
        let matches = slot.borrow().as_ref().is_some_and(|pending| {
            pending
                .target
                .upgrade()
                .is_none_or(|widget| widget == *root || widget.is_ancestor(root))
        });
        if matches {
            slot.borrow_mut().take()
        } else {
            None
        }
    });
    if let Some(pending) = pending {
        pending.timer.remove();
    }

    let active = ACTIVE_PREVIEW.with(|slot| {
        let matches = slot.borrow().as_ref().is_some_and(|active| {
            let target_in_tree = active
                .target
                .upgrade()
                .is_none_or(|widget| widget == *root || widget.is_ancestor(root));
            let anchor_in_tree = active
                .popover
                .parent()
                .is_some_and(|parent| parent == *root || parent.is_ancestor(root));
            target_in_tree || anchor_in_tree
        });
        if matches {
            slot.borrow_mut().take()
        } else {
            None
        }
    });
    if let Some(active) = active {
        active.popover.set_visible(false);
        active.popover.popdown();
        dismiss_taken_preview(active);
    }
}

fn dispose_preview(mut active: ActivePreview) {
    if let Some(native) = active.native.upgrade() {
        if let Some(controller) = active.native_motion.take() {
            native.remove_controller(&controller);
        }
        if let Some(controller) = active.scroll_controller.take() {
            native.remove_controller(&controller);
        }
        if let Some(controller) = active.key_controller.take() {
            native.remove_controller(&controller);
        }
    }
    if let Some((window, handler_id)) = active.window_active_handler.take() {
        if let Some(window) = window.upgrade() {
            window.disconnect(handler_id);
        }
    }
    active.popover.popdown();
    if active.popover.parent().is_some() {
        active.popover.unparent();
    }
}

fn hide_if_active_for(widget: &gtk4::Widget) {
    cancel_pending_for(widget);
    if is_active_for(widget) {
        hide_active_preview();
    }
}

fn is_current_preview(preview: &glib::WeakRef<passive_preview::Preview>) -> bool {
    preview.upgrade().is_some_and(|preview| {
        ACTIVE_PREVIEW.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|active| active.popover == *preview.upcast_ref::<gtk4::Popover>())
        })
    })
}

fn hide_if_current_preview(preview: &glib::WeakRef<passive_preview::Preview>) {
    if is_current_preview(preview) {
        hide_active_preview();
    }
}

fn ensure_active_recheck_timer(target: glib::WeakRef<gtk4::Widget>) {
    ACTIVE_PREVIEW.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(active) = guard.as_mut() else {
            return;
        };
        if active.recheck_timer.is_some() {
            return;
        }
        let target_poll = target.clone();
        let id = glib::timeout_add_local(Duration::from_millis(80), move || {
            let still_active = target_poll
                .upgrade()
                .is_some_and(|widget| is_active_for(&widget) && pointer_over_widget(&widget));
            if still_active {
                glib::ControlFlow::Continue
            } else {
                // Remove timer handle before hide_active_preview runs so remove() is not double-called.
                ACTIVE_PREVIEW.with(|slot| {
                    if let Some(active) = slot.borrow_mut().as_mut() {
                        active.recheck_timer = None;
                    }
                });
                if target_poll
                    .upgrade()
                    .is_some_and(|widget| is_active_for(&widget))
                {
                    hide_active_preview();
                }
                glib::ControlFlow::Break
            }
        });
        active.recheck_timer = Some(id);
    });
}

fn schedule_active_leave_check(target: glib::WeakRef<gtk4::Widget>) {
    ACTIVE_PREVIEW.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(active) = guard.as_mut() else {
            return;
        };
        if let Some(old) = active.leave_timer.take() {
            old.remove();
        }
        let target_check = target.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(32), move || {
            ACTIVE_PREVIEW.with(|slot| {
                if let Some(active) = slot.borrow_mut().as_mut() {
                    active.leave_timer = None;
                }
            });
            let Some(widget) = target_check.upgrade() else {
                hide_active_preview();
                return;
            };
            if !is_active_for(&widget) {
                return;
            }
            if !pointer_over_widget(&widget) {
                hide_active_preview();
            } else {
                // The pointer was still on the target during a transient crossing (e.g. popup
                // mapping). Keep polling until the pointer actually leaves or the preview hides.
                ensure_active_recheck_timer(target_check);
            }
        });
        active.leave_timer = Some(id);
    });
}

fn popover_anchor(target: &gtk4::Widget) -> (gtk4::Widget, Option<gdk::Rectangle>) {
    // Only parent popovers directly to widgets known to allocate arbitrary child popovers.
    // Leaf and composite controls (Label, Image, Entry, SpinButton, MenuButton, DropDown, etc.)
    // anchor via `pointing_to` on the nearest container so GTK always allocates the popover.
    let direct_ok = target.is::<gtk4::Button>()
        || target.is::<gtk4::Box>()
        || target.is::<gtk4::Grid>()
        || target.is::<gtk4::Overlay>();
    if direct_ok {
        return (target.clone(), None);
    }
    let mut parent = target.parent();
    while let Some(candidate) = parent {
        if candidate.is::<gtk4::Box>()
            || candidate.is::<gtk4::Grid>()
            || candidate.is::<gtk4::Overlay>()
            || candidate.is::<gtk4::HeaderBar>()
            || candidate.is::<gtk4::Window>()
        {
            if let Some(bounds) = target.compute_bounds(&candidate) {
                let rect = gdk::Rectangle::new(
                    bounds.x().round() as i32,
                    bounds.y().round() as i32,
                    bounds.width().round().max(1.0) as i32,
                    bounds.height().round().max(1.0) as i32,
                );
                return (candidate, Some(rect));
            }
        }
        parent = candidate.parent();
    }
    (target.clone(), None)
}

fn show_hover_preview(
    target: &gtk4::Widget,
    fallback_text: &str,
    position: gtk4::PositionType,
    class: &'static str,
    markup: bool,
) {
    install_css();
    hide_active_preview();
    if !target.is_mapped() || !target.is_sensitive() {
        return;
    }
    // Run authorization and Copy feedback can change the description after creation.
    let text = if markup {
        fallback_text.to_string()
    } else {
        target
            .tooltip_text()
            .map(String::from)
            .unwrap_or_else(|| fallback_text.to_string())
    };
    if text.trim().is_empty() {
        return;
    }
    let label = gtk4::Label::new(None);
    if markup {
        label.set_markup(&text);
    } else {
        label.set_text(&text);
    }
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(48);
    label.set_margin_top(4);
    label.set_margin_bottom(4);
    label.set_margin_start(8);
    label.set_margin_end(8);
    let popover = glib::Object::new::<passive_preview::Preview>();
    popover.add_css_class(class);
    popover.set_autohide(false);
    popover.set_can_target(false);
    popover.set_can_focus(false);
    popover.set_has_arrow(false);
    popover.set_position(position);
    popover.set_child(Some(&label));
    let (anchor, pointing_to) = popover_anchor(target);
    if let Some(rect) = pointing_to {
        popover.set_pointing_to(Some(&rect));
    }
    popover.set_parent(&anchor);

    let native_widget = target
        .native()
        .map(|native| native.upcast::<gtk4::Widget>());
    let mut native_motion = None;
    let mut scroll_controller = None;
    let mut key_controller = None;
    if let Some(native) = &native_widget {
        let motion = gtk4::EventControllerMotion::new();
        motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let native_weak = native.downgrade();
            let target_weak = target.downgrade();
            let preview = popover.downgrade();
            motion.connect_motion(move |_, x, y| {
                if !is_current_preview(&preview) {
                    return;
                }
                let (Some(native), Some(target)) = (native_weak.upgrade(), target_weak.upgrade())
                else {
                    hide_active_preview();
                    return;
                };
                if !is_active_for(&target) {
                    return;
                }
                let point = gtk4::graphene::Point::new(x as f32, y as f32);
                let inside = native
                    .compute_point(&target, &point)
                    .is_some_and(|p| target.contains(f64::from(p.x()), f64::from(p.y())));
                if !inside {
                    hide_active_preview();
                }
            });
        }
        {
            let target_weak = target.downgrade();
            let preview = popover.downgrade();
            motion.connect_leave(move |_| {
                if !is_current_preview(&preview) {
                    return;
                }
                let Some(target) = target_weak.upgrade() else {
                    hide_active_preview();
                    return;
                };
                if !is_active_for(&target) {
                    return;
                }
                if !pointer_over_widget(&target) {
                    hide_active_preview();
                } else {
                    schedule_active_leave_check(target.downgrade());
                }
            });
        }
        native.add_controller(motion.clone());
        native_motion = Some(motion);

        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let preview = popover.downgrade();
        scroll.connect_scroll(move |_, _, _| {
            hide_if_current_preview(&preview);
            glib::Propagation::Proceed
        });
        native.add_controller(scroll.clone());
        scroll_controller = Some(scroll);

        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let preview = popover.downgrade();
        key.connect_key_pressed(move |_, _, _, _| {
            hide_if_current_preview(&preview);
            glib::Propagation::Proceed
        });
        native.add_controller(key.clone());
        key_controller = Some(key);
    }

    let window_active_handler = target.root().and_downcast::<gtk4::Window>().map(|window| {
        let preview = popover.downgrade();
        let handler_id = window.connect_is_active_notify(move |window| {
            if !window.is_active() {
                hide_if_current_preview(&preview);
            }
        });
        (window.downgrade(), handler_id)
    });

    ACTIVE_PREVIEW.with(|slot| {
        *slot.borrow_mut() = Some(ActivePreview {
            popover: popover.clone().upcast(),
            target: target.downgrade(),
            native: native_widget
                .as_ref()
                .map(ObjectExt::downgrade)
                .unwrap_or_default(),
            native_motion,
            scroll_controller,
            key_controller,
            window_active_handler,
            leave_timer: None,
            recheck_timer: None,
        });
    });
    popover.popup();
}

pub(crate) fn attach_hover_preview(
    widget: &impl IsA<gtk4::Widget>,
    text: String,
    position: gtk4::PositionType,
    class: &'static str,
) {
    attach_hover_preview_impl(widget, text, position, class, false);
}

/// The caller must escape all dynamic content before adding Pango markup.
pub(crate) fn attach_hover_preview_markup(
    widget: &impl IsA<gtk4::Widget>,
    markup: String,
    position: gtk4::PositionType,
    class: &'static str,
) {
    attach_hover_preview_impl(widget, markup, position, class, true);
}

fn attach_hover_preview_impl(
    widget: &impl IsA<gtk4::Widget>,
    text: String,
    position: gtk4::PositionType,
    class: &'static str,
    markup: bool,
) {
    install_css();
    let widget = widget.as_ref();
    // The preview below replaces the native tooltip; `set_tooltip_text` turns it back on.
    widget.set_has_tooltip(false);
    if widget.has_css_class(HOVER_PREVIEW_CLASS) {
        return;
    }
    widget.add_css_class(HOVER_PREVIEW_CLASS);
    widget.connect_has_tooltip_notify(|widget| {
        if widget.has_tooltip() {
            widget.set_has_tooltip(false);
        }
    });
    let motion = gtk4::EventControllerMotion::new();
    // Entering arms the timer. Moving inside re-arms it after a click hid the preview.
    let arm = {
        let target = widget.downgrade();
        Rc::new(move || {
            let Some(widget) = target.upgrade() else {
                return;
            };
            if is_pending_for_or_descendant(&widget) || is_active_for_or_descendant(&widget) {
                return;
            }
            cancel_pending_preview();
            let target_inner = target.clone();
            let text = text.clone();
            let id = glib::timeout_add_local_once(Duration::from_millis(500), move || {
                PENDING_PREVIEW.with(|slot| {
                    let _ = slot.borrow_mut().take();
                });
                let Some(target) = target_inner.upgrade() else {
                    return;
                };
                show_hover_preview(&target, &text, position, class, markup);
            });
            PENDING_PREVIEW.with(|slot| {
                *slot.borrow_mut() = Some(PendingPreview {
                    target: target.clone(),
                    timer: id,
                });
            });
        })
    };
    {
        let arm = arm.clone();
        motion.connect_enter(move |_, _, _| arm());
    }
    motion.connect_motion(move |_, _, _| arm());
    motion.connect_leave(move |motion| {
        let Some(widget) = motion.widget() else {
            return;
        };
        cancel_pending_for(&widget);
        if !is_active_for(&widget) {
            return;
        }
        if !pointer_over_widget(&widget) {
            hide_active_preview();
        } else {
            // GTK can emit a crossing while the popup is mapping or being repositioned.
            // Let the surface settle and keep checking until the pointer actually leaves.
            schedule_active_leave_check(widget.downgrade());
        }
    });
    widget.add_controller(motion);
    widget.connect_unmap(hide_if_active_for);
    widget.connect_sensitive_notify(|widget| {
        if !widget.is_sensitive() {
            hide_if_active_for(widget);
        }
    });
    let click = gtk4::GestureClick::new();
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    click.connect_pressed(|gesture, _, _, _| {
        if let Some(widget) = gesture.widget() {
            hide_if_active_for(&widget);
        } else {
            hide_active_preview();
        }
    });
    widget.add_controller(click);
}

fn pointer_over_widget(widget: &gtk4::Widget) -> bool {
    if !widget.is_mapped() {
        return false;
    }
    let Some(native) = widget.native() else {
        return false;
    };
    let Some(surface) = native.surface() else {
        return false;
    };
    let Some(pointer) = surface
        .display()
        .default_seat()
        .and_then(|seat| seat.pointer())
    else {
        return false;
    };
    let Some((x, y, _)) = surface.device_position(&pointer) else {
        return false;
    };
    // `surface_transform` is the widget origin inside the GDK surface (e.g. CSD shadow margins).
    let (shift_x, shift_y) = native.surface_transform();
    let point = gtk4::graphene::Point::new((x - shift_x) as f32, (y - shift_y) as f32);
    let native_widget = native.upcast_ref::<gtk4::Widget>();
    if !native_widget.contains(f64::from(point.x()), f64::from(point.y())) {
        return false;
    }
    native_widget
        .compute_point(widget, &point)
        .is_some_and(|point| widget.contains(f64::from(point.x()), f64::from(point.y())))
}

fn install_css() {
    crate::chrome_theme::register(STYLE);
}

#[cfg(test)]
impl TabActions {
    /// Actions that do nothing and remember nothing, for tests that only need rows on screen.
    pub(crate) fn inert() -> Self {
        Self {
            rename_stack: Rc::new(|_, _, _| {}),
            color_stack: Rc::new(|_, _, _| {}),
            ungroup_stack: Rc::new(|_, _| {}),
            detach: Rc::new(|_, _| {}),
            select: Rc::new(|_, _| {}),
            close: Rc::new(|_, _| {}),
            toggle_zoom: Rc::new(|_, _| {}),
            playback: Rc::new(|_, _, _| {}),
            double_click_empty_new_tab: false,
            middle_click_tab_close: false,
            rename: Rc::new(|_, _, _| {}),
            drop: Rc::new(|_, _, _| {}),
            drag_over: Rc::new(|_, _, _, _| {}),
            new_tab: Rc::new(|_, _| {}),
            focus: Rc::new(|_| {}),
            refresh: Rc::new(|| {}),
        }
    }
}

#[cfg(test)]
impl Chrome {
    /// The first tab of the first row that is on screen, for tests of what must match a tab.
    pub(crate) fn first_tab(&self) -> Option<gtk4::Box> {
        let row = self.rows.borrow().first()?.widget.clone();
        tab_list(&row)?.first_child()?.downcast::<gtk4::Box>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !ready() && std::time::Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(ready(), "{what}");
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_header_groups_controls_and_places_new_window_next_to_menu() {
        gtk4::init().unwrap();
        crate::tabler_icons::init();
        let chrome = Chrome::new();
        assert_eq!(
            chrome.new_tab.next_sibling().as_ref(),
            Some(chrome.split_stack.upcast_ref())
        );
        assert_eq!(
            chrome.split_stack.next_sibling().as_ref(),
            Some(chrome.split_side.upcast_ref())
        );
        assert_eq!(
            chrome.split_side.next_sibling().as_ref(),
            Some(chrome.find.upcast_ref())
        );
        assert_eq!(
            chrome.find.next_sibling().as_ref(),
            Some(chrome.sessions.upcast_ref())
        );
        chrome.set_hosts_active(true);
        assert!(chrome.hosts.has_css_class("header-panel-open"));
        chrome.set_hosts_active(false);
        assert!(!chrome.hosts.has_css_class("header-panel-open"));
        assert_eq!(
            chrome.ai.next_sibling().as_ref(),
            Some(chrome.quick.upcast_ref())
        );
        assert_eq!(
            chrome.quick.next_sibling().as_ref(),
            Some(chrome.hosts.upcast_ref())
        );
        assert_eq!(
            chrome.hosts.next_sibling().as_ref(),
            Some(chrome.record.upcast_ref())
        );
        assert_eq!(
            chrome.record.next_sibling().as_ref(),
            Some(chrome.new_window.upcast_ref())
        );
        let menu = chrome
            .new_window
            .next_sibling()
            .and_downcast::<gtk4::MenuButton>()
            .unwrap();
        assert!(menu.menu_model().is_some());
    }

    #[test]
    #[ignore = "GTK only on the test VM; one process per test"]
    fn gtk_confirmation_buttons_have_separate_bounds() {
        gtk4::init().unwrap();
        crate::chrome_theme::register(STYLE);
        crate::chrome_theme::set_theme(
            &korterm_render::Theme::kornord_dark(),
            crate::settings::InterfaceColors::Terminal,
        );
        fn pump(millis: u64) {
            let until = std::time::Instant::now() + Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        fn action_buttons(widget: &gtk4::Widget, in_actions: bool, found: &mut Vec<gtk4::Button>) {
            let in_actions = in_actions || widget.has_css_class("dialog-action-area");
            if in_actions {
                if let Some(button) = widget.downcast_ref::<gtk4::Button>() {
                    found.push(button.clone());
                }
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                action_buttons(&widget, in_actions, found);
                child = widget.next_sibling();
            }
        }
        let parent = gtk4::Window::new();
        parent.present();
        for labels in [vec!["Cancel", "Delete all"], vec!["Cancel", "No", "Yes"]] {
            let response = Rc::new(Cell::new(None));
            let result = response.clone();
            let alert = gtk4::AlertDialog::builder()
                .message("Confirmation button spacing")
                .detail("Each action keeps its own rounded button.")
                .buttons(labels.clone())
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            alert.choose(
                Some(&parent),
                None::<&gtk4::gio::Cancellable>,
                move |value| {
                    result.set(value.ok());
                },
            );
            pump(250);
            let window = gtk4::Window::list_toplevels()
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk4::Window>().ok())
                .find(|window| {
                    window.is_modal()
                        && window.is_visible()
                        && window.transient_for().as_ref() == Some(&parent)
                })
                .expect("confirmation dialog");
            let mut buttons = Vec::new();
            action_buttons(window.upcast_ref(), false, &mut buttons);
            assert_eq!(buttons.len(), labels.len());
            for pair in buttons.windows(2) {
                let first = pair[0].compute_bounds(&window).unwrap();
                let second = pair[1].compute_bounds(&window).unwrap();
                let gap = second.x() - first.x() - first.width();
                assert!(gap >= 8.0, "confirmation button gap {gap}");
            }
            println!("CONFIRMATION_SPACING_FIXTURE_READY {}", labels.len());
            pump(1500);
            buttons
                .iter()
                .find(|button| button.label().as_deref() == Some("Cancel"))
                .unwrap()
                .emit_clicked();
            pump(100);
            assert_eq!(response.get(), Some(0));
        }
        parent.close();
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_hover_preview_overlap_does_not_steal_pointer() {
        gtk4::init().unwrap();
        let button = gtk4::Button::with_label("Hover fixture");
        let clicked = Rc::new(Cell::new(false));
        {
            let clicked = clicked.clone();
            button.connect_clicked(move |_| clicked.set(true));
        }
        attach_button_preview(&button, "Pointer-transparent preview".into());
        let window = gtk4::Window::new();
        window.set_default_size(360, 140);
        window.set_child(Some(&button));
        window.present();
        let pump = |millis| {
            let until = std::time::Instant::now() + Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        pump(150);
        let surface = window
            .surface()
            .unwrap()
            .downcast::<gdk4_x11::X11Surface>()
            .unwrap();
        let move_pointer = |x: i32, y: i32| {
            assert!(std::process::Command::new("xdotool")
                .args([
                    "mousemove",
                    "--window",
                    &surface.xid().to_string(),
                    &x.to_string(),
                    &y.to_string()
                ])
                .status()
                .unwrap()
                .success());
        };
        let x = window.width() / 2;
        move_pointer(x, 12);
        pump(650);
        let popup = button
            .last_child()
            .unwrap()
            .downcast::<gtk4::Popover>()
            .unwrap();
        // Put the popup in the pointer's path. GTK can also do this when it
        // constrains a popup to an available work area.
        popup.set_pointing_to(Some(&gdk::Rectangle::new(x, 1, 1, 1)));
        pump(650);
        let surface = popup.surface().unwrap();
        let placement = surface.clone().downcast::<gdk::Popup>().unwrap();
        let (px, py) = (
            placement.position_x() + surface.width() / 2,
            placement.position_y() + surface.height() / 2,
        );
        assert!(px > 0 && px < window.width() && py > 0 && py < window.height());
        move_pointer(px, py);
        pump(650);
        assert!(popup.is_mapped(), "overlap must not turn hover off");
        assert!(button.state_flags().contains(gtk4::StateFlags::PRELIGHT));
        assert!(std::process::Command::new("xdotool")
            .args(["click", "1"])
            .status()
            .unwrap()
            .success());
        pump(150);
        assert!(
            clicked.get(),
            "the overlapping popup must pass clicks through"
        );
        assert!(!popup.is_mapped());
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_hover_preview_uses_current_description_and_cancels_on_unmap() {
        gtk4::init().unwrap();
        let button = gtk4::Button::with_label("Hover fixture");
        button.set_tooltip_text(Some("Initial"));
        attach_button_preview(&button, "Fallback".into());
        let window = gtk4::Window::new();
        window.set_child(Some(&button));
        window.present();
        let pump = |millis| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        pump(100);
        let controllers = button.observe_controllers();
        let motion = (0..controllers.n_items())
            .filter_map(|i| {
                controllers
                    .item(i)?
                    .downcast::<gtk4::EventControllerMotion>()
                    .ok()
            })
            .next_back()
            .unwrap();
        button.set_tooltip_text(Some("Current"));
        motion.emit_by_name::<()>("enter", &[&0.0f64, &0.0f64]);
        let wait_for_preview = || {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Some(popup) = button
                    .last_child()
                    .and_then(|widget| widget.downcast::<gtk4::Popover>().ok())
                {
                    if popup.is_mapped() {
                        return popup;
                    }
                }
                assert!(
                    std::time::Instant::now() < until,
                    "hover preview must create and map its popover"
                );
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let popup = wait_for_preview();
        assert!(popup.is_mapped());
        assert_eq!(
            popup
                .child()
                .unwrap()
                .downcast::<gtk4::Label>()
                .unwrap()
                .text(),
            "Current"
        );
        let click = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i)?.downcast::<gtk4::GestureClick>().ok())
            .find(|click| click.propagation_phase() == gtk4::PropagationPhase::Capture)
            .unwrap();
        click.emit_by_name::<()>("pressed", &[&1i32, &0.0f64, &0.0f64]);
        assert!(!is_active_for(button.upcast_ref()));
        assert!(popup.parent().is_some());
        wait_until("click must detach the hover preview", || {
            popup.parent().is_none()
        });
        motion.emit_by_name::<()>("motion", &[&1.0f64, &1.0f64]);
        let popup = wait_for_preview();
        assert!(popup.is_mapped());
        // Closing a popup can synchronously trigger another leave on its target.
        let motion_weak = motion.downgrade();
        popup.connect_closed(move |_| {
            if let Some(motion) = motion_weak.upgrade() {
                motion.emit_by_name::<()>("leave", &[]);
            }
        });
        button.set_visible(false);
        assert!(!is_active_for(button.upcast_ref()));
        wait_until("hiding must detach the hover preview", || {
            popup.parent().is_none()
        });
        button.set_visible(true);
        pump(50);
        motion.emit_by_name::<()>("enter", &[&0.0f64, &0.0f64]);
        button.set_visible(false);
        pump(650);
        assert!(!button.last_child().unwrap().is::<gtk4::Popover>());
        window.close();
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_hover_preview_keeps_single_active_and_hides_on_outside_motion() {
        gtk4::init().unwrap();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let first = gtk4::Button::with_label("First");
        let second = gtk4::Button::with_label("Second");
        set_tooltip(&first, "First hint");
        set_tooltip(&second, "Second hint");
        row.append(&first);
        row.append(&second);
        let window = gtk4::Window::new();
        window.set_default_size(1200, 800);
        window.set_child(Some(&row));
        window.present();
        let pump = |millis| {
            let until = std::time::Instant::now() + Duration::from_millis(millis);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        pump(120);
        // The handlers compare against the real pointer, so keep the row away from it.
        let pointer = window
            .surface()
            .and_then(|surface| {
                surface.device_position(&surface.display().default_seat()?.pointer()?)
            })
            .map(|(x, y, _)| (x, y));
        if let Some((x, y)) = pointer {
            let (shift_x, shift_y) = window.surface_transform();
            row.set_halign(if x - shift_x < 600.0 {
                gtk4::Align::End
            } else {
                gtk4::Align::Start
            });
            row.set_valign(if y - shift_y < 400.0 {
                gtk4::Align::End
            } else {
                gtk4::Align::Start
            });
            pump(80);
            assert!(
                !pointer_over_widget(first.upcast_ref::<gtk4::Widget>())
                    && !pointer_over_widget(second.upcast_ref::<gtk4::Widget>())
            );
        }
        let motion_of = |button: &gtk4::Button| {
            let controllers = button.observe_controllers();
            (0..controllers.n_items())
                .filter_map(|i| {
                    controllers
                        .item(i)?
                        .downcast::<gtk4::EventControllerMotion>()
                        .ok()
                })
                .next_back()
                .unwrap()
        };
        show_hover_preview(
            first.upcast_ref(),
            "First hint",
            gtk4::PositionType::Bottom,
            "header-action-preview",
            false,
        );
        let first_popup = first
            .last_child()
            .unwrap()
            .downcast::<gtk4::Popover>()
            .unwrap();
        assert!(first_popup.is_mapped());
        // Leaving the first target hides its preview, as when the pointer moves to another target.
        motion_of(&first).emit_by_name::<()>("leave", &[]);
        wait_until("leaving must detach the hover preview", || {
            first_popup.parent().is_none()
        });
        // Entering another tooltip target starts its preview, so only one can exist.
        show_hover_preview(
            second.upcast_ref(),
            "Second hint",
            gtk4::PositionType::Bottom,
            "header-action-preview",
            false,
        );
        assert!(first_popup.parent().is_none());
        let second_popup = second
            .last_child()
            .unwrap()
            .downcast::<gtk4::Popover>()
            .unwrap();
        assert!(second_popup.is_mapped());
        // Outside motion deactivates the preview during dispatch, but detaches it afterward.
        let win_controllers = window.observe_controllers();
        let native_motion = (0..win_controllers.n_items())
            .filter_map(|i| {
                win_controllers
                    .item(i)?
                    .downcast::<gtk4::EventControllerMotion>()
                    .ok()
            })
            .find(|c| c.propagation_phase() == gtk4::PropagationPhase::Capture)
            .unwrap();
        native_motion.emit_by_name::<()>("motion", &[&1.0f64, &1.0f64]);
        assert!(!is_active_for(second.upcast_ref()));
        row.remove(&second);
        drop(second);
        assert!(second_popup.parent().is_some());
        wait_until("outside motion must detach the hover preview", || {
            second_popup.parent().is_none()
        });
        window.close();
    }

    /// Run alone with `xvfb-run` and an isolated XDG_CONFIG_HOME.
    #[test]
    #[ignore = "requires a GTK display; run under Xvfb with --test-threads=1"]
    fn gtk_rows_scroll_map_hover_cancel_and_release_popovers() {
        use std::time::{Duration, Instant};

        fn pump(duration: Duration) {
            let context = glib::MainContext::default();
            let until = Instant::now() + duration;
            while Instant::now() < until {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            while context.pending() {
                context.iteration(false);
            }
        }

        fn rows() -> Vec<RowPlacement> {
            [None, Some(7)]
                .into_iter()
                .enumerate()
                .map(|(level_number, level)| RowPlacement {
                    session: 3,
                    group: 0,
                    level,
                    focused: true,
                    titles: (0..8).map(|n| format!("Long terminal name {n}")).collect(),
                    indices: if level.is_none() {
                        (0..8).map(|n| 4 + n * 5).collect()
                    } else {
                        (0..8).map(|n| 2 + n * 2).collect()
                    },
                    boundaries: if level.is_none() {
                        (0..8).map(|n| (n * 5, (n + 1) * 5)).collect()
                    } else {
                        (0..8).map(|n| (2 + n * 2, 3 + n * 2)).collect()
                    },
                    counts: if level.is_none() {
                        vec![5; 8]
                    } else {
                        vec![1; 8]
                    },
                    stacks: if level.is_none() {
                        (7..15).map(Some).collect()
                    } else {
                        vec![None; 8]
                    },
                    accents: vec![None; 8],
                    playback: vec![None; 8],
                    splits: vec![TabSplit::None; 8],
                    active: 0,
                    x: 0.0,
                    y: level_number as f64 * f64::from(lower_tab_row_offset(1.0)),
                    width: 400.0,
                    height: f64::from(if level_number == 0 {
                        lower_tab_row_offset(1.0)
                    } else {
                        lower_tab_row_height(1.0)
                    }),
                })
                .collect()
        }

        gtk4::init().expect("GTK must initialize under Xvfb");
        let chrome = Chrome::new();
        let selected = Rc::new(Cell::new(None));
        let drag_source = Rc::new(Cell::new(None));
        let drag_hint = Rc::new(Cell::new(None));
        let drops = Rc::new(Cell::new(0));
        let grouping = Rc::new(Cell::new(0));
        let created = Rc::new(RefCell::new(Vec::new()));
        let last_drop = Rc::new(Cell::new(None));
        let actions = TabActions {
            select: {
                let selected = selected.clone();
                Rc::new(move |group, index| selected.set(Some((group, index))))
            },
            close: Rc::new(|_, _| {}),
            toggle_zoom: Rc::new(|_, _| {}),
            rename: Rc::new(|_, _, _| {}),
            rename_stack: Rc::new(|_, _, _| {}),
            color_stack: Rc::new(|_, _, _| {}),
            ungroup_stack: Rc::new(|_, _| {}),
            detach: Rc::new(|_, _| {}),
            playback: Rc::new(|_, _, _| {}),
            double_click_empty_new_tab: false,
            middle_click_tab_close: false,
            drop: {
                let drops = drops.clone();
                let grouping = grouping.clone();
                let last_drop = last_drop.clone();
                Rc::new(move |_, _, target| {
                    last_drop.set(Some(target));
                    drops.set(drops.get() + 1);
                    if matches!(target, Drop::Stack { .. }) {
                        grouping.set(grouping.get() + 1);
                    }
                })
            },
            drag_over: {
                let drag_source = drag_source.clone();
                let drag_hint = drag_hint.clone();
                let slot = Rc::downgrade(&chrome.actions);
                Rc::new(move |group, index, x, y| {
                    let slot = slot.upgrade().unwrap();
                    assert!(
                        slot.try_borrow_mut().is_ok(),
                        "drag callbacks must release the action slot borrow before invocation"
                    );
                    drag_source.set(Some((group, index)));
                    drag_hint.set(Some((x, y)));
                })
            },
            new_tab: {
                let created = created.clone();
                Rc::new(move |group, level| created.borrow_mut().push((group, level)))
            },
            focus: Rc::new(|_| {}),
            refresh: Rc::new(|| {}),
        };
        chrome.rows_layer.set_child(Some(&gtk4::DrawingArea::new()));
        let window = gtk4::Window::new();
        window.set_default_size(420, 200);
        window.set_child(Some(&chrome.rows_layer));
        chrome.set_rows(rows(), actions.clone());
        window.present();
        pump(Duration::from_millis(200));

        let top = chrome.rows.borrow()[0].widget.clone();
        let lower = chrome.rows.borrow()[1].widget.clone();
        let top_bounds = top.compute_bounds(&window).unwrap();
        let lower_bounds = lower.compute_bounds(&window).unwrap();
        // `compute_bounds` is the content box, without CSS margins.
        assert!(
            (lower_bounds.y() - top_bounds.y() - top_bounds.height()).abs() <= 0.5,
            "the rows must join without a gap (the seam is the lower row's top border): \
             {lower_bounds:?} vs {top_bounds:?}"
        );
        assert!(
            (lower_bounds.y() - lower_tab_row_offset(1.0)).abs() <= 0.5,
            "the subordinate row must start where the layout reserves it: {lower_bounds:?}"
        );
        assert!(
            lower_bounds.height() <= top_bounds.height(),
            "the subordinate row must not be taller than the main one: \
             {lower_bounds:?} vs {top_bounds:?}"
        );
        assert!(
            lower_bounds.y() + lower_bounds.height()
                < tab_rows_total_height(1.0, true) + crate::ROW_GAP,
            "rows exceed the space the terminal column reserves: {lower_bounds:?} vs {top_bounds:?}"
        );
        let lower_list = tab_list(&lower).unwrap();
        for visual in 0..2 {
            let tab = nth_child(&lower_list, visual).unwrap();
            let button = tab
                .first_child()
                .unwrap()
                .downcast::<gtk4::ToggleButton>()
                .unwrap();
            assert!(button
                .label()
                .unwrap()
                .starts_with(&format!("{}: ", visual + 1)));
            let close = tab.last_child().unwrap();
            let bounds = close.compute_bounds(&window).unwrap();
            assert!(bounds.width() >= 26.0 && bounds.height() >= 28.0);
        }
        assert!(
            (top_bounds.x() - 6.0).abs() <= 0.5,
            "the main row starts 6 px from the edge: {top_bounds:?}"
        );
        // The subordinate row is inset 12 px further than the main one on each side.
        assert!(
            (lower_bounds.x() - top_bounds.x() - 12.0).abs() <= 0.5
                && ((top_bounds.x() + top_bounds.width())
                    - (lower_bounds.x() + lower_bounds.width())
                    - 12.0)
                    .abs()
                    <= 0.5,
            "the subordinate row must be inset 12 px from the main one on both sides: \
             {lower_bounds:?} vs {top_bounds:?}"
        );
        assert!(top.has_css_class("main-row"));
        assert!(!top.has_css_class("lower-row"));
        assert!(lower.has_css_class("lower-row"));
        assert!(!lower.has_css_class("main-row"));
        let empty_point = |row: &gtk4::Box| -> (f64, f64) {
            let until = Instant::now() + Duration::from_secs(5);
            while row.height() == 0 && Instant::now() < until {
                pump(Duration::from_millis(10));
            }
            let width = f64::from(row.width());
            let height = f64::from(row.height());
            assert!(width > 0.0 && height > 0.0, "row must be allocated");
            // Sample strictly inside the row, away from its buttons, as the click handler does.
            (0..21)
                .flat_map(|i| (0..21).map(move |j| (i, j)))
                .map(|(i, j)| {
                    (
                        width * (f64::from(i) + 0.5) / 21.0,
                        height * (f64::from(j) + 0.5) / 21.0,
                    )
                })
                .find(|&(x, y)| {
                    row.pick(x, y, gtk4::PickFlags::DEFAULT)
                        .is_some_and(|widget| {
                            !widget.is::<gtk4::Button>()
                                && widget.ancestor(gtk4::Button::static_type()).is_none()
                        })
                })
                .expect("row has empty space outside its buttons")
        };
        let double_click = |row: &gtk4::Box, x: f64, y: f64| {
            let controllers = row.observe_controllers();
            let click = (0..controllers.n_items())
                .find_map(|n| controllers.item(n)?.downcast::<gtk4::GestureClick>().ok())
                .unwrap();
            click.emit_by_name::<()>("pressed", &[&2_i32, &x, &y]);
        };
        for row in [&top, &lower] {
            row.last_child()
                .unwrap()
                .downcast::<gtk4::Button>()
                .unwrap()
                .emit_clicked();
            // The setting is off: a double click on empty space must not open a tab.
            let (x, y) = empty_point(row);
            double_click(row, x, y);
        }
        assert_eq!(*created.borrow(), vec![(0, None), (0, Some(7))]);
        // Changing the setting alone must update the existing rows.
        let mut enabled = actions.clone();
        enabled.double_click_empty_new_tab = true;
        chrome.set_rows(rows(), enabled);
        pump(Duration::from_millis(100));
        {
            let rows_now: Vec<gtk4::Box> = chrome
                .rows
                .borrow()
                .iter()
                .map(|widgets| widgets.widget.clone())
                .collect();
            for row in &rows_now {
                let (x, y) = empty_point(row);
                double_click(row, x, y);
            }
        }
        assert_eq!(
            *created.borrow(),
            vec![(0, None), (0, Some(7)), (0, None), (0, Some(7))]
        );
        let top = chrome.rows.borrow()[0].widget.clone();
        let lower = chrome.rows.borrow()[1].widget.clone();
        assert_eq!(chrome.rows.borrow()[0].key, (3, 0, None));
        assert_eq!(chrome.rows.borrow()[1].key, (3, 0, Some(7)));
        let top_scroll = top
            .first_child()
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let lower_scroll = lower
            .first_child()
            .unwrap()
            .downcast::<gtk4::ScrolledWindow>()
            .unwrap();
        let adjustment = top_scroll.hadjustment();
        assert!(
            adjustment.upper() > adjustment.page_size(),
            "narrow row must overflow"
        );
        assert!(adjustment.page_size() < 420.0);
        let top_list = tab_list(&top).unwrap();
        let first = nth_child(&top_list, 0).unwrap();
        let before = first.compute_bounds(&window).unwrap().x();
        {
            let controllers = top_scroll.observe_controllers();
            let wheel = (0..controllers.n_items())
                .filter_map(|n| {
                    controllers
                        .item(n)?
                        .downcast::<gtk4::EventControllerScroll>()
                        .ok()
                })
                .find(|controller| {
                    controller.flags() == gtk4::EventControllerScrollFlags::BOTH_AXES
                })
                .expect("row must install its wheel controller");
            assert!(wheel.emit_by_name::<bool>("scroll", &[&0.0_f64, &2.0_f64]));
        }
        pump(Duration::from_millis(60));
        assert!(adjustment.value() > 0.0);
        assert!(
            first.compute_bounds(&window).unwrap().x() < before,
            "scroll must move actual tab widgets"
        );
        assert_eq!(chrome.scrolls.borrow()[&(3, 0, None)].0, adjustment.value());
        assert_eq!(lower_scroll.hadjustment().value(), 0.0);
        assert_eq!(chrome.scrolls.borrow()[&(3, 0, Some(7))].0, 0.0);
        adjustment.set_value(0.0);
        pump(Duration::from_millis(60));

        let source = first
            .first_child()
            .unwrap()
            .downcast::<gtk4::ToggleButton>()
            .unwrap();
        let content = source.child().unwrap().downcast::<gtk4::Box>().unwrap();
        let folder = content
            .first_child()
            .unwrap()
            .downcast::<gtk4::Image>()
            .unwrap();
        assert_eq!(
            folder.icon_name().as_deref(),
            Some("korkit-tabler-folder-open-symbolic")
        );
        assert_eq!(
            content
                .last_child()
                .unwrap()
                .downcast::<gtk4::Label>()
                .unwrap()
                .text(),
            "1: Long terminal name 0 (5)"
        );
        assert_eq!(
            tab_title_text(&top, 0),
            "Tab group: Long terminal name 0 — 5 tabs"
        );
        assert!(source.has_css_class("session-tab"));
        highlight_tabs(&top, false, 0);
        assert!(!source.is_active());
        assert!(!first.has_css_class("tab-active"));
        assert!(first.has_css_class("tab-current"));
        highlight_tabs(&top, true, 0);
        assert!(source.is_active());
        assert!(first.has_css_class("tab-active"));
        assert!(!first.has_css_class("tab-current"));
        assert_eq!(
            source.tooltip_text().as_deref(),
            Some("Tab group: Long terminal name 0 — 5 tabs")
        );
        source.emit_clicked();
        assert_eq!(
            selected.get(),
            None,
            "the current tab is already selected and must not select again"
        );
        assert!(source.is_active(), "the current tab cannot be turned off");
        nth_child(&top_list, 1)
            .unwrap()
            .first_child()
            .unwrap()
            .downcast::<gtk4::ToggleButton>()
            .unwrap()
            .emit_clicked();
        assert_eq!(
            selected.get(),
            Some((0, 9)),
            "selection must use the actual index"
        );
        let lower_list = tab_list(&lower).unwrap();
        let target = nth_child(&lower_list, 0).unwrap();
        nth_child(&lower_list, 1)
            .unwrap()
            .first_child()
            .unwrap()
            .downcast::<gtk4::ToggleButton>()
            .unwrap()
            .emit_clicked();
        assert_eq!(selected.get(), Some((0, 4)));
        let source_bounds = source.compute_bounds(&top).unwrap();
        let target_bounds = target.compute_bounds(&top).unwrap();
        let sx = f64::from(source_bounds.x() + source_bounds.width() * 0.5);
        let sy = f64::from(source_bounds.y() + source_bounds.height() * 0.5);
        let tx = f64::from(target_bounds.x() + target_bounds.width() * 0.5);
        let ty = f64::from(target_bounds.y() + target_bounds.height() * 0.5);
        let target_window = target.compute_bounds(&window).unwrap();
        let hit = row_target(
            &chrome.rows,
            f64::from(target_window.x() + target_window.width() * 0.5),
            f64::from(target_window.y() + target_window.height() * 0.5),
        )
        .unwrap();
        assert_eq!(hit.key, (3, 0, Some(7)));
        assert_eq!(hit.index, 2);
        let controllers = top.observe_controllers();
        let gesture = (0..controllers.n_items())
            .find_map(|n| controllers.item(n)?.downcast::<gtk4::GestureDrag>().ok())
            .unwrap();
        gesture.emit_by_name::<()>("drag-begin", &[&sx, &sy]);
        gesture.emit_by_name::<()>("drag-update", &[&(tx - sx), &(ty - sy)]);
        assert_eq!(drag_source.get(), Some((0, 4)));
        assert_eq!(
            drag_hint.get(),
            Some((-1.0, -1.0)),
            "tab targets must suppress spatial hints"
        );
        let outside_offset = (300.0 - sx, 160.0 - sy);
        let outside_window =
            pointer_in_window(&top, (sx, sy), outside_offset.0, outside_offset.1).unwrap();
        assert!(row_target(&chrome.rows, outside_window.0, outside_window.1).is_none());
        gesture.emit_by_name::<()>("drag-update", &[&outside_offset.0, &outside_offset.1]);
        assert_eq!(
            drag_hint.get(),
            Some((-1.0, -1.0)),
            "stack headers must never show spatial split hints"
        );
        gesture.emit_by_name::<()>("drag-update", &[&(tx - sx), &(ty - sy)]);
        assert!(
            chrome.is_editing(),
            "drag must prevent rebuilding the source"
        );
        let mut changed = rows();
        changed[0].titles[0] = "Polled title during drag".into();
        chrome.set_rows(changed, actions.clone());
        assert_eq!(
            chrome.rows.borrow()[0].widget,
            top,
            "refresh must preserve the source widget during drag"
        );
        assert!(!target.has_css_class("stack-pending"));
        assert!(!target.has_css_class("stack-ready"));
        pump(Duration::from_millis(300));
        assert!(!target.has_css_class("stack-pending"));
        // No more drag-update signals: the actual drag timer must make this ready.
        pump(Duration::from_millis(500));
        assert!(!target.has_css_class("stack-ready"));
        assert!(!target.has_css_class("stack-pending"));
        gesture.emit_by_name::<()>("cancel", &[&None::<gdk::EventSequence>]);
        assert_eq!(
            drag_hint.get(),
            Some((-1.0, -1.0)),
            "cancel must clear spatial hints"
        );
        pump(Duration::from_millis(100));
        assert!(!chrome.is_editing());
        assert!(!chrome.floating.is_visible());
        assert!(!target.has_css_class("stack-ready"));
        assert!(!target.has_css_class("stack-pending"));
        assert_eq!(drops.get(), 0);
        assert_eq!(grouping.get(), 0, "cancel must never group tabs");

        // Invalid lower-row and terminal drops cancel the whole stack drag.
        for (dx, dy) in [(tx - sx, ty - sy), outside_offset] {
            gesture.emit_by_name::<()>("drag-begin", &[&sx, &sy]);
            gesture.emit_by_name::<()>("drag-update", &[&dx, &dy]);
            gesture.emit_by_name::<()>("drag-end", &[&dx, &dy]);
            pump(Duration::from_millis(50));
            assert_eq!(drops.get(), 0);
        }
        // Even a ready center destination only reorders the entire stack.
        let second = nth_child(&top_list, 1).unwrap();
        let second_bounds = second.compute_bounds(&top).unwrap();
        let reorder_dx = f64::from(second_bounds.x()) + 8.0 - sx;
        gesture.emit_by_name::<()>("drag-begin", &[&sx, &sy]);
        gesture.emit_by_name::<()>("drag-update", &[&reorder_dx, &0.0_f64]);
        pump(Duration::from_millis(750));
        assert!(second.has_css_class("drop-before"));
        assert!(!first.has_css_class("stack-ready"));
        assert!(!first.has_css_class("stack-pending"));
        gesture.emit_by_name::<()>("drag-end", &[&reorder_dx, &0.0_f64]);
        pump(Duration::from_millis(50));
        assert_eq!(
            last_drop.get(),
            Some(Drop::ReorderStack {
                group: 0,
                stack: 7,
                index: 5
            })
        );
        assert_eq!(grouping.get(), 0);

        // Ordinary lower-row tabs still group into a main-row stack after hovering.
        let lower_controllers = lower.observe_controllers();
        let lower_drag = (0..lower_controllers.n_items())
            .find_map(|n| {
                lower_controllers
                    .item(n)?
                    .downcast::<gtk4::GestureDrag>()
                    .ok()
            })
            .unwrap();
        let target_bounds = target.compute_bounds(&lower).unwrap();
        let lx = f64::from(target_bounds.x() + target_bounds.width() * 0.5);
        let ly = f64::from(target_bounds.y() + target_bounds.height() * 0.5);
        let top_bounds = first.compute_bounds(&lower).unwrap();
        let dx = f64::from(top_bounds.x() + top_bounds.width() * 0.5) - lx;
        let dy = f64::from(top_bounds.y() + top_bounds.height() * 0.5) - ly;
        lower_drag.emit_by_name::<()>("drag-begin", &[&lx, &ly]);
        lower_drag.emit_by_name::<()>("drag-update", &[&dx, &dy]);
        assert!(first.has_css_class("stack-pending"));
        pump(Duration::from_millis(750));
        assert!(first.has_css_class("stack-ready"));
        lower_drag.emit_by_name::<()>("drag-end", &[&dx, &dy]);
        pump(Duration::from_millis(50));
        assert_eq!(last_drop.get(), Some(Drop::Stack { group: 0, index: 4 }));
        assert_eq!(grouping.get(), 1);
        grouping.set(0);
        drop(lower_drag);
        drop(lower_controllers);
        drop(content);
        drop(folder);
        drop(second);

        let mut child = source.first_child();
        let popover = loop {
            let widget = child.expect("stack button must own its popover");
            child = widget.next_sibling();
            if let Ok(popover) = widget.downcast::<gtk4::Popover>() {
                break popover;
            }
        };
        let weak_popover = popover.downgrade();
        drop(popover);
        gesture.emit_by_name::<()>("drag-begin", &[&sx, &sy]);
        gesture.emit_by_name::<()>("drag-update", &[&(tx - sx), &(ty - sy)]);
        assert!(chrome.is_editing());
        let mut switched = rows();
        for placement in &mut switched {
            placement.session = 4;
        }
        chrome.set_rows(switched, actions);
        assert_eq!(
            drag_hint.get(),
            Some((-1.0, -1.0)),
            "session switch must clear spatial hints"
        );
        assert!(
            !chrome.is_editing(),
            "switching sessions must cancel the previous drag"
        );
        assert_eq!(chrome.rows.borrow()[0].key.0, 4);
        assert!(!chrome.floating.is_visible());
        assert!(!target.has_css_class("stack-pending"));
        assert!(!target.has_css_class("stack-ready"));
        drop(gesture);
        drop(controllers);
        drop(source);
        drop(first);
        drop(top_list);
        drop(top_scroll);
        drop(lower_scroll);
        drop(lower_list);
        drop(target);
        drop(top);
        drop(lower);
        pump(Duration::from_millis(100));
        assert_eq!(
            grouping.get(),
            0,
            "switching sessions must not group old tabs"
        );
        assert!(
            weak_popover.upgrade().is_none(),
            "rebuilt rows must release their popovers"
        );
        // The folder child must not change rename gestures or the raw editable title.
        let rebuilt = chrome.rows.borrow()[0].widget.clone();
        let renamed_tab = nth_child(&tab_list(&rebuilt).unwrap(), 0).unwrap();
        let renamed_button = renamed_tab.first_child().unwrap();
        let controllers = renamed_button.observe_controllers();
        let rename_click = (0..controllers.n_items())
            .filter_map(|n| controllers.item(n)?.downcast::<gtk4::GestureClick>().ok())
            .find(|click| click.propagation_phase() == gtk4::PropagationPhase::Capture)
            .unwrap();
        rename_click.emit_by_name::<()>("pressed", &[&2_i32, &0.0_f64, &0.0_f64]);
        assert!(chrome.is_editing());
        let entry = renamed_tab
            .first_child()
            .unwrap()
            .downcast::<gtk4::Entry>()
            .unwrap();
        assert_eq!(entry.text(), "Long terminal name 0");
        entry.emit_activate();
        pump(Duration::from_millis(30));
        assert!(!chrome.is_editing());

        // A child exit can change real indices while dragging prevents row rebuilds.
        let refresh_chrome = Rc::new(chrome.clone());
        let pending_rows = Rc::new(RefCell::new(None::<Vec<RowPlacement>>));
        let refreshes = Rc::new(Cell::new(0));
        let mut refresh_actions = chrome.actions.borrow().clone().unwrap();
        refresh_actions.refresh = {
            let weak_chrome = Rc::downgrade(&refresh_chrome);
            let pending_rows = pending_rows.clone();
            let refreshes = refreshes.clone();
            Rc::new(move || {
                let chrome = weak_chrome.upgrade().unwrap();
                assert!(chrome.actions.try_borrow_mut().is_ok());
                assert!(!chrome.is_editing());
                refreshes.set(refreshes.get() + 1);
                let actions = chrome.actions.borrow().clone().unwrap();
                chrome.set_rows(pending_rows.borrow_mut().take().unwrap(), actions);
            })
        };
        for (attempt, below_threshold) in [false, true].into_iter().enumerate() {
            chrome.set_rows(rows(), refresh_actions.clone());
            pump(Duration::from_millis(60));
            let old_row = chrome.rows.borrow()[0].widget.clone();
            let source = nth_child(&tab_list(&old_row).unwrap(), 0)
                .unwrap()
                .first_child()
                .unwrap();
            let bounds = source.compute_bounds(&old_row).unwrap();
            let sx = f64::from(bounds.x() + bounds.width() * 0.5);
            let sy = f64::from(bounds.y() + bounds.height() * 0.5);
            let controllers = old_row.observe_controllers();
            let gesture = (0..controllers.n_items())
                .find_map(|n| controllers.item(n)?.downcast::<gtk4::GestureDrag>().ok())
                .unwrap();
            let (dx, dy) = (300.0 - sx, 160.0 - sy);
            gesture.emit_by_name::<()>("drag-begin", &[&sx, &sy]);
            gesture.emit_by_name::<()>("drag-update", &[&dx, &dy]);
            assert!(chrome.is_editing());
            let changed = || {
                let mut changed = rows();
                changed[0].indices[0] = 3;
                changed[0].boundaries[0] = (0, 4);
                changed[0].counts[0] = 4;
                changed[0].titles[0] = "After child exit".into();
                changed
            };
            chrome.set_rows(changed(), refresh_actions.clone());
            assert_eq!(chrome.rows.borrow()[0].widget, old_row);
            assert_eq!(chrome.rows.borrow()[0].indices[0], 4);
            *pending_rows.borrow_mut() = Some(changed());
            let (end_dx, end_dy) = if below_threshold {
                (0.0, 0.0)
            } else {
                (dx, dy)
            };
            gesture.emit_by_name::<()>("drag-end", &[&end_dx, &end_dy]);
            assert_eq!(refreshes.get(), attempt);
            pump(Duration::from_millis(60));
            assert_eq!(refreshes.get(), attempt + 1);
            assert_ne!(chrome.rows.borrow()[0].widget, old_row);
            assert_eq!(chrome.rows.borrow()[0].indices[0], 3);
            assert!(!chrome.is_editing());
        }
        window.close();
        pump(Duration::from_millis(20));
    }

    #[test]
    fn stack_drag_only_reorders_within_its_main_row() {
        let hit = entry_hit((3, 2, None), 1, 9, (6, 11), 0.6);
        assert!(hit.center);
        assert_eq!(
            drag_destination(2, Some(7), Some(hit), Some(hit), 10.0, 20.0),
            Some(Drop::ReorderStack {
                group: 2,
                stack: 7,
                index: 11
            })
        );
        let before = entry_hit((3, 2, None), 1, 9, (6, 11), 0.3);
        assert_eq!(
            drag_destination(2, Some(7), Some(before), Some(before), 10.0, 20.0),
            Some(Drop::ReorderStack {
                group: 2,
                stack: 7,
                index: 6
            })
        );
        for invalid in [
            None,
            Some(Hit {
                stack: Some(7),
                ..hit
            }),
            Some(Hit {
                key: (3, 1, None),
                ..hit
            }),
            Some(Hit {
                key: (3, 2, Some(7)),
                ..hit
            }),
        ] {
            assert_eq!(
                drag_destination(2, Some(7), invalid, invalid, 10.0, 20.0),
                None
            );
        }
        assert_eq!(
            drag_destination(2, None, Some(hit), Some(hit), 10.0, 20.0),
            Some(Drop::Stack { group: 2, index: 9 })
        );
        assert_eq!(
            drag_destination(2, None, None, None, 10.0, 20.0),
            Some(Drop::Window { x: 10.0, y: 20.0 })
        );
    }

    #[test]
    #[ignore = "requires a GTK display; run under Xvfb"]
    fn gtk_drag_label_uses_terminal_overlay_coordinates() {
        gtk4::init().expect("GTK must initialize under Xvfb");
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        row.set_hexpand(true);
        row.set_vexpand(true);
        let floating = gtk4::Label::new(Some("dragged tab"));
        floating.set_halign(gtk4::Align::Start);
        floating.set_valign(gtk4::Align::Start);
        let overlay = gtk4::Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_child(Some(&row));
        overlay.add_overlay(&floating);

        // Reproduce the production layout with a visible SSH panel before the terminal overlay.
        let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        sidebar.set_size_request(180, -1);
        let body = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        body.append(&sidebar);
        body.append(&overlay);
        let window = gtk4::Window::new();
        window.set_default_size(600, 200);
        window.set_child(Some(&body));
        window.present();

        let start = (40.0, 10.0);
        let offset = (25.0, 0.0);
        wait_until("the fixture must include the sidebar offset", || {
            let Some(root_point) = pointer_in_window(&row, start, offset.0, offset.1) else {
                return false;
            };
            let Some(overlay_point) = pointer_in_widget(&row, &overlay, start, offset.0, offset.1)
            else {
                return false;
            };
            root_point.0 - overlay_point.0 >= 170.0
        });

        let root_point = pointer_in_window(&row, start, offset.0, offset.1).unwrap();
        let overlay_point = pointer_in_widget(&row, &overlay, start, offset.0, offset.1).unwrap();
        assert!(
            root_point.0 - overlay_point.0 >= 170.0,
            "the fixture must include the sidebar offset"
        );
        assert!(position_drag_label(
            &floating, &row, start, offset.0, offset.1
        ));
        assert_eq!(
            floating.margin_start(),
            (overlay_point.0 + 14.0).round() as i32
        );
        assert_eq!(
            floating.margin_top(),
            (overlay_point.1 + 12.0).round() as i32
        );
        assert_ne!(
            floating.margin_start(),
            (root_point.0 + 14.0).round() as i32,
            "window coordinates would add the sidebar width twice"
        );
        window.close();
    }

    /// The current tab is a selection, not an independent on/off toggle.
    #[test]
    #[ignore = "requires a GTK display; run under Xvfb"]
    fn gtk_current_tab_button_cannot_be_turned_off() {
        gtk4::init().expect("GTK must initialize under Xvfb");
        let selected = Rc::new(Cell::new(None));
        let button = gtk4::ToggleButton::with_label("Current");
        button.set_active(true);
        connect_tab_selection(&button, true, 2, 3, {
            let selected = Rc::clone(&selected);
            Rc::new(move |group, index| selected.set(Some((group, index))))
        });

        button.emit_clicked();
        assert!(button.is_active());
        assert_eq!(selected.get(), None);
    }

    /// The current session is a selection, not an independent on/off toggle.
    #[test]
    #[ignore = "requires a GTK display; run under Xvfb"]
    fn gtk_current_session_button_cannot_be_turned_off() {
        gtk4::init().expect("GTK must initialize on the test VM");
        crate::tabler_icons::init();
        let chrome = Chrome::new();
        let selected = Rc::new(Cell::new(None));
        let closed = Rc::new(Cell::new(None));
        chrome.set_sessions(
            &[7, 8],
            &[None, Some("Work".into())],
            7,
            SessionActions {
                select: {
                    let selected = Rc::clone(&selected);
                    Rc::new(move |id| selected.set(Some(id)))
                },
                new: Rc::new(|| {}),
                rename: Rc::new(|_, _| {}),
                refresh: Rc::new(|| {}),
                close: {
                    let closed = Rc::clone(&closed);
                    Rc::new(move |id| closed.set(Some(id)))
                },
            },
        );

        let current = chrome
            .sessions
            .first_child()
            .and_then(|button| button.downcast::<gtk4::ToggleButton>().ok())
            .expect("current session button");
        assert!(current.is_active());
        assert!(current.has_css_class("flat"));
        assert!(current.has_css_class("session-switch"));
        assert!(current.has_css_class("session-number"));
        let add = chrome
            .sessions
            .last_child()
            .and_then(|button| button.downcast::<gtk4::Button>().ok())
            .expect("new session button");
        assert!(add.has_css_class("flat"));
        let window = gtk4::Window::new();
        chrome.header.add_css_class("korterm-main-header");
        window.set_titlebar(Some(&chrome.header));
        window.set_default_size(900, 200);
        window.present();
        for own_colors in [false, true] {
            if own_colors {
                window.add_css_class("korterm-own-colors");
            }
            let until = std::time::Instant::now() + Duration::from_millis(200);
            while std::time::Instant::now() < until {
                while glib::MainContext::default().pending() {
                    glib::MainContext::default().iteration(false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let bounds = current.compute_bounds(&window).unwrap();
            for peer in [add.upcast_ref::<gtk4::Widget>(), chrome.find.upcast_ref()] {
                let other = peer.compute_bounds(&window).unwrap();
                assert!(
                    (bounds.height() - other.height()).abs() <= 1.0,
                    "session={bounds:?} peer={other:?}"
                );
                assert!(
                    (bounds.y() - other.y()).abs() <= 1.0,
                    "session={bounds:?} peer={other:?}"
                );
            }
        }
        window.close();
        current.emit_clicked();
        assert!(current.is_active());
        assert_eq!(selected.get(), None);

        let other = current
            .next_sibling()
            .and_then(|button| button.downcast::<gtk4::ToggleButton>().ok())
            .expect("other session button");
        assert!(!other.has_css_class("session-number"));
        other.emit_clicked();
        assert_eq!(selected.get(), Some(8));
        selected.set(None);
        let middle = other
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .filter_map(|controller| controller.downcast::<gtk4::GestureClick>().ok())
            .find(|gesture| gesture.button() == gdk::BUTTON_MIDDLE)
            .expect("session close gesture");
        assert_eq!(middle.propagation_phase(), gtk4::PropagationPhase::Capture);
        middle.emit_by_name::<()>("pressed", &[&1_i32, &0.0_f64, &0.0_f64]);
        assert_eq!(closed.get(), Some(8));
        assert_eq!(selected.get(), None);
    }

    #[test]
    fn session_button_shows_the_name_or_the_number() {
        assert_eq!(session_label(0, None), "1");
        assert_eq!(session_label(2, Some("build")), "build");
        assert_eq!(
            session_label(0, Some("a-very-long-session-name"))
                .chars()
                .count(),
            SESSION_LABEL_CHARS
        );
        assert_eq!(session_tooltip(1, Some("db")), "Session 2: db");
        assert_eq!(session_tooltip(1, None), "Session 2");
    }

    fn placement(x: f64, width: f64, accents: Vec<Option<String>>) -> RowPlacement {
        RowPlacement {
            session: 0,
            indices: vec![0, 1],
            boundaries: vec![(0, 1), (1, 2)],
            stacks: vec![None, None],
            counts: vec![1, 1],
            level: None,
            group: 0,
            focused: true,
            titles: vec!["a".into(), "b".into()],
            accents,
            playback: vec![None; 2],
            splits: vec![TabSplit::None; 2],
            active: 1,
            x,
            y: 4.0,
            width,
            height: tab_row_height(crate::settings::interface_scale_factor()) as f64,
        }
    }

    #[test]
    fn group_labels_show_member_count_without_changing_plain_tabs() {
        let title = "Build";
        assert_eq!(
            tab_label(4, title, Some(7), 3, TabSplit::None),
            ("5: Build (3)".into(), "Tab group: Build — 3 tabs".into())
        );
        assert_eq!(
            tab_label(4, title, None, 1, TabSplit::None),
            ("5: Build".into(), "Build".into())
        );
        assert_eq!(
            tab_label(
                0,
                title,
                None,
                1,
                TabSplit::Split {
                    current: 1,
                    total: 2,
                }
            ),
            ("1:1 Build".into(), "Build".into())
        );
        assert_eq!(
            tab_label(
                1,
                title,
                None,
                1,
                TabSplit::Zoomed {
                    current: 4,
                    total: 4,
                }
            ),
            ("2:4 Build".into(), "Build".into())
        );
        assert_eq!(title, "Build");
    }

    #[test]
    fn member_counts_change_the_row_signature() {
        let a = placement(0.0, 600.0, vec![]);
        let mut b = placement(0.0, 600.0, vec![]);
        b.counts = vec![3, 1];
        assert_ne!(rows_signature(&[a]), rows_signature(&[b]));
    }

    #[test]
    fn hit_uses_explicit_boundaries_instead_of_stack_representative() {
        // Stack (A, B) uses active B, but inserting C before it must precede A.
        let before = entry_hit((0, 0, None), 0, 1, (0, 2), 0.1);
        let after = entry_hit((0, 0, None), 0, 1, (0, 2), 0.9);
        assert_eq!(before.index, 1);
        assert_eq!(before.boundary, 0);
        assert!(!before.after);
        assert_eq!(after.index, 1);
        assert_eq!(after.boundary, 2);
        assert!(after.after);
        // Lower rows keep actual member boundaries, even with gaps in their indices.
        assert_eq!(entry_hit((0, 0, Some(7)), 0, 4, (4, 5), 0.1).boundary, 4);
        assert_eq!(entry_hit((0, 0, Some(7)), 0, 4, (4, 5), 0.9).boundary, 5);
    }

    #[test]
    fn hover_target_ignores_the_insertion_half() {
        let left = entry_hit((0, 0, None), 0, 1, (0, 2), 0.3);
        let right = entry_hit((0, 0, None), 0, 1, (0, 2), 0.7);
        assert!(left.center && right.center);
        assert_ne!(left.boundary, right.boundary);
        assert!(left.same_target(right));
        assert!(!left.same_target(Hit {
            key: (0, 0, Some(7)),
            ..right
        }));
        assert!(!left.same_target(Hit { visual: 1, ..right }));
        assert!(!left.same_target(Hit { index: 2, ..right }));
    }

    #[test]
    fn boundary_mapping_changes_the_row_signature() {
        let a = placement(0.0, 600.0, vec![]);
        let mut b = placement(0.0, 600.0, vec![]);
        b.boundaries = vec![(0, 2), (2, 3)];
        assert_ne!(rows_signature(&[a]), rows_signature(&[b]));
    }

    #[test]
    fn stack_center_has_reorder_edges() {
        assert!(!center_zone(24.0, 0.0, 100.0));
        assert!(center_zone(25.0, 0.0, 100.0));
        assert!(center_zone(74.0, 0.0, 100.0));
        assert!(!center_zone(75.0, 0.0, 100.0));
        assert!(!center_zone(0.0, 0.0, 0.0));
    }

    #[test]
    fn scrolling_stays_inside_content() {
        assert_eq!(clamp_scroll(-10.0, 800.0, 300.0), 0.0);
        assert_eq!(clamp_scroll(900.0, 800.0, 300.0), 500.0);
        assert_eq!(clamp_scroll(10.0, 100.0, 300.0), 0.0);
        assert!(edge_speed(1.0, 0.0, 200.0) < 0.0);
        assert!(edge_speed(199.0, 0.0, 200.0) > 0.0);
        assert_eq!(edge_speed(100.0, 0.0, 200.0), 0.0);
        assert_eq!(edge_speed(-1.0, 0.0, 200.0), 0.0);
    }

    #[test]
    fn real_indices_and_row_levels_change_signatures() {
        let a = placement(0.0, 600.0, vec![]);
        let mut b = placement(0.0, 600.0, vec![]);
        b.indices = vec![4, 7];
        assert_ne!(rows_signature(&[a]), rows_signature(&[b]));
        let a = placement(0.0, 600.0, vec![]);
        let mut b = placement(0.0, 600.0, vec![]);
        b.level = Some(9);
        assert_ne!(rows_geometry(&[a]), rows_geometry(&[b]));
    }

    #[test]
    fn moving_or_resizing_does_not_change_what_the_rows_show() {
        let accents = vec![None, Some("#bf616a".to_string())];
        let a = placement(0.0, 600.0, accents.clone());
        let b = placement(120.5, 480.0, accents.clone());
        assert_eq!(rows_signature(&[a]), rows_signature(&[b]));
        // The place has its own text, in whole pixels.
        assert_ne!(
            rows_geometry(&[placement(0.0, 600.0, accents.clone())]),
            rows_geometry(&[placement(120.0, 600.0, accents.clone())])
        );
        assert_eq!(
            rows_geometry(&[placement(0.2, 600.4, accents.clone())]),
            rows_geometry(&[placement(0.0, 600.0, accents)])
        );
    }

    #[test]
    fn a_new_stripe_colour_is_a_new_row() {
        let plain = placement(0.0, 600.0, vec![None, None]);
        let striped = placement(0.0, 600.0, vec![None, Some("#bf616a".into())]);
        assert_ne!(rows_signature(&[plain]), rows_signature(&[striped]));
    }

    #[test]
    fn stripes_are_drawn_per_colour() {
        assert!(valid_color("#88c0d0") && valid_color("#ABCDEF"));
        for bad in ["88c0d0", "#88c0d", "#88c0d0f", "#88c0dg", "red", ""] {
            assert!(!valid_color(bad), "{bad:?}");
        }
        assert_eq!(accent_class("#BF616A"), "accent-bf616a");
        let colors: BTreeSet<String> = ["#bf616a".to_string()].into();
        let css = accent_rules(&colors);
        assert!(css.contains(
            ".session-strip .linked.accent-bf616a > button { box-shadow: inset 0 -3px #bf616a; }"
        ));
        assert!(css.contains(
            ".linked.accent-bf616a > button:first-child { border-radius: 7px 0 0 7px; border-right-width: 0; }"
        ));
        assert!(css.contains(".linked.accent-bf616a.drop-before > button:first-child"));
        assert!(css.contains(".linked.accent-bf616a.drop-after > button:last-child"));
        assert!(css.contains("inset 0 -3px #bf616a"));
    }

    #[test]
    fn tab_rows_grow_with_interface_text_scale() {
        let scale = crate::settings::interface_scale_factor();
        assert_eq!(tab_row_height(1.0), 28.0_f32.max(24.0 * scale + 2.0) + 14.0);
        assert_eq!(tab_row_height(1.0), tab_row_height(2.0));
        assert!(lower_tab_row_height(1.0) < lower_tab_row_offset(1.0));
        assert_eq!(
            tab_rows_total_height(1.0, true),
            lower_tab_row_offset(1.0) + lower_tab_row_height(1.0)
        );
    }

    #[test]
    fn tab_height_is_the_row_without_the_space_around_the_tabs() {
        assert_eq!(tab_height() + 14.0, tab_row_height(0.0));
        assert!(tab_height() >= 28.0);
        assert!(STYLE.contains("padding: 3px 6px;"));
    }

    #[test]
    #[ignore = "requires GTK display"]
    fn gtk_playback_controls_follow_their_tab_and_update_in_place() {
        gtk4::init().unwrap();
        let chrome = Chrome::new();
        let invoked = Rc::new(Cell::new(None));
        let actions = TabActions {
            playback: {
                let invoked = Rc::clone(&invoked);
                Rc::new(move |group, id, action| invoked.set(Some((group, id, action))))
            },
            ..TabActions::inert()
        };
        let mut row = placement(0.0, 400.0, vec![None; 2]);
        row.playback[1] = Some(42);
        let group = row.group;
        chrome.set_rows(vec![row], actions);
        let status = korterm_core::ReplayStatus {
            position: Duration::ZERO,
            duration: Duration::from_secs(3),
            paused: false,
            finished: false,
            next_event: 0,
        };
        chrome.sync_playback_controls(|g, id| {
            assert_eq!((g, id), (group, 42));
            Some(status)
        });
        let pause = chrome.rows.borrow()[0].playback[0].pause.clone();
        let replay = chrome.rows.borrow()[0].playback[0].replay.clone();
        assert!(pause.is_sensitive());
        assert!(pause.tooltip_text().is_some());
        assert_eq!(
            pause.next_sibling().as_ref(),
            Some(replay.upcast_ref::<gtk4::Widget>())
        );
        pause.emit_clicked();
        assert_eq!(
            invoked.get(),
            Some((group, 42, crate::PlaybackKey::TogglePause))
        );
        chrome.sync_playback_controls(|_, _| {
            Some(korterm_core::ReplayStatus {
                paused: true,
                ..status
            })
        });
        let image = pause.child().and_downcast::<gtk4::Image>().unwrap();
        assert_eq!(
            image.icon_name().as_deref(),
            Some("korkit-tabler-player-play-symbolic")
        );
        chrome.sync_playback_controls(|_, _| {
            Some(korterm_core::ReplayStatus {
                finished: true,
                ..status
            })
        });
        assert!(!pause.is_sensitive());
        replay.emit_clicked();
        assert_eq!(
            invoked.get(),
            Some((group, 42, crate::PlaybackKey::Restart))
        );
    }

    #[test]
    #[ignore = "requires GTK display"]
    fn gtk_tab_zoom_button_preserves_tab_title_text_and_triggers_toggle() {
        gtk4::init().unwrap();
        let chrome = Chrome::new();
        let toggled = Rc::new(Cell::new(None));
        let actions = TabActions {
            toggle_zoom: {
                let toggled = Rc::clone(&toggled);
                Rc::new(move |group, index| toggled.set(Some((group, index))))
            },
            ..TabActions::inert()
        };
        let mut row = placement(0.0, 400.0, vec![None; 2]);
        row.titles[0] = "shell".to_string();
        row.splits[0] = TabSplit::Zoomed {
            current: 2,
            total: 3,
        };
        let group = row.group;
        chrome.set_rows(vec![row], actions);
        let row_widget = chrome.rows.borrow()[0].widget.clone();
        let tab = tab_list(&row_widget).unwrap().first_child().unwrap();
        let zoom_button = tab
            .first_child()
            .and_downcast::<gtk4::Button>()
            .expect("zoom button should precede the tab toggle button");
        assert!(zoom_button.has_css_class("tab-zoom"));
        assert!(zoom_button.has_css_class("zoomed"));
        let toggle = zoom_button
            .next_sibling()
            .and_downcast::<gtk4::ToggleButton>()
            .expect("tab toggle button should follow the zoom button");
        assert_eq!(toggle.label().as_deref(), Some("1:2 shell"));
        assert_eq!(tab_title_text(&row_widget, 0), "shell");
        zoom_button.emit_clicked();
        assert_eq!(toggled.get(), Some((group, 0)));
    }

    #[test]
    fn tab_colours_use_unified_neutral_palette_and_red_close_hover() {
        fn rule<'a>(css: &'a str, marker: &str) -> (&'a str, usize) {
            let start = css.find(marker).unwrap_or_else(|| panic!("{marker}"));
            let open = start + css[start..].find('{').unwrap();
            let end = open + css[open..].find('}').unwrap();
            (&css[open..end], end)
        }
        let (group, _) = rule(STYLE, ".session-strip .session-tab-group {");
        assert!(group.contains("background-color: #2e3440;"));
        assert!(group.contains("border: 1px solid #434c5e;"));
        assert!(
            !STYLE.contains(".session-strip button:hover:not(:checked):not(.close-action)"),
            "broad descendant hover rule would override unified inactive tab hover"
        );
        let (inactive_hover, _) = rule(
            STYLE,
            ".session-strip .session-tab-group:not(.tab-active):hover {",
        );
        assert!(inactive_hover.contains("background-color: #3c4454;"));
        let (inactive_hover_title, _) = rule(
            STYLE,
            ".session-strip .session-tab-group:not(.tab-active):hover > button.session-tab {",
        );
        assert!(inactive_hover_title.contains("background-color: transparent;"));
        let (active_surface, _) = rule(STYLE, ".session-strip .session-tab-group.tab-active {");
        assert!(active_surface.contains("background-color: #4c566a;"));
        assert!(active_surface.contains("border-color: #6e7b94;"));
        let (active_hover, _) = rule(
            STYLE,
            ".session-strip .session-tab-group.tab-active:hover {",
        );
        assert!(active_hover.contains("background-color: #556076;"));
        let (inner_reset, _) = rule(STYLE, ".session-strip .session-tab-group > button {");
        assert!(inner_reset.contains("background-color: transparent;"));
        assert!(inner_reset.contains("border: 0;"));
        let (title, _) = rule(
            STYLE,
            ".session-strip .session-tab-group > button.session-tab {",
        );
        assert!(title.contains("color: #fbfdfe;"));
        assert_eq!(
            STYLE
                .matches(".session-strip .session-tab-group > button.tab-zoom {")
                .count(),
            1
        );
        let (zoomed, _) = rule(
            STYLE,
            ".session-strip .session-tab-group > button.tab-zoom.zoomed,",
        );
        assert!(zoomed.contains("background-color: #fbfcd8;"));
        assert!(zoomed.contains("color: #fbfcd6;"));
        let (close_rest, _) = rule(
            STYLE,
            ".session-strip .session-tab-group > button.tab-close {",
        );
        assert!(close_rest.contains("color: #fbfdfb;"));
        let (_, inactive_hover_close_end) = rule(
            STYLE,
            ".session-strip .session-tab-group:not(.tab-active):hover > button.tab-close {",
        );
        let (_, active_close_end) = rule(
            STYLE,
            ".session-strip .session-tab-group.tab-active > button.tab-close {",
        );
        let (close_hover, close_hover_end) = rule(
            STYLE,
            ".session-strip .session-tab-group > button.close-action.tab-close:hover {",
        );
        assert!(close_hover.contains("background-color: #fbfdfa;"));
        assert!(close_hover.contains("color: #fbfdf8;"));
        // The close hover rule must come after both inactive-hover and active-tab close colour rules.
        assert!(inactive_hover_close_end < close_hover_end);
        assert!(active_close_end < close_hover_end);

        // Under a GTK dark theme with a blue selection accent, tabs must stay neutral (never blue).
        let gtk_dark = crate::chrome_theme::gtk_theme(
            &korterm_render::Theme::kornord_dark(),
            &crate::chrome_theme::GtkColors {
                background: Some(kor_theme::Rgb::new(0x43, 0x4c, 0x5e)),
                foreground: Some(kor_theme::Rgb::new(0xd8, 0xde, 0xe9)),
                selected: Some(kor_theme::Rgb::new(0x4c, 0x78, 0xa8)),
                ..crate::chrome_theme::GtkColors::default()
            },
        );
        let dark_css = crate::chrome_theme::recolor(STYLE, &gtk_dark);
        for marker in [
            ".session-strip button:checked {",
            ".session-strip .session-tab-group.tab-active {",
            ".session-strip .session-tab-group.tab-active:hover {",
        ] {
            let (block, _) = rule(&dark_css, marker);
            assert!(
                !block.contains("#4c78a8"),
                "{marker} leaked GTK selection blue: {block}"
            );
        }

        // Under a light GTK theme, the active tab surface adapts instead of staying hardcoded dark.
        let gtk_light = crate::chrome_theme::gtk_theme(
            &korterm_render::Theme::kornord_dark(),
            &crate::chrome_theme::GtkColors {
                background: Some(kor_theme::Rgb::new(0xf6, 0xf5, 0xf4)),
                foreground: Some(kor_theme::Rgb::new(0x2e, 0x34, 0x36)),
                selected: Some(kor_theme::Rgb::new(0x35, 0x84, 0xe4)),
                ..crate::chrome_theme::GtkColors::default()
            },
        );
        let light_css = crate::chrome_theme::recolor(STYLE, &gtk_light);
        let (light_active, _) = rule(&light_css, ".session-strip .session-tab-group.tab-active {");
        assert!(
            !light_active.contains("#4c566a") && !light_active.contains("#3584e4"),
            "light theme active tab must adapt neutrally: {light_active}"
        );
    }

    #[test]
    fn active_tab_and_session_have_separate_theme_tokens() {
        assert!(STYLE.contains(".session-strip button:checked"));
        assert!(STYLE.contains("button.session-current"));
        assert!(STYLE.contains("#fbfdff"));
        assert!(STYLE.contains("#fcfcfc"));
        assert!(STYLE.contains(".session-tab-group.tab-active"));
        assert!(STYLE.contains(".session-tab-group.tab-current:not(.tab-active)"));
        assert!(STYLE.contains(".session-tab-group > button.session-tab"));
        assert!(STYLE.contains(".session-tab-group > button.close-action.tab-close:hover"));
    }

    #[test]
    fn header_panel_toggle_rules_adapt_to_themes() {
        let rule = |css: &str, selector: &str| -> (String, usize) {
            let start = css.find(selector).expect("selector in CSS");
            let end = css[start..].find('}').expect("closing brace") + start + 1;
            (css[start..end].to_string(), start)
        };
        let (panel_open, panel_open_pos) = rule(
            STYLE,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton).header-panel-open {",
        );
        let (_, hover_pos) = rule(
            STYLE,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):hover {",
        );
        assert!(
            panel_open_pos < hover_pos,
            "hover must override open-panel highlight"
        );
        assert!(panel_open.contains("background-color: #434c5e;"));
        let gtk_open_selector = "headerbar.korterm-main-header button.header-panel-open {";
        let (gtk_open, _) = rule(STYLE, gtk_open_selector);
        assert!(gtk_open.contains("background-color: #fbfcde;"));

        let gtk_light = crate::chrome_theme::gtk_theme(
            &korterm_render::Theme::kornord_dark(),
            &crate::chrome_theme::GtkColors {
                background: Some(kor_theme::Rgb::new(0xf6, 0xf5, 0xf4)),
                foreground: Some(kor_theme::Rgb::new(0x2e, 0x34, 0x36)),
                selected: Some(kor_theme::Rgb::new(0x35, 0x84, 0xe4)),
                ..crate::chrome_theme::GtkColors::default()
            },
        );
        let light_css = crate::chrome_theme::recolor(STYLE, &gtk_light);
        let (light_open, _) = rule(
            &light_css,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton).header-panel-open {",
        );
        let (gtk_light_open, _) = rule(&light_css, gtk_open_selector);
        for open in [light_open, gtk_light_open] {
            assert!(
                !open.contains("#434c5e"),
                "light theme active panel toggle must recolor: {open}"
            );
        }
    }

    #[test]
    fn desktop_kornord_keeps_previous_active_tab_and_panel_shades() {
        use crate::chrome_theme::{gtk_theme, recolor, GtkColors};
        use kor_theme::Rgb;
        use korterm_render::Theme;

        let nord = Theme::kornord_dark();
        let gtk = gtk_theme(
            &nord,
            &GtkColors {
                background: Some(Rgb {
                    r: 0x43,
                    g: 0x4c,
                    b: 0x5e,
                }),
                foreground: Some(nord.foreground),
                selected: Some(nord.ansi[4]),
                ..GtkColors::default()
            },
        );
        let css = recolor(STYLE, &gtk);
        assert!(css.contains("button.header-panel-open {\n    background-image: none;\n    background-color: #556177;"));
        assert!(css.contains("window:not(.korterm-own-colors) .session-strip .session-tab-group.tab-active {\n    background-color: #5d6981;\n    border-color: #7b89a3;"));
        assert!(css.contains("window:not(.korterm-own-colors) .session-strip .session-tab-group.tab-active:hover {\n    background-color: #65728a;\n    border-color: #8695b0;"));
        assert!(recolor(STYLE, &nord).contains("window.korterm-own-colors .session-strip .session-tab-group.tab-active {\n    background-color: #556076;"));
    }

    #[test]
    fn header_button_accent_text_is_readable_and_labels_inherit_colour() {
        use kor_theme::Rgb;

        let block = |css: &str, marker: &str| -> String {
            let start = css.find(marker).expect("selector in CSS");
            let open = css[start..].find('{').expect("opening brace") + start;
            let end = css[open..].find('}').expect("closing brace") + open;
            css[open..end].to_string()
        };
        let color = |rule: &str| -> Rgb {
            let line = rule
                .lines()
                .find(|line| line.trim_start().starts_with("color:"))
                .expect("colour property");
            let hex = line
                .trim()
                .strip_prefix("color: #")
                .expect("hex colour")
                .split(';')
                .next()
                .expect("hex value");
            let value = u32::from_str_radix(hex, 16).expect("valid hex");
            Rgb {
                r: (value >> 16) as u8,
                g: (value >> 8) as u8,
                b: value as u8,
            }
        };

        let labels = block(
            STYLE,
            "window.korterm-own-colors headerbar.korterm-main-header label,",
        );
        assert!(labels.contains("color: inherit;"));
        let hover = block(
            STYLE,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):hover {",
        );
        let checked = block(
            STYLE,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):active,",
        );
        assert!(hover.contains("background-color: #81a1c1;"));
        assert!(hover.contains("color: #fbfce9;"));
        assert!(checked.contains("background-color: alpha(#81a1c1, 0.85);"));
        assert!(checked.contains("color: #fbfce8;"));

        let theme = korterm_render::Theme::solarized_dark();
        let recolored = crate::chrome_theme::recolor(STYLE, &theme);
        let hover = block(
            &recolored,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):hover {",
        );
        let checked = block(
            &recolored,
            "window.korterm-own-colors headerbar.korterm-main-header button:not(.titlebutton):active,",
        );
        let hover_fg = color(&hover);
        let checked_fg = color(&checked);
        let header_bg = theme.from_nord_neutral(Rgb {
            r: 0x2b,
            g: 0x31,
            b: 0x3c,
        });
        let blend = |fg: Rgb, bg: Rgb, alpha: f32| -> Rgb {
            let mix = |a: u8, b: u8| -> u8 {
                (f32::from(a) * alpha + f32::from(b) * (1.0 - alpha))
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            Rgb {
                r: mix(fg.r, bg.r),
                g: mix(fg.g, bg.g),
                b: mix(fg.b, bg.b),
            }
        };
        let checked_bg = blend(theme.ansi[4], header_bg, 0.85);
        assert!(
            korterm_render::contrast_ratio(hover_fg, theme.ansi[4]) >= 4.5,
            "Solarized Dark hover text: {:.2}",
            korterm_render::contrast_ratio(hover_fg, theme.ansi[4])
        );
        assert!(
            korterm_render::contrast_ratio(checked_fg, checked_bg) >= 4.5,
            "Solarized Dark checked text: {:.2}",
            korterm_render::contrast_ratio(checked_fg, checked_bg)
        );
    }
}
