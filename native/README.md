# mandor-native (GPUI trial)

A separate GPUI client of a running Mandor's remote API (`docs/api.md`): a live
session sidebar, terminal sessions drawn by its own grid renderer over
`alacritty_terminal`, and chat sessions as a virtual list of gpui-component
markdown. The Tauri app is untouched.

```bash
cargo build --release                       # alacritty_terminal core
ZIG=/path/to/zig-0.17 cargo build --release --features ghostty   # adds libghostty-vt
MANDOR_URL=http://127.0.0.1:7431 MANDOR_TOKEN_FILE=<remote.json> ./target/release/mandor-native
```

Environment: `MANDOR_URL`, `MANDOR_TOKEN` or `MANDOR_TOKEN_FILE`, `MANDOR_SESSION`
(open at start), `MANDOR_READONLY=1` (refuse every write), `MANDOR_TERM_CORE=ghostty`,
`MANDOR_WINDOW=1500x950`. Test hooks: `MANDOR_AUTOTYPE`, `MANDOR_DUMP_SECS`,
`MANDOR_CYCLE_SECS`, `MANDOR_CHAT_SEND`, `MANDOR_CHAT_ANSWER=allow|deny`,
`MANDOR_CHAT_STOP_SECS`, `MANDOR_CHAT_BENCH=<secs>`, `MANDOR_CAPTURE=<file>`.
`mandor-native --bench-core <capture>` times the emulator core alone.

## Results on the PC (Linux, NVIDIA, 120 Hz)

Same content in both: a test peer showing a copy of a long real transcript (600
entries, the backend's cap) and a terminal; both windows 1500x950.

| | mandor-native | WebKit window |
| --- | --- | --- |
| Chat scroll, 30 px/frame, 10 s | 120 fps, p95 8.6 ms, 3 frames > 12 ms | 63 fps (60 Hz cap), 0 frames > 20 ms |
| Terminal typing, key to screen (n=40) | p50 9.3 ms, p95 9.6 ms | p50 19 ms, p95 25 ms (to DOM update) |
| Memory (PSS) | 108 MB with the chat, 97 MB on a terminal | 134 MB web process + 14 MB network process, plus the main process |
| Idle CPU | 0.0% | 0.9% web process + 0.4% main |
| Startup | first frame ~300 ms, sidebar +6 ms | sidebar ~600 ms cold (backend ~270 ms of it) |

Terminal cores, same renderer, on a 209 KB capture of a real claude reply: identical
screens cell for cell. Parse speed: libghostty-vt 180 MB/s against 125 MB/s
(claude output) and 340 against 92 MB/s (coloured `ls`); frame snapshot 0.6 against
0.5 ms. libghostty-vt needs Zig 0.17 and a source build on Linux, so
`alacritty_terminal` is the default.

## Results on the Mac (Apple silicon, 60 Hz display)

The native client ran on the Mac against the PC's test peer through an SSH reverse
tunnel (about 4.7 ms per round trip, against 0.9 ms locally). The WebKit side is the
Mac's running Mandor, measured read-only, so its content differs.

| | mandor-native | WebKit window |
| --- | --- | --- |
| Chat scroll, 30 px/frame, 10 s | 60 fps, p95 17.0 ms, 1 frame > 20 ms | (spike: 60 fps) |
| Terminal typing, key to screen | p50 27.1 ms with the tunnel, about 22 ms without | not measured |
| Memory (footprint) | 111 MB with the chat, 78 MB on a terminal | 167 MB web content + 21 MB GPU + 7 MB networking |
| Idle CPU | 0.2% | about 0.2% in total |
| Startup | first frame 140 to 210 ms, sidebar about 200 ms | not measured |

Typing latency is bound by the display's frame: a little over one frame at both
120 Hz (PC) and 60 Hz (Mac).
