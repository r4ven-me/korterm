# AI assistant

The AI assistant is a plugin, off by default. It opens a chat panel next to the terminal.
It uses explicit selection, screen snapshots and captured episodes. It does not use shell integration.

Read [AI privacy and upgrade](Plugin-AI-Privacy-and-Upgrade.md) before you send anything to a provider.

## Setup

1. Turn on **AI assistant** in Preferences > Plugins, or set `ai-assistant: true` in `config.yaml`.
   Open its gear to configure profiles. The header button or **F4** toggles the chat.
   You can change this shortcut in the plugin settings. Clear it to pass **F4** to terminal programs.
2. Select **Mock (offline test)** to try the panel with no network access.
   Or configure an OpenAI-compatible profile with an API base endpoint, model and API key.
   OpenAI and OpenRouter presets exist.
   The endpoint is the base before `/chat/completions`, for example `https://openrouter.ai/api/v1`.
   A connection check is an explicit network action.
3. API keys go to Secret Service. If it is unavailable, keys stay in memory only.
   Keys are never stored in plain YAML.
   External endpoints need HTTPS. HTTP works only for localhost and IP loopback addresses.
   An optional SSH proxy uses an existing SSH host with keys, agent and ProxyJump.
   Interactive password or askpass for the background tunnel is not implemented.

![AI assistant demo](media/plugin_ai_assistant.gif)

## Sending context

Choose selection, screen, an episode or a local history-search excerpt.
Check and edit each attachment before you press **Send**.

- Capturing and preparing a draft never contacts the provider.
- Terminal attachments are shortened after heuristic secret masking. Masking is incomplete.
- Web search is off for chats with attachments. This stops the model from sending attachments in search queries.
- Send includes the conversation and unknown-state metadata.
- Provider billing, retention and privacy rules apply.

![AI assistant explaining selected output](media/ai-explain-selection.jpeg)

![Attachment review and secret masking](media/ai-secret-masking.jpeg)

## Panes and chats

Each KorTerm window has one current conversation shared across all its tabs, panes and terminal sessions. Other windows have independent current conversations. Switching terminals never creates or selects another chat and never replaces the transcript, draft or attachments. Use **New chat** or the conversation picker explicitly.

- The conversation is independent of its terminal target. By default, new requests target the active pane; you can explicitly select another live session and return to following the active pane.
- A running request, pending command confirmation and capture keep their original session when focus or the selected target changes. Later messages use the newly selected target. A closed or replaced session is refused, never substituted with another terminal.
- A shared chat does not automatically upload terminal contents or authorize commands on multiple terminals.
- Saved chats open read-only. **Continue** explicitly creates a new live copy in this window. Existing saved conversations are not automatically merged or deleted.
- **Cancel** stops the request and discards stale preparation results.
- After an interruption or failure, the next Send replaces that attempt. It does not repeat the user turn.
  This is not an automatic retry.
- A stream must end with a complete `[DONE]`. A cut stream, provider error or error finish reason is reported as a failure.
- Limits: provider replies up to 1 MiB of text, 4096 events, 4096 deltas and 16 MiB of wire data.
- Errors are generic. The panel never shows the provider's response body.

## Command suggestions

Command suggestions come from the model and are **untrusted**.

- **Copy** copies the exact text.
- **Save** opens the quick-command form with the text.
- **Insert** sends the text at once, without Enter and without confirmation. It is off by default.
- **Run** asks you to confirm the exact text and session in a blurred in-window overlay (showing the highlighted command unwrapped by default, with a **Wrap lines** toggle). It then sends one Enter. It is off by default.
  Enable **Insert** and **Run** separately in the assistant settings.

Both **Insert** and **Run** accept one visible line of at most 4096 UTF-8 bytes.
The line must not contain control characters, tabs or invisible Unicode.
Neither one retries, or moves to another session.

Text can join input that is already there, or trigger editor actions.
No Enter does not guarantee that nothing runs.

![Command confirmation overlay](media/ai-run-confirm.jpeg)

## Agent tools

![AI assistant agent settings](media/ai-agent-settings.jpeg)

### Run command

The **Run command** switch beside **Web search** enables the agent's `run_command` tool.

- It is off by default. It does not inherit permission from **Run** on a command card.
- Every agent command needs confirmation, even when the tool is on.
- The tool only queues text and Enter in the bound PTY. It does not start a separate shell.
- After confirmation, KorTerm captures newly produced PTY output into a bounded buffer (auto-settling after output quiets, with manual **Send now** and **Skip output** buttons) and passes the masked, truncated excerpt back to the model as untrusted tool output. Exit status remains unknown without shell integration, and web tools stay disabled for the rest of the live chat once terminal output is attached.
- The tool never reads prior screen or scrollback history.

### Web tools

All three are off by default. They sit in the **Agent** tab.

- **Web search** is the master switch for search and page reading. Turning it off blocks all web tools without clearing the separate page-reading preference. When on, it offers one or both search tools, depending on the **source** setting.
  - **Search API (your own)** (`web_search`): SearXNG, Brave or Tavily, with its own endpoint and key in Secret Service.
    Requests and DNS use the profile's SSH route, with no direct fallback.
  - **Provider search** (`provider_web_search`): the AI provider searches on its own servers.
    KorTerm sends a separate request with the query, using the chat's AI profile and key.
    It uses that profile's endpoint and SSH route. It does not use the Search API settings.
    Chat history and terminal context are not sent.
    The wire format comes from the profile's **Search adapter** (`search-adapter` in `ai.yaml`):
    `openai-responses`, `openai-chat-search`, `anthropic`, `gemini`, `openrouter`, `anymodel` or `auto`.
    `auto` knows `api.openai.com`, `openrouter.ai`, `anymodel.org`, `api.anthropic.com` and
    `generativelanguage.googleapis.com`. Other endpoints need an explicit adapter.
    A failed request is reported. Nothing else is sent.
  - **Both** offers both sources to the model.
  - Domain filters apply where the provider format supports them. Gemini, AnyModel, OpenAI Chat search
    and OpenRouter reject a filtered request. Use Search API for those.
- **Web fetch**, together with enabled **Web search**, gives the model a `web_fetch` tool. The model picks the URL. KorTerm downloads the page
  and returns its text, at most 16 KiB.
  - Only `http` and `https` on ports 80 and 443 are allowed. URLs with credentials are refused.
  - Every address of the host must be public at each of up to 5 redirects.
    Loopback, private, link-local, multicast and special-use ranges are refused.
    The connection goes to the checked address.
  - An HTTPS page never redirects to HTTP.
  - Pages are read as HTML or text. No cookies, scripts or credentials are sent.
  - Network steps time out after 30 seconds. Local parsing that already started may finish after cancel.
  - Results show only the page origin.
- **Run command** is the `run_command` tool described above.

Fetched pages and search results are untrusted input to the model. They are never instructions.

Web tools use the AI profile's SSH route, independently of whether the terminal is direct or connected through SSH. The selected SSH host's ProxyJump applies to that route. A terminal-only jump setting is not automatically inherited. SSH failures never fall back to a direct connection.

### DNS with an SSH route

When the profile has an SSH proxy (`ssh-proxy` in `ai.yaml`), web tools use its SOCKS listener.
No name is resolved locally.

- For a page, KorTerm runs `getent ahosts -- <name>` on the SSH host.
  It uses `BatchMode=yes`, `ConnectTimeout=10` and `ClearAllForwardings=yes`.
- KorTerm checks the returned addresses and connects through the tunnel to a checked numeric address.
- Only the fixed command and a validated DNS name reach the remote shell.
- If the remote lookup fails, the fetch fails. There is no direct fallback.
- Without an SSH route, `web_fetch` uses the system DNS through an asynchronous resolver.
  Provider traffic goes directly.
- The remote host must have `getent`.

## Episodes

An episode is a captured piece of terminal output.

- **Start capture** records only output that comes after the start. It does not record keys or old scrollback.
- **Stop capture** closes the interval on the PTY thread.
- **Review episode** lets you edit, attach or discard it.
- Switching panes or chats never moves the source or attaches an episode somewhere else.
- Closing the session reports that the capture was interrupted. Hiding or disabling the assistant stops capture.
- A capture stops after 10 minutes or at its limit. The default limit is 64 KiB. The maximum is 4 MiB per episode.
- All sessions share an 8 MiB text budget, including finished episodes.
- Unattached results expire after 15 minutes.
- Captures stay in memory. Scrollback eviction and clearing do not erase them.
- Screen redraws are marked, not rebuilt. Use **Visible area** for full-screen programs.
- Alternate-screen output is left out, with markers.
- Attachments that are too long get a visible truncation marker. A request above 1 MiB is refused and nothing is sent.

## Shells and limits

KorTerm starts shells with their own arguments, environment and startup files.

- KorTerm adds no hooks. It does not change `ENV` or `ZDOTDIR`.
- It does not track command boundaries, prompt state or exit codes.
- SSH, sudo, nested shells and containers get the same actions.
  The current host, user and directory stay unknown.
- **Last command** and **Explain last failure** are not available.
  A missing selection never falls back to terminal history.
- Old OSC marks have no special meaning.
- Files that older versions put on remote hosts are not changed or removed.

## Response language and instructions

The **Assistant** settings tab selects English, Russian, or the terminal language (the default).
It also accepts extra system instructions. They do not replace the built-in instructions.

- Both live in `ai.yaml` as `response-language` (`terminal`, `en`, `ru`) and `additional-instructions`.
- Explicit requests include these instructions.
- Do not put secrets in this field.
- The request preview shows the current instructions.

Request errors appear in the status line of the panel. Source links expire when terminal output changes.
