# Mandor

Runs and shows many **real `claude` sessions**. A backend without a window (`mandor`) runs them;
the window, a browser page and phone apps are clients of it, drawn from one interface.

Each session has one of two views:

- **Chat view (the default):** `claude -p` over stream-json, shown as a conversation.
- **Terminal view (the fallback):** the interactive `claude` CLI in a pseudo-terminal (PTY). It is
  frozen: fixes only. What still sends people to it belongs in the chat view.

## Architecture

- `backend/`: the Rust program `mandor`. `cli.rs` has its commands, `service.rs` the systemd user
  service, `webserver.rs` the HTTP and WebSocket API (the `dispatch` match is the full list of
  commands), `chat.rs` and `pty.rs` the two kinds of session, `sessions.rs` finds resumable ones,
  `store.rs` keeps the shared state, `mcp.rs` and `session_tools.rs` are the tools that sessions
  get, `machine_link.rs` reaches other computers.
- `native/`: the clients, drawn with Rune. Everything on screen is in `native/ui`; `desktop/`,
  `web/`, `android/` and `ios/` are thin. Read `native/README.md` before changing it.
- `package/`: builds the packages. `native/web/dist` is the packed page, built into the backend.
- `docs/api.md` describes the API, which other apps use too: keep it true, and don't break it.
- `design/README.md` and `design/mockup.html` are the agreed look.
- Sessions live in the **shared** Claude store, `~/.claude/projects/<cwd with '/' and '.' turned
  into '-'>/<session-id>.jsonl`, so Mandor and the real CLI see the same ones.

## Hard constraints

- **Performance comes first**: 0% CPU while idle, no endless smooth animations.
- **One interface**: build from `native/ui/src/components`, never style in a view.
  `native/ui/tests/ui/consistency.rs` checks it.
- Rune is pinned to an exact commit. Move it on purpose, in a commit of its own.
- It must keep building on Linux, on a Mac, for a browser and for both kinds of phone.
- Prefer `bun` over npm. Reuse existing helpers, make minimal and focused changes, keep comments
  minimal.

## Development

```bash
bun run dev        # the backend with its own data, at port 7431 (build the page first)
bun run test       # both test suites
bun run fmt        # cargo fmt and Prettier; the pre-commit hook checks it
cargo clippy --manifest-path backend/Cargo.toml --all-targets    # stays free of warnings
cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets
cargo check --manifest-path native/Cargo.toml -p mandor-web --target wasm32-unknown-unknown
```

`native/web/dist` must exist to build the backend: `native/README.md` tells how the page is made.

## Release build

```bash
package/linux.sh rpm      # or deb; ends with the package's name
APPLE_SIGNING_IDENTITY="Mandor Local Signing" package/mac.sh app
```

Build it in the same folder and with the same `MANDOR_BUILD` each time: release builds are
incremental, and one from another worktree optimises all of Mandor's own code again.

A stable identity keeps macOS privacy grants across builds; an ad hoc signature resets them. The
version is in `backend/Cargo.toml` (and its `Cargo.lock`); the package's release number is the count
of commits. A pushed `v*` tag has GitHub build and attach all packages
(`.github/workflows/release.yml`); a manual run only builds them.

## Working agreements

- **Commit/push only when asked.** Before committing, self-review and run a
  **leak scan** of the diff for personal/employer identifiers and ticket codes.
  This repo reads your real `~/.claude` store at *runtime* (which may contain
  work paths): that's fine, but never *hardcode or commit* those; use neutral
  placeholders in committed code, tests, docs, and commit messages.
- **Never run `sudo` directly**: hand the user the command to run themselves.
- After a package build, print the full copy/paste reinstall line.
- **Think twice, code once**; fix root causes not symptoms; verify before
  claiming done (run the build/command; report what you observed).

## Hard-won lessons (READ THIS, they bite)

1. **Blocking work in a command stalls every client.** Run subprocess, network and file work in
   `crate::task::spawn_blocking`. PTY and stream reads have threads of their own.
2. **Session output is a high-frequency stream: batch it.** Collect a few ms or some KB, then emit
   once. Terminal output travels as bytes (base64), so partial UTF-8 isn't corrupted.
3. **The chat view depends on claude's stream-json**, which can change without notice. The terminal
   view must keep working beside it. Don't reimplement what stream-json already tells.
4. **Clients come and go; sessions stay.** Whatever a client needs to rebuild its view, the backend
   keeps. Nothing important may live in one client only.
5. **Never take defaults for settings that can't be read.** Another Mandor may own the default port.
   Only stop or restart the one that `store/running.json` proves to be ours.
6. **A test copy must not reach the real Mandor or claude.** Run it in its own
   network and process namespaces, and check that before anything that stops or
   kills: on a shared network a wrong port once ended the real one with all its
   sessions. Set `DISABLE_AUTOUPDATER=1`: claude installs its update under
   `XDG_DATA_HOME` but points the real `~/.local/bin/claude` at it. A debug build
   and any Mandor with another data folder set it by themselves.
