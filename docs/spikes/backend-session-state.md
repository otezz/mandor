# Spike: backend-owned session state

Goal: the Rust backend owns session state, so every window (desktop, browser/PWA,
phone) is only a view, the desktop window can be closed, and the Mandor MCP
(Model Context Protocol) session tools keep working with no window open.

Status: investigation and plan only. No production code changed. One throwaway
prototype was run (see [Prototype](#prototype-backend-screen-model)).

Line numbers refer to `main` at `b65b0b1`. The chat-view work (`ui/chat.js`,
`src-tauri/src/chat.rs`) lives on an unmerged branch and is covered separately
in [Interaction with chat sessions](#interaction-with-chat-sessions).

## TL;DR

- Yes, it is worth doing, but not as one big rewrite. Most of the value is in
  moving five things into Rust: the screen model, status detection,
  notifications, the six MCP tools (approval included), and the idle sweep and
  resume-on-start. The session list itself can stay a JSON blob owned by the
  frontend for now.
- The hard parts are smaller than they look:
  - **read_session.** A backend `vt100` screen model reproduces claude's screen
    exactly, verified on a real capture. It costs microseconds per chunk, and
    because claude runs on the alternate screen it needs no scrollback.
  - **Status.** claude writes its state into the terminal title (OSC 0): `✳`
    when idle, a spinner glyph while working. The backend can read that
    directly, with the existing timing heuristic as a fallback.
  - **Approvals.** These become backend state that any client (desktop,
    browser, phone) can answer, plus a notification or push.
- Recommended first milestone: the status and screen model in shadow mode, then
  the read-only tools (`list_sessions`, `read_session`) in Rust. That is about
  2 to 3 days, low risk, and proves the screen model before anything depends
  on it. The window becomes closable after step 8 of the plan, roughly
  9 to 12 days in total.

## 1. Inventory: what the desktop window does that others depend on

"Hidden" means the window is hidden to the tray, which is what happens today.
"Closed" means its webview is destroyed, which is the goal. The remote browser
UI (`IS_REMOTE`) runs the same `app.js`, but several paths are gated off for it.

| # | Responsibility | Where | Remote browser does it too? | If no desktop window is open |
|---|---|---|---|---|
| 1 | **MCP session tools.** `mcp.rs` emits `mcp-request` and waits for `mcp_reply` | `src-tauri/src/mcp.rs:269` (`call_window`), `:331` (`mcp_reply`); handlers `ui/app.js:3851` (`sessionTools`), listener `ui/app.js:4059` (gated `!IS_REMOTE && !POPOUT`) | No, deliberately | Every tool call times out after 20 s (300 s for `close_session`) with "Mandor's window did not answer". All six tools are dead. |
| 2 | **Session list ownership.** Sessions, groups, recent dirs and settings are serialized whole and saved | `persist()` `ui/app.js:690` → `store::save_store` `src-tauri/src/store.rs` | Yes, any client saves the whole blob | Nothing breaks directly (the remote client persists too), but writes are last-writer-wins across clients. `createdBy` is never persisted (`persist()` omits it), so `create_session`'s limit of 10 live created sessions resets on every reload. |
| 3 | **Store-update sync.** Applies other clients' saves | `listen("store-update")` `ui/app.js:4076`, `reconcileSessionsFromStore` `ui/app.js:891`; bridged in `webserver.rs:541` | Yes | No breakage; this is per-client. |
| 4 | **Live-state sync.** Which PTYs (pseudo-terminals) are live | Desktop: once in `restore()` `ui/app.js:3548`. Remote: polls `running_ptys` every 3 s, `syncRemoteLiveState` `ui/app.js:3659` | Remote only | No breakage, but the desktop never adopts a PTY spawned by someone else. That matters once Rust spawns sessions (steps 3 and 4). |
| 5 | **Spawn and resume.** Builds the `open_pty` args from the session record and group (worktree, model, remote control, yolo, prompt) and sizes from the xterm | `spawnSession` `ui/app.js:2982`; `startSession` `:3277`; `open_pty` `src-tauri/src/pty.rs:425` | Yes | Nothing spawns unless a client asks. Worktree setup itself is claude's own `-w <slug>` (`pty.rs` `slugify`), so it needs no window, only the arguments. |
| 6 | **Status detection** (working, idle, needs attention). Inferred from `pty-output` byte bursts and timing plus xterm's `onBell` | `markWorking` `ui/app.js:2745`, `onBell` `:2934`, `sessionStatus` `:3768`; constants `:2714-2729` | Yes, independently. Each client computes its own status, and attention is cleared per client in `setActive` `:3224`. | `list_sessions`, `send_message` and `close_session` have no status to report. Nothing marks a session as needing attention. |
| 7 | **Desktop notifications and web push** | `notifyAttention` `ui/app.js:2960` → `notify` (`main.rs:389`) and `push_notify` (`push.rs:217`) | No: `if (IS_REMOTE ...) return`, so the desktop is the only sender | **No OS notification and no phone push at all.** Push to the PWA (progressive web app) is exactly what a phone-first user needs, and it currently depends on the hidden desktop window. |
| 8 | **Bell sound and attention UI** (titlebar bell, sidebar dots) | `playBellSound` `ui/app.js:2905`, `updateAttentionIndicator` `:2671` | Yes, locally | Per-client UI, so it is fine as long as clients get status from the backend. |
| 9 | **close_session approval dialog** | `askApproval` `ui/app.js:3809` (modal in `index.html`, 270 s timeout, notifies if unfocused) | No | No one can approve, so `close_session` always declines. |
| 10 | **read_session screen text.** Reads the xterm buffer | `screenText` `ui/app.js:3777`; fallback `session_tail` `src-tauri/src/sessions.rs:205` | No | Only the transcript fallback is possible, and only if Rust answered the call at all. |
| 11 | **send_message paste.** `term.paste()` wraps the text in bracketed-paste markers when claude enabled mode 2004 | `ui/app.js` (in `sessionTools.send_message`) | No | The backend must emit `ESC[200~ ... ESC[201~` itself (it needs to know the mode). |
| 12 | **Idle auto-suspend sweep** | `ui/app.js:3496` (`setInterval`, all non-popout clients) | Yes, every client runs it | Nothing suspends idle sessions. Running it in several clients also means several clients race to suspend the same session. |
| 13 | **Resume-on-start** (staggered respawn) | `resumeAllOnStart` `ui/app.js:3535`, called from `restore()` | Yes, if the setting is on | Sessions come back only when a client opens. The GNOME autostart path maps the window just so this JS runs (`main.rs`, `launched_by_gnome_autostart` branch). |
| 14 | **claude binary path.** The backend learns it only from a client | `applySettings` `ui/app.js:5503` → `set_claude_path` | Yes | A backend-initiated spawn (tools, resume-on-start) would use `claude` from PATH, ignoring the user's setting. |
| 15 | **PR (pull request) badge refresh** at the end of each turn | `refreshSessionPr` `ui/app.js:2733` | Yes, every client, each persisting | Cosmetic. It belongs with the turn-end detection. |
| 16 | **Profiles.** Each profile window owns its own sessions; `mcp-request` is filtered by `profileId` | `ui/app.js:4061`; `open_profile_window` `main.rs` | Remote can open a profile via `?profile=` | Tools for a profile whose window is not open already fail today. The backend version fixes this for free. |
| 17 | **Window lifecycle.** Close hides to tray; the tray "Show" re-shows the window | `main.rs:1041` (`CloseRequested`), `show_main` `main.rs:877`, `ExitRequested` `main.rs:1113` | n/a | Destroying the window would end the app: Tauri exits when the last window closes unless `ExitRequested { code: None }` calls `prevent_exit`. `show_main` also assumes the window still exists. |
| 18 | **Update check and restart prompt** | `checkUpdate` `ui/app.js:4790` | No | UI only; nothing depends on it. |

Already backend-owned and window-independent: the PTYs themselves, idle time
(`running_ptys` `idle_ms`), size arbitration across clients
(`apply_effective_size` `pty.rs:65`), the store file, push subscriptions and
delivery, transcript discovery (`sessions.rs`), and the remote web server.

Existing bug noticed in passing: `open_pty` inserts into the session map without
checking for an existing id, so two clients spawning the same session at once
(for example during resume-on-start) would orphan the first child. Client-side
`s.live` guards make this rare. A backend-owned spawn should be idempotent.

## 2. Target architecture

```
                 ┌─────────────────────── Rust backend ────────────────────────┐
 claude (PTY) ──▶│ pty.rs reader → batcher ─┬─▶ pty-output (bytes, as today)    │
                 │                          └─▶ SessionRuntime per PTY:         │
                 │                               vt100 screen, title, status,   │
                 │                               turn/attention detector        │
                 │ hub.rs (new): per profile                                    │
                 │   records (from store blob) + runtime + approvals + rev      │
                 │   commands: spawn/resume/suspend/close/ack_attention/approve │
                 │   tools.rs (mcp.rs logic, answers locally, no window)        │
                 │   notifier: OS notification + web push, decided once         │
                 │   sweeper: idle suspend, resume-on-start                     │
                 └──────────┬──────────────────────────────┬────────────────────┘
          Tauri IPC events  │                              │ /ws bridge (same events)
                  desktop window(s)              browser / PWA / phone
                  (views: xterm, sidebar, dialogs, sound; per-client layout)
```

### Moves to Rust

- **Per-PTY runtime** (`SessionRuntime`, fed from the batcher thread in
  `pty.rs`):
  - a `vt100::Parser` sized to the PTY's effective size;
  - the last OSC 0 title;
  - status (`working`, `idle`, `needs-attention`), with `attention` and
    `alerted` kept per episode;
  - turn start time and byte count, plus a warm-up deadline after a resume;
  - `last_active`, which already exists.
- **MCP tools** answered in-process, with no `mcp-request` round trip.
  Approvals become pending entries in hub state.
- **Notification decision**: OS notification plus web push, sent once from the
  backend instead of only from the desktop window.
- **Background policies**: the idle-suspend sweep and resume-on-start. The
  claude path is read from the stored settings at startup.
- **Spawn arguments** derived from the session record and its group, so Rust
  can spawn without a client. It uses a default size (120x40) until a client
  claims a size, which the existing `client_sizes` logic already handles.
- **Persisted runtime facts the UI currently forgets**: `createdBy`, and
  `exited` versus `not-running`.

### Stays in the UI

xterm rendering, input, resize, selection, find, themes and fonts; the sidebar
layout and drag and drop; the dialogs, rendered from backend state; the bell
sound; per-client layout (active session, split view, filters) in
localStorage, as today.

### How windows get state

- `get_session_state(profileId)` returns a snapshot:
  `{ rev, groups, sessions: [{ id, name, groupId, cwd, live, status, attention,
  suspended, exited, createdBy, pr, title }], approvals: [...] }`.
- A `session-state` event carries `{ profileId, rev, sessions: [changed...],
  removed: [...], approvals }`, coalesced to at most one event per 100 ms per
  profile. Recommendation: start by sending the **full** per-profile state on
  every change. It is a few KB even with 50 sessions, which is the same order as
  the `store-update` events already sent today, and it avoids delta bugs.
  Switch to deltas only if a profile shows it is needed. A client that sees a
  gap in `rev` re-fetches the snapshot.
- Add `session-state` to `BRIDGED_EVENTS` (`webserver.rs:541`) and the new
  commands to `dispatch`, so the browser gets the same events through the same
  shim, with no new transport. The 3 s `syncRemoteLiveState` poll can then
  shrink to a pure connection heartbeat.
- Status and attention are **shared** state. `ack_attention(id)` is sent when a
  client shows a session, and clears the dot everywhere. Today, viewing a
  session on the phone leaves the desktop dot on, so this is a behaviour change
  and an improvement.

### Fit with the store

Phase 1 keeps `store.rs` as it is: an opaque blob that the frontend writes. The
hub only *reads* a typed view of `sessions` and `groups` from it (serde structs
with `#[serde(flatten)] extra` so unknown fields survive). When Rust changes a
record (resume clears `suspended`, `create_session` adds one, `close_session`
removes one), it writes the blob through the same `save_to_disk` path and emits
`store-update`. Clients already reconcile that.

Phase 2 (optional, step 9) makes Rust the single writer of `sessions` and
`groups`, using intent commands (rename, move, reorder, set group fields).
`save_store` then only carries settings and recent dirs. This fixes the
last-writer-wins race. It is the biggest UI change, and it is not needed to
close the window.

## 3. The hard parts

### 3.1 close_session approval with no window open

Make the approval backend state, not a modal:

1. The tool creates `Approval { id, profile, caller, title, text, items,
   deadline }` in the hub, emits it in `session-state`, and awaits a oneshot
   channel with the existing 300 s limit.
2. **Every** client renders it: the desktop modal (the existing
   `#approve-modal`), the browser, and the phone. The first
   `answer_approval(id, approved)` wins. The others see it disappear on the next
   state event.
3. The backend sends the OS notification and a web push ("Mandor needs your
   approval"), so a phone with push turned on can open the PWA straight to the
   dialog. The service worker already deep-links by `sessionId`; this extends it
   with an approval id.
4. If no client answers, the request times out and is declined, the same as
   today. This is the safe default. When **no** client is connected at all,
   fail fast instead with "no Mandor window or browser is open to approve
   this", unless a push subscription exists.
5. Re-check closability after approval, as today.

Option, not recommended for the first version: action buttons on the
notification via notify-rust (Linux `actions`). They are inconsistent across
desktop environments and macOS, and push notifications cannot carry an
authenticated answer without more work.

### 3.2 read_session without the xterm

Two choices: a backend screen model, or the transcript alone.

- **Transcript only.** Zero cost, but it loses exactly what `read_session` is
  for: a pending permission prompt, an error banner, the spinner, the queued
  input box. It is not an acceptable replacement.
- **Backend screen model (recommended).** One `vt100::Parser` per live PTY, fed
  in the batcher thread before the emit, and resized in `resize_pty` (under
  `apply_effective_size`). See the [prototype](#prototype-backend-screen-model):
  it rendered a real claude session exactly, including the box-drawn input
  area and status lines, and parsed 4 KB in about 90 µs.
  - **Scrollback:** in the capture, claude switched to the alternate screen
    (`?1049h`), which has no scrollback in xterm either. So today's
    `read_session` already returns at most one screen (about 40 lines), and the
    backend parser can run with scrollback 0. That is about 120 × 40 cells per
    session (low hundreds of KB). If claude runs without the alternate screen
    in some mode, a scrollback of about 400 lines (`read_session`'s maximum)
    caps it at a few MB per session.
  - Keep the transcript tail as the fallback for sessions that are not live,
    exactly as today.

### 3.3 Status detection

Today status is inferred in each client from byte bursts and timing
(`markWorking`) plus xterm's `onBell`. All of it moves to the batcher thread,
with a better primary signal:

1. **Title (primary).** claude sets OSC 0 to `<glyph> <task title>`. In the
   capture: `✳ Claude Code` at idle, `◐ Claude Code` and `◐ Pong reply request`
   while working, then `✳ Pong reply request` when done. A non-`✳` glyph means
   working. The transition from working to `✳` is the precise end of a turn: no
   2.5 s quiet debounce, and no false dots from remote-control heartbeats.
   `vt100` 0.18 exposes this through `Callbacks::set_window_title`; the
   prototype received all four titles that way, so no separate OSC scanner is
   needed.
2. **Bell → needs attention.** Use `vt100::Callbacks::audible_bell` (it
   correctly ignores the BEL that terminates OSC sequences, which a naive
   `0x07` search does not). In the capture, no bell rang for a 1 s turn. claude
   rings according to its own notification rules, which probably depend on
   focus (it enables focus reporting `?1004h`) and on waiting for permission.
3. **Fallback.** The existing byte and timing heuristic, ported as it is, used
   when the title carries no glyph (an older CLI, or a changed format).
4. Warm-up after a resume or reconnect (`BELL_WARMUP_MS`) and the startup grace
   period move with it.
5. Attention is set when a turn ends or the bell rings, and cleared by
   `ack_attention`. `alerted` is re-armed by the ack, as `setActive` does today.

Risk: the title glyphs are undocumented CLI behaviour. Mitigate by treating
"title present but unknown glyph" as no signal, which falls back to the
heuristic, and by covering the parser with unit tests built from captured byte
streams.

### 3.4 Keeping desktop and remote clients consistent

- **One writer for runtime state** (status, attention, live, approvals): the
  backend. Clients render state events and send intents. This removes the
  duplicated per-client inference that exists today, where the desktop and the
  phone can disagree about which session needs attention.
- **Spawns go through the backend, idempotently.** `open_pty` for an id that is
  already live becomes a no-op (fixing the race noted above). Desktop clients
  adopt PTYs they did not spawn, using the adopt logic that already exists in
  `syncRemoteLiveState`, now driven by `session-state` instead of polling.
- **Session records:** until step 9, the store blob stays last-writer-wins.
  This is the same risk as today, made no worse because the backend's own
  record writes go through the same store and `store-update` path. Step 9
  removes it.
- **A rev number on every state event**, and a snapshot re-fetch on a gap or
  on reconnect, covering both the WebSocket and a webview reload.

### 3.5 Closing the desktop window for real

- On `CloseRequested`: if a setting "Free memory when the window is closed" is
  on (default on once steps 1 to 7 have shipped), let the window close and
  destroy the webview. Otherwise hide it, as today.
- In `RunEvent::ExitRequested { code: None, api }`, call `api.prevent_exit()`.
  Explicit quits (`app.exit(0)` from the tray, the menu or a restart) pass a
  code and still exit.
- `show_main` recreates the window from `tauri.conf.json`'s window config with
  `WebviewWindowBuilder` when `get_webview_window("main")` is `None`, reusing
  the hidden-then-restore-state-then-show sequence in `setup` (factor it into a
  function). The single-instance handler and autostart go through the same
  path.
- Verify that the WebKitGTK web process actually exits on destroy, by checking
  its RSS (resident memory) after close.

### Interaction with chat sessions

The unmerged chat branch adds `chat.rs`: `claude -p` with stream-json, a
backend event log, and `chat_snapshot`, which already follows this spike's
pattern. For chat sessions, status comes straight from stream-json events (a
result means the turn ended, a `can_use_tool` request means it needs
attention), and `read_session` can read the event log. The hub should treat the
session kind (`pty` or `chat`) as a field, with one runtime trait providing
status, screen or log text, and a write method. If chat merges first, step 1
should hook both batchers.

## 4. Migration plan

Each step ships on its own and leaves Mandor working. Effort is in focused
developer-days, including tests.

| Step | What | Effort | Risks |
|---|---|---|---|
| 1 | **Shadow runtime in `pty.rs`.** A `vt100` parser per PTY, title and bell detection, status computed in Rust. Exposed via `running_ptys` (`status`, `title`) and a debug log of mismatches against the frontend. No behaviour change. | 1.5 | CPU in the batcher, which is negligible per the prototype; the `vt100` and claude edge cases are the reason for running it in shadow. |
| 2 | **Read-only tools in Rust.** `list_sessions` and `read_session` answered in `mcp.rs` from the typed store view plus the runtime. Other tools still forwarded. These two now work with no window. | 1 | Status semantics differ slightly from the client's (shared attention). |
| 3 | **`send_message` and `resume_session` in Rust.** Bracketed paste from the parser's mode; backend spawn from the record (default size until a client claims one); `suspended` cleared in the store plus `store-update`; the desktop adopts backend-spawned PTYs via a `session-state` event. | 2.5 | The frontend's `live`, `spawning` and `suspending` bookkeeping meeting PTYs it did not start; resize ownership; the resume-settle wait now uses the title signal. |
| 4 | **`create_session` in Rust.** Group lookup, name prefix, worktree and model defaults, the `createdBy` header prompt, `createdBy` persisted. | 1 | Duplicating group defaults that the UI also computes (keep a single source for the rules). |
| 5 | **Notifications in Rust.** The backend decides OS notification and push on turn end or bell. The UI only plays the sound and shows dots from state. `ack_attention` replaces the per-client clears. Clients report focus (`client_focus(clientId, sessionId)`) so a session being watched does not notify. | 2 | Double or missing notifications during the switch. Gate it with one flag and remove `notifyAttention`'s `invoke` in the same change. |
| 6 | **Approvals in the backend** and `close_session` in Rust. The approval is rendered by every client, answered by the first, and pushed. `mcp-request` and `mcp_reply` are removed. **All tools are now window-independent.** | 1.5 | The remote UI needs the modal markup, which is already in the shared `index.html`. Several open clients race to answer, which the first-wins rule handles. |
| 7 | **Background policies in Rust.** The idle-suspend sweep, resume-on-start, and the claude path from the store settings. The client-side `setInterval` and `resumeAllOnStart` are removed. | 1 | Startup ordering (store loaded before the sweep); the GNOME autostart hack becomes unnecessary but harmless. |
| 8 | **Closable window.** Destroy on close behind a setting, `prevent_exit`, and recreate on show. | 1 | WebKitGTK and Wayland recreation quirks (size restore, focus); macOS dock reopen; making sure memory is really freed. |
| 9 | *Optional.* **Rust as the single writer of sessions and groups.** Intent commands, `session-state` snapshot and rev, and `save_store` limited to settings and recent dirs. | 3 to 5 | The largest UI diff (drag and drop, rename, group settings); migrating existing stores. |

Steps 1 to 8: about 11.5 days. With slack, 9 to 12 days is the realistic range,
since steps 2, 4 and 7 are small. Step 9 adds another 3 to 5 days.

## 5. Recommendation

**Worth it: yes, for steps 1 to 8. Defer step 9.** The hidden window is a
correctness problem, not just a memory problem. Closing it silently kills the
tools, the notifications **and the phone push**, so a browser-first or
phone-first workflow is quietly broken today. Moving the window-only
responsibilities to Rust fixes all three and removes duplicated status
inference across clients.

**Smaller first step: steps 1 and 2** (shadow status plus the read-only tools in
Rust), about 2.5 days. It ships with no behaviour change, makes
`list_sessions` and `read_session` independent of the window, and proves the
screen model and the title signal on real sessions before anything depends on
them. The next increment with the most value is step 5 (notifications and
push), because that is what a user who has closed the desktop window misses
first.

The "tools plus status only" idea from the brief is the right shape, but it has
to include notifications and approvals, or closing the window still loses push
and `close_session`.

**Rejected alternative:** let the remote browser answer `mcp-request` when no
desktop window is open (drop the `IS_REMOTE` gate and add leader election). It
is about half a day of work, but the tools would then depend on a browser tab
staying open and running JavaScript, which mobile Safari and Chrome suspend in
the background. Status and notifications would still be per-client. It moves
the problem instead of solving it.

## Prototype: backend screen model

Throwaway code outside the repository (not committed):

1. A Python `pty.fork` capture of a real interactive `claude --model haiku`
   session (120x40, with the same `--settings
   {"preferredNotifChannel":"terminal_bell"}` that Mandor passes), with a
   one-word prompt, recorded for 35 s.
2. A small Rust binary, `vt100 = 0.18.1`, that fed the 4,049 captured bytes
   through `vt100::Parser` with `Callbacks::audible_bell` and printed the
   screen.

Observed:

- The rendered screen matched what xterm shows: the logo header, the prompt,
  `● pong`, `✻ Churned for 1s`, the bordered input box, and the status lines.
- Alternate screen active (`?1049h`). Parse time about 88 µs for 4 KB.
- OSC 0 title sequence, received via `Callbacks::set_window_title`:
  `✳ Claude Code` → `◐ Claude Code` → `◐ Pong reply request` →
  `✳ Pong reply request`.
- Modes enabled: mouse (1000/1002/1003/1006), focus reporting (1004),
  bracketed paste (2004), color-scheme reports (2031), plus an OSC 7501 query
  and OSC 8 hyperlinks.
- No audible bell during a 1 s turn.

## Open questions

1. **Title glyph semantics.** Is there a distinct glyph or title for "waiting
   on a permission prompt"? Capture a permission-prompt session to find out.
   Does the spinner cycle through other glyphs (◐◓◑◒ or others)? Treat any
   non-`✳` glyph as working until this is confirmed.
2. **When claude rings the bell** with `terminal_bell`: is it focus-dependent
   (via `?1004h` focus reports)? With no client attached, claude's view of
   focus is whatever the last client reported. Should the backend send a focus
   out (`ESC[O`) when the last client detaches?
3. **Does claude always use the alternate screen?** If some mode or version
   does not, size the `vt100` scrollback at about 400 lines and re-measure the
   memory.
4. **Does destroying the WebKitGTK webview actually return the about 230 MiB**,
   and does recreating it work cleanly on Wayland and macOS? Measure in step 8.
5. **Merge order with the chat branch**, and whether step 1 should hook both
   runtimes from the start.
6. **Approval UX on the phone**: is a push plus an in-PWA dialog enough, or are
   actionable notifications wanted later?
