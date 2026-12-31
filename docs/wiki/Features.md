# Features

## Rendering

- **GPU rendering.** Glyphs come from a glyph atlas. OpenGL 3.3 draws them in one call per frame.
  Fonts are picked by family name through fontconfig.
- **Rounded window.** 12-pixel corners in normal mode, square corners when maximized or fullscreen.
  On X11, transparent corners need a compositing window manager.
- **Cursor.** Block, bar or underline, with optional blinking.
- **Font zoom.** Ctrl+plus, Ctrl+minus, Ctrl+0 and Ctrl+wheel change the font size.

## Profiles

Each profile is a complete configuration file (`Default` in `config.yaml`, named profiles in `profiles/<Name>.yaml`, or an explicit file passed via `--profile`).
Switch or create profiles live in Preferences > Profiles, or start separate concurrent instances with `korterm --profile <NAME|PATH>`. See [Configuration](Configuration.md).

![Profiles settings](media/preferences-profiles.jpeg)

## Tabs

| Action | Shortcut |
|---|---|
| New tab | Ctrl+Shift+T |
| Close tab | Ctrl+Shift+W |
| Next or previous tab | Ctrl+PageDown, Ctrl+PageUp |

- Drag a tab to reorder it.
- Double-click a tab to rename it. Enter applies the name, Escape cancels it.
- The window title follows the active local pane's working directory. Home appears as `~`.
  Switching tabs or panes updates the title without changing tab names.
- SSH and playback keep their session title when a local directory would be wrong.

![Sessions and windows demo](media/sessions_windows.gif)

## Split panes

| Action | Shortcut |
|---|---|
| Split side by side | Ctrl+Shift+E |
| Split stacked | Ctrl+Shift+O |
| Close focused pane | Ctrl+Shift+X |
| Focus pane within tab | Ctrl+Shift+Up/Down/Left/Right |
| Focus tab group | Alt+Shift+Up/Down/Left/Right |
| Next pane within tab | Ctrl+Tab |
| Previous pane within tab | Ctrl+Shift+Tab |
| Next session (workspace) | Ctrl+Alt+Page Down |
| Previous session (workspace) | Ctrl+Alt+Page Up |
| Maximize or restore terminal | Ctrl+Shift+Z (or left tab icon when tab bar is visible; shows `tab:split` number) |

- Both split directions have header buttons.
- A repeated split divides the focused pane and focuses the new one.
- Drag a divider with the mouse. Each pane is sized to its area.

![Three split panes in one tab](media/split-panes.jpeg)

![Tabs, groups, and splits demo](media/panes_tabs_groups.gif)

## Selection and clipboard

- Drag to select. Double-click selects a word. Select All is in the menu.
- Ctrl+Shift+C copies. Ctrl+Shift+V pastes.
- `copy-on-select` copies to the clipboard or the primary selection.
- Paste uses bracketed paste when the program asks for it.
- Right-click shows Copy, Paste and Select All.
- Enable `paste-confirm` to review and edit multi-line pastes in the Advanced Paste dialog before sending.

![Advanced Paste dialog](media/advanced-paste.jpeg)

## Scrollback and find

- Mouse wheel, or Shift+PageUp and Shift+PageDown, scrolls the history.
  Typing returns to the live screen.
- Ctrl+Shift+F opens a search bar. It searches the scrollback and highlights every match.
  Enter and Shift+Enter move between matches. Ctrl+G and Ctrl+Shift+G do the same from the terminal.
- The `Aa` switch makes the search case-sensitive. The `.*` switch uses a regular expression.

![Scrollback search demo](media/search.gif)

## Links

Ctrl+click opens `http` and `https` URLs. KorTerm never opens other schemes.

## Preferences

Right-click the window and choose Preferences.

- **System**: language, session restore, tray icon and autostart.
- **Profiles**: switch active global profiles in real time, create new ones, reset or delete.
- **Appearance**: themes, colours, fonts and visual settings.
- **Behavior**: session command, working directory, scrollback length and terminal interactions.
- **Plugins** and **Shortcuts** have their own pages.

Changes apply and save immediately to the active profile file (keeping a `.bak` backup), except the language, which applies after restart.

![Appearance settings](media/preferences-appearance.jpeg)

## Toggle and quit

- `korterm --toggle` shows or hides the primary window. Bind it to a key in your desktop settings.
  On X11, a shown window comes to the current desktop. On Wayland, the compositor decides.
- `korterm --quit` closes every window and session of the running instance without asking.

## Tray icon and autostart

- `tray-icon: true` adds a StatusNotifier icon. Click toggles the windows.
  The menu has Show, Hide, Preferences, About and Quit.
  With a tray icon, closing a window hides it instead of quitting.
- `autostart: true` writes an XDG autostart entry on Save.
- `autostart-hidden: true` starts hidden. It needs `tray-icon` and `autostart`.
  Without a tray watcher, the window stays visible.

## Known limits

- Some keyboard shortcuts were not checked on every desktop. If a shortcut does not reach the terminal,
  use the mouse controls: tab strip, split button and right-click menu.
- A function key bound to a KorTerm shortcut does not reach programs in the terminal until you unbind it or enable **Pass F1–F12 to terminal** in Preferences → Shortcuts. `F1`–`F12` (with modifiers), keypad (`KP_*`) keys, `Insert`, `Shift+Tab`, `Alt+<key>`, and `Ctrl+Space/[/\/]/^/_/BackSpace` are forwarded using xterm sequences for TUI apps such as `mc` and `htop`.
