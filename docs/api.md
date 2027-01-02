# Mandor client API

This is how every client talks to Mandor: its own window, the page in a browser, a phone app, a script. They all see and change the same things.

It is always on. It listens on `127.0.0.1:7420` by default; reach it through a tunnel you trust (SSH port-forward, `tailscale serve`, a Cloudflare tunnel), or opt in to binding the LAN.

## Auth

Every request carries the remote token, as a header `Authorization: Bearer <token>` (preferred: it stays out of URLs and logs) or as a query parameter `?token=<token>`. A wrong or missing token gets `401`. The token is in Settings, Remote access. A page loaded with `?token=` also gets an HttpOnly cookie (`mandor_token_<port>`), so its scripts and styles load without the token in their URLs. There is always a token: Mandor makes one at its first start.

## Calling commands

```
POST /api/invoke/<command>?token=<token>
Content-Type: application/json

{ ...args }
```

- Args are a JSON object with camelCase keys. An empty body is `{}`.
- Success: `200` with the command's JSON result (`null` for commands that return nothing).
- Failure: `400` with `{ "error": "<message>" }`. The message is written for a person; show it.
- Responses may be compressed (`Content-Encoding: gzip/br`); standard HTTP clients handle it.

`profileId` selects the profile (a separate claude login and session list). Omit it, or send `null`, for the default profile.

## Events

```
GET /ws?token=<token>&clientId=<clientId>
```

One WebSocket per client. Every server message is text:

```json
{ "event": "<name>", "payload": { ... } }
```

`clientId` is a stable id the client makes up once and keeps (a UUID in app storage). It ties the socket to the client's terminal size claims and its viewing reports, both released when the socket closes.

| Event | Payload | Meaning |
| --- | --- | --- |
| `store-update` | `{ profileId, value }` | A profile's saved state changed. `value` is the whole store (see Store). `profileId` is `""` for the default profile. |
| `session-started` | `{ id }` | A session's claude process came up (either kind). |
| `session-status` | `{ id, status, waiting, backgroundTasks }` | A live session's status changed (`working`, `idle` or `needs-attention`), or one of the others did; they are as in `session_list`. Also sent once when a session comes up. |
| `chat-event` | `{ id, events: [...] }` | New events from a chat session. |
| `chat-exit` | `{ id, unsent }` | A chat session's claude exited. `unsent` is as in `chat_open`: what waited and is in there was not sent, and any other message that waited was. |
| `chat-unsent` | `{ id, unsent }` | A chat session's list of unsent messages changed. |
| `pty-output` | `{ id, b64 }` | Terminal output, base64 bytes. Feed to a terminal emulator as bytes. |
| `pty-exit` | `{ id }` | A terminal session's claude exited. |
| `approval-request` | `{ id, profileId, title, text, items, okLabel, denyLabel }` | A session asks the user to approve something (another session wants to create or close sessions). Answer with `approval_reply`. |
| `approval-closed` | `{ id }` | That approval was answered (by any client), timed out, or the session that asked is gone. Dismiss it. |
| `restart-when-idle` | `{ on }` | Mandor now waits to restart until no session is busy, or no longer does. |
| `limits` | `{ profileId, limits }` | How much of claude's usage limits is used changed; `limits` as in `session_list`. |

A client sends terminal input as `{"input": {"id": "<sessionId>", "data": "<text>"}}`, the same as `write_pty` but ordered and cheaper per keystroke. Add `"machine": "<machineId>"` for a session on another machine (see Other machines). Any other message is ignored, so a ping keeps the socket alive.

Events are not replayed. On (re)connect, reload state with `session_list`, and for each chat session you show, `chat_snapshot`.

### Only the sessions you show

`chat-event` and `pty-output` are most of the traffic, and by default a socket gets them for every session. A client on a metered connection should open the socket with `streams=shown`:

```
GET /ws?token=<token>&clientId=<clientId>&streams=shown
```

That socket gets those two events only for the sessions it names with `{"show": ["<sessionId>", ...]}`, starting with none. Each `show` replaces the last; `{"show": []}` stops them all. Mandor answers each with `{"event": "shown", "payload": {"ids": [...]}}`. Every other event still comes for every session, so a session list stays current.

The list belongs to the socket and ends with it: send `show` again after every reconnect. To open a session without missing events, send `show`, wait for its `shown` reply, then load `chat_snapshot` (or redraw the terminal). This is separate from `set_viewing`, which keeps sessions from being auto-suspended; a client sends both.

## Sessions

A session is one claude conversation, shown as **chat** (claude `-p` over stream-json, rendered as messages) or **terminal** (the interactive CLI in a pseudo-terminal). Its id is claude's own session id, so its transcript is `~/.claude/projects/<folder>/<id>.jsonl`.

### `session_list`

`{ profileId? }` returns:

```json
{
  "rev": 42,
  "groups": [{ "id": "...", "name": "...", "dir": "...", "namePrefix": "...", "worktree": false, "model": "..." }],
  "sessions": [{
    "id": "...", "name": "...", "cwd": "...", "kind": "chat", "groupId": "...",
    "suspended": false, "status": "idle", "live": true, "waiting": false, "backgroundTasks": 0, "idleMs": 61000,
    "lastActiveAt": 1797237825000, "noSuspend": false, "muted": false, "wantRemote": false, "wantYolo": false
  }],
  "limits": { "fiveHour": { "percent": 51, "resetsAt": 1797240000000, "readAt": 1797237825000 }, "sevenDay": { "percent": 73, "resetsAt": 1797500000000, "readAt": 1797237825000 } }
}
```

- `limits`: how much of claude's usage limits is used, by the claude account of the profile and not by one session: show it for all of them. `null` or without one of the two while that is not known. It is the newest of what claude told in any chat session of that account and what it last kept in its own `.claude.json`, which Mandor looks at once a minute. `readAt` is when claude read it, epoch ms (an older Mandor leaves it out): the newest counts where several places tell of one account, and a number may go down. `resetsAt` may have passed: how much is used since is not known, so show a dash and not 0. Changes arrive as the event `limits`, `{ profileId, limits }`.
- `groups` are in the sidebar's order. `sessions` are in their saved order, which mixes groups: show each group's sessions (by `groupId`) under it, in that order, and sessions with no known group after the groups.
- `status`: `working`, `idle`, `needs-attention`, `suspended`, `exited`, `not-running`.
- `live`: claude is running. `waiting`: it is blocked on a prompt only the user can answer.
- `backgroundTasks`: how many commands and agents claude left running, in a chat session; a terminal session always says 0. A session with any isn't suspended for idling.
- `idleMs`: time since the session last did anything, while live; else `null`.
- `lastActiveAt`: epoch ms of the last message in the session, by the user or Claude; resuming it changes nothing. Without a message yet, from `idleMs` while live, else `null`.
- `kind` is what runs now when live, else what the record says.
- `pr`: `{ prNumber, prUrl }`, the last pull request claude opened in the session; not there without one. Mandor looks for it at start and whenever a turn ends.
- `limitStop`: `{ resetsAt, continues }`, only there while a usage limit of claude's has stopped a chat session. `resetsAt` is epoch ms, and may have passed. `continues`: Mandor has it go on by itself about a minute after that.
- `cutOff`: `{ continues }`, only there for a chat session that the end of Mandor (a restart, a crash, a power cut) stopped in the middle of work. `continues`: Mandor has it go on by itself in a moment.
- `continueAfterRestart`: only for a saved chat session: whether it goes on by itself after such an end. Its own choice, made with `session_update`, or else the setting `continueAfterRestart` (off by default).
- `incognito`: only there, and `true`, for a session that is saved nowhere.
- Records may carry fields not listed here; ignore what you don't know.

### `session_create`

`{ profileId?, options: { cwd, name?, groupId?, kind?, model?, worktree?, yolo?, remoteControl?, prompt?, resume? } }` starts a session and saves it. Returns its record.

- `cwd` must be an existing folder on the Mandor machine (`browse_dir` lists folders).
- `groupId` defaults to the group whose folder holds `cwd`; `""` asks for no group. A group's name prefix, worktree and model settings apply.
- `model`: `""` asks for claude's own default, also in a group that has a model.
- `kind`: `chat`, `terminal` or `incognito`; defaults to the "chat by default" setting. An incognito session is a terminal session that isn't saved and keeps nothing on disk: it is in the list only while it runs, in no group, and can't be suspended, restarted or changed.
- `prompt`: the first message.
- `worktree`: refused where `cwd` isn't in a git repository, unless a `WorktreeCreate` hook makes them.
- `yolo`: skip all permission prompts.
- `resume`: a transcript's session id from `list_sessions`, to continue it (with its history) instead of starting fresh. Its `cwd` is the transcript's folder; `worktree`, `model` and `prompt` don't apply. A session already in the list can't be added again.

### `session_resume`, `session_suspend`, `session_close`

`{ profileId?, id }`.

- `session_resume`: starts a suspended, stopped or exited session with its history. Does nothing when already running.
- `session_suspend`: stops it and keeps it in the list to resume later. Does nothing when not running. Incognito sessions can't be suspended.
- `session_close`: stops it and removes it from the list. The transcript stays on disk; `list_sessions` (the Resume picker) still finds it.

### `session_restart`

`{ profileId?, id, kind? }`: stops the session if it runs and starts it again with its history, so a changed `wantYolo` takes effect. With `kind` (`"chat"` or `"terminal"`) it switches to that view; a session that isn't running then only saves the view and starts in it when resumed. Incognito sessions can't be restarted.

Each change reaches every client through `store-update` and the exit or start events.

### `session_continue`

`{ profileId?, id, when }`, for a session with a `limitStop` or a `cutOff`: `"now"` has it go on at once (starting it if needed), `"reset"` once the limit has reset, `"never"` not by itself. The last two go over the setting `continueAfterLimit` (off by default), which has all sessions of a profile go on by themselves. Those start a minute apart. One that reaches the limit again goes on at most three times in a row, then Mandor sends a notification. Writing to the session (`chat_send`) calls it off.

For a `cutOff` there are only `"now"` and `"never"`; the latter also takes the `cutOff` away. Sessions that go on by themselves do so when Mandor starts, a few seconds apart, and at most three times in a row without getting to an end.

### `session_add_dir`

`{ profileId?, id, path }`: lets a chat session work in one more folder, as claude's own `/add-dir` does, now and whenever it starts again. `path` may start with `~`, or be relative to the folder the session works in. Returns the full path.

### `open_session_folder`

`{ profileId?, id, with }`: opens the folder the session works in on the computer Mandor runs on, `with` its `"editor"` or `"terminal"` from Settings.

### `set_viewing`

`{ clientId, ids, focused? }`: the sessions this client shows now (replaces its last report; `[]` clears it). Mandor's idle auto-suspend (Settings) never suspends a session a client shows. Send it whenever what you show changes, and again at least once a minute while it stays: a report older than 3 minutes stops counting, so a phone that sleeps doesn't keep sessions alive forever.

`focused: true` says the user is at this client now (a desktop window with the keyboard, not a phone): Mandor then sends no desktop notifications, and no pushes unless `pushWhileFocused` is on. It ends the same way, so report again when that changes.

Use `clientId` as given to `/ws`, or `<clientId>:<anything>` for several views in one client; closing the socket clears them all.

### Status

Mandor works out each live session's status itself and pushes changes as `session-status`. A session becomes `needs-attention` when a turn ends or claude asks something, and stays so until any client acknowledges it with `ack_attention { id }`. Send that when the user opens the session, or while it is on screen (so not from a backgrounded app), and every client's dot clears. The desktop window rings its sound on the move into `needs-attention`; a client that wants its own alert does the same.

### Notifications

Mandor sends desktop notifications and Web Push itself. A push payload is `{ title, body, sessionId, kind }`; `sessionId` is null for approvals, and `kind` is `question` (a session asks something or rings its bell), `approval` or `done` (a chat turn finished). Muted sessions send nothing. Two settings (`settings_update`) change when they go out, both off by default:

- `notifyTurnDone`: also notify when a chat turn finishes. The body is the first line of the reply, which limit was reached, or `Stopped with an error`. Not sent when the user stopped the turn, or when a question is still open.
- `pushWhileFocused`: push to devices even while the desktop window is focused. Desktop notifications still wait until it isn't.

Questions and approvals are pushed at once. A `done` push waits a minute, and isn't sent when its session works or asks something again by then, or the user is back at a client. Several that are due together go out as one: `title` is then `3 sessions finished`, `body` has their names and `sessionId` is the one that finished last.

When a push service answers 429, Mandor sends it nothing until its `Retry-After` is over, or for a growing time of up to an hour when it names none, and never for longer than a day. Questions and approvals of that time are kept, the newest 20 for each device and one for each session, and sent afterwards if they are still open. `done` pushes aren't kept, and a restart of Mandor loses what is kept.

- `push_public_key`: the key for the browser's `pushManager.subscribe`.
- `push_subscribe { subscription, name? }`: `subscription` is what the browser's `toJSON()` gives. `name` is what the list of devices calls this one; leaving it out keeps the name from before. Do this on each connection, as the user may have removed the device.
- `push_unsubscribe { endpoint }`
- `push_devices`: `{ devices, paused }`. A device is `{ id, name, service, added, seen, sent }`: the host of its push service, and when it was added, last subscribed and was last sent something, in ms since 1970. All but `id` and `service` can be null. `paused` lists the services that take nothing now, as `{ service, until }`. The endpoints aren't told, as anybody who has one can send to it.
- `push_remove { id }`: takes a device off the list.

The event `push-changed` (without a payload) says that `push_devices` may tell something else.

With the setting `messageWithoutAsking` (off by default), Mandor itself allows a chat session's request to use `mcp__mandor__send_message`, in every permission mode. Clients never see that request.

## Chat sessions

- `chat_open { id, profileId? }`: `{ history, snapshot, unsent }`, the replies of `chat_history` and `chat_snapshot` in one request, and the messages that were never sent (see below; an older Mandor leaves them out). `snapshot` is `null` when the chat isn't running. An older Mandor answers `unknown command`: ask for the two apart then.
- `chat_snapshot { id }`: `{ init, events, busy }`. `init` is claude's `system/init` event (model, tools, slash commands). `events` is the recent log (capped), each with `seq` (rising per session) and `at` (ms since epoch). Render from this, then apply `chat-event`s with a higher `seq`. The log leaves out `stream_event`, `system/thinking_tokens` and `system/commands_changed`: they arrive only live, without `seq`. A reply to a `get_settings` control request keeps only `response.applied`. A `stream_event` keeps only `type`, `event` and a non-null `parent_tool_use_id`, without token `usage` or thinking `signature`. Claude's own `user`, `assistant`, `result` and `system/init` events, live and in the log, come without what no client needs: `session_id`, `uuid`, `request_id`, `timestamp` (`at` says it) and fields that are `null`; of a message only `id`, `role` and `content`; of an `init` only plain values, `mcp_servers` and, until the snapshot's `init` has the commands, `slash_commands`; of a `result` only plain values, and the text in `result` only if the turn failed. A tool result or thought with a `parent_tool_use_id` comes without its content, and so does a message with `isMeta`, or with `isSynthetic` but not `isReplay`. `rate_limit_event`, `tool_progress` and the `system` events about hooks and the progress of tasks are live only too. The log holds at most 5000 events and 7 MiB. Before those come the older events that still hold: permission prompts without an answer, messages that still wait, and the newest of the list of background tasks, the `system/init` and `status`, the replies about settings, context and MCP servers, and the message sent last. So the conversation can start in the middle of a turn: a tool result whose call isn't there belongs to what was left out.
- `chat_history { id, profileId? }`: older events from the transcript, before what the snapshot holds. At most 600, and fewer when they are long: `chat_open` stays near 9 MiB, but allow for more.
- `chat_image { id, toolUseId?, path?, profileId? }`: `{ mediaType, data }` (base64) or `null`. Events carry a tool result's image as a bare `{ "type": "image" }`; fetch it by its `toolUseId`. With `path` instead, the image the latest `Read` of that exact path returned, for a reply that embeds `![...](/local/path.png)`. Both read only the session's transcript, never the disk.
- `chat_location { id, cwd }`: `{ cwd, branch }`, where a running chat's claude works and the git branch there. `cwd` in the request is the session's own folder, the answer when the chat isn't running. A new worktree counts as soon as claude has made it, before the first turn.
- `session_worktree { id, profileId? }`: `{ path, branch, dirty }` of the linked worktree a session last worked in, or `null`. Read from the transcript, so it also answers for suspended and terminal sessions.
- `chat_status { id, profileId? }`: `{ busy, seq, waiting, lastReply }`, a cheap poll.
- `chat_send { id, text, images? }`: sends a user message. While claude is busy it queues: its `mandor_user` event then has a `queued` number besides its `uuid`, and a `mandor_delivered` event names the numbers claude has taken in.
- A session can have itself compacted with the session tool `compact_session`. Mandor then sends `/compact` once the turn has ended, and after it the message the session left for itself, if any. Both are `mandor_user` events whose text holds `[Mandor: message from this session itself, not from the user`: don't show them as the user's. An `interrupt` without `send_now` drops what hasn't been sent yet.
- `chat_queued_images { id, uuid }`: the full images of a message that waits or was never sent, as `chat_send` takes them.
- `chat_unsent_send { id, uuid, profileId? }`: sends an unsent message, starting the session if needed. It fails when the message was already sent or removed. The `mandor_user` event has the same `uuid`.
- `chat_unsent_remove { id, uuid, profileId? }`: removes an unsent message, also to take it back for editing: fetch its images before.
- `chat_bash { id, command }`: runs a shell command in the session, as `!` does in the CLI.
- `chat_control { id, request }`: sends a stream-json control request (for example `{ "subtype": "interrupt" }` to stop the turn). Returns its request id.
- `chat_permission { id, requestId, response }`: answers a permission prompt, a `control_request` event with `request.subtype == "can_use_tool"`. `response` is `{ "behavior": "allow", "updatedInput": <the tool input> }` or `{ "behavior": "deny", "message": "..." }`. Every client then gets a `mandor_resolved` event for that `request_id`.

A message that still waits when claude ends (a restart, a crash, a suspend, another view) is **unsent**: `{ uuid, text, images, at }`, with small previews or `null` in `images`, and `at` in ms since epoch. The list is in order. Mandor keeps it on disk until each is sent or removed, or the session is closed. Only a session that goes on after a `cutOff` sends them by itself, after Mandor's own message; otherwise they stay until the user decides.

Events are claude's stream-json messages (`system`, `assistant`, `user`, `result`, `control_request`, `stream_event`, ...) plus Mandor's own (`mandor_*`). The protocol belongs to the claude CLI and can change between versions: skip types you don't know.

## Terminal sessions

- `running_ptys`: live terminal sessions with `idleMs`, `status`, `title`.
- `write_pty { id, data }`: input (or send it over the socket).
- `resize_pty { id, cols, rows, clientId }`: the client's size. The session takes the size of the client that last claimed it (`claim_control { id, clientId }`).
- `pty-output` carries everything claude prints, including the screen redraw after a resize.

## Approvals

- `pending_approvals { profileId? }`: approvals still open (for a client that connected after the `approval-request`).
- `approval_reply { id, approved }`: the first answer wins.

## Sidebar edits

Each is one small change, saved at once and sent to every client as `store-update`. A bad argument fails the whole call and changes nothing. All take `profileId?`.

- `session_update { id, patch }`: `patch` holds any of `name` (non-empty), `groupId` (a group id, or `null` for ungrouped), `muted`, `noSuspend`, `wantYolo`, `continueAfterRestart` (true or false). `wantYolo` applies from the next start; `session_restart` applies it now.
- `session_move { id, groupId?, beforeId? }`: into that group (none = ungrouped), just before session `beforeId` (which must be in that group), or else last in it.
- `group_create { name?, dir? }`: returns the new group. A taken name gets a number (`Web 2`). `dir`: sessions started in this folder join the group.
- `group_update { id, patch }`: any of `name`, `dir` (a folder or `null`), `model` (a model, `""` for claude's own default, `null` for the default model setting), `namePrefix`, `worktree`, `collapsed`.
- `group_move { id, beforeId? }`: just before group `beforeId`, or else last.
- `group_delete { id }`: its sessions stay, ungrouped.
- `detect_editors`, `detect_terminals`: `[{ name, command, icon }]`, the known ones installed on the Mandor machine, for the settings `editorCommand` and `terminalCommand`.
- `settings_update { patch }`: each key replaces that setting; keys not in `patch` stay. Setting names and values are those Mandor's own window uses (see `settings` in `get_store`).

## Other machines

Another Mandor reaches this one through this API with this machine's token (set under Settings, Machines there). A session tool call that names a machine (`machine`) is sent here as:

- `peer_tool { tool, args, from: { host, session, name, yolo }, profileId? }`: runs the session tool `tool` (`create_session`, `send_message`, `read_session`, `list_sessions`, `resume_session`, `suspend_session`, `close_session`) with `args`, as session `from.session` on machine `from.host` (its own name for itself). Returns `{ text }`, what the tool returns. Messages and new sessions say which machine the caller is on, named as it is set up here, so a reply can be routed back. The approval for creating or closing sessions was asked on the calling machine, so none is asked here. A `machine` in `args` is ignored: a call isn't forwarded again. `compact_session` is refused: a session only compacts itself.

A client of this Mandor can show those machines' sessions too, without knowing their addresses or tokens:

- `machines_list`: `[{ id, name, url, host, hasToken }]`, the machines set up here.
- `machine_save { machine: { id?, name, url, token? } }`: adds a machine, or changes the one with `id`, and returns it as in `machines_list`. It is saved only if it answers at `url` with `token`. Leave `token` out to keep the saved one; a new address needs it again. Never print the token: it gives full control of that machine.
- `machine_delete { id }`.
- `machine_check { id }`: `{ host, version, build }` as its `app_info` tells them if it can be reached, else an error that says why.
- `machine_invoke { machine, command, args? }`: runs `command` of this API on machine `machine` (its `id`) and returns its result, or its error. Commands starting with `machine` are refused: a call goes one machine far.
- `machine_upload { machine, path }`: copies the file `path` of the Mandor machine to machine `machine`, up to 50 MB, and returns its path there. Save a client's own file with `/api/upload` first.
- `machine_resize { machine, id, cols, rows, claim? }`: `resize_pty` for a terminal session on machine `machine`, after `claim_control` when `claim` is true. Use it rather than `machine_invoke` with a `clientId` of your own: the size then goes when the connection to that machine does.

Their events come over the client's own socket, for the machines it names:

```json
{"machines": {"watch": ["<machineId>"], "show": [{"machine": "<machineId>", "session": "<sessionId>"}]}}
```

Each message replaces the last, and ends with the socket. Mandor answers with `{"event": "machines", "payload": {"watch": [...], "show": [...]}}`, connects to the machines someone watches, and sends:

| Event | Payload | Meaning |
| --- | --- | --- |
| `machine-link` | `{ machine, connected, error }` | The machine came within reach or went out of it. Sent at once if already known. `error` says why, for a person. On `connected`, reload its `session_list`. |
| `machines-changed` | `{}` | A machine was added, changed or removed: read `machines_list` again. Sent to every client. |
| `machine-event` | `{ machine, event, payload }` | One of that machine's events (see Events). `chat-event` and `pty-output` only for the sessions in `show`. |

## Starting and stopping it

`mandor serve` runs Mandor in the foreground, `mandor start` in the background, and `mandor service on` with the computer. `mandor status` prints its address with the token. `mandor new` starts a session in the default profile, as `session_create` does. `status`, `new`, `start`, `stop` and `restart` act only on the Mandor that uses the same data folder: they compare `instance` with the one in its `running.json`, and refuse when something else answers at the port.

## Store

`get_store { profileId? }` returns the profile's saved state: `sessions`, `groups`, `settings`, `rev` and more. Change it with the `session_*`, `group_*` and `settings_update` commands.

## Other

- `list_sessions { profileId? }`: resumable transcripts on disk (the Resume picker). Unnamed runs of claude by a script are left out.
- `browse_dir { path?, files? }`: `{ path, parent, entries: [{ name, path }], files: [{ name, path }], missing }`, the subfolders of `path` (default home, and `~` stands for it), for picking a `cwd`. With `files`, a list of endings such as `["mp3"]`, also the files that have one. `missing` is true when there is no such folder; the home folder is listed then.
- `create_dir { path, name }`: makes the folder `name` in `path` and returns its path.
- `recent_dir_forget { profileId?, path }`: takes `path` off `recentDirs` in the store.
- `POST /api/upload?token=&name=<file>` with the raw bytes: saves a file on the Mandor machine and returns `{ path }`, to reference in a message.
- `app_info`: `{ version, build, description, host, instance, window }`; `build` is the number of the build, which tells two of the same version apart (null or absent when it isn't known), `host` is the machine's name for itself, `instance` is another one at each start (absent before 0.13), and `window` is always false: it is kept for older clients.
- `get_profiles`.
- `update_available`: true when a newer Mandor is installed than the one running. `restart_app` starts that one, which stops every session.
- `restart_when_idle { on? }`: with `on` true Mandor restarts once no session has been busy for ten seconds, with false it no longer waits. Returns `{ on, busy }`, where `busy` has the ids of the sessions in the way, of any profile: those that work, wait for an answer, have background tasks or are incognito. Without `on` it only tells. The setting `updateWhenIdle` has Mandor do this by itself after an update is installed.
- `remote_config`: `{ enabled, port, bindLan, address, phoneAddress, token }`, how this very API is reached; `address` is where a phone does so, when the user named one (since 0.13, `""` otherwise); `phoneAddress` is that one, or this computer's in the local network when that is let in (since 0.13, `""` when a phone can't reach it); `token` only says whether one is set. `remote_config_update { patch }` changes the fields named in `patch` (here `token` is the new token; there always has to be one) and returns the same. It takes effect when Mandor restarts, and refuses to open to the local network without a token.

The full command list is the `dispatch` match in `backend/src/webserver.rs`.
