# Mandor native

The clients of a running Mandor, drawn with
[Rune](https://github.com/anomalyco/rune). It talks to the remote API
(`docs/api.md`) only. `mandor` opens this window, and serves the same interface as a page. The look
is the one agreed in `design/README.md` and `design/mockup.html`.

- `ui/` (`mandor-ui`): everything on screen, with no platform code.
- `desktop/` (`mandor-native`): the window around it.
- `ios/` (`mandor-ios`): the same on an iPhone. `ios/simulator.sh` builds and starts it
  in a simulator. A debug build takes `MANDOR_URL` and `MANDOR_TOKEN` instead of asking.
  `MANDOR_DEMO=1` shows made-up sessions, `MANDOR_DEMO=long` a long conversation.
  There is no camera in it: `MANDOR_SCAN` has the codes that the scanner sees instead, and a picture
  for a message comes from its photos. `ios/touch/touch.sh`
  taps, types and swipes in it, and takes pictures. `ios/phone.sh` signs it
  and installs it on a paired iPhone, and `ios/renew.sh on` has this Mac do that again every
  fifth night, with the version installed last. `ios/share` is Mandor in the share
  sheet: it leaves what it gets in a folder that both can read, and opens the app.
- `android/` (`mandor-android`): the same on an Android phone (`android/build.sh`). Both
  phone programs only call `mandor_ui::phone`.

## Run

```bash
cargo build --release --manifest-path native/Cargo.toml
native/target/release/mandor-native
```

It finds the Mandor on this computer by itself, and starts it when it doesn't run. It is packed
together with Mandor: see `package/`.

| Variable | Meaning |
| --- | --- |
| `MANDOR_URL` | Another Mandor to talk to; needs its token too |
| `MANDOR_TOKEN`, `MANDOR_TOKEN_FILE` | An access token, or a `remote.json` with one |
| `MANDOR_READONLY=1` | Refuse every call that changes something |
| `MANDOR_PROGRAM` | The Mandor to start, when it isn't the installed one |
| `MANDOR_THEME` | A theme id, over the saved setting |

Pictures without a window or a Mandor, with made-up sessions:

```bash
mandor-native --scene sidebar --snap out.png --settle --size 1240x800
mandor-native --scene gallery --snap out.png --settle --size 1240x1000
```

## In a browser

The same interface as a page, which Mandor serves at `/`. It is built into Mandor, so it has to be
packed before:

```bash
native/web/build.sh                       # prints the folder with the page
bun native/web/pack.ts <folder>           # into native/web/dist, for the next build of Mandor
bun native/web/serve.ts <folder>          # or on its own: http://127.0.0.1:7430
```

`serve.ts` passes everything but the page's own files on to Mandor, which checks the token as it
does for its own page: open `http://127.0.0.1:7430/?token=...` once, a cookie does the rest. The
build needs the `wasm32-unknown-unknown` target and `wasm-bindgen` in the version of `Cargo.lock`.

- Not there: the tray, launch at login, and direct connections to other computers, which go
  through Mandor.
- It can be put on a phone's home screen. "Notify this device" in the settings has Mandor tell the
  browser what needs you while the page is closed. That needs https, and on an iPhone the home
  screen. Real delivery to a phone hasn't been tried with this page.
- The terminal's emulator is a copy of `alacritty_terminal` in `vendor/`, without the parts that
  start programs, which don't build for a browser.
- "Open in a new window" opens a tab. Drafts and the look are kept in the browser's own storage.
- Drawn with WebGPU over https or on localhost, where there is a graphics card for it, and on the
  processor otherwise.
- 25 MB to load, 6.9 MB when served with brotli. The first colored code loads another 0.2 MB.

## How the interface is built

- `theme.rs` derives the colour roles from a theme. A test compares them with
  `ui/tests/fixtures/theme-roles.json`.
- `style.rs` holds every size, text style and colour.
- `components/` holds the reusable pieces. A new look or state goes there.
- `views/` only puts components together.
- `gallery.rs` shows every component in every state.

`ui/tests/ui/consistency.rs` fails when a view sets a colour, text style, size or corner, when
a component brings its own colour, or when a component is missing from the gallery.

## Rune

Rune has no releases, so `Cargo.toml` names an exact commit. Move it on purpose, in a commit
of its own, and repeat the measurements below. The first download is about 340 MB.

Its API is listed in `docs/api-index.md` in its own repository.

## What is done

- [x] Themes: colour roles, sizes, built-in and custom themes
- [x] Sidebar: row states, groups, project tiles, All, Active, Recent, search, "needs you"
- [x] Sidebar: other machines, other profiles
- [x] Title bar drawn by the app, with the window's buttons in it
- [x] A color for the title bar, kept for each window
- [x] `/btw`: a question on the side, which stays out of the conversation
- [x] Header and conversation
- [x] Message box, permission requests, questions, plan approval
- [x] New session (also incognito) on a page of its own in place of the session; resuming an earlier one in a dialog
- [x] Right click on text and text fields: copy, cut, paste, links, copy a whole message; code blocks
      have a copy button
- [x] A `!` command for the shell is marked as one in the message box
- [x] Terminal view, and switching a session between the two views

- [x] Session menu: rename, move to group, open in editor or terminal, copy id, remote
      control, mute, pin (never suspended for idling), YOLO mode, switch view, suspend, close
- [x] Group menu: new, rename, delete, folder it collects, new session here
- [x] Drag to reorder sessions and groups, and between groups; on a phone by holding the row first
- [x] The 5-hour and weekly limits above every page on a phone
- [x] Background tasks: in the sidebar, and listed from the session's header (chat view only)
- [x] Split view (up to four sessions, from the session menu) and tiled groups; what was side by
      side and still runs is so again the next time
- [x] Find in a conversation (Ctrl+F, or the menu at its top), also in what is folded away
- [x] Message box: images and files (paste, drop, pick, copy to another machine), slash command
      suggestions, prompt suggestion, send now and withdraw for queued messages, which stay as not
      sent when the session stops
- [x] Background tasks, `/mcp`, `/usage` and context
- [x] A session that a usage limit stopped goes on once it resets (a setting, off at first)
- [x] A session that a restart or a crash cut off goes on afterwards (a setting, off at first)
- [x] Pictures: those sent, returned by tools and shown in replies, and each one large
- [x] Approval requests from sessions
- [x] Dialogs: close (with its worktree), quit, restart after an update
- [x] Notifications on an Android phone while the app is closed ("Notify this device" under "This
  phone"): an app such as ntfy receives them and passes them on (UnifiedPush), encrypted by Mandor
  for this phone alone. Pressing one opens its session, and the session on screen makes none. Not on
  an iPhone, as that needs a paid Apple account.
- [x] The devices that get notifications, which of their services takes none now, and until when
- [x] Notifications: Mandor sends them, and holds them back while this window has the focus. The
      window plays the bell; the sound can be chosen and tried. On Linux, pressing one opens its
      session in this window, which comes to the front where the desktop lets it
- [x] What needs you: a list in the title bar and the sidebar's footer, a line across the window
      while Mandor can't be reached, limits and MCP servers in view under the message box
- [x] Settings: general, appearance (theme, custom themes), sessions, notifications, groups,
      profiles, machines, claude executable, remote access (Mandor never tells the token)
- [x] A link is dragged out of a reply to another program, such as a browser, and so is selected text,
      with a label of its first words under the pointer
- [x] The folder and branch under the session's name; a press opens the folder in any editor
      or terminal found, and the one used last has a button of its own
- [x] Folder picker: typed and pasted paths, new folders, recent ones, on other machines too
- [x] Take over a terminal's size ("Fit to this window" in the session menu)
- [x] Zoom and the other keyboard shortcuts: Ctrl (Cmd on the Mac) with `+`, `-`, `0`, `,` for
      settings, `F` to find, `N` for a new session, `B` for the sidebar; F2 or a double press renames in place; Alt with the up
      and down arrows goes to your previous and next message; Tab and the arrows
      reach every control
- [x] Tray, starting with the computer, one main
      window at a time
- [x] A session, a machine or a profile in a window of its own, each a program of its own
      (`MANDOR_WINDOW`)

Different on purpose: a suspended session opens without starting claude, which starts when something
is sent. No costs are shown. Mandor saves nothing of an incognito session, so it can't be muted,
moved or restarted. The window's size comes back everywhere, its place not on Wayland.

The terminal view is a rarely used fallback, so it stays as it is and only gets fixes: no find,
copy on select or font choice of its own. What still sends people to it belongs in the chat view.

## Measurements

Taken before the interface was built, with the same long transcript (600 entries) in each.
PC: Linux, NVIDIA, 120 Hz.

| | Rune | GPUI | WebKit window |
| --- | --- | --- | --- |
| Chat scroll, 30 px a frame | 120 fps after the first second (about 60 in it) | 119 fps, p99 9 ms | 63 fps (60 Hz cap) |
| Terminal typing, key to view, p50 / p95 | 9.4 / 9.6 ms | 9.3 / 9.6 ms | 19 / 25 ms |
| Memory (PSS) | 96 MB | 108 MB | 148 MB, plus the main process |
| Idle CPU | 0% | 0% | 1.3% |

On the Mac (Apple silicon, 60 Hz) only the GPUI trial was measured: 60 fps, 111 MB, 0.2%
idle, first frame 140 to 210 ms. The GPUI trial is in the history before this restructure.

After the conversation was built (release build, Linux PC, `--scene long`, about 6,000 entries):

| | Conversation of 6 entries | Of 6,000 entries |
| --- | --- | --- |
| Building a frame while scrolling, p50 / p95 | 0.5 / 1.3 ms | 0.7 / 1.6 ms |
| Memory (PSS) | 93 MB (real client) | 72 to 104 MB |

Idle CPU is 0% (no ticks in 15 s) with nothing working, and about 0.5% while a session
works, for the stepped mark in the sidebar.

With the terminal view built (release build, Linux PC): 105 MB (PSS) with a terminal shown, and
the same 0.5% while a session works. A typed key is back from the session within one frame
(16.7 ms), which is as finely as the offscreen loop can tell; the trial above timed a window.
