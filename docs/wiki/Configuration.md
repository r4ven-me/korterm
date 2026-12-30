# Configuration

KorTerm uses **global configuration profiles**: each profile is a complete YAML settings file containing all terminal, appearance, session, behavior, plugin, and shortcut settings.

- The `Default` profile lives in `$XDG_CONFIG_HOME/korterm/config.yaml` (default `~/.config/korterm/config.yaml`).
- Named profiles live in `$XDG_CONFIG_HOME/korterm/profiles/<Name>.yaml`.
- `$XDG_CONFIG_HOME/korterm/active-profile` stores the profile chosen in **Preferences → Profiles → Profile at startup**. Switching the active profile does not change it; `--profile` overrides it for one launch.
- A missing `config.yaml` means defaults. Named profiles and explicit config files passed via `--profile` must exist.
- Unknown keys and invalid values are reported at startup; the defaults are used when loading `Default` without `--profile`.

## Example

```yaml
font:
  family: JetBrains Mono
  size: 13
theme: Dracula Dark
command: [bash, -l]
working-directory: /home/me/src
scrollback-lines: 20000
copy-on-select: clipboard
cursor-style: bar
cursor-style-blink: true
link-url: true
```

## Global profiles and CLI

- `korterm --profile Work` (or `--profile=Work`) loads `$XDG_CONFIG_HOME/korterm/profiles/Work.yaml`.
- `korterm --profile /path/to/file.yaml` (or `--profile=./custom.yaml`) loads an explicit configuration file path.
- Passing `--profile` launches an independent KorTerm instance (separate D-Bus application ID per profile target), so multiple profiles can run at the same time. Repeating the same `--profile` with `--toggle`, `--hidden`, or `--quit` controls that instance.
- Auxiliary files remain shared across all profiles: `themes/`, `hosts.yaml`, `quick-commands.yaml`, `ai.yaml`, `tab-sessions.yaml`, and recordings (`$XDG_DATA_HOME/korterm/recordings/`).
- Legacy configs containing `profiles:` and `default_profile:` are automatically migrated on load: the default profile folds into the loaded settings, and additional profiles are written to `profiles/<Name>.yaml` if not already present.

## Keys

### Font and text

| Key | Default | Meaning |
|---|---|---|
| `font.family`, `font.size` | `Hack Nerd Font Mono`, desktop size or `14` | Default font. Size is 4 to 72 points. The `.deb` installs Hack Nerd Font Mono. Without it, the system monospace font is used. |
| `font.line-spacing` | `0` | Extra pixels between rows (-10 to 40), split above and below the text. |
| `font.letter-spacing` | `0` | Extra pixels between characters (-5 to 20). |
| `padding` | `4` | Blank space around the text in logical pixels, 0 to 64. |
| `minimum-contrast` | theme value | Lowest contrast ratio (1 to 21) of text against its background. Unset uses the theme value: 4 for Kornord Light, 1 for the others. `1` turns the adjustment off. |
| `language` | `system` | Interface language after restart: `system` (Russian for a Russian locale, English otherwise), `en` or `ru`. |
| `interface-scale` | `100` | GTK interface text scale in percent, 75 to 200. App icon roles grow up to 20%. Some fixed-size controls do not scale. Preferences > Appearance. |

### Colours and themes

| Key | Default | Meaning |
|---|---|---|
| `theme` | `Kornord Dark` | Active colour scheme. Built-in or user theme name. |
| `adapt-extended-colors` | `false` | Match indexed colours 16 to 255 to the theme. |
| `interface-colors` | `terminal` | Source of colours for the tab strip, side panels and bars: `gtk` (the desktop GTK theme) or `terminal` (the active profile's theme). |
| `split-divider-color` | `#88c0d0` | Colour of the divider between panes. |
| `split-divider-width` | `4` | Divider width in pixels, 1 to 16. |

### Cursor

| Key | Default | Meaning |
|---|---|---|
| `cursor-style` | `block` | `block`, `bar` or `underline`. Programs may change it. Vim uses a bar in insert mode. This is the starting shape. |
| `cursor-style-blink` | `true` | Blink the cursor. |
| `cursor-blink-interval` | `700` | Half period of the blink in milliseconds, 100 to 2000. |
| `mouse-hide-while-typing` | `true` | Hide the pointer while typing. |

### Selection, clipboard and paste

| Key | Default | Meaning |
|---|---|---|
| `copy-on-select` | `off` | `off`, `clipboard` or `primary`. |
| `clipboard-trim-trailing-spaces` | `true` | Remove trailing spaces from each copied line. |
| `paste-confirm` | `false` | Show multi-line pastes in an Advanced Paste dialog first. The text can be edited there. |
| `paste-indent` | `keep` | Starting choice in that dialog: `keep`, `tabs-to-spaces` or `spaces-to-tabs`. |
| `paste-tab-width` | `4` | Columns per tab for `paste-indent` (1 to 16). |
| `paste-crlf-to-lf` | `true` | Starting choice in that dialog: convert CRLF and CR to LF. |
| `selection-word-chars` | common separators, including `@` | Characters that end a word for double-click. Editable in Preferences > Behavior. |

![Advanced Paste dialog](media/advanced-paste.jpeg)

### Tabs, scrollback and window

| Key | Default | Meaning |
|---|---|---|
| `command` | unset (`$SHELL`) | Program and its arguments for new local shells. |
| `working-directory` | unset (current directory) | Starting directory for new local tabs; must be an absolute path. |
| `scrollback-lines` | `10000` | Number of scrollback lines kept per pane, 0 to 100000. |
| `tab-title` | empty | Tab name template: `{title}`, `{cwd}`, `{cwd-name}`, `{user}`, `{host}`. Empty shows the shell's title. |
| `double-click-empty-tab-bar-new-tab` | `false` | Double-click empty tab-bar space to open a new tab in that group. |
| `hide-single-tab-bar` | `true` | Hide the tab bar when the current session has only one tab. The header new-tab button stays available. |
| `middle-click-tab-close` | `false` | Close a tab by middle-clicking its tab button. |
| `scrollbar` | `true` | Show a scrollbar in the pane under the pointer. Drag it to scroll the history. |
| `scroll-on-keystroke` | `true` | Typing jumps back to the live screen when it was scrolled up. |
| `pass-function-keys-to-terminal` | `false` | Ignore KorTerm shortcuts on `F1`–`F12` so function keys always reach terminal programs such as `mc` or `htop`. |
| `link-url` | `true` | Ctrl+click opens http and https links. |
| `confirm-close` | `true` | Confirm closing when more than one terminal session or an active SSH session is running. |
| `restore-tabs` | `false` | On startup, restore the sessions and tab groups of the previous run. Processes and output are not restored. |

### Plugins

| Key | Default | Meaning |
|---|---|---|
| `ssh-manager` | `false` | SSH hosts plugin. See [SSH hosts](Plugin-SSH-Hosts.md). |
| `ssh-manager-panel-visible` | `false` | Show the SSH hosts panel in new windows when the plugin is enabled. |
| `ssh-file-manager` | empty | Command that opens an `sftp://` address. Empty uses the system default. |
| `ssh-auto-group` | `false` | SSH connections open in tab groups named after their host groups. |
| `quick-commands` | `false` | Quick commands plugin. See [Quick commands](Plugin-Quick-Commands.md). |
| `quick-commands-bar-visible` | `false` | Show the quick commands bar in new windows. The header button and F2 list stay available. |
| `session-recording` | `false` | Session recording plugin. Turning it off ends every recording. See [Session recording](Plugin-Session-Recording.md). |
| `record-always` | `false` | Record every pane of every window from its start, while session recording is on. |
| `ai-assistant` | `false` | AI chat panel. See [AI assistant](Plugin-AI-Assistant.md). |
| `ai-assistant-panel-visible` | `false` | Show the AI assistant panel in new windows when the plugin is enabled. |

### Window and startup

| Key | Default | Meaning |
|---|---|---|
| `tray-icon` | `false` | Show a tray icon (StatusNotifier). |
| `tray-icon-style` | `color` | Tray icon appearance: `color`, `light` (for dark panels), or `dark` (for light panels). |
| `autostart` | `false` | Start KorTerm on login. Writes an XDG autostart entry. |
| `autostart-hidden` | `false` | Autostarted KorTerm stays hidden. Needs `tray-icon` and `autostart`. |

### Paste dialog and other notes

- The keys `window-inherit-working-directory` and `window-inherit-font-size` are accepted and
  checked, but have no effect yet.
- The keys of the removed quick terminal mode (`quick-terminal`, `quick-terminal-height`,
  `quick-terminal-animation-duration`) are ignored. The next save removes them from the file.
- Older configs had a top-level `colors:` block. On the first start, its colours go to
  "<theme> (migrated)" themes. The block is removed on the next save.

## Saving

Preferences applies and saves changes immediately to the active profile file (`config.yaml`, `profiles/<Name>.yaml`, or the explicit `--profile` path) and keeps the previous file as a `.bak` backup.

## Profiles and session settings in Preferences

- In **Preferences > Profiles**, switch between profiles in real time, create a new profile (blank or copied from the current settings), reset the active profile to defaults, or delete named profiles other than `Default`.
- In **Preferences > Behavior > Session**, set `command`, `working-directory`, and `scrollback-lines`.
- In **Preferences > Appearance**, choose `theme`, toggle `adapt-extended-colors`, and customize theme colours. See [Themes](Themes.md) for colour schemes. Plugin keys are listed on the [Plugins](Plugins.md) page.

![Profiles settings](media/preferences-profiles.jpeg)

![Appearance settings](media/preferences-appearance.jpeg)
