# Mandor

A fast, light desktop GUI for managing **real `claude` sessions**, each in
one of two views:

- **Chat view (the default):** `claude -p` over stream-json, rendered as
  messages and tool cards (`chat.rs`, `ui/chat.js`). Easier to read and to use
  on a phone or a slow connection.
- **Terminal view (the fallback):** the *real* interactive `claude` CLI in a
  pseudo-terminal (PTY), rendered with a terminal emulator. Full CLI fidelity:
  native permission prompts, slash commands, themes, `--remote-control`.

The GUI is the chrome + session management: a sidebar of sessions (new/resume,
groups, drag-to-reorder). A session can switch between the two views.

## Stack

- **Tauri v2** (Rust backend). PTYs via **`portable-pty`** (wezterm's crate).
- **Frontend: vanilla JS + CSS, no bundler, no build step.** Terminal rendering
  via **`xterm.js`**, vendored into `ui/vendor/` — served as-is, CSP-safe.

## Hard constraints

- **Performance comes first.** The UI is vanilla JS/CSS today, served from
  `ui/` without a build step, but the old no-framework rule is gone: a toolkit,
  a build step or a native UI is fine when it measurably helps (a native UI
  spike is under way). Vendored libraries live in `ui/vendor/` as local files
  (no CDNs); everything must stay CSP-safe (local/inline only: a strict CSP
  blocks external hosts).
- **Prefer `bun`** over npm for JS deps/scripts.
- Reuse existing patterns/helpers before adding new ones; make minimal, focused
  changes; keep comments minimal and self-explanatory.

## Architecture

- `src-tauri/` — Rust: a `pty` module owns per-session PTYs (spawn interactive
  `claude` in a chosen cwd, stream output, accept input, resize, close). A
  `chat` module runs chat-view sessions (`claude -p`, stream-json in and out).
  A `sessions` module discovers resumable sessions from the on-disk transcripts.
- `ui/`: served as-is (`index.html`, `app.js`, `chat.js`, `styles.css`,
  `vendor/`). A session sidebar; one chat view or `xterm.js` terminal per
  session; switching shows the active session's view.
- Sessions live in the **shared** Claude store — `~/.claude/projects/<cwd with
  '/' and '.' turned into '-'>/<session-id>.jsonl` — so `claude --resume <id>`,
  Mandor, and the real CLI all see the same sessions. Session discovery (for the
  resume picker) reads cwd + a first-message preview from those transcripts.

## Development

```bash
bun run dev                             # dev app (own identifier/config namespace + amber titlebar; Rust auto-rebuilds, Ctrl+R reloads UI)
bun build ui/app.js --target=browser    # syntax-check the frontend after edits
cargo check --manifest-path src-tauri/Cargo.toml
```

- After a **frontend** change: syntax-check with the `bun build` line, then
  Ctrl+R in the running app.
- After a **backend** (Rust) change: the dev server auto-rebuilds.

## Formatting

- **Rust → `cargo fmt`** (rustfmt defaults). **Frontend → Prettier** (defaults)
  over `ui/`, with `ui/vendor/` ignored.
- Scripts: `bun run fmt` / `bun run fmt:check`. A committed `.githooks/pre-commit`
  runs `fmt:check`, wired via `core.hooksPath` from a `package.json` `prepare`
  script (no Husky). `.editorconfig` covers editors.

## Release build

```bash
bun run tauri build --bundles deb
```

On macOS, sign local builds with a stable self-signed identity from the login
keychain, so macOS privacy grants (Full Disk Access, folder access) survive
rebuilds — an ad-hoc signature changes every build and resets them:

```bash
APPLE_SIGNING_IDENTITY="Mandor Local Signing" bun run tauri build --bundles app
```

It is an env var, not `signingIdentity` in config, because CI has no such
certificate.

Bump `version` in **both** `tauri.conf.json` and `src-tauri/Cargo.toml` (and
`Cargo.lock` via `cargo update -p <pkg> --precise <v>`) before a rebuild. No
auto-update.

## Working agreements

- **Commit/push only when asked.** Before committing, self-review and run a
  **leak scan** of the diff for personal/employer identifiers and ticket codes.
  This repo reads your real `~/.claude` store at *runtime* (which may contain
  work paths) — that's fine, but never *hardcode or commit* those; use neutral
  placeholders in committed code, tests, docs, and commit messages.
- **Never run `sudo` directly** — hand the user the command to run themselves.
- After a `.deb` build, print the full copy/paste reinstall line.
- **Think twice, code once**; fix root causes not symptoms; verify before
  claiming done (run the build/command; report what you observed).

## Hard-won lessons (READ THIS — they bite)

1. **Blocking work in a Tauri command freezes the UI/IPC.** A *sync* command that
   runs a subprocess or network/fs call blocks the main thread, and the *next*
   `invoke` stalls for that whole duration — it presents as lag everywhere.
   **Make such commands `async` and run the blocking part in
   `tauri::async_runtime::spawn_blocking`.** PTY reads MUST be on a dedicated
   thread, never the main thread.
2. **PTY output is a high-frequency stream — batch it.** Don't emit a Tauri event
   per read; coalesce (buffer a few ms or up to N KB, then emit once). WebKitGTK
   IPC cost is dominated by per-message overhead; a chatty stream janks. Emit
   **bytes** (base64) so partial UTF-8 isn't corrupted — `xterm.write()` accepts
   byte chunks.
3. **Keep only the active view heavy in the DOM.** One xterm instance per
   session, but only the active terminal attached/visible; detach/hide inactive
   ones so switching stays cheap.
4. **Two session kinds; the terminal is the fallback.** New sessions default to
   the **chat view** (`chat.rs` + `ui/chat.js`): `claude -p` over stream-json,
   with permissions answered through `--permission-prompt-tool stdio`. It
   depends on the stream-json protocol, which the CLI can change without
   notice, so the **terminal kind** (interactive `claude` in a PTY, full CLI
   fidelity) must keep working: a setting switches the default back, and any
   session can switch kinds from its menu. Terminal-only for now: incognito.
   In the chat view, don't reimplement CLI behaviour that stream-json already
   exposes; for anything it can't express, the terminal is the answer.
5. **Reconnect on reload.** On a webview reload the Rust backend and its PTYs
   survive; reconnect the frontend to running PTYs (reuse the session id so
   events keep routing) rather than rebuilding cold.
6. **A test copy must not reach the real Mandor or claude.** Run it in its own
   network and process namespaces, and check that before anything that stops or
   kills: on a shared network a wrong port once ended the real one with all its
   sessions. Set `DISABLE_AUTOUPDATER=1`: claude installs its update under
   `XDG_DATA_HOME` but points the real `~/.local/bin/claude` at it. A debug build
   and any Mandor with another data folder set it by themselves.
