# AI privacy and upgrade

## Local files

AI files live in `$XDG_CONFIG_HOME/korterm/` (default `~/.config/korterm/`):

- `ai.yaml`: profiles without secrets, the active profile, panel and input size,
  command permissions, capture and attachment limits, and retention.
- `ai.yaml.pre-universal.bak`: private copy of the original configuration, kept before the first schema rewrite.
- `ai-prompts.yaml`: editable library of selection prompts.
- `ai-history.json.zst`: conversation history with a version. It is written privately and atomically (`0600`).

## History is compressed, not encrypted

- Load and save enforce limits of **64 MiB compressed** and **256 MiB JSON**.
- A save that is too big fails before it replaces the old history file.
- To remove attachment text from history, turn off **Store terminal attachment text in conversation history**
  in the plugin settings. Names and ordinary message text stay.
- Your own messages, model replies, chat titles and environment data can still contain secrets.
- `history-retention-days` in `ai.yaml` sets how long archived chats stay. `0` turns automatic cleanup off.
  Live chats are never expired.
- Deleting chats removes them from local history only. Provider copies, backups and sync copies stay.
- Exclude or protect this directory in backups as needed.

## Upgrading from 0.3.32 or earlier

**You must enter the AI API keys again.**

- Credential storage v2 does not read old entries that are bound only to the profile.
- A key is now bound to the profile ID, provider kind, endpoint (trailing slashes ignored) and SSH route.
  Both Secret Service and memory use this binding.
- If you change the endpoint, provider or SSH route, the old key is not sent to the new destination.
  Enter the key for that destination.
- Old keyring entries are not deleted. Remove them in your system keyring if you no longer need them.
- Existing chat history follows the size limits above.

## Universal-action migration

- Old profiles and old command attachments stay readable.
- Obsolete settings `allow-command-execution`, `skip-prompt-check`, `agent.commands` and command-output settings
  never enable the new text transfer.
- Saving writes the new schema. The original private configuration is kept as a backup first.
- An invalid configuration is not replaced with defaults.
- Existing profile IDs and Secret Service bindings do not change.

Known issue: masking misses environment names that contain `KEY`. This is a separate defect.
