# Security policy

## Supported versions

Only the latest release receives security fixes.

## Reporting a vulnerability

Do not open a public issue. Write to kar-kar@r4ven.me with:

- the KorTerm version (shown in the About dialog);
- what you did, what you expected and what happened;
- whether the problem touches saved passwords, recordings or pasted text.

You get an answer within a week. KorTerm is a personal project, so fix times vary.

## Sensitive areas

- Saved SSH passwords use the Secret Service keyring only. KorTerm does not read or write
  plaintext password files.
- Session recording encryption passwords come from `KORTERM_RECORDINGS_PASSWORD` or the Secret
  Service keyring only; plaintext `encryption.password` in `~/.config/korterm/recordings/config.json`
  causes recording and repair to fail closed until moved or removed.
- Session recordings: they keep every secret that the terminal printed. See
  [Plugin-Session-Recording.md](docs/wiki/Plugin-Session-Recording.md).

## AI assistant boundaries

- AI is disabled by default. Provider traffic starts only after explicit Send or connection
  check, not background analysis. A Send includes conversation messages, user-selected terminal
  excerpts and application-supplied environment metadata. There is no automatic full-scrollback,
   session-recording or project-file upload and no model file or shell tools, apart from the
  default-off agent tools described below. Treat terminal output,
  project contents and provider responses as untrusted data, not authorization.
- The current AI conversation belongs to a window, not a terminal pane. Switching terminals preserves
  the conversation and never grants access to their contents. New requests use the active pane by
  default or the user's explicit target selection. In-flight requests, command confirmations and
  captures keep their original session identity; closed/replaced targets fail closed, never retarget.
  Shared conversation state does not authorize broadcast input or implicit scrollback/file uploads.
- Shell integration and shell proofs remain removed. Card Insert and Run have independent, default-off permissions.
  Insert is immediate and does not ask for confirmation or append Enter.
  Run always confirms one immutable string and one session instance, then appends one carriage return.
  The separate default-off agent `run_command` permission authorizes only requesting confirmation, never unattended execution.
  Agent commands use the same PTY path; they cannot start a separate local shell or switch session instances.
  Cancellation, changed targets and revoked permissions invalidate pending agent approvals.
  After user confirmation, `run_command` starts a bounded PTY capture right before queueing input and attaches newly produced output (with auto-settle and explicit Send now / Skip output controls) as untrusted tool data; completion and exit status remain unknown without shell integration, secret masking runs before truncation, and `web_search`, `provider_web_search` and `web_fetch` stay disabled for the rest of the live chat once terminal output is attached. There is no retry or broadcast, and no prior scrollback is read.
- The default-off Web search switch gates all web tools. `web_fetch` additionally requires its own
  default-off permission; disabling Web search does not erase that preference. Their output is
  untrusted input to the model, not authorization.
  - Search API (`web_search`): only the explicit query goes to the configured SearXNG, Brave or Tavily endpoint, with
    its own key (Secret Service) and the profile's SSH route; no direct fallback.
  - Provider search (`provider_web_search`): a separate request with the query and the chat request's
    AI profile, key and SSH route. The Search API key, chat history and terminal context are excluded.
    The wire format is the profile's
    `search-adapter`; `auto` is accepted only for the hosts it knows (`api.openai.com`, `openrouter.ai`, `anymodel.org`,
    `api.anthropic.com`, `generativelanguage.googleapis.com`). Any other endpoint requires an explicit
    adapter; otherwise the tool is refused. Domain filters are passed to the provider where its format
    has them; Gemini, AnyModel, OpenAI Chat search and OpenRouter reject a filtered request.
    A failed request sends nothing else. Provider responses are bounded (1 MiB body, 16 KiB
    result). KorTerm neither reads nor forwards HTTP error bodies.
  - `web_fetch`: the model picks the URL. Only `http`/`https` on ports 80 and 443, without credentials,
    and inside the domain filters. Each redirect target is validated again (at most 5 redirects);
    HTTPS never downgrades to HTTP.
    Every resolved address must be public unicast: loopback, private, link-local, cloud metadata,
    multicast, IPv6 transition and special-use ranges are refused, and the connection is pinned to the
    checked addresses. Address filtering does not replace network egress controls.
    KorTerm accepts up to 1 MiB of HTML or plain text and returns up to 16 KiB of page text,
    link targets included as plain text. A table above 2 000 cells is refused.
    It does not execute scripts or send cookies or credentials. KorTerm checks the HTML tree before
    text rendering. Local parsing may
    finish after cancellation; the 30-second timeout covers network operations.
    KorTerm does not use ambient proxy settings. Fetch results report the origin, not the full URL.
  - DNS: without an SSH route, `web_fetch` resolves through the system DNS configuration. With the
    profile's SSH route, nothing is resolved locally: KorTerm runs the fixed command
    `getent ahosts -- <name>` on the SSH host (`BatchMode=yes`, `ConnectTimeout=10`,
    `ClearAllForwardings=yes`, `ForwardAgent=no`, `ForwardX11=no`, 15-second limit, 16 KiB reply)
    with a validated DNS name, checks the
    returned addresses and connects through the tunnel's numeric loopback SOCKS listener to one of
    them. Addresses count only after the SSH process exits with status 0 inside the same limit.
    A failed remote lookup fails the fetch; there is no direct fallback.
  Both search tools and page reading stay disabled for chats that contain attachments.
  Old execution permissions never authorize these actions.
  The current program may treat text as editor actions or combine it with existing input; this is not safe execution.
  Transfer rejects controls, tabs, line separators, bidi and invisible formatting characters; the maximum is 4096 bytes.
- Capture reads only new PTY output, not keystrokes, into a separate memory buffer.
  A 64 KiB default / 4 MiB maximum episode and 8 MiB global text reservation bound storage; completed episodes retain reservations.
  Internal allocations have bounded overhead beyond text size. Capture stops at 10 minutes and results expire after 15 minutes.
  Hiding the panel stops capture. Session closure reports interruption; pane indices cannot substitute a new session.
  Alternate-screen intervals and unsupported cursor redraws are marked as omissions. Capture does not infer commands or exit codes.
  OSC strings are discarded without buffering their payload. Selection and screen snapshots use the terminal parser's plain text.
  Preparing context does not send it. Masking precedes attachment truncation; the preview and stored attachment use that version.
  Requests above 1 MiB are refused. Web search is disabled for chats containing attachments.
- Suggestions' purposes and risks are model assessments, not safety guarantees. Strict bounded
  structured parsing keeps malformed/incomplete suggestions inert. Transport uses cancellable
  asynchronous reqwest and bounded SSE framing; missing `[DONE]`, truncation, provider errors and
  error finish reasons must not be treated as successful completion. Cancellation cannot retract
  data already transmitted or actions taken by the provider. Provider limits are 1 MiB response
  text, 4096 events, 4096 deltas and 16 MiB wire data. UI processing thresholds are 32 events /
  64 KiB per pass, with possible one-event overshoot; they are not strict message-size bounds.
  Errors are generic and do not expose provider response bodies. Settings HTTP cancellation
  closes the connection promptly; SSH startup is not immediately interrupted and can wait up
  to its existing 10-second timeout. Stale preparation results are discarded.
- AI credentials use Secret Service or memory only. SSH passwords also use Secret Service and do
  not fall back to plaintext storage.
  Credential v2 is bound to profile ID, provider kind, endpoint and configured SSH route; legacy
  profile-only entries are not read. **Upgraders must re-enter their keys.** Changing destination
  does not reuse the previous key. Old keyring entries are not automatically erased. This binding
  is not server identity pinning and does not replace HTTPS or SSH host verification. External AI
  endpoints require HTTPS; HTTP is accepted only for localhost and IP loopback addresses. SSH proxy routing does not
  change the API provider's access to the submitted data. An HTTP endpoint used through an SSH
  route belongs to the SSH host and its network: the key and all request data travel there in
  clear text, readable by that host. Use HTTPS for a profile with an SSH route.
- AI history is `$XDG_CONFIG_HOME/korterm/ai-history.json.zst`, default
  `~/.config/korterm/ai-history.json.zst`. It is compressed **not encrypted**, with private file
  permissions (`0600`) and atomic replacement. Programs running as your user can read it.
  Loading and saving both enforce 64 MiB compressed / 256 MiB JSON limits; a rejected oversized
  save preserves the previous readable file.
- Disabling attachment-body storage rewrites local history without those bodies, not without
  all sensitive data: user prose, assistant replies, titles, attachment names and environment
  metadata may still contain secrets. Secret masking in drafts and attachments is heuristic and
  incomplete. Environment names containing `KEY`, prefixed output and some key blocks can escape masking.
  Missing selection never falls back to terminal history.
  Review outgoing context yourself.
- Local conversation deletion and retention cleanup do not delete provider-held data, backups
  or synchronized copies. Provider retention, billing and privacy policies still apply; contact
  the provider separately where deletion is required. Live chats are not expired by archive
  retention, and zero retention days disables automatic cleanup.

Universal-action independent reviews and VM GUI acceptance are required before release.
Historical guarded-Run reviews do not validate the replacement implementation.
Configuration migration preserves a private original backup; invalid files are not overwritten with defaults.
Previously installed hooks are never removed from remote hosts automatically.

See [README.md](README.md#ai-assistant-setup-privacy-and-upgrade) for configuration and migration.
