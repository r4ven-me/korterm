# Changelog

## Unreleased

## 0.9.27

- Limit Maximize / Restore and split numbering to panes within each tab: split tab groups remain visible, keep independent tab numbering, and no longer enable pane zoom by themselves.

- Translate `F1`–`F12` (including `Shift`/`Alt`/`Ctrl` modifiers), `Insert`, `Shift+Tab`, `KP_*` navigation keys, `Alt+<key>`, and `Ctrl+Space`/`[`/`\`/`]`/`^`/`_`/`Backspace` into xterm escape sequences so TUI programs such as `mc` and `htop` work properly.
- Remove the default `F1` shortcut from About Korvus Terminal, and add a `Pass F1–F12 to terminal` (`pass-function-keys-to-terminal`) toggle in Preferences → Shortcuts so KorTerm shortcuts on function keys never intercept TUI input.
- Separate navigation levels: `Ctrl+Shift+Arrow` moves between panes only within the active tab, `Alt+Shift+Arrow` moves between tab groups while preserving their selected tab and pane, and `Ctrl+Tab` / `Ctrl+Shift+Tab` cycle forward/backward within the active tab. Use `Ctrl+Alt+PageDown` / `Ctrl+Alt+PageUp` for next/previous session (workspace); tab navigation remains `Ctrl+PageDown` / `Ctrl+PageUp`. These new defaults avoid the Cinnamon workspace-arrow bindings; explicit user overrides remain unchanged. Normalize `ISO_Left_Tab` while leaving plain `Shift+Tab` available to TUI apps.
- Add Maximize / Restore terminal (`Ctrl+Shift+Z`, context menu item, and a left-side split/zoom toggle button on tabs with `<tab>:<split>` numbering such as `1:1` or `2:4` when splits are present and the tab bar is visible) that preserves zoom state across tab/session switches and split navigation without altering split layouts.
- Retry with the system Mesa EGL vendor when an X11 driver cannot create the desktop OpenGL 3.3 core context required by the terminal; preserve explicit EGL vendor overrides and prevent restart loops.
- Deliver plain `F6`, `F8`, and `F10` (with `Shift` too) to the terminal instead of letting GTK's built-in bindings take them for the pane divider (F6/F8) and the window's default widget (F10), so `mc` and `htop` receive all their keys and focus no longer jumps to a divider or the header `+` button.

## 0.9.26

- Fix the Quick Commands list staying on top of other windows after opening a command's context menu.
- Allow scrolling terminal output up and down while selecting text (by dragging past the top or bottom edge with auto-scroll, using the mouse wheel, Page Up/Down shortcuts, or Shift+Click to extend an active selection).
- Lower idle CPU usage by attaching the playback frame-clock tick only while a recording is playing, switching PTY and tray dispatch from polling to event-driven wakeups, scheduling cursor blink on its exact phase interval, and skipping redundant recording button/action updates.
- Speed up scrollback search when a pattern has no match by scanning the buffer once instead of twice.
- Answer OSC 4, 10, 11, and 12 terminal color queries with the active theme colors (respecting runtime OSC overrides) so TUI applications can detect light or dark themes.

## 0.9.25

- Return keyboard focus to the terminal after choosing Paste from its context menu, so Enter does not go to the search field.

- Tighten AI `run_command` card spacing inside assistant bubbles, check for already-completed tool results when stopping, remove the duplicate secrets-masked note below cards, mark and bound oversized `run_command` cards on display and persistence, isolate bidi overrides in ASCII command cards, and keep web tools blocked when continuing archived chats that captured terminal output.
- Render AI agent `run_command` requests as full command cards (with syntax highlighting and Copy/Insert/Run/Save actions) with their status line below, keeping the model's requested command and persisting cards backward-compatibly in conversation history across chat switches and restarts.
- Ask for confirmation when closing or quitting with an active SSH session even inside a single tab or pane (including quitting from the tray icon, surfacing a hidden window before showing the dialog, and closing an individual tab, pane, or session).
- Show the active highlight on header toggle buttons immediately at startup when panels (such as the Quick Commands bar or SSH hosts panel) are configured to be visible on launch.
- Clarify the single-line printable constraint for AI `run_command` in tool instructions and refusal messages (separate from terminal target availability), append `…` to truncated tool note previews, and widen the command confirmation overlay dynamically up to a capped width that fits the terminal window.
- Keep failed SSH tabs open across repeated Reconnect attempts instead of closing the tab on a subsequent connection failure.
- Protect scrollback history from `CSI 3 J` (`clear`, `tput clear`, and similar sequences) by default via `protect-scrollback` under Preferences > Behavior > Session, and add an explicit Clear scrollback action in the terminal context menu and customizable shortcuts (`Ctrl+Shift+K`).

## 0.9.24

- Show resize cursors when hovering or dragging split tab-group dividers, move tab bars synchronously while dragging, and keep splits within minimum bounds when dragging or equalizing dividers so they cannot cross or overlap tab bars.

## 0.9.23

- Size the Session recordings browser to fit its columns and rows on opening when screen space allows.
- Move the recording playback controls into each playback tab and keep the live terminal cursor out of read-only playback.
- Use the actual framebuffer dimensions to lay out and draw the terminal, so playback rows are not clipped at the bottom when the viewport changes.

## 0.9.22

- Add aligned column headers, explicit status labels (`recording…`, `exit 0`, `exit N`, `stopped`), and status/flags tooltips to the Session recordings browser.
- Fix playback output extending below the pane when a recording is taller than the current viewport (such as when opening the tab strip and playback bar), hide the blinking input cursor on read-only playback tabs, mark playback tabs with a play icon and accent stripe, and add a playback controls bar with Pause/Resume (`Space`) and Replay (`R`).

## 0.9.21

- Open quick-command group popovers above the bar instead of below it.

## 0.9.20

- Fix terminal text and cursor flickering while hovering over context menus and popovers by keeping `GtkGLArea` auto-render enabled and parenting the terminal context menu to the terminal column instead of the `GLArea`.

## 0.9.19

- Unify all built-in dark and light color themes around Kornord Dark contrast roles: keep light themes genuinely light (including Solarized Light's prompt plate), improve prompt/zsh readability across all eight built-in schemes, and enable minimum contrast on all light themes.
- Preserve dark-to-light polarity in extended 256-color palette adaptation on light themes so light text on colored prompt badges stays readable.
- Flush GL commands and schedule redraws after theme changes so the terminal canvas updates immediately without moving the pointer over it.
- Give each tab in the AI assistant settings dialog its own scrollable viewport so shorter tabs no longer scroll into empty space, and style `MenuButton` controls in owned-color modals so desktop GTK colors do not leak into light themes.
- Improve SSH panel hover feedback in Solarized and light themes using theme-recolored alpha highlights and stronger borders/rings, and fix invisible text on quick-commands dropdown buttons when a dark desktop GTK theme is active over a light KorTerm scheme.
- Fix a Wayland crash (`GtkIMContextWayland`) when switching color schemes or rebuilding Preferences and AI assistant settings pages by refreshing only the theme colors block on theme changes and clearing focus / disabling sensitivity while removing child widgets.

## 0.9.18

- Clean up public build targets in Makefile and update documentation.

## 0.9.17

- Fix the startup terminal resize jump when opening windows (including custom `initial-window-grid` sizes and HiDPI resize handling) by realizing the window before spawning the shell, seeding initial PTY dimensions and cell size, ignoring zero viewports in `fit_grid`, and deduplicating identical PTY resizes.
- Add the "Use native window frame" (`native-window-frame`) option in Preferences → Appearance for the main window and dialogs.

## 0.9.16

## 0.9.15

- Add an optional per-profile colored tray badge and show the profile name in the tray tooltip and menu.

- Restore the KorTerm icon in the desktop window list for windows launched with `--profile` on Wayland.

- Anchor the quick-command list to the bar or the bottom-left of the terminal column when the bar is hidden. By default, F2 now opens the command list and F3 toggles SSH hosts; custom shortcuts still take precedence.
- Restore resized assistant and SSH panel widths after restarting KorTerm, including when quitting immediately after resizing.

- Keep the assistant and SSH side panels at their last width when reopening them. Retain the assistant composer height across profile refreshes, and save SSH panel width changes even if the panel is hidden immediately.

## 0.9.14

- Keep the assistant panel at its current width when adding a terminal selection to an open chat.

## 0.9.13

- Add light and dark monochrome system tray icons in Preferences > System. The tray icon remains opt-in and full-color by default.
- Use the selected terminal color scheme for the interface by default (Kornord Dark on a fresh setup), and hide the tab bar when only one tab is open. Explicit settings still take precedence.
- Include the window header in the initial size calculation so it does not take rows away from the configured terminal grid.

## 0.9.12

- Remove the in-app show/hide shortcut. To show or hide KorTerm globally, bind `korterm --toggle` in your desktop settings.

- Keep the hosts and assistant panels, the quick-command bar, and the assistant input on the selected terminal color scheme's built-in palette in GTK interface-colors mode instead of system colors.

## 0.9.11

- Keep GTK window controls native in desktop-theme mode and improve the built-in palettes for stacked tabs, floating panels, search and preference controls.

## 0.9.10

- Make preference switches about 20% smaller while keeping a 28 px clickable height.

- Match the assistant target and model popups to the conversation menu, with readable target widths, wrapped long labels and scrolling for long lists.

- Keep one current assistant conversation per window across terminal tabs and panes, with explicit terminal target selection and in-flight actions pinned to their original session.

- Make Web search the master switch for search and page reading, retaining the separate web_fetch opt-in and the AI profile's SSH route.

- Preserve the web_fetch permission when saving and reopening AI assistant settings.

## 0.9.9

- Keep keyboard focus in the assistant profile editor when switching profiles instead of letting focus removal scroll the settings dialog to the bottom.

- Draw preferences switches with a continuous rounded border and show the profile settings path without text selection or keyboard focus.

## 0.9.8

- Preserve theme backgrounds and Nord colours while improving low-contrast panel surfaces and Kornord Light greens; refresh highlighted code when the interface theme changes.
- Keep pill switches in preferences, add accessible names to settings and plugin toggles, and give modal checkboxes a minimum 26 × 28 px target.
- Stabilize GTK layout and tab-action regression tests without removing their behavioural assertions.
- Make checked and hovered headerbar buttons, including the Home session button, readable on accents such as Solarized Dark, and draw preference switches slightly shorter without shrinking their click target.

## 0.9.7

- Indent SSH cards inside groups by an additional 10 px to make nesting clearer, retaining their right alignment.

- Apply empty-row double-click and middle-click tab preferences immediately; preserve subordinate tab insets beside either side panel, keep split previews below the tab row, and order terminal menu actions as New tab, stacked split, side-by-side split.

- Return keyboard focus to the matching active terminal after an assistant command is successfully confirmed and queued, so interactive commands can receive Enter without a mouse click.

- Polished session buttons and stacked tabs with a flat subordinate row, compact Tabler icons, visual shortcut numbering and non-overlapping geometry. Fixed switch sizing in preferences. New configurations use 8 px terminal padding; explicit existing settings are preserved.

- Aligned the assistant panel's lower block with the composer (chips as tall as its buttons, the first icon and Send flush with the composer's border) and removed its doubled margin. With the hosts or assistant panel open from startup, the tab strip and command bar now keep the same 6 px gap beside it as at the window's edges.

- Made the quick commands list 420 px wide by default and built its rows in the background while the interface is idle, so that its first opening no longer waits for them (about four times faster with 500 commands).

- Right-clicking a command in the all-quick-commands list keeps the list open underneath the context menu, preserving its search query and scroll position; actions that open a dialog close the list first so the dialog keeps focus.

- Improved Session recording configuration & encryption support: replaced opaque `invalid recording configuration` errors with exact causes and file paths, added Secret Service keyring support for encrypting recordings and crash repair alongside `KORTERM_RECORDINGS_PASSWORD`, and added encryption/keyring controls plus explicit legacy `encryption.password` migration/cleanup in Preferences → Plugins → Session recording.
- Added live shell syntax highlighting to the multiline Advanced Paste confirmation dialog.
- Made assistant command confirmation overlays editable with live shell highlighting and validation, and reported user-edited commands (with secrets masked) back to the assistant.
- Improved assistant command cards: expanded Details across the full card width, moved Save compactly to the top-right header row, and added a subtle warm orange tint to Run.
- Fixed GTK4/X11 lifecycle hazards when dismissing command confirmation overlays or hiding the AI assistant panel (deferred controller/overlay cleanup, hover-preview teardown, active-episode guard, and X11 error trapping).
- Used a neutral Nord surface for the header buttons of open plugin panels, with a matching shade in other themes.
- Kept the AI assistant side panel at a stable width when typing, wrapping long tokens, showing vertical scrollbars, attaching long fragments, or sending messages.

## 0.9.6

- Extended live shell syntax highlighting in command editors up to 128 KiB (highlighting the prefix beyond that limit and debouncing edits on huge buffers).
- Scaled Preferences, plugin settings, quick-command editor, confirmation, and Advanced Paste dialogs with effective zoom/DPI and content minimum width; expanded the quick-commands list in plugin settings to fill available height; and hid the bottom-right scrollbar junction square in code editors.
- Made the quick-command editor, plugin settings, command confirmation, and Advanced Paste dialogs non-modal so terminal selection and copying remain usable while editing, kept CSD shadows stable across focus changes to prevent unexpected resizing, and preserved fail-closed session binding with inline target-mismatch messages.

## 0.9.5

- Added keyboard shortcuts to focus tabs (`Alt+1`–`Alt+9`), sessions (`Ctrl+Alt+1`–`Ctrl+Alt+9`), and adjacent panes (`Ctrl+Alt+Arrow`), customizable in Preferences → Shortcuts.
- Upgraded quick-command confirmation (`Ask before sending`, for both Run and Paste) to a resizable, syntax-highlighted editable dialog bound to the originating terminal session, and bound Advanced Paste confirmation to the originating session identity.

## 0.9.4

- Deleting a quick-command group removes all its buttons from the bar while keeping the commands in the F3 list.
- Choose a startup profile separately from the active profile.
- Reorganize header bar controls: place terminal controls on the left (with a subtle pill track for sessions) and plugin controls on the right, and highlight open panel toggles.

- Quick commands can be removed from the bar without deleting them. Manage and restore them from the F3 list or plugin settings.
- Quick-command previews separate the name, shell text and click hint; the editor’s Copy button is easier to see.

## 0.9.3

- The new session button uses a terminal-with-plus icon to distinguish it from new tabs.
- Middle-clicking a session button closes that session instead of triggering the desktop title-bar action.
- Added an appearance setting to hide the tab bar when the current session has only one tab.

## 0.9.2

- The SSH hosts and AI assistant panels can be set to open in new windows.

- Tabs restore their local title when an SSH command started from a local shell ends.
- Made the About window more compact, refreshed its description, and added links to the project site and packages.
- Added optional initial window sizing in terminal columns and rows under Preferences → Appearance.

- Secondary windows (paste dialog, icon picker, saved conversations and prompt editor, About, password and progress prompts) clip their rounded bottom corners at the window border instead of inside the content margins.
- Each Preferences page scrolls on its own and keeps the tab row visible. The tab row scrolls when it is wider than the window.
- The pointer over the terminal tab rows is an arrow, not the text cursor.

## 0.9.1

- Updated repository links (`https://git.r4ven.me/apps/korterm`) across package metadata, About dialog, AppStream metadata, man page, and documentation.

## 0.9.0

- Seeded starter quick-command examples (`3` folders of common diagnostics + `3` standalone commands, localized for Russian/English) on first launch when `quick-commands.yaml` does not exist yet, without overwriting existing or user-cleared files.
- Unified secondary, settings, alert, and confirmation windows with rounded CSD styling (`14px` corners, themed header bars, and consistent action buttons), fixed the in-window command confirmation card layout for long wrapped/unwrapped commands, added edge/corner/grip manual resizing to the confirmation card, upgraded the quick-command editor with a rounded `shell` code block, live shell syntax highlighting, Copy button, and `Wrap lines` toggle, and fixed `Dracula Dark` button contrast in the AI panel.
- Fixed the `Connection ended` banner `Close tab` button failing to refresh the tab strip and hide the banner after closing an ended tab or pane, and synced the banner when switching focus between split panes and tab groups.
- Replaced partial per-tab profiles with **global configuration profiles**: each profile stores a complete `Settings` YAML file (`Default` in `config.yaml`, named profiles in `profiles/<Name>.yaml`, and active selection persisted in `active-profile`), while themes, SSH hosts, quick commands, AI configuration, tab sessions, and recordings remain shared.
- Added `--profile <NAME|PATH>` (`--profile Name`, `--profile=Name`, or a file path) to launch an independent per-profile KorTerm instance (with matching `--toggle`, `--hidden`, and `--quit` targeting that instance) and reflect the active profile name in the tray tooltip.
- Added real-time profile switching, creation (blank or copied from current settings), reset, and deletion in Preferences > Profiles; promoted `command`, `working-directory`, and `scrollback-lines` to top-level settings under Preferences > Behavior > Session, moved theme selection and color editing to Preferences > Appearance, removed the per-tab context-menu profile switcher, and preserved automatic startup migration for legacy `profiles:`/`default_profile:`/`colors:` configs.
- AI assistant HTTP connections now trust root CA certificates installed in the host system's native certificate store, and AI profiles gain an optional, default-off `ignore-tls-verify` setting in Connection preferences for self-signed endpoints.
- Fixed terminal tab styling so focused, unfocused, hover, pressed and close states use a unified neutral palette with crisp visual feedback and contrast across terminal and GTK themes.
- Added a configurable GTK interface text scale from 75% to 200% for high-DPI displays. App icons grow by up to 20% to preserve compact layouts.
- Improved stop-capture icon visibility, confirmation button depth and tab contrast. Tab rows expand with larger interface text.
- Improved active-tab text contrast, reduced the quick-command editor size, and kept the assistant capture control clear at larger interface scales.
- Added the missing assistant capture-stop icon to the embedded icon set.
- Removed all shell integration, startup injection, shell marks and shell-guarded execution.
  Shell arguments, environment and startup files now remain untouched.
- Added explicit selection/screen questions and bounded streaming PTY episodes with preview, editing, discard and explicit attachment.
  Limits: 64 KiB default, 4 MiB per episode, 8 MiB shared text reservations, 10-minute capture and 15-minute result retention.
  Alternate-screen intervals and unsupported redraws are marked as omissions. Hiding the assistant stops capture.
- Command cards show Copy, Insert, Run and Save alongside Details; removed Edit and the command editor.
  Insert sends immediately without confirmation or Enter. Run always confirms and appends one Enter.
  Separate Insert/Run permissions default to off; transfers bind text to one session and reject controls/invisible Unicode.
- Restored the separate default-off agent Run command toggle beside Web search.
  Each `run_command` request requires confirmation and captures bounded new PTY output produced after confirmation (with auto-settle and manual Send now / Skip output controls) without shell hooks; exit status remains unknown, heuristic secret masking runs before truncation, and web tools stay disabled once terminal output enters a request.
  Replaced the plain modal command confirmation dialog with a minimal in-window overlay featuring live background blur, fade/scale animation, shell syntax highlighting, unwrapped horizontal scrolling by default, and a Wrap lines toggle.
  Neither action installs hooks, launches an auxiliary shell or automatically uploads prior scrollback.
- Removed last-command/failure actions and implicit tail fallback. Requests above 1 MiB are refused; chats with attachments cannot use web search.
- Preserved old AI profiles and historical attachments. Obsolete execution permissions cannot enable text transfer.
  The first configuration rewrite preserves a private original backup; invalid configurations are not overwritten with defaults.
- Retained the earlier removal of `ai-install-ssh-hook` and `ai-failure-popup` from `config.yaml`.
  Delete those obsolete keys manually. Previously installed remote files are not deleted automatically.
- Added the default-off agent `web_fetch` tool. The model picks a URL; KorTerm downloads the page and
  returns up to 16 KiB of text. Public HTTP(S) only, every address checked at each redirect, connection
  pinned to the checked addresses, no scripts, cookies or credentials, 30-second network timeout.
- Added the separate `provider_web_search` tool: OpenAI Responses, OpenAI Chat, Anthropic, Gemini,
  OpenRouter and AnyModel wire formats, selected by the profile's new `search-adapter` key in `ai.yaml`
  or picked automatically for known hosts. Only the query is sent, through the profile's key and SSH route.
- With a profile SSH route, `web_fetch` resolves page names on the SSH host with `getent ahosts` and never
  locally; a failed lookup has no direct fallback.
- Updated `serde_json` to 1.0.157 and `hickory-resolver` to 0.26 (RUSTSEC-2026-0649, 0650, 0514 and
  the `hickory-proto` advisories). Dropped reqwest's `hickory-dns` feature, which pinned the old resolver.
- Provider search uses the Gemini native API path, refuses domain filters for OpenRouter, and no longer
  accepts DNS addresses from an SSH lookup that did not exit with status 0.
- The host dialog can be resized and scrolls its fields on small screens.
- `korterm --version` and `korterm --help` work without a display. A crash inside KorTerm now
  prints one line to standard error instead of ending silently.
- Fixed a GTK 4.14 crash when keyboard input dismissed an open hover tooltip.
- Added the `korterm(1)` manual page and AppStream metadata to installs and packages.

## 0.3.35

- Added an opt-in installer of SSH shell hooks for failed-command hints in direct SSH tabs (removed in 0.9.0).
- Fixed an abort when closing hover previews re-entered their hide handler. Added regression checks for assistant and quick-command previews.
- Aligned dialog-menu actions to the left at full width. Saved conversations now use a wider menu with compact single-line rows.
- Removed the nested hover highlight inside the assistant conversation and profile pickers, keeping one background across the label and arrow.
- Refresh the assistant profile picker after returning from settings. Additions, renames and deletions appear without restarting; active requests keep their original profile until completion.
- Made AI conversation links bold, underlined and theme-aware high-contrast, including visited links.
- Made saved conversation titles readable by placing actions below each title and binding. The current-conversation menu now uses its own compact height.
- Restored hover descriptions for AI panel actions and command previews for top-level quick commands, using the existing popup fallback instead of relying only on native GTK tooltips.
- Replaced the AI panel, command card and settings warning icons with bundled Tabler icons.
- Clarified that AnyModel provider search ignores domain filters and result limits; disabled those fields in Provider mode. The shell-input warning now follows the interface theme.
- Added an opt-in agent mode to the AI assistant: a `web_search` tool (SearXNG, Brave, Tavily, the OpenRouter `web` plugin or the AnyModel `web_search` server tool) and a `run_command` tool that runs commands in the bound pane. Both are off by default and switch on from two highlighted buttons on the chat panel or from the new Agent settings tab. Each command asks for confirmation unless the allow list covers it; the deny list is checked first. Settings: round limit, domain allow/block lists, command timeout and output limit. The search API key lives in Secret Service.
- Made the instructions field in the Assistant settings tab shorter.
- Run buttons on older command cards now follow the "Enable Run for AI command cards" setting when the main window becomes active again. Removed the "AI suggestions are not guarantees" line from the cards. The "Skip shell input check" warning is now a highlighted banner with an icon. The chat scrollbar uses the thin style of the terminal scrollbar.

- Styled the AI assistant as an inset, rounded panel matching the SSH hosts panel and quick-command bar, using the existing theme recoloring system. Added a rounded composer, compact accessible attachment actions, and an explicit empty-conversation state.
- Bounded plugin settings windows to the current monitor, enabled resizing, and kept Close outside a scrollable content area. Split AI settings into Connection, Privacy & shortcut, and Selection prompts tabs; wrapped long labels and disabled API-only fields for the offline mock provider.
- Fixed settings-widget ownership cycles so switching profiles releases old forms and prompt editors. Added disposal and small-desktop geometry regressions; checked panel appearance on Cinnamon in Kornord-light and Kornord-dark.

## 0.3.34

- Fixed a startup crash during GTK snapshotting with the Kornord-light desktop theme on Linux Mint 22 / GTK 4.14. Terminal-column background CSS is now updated from idle using a fully loaded replacement provider, never by reloading an installed provider inside GLArea rendering.
- Added an opt-in real-desktop startup regression. The 0.3.33 smoke test used an isolated profile and missed this theme-dependent crash; Adwaita did not reproduce it.
- Validation: 649 workspace tests and 31 isolated Xvfb GTK tests passed; formatting, workspace all-target Clippy and release/package builds passed. The exact binary extracted from the 0.3.34 Debian package opened a PID-verified visible window twice on the affected Cinnamon desktop with the existing Kornord-light theme and settings, surviving until the expected 12-second timeout; the explicit startup regression passed against that payload. Independent correctness and security reviews found no blockers. No theme or user configuration changes were required.

## 0.3.33

- Stabilized AI structured command suggestions with strict bounded parsing and separate, untrusted purpose/risk assessments. Production cards are now **copy-only**: Insert and Run are disabled, including callbacks, because OSC 133 B redraws do not prove shell edit-buffer emptiness. Guarded experimental core APIs remain, but are not production-enabled terminal actions. This supersedes earlier insertion/execution availability notes below.
- Replaced AI HTTP transport with asynchronous, cancellable reqwest and strict bounded SSE handling. Successful streams require a complete `[DONE]`; provider errors, truncated streams and error/unsupported `finish_reason` values surface as failures.
- Bound v2 credentials to profile ID, provider kind, endpoint and configured SSH route in Secret Service and memory. **Keys from 0.3.32 or earlier must be re-entered**: legacy profile-only entries are deliberately not read. Endpoint or route changes no longer reuse the old key.
- Invalidated cancelled key/proxy preparation with request generations. The next explicit Send after an interrupted or failed attempt replaces that attempt and partial answer rather than duplicating its user turn; there is no automatic retry. Focus-follow keeps independent pane chats while active requests stay bound to their originating pane and conversation.
- Matched history save limits to load limits: 64 MiB compressed and 256 MiB JSON. Oversized saves fail before atomic replacement, preserving the previous readable history file. History remains compressed, not encrypted.
- Removed the unsafe heuristic row-badge prototype. Local Errors search remains available for manual review.
- Documented existing local Bash/Zsh/Fish shell marks and login-only launch support, including Bash startup-file emulation rather than true login-shell semantics. Remote SSH integration and nested tmux remain unsupported.
- Added practical AI setup, privacy, key migration and limitations documentation. Provider bounds are 1 MiB text / 4096 events / 4096 deltas / 16 MiB wire data; UI processing thresholds are 32 events / 64 KiB with possible one-event overshoot. Errors omit provider response bodies. Settings HTTP cancellation closes promptly, while SSH startup may still take up to its existing 10-second timeout.
- Final reported release-candidate gates passed: format check; workspace locked/no-fail-fast tests (649 passed, 31 ignored), then all 31 ignored tests individually under local Xvfb (**680 unique tests** total); workspace all-target Clippy with warnings denied; release build; and locked `cargo about generate` with fail-config checking. Both independent final reviewers found no blockers and prior findings were resolved. Release artifact SHA256: `cdecb3164a816ff5e8809883800f6ce6db1c483da518aa835a986162cd906929`.
- Real Cinnamon VM `:0` validation: 28 of 29 relevant ignored tests passed initially; unrelated `quick_bar::tests::gtk_first_list_open_and_drag_grab_release_preserve_rows` failed at line 3587 (old list callback could not close a new group drag), then passed an identical retry. This is an explicit flake, not an unconditional green VM run. Two screenshot tests passed locally under Xvfb, not on the VM; 10 additional focus/layout tests passed.
- An isolated production-app VM smoke reached the offline mock answer and “Response complete”; the bounded 12-second timeout was expected and no app remained running. No new real OpenRouter request or live Secret Service test was performed, and no credentials were touched. The copy-only release candidate is verified within these limits, not all optional backlog; no package publication or push has occurred.

## 0.3.32

- AI command cards now show separate purpose and risk assessments supplied by the model, explicitly marked as untrusted. Structured suggestions use a bounded, strict JSON format; malformed or incomplete blocks remain inert text. Copy, guarded insertion and confirmed execution use only the exact command field and the application-supplied target environment.

## 0.3.31

- Added the first vertical slice of the optional AI assistant plugin: a resizable right-hand chat panel bound to one terminal pane, explicit selection and visible-area attachments, selection prompts, streaming responses, cancellation, and offline mock testing. Nothing is sent until the user presses Send, and the assistant cannot write commands to the PTY.
- Added OpenAI-compatible profiles with API keys stored in Secret Service (or only in memory when it is unavailable), connection checks, and ready-made OpenAI and OpenRouter presets. Profiles can route API traffic through a managed SOCKS5h tunnel using an existing KorTerm SSH host and its ProxyJump/key settings. The assistant remains disabled by default.
- AI conversations now follow the focused terminal pane without mixing live drafts, attachments or SSH tunnels between panes. Each pane can hold multiple switchable conversations, automatically titled from their first request and saved to the private zstd history. The saved-conversation menu can search locally across titles, environment snapshots and message text, and can delete all archived snapshots after confirmation without closing live conversations. Requests include trusted local/SSH environment metadata; remote cwd stays explicitly unknown until shell integration can provide it.
- Model-specific `<run_command>` pseudo-tools are rendered only as inert command suggestions and are never executed. The system prompt explicitly tells providers that KorTerm chat has no tools or command permissions.
- Added conservative prompt-ready primitives and an **Insert without running** action on model command cards. It is available only for an unchanged token-checked empty local Bash prompt and unchanged pane/environment; core rechecks prompt and input/output generations on the PTY thread, rejects control bytes, and never appends Enter. The user must review the inserted text and press Enter manually.
- The AI status line now distinguishes request preparation, SSH proxy connection, waiting for the first response, streaming, cancellation, completion and failure. Controls are disabled while the API key or proxy is being prepared, preventing a duplicate Send during asynchronous setup.
- The AI history search dialog has an Errors button that lists lines that look like errors (error, failed, panic, traceback, and similar) in the bound pane. The search is local, only lists candidates, and nothing is attached or sent until the user picks an excerpt.
- Added a versioned, private and atomically written zstd history format as the storage foundation for persistent named conversations.
- Internal: the GTK tab-row test now clicks a non-selected tab, because the selected tab ignores clicks by design. All clippy warnings are fixed, and `cargo fmt` is applied. No change in behaviour.
- Investigated Codex CLI 0.171.0 integration. Its JSONL transport works, but built-in shell and file tools cannot be verifiably disabled, so Codex is not exposed as a restricted chat provider.

## 0.3.30

- The buttons of the title bar, the window buttons, the session numbers and the close and new-tab buttons of the tab strip are one size now: a 28 px square. Before, the bar's buttons were wide (44 px) and the strip's narrow, and the window buttons of the GTK theme had a third size. It applies in both `interface-colors` modes.

## 0.3.29

- With `interface-colors: terminal` on a light GTK theme (Fedora KDE with Adwaita), the selected tab had dark text on a dark background and the window buttons (minimize, maximize, close) were invisible on the dark title bar. The selected tab now has its own background and text colours from the terminal theme, and the window buttons take the title bar's text colour.

## 0.3.28

- When an SSH connection drops, a bar with **Reconnect** and **Close tab** appears over the terminal. Typing no longer closes the ended pane: a key pressed at the moment the connection dropped used to close the tab. Enter reconnects and Escape closes the pane.

## 0.3.27

- Icons draw correctly on GTK 4.22 (Ubuntu 26.04). GTK recolours symbolic SVGs by filling them and ignores strokes, so the Tabler icons showed as solid squares or empty shapes. `scripts/update-tabler-icons.py` now turns every stroke into a filled outline with Inkscape and drops the 24×24 background rectangle. The same applies to the arrows of drop-down lists.

## 0.3.26

- A smaller gap between the open SSH panel and the tab strip and command bar: 6 px, the same as the margin at the window's right edge. Without the panel the bars keep their 6 px margin on the left.
- The project moved from GitHub to git.r4ven.me: the About dialog, the package metadata and the README point to the new address, and the GitHub Actions workflows are removed.

## 0.3.25

- A narrower gap between the SSH panel and the terminal: the handle is 4 px wide (was 8 px).

## 0.3.24

- The handle between the SSH panel and the terminal is a thin visible line again, cut short at the top and bottom to where the panel's corners begin. It turns accent-coloured under the pointer.
- The terminal scrollbar stays highlighted for the whole drag, even when the pointer leaves it, and the hand cursor stays too.
- The scrollbar of the SSH panel shows a hand cursor.

## 0.3.23

- The handle between the SSH panel and the terminal is an empty gap in the terminal's background, without the dark line of the GTK theme. A soft accent bar shows under the pointer.

## 0.3.22

- The SSH host panel is a rounded floating panel like the tab strip and the command bar. Its corners and margin show the terminal's background.
- Menus, popovers, dialogs and the settings windows have slightly rounded corners (10 px; menu items 6 px).

## 0.3.21

- The tab strip floats 4 px below the title bar (was 2 px) and the command bar 4 px above the window's edge (was 6 px): the same distance on both sides.

## 0.3.20

- The command bar is a rounded floating bar like the tab strip. Its corners and the margin around it show the terminal's background.

## 0.3.19

- Fix: dark bands showed under the tab rows and at the top right edge when a tab used a light theme. The frame is now cleared in the background of the focused tab, not of the default profile.

## 0.3.18

- Fix: the strip below the last terminal line (what is left when the height is not a whole number of lines) showed the colour of the default profile. After a switch to a light theme in one tab it was dark. Each pane now fills its whole area with its own background.
- Kornord Light: the ANSI colours are fitted to the Nord hues again (red, green, yellow, blue, purple, cyan), each darkened only as far as needed for a contrast of 4.6 to 5.2 on the background. Before, purple was magenta and red and green were darker than they had to be. ANSI black is Nord's Snow Storm `#d8dee9`.

## 0.3.17

- The terminal text now uses the whole width of a pane. The scrollbar no longer keeps a column of its own on the right: it floats over the edge and shows only while the pointer is over the pane.

## 0.3.16

- Fix: in the all-commands list a hovered or selected command had dark text, and the preview window showed dark text on a dark surface. The list rows and the preview now set their own colours.

## 0.3.15

- The all-commands list: a single click selects a command, a double click sends it to the input. Enter still sends the selected command.

## 0.3.14

- One look for all parts of the window. The title bar, the SSH panel, the tab strip and the command bar now use the same surface colour and the same thin separator line.
- Cards, command chips, header buttons and the find bar share one raised surface, one outline colour (brighter on hover) and one corner radius.
- The command bar: the list button, groups and commands are one chip style, without the bright outlines. A group differs only by its bold name and chevron.
- The command bar has the same side padding as the SSH panel.

## 0.3.13

- Fix: the menu of a command in an open group or in the all-commands list. A click elsewhere closes only the menu; the next click closes the group or the list, which keep working. Before, the group could ignore every click after the menu.
- Fix: choosing an action of that menu (Edit, Set icon, Duplicate, Move, Delete, Add) closes the group or the list first. Before, a closed dialog left them open and not reacting to clicks, so only Esc worked.
- A right click on a row of the all-commands list no longer closes the list.
- The command preview closes on a right click too.

## 0.3.12

- Fix: after a right click on a command in an open group, the first click elsewhere closed the command menu, but the second click did not close the group. The menu now hangs from the command button inside the group, so the group keeps its grab.

## 0.3.11

- Fix: the command preview flickered inside an open group and in the all-commands list. The native tooltip opened under the pointer and took it from the button. The preview is now its own window beside the button and never takes the pointer.

## 0.3.10

- Fix: moving the pointer between commands of an open group made the preview flicker. A command button and its label both had a tooltip; now only the button has one.

## 0.3.9

- The tab strip and the quick commands bar are a step darker, so that text on them is no longer washed out with GTK colours.

## 0.3.8

- Fix: with `interface-colors = gtk` (the default) the title bar and its buttons are drawn by the GTK theme again, so they match other GTK windows. The own colours and button style apply only with `interface-colors = terminal`.

## 0.3.7

- The buttons of the title bar have a fixed size (26 px), rounded corners and a margin on every side, so they no longer touch each other or the top edge.

## 0.3.6

- Fix: the buttons of the title bar (new tab, splits, hosts, quick commands, recording) touched each other since 0.3.3. They have a margin and rounded corners again.

## 0.3.5

- Smaller binary: the release build strips the symbols and uses link-time optimisation (`[profile.release]`). The program file is 11 MB instead of 16 MB.

## 0.3.4

- Kornord Light: the contrast adjustment keeps the hue and the saturation of a colour (the colours were dull), and it leaves coloured segments alone: only text on the terminal's own background is adjusted, and box, block and powerline glyphs keep their colours. The fade of a prompt is no longer grey. ANSI black is a deeper blue-gray, so a prompt segment on "black" stands out from the background. The ratio is 4.
- A text colour set through `minimum-contrast` follows the same rules.

## 0.3.3

- Kornord Light: text with too little contrast against its background is darkened until it reads well. `bat` with the Nord theme draws exact light-gray RGB text that vanished on the light background. The new `minimum-contrast` setting (1 to 21, also in a profile and in a theme file) sets the ratio: Kornord Light has 4, the other themes 1 (off).
- The title bar of the main window takes the colours of the interface, so a light theme has a light title bar (the GTK theme drew it dark).

## 0.3.2

- README: install from pkgs.r4ven.me (apt, dnf and pacman repositories).

## 0.3.1

- Releases also contain an `.rpm` (Fedora) and an Arch `.pkg.tar.zst` package, built from the same binary.

## 0.3.0

- The default font is Hack Nerd Font Mono (v3.5.1 of Nerd Fonts; MIT, with the Bitstream Vera licence, texts in the package). The `.deb` installs its four styles. A font set in `config.yaml` stays as it is. The size still follows the desktop's monospace font setting.
- Fix: the terminal area was empty on a clean Ubuntu: the font library chose a monospace font that is not installed (FreeMono) and found no other. KorTerm now asks fontconfig for a font when the first lookup finds none.
- Fix: the `.deb` depends on `librsvg2-common` (the SVG loader GTK needs for the button icons, missing on a minimal system) and on a DejaVu font package.
- Security: `libz-sys` 1.1.29 to 1.1.33 (RUSTSEC-2026-0418) and `tokio` 1.53.2 to 1.54.1 (RUSTSEC-2026-0386).
- The `.deb` ships the licence notices of every bundled Rust crate (`THIRD_PARTY_NOTICES.txt`, generated by cargo-about at build time) and of the C code built in (`bundled-c-notices.txt`: zstd, SQLite).
- GitHub Actions: CI (format, clippy, tests, `cargo audit`) on every push and pull request. A `v*` tag builds the `.deb`, writes `SHA256SUMS` and publishes a GitHub release.
- Signed apt repository at deb.r4ven.me (the repository `r4ven-me/deb`); the README explains how to connect it.
- `SECURITY.md` explains how to report a vulnerability.

## 0.2.8

- Kornord Light: ANSI black is a light gray (`#d8dee9`), a little darker than the background, not the background itself. A prompt segment drawn on "black" (for example `user@host` in Powerlevel10k) shows as a plate, and its text stays readable.

## 0.2.7

- The question dialogs (exit, close a window, delete) are readable in the Kornord-light GTK theme. The theme gave them a dark background with dark text; KorTerm now sets the background and text colour of these dialogs from the interface colours.

## 0.2.6

- Kornord Light: ANSI black is the background colour again (0.2.5 made it dark). Prompts such as Powerlevel10k use "black" as the background of their segments, so a dark black hid the text on them. 0.2.5 is withdrawn.

## 0.2.4

- The themes are called Kornord Dark and Kornord Light (not KorNord), as in the Kornord project. The names `Nord`, `KorNord Dark` and `KorNord Light` still work in `config.yaml`.

## 0.2.3

- More space between the tabs and the new tab button on the tab strip.

## 0.2.2

- The buttons of the tab strip (tabs, close, new tab) have a thin outline, so they stay visible and apart in themes whose buttons are flat. The outline follows the interface colours.

## 0.2.1

- The version is set once, in `[workspace.package]` of `Cargo.toml`, and every crate uses it. The About dialog showed the version of the UI crate (0.1.0) instead of the program's; it now shows 0.2.1.

- Added `interface-colors` (Preferences → Interface colours): the tab strip, the SSH panel, the quick commands bar and the find bar take their colours from the GTK theme of the desktop (`gtk`, the new default) or from the theme of the default profile (`terminal`, as in the previous build). They follow a change of the GTK theme, light or dark, while the program runs. The terminal's own colour scheme is separate in both modes.

- Fixed the new tab button on the tab strip: with a light GTK theme it had a dark icon on the dark strip and could not be seen.

- Added light themes: KorNord Light (the Kornord-light GTK colours, with Nord hues dark enough to read), Solarized Light, Dracula Light (the Alucard palette) and Gruvbox Light. In the light themes ANSI black is the background colour and bright white the darkest, as in the published Gruvbox Light and Alucard palettes.

- The tab strip, the SSH panel, the quick commands bar, the find bar and the scrollbar now take their colours from the theme of the default profile instead of fixed Nord values. KorNord Dark looks as before; a theme with another background and foreground recolours them. A change of theme in Preferences recolours open windows at once.

- The built-in Nord theme is now called KorNord Dark (same colours, still the default). The old name `Nord` still works in `config.yaml`, for the top-level `theme` and for profiles, until you save another theme; a user theme that is called `Nord` takes precedence over the old name.

- Fixed the tab close button: in a light GTK theme (for example Kornord-light) its × icon was dark on the dark tab strip and could not be seen. The strip's tab buttons now set their own light foreground.

- Every plugin is now off by default (SSH hosts and Quick commands were on). An existing `config.yaml` keeps what it says; a missing key means off. Turn a plugin on in Preferences → Plugins.

- The product name is KorTerm in window titles, menus, dialogs, the tray and the desktop entry; the About dialog keeps Korvus Terminal.

- Up/Down now selects visible SSH hosts from the search field or host cards. Enter connects to the selected host, and the panel scrolls to keep it visible. Collapsed groups are skipped; direct-address connections remain available.

- Up/Down now selects results in the all-commands search while keeping the search field focused. Enter activates the selected result, and the list scrolls to keep that result visible.

- Quick-command groups and SSH groups support custom icons, with a default folder and icon reset. Quick-group deletion asks for confirmation and preserves its commands. Full group and command names appear in hover tooltips.
- The ordinary mouse wheel scrolls the quick-command bar horizontally; group menus scroll vertically. The all-commands list reuses indexed rows and prepares its layout before opening instead of rebuilding every command on each open or search.

- Recording storage and settings are now independent of korec. KorTerm uses its own index under `korterm/recordings` and the `KORTERM_RECORDINGS_DATA_DIR` / `KORTERM_RECORDINGS_PASSWORD` variables. Existing shared files stay untouched and are not imported automatically.
- New recordings preserve colours and text attributes in the initial screen snapshot. Older plain-text snapshots remain readable but cannot recover discarded colours.

- Session recording no longer spawns `korec`: KorTerm writes and reads korecord's own on-disk format itself (`korterm-record/src/format/`: archive, zstd+AES-GCM packing, the SQLite index, `config.json`), checked against the real korecord package. `korec repair`'s crash recovery runs natively too (`repair_orphaned_sessions`), once per process. Added a recordings browser (*Session recordings…* in the record button's menu): lists sessions, views a session's output (asking for its password if encrypted), deletes one. The `korec-path` setting is gone (recordings have no external binary to point at); an old config file that still has it keeps loading. KorTerm's own recordings have no `"txt"` transcript member, so `korec cat`/`grep` wait on them; its browser reads the recording directly instead.
- Added moving groups and hosts in the SSH panel: "Move up"/"Move down" on a group's menu, and dragging a host card directly onto another host's card to join its group (if different) and take the position right next to it, reordering the matching block of `~/.ssh/config`
- Fixed an ssh connection's tab closing before its error could be read: a failed connection (a non-zero exit of the tab's first pane) now stays open with the error text on screen; any key, or the usual close, dismisses it, and the tab's title says "connection ended (exit N)"
- Added groups to quick commands: a group gets its own button on the bar (a dashed border) that opens a popover of the commands kept in it; "Move to group…" on a command's menu, "New group…" on the bar's, and on a group's own menu: rename, move left/right, delete (its commands keep their own buttons, ungrouped). Kept in `quick-commands.yaml`; an older file without groups still loads
- Fixed the popover list of quick commands reading as one run-on block until the pointer hovered a row: added a row separator and more room between a command's name and its text
- Recordings keep the last output and the exit code when KorTerm quits: it waits, up to 5 seconds, until every recording has been written out to korec
- Added the session recording plugin: a record button in the header that records the tab with its panes, the session or everything, each pane to its own korecord recording through `korec ingest`; panes opened in a recorded tab or session are recorded from their start, the screen as it was is the first frame of a recording begun midway, and the exit code is kept; *Record everything, always* in the plugin's settings (`session-recording`, `record-always`, `korec-path`, key `record-tab`)
- Fixed a group's title and host count in the SSH hosts panel turning the system theme's generic grey as soon as the window lost focus, unreadable against some group colours: the theme's `label:backdrop` rule matched the title label directly and beat the colour the group's own box only passed down to it
- Added the quick commands plugin: a thin bar of buttons under the terminal, as in XShell, kept in `quick-commands.yaml` and shown in every window at once; the first button lists every command with a search; a command (or a whole script) ending with a line break runs, one without is only typed; right-click to run, type without Enter, add, edit, duplicate, move and delete; switched and configured in Preferences → Plugins (`quick-commands`, keys `toggle-quick-bar` and `quick-commands-list`)
- Added `quick-commands-list` (F3) to open the quick commands' searchable list on its own, whether or not the bar is shown
- Fixed the terminal's cursor blinking erratically while that list was open: it never set `popup_open`, the flag the terminal's own context menu already uses to hold the cursor steady while a popup has the window's attention
- Fixed that list not closing on a second press of its key or on Escape: once its search field has the keyboard, key presses may never reach the window's own shortcut handling at all, and a plain Escape is read by the search field itself (clearing it) rather than passed on; the list now closes on both, caught directly on itself before its search field can answer either key first
- Fixed the tab row blinking out for a frame while the window or the panel divider is dragged: it was being moved from inside GTK's own layout pass, before it had an allocation of its own
- Added the SSH hosts plugin: a side panel of bordered host cards in colour-coded, collapsible groups, built from `~/.ssh/config` (the source of truth, edited in place and kept in sync with the file); right-click menus, host and group dialogs, add/edit/duplicate/move/delete with confirmation, drag and drop onto groups, quick connect for typed addresses, group colours in `hosts.yaml`
- Added "Open SFTP in file manager" to a host's menu (the system's default for `sftp://` links, else its default file manager such as Nemo, or the program set in the plugin's settings), a gear with the plugin's own settings for every plugin, F2 for the host list and F1 for About (function keys can now be bound alone; Backspace turns a binding off)
- Tabs from the SSH panel connect by the host's name, so its whole `~/.ssh/config` block applies, and show the remote shell's title like any ssh tab; group titles share one colour; the tab strip is taller and the stripe of an ssh tab follows the tab's outline without a gap at the close button
- Added saved passwords for SSH hosts: the system keyring (Secret Service) when there is one, a private `secrets.yaml` as plain text when there is not (after a warning); typed once when ssh asks for it
- Fixed the tab rows flickering while the window or the panel is resized, titled ssh tabs `user@host` instead of the ssh config alias, and marked them with a stripe in the group's colour
- Gave the SSH panel its own Nord background and made group titles readable on every colour
- The SSH hosts panel is 300 px wide by default and its width can be changed by dragging the divider (remembered)
- Added a Plugins page to Preferences; the SSH hosts plugin is switched there (`ssh-manager`)
- Fixed `--hidden` sometimes showing a window with no tray icon at login: the tray now tolerates a watcher that is not on the bus yet, and `--hidden` waits briefly for it
- Fixed block characters leaving gaps, tab characters drawn as boxes, and the scrollbar covering text
- Fixed middle-click paste going to the focused pane; Advanced Paste now uses the terminal font; double-click splits `key=value` (an existing `selection-word-chars` keeps its value)
- Added swap-pane items to the context menu, tab bar scrolling, tab names that apply on click-away, and the ssh host in tab titles
- Added terminal session core on alacritty_terminal
- Added OpenGL renderer with glyph atlas
- Added GTK4 window with keyboard input and bracketed paste
- Added Tilix-style header bar and session strip
- Added YAML config for font family, size and colors
- Added scrollback: mouse wheel and Shift+PageUp/PageDown
- Added Nord as the default theme, with built-in Solarized Dark, Dracula, Gruvbox Dark and user themes in YAML
- Added profiles: command, working directory, scrollback, font and theme per profile
- Accepted config keys for selection, copy, cursor, clipboard and split colors; selection API in session core
- Added mouse selection with copy-on-select, double-click word selection, select-all, copy and paste, and a right-click menu
- Added bar and underline cursors with optional blinking, and Ctrl+click to open http and https links
- Added single-instance `korterm --toggle`, which shows or hides the primary window
- Added Makefile (build, check, install, uninstall), desktop entry, icon and README
- Added tray icon (StatusNotifier) with Show, Hide, Preferences, About and Quit; closing the window hides it while the icon is shown
- Added flicker-free `--hidden` startup, live tray enable/disable and confirmation before exiting multiple sessions
- Pre-rasterize printable ASCII and Cyrillic glyphs so the first typed characters render without a warm-up pause
- Ctrl+A–Z terminal input now follows physical letter keys and works independently of the active keyboard layout
- Added separate header buttons for side-by-side and stacked splits; repeated presses split the active pane
- Preferences always exposes an explicit `Default` profile and closes after a successful Save
- Made forwarded `--toggle` detection independent of GTK's window ordering and option forwarding details
- Added autostart on login (`autostart`) and hidden autostart (`autostart-hidden`, needs the tray icon)
- Selection is the theme's frost blue (ANSI cyan, #88c0d0 in Nord) with dark text; `colors.selection-background` and `colors.selection-foreground` override it
- Default font and size come from the desktop monospace setting (Cinnamon or GNOME schema), with a fallback
- Desktop entry uses an absolute Exec and TryExec so launchers and the menu find the binary
- Glyph padding around the grid, active header buttons (actions come later)
- Font sizes are points (96 dpi), and the glyph atlas resets when full instead of dropping glyphs
- Glyph coverage gamma for sharper text, and padding rounded to whole pixels
- Font zoom: Ctrl+plus, Ctrl+minus, Ctrl+0 and Ctrl+wheel change the font size
- Tabs: Ctrl+Shift+T opens, Ctrl+Shift+W closes, Ctrl+PageUp/PageDown switch; the + button opens a tab
- Programs see real cell sizes in pixels (TIOCGWINSZ)
- Split panes side by side (Ctrl+Shift+E) or stacked (Ctrl+Shift+O), close a pane (Ctrl+Shift+X), drag dividers with the mouse
- Drag tabs to reorder them; double-click a tab to rename it (Enter applies, Escape cancels)
- Preferences window (right-click, Preferences…): font, theme, colours and behaviour apply live; Save writes config.yaml and keeps the old file as config.yaml.bak
- Glyphs rasterized by FreeType with light hinting, for sharper text
- Config is written through a temporary file, following symlinks; the previous file is kept as config.yaml.bak
- Middle click pastes the primary selection
- Glyphs use the font's native hinting, as the reference terminal does
- Shade characters (░ ▒ ▓) are drawn as flat tints, not the font's dot pattern
- Powerline arrows are drawn as triangles to the cell edges, so segments meet without seams
- Settings: padding around the text (px), scroll to the bottom when typing, terminal bell (none or audible)
- Preferences: Profiles page (add, remove, default profile, command, directory, font, theme, scrollback) and a Shortcuts page
- Keyboard shortcuts are configurable: the Shortcuts page records new keys, and the shortcuts: config section overrides any action
- Hinting and antialiasing follow fontconfig for the chosen font, as Alacritty does (full hinting when fontconfig says nothing)
- Find in the scrollback (Ctrl+Shift+F, or the search button): highlights matches, Enter and Shift+Enter or the arrows move between them, Ctrl+G and Ctrl+Shift+G work from the terminal, with optional case matching and regular expressions; Escape closes the bar
- Header menu with Preferences, About and Quit, the same entries as the tray menu
- Restoring a minimized window from the tray icon works; a tray click used to hide it instead
- New window (header button or Ctrl+Shift+N): each window has its own tabs and starts from this window's settings; closing one window leaves the others open, and the last one quits
- Settings changed in Preferences apply to every open window
- Divider between panes: width (`split-divider-width`) and colour (`split-divider-color`) in Preferences → Behaviour; the pointer turns into a resize arrow over it
- Preferences window: pages scroll and the window can be resized
- Rounded corners on the session strip, its tabs and the find bar
- `korterm --toggle` and the tray icon hide every shown window, or show the first window opened; repeated presses alternate reliably with several windows
- `korterm --quit` closes every window and session of the running instance
- Shortcuts and Ctrl+letter use the Latin key of the same hardware key (keymap lookup), so Ctrl+D and the other shortcuts work in any keyboard layout
- Toggle requests within 300 ms of each other count as one, so a key press that reaches KorTerm and the desktop shortcut together does not show the window again
- Font spacing: `font.line-spacing` and `font.letter-spacing` (pixels at 1x) in Preferences → Font and in the config
- New application icon: a terminal window with a raven, installed as a 512 px PNG in the hicolor theme (the SVG icon is gone)
- Renamed to Korvus Terminal in window titles, menus, dialogs, the tray, the desktop entry and the About dialog (the binary, app id and config paths stay korterm)
- About dialog shows the raven icon, r4ven.me and the GitHub source, GPL-3.0, author Ivan Cherniy
- Tray icon from the window-and-prompt design, installed as me.r4ven.KorTerm-tray in every size
- Scrollbar in the pane under the pointer, on by default (`scrollbar: false` or Preferences → Behaviour turns it off); drag the thumb to scroll
- Scrollbar uses Nord colours (nord1 track, nord3 thumb) with rounded ends
- The cursor stays steady while the window is not active
- Divider colour is the same frost blue as the selection (`#88c0d0`); a double click on a divider centres it
- About window: smaller logo and tighter spacing
- Characters missing from the font (such as ⚡ ✗ ☠ ❤) come from an installed fallback font chosen by fontconfig
- Typing shows the cursor at once; pending output is drained every 4 ms instead of 16 ms
- Colour emoji: 😀 🚀 ✅ ⚡ and the other emoji-presentation characters are drawn in colour from an installed colour font, through a separate RGBA atlas
- A double click on blank space no longer highlights an empty cell
- `KORTERM_TRACE=1` writes key-to-frame and output-to-frame times to stderr, for measuring input latency
- Cursor blink is slower by default (700 ms per phase) and its speed is a setting, `cursor-blink-interval`, also in Preferences → Behaviour; the cursor blinks only when the window is active
- The mouse pointer is a hand over a scrollbar and a closed hand while dragging it
- Zoom (Ctrl+plus, Ctrl+minus, Ctrl+wheel, Ctrl+0) changes only the focused pane; new panes and tabs start at the default size
- Dragging the scrollbar thumb moves it with the pointer from where it was grabbed; a press on the track first moves the thumb under the pointer
- The scrollbar fades in and out over about 0.2 s when the pointer enters or leaves a pane, and brightens while the pointer is over it
- Scrollbar style: a thin dim thumb in every pane with history; hovering a pane shows the full track, and hovering the thumb widens and darkens it
- Scrollbar appears while the pointer moves over a pane, without moving focus, and fades out after about 1.2 s of stillness (as the GTK overlay scrollbars in Tilix); it fades in quickly and out slowly, and sits a few pixels inside the pane so it does not merge with the divider
- A press on the scrollbar track at the very top or bottom no longer makes the thumb jump when the pointer comes back to it
- The stacked split button shows a stacked-panes icon that mirrors the side-by-side one
- Drag a tab onto the left, right, top or bottom edge of a pane of the visible tab to split it in there; the whole dragged tab moves into the split, and the middle of a pane does nothing
- Tab names have a minimum width shared with the rename field, so renaming no longer moves the close button under the pointer; a double click on a tab's label could close that tab, and the last one closed the window
- Tab names come from the `tab-title` template (default `{title}`): `{cwd}`, `{cwd-name}`, `{user}` and `{host}` can be mixed with text; the directory is read from the shell every half second. Editable in Preferences → Behaviour
- The tab name field takes keyboard focus after a double click; before, the first keys went to the shell
- Fixed a hang: clicking the terminal while a tab name was being edited could loop forever in GTK at 100% CPU; the name is now applied or cancelled after the click has been handled
- Placeholder hints in Preferences are darker, so an empty field is not mistaken for a value; the tab-name field is empty by default and shows {title} as its hint
- Advanced Paste (`paste-confirm`, off by default): a multi-line paste opens a dialog where the text can be edited, indentation converted (keep, tabs to spaces or spaces to tabs, with `paste-tab-width`) and CRLF/CR changed to LF; the paste still goes through bracketed paste, so vim takes a block as it is
- The cursor follows the shape a program asks for (vim's bar in insert mode, block in normal mode); `cursor-style` is the starting shape for new panes
- Ctrl+Enter pastes from the Advanced Paste dialog
- `korterm --toggle` on a shown window that is not focused brings it to the front and focuses it; the next press hides it
- The application icon in the menu and the window title is the raven terminal logo at every size (the old prompt icon remains only in the tray)
- The raven icon is cropped to its content and sharpened at small sizes, so it reads better in the title bar
- Search matches are highlighted in fixed Nord colours: nord13 for matches, nord12 for the current one
- Search highlights follow the theme: matches use its ANSI yellow, the current match its ANSI bright red (in Nord: nord13 and nord11)
- The current search match is orange, mixed from the theme's ANSI red and yellow (in Nord, close to nord12)
- Profiles: edit the colours of a profile's theme in Preferences → Profiles (text, background, cursor, selection, search, scrollbar, dividers and the 16 ANSI colours); export and import themes as YAML. Themes can set the accent colours in their files
- The right-click menu has a Profile submenu that changes the active tab's colours to another profile; new tabs use the default profile, and a tab keeps its profile when settings are applied
- The right-click menu lists the profiles as flat entries (no submenu, which hid the entries below it), and Preferences… opens from it again
- The Preferences footer keeps the status text and Save on one line
- Dragging a tab shows a floating name next to the pointer and an insertion marker in the strip
- Tab groups as in Xshell: each group is an area of the window with its own tab row; dragging a tab to an edge of the terminal area starts a new area beside it, and a tab dropped on another group's row moves there; a press in an area focuses that group; the application menu's "Merge all tab groups" joins them
- Dragging a tab shows its name next to the pointer, an insertion marker in its row, and the edge a new group would start at
- Each tab row has a + at its right end (new tab in that group); pressing the empty part of a row focuses its group; a gap separates the rows from the shell output
- Sessions: numbered buttons in the header (1, 2, +); a new session is a clean terminal over the whole window, and each keeps its own tab groups
- Closing a tab with several panes asks first, when confirm-close is on
- The bar under a group's tab row shows only when there is more than one group; a press in a group's area focuses it
- Tab rows and their bars are overlay children, so the terminal area keeps its presses
- The line between two tab groups is dragged to resize them
- A tab dropped on an edge of a group now takes the part of that group the drop hint showed; the source group is removed after the new one is placed
- The terminal's context menu has Split side by side, Split one above another, and New tab
- Only the active tab of the focused group is highlighted; the bar under the focused group's row is gone
- The terminal's context menu shows an icon for each action; the menu is a popover of buttons, since GTK's menus do not draw item icons
- The top few pixels of a group's tab row split the group at its top edge, so a tab dropped there can go above it
- The tab rows and session buttons are rebuilt only when their content changes, and a resize that keeps the same size does nothing, which stops the window flickering when the context menu opens and closes
- The terminal cursor stays steady while the context menu is open, and restarts its blink phase when the window becomes active again
- The mouse wheel scrolls the pane under the pointer, focused or not; focus does not move
- A press in a pane takes the focus to its group and to that pane, even when the pane is in another group
- --toggle, the tray and autostart act on the primary window only; other windows stay open
- Colour schemes are chosen per profile in Preferences; the Theme tab and the top-level colors block are gone. Old colors are moved into "<theme> (migrated)" themes on the first start
- Preferences → Profiles → Save as new theme copies the shown colours under a new name
- A window shown by --toggle comes to the desktop the user is on, rather than taking the user to the desktop it was hidden on
