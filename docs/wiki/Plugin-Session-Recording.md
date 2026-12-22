# Session recording

Session recording is a plugin, off by default. It records terminal output.

Turn it on in Preferences > Plugins, or set `session-recording: true` in `config.yaml`.
Turning it off ends every recording.

KorTerm records terminal output, not keystrokes.

## Record button

The record button in the header has three switches:

- **Record this tab** (with its panes)
- **Record this session**
- **Record everything** (every pane of every window)

The button turns red while the focused pane is recorded.

Each pane has its own recording. Recordings are filed under the SSH host the pane connects to.
Local panes use `korterm`. Panes opened inside a recorded tab or session record from their start.

## Always record

*Record everything, always* (`record-always`) is in the plugin's gear, with a key for the tab switch.
It records every pane of every window from its start, while session recording is on.

## Viewing and deleting

Choose *Session recordings...* in the record button's menu. The window lists recordings with their size
and status. From there you can view a recording's own output and delete it.

## Storage

- Recordings use [korecord](https://git.r4ven.me/ivan/korecord)-compatible archives with KorTerm's own index.
- KorTerm reads and writes them itself. `korec` does not need to be installed.
- Recordings and their index live in `~/.local/share/korterm/recordings/`.
- Recording settings live in `~/.config/korterm/recordings/config.json`.
- Both paths follow XDG rules.
- `KORTERM_RECORDINGS_DATA_DIR` overrides the recording directory.
- Old korec files are not listed, moved, repaired or deleted automatically.

## Encryption

Turn encryption on or off and save the recording password in **Preferences > Plugins > Session recording** (the password is kept in the system's Secret Service keyring and shared with encrypted playback and crash repair), or set `KORTERM_RECORDINGS_PASSWORD` in the environment to override it.

- KorTerm refuses plaintext `encryption.password` values in `~/.config/korterm/recordings/config.json` and fails closed instead of recording. If an older config file still contains `encryption.password`, open **Preferences > Plugins > Session recording** to move it to the system keyring or remove it from `config.json`.
- KorTerm does not read `KORECORD_*` variables.
- Encryption protects the finished archive. It does not protect the plaintext intermediate file used during recording.
- A crash, write error or queue overflow can leave that intermediate file behind.
- Backups and sync tools can copy the intermediate file before it is encrypted.
- File permissions do not encrypt the contents.

## Secrets in recordings

Recordings keep every secret that appears in output. This includes tokens, command arguments and file contents.
A password usually stays out of a recording only when the program does not echo it or print it.
Protect or exclude the recording directory as needed.
