<div align="center">

<img src="package/icons/128x128.png" alt="Mandor" width="96" height="96" />

# Mandor

**One home for all your `claude` sessions: in a window, in a browser and on your phone.**

<br />

<img src="docs/screenshot.png" alt="The Mandor window: a sidebar of grouped sessions beside a conversation in which claude asks to run a command" width="900" />

</div>

Mandor runs many [Claude Code](https://code.claude.com) sessions side by side. It starts the
`claude` you have installed, with your login, settings, tools and `~/.claude`, and shows each
session as a conversation: replies, tool use, changed lines, and what claude wants to ask you. The
sessions run in the background, so you can close the window, or walk away with your phone, and
carry on where they are.

> **Status:** a daily driver. I've used Mandor every day since July 2026, on
> **Fedora Linux** and **macOS**. Version 0.13 replaced the window and the page with new ones, and
> took the sessions out of the window's program.

## Why Mandor

I built this for my own working day. My work is spread across separate repos
(backend, frontend, research), and a single ticket usually spans more than one of
them: one touching both BE and FE means two sessions, in two repos, at two
different stages. Running that in plain terminal tabs gets unwieldy fast: you
lose track of which session is in which repo, which one is waiting on you, and
which one you were about to resume.

Mandor puts them all in one sidebar, tells you which one needs you, and lets you
answer from wherever you are.

It stays close to the real thing: it runs the genuine `claude` program and shares its sessions, so
`claude --resume` in a terminal finds the same ones. Any session can also be switched to a plain
terminal running the interactive CLI, for what a conversation view can't do.

## Features

- **Sidebar**: sessions in groups, usually one per repository. Drag to reorder, rename with F2,
  search, and see at a glance which are working and which need you.
- **Permission requests and questions** sit right above the message box, with the command or the
  change in question.
- **New and resumed sessions** in any folder, optionally in a git worktree of their own, with a
  model, without permission requests, or incognito (nothing is saved). A group can set the folder,
  model and name prefix for its new sessions.
- **Browser and phone**: the same interface as a web page, over Tailscale, an SSH tunnel, a
  Cloudflare tunnel or your own network, always behind a token. It installs to a phone's home
  screen and sends push notifications.
- **Several computers**: connect Mandor on one computer to Mandor on another, and their sessions
  are in the same sidebar.
- **Sessions work together**: each gets tools to start a session in another group, message it, read
  it or close it. You approve what matters.
- **Attention**: a list of what needs you, desktop notifications and a sound.
- **Background tasks, context, usage and MCP servers** of a session, one press away.
- **Split view** of up to four sessions, and sessions in windows of their own.
- **Suspend**: stop an idle session's `claude` to free its memory, by hand or after some hours. It
  resumes when you write to it. Pin the ones that must keep running.
- **Profiles**: separate Claude accounts, each with its own sessions.
- **Open the folder** in the editor or terminal you use.
- **Themes**: neutral dark and light, Catppuccin, or your own colours.

## Install

Mandor starts `claude` from your `PATH`, so make sure that it runs in a terminal first. Then get a
package from the [latest release](https://github.com/otezz/mandor/releases/latest), or build one
yourself, below.

**Linux** (x86_64 and arm64):

```bash
sudo dnf install ./mandor-*.x86_64.rpm    # Fedora
sudo apt install ./mandor_*_amd64.deb     # Debian, Ubuntu
```

**macOS 13 or later** (Apple silicon and Intel): open `Mandor_*_universal.dmg` and drag Mandor to
Applications. The app isn't notarized by Apple, so macOS refuses to open a downloaded one until you
clear its mark, again after each update:

```bash
xattr -dr com.apple.quarantine /Applications/Mandor.app
```

For `mandor` in a terminal, link it once from a folder in your `PATH`:

```bash
sudo ln -s /Applications/Mandor.app/Contents/MacOS/mandor /usr/local/bin/mandor
```

There is no Windows version.

**Privacy prompts on macOS.** Mandor itself never reads your photos, contacts or folders. But macOS
counts everything that programs in a session do as done by Mandor, so when a command there reaches
your Photos library or Documents folder, the prompt names Mandor. macOS remembers the answer for one
signature of the app. A build without a stable signature looks like a new app after every update, so
the prompts come back. To clear the answers and be asked again:

```bash
tccutil reset Photos com.otezz.mandor   # or All, to reset every kind
```

## Use

Open Mandor from your apps, or with `mandor`. It starts in the background if it isn't running, and
keeps running when you close the window.

```bash
mandor                    # open the window
mandor start              # start in the background, without the window
mandor new < brief.md     # start a session in this folder, with that as its first message
mandor status             # whether it runs, its address, and a QR code for your phone
mandor address <url>      # where your phone reaches it, such as a tunnel's https address
mandor service on         # start with the computer, before you log in (Linux) or at login (Mac)
mandor stop               # stop it, and every session's claude with it
mandor serve              # run here until Ctrl+C, as on a server
```

The address from `mandor status` contains the token, so keep it to yourself. Mandor listens on
`127.0.0.1:7420`. For your phone, put something you trust in front of it (`tailscale serve`, a
tunnel), or let your own network in with `mandor serve --lan` or the settings.

`mandor new` is for scripts, git hooks and editors too. It prints the new session's id, and `mandor
--help` lists its options. It ends with 3 when Mandor isn't running, and with 1 when it refuses. A
message that isn't given with `--prompt` is read from standard input, so give a hook one or the
other. The session asks for permission as any other does.

After an update, Mandor offers to restart. Its sessions stop then and can be resumed. It can also
wait until no session is busy: choose that when it asks, run `mandor restart --when-idle`, or turn
on "Restart for updates by itself" in the settings under About.

Other programs can use the same interface as the window and the page: see [docs/api.md](docs/api.md).

## Build from source

You need Rust, [Bun](https://bun.sh), the `wasm32-unknown-unknown` target and `wasm-bindgen` in the
version that `native/Cargo.lock` names:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --locked --version 0.2.129

package/linux.sh rpm      # or deb; needs rpmbuild or dpkg-deb
package/mac.sh app        # or dmg
```

Each prints where the package is. Set `MANDOR_BUILD` to build in another folder than `target/`.

On a Mac, sign with a stable identity, so that macOS keeps your privacy answers across builds. An
Apple Development certificate (a free Apple ID works) or a self-signed one will do. For the latter:
Keychain Access, Certificate Assistant, Create a Certificate, named for example "Mandor Local
Signing", with Identity Type "Self Signed Root" and Certificate Type "Code Signing". Then:

```bash
APPLE_SIGNING_IDENTITY="Mandor Local Signing" package/mac.sh app
```

## Develop

```bash
bun install          # Prettier, and the format check before each commit
bun run dev          # the backend with data of its own, at port 7431
bun run test
bun run fmt
```

- `backend/`: the `mandor` program. It runs the sessions and serves the page and the API.
- `native/`: the window, the page and the phone apps, from one interface in `native/ui`. See
  [native/README.md](native/README.md).
- `package/`: the packages for Linux and the Mac.
- `design/`: how it should look.

## Credits

- [Rune](https://github.com/anomalyco/rune) (MIT) draws the interface, everywhere.
- [`portable-pty`](https://github.com/wezterm/wezterm) and
  [`alacritty_terminal`](https://github.com/alacritty/alacritty) run and show the terminal view, and
  [`axum`](https://github.com/tokio-rs/axum) serves the page and the API.
- Fonts: [Inter](https://rsms.me/inter/) and [JetBrains Mono](https://www.jetbrains.com/lp/mono/)
  (both OFL).
- Notification sound: ["Film special effects, short digital notification
  alert"](https://pixabay.com/sound-effects/film-special-effects-short-digital-notification-alert-440353/)
  from Pixabay, under the [Pixabay Content License](https://pixabay.com/service/license-summary/).

## This is one person's workflow: fork it

Mandor is shaped end to end by how *I* work: the grouping, the defaults, the
keyboard shortcuts, what gets a notification, what doesn't. That's the point:
it's a tool I use, not a product trying to suit everyone.

So if something here doesn't fit your style, don't wait on me: **fork it and make
it yours.** That's the intended outcome, and the GPL-3.0 license guarantees you
can. Issues and PRs are welcome too, but a fork that fits your day beats a
feature request that half-fits mine.

## License

[GPL-3.0](LICENSE). Mandor is an independent project and is not affiliated with
or endorsed by Anthropic.
