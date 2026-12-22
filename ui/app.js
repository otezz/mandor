// --- transport shim: the Tauri desktop webview vs. a plain remote browser ---
// `window.__TAURI__` only exists inside the Tauri webview. When it's absent
// (a browser tab reached through webserver.rs, over a tunnel) `invoke`/`listen`
// are re-implemented over fetch()/WebSocket with the identical call shape, so
// every line below this point — the whole app — is unaware which one it's on.
import { ChatView, imageTypeForPath, quotePaths } from "./chat.js";
import { mergeSessions } from "./store.js";
import { LOCAL, MachineSections } from "./machines-view.js";

// Another machine's web UI opened in a Mandor window (machines.rs) may still
// see the injected `__TAURI__`, so it counts only on Tauri's own origin.
const IS_REMOTE =
  !window.__TAURI__ ||
  !(location.protocol === "tauri:" || location.hostname === "tauri.localhost");
let invoke, listen, appWindow, uploadFile;
let reconnectEvents = () => {};

// crypto.randomUUID() needs a secure context (https:, or localhost/127.0.0.1) —
// exactly what a remote browser reached over plain http on a LAN/Tailscale IP
// is NOT. It's undefined there, and since several call sites use this at
// module load (before any try/catch could help), an uncaught TypeError there
// silently kills the rest of this script — the whole app, not just one
// feature. Not security-sensitive here (session/client ids), so a
// Math.random()-based v4 UUID is a fine fallback.
function newId() {
  if (crypto.randomUUID) return crypto.randomUUID();
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
    const r = (Math.random() * 16) | 0;
    const v = c === "x" ? r : (r & 0x3) | 0x8;
    return v.toString(16);
  });
}

// A profile window (?profile=<id>) is a full sidebar bound to one Claude profile:
// its sessions run under that profile's CLAUDE_CONFIG_DIR (own login, settings,
// history) and it keeps its own per-profile session list. null = the default
// window (real ~/.claude).
const PROFILE_ID = new URLSearchParams(location.search).get("profile") || null;

// A stable per-browser id, separate from the UI-state blob further down (see
// CLIENT_KEY) — arbitrates which client's window size drives a shared
// session's actual PTY dimensions (see resize_pty/claim_control on the
// backend): the first client to resize a session claims it, and stays the
// sole driver until another client explicitly "takes over" via the session's
// context menu. Naturally distinct between the desktop app and any remote
// browser (separate localStorage origins), and stable across reloads of the
// same one. Declared this early (rather than alongside CLIENT_KEY) because
// connectRemoteWs(), below, needs it immediately — before PROFILE_ID's own
// original declaration point, so that moved up here too.
const CLIENT_ID_KEY =
  "mandor-term.client-id" + (PROFILE_ID ? "." + PROFILE_ID : "");
function loadOrCreateClientId() {
  try {
    let id = localStorage.getItem(CLIENT_ID_KEY);
    if (!id) {
      id = newId();
      localStorage.setItem(CLIENT_ID_KEY, id);
    }
    return id;
  } catch {
    return newId(); // storage unavailable — still usable this session
  }
}
const CLIENT_ID = loadOrCreateClientId();

if (!IS_REMOTE) {
  ({ invoke } = window.__TAURI__.core);
  ({ listen } = window.__TAURI__.event);
  appWindow = window.__TAURI__.window.getCurrentWindow();
  // macOS: native traffic lights (tauri.macos.conf.json) replace the custom
  // window buttons and resize grips, and give native full screen.
  if (navigator.userAgent.includes("Mac"))
    document.body.classList.add("native-frame");
} else {
  document.body.classList.add("remote");
  const REMOTE_TOKEN = new URLSearchParams(location.search).get("token") || "";
  const withToken = (path) => {
    if (!REMOTE_TOKEN) return path;
    return (
      path +
      (path.includes("?") ? "&" : "?") +
      "token=" +
      encodeURIComponent(REMOTE_TOKEN)
    );
  };

  invoke = async (command, args = {}) => {
    // Terminal input rides the open socket: in order, and without an HTTP
    // round trip per keystroke on a slow link.
    if (command === "write_pty" && ws?.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ input: { id: args.id, data: args.data } }));
      return;
    }
    const res = await fetch(withToken(`/api/invoke/${command}`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(args ?? {}),
    });
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      throw new Error(body.error || `${command} failed (HTTP ${res.status})`);
    }
    const text = await res.text();
    return text ? JSON.parse(text) : undefined;
  };

  // Raw bytes, not multipart: the server writes the body straight to disk and
  // answers with the absolute path claude can read it from.
  uploadFile = async (file) => {
    const res = await fetch(
      withToken(`/api/upload?name=${encodeURIComponent(file.name)}`),
      { method: "POST", body: file },
    );
    const body = await res.json().catch(() => ({}));
    if (!res.ok)
      throw new Error(
        body.error ||
          (res.status === 413
            ? "file is too large"
            : `upload failed (HTTP ${res.status})`),
      );
    return body.path;
  };

  // One shared WebSocket fanned out to per-event-name listeners, matching
  // Tauri's own listen(event, cb) -> Promise<UnlistenFn> shape so callers don't
  // need to know which transport they're on. Reconnects with backoff — the
  // tunnel (SSH/tailscale) can drop without the tab closing.
  const remoteListeners = new Map();
  let ws = null;
  let wsReconnectDelay = 1000;
  function connectRemoteWs() {
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    // clientId tags this connection so the backend can release this client's
    // claimed session sizes (see resize_pty/claim_control) when it closes.
    const sock = (ws = new WebSocket(
      withToken(
        `${proto}//${location.host}/ws?clientId=${encodeURIComponent(CLIENT_ID)}`,
      ),
    ));
    sock.addEventListener("open", () => {
      if (ws !== sock) return;
      wsReconnectDelay = 1000;
      setConnected(true);
      syncRemoteLiveState(); // a no-op until restore() has finished
      // Store updates sent while the socket was down never arrive.
      if (restoreDone) refreshStore().catch(() => {});
    });
    sock.addEventListener("message", (ev) => {
      if (ws !== sock) return;
      let msg;
      try {
        msg = JSON.parse(ev.data);
      } catch {
        return;
      }
      const cbs = remoteListeners.get(msg.event);
      if (cbs) for (const cb of cbs) cb({ payload: msg.payload });
    });
    sock.addEventListener("close", () => {
      if (ws !== sock) return;
      setConnected(false);
      setTimeout(connectRemoteWs, wsReconnectDelay);
      wsReconnectDelay = Math.min(wsReconnectDelay * 1.5, 15000);
    });
  }
  connectRemoteWs();
  // A socket can look open yet deliver nothing (a phone that slept, a proxy
  // that dropped it); closing one like that can hang, so replace it outright.
  reconnectEvents = () => {
    const old = ws;
    connectRemoteWs();
    old?.close();
  };

  listen = async (event, cb) => {
    if (!remoteListeners.has(event)) remoteListeners.set(event, new Set());
    remoteListeners.get(event).add(cb);
    return () => remoteListeners.get(event)?.delete(cb);
  };

  // Native window chrome has no remote equivalent — every caller below is a
  // desktop-only affordance (drag the titlebar, resize grips, OS focus/resize
  // events), so these are silent no-ops rather than per-call-site IS_REMOTE
  // checks scattered through the file.
  appWindow = {
    close() {},
    startDragging() {},
    startResizeDragging() {},
    onResized() {},
    onFocusChanged() {},
    onDragDropEvent() {},
  };
}

// A pop-out window shows a single session's terminal (?popout=1&id=…). It shares
// the backend + localStorage with the main window, so it must NOT persist.
const POPOUT = new URLSearchParams(location.search).get("popout") === "1";
const POPOUT_ID = new URLSearchParams(location.search).get("id");
if (POPOUT) document.body.classList.add("popout");

if (PROFILE_ID) document.body.classList.add("profile-window");

// id -> session record. id === the claude session id (forced via --session-id),
// so a session can be resumed after a full app restart.
// record: { id, cwd, name, groupId, spawnMode, wantWorktree, live, exited,
//           term, fit, el }. term/fit/el are null until the session is
//           "materialized" (a live PTY reconnected, or a cold one resumed).
const sessions = new Map();
const sessionOrder = []; // session ids in display order
let activeId = null;

// Split view: tile up to SPLIT_MAX session terminals at once. `splitIds` holds the
// tiled sessions; `activeId` is the focused pane (keyboard + accent border). In
// "single" mode only `activeId` shows, as before.
const SPLIT_MAX = 4;
let viewMode = "single"; // "single" | "split"
let splitIds = []; // sessions tiled in split mode (≤ SPLIT_MAX)
let savedViewMode = "single";
let savedSplitIds = [];

// groups: [{ id, name, collapsed, dir }]; a session's groupId points at one.
let groups = [];
let ungroupedCollapsed = false;
let savedSessions = []; // persisted session records, restored on launch
let savedActiveId = null; // the session that was active last, restored on launch
let recentDirs = []; // recently-used session directories, most recent first
let sidebarCollapsed = false;
let machineSections = null; // other machines' sessions in the sidebar (main window)
let remoteView = null; // one of those shown in the main area
let remoteViewingTimer = null;
let sessionFilter = "all"; // sidebar filter: "all" | "live" | "recent"
// Per-client (like activeId/viewMode above): a remote browser tab and the
// desktop app may each want this on/off independently.
let copyOnSelect = false;
// Terminal engine: "xterm" (xterm.js) or experimental "ghostty" (ghostty-web,
// Ghostty's VT core in WASM). Per-client like copyOnSelect, but it must be known
// before the first terminal is created — pop-outs never load the store — so it
// is read synchronously from its own localStorage key. Takes effect on reload.
const ENGINE_KEY = "mandor-term.engine";
let terminalEngine = "xterm";
try {
  if (localStorage.getItem(ENGINE_KEY) === "ghostty")
    terminalEngine = "ghostty";
} catch {
  /* storage unavailable: keep xterm */
}
let appFocused = true;
let settings = {
  theme: "frappe",
  defaultCwd: "",
  claudePath: "",
  editorCommand: "", // "Open in editor" command; "" = code
  terminalCommand: "", // "Open in terminal" command; "" = first detected
  notifications: true,
  notifyTurnDone: false, // the backend also notifies when a chat turn ends
  pushWhileFocused: false, // the backend pushes to phones even while focused
  defaultModel: "",
  terminalFontSize: 11, // points (converted to px for xterm), like other terminals
  terminalFont: "JetBrains Mono",
  ligatures: false,
  bellSound: true, // audible beep when a session rings the terminal bell
  bellSoundFile: "", // custom sound file path; "" = built-in synth beep
  resumeOnStart: false, // after a full restart, resume all sessions (staggered)
  startHidden: false, // start in the tray with no window (read by the backend)
  remoteByDefault: false,
  chatByDefault: true, // new sessions open in chat view; terminal is the fallback
  closeWithoutApproval: false, // close_session from an agent skips the approval dialog
  suspendIdle: false, // auto-suspend sessions idle this long, freeing their memory
  suspendIdleHours: 3,
  customThemes: [],
};

// Terminal font size is in points (like Ghostty et al.); xterm wants px, so
// convert at 96/72. Points keep the number consistent with other terminals.
const FONT_PT_MIN = 6;
const FONT_PT_MAX = 24;
const clampFontPt = (pt) => Math.min(FONT_PT_MAX, Math.max(FONT_PT_MIN, pt));
const fontSizePx = () => (settings.terminalFontSize || 11) * (96 / 72);

const listEl = document.getElementById("session-list");
const termsEl = document.getElementById("terminals");
const emptyEl = document.getElementById("empty");
const titleEl = document.getElementById("titlebar-title");

function base64ToBytes(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return bytes;
}

function baseName(cwd) {
  const parts = cwd.replace(/\/+$/, "").split("/");
  return parts[parts.length - 1] || cwd;
}

// The window's app label: "Mandor" for the default window, the profile name for
// a profile window (so multiple windows are distinguishable).
function appLabel() {
  if (!PROFILE_ID) return "Mandor";
  const p = profiles.find((x) => x.id === PROFILE_ID);
  return p ? `Mandor · ${p.name}` : "Mandor";
}

// Titlebar: the app label heads the sidebar column; the active session's name
// heads the content, next to the utilities that act on it.
function updateTitle() {
  const s = sessions.get(activeId);
  document.getElementById("titlebar-app").textContent = appLabel();
  titleEl.textContent = s
    ? s.name
    : remoteView
      ? `${remoteView.name} · ${remoteView.place}`
      : "";
  document.getElementById("open-editor-btn").disabled = !s;
  document.getElementById("editor-pick-btn").disabled = !s;
  document.getElementById("open-terminal-btn").disabled = !s;
  document.getElementById("terminal-pick-btn").disabled = !s;
}

// --- theming: data-driven registry (chrome vars + full 16-color terminal
// palette). Built-in themes carry hand-tuned chrome; terminal-style themes
// (Ghostty, pasted custom) omit `chrome` and have it derived from the palette. ---
function hexToRgb(h) {
  h = h.replace("#", "");
  if (h.length === 3)
    h = h
      .split("")
      .map((c) => c + c)
      .join("");
  const n = parseInt(h, 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
function rgbToHex(rgb) {
  return (
    "#" +
    rgb
      .map((v) =>
        Math.max(0, Math.min(255, Math.round(v)))
          .toString(16)
          .padStart(2, "0"),
      )
      .join("")
  );
}
function mixHex(a, b, t) {
  const A = hexToRgb(a);
  const B = hexToRgb(b);
  return rgbToHex(A.map((v, i) => v + (B[i] - v) * t));
}
function luminance(hex) {
  const [r, g, b] = hexToRgb(hex).map((v) => {
    v /= 255;
    return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
const isDarkColor = (hex) => luminance(hex) < 0.5;

const BUILTIN_THEMES = {
  latte: {
    label: "Latte (light)",
    chrome: {
      bg: "#eff1f5",
      bgAlt: "#e6e9ef",
      border: "#ccd0da",
      fg: "#4c4f69",
      fgDim: "#6c6f85",
      accent: "#1e66f5",
      accentBg: "#ccd0da",
      red: "#d20f39",
      titlebar: "#dce0e8",
    },
    term: {
      background: "#eff1f5",
      foreground: "#4c4f69",
      cursor: "#dc8a78",
      cursorAccent: "#eff1f5",
      selectionBackground: "#acb0be",
      ansi: [
        "#bcc0cc",
        "#d20f39",
        "#40a02b",
        "#df8e1d",
        "#1e66f5",
        "#ea76cb",
        "#179299",
        "#5c5f77",
        "#acb0be",
        "#e7103f",
        "#46b02f",
        "#e49931",
        "#3878f6",
        "#ef95d7",
        "#19a1a8",
        "#6c6f85",
      ],
    },
  },
  frappe: {
    label: "Frappé",
    chrome: {
      bg: "#303446",
      bgAlt: "#292c3c",
      border: "#414559",
      fg: "#c6d0f5",
      fgDim: "#a5adce",
      accent: "#8caaee",
      accentBg: "#414559",
      red: "#e78284",
      titlebar: "#232634",
    },
    term: {
      background: "#303446",
      foreground: "#c6d0f5",
      cursor: "#f2d5cf",
      cursorAccent: "#303446",
      selectionBackground: "#626880",
      ansi: [
        "#51576d",
        "#e78284",
        "#a6d189",
        "#e5c890",
        "#8caaee",
        "#f4b8e4",
        "#81c8be",
        "#b5bfe2",
        "#626880",
        "#eda0a2",
        "#b9dba2",
        "#ecd7ae",
        "#adc2f3",
        "#f38ed8",
        "#98d2ca",
        "#a5adce",
      ],
    },
  },
  macchiato: {
    label: "Macchiato",
    chrome: {
      bg: "#24273a",
      bgAlt: "#1e2030",
      border: "#363a4f",
      fg: "#cad3f5",
      fgDim: "#a5adcb",
      accent: "#8aadf4",
      accentBg: "#363a4f",
      red: "#ed8796",
      titlebar: "#181926",
    },
    term: {
      background: "#24273a",
      foreground: "#cad3f5",
      cursor: "#f4dbd6",
      cursorAccent: "#24273a",
      selectionBackground: "#5b6078",
      ansi: [
        "#494d64",
        "#ed8796",
        "#a6da95",
        "#eed49f",
        "#8aadf4",
        "#f5bde6",
        "#8bd5ca",
        "#b8c0e0",
        "#5b6078",
        "#f2a7b2",
        "#bde3b0",
        "#f4e3c1",
        "#adc5f7",
        "#f493da",
        "#a5ded6",
        "#a5adcb",
      ],
    },
  },
  mocha: {
    label: "Mocha",
    chrome: {
      bg: "#1e1e2e",
      bgAlt: "#181825",
      border: "#313244",
      fg: "#cdd6f4",
      fgDim: "#a6adc8",
      accent: "#89b4fa",
      accentBg: "#313244",
      red: "#f38ba8",
      titlebar: "#11111b",
    },
    term: {
      background: "#1e1e2e",
      foreground: "#cdd6f4",
      cursor: "#f5e0dc",
      cursorAccent: "#1e1e2e",
      selectionBackground: "#585b70",
      ansi: [
        "#45475a",
        "#f38ba8",
        "#a6e3a1",
        "#f9e2af",
        "#89b4fa",
        "#f5c2e7",
        "#94e2d5",
        "#bac2de",
        "#585b70",
        "#f7aec2",
        "#c2ecbf",
        "#fcd682",
        "#aeccfc",
        "#f398da",
        "#b1eae1",
        "#a6adc8",
      ],
    },
  },
  "ghostty-dark": {
    label: "Ghostty Default Dark",
    term: {
      background: "#282c34",
      foreground: "#ffffff",
      cursor: "#ffffff",
      cursorAccent: "#353a44",
      selectionBackground: "#ffffff",
      selectionForeground: "#282c34",
      ansi: [
        "#1d1f21",
        "#cc6566",
        "#b6bd68",
        "#f0c674",
        "#82a2be",
        "#b294bb",
        "#8abeb7",
        "#c4c8c6",
        "#666666",
        "#d54e53",
        "#b9ca4b",
        "#e7c547",
        "#7aa6da",
        "#c397d8",
        "#70c0b1",
        "#eaeaea",
      ],
    },
  },
};

function getTheme(key) {
  if (BUILTIN_THEMES[key]) return BUILTIN_THEMES[key];
  return (settings.customThemes || []).find((t) => t.id === key) || null;
}
// [key, theme] pairs for menus: built-ins first, then custom themes.
function themeEntries() {
  return [
    ...Object.entries(BUILTIN_THEMES),
    ...(settings.customThemes || []).map((t) => [t.id, t]),
  ];
}

// Derive chrome vars from a terminal palette (for themes without hand-tuned
// chrome): shades off the background, dim the foreground, borrow accent/red.
function deriveChrome(term) {
  const bg = term.background;
  const fg = term.foreground;
  const dark = isDarkColor(bg);
  const toward = dark ? "#000000" : "#ffffff";
  const away = dark ? "#ffffff" : "#000000";
  return {
    bg,
    bgAlt: mixHex(bg, toward, 0.35),
    titlebar: mixHex(bg, toward, 0.55),
    border: mixHex(bg, away, 0.14),
    accentBg: mixHex(bg, away, 0.14),
    fg,
    fgDim: mixHex(fg, bg, 0.4),
    accent: term.ansi[12] || term.ansi[4],
    red: term.ansi[9] || term.ansi[1],
  };
}
const chromeFor = (theme) => theme.chrome || deriveChrome(theme.term);

const XTERM_ANSI_KEYS = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
];
// Build an xterm ITheme (bg/fg/cursor/selection + the 16 ANSI colors).
function xtermTheme(term) {
  const t = {
    background: term.background,
    foreground: term.foreground,
    cursor: term.cursor,
    cursorAccent: term.cursorAccent || term.background,
    selectionBackground: term.selectionBackground,
  };
  if (term.selectionForeground)
    t.selectionForeground = term.selectionForeground;
  term.ansi.forEach((c, i) => (t[XTERM_ANSI_KEYS[i]] = c));
  return t;
}
function activeXtermTheme() {
  return xtermTheme((getTheme(settings.theme) || BUILTIN_THEMES.frappe).term);
}

// Parse a Ghostty-format palette (also matches iTerm2-Color-Schemes' ghostty
// files): `palette = N=#hex`, `background/foreground/cursor-color/...`.
// Returns { term } or null if the required colors (16 palette + bg + fg) are
// missing.
function parseGhosttyTheme(text) {
  const ansi = new Array(16).fill(null);
  const hex6 = /^#?[0-9a-fA-F]{6}$/;
  const norm = (v) => (v.startsWith("#") ? v : "#" + v).toLowerCase();
  let background, foreground, cursor, cursorAccent, selBg, selFg;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    const eq = line.indexOf("=");
    if (!line || eq === -1) continue;
    const key = line.slice(0, eq).trim().toLowerCase();
    const val = line.slice(eq + 1).trim();
    if (key === "palette") {
      const m = val.match(/^(\d{1,2})\s*=\s*(#?[0-9a-fA-F]{6})$/);
      if (m && +m[1] >= 0 && +m[1] < 16) ansi[+m[1]] = norm(m[2]);
    } else if (key === "background" && hex6.test(val)) background = norm(val);
    else if (key === "foreground" && hex6.test(val)) foreground = norm(val);
    else if (key === "cursor-color" && hex6.test(val)) cursor = norm(val);
    else if (key === "cursor-text" && hex6.test(val)) cursorAccent = norm(val);
    else if (key === "selection-background" && hex6.test(val))
      selBg = norm(val);
    else if (key === "selection-foreground" && hex6.test(val))
      selFg = norm(val);
  }
  if (ansi.some((c) => !c) || !background || !foreground) return null;
  return {
    term: {
      background,
      foreground,
      cursor: cursor || foreground,
      cursorAccent: cursorAccent || background,
      selectionBackground: selBg || ansi[8],
      selectionForeground: selFg,
      ansi,
    },
  };
}

// --- persistence (localStorage; PTY liveness is the backend's source of truth) ---
// Kept as-is across the mandor-term→Mandor rename so migrated localStorage
// (sessions, groups, settings) is still found under this key. Profile windows
// persist their own session list under a per-profile suffix; the default window
// keeps the bare key.
// Per-client UI state — which session is focused, split-view layout, whether
// the sidebar is collapsed — deliberately stays in THIS browser's own
// localStorage rather than the shared backend store (see loadStore/persist
// below). That's what makes "the same sessions, independent views" real: a
// remote browser and the desktop app each have their own bucket of this, so
// picking a different session on your phone never yanks focus on your desktop.
const CLIENT_KEY_BASE = "mandor-term.client";
const CLIENT_KEY = CLIENT_KEY_BASE + (PROFILE_ID ? "." + PROFILE_ID : "");

// Global profile registry (shared by every window and remote browser through the
// backend): [{ id, name }]. Each entry maps to a persistent config dir the
// backend owns (profiles_base/<id>).
let profiles = [];
// Where the desktop webview kept the registry before the backend owned it.
const LEGACY_PROFILES_KEY = "mandor-term.profiles";
async function loadProfiles() {
  try {
    const list = await invoke("get_profiles");
    profiles = Array.isArray(list) ? list : [];
  } catch (e) {
    console.error(e);
    return;
  }
  if (IS_REMOTE) return;
  try {
    const legacy = JSON.parse(localStorage.getItem(LEGACY_PROFILES_KEY));
    if (!profiles.length && Array.isArray(legacy) && legacy.length) {
      profiles = legacy;
      await invoke("save_profiles", { profiles });
    }
    localStorage.removeItem(LEGACY_PROFILES_KEY);
  } catch (e) {
    console.error(e);
  }
  machineSections?.setLocalProfiles(profiles);
}
function saveProfiles() {
  invoke("save_profiles", { profiles }).catch((e) => console.error(e));
  machineSections?.setLocalProfiles(profiles);
}

// Per-client fields only — see the CLIENT_KEY comment above.
function persistClient() {
  try {
    localStorage.setItem(
      CLIENT_KEY,
      JSON.stringify({
        activeId,
        viewMode,
        splitIds,
        sidebarCollapsed,
        sessionFilter,
        ungroupedCollapsed,
        copyOnSelect,
      }),
    );
  } catch (e) {
    console.error(e);
  }
}

// Shared fields (sessions/groups/settings/recent dirs) go through the backend
// store — get_store/save_store in store.rs — so every client attached to this
// profile (the desktop window, any remote browser) sees the same data. Fire-
// and-forget like every other invoke() call here: no caller awaits persist().
//
// Saves go one at a time, each on top of the store revision this client last
// saw: the backend refuses one made from an older copy, so a client that slept
// through other clients' saves can't write its old session list back.
let storeRev = 0;
let storeBaseIds = new Set(); // the session ids in that revision
let storeSaving = false;
let storeSaveAgain = false;

function persist() {
  if (POPOUT) return; // the main window owns persistence
  persistClient();
  if (storeSaving) storeSaveAgain = true;
  else saveStore();
}

async function saveStore() {
  storeSaving = true;
  let stale = 0;
  try {
    do {
      storeSaveAgain = false;
      const sess = sharedSessions();
      try {
        storeRev = await invoke("save_store", {
          profileId: PROFILE_ID,
          value: { groups, recentDirs, settings, sessions: sess },
          baseRev: storeRev,
        });
        storeBaseIds = new Set(sess.map((r) => r.id));
      } catch (e) {
        if (String(e?.message ?? e) !== "stale store" || ++stale > 3) throw e;
        await refreshStore(); // asks to save again if anything here is unsaved
      }
    } while (storeSaveAgain);
  } catch (e) {
    console.error(e);
  } finally {
    storeSaving = false;
  }
}

async function refreshStore() {
  const data = await invoke("get_store", { profileId: PROFILE_ID });
  if (data) applyStore(data);
}

function sharedSessions() {
  return sessionOrder
    .map((id) => sessions.get(id))
    .filter(Boolean)
    .filter((s) => !s.incognito) // incognito sessions are ephemeral
    .map((s) => ({
      id: s.id,
      cwd: s.cwd,
      name: s.name,
      kind: s.kind,
      groupId: s.groupId ?? null,
      wantRemote: !!s.wantRemote,
      suspended: !!s.suspended, // stay dormant across restart, don't auto-resume
      noSuspend: !!s.noSuspend, // stays exempt from auto-suspend across restarts
      muted: !!s.muted,
      wantYolo: !!s.wantYolo, // keep skipping permissions when resumed later
      permissionMode: s.permissionMode ?? null, // saved by the backend (chat.rs)
      pr: s.pr || null,
      createdBy: s.createdBy ?? null,
    }));
}

// Before the backend-owned store existed, EVERYTHING (sessions, groups,
// settings, activeId, split layout, ...) lived in this window's own
// localStorage under this key. On the first launch after upgrading, the new
// backend store is empty even though a real, curated session list is sitting
// right there — without this, upgrading would look exactly like every session
// vanished. Migrated once: after the first successful save the backend store
// is no longer empty, so this becomes a no-op on every later load.
const LEGACY_STORE_KEY =
  "mandor-term.sidebar" + (PROFILE_ID ? "." + PROFILE_ID : "");

// Remote-only: a thin banner while Mandor is unreachable (a restart, a
// dropped tunnel) — created lazily so desktop pays nothing for it. A restart is
// only a ~1-2s outage, so the show delay is short (a tiny blip still never
// flashes it) and, once shown, it stays up for a minimum time so it's actually
// readable rather than a one-frame flicker.
const CONNECTION_BANNER_DELAY_MS = 400;
const CONNECTION_BANNER_MIN_VISIBLE_MS = 1500;
let connectionBanner = null;
let connectionBannerTimer = null;
let connectionBannerShownAt = 0;
function setConnected(ok) {
  if (!IS_REMOTE) return;
  if (ok) {
    if (connectionBannerTimer) {
      clearTimeout(connectionBannerTimer);
      connectionBannerTimer = null;
    }
    if (connectionBanner && !connectionBanner.hidden) {
      const remaining =
        CONNECTION_BANNER_MIN_VISIBLE_MS -
        (Date.now() - connectionBannerShownAt);
      connectionBannerTimer = setTimeout(
        () => {
          connectionBannerTimer = null;
          connectionBanner.hidden = true;
        },
        Math.max(0, remaining),
      );
    }
    return;
  }
  if (connectionBannerTimer) {
    // Already waiting to show — or waiting out the minimum visible time before
    // hiding, which a new failure cancels: it's down again, stay visible.
    if (connectionBanner && !connectionBanner.hidden) {
      clearTimeout(connectionBannerTimer);
      connectionBannerTimer = null;
    }
    return;
  }
  if (connectionBanner && !connectionBanner.hidden) return; // already showing
  connectionBannerTimer = setTimeout(() => {
    connectionBannerTimer = null;
    if (!connectionBanner) {
      connectionBanner = document.createElement("div");
      connectionBanner.id = "connection-banner";
      connectionBanner.textContent = "Mandor is unreachable — reconnecting…";
      document.body.appendChild(connectionBanner);
    }
    connectionBanner.hidden = false;
    connectionBannerShownAt = Date.now();
  }, CONNECTION_BANNER_DELAY_MS);
}

// Retries forever rather than falling back to an empty result on one failed
// attempt — used for the two startup fetches (get_store, running_ptys) whose
// prior bare try/catch treated a transient outage (e.g. reloading the page
// during a Mandor restart) exactly like "no sessions exist", with no way to
// recover short of the user reloading again once it came back.
async function invokeWithRetry(command, args) {
  for (;;) {
    try {
      const result = await invoke(command, args);
      setConnected(true);
      return result;
    } catch (e) {
      setConnected(false);
      await sleep(2000);
    }
  }
}

async function loadStore() {
  try {
    const client = JSON.parse(localStorage.getItem(CLIENT_KEY) || "{}");
    savedActiveId = client.activeId ?? null;
    savedViewMode = client.viewMode === "split" ? "split" : "single";
    savedSplitIds = Array.isArray(client.splitIds) ? client.splitIds : [];
    sidebarCollapsed = !!client.sidebarCollapsed;
    sessionFilter = ["live", "recent"].includes(client.sessionFilter)
      ? client.sessionFilter
      : "all";
    ungroupedCollapsed = !!client.ungroupedCollapsed;
    copyOnSelect = !!client.copyOnSelect;

    let data =
      (await invokeWithRetry("get_store", { profileId: PROFILE_ID })) || {};
    storeRev = data.rev || 0;
    storeBaseIds = new Set((data.sessions || []).map((r) => r.id));
    if (!Array.isArray(data.sessions) || data.sessions.length === 0) {
      const legacy = migrateLegacyStore();
      if (legacy) data = legacy;
    }
    groups = Array.isArray(data.groups) ? data.groups : [];
    recentDirs = Array.isArray(data.recentDirs) ? data.recentDirs : [];
    const stored =
      data.settings && typeof data.settings === "object" ? data.settings : null;
    if (stored) settings = { ...settings, ...data.settings };
    // Font size is now stored in points. Migrate stores from before that (their
    // value was px) once, so the on-screen size stays about the same (pt ≈ px×¾).
    if (stored && !stored.fontSizeUnitPt) {
      settings.terminalFontSize = clampFontPt(
        Math.round((settings.terminalFontSize || 15) * 0.75),
      );
    }
    settings.fontSizeUnitPt = true;
    if (!Array.isArray(settings.customThemes)) settings.customThemes = [];
    // fall back to the default flavor if the saved theme no longer exists
    // (covers old auto/light/dark values and deleted custom themes)
    if (!getTheme(settings.theme)) settings.theme = "frappe";
    savedSessions = Array.isArray(data.sessions) ? data.sessions : [];
    await loadProfiles();
  } catch (e) {
    console.error(e);
  }
}

// Reads the pre-upgrade combined blob out of THIS window's localStorage, seeds
// this client's own view state from it (so the upgrade doesn't also reset
// which session was active), pushes the shared fields into the new backend
// store, and clears the old key. Returns the shared-fields object to use
// immediately (so this very load doesn't have to wait on a round-trip), or
// null if there was nothing to migrate (a genuinely fresh install).
function migrateLegacyStore() {
  let legacy;
  try {
    legacy = JSON.parse(localStorage.getItem(LEGACY_STORE_KEY) || "null");
  } catch {
    return null;
  }
  if (
    !legacy ||
    !Array.isArray(legacy.sessions) ||
    legacy.sessions.length === 0
  ) {
    return null;
  }
  if (savedActiveId == null && legacy.activeId != null)
    savedActiveId = legacy.activeId;
  if (legacy.viewMode === "split") savedViewMode = "split";
  if (Array.isArray(legacy.splitIds) && legacy.splitIds.length) {
    savedSplitIds = legacy.splitIds;
  }
  if (legacy.sidebarCollapsed != null)
    sidebarCollapsed = !!legacy.sidebarCollapsed;
  if (legacy.sessionFilter === "live") sessionFilter = "live";
  if (legacy.ungroupedCollapsed != null) {
    ungroupedCollapsed = !!legacy.ungroupedCollapsed;
  }
  persistClient();

  const shared = {
    groups: legacy.groups,
    recentDirs: legacy.recentDirs,
    settings: legacy.settings,
    sessions: legacy.sessions,
  };
  storeBaseIds = new Set((shared.sessions || []).map((r) => r.id));
  invoke("save_store", {
    profileId: PROFILE_ID,
    value: shared,
    baseRev: storeRev,
  })
    .then((rev) => (storeRev = rev))
    .catch((e) => console.error(e));
  localStorage.removeItem(LEGACY_STORE_KEY);
  return shared;
}

// Applied when ANOTHER client (a remote browser, another window on this
// profile) saves — keeps this client's sidebar in sync without a reload, while
// leaving this client's own live terminals, focus, and split layout alone.
// Incognito/background-agent sessions never round-trip through the shared
// store (persist() excludes them) so they're untouched by this reconciliation.
function reconcileSessionsFromStore(remoteList) {
  const remoteIds = new Set(remoteList.map((r) => r.id));
  for (const rec of remoteList) {
    const s = sessions.get(rec.id);
    if (!s) {
      // A session created/resumed elsewhere — add it here as a cold pill; this
      // client materializes it (spawns claude) only if the user opens it.
      addSession({ ...rec, spawnMode: "resume", live: false });
      continue;
    }
    // Merge fields that can change elsewhere without disturbing this client's
    // own runtime state (term/fit/el/live/working/lastActivityMs/...).
    s.name = rec.name || s.name;
    s.groupId = rec.groupId ?? null;
    s.wantRemote = !!rec.wantRemote;
    s.noSuspend = !!rec.noSuspend;
    s.muted = !!rec.muted;
    s.wantYolo = !!rec.wantYolo;
    s.permissionMode = rec.permissionMode ?? null;
    s.pr = rec.pr || s.pr || null;
    s.createdBy = rec.createdBy ?? s.createdBy ?? null;
    // A session suspended on ANOTHER client has no PTY anywhere — reflect that
    // here too, but never wake a session THIS client currently has live.
    // Its pty-exit usually lands first and marks it exited; undo that, and clear
    // the "[claude exited]" line, since resuming replays the transcript anyway.
    if (rec.suspended && !s.live && (!s.suspended || s.exited)) {
      s.suspended = true;
      s.exited = false;
      if (s.term) s.term.reset();
    }
    const kind = rec.kind === "chat" ? "chat" : "terminal";
    if (kind !== s.kind && !s.incognito) {
      // Switched view on another client: this view belongs to the old process.
      if (s.term) s.term.dispose();
      if (s.el) s.el.remove();
      s.term = null;
      s.el = null;
      s.kind = kind;
      s.live = false;
      s.exited = false;
      s.ptyStartedAt = undefined;
    }
  }
  for (const id of [...sessionOrder]) {
    const s = sessions.get(id);
    if (!s || s.incognito) continue; // never shared, never pruned here
    if (remoteIds.has(id)) continue;
    // Closed on another client — drop it here too (its claude is already gone).
    if (s.term) s.term.dispose();
    if (s.el) s.el.remove();
    sessions.delete(id);
    const oi = sessionOrder.indexOf(id);
    if (oi !== -1) sessionOrder.splice(oi, 1);
    dropFromSplit(id);
    if (activeId === id) activeId = pickNextActive(id);
  }
  // A session started, resumed or switched on another client may already be
  // running; adopt it now rather than on the next poll (the desktop has none).
  if (!POPOUT) syncRemoteLiveState();
}

function addRecentDir(dir) {
  const i = recentDirs.indexOf(dir);
  if (i !== -1) recentDirs.splice(i, 1);
  recentDirs.unshift(dir);
  if (recentDirs.length > 12) recentDirs.length = 12;
  persist();
}

function removeRecentDir(dir) {
  const i = recentDirs.indexOf(dir);
  if (i === -1) return;
  recentDirs.splice(i, 1);
  persist();
  buildCwdMenu(); // rebuild the open dropdown
}

// --- groups ---
function autoGroupFor(cwd, list = groups) {
  if (!cwd) return null;
  for (const g of list) {
    if (g.dir && (cwd === g.dir || cwd.startsWith(g.dir + "/"))) return g.id;
  }
  return null;
}

function uniqueGroupName(base) {
  base = (base || "New group").trim();
  const taken = new Set(groups.map((g) => g.name));
  if (!taken.has(base)) return base;
  let n = 2;
  while (taken.has(`${base} ${n}`)) n++;
  return `${base} ${n}`;
}

function createGroup(name = "New group", dir = null) {
  const g = {
    id: newId(),
    name: uniqueGroupName(name),
    collapsed: false,
    dir,
    model: null, // "" = claude's own default; null = fall back to settings.defaultModel
    namePrefix: "", // pinned in front of new session names created in this group
    worktree: false, // pre-check "Create a git worktree" for new sessions here
  };
  groups.push(g);
  persist();
  renderSessionList();
  return g;
}

function createGroupAndRename() {
  const g = createGroup();
  const el = listEl.querySelector(
    `.group-header[data-group="${g.id}"] .group-name`,
  );
  if (el) startRenameGroup(g, el);
}

function deleteGroup(id) {
  const i = groups.findIndex((g) => g.id === id);
  if (i === -1) return;
  groups.splice(i, 1);
  for (const s of sessions.values()) if (s.groupId === id) s.groupId = null;
  persist();
  renderSessionList();
}

function moveSession(id, groupId) {
  const s = sessions.get(id);
  if (!s) return;
  s.groupId = groupId;
  persist();
  renderSessionList();
}

// Choose a folder: the native OS dialog on desktop, or a small server-backed
// browser modal remotely (there is no native file dialog in a browser tab, and
// the folder being chosen lives on the machine running Mandor, not the client's
// own device, so a client-side <input type=file> picker wouldn't even point at
// the right filesystem). Both resolve to a plain path string, or null if
// cancelled — callers don't need to know which one ran.
const browseModal = document.getElementById("browse-modal");
const browseTitle = document.getElementById("browse-title");
const browsePathEl = document.getElementById("browse-path");
const browseList = document.getElementById("browse-list");
let browseResolve = null;
let browseCurrentPath = null;
let browseLister = null;

async function pickFolder({ title, defaultPath } = {}) {
  if (!IS_REMOTE) {
    try {
      const dir = await invoke("plugin:dialog|open", {
        options: {
          directory: true,
          title,
          defaultPath: defaultPath || undefined,
        },
      });
      return dir ? (typeof dir === "string" ? dir : dir?.path) : null;
    } catch {
      return null; // cancelled
    }
  }
  return browseFolders({ title, defaultPath });
}

// The folder browser over `list` (browse_dir here, or on another machine).
async function browseFolders({ title, defaultPath, list = null }) {
  browseLister = list || ((path) => invoke("browse_dir", { path }));
  browseTitle.textContent = title || "Choose a folder";
  browseModal.hidden = false;
  await loadBrowseDir(defaultPath || null);
  return new Promise((resolve) => {
    browseResolve = resolve;
  });
}

async function loadBrowseDir(path) {
  try {
    const res = await browseLister(path);
    browseCurrentPath = res.path;
    browsePathEl.textContent = res.path;
    browseList.replaceChildren();
    if (res.parent) {
      const up = document.createElement("li");
      up.className = "resume-item browse-item";
      up.textContent = "⬆ ..";
      up.addEventListener("click", () => loadBrowseDir(res.parent));
      browseList.appendChild(up);
    }
    for (const entry of res.entries) {
      const li = document.createElement("li");
      li.className = "resume-item browse-item";
      li.textContent = "📁 " + entry.name;
      li.addEventListener("click", () => loadBrowseDir(entry.path));
      browseList.appendChild(li);
    }
  } catch (e) {
    console.error(e);
  }
}

function closeBrowseModal(result) {
  browseModal.hidden = true;
  const resolve = browseResolve;
  browseResolve = null;
  if (resolve) resolve(result);
}
document
  .getElementById("browse-cancel")
  .addEventListener("click", () => closeBrowseModal(null));
document
  .getElementById("browse-backdrop")
  .addEventListener("click", () => closeBrowseModal(null));
document
  .getElementById("browse-select")
  .addEventListener("click", () => closeBrowseModal(browseCurrentPath));

async function setGroupDir(g) {
  const dir = await pickFolder({
    title: `Auto-add sessions started under… (for "${g.name}")`,
    defaultPath: g.dir,
  });
  if (dir) {
    g.dir = dir;
    persist();
    renderSessionList();
  }
}

// --- sidebar rendering ---
// Sidebar filter: "all", "live" (a claude is running), or "recent" (transcript
// written in the last day, newest first, ungrouped), combined (AND) with a
// free-text search box matching name/cwd.
// Ephemeral — not persisted, like any other search field — so it resets on
// restart rather than lingering as "why is my sidebar empty" the next launch.
// When filtering, matches are shown regardless of group collapse so the filter
// reveals them, and groups with no matches are hidden.
let sessionSearch = "";

function passesFilter(s) {
  if (!s) return false;
  if (sessionFilter === "live" && !s.live) return false;
  if (sessionFilter === "recent" && !(recentAt(s) > Date.now() - RECENT_MS))
    return false;
  const q = sessionSearch.trim().toLowerCase();
  if (
    q &&
    !(s.name || "").toLowerCase().includes(q) &&
    !(s.cwd || "").toLowerCase().includes(q)
  ) {
    return false;
  }
  return true;
}

function renderSessionList() {
  // Rebuilding would destroy an inline rename mid-edit; editInline re-renders
  // when the edit ends.
  if (listEl.querySelector('[contenteditable="true"]')) return;
  listEl.replaceChildren();
  if (sessionFilter === "recent") return renderRecentList();
  const filtering = sessionFilter !== "all" || sessionSearch.trim() !== "";
  const grouped = groups.length > 0;
  const claimed = new Set();
  let totalMatches = 0; // matches anywhere, even inside a collapsed group — for
  // the empty-state check below, so it doesn't fire just because matches
  // happen to be tucked behind a collapsed header rather than genuinely absent.

  for (const g of groups) {
    const members = sessionOrder.filter(
      (id) => sessions.get(id)?.groupId === g.id,
    );
    members.forEach((id) => claimed.add(id));
    const vis = filtering
      ? members.filter((id) => passesFilter(sessions.get(id)))
      : members;
    totalMatches += vis.length;
    if (filtering && vis.length === 0) continue; // hide groups with no matches
    listEl.appendChild(buildGroupHeader(g, filtering ? vis.length : undefined));
    // The collapsed state is always respected, filtering or not — a collapsed
    // group with matches still shows its (filtered) count on the header above,
    // so matches aren't invisible, but the toggle itself must keep working the
    // same way in every mode (it used to force every group open while
    // filtering, which made the collapse/expand caret look broken).
    if (!g.collapsed) {
      for (const id of vis) listEl.appendChild(buildRow(sessions.get(id)));
    }
  }

  const ungrouped = sessionOrder.filter(
    (id) => sessions.has(id) && !claimed.has(id),
  );
  const visUngrouped = filtering
    ? ungrouped.filter((id) => passesFilter(sessions.get(id)))
    : ungrouped;
  totalMatches += visUngrouped.length;
  if (grouped && (!filtering || visUngrouped.length))
    listEl.appendChild(buildUngroupedHeader(visUngrouped.length));
  if (!grouped || !ungroupedCollapsed) {
    for (const id of visUngrouped)
      listEl.appendChild(buildRow(sessions.get(id)));
  }

  if (machineSections) {
    const remote = machineSections.render({
      search: sessionSearch,
      liveOnly: sessionFilter === "live",
    });
    totalMatches += remote.matches;
    listEl.appendChild(remote.el);
  }

  if (filtering && totalMatches === 0) {
    const hint = document.createElement("div");
    hint.className = "filter-empty";
    const q = sessionSearch.trim();
    hint.textContent = q ? `No sessions match “${q}”.` : "No running sessions.";
    listEl.appendChild(hint);
  }
}

// Recent: when each session's transcript was last written, which covers
// every session, running or not, whichever client drove it.
const RECENT_MS = 24 * 60 * 60 * 1000;
const RECENT_POLL_MS = 15000;
let transcriptMtimes = new Map(); // session id -> ms
let recentTimer = null;

function recentAt(s) {
  return transcriptMtimes.get(s.id) || 0;
}

function renderRecentList() {
  const ids = sessionOrder
    .filter((id) => passesFilter(sessions.get(id)))
    .sort((a, b) => recentAt(sessions.get(b)) - recentAt(sessions.get(a)));
  const active = ids.filter((id) => sessions.get(id).live);
  const inactive = ids.filter((id) => !sessions.get(id).live);
  for (const [label, section] of [
    ["Active", active],
    ["Inactive", inactive],
  ]) {
    if (!section.length) continue;
    listEl.appendChild(buildRecentSectionHeader(label, section.length));
    for (const id of section) listEl.appendChild(buildRow(sessions.get(id)));
  }
  if (!ids.length) {
    const hint = document.createElement("div");
    hint.className = "filter-empty";
    const q = sessionSearch.trim();
    hint.textContent = q
      ? `No recent sessions match “${q}”.`
      : "Nothing updated in the last day.";
    listEl.appendChild(hint);
  }
}

function buildRecentSectionHeader(label, count) {
  const header = document.createElement("div");
  header.className = "recent-section";
  const name = document.createElement("span");
  name.className = "group-name";
  name.textContent = label;
  const c = document.createElement("span");
  c.className = "group-count";
  c.textContent = String(count);
  header.append(name, c);
  return header;
}

let recentGen = 0;
async function refreshRecent() {
  clearTimeout(recentTimer);
  const gen = ++recentGen;
  if (sessionFilter !== "recent") return;
  try {
    const mtimes = await invoke("session_mtimes", {
      ids: [...sessions.keys()],
      profileId: PROFILE_ID,
    });
    if (gen !== recentGen) return;
    const next = new Map(
      Object.entries(mtimes).map(([id, secs]) => [id, secs * 1000]),
    );
    const key = (m) => [...m].sort().join();
    const changed = key(next) !== key(transcriptMtimes);
    transcriptMtimes = next;
    if (changed && sessionFilter === "recent") renderSessionList();
  } catch {}
  if (gen === recentGen && sessionFilter === "recent")
    recentTimer = setTimeout(refreshRecent, RECENT_POLL_MS);
}

function buildGroupHeader(g, count) {
  const header = document.createElement("div");
  header.className = "group-header";
  header.dataset.group = g.id;
  if (g.collapsed && groupAsking(g.id)) header.classList.add("asking");

  const caret = document.createElement("span");
  caret.className = "group-caret";
  caret.textContent = g.collapsed ? "▸" : "▾";
  const name = document.createElement("span");
  name.className = "group-name";
  name.textContent = g.name;
  if (g.dir) name.title = `auto-adds sessions under ${g.dir}`;
  const countEl = document.createElement("span");
  countEl.className = "group-count";
  countEl.textContent = String(
    count ?? [...sessions.values()].filter((s) => s.groupId === g.id).length,
  );
  const add = document.createElement("button");
  add.type = "button";
  add.className = "group-add";
  add.textContent = "+";
  add.title = `New session in ${g.name}`;
  add.setAttribute("aria-label", add.title);
  add.addEventListener("click", (e) => {
    e.stopPropagation();
    openNewSession(g.id);
  });
  header.append(caret, name, countEl, add);

  header.addEventListener("click", () => {
    if (justDragged || name.isContentEditable) return;
    g.collapsed = !g.collapsed;
    persist();
    renderSessionList();
  });
  name.addEventListener("dblclick", (e) => {
    e.stopPropagation();
    startRenameGroup(g, name);
  });
  header.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    e.stopPropagation();
    openContextMenu(e, "group", g.id);
  });
  header.addEventListener("mousedown", (e) =>
    dragStart(e, "group", g.id, header),
  );
  return header;
}

function buildUngroupedHeader(count) {
  const header = document.createElement("div");
  header.className = "group-header";
  if (ungroupedCollapsed && groupAsking(null)) header.classList.add("asking");
  const caret = document.createElement("span");
  caret.className = "group-caret";
  caret.textContent = ungroupedCollapsed ? "▸" : "▾";
  const name = document.createElement("span");
  name.className = "group-name";
  name.textContent = "Ungrouped";
  const c = document.createElement("span");
  c.className = "group-count";
  c.textContent = String(count);
  header.append(caret, name, c);
  header.addEventListener("click", () => {
    ungroupedCollapsed = !ungroupedCollapsed;
    persist();
    renderSessionList();
  });
  header.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    e.stopPropagation();
    openContextMenu(e, "ungrouped", null);
  });
  return header;
}

function buildRow(s) {
  const row = document.createElement("div");
  row.className = "session-row";
  if (s.id === activeId) row.classList.add("active");
  if (s.exited) row.classList.add("exited");
  else if (!s.live) row.classList.add("cold"); // restored, not yet resumed
  const bg = s.id !== activeId;
  if (bg && s.attention) row.classList.add("has-attention");
  else if (bg && s.working) row.classList.add("working");
  if (isAsking(s)) row.classList.add("asking");
  row.dataset.id = s.id;

  const badge = document.createElement("span");
  badge.className = "s-badge"; // activity/attention dot (working / has-attention)
  const name = document.createElement("span");
  name.className = "s-name";
  name.textContent = s.name + (s.exited ? " (exited)" : "");
  const cwdLine = !s.live && !s.exited ? `${s.cwd} — click to resume` : s.cwd;
  name.title = `${s.name}\n${cwdLine}\nsession: ${s.id}`;
  const close = document.createElement("span");
  close.className = "s-close";
  close.textContent = "✕";
  close.title = "Close session";
  row.append(badge);
  if (s.incognito) {
    const inc = document.createElement("span");
    inc.className = "s-incognito";
    inc.textContent = "🕶";
    inc.title = "Incognito — isolated config dir, nothing saved to disk";
    row.append(inc);
  }
  if (s.wantYolo) {
    const y = document.createElement("span");
    y.className = "s-yolo";
    y.textContent = "⚡";
    y.title = "YOLO mode — runs tools without asking for permission";
    row.append(y);
  }
  if (s.noSuspend) {
    const pin = document.createElement("span");
    pin.className = "s-pinned";
    pin.textContent = "📌";
    pin.title = "Exempt from idle auto-suspend";
    row.append(pin);
  }
  if (s.muted) {
    const m = document.createElement("span");
    m.className = "s-pinned";
    m.textContent = "🔕";
    m.title = "Notifications muted";
    row.append(m);
  }
  if (s.suspended && !s.live && !s.exited) {
    const z = document.createElement("span");
    z.className = "s-suspended";
    z.textContent = "💤";
    z.title = "Suspended to free memory — click to resume";
    row.append(z);
  }
  const text = document.createElement("span");
  text.className = "s-text";
  const sub = document.createElement("span");
  sub.className = "s-sub";
  sub.textContent = sessionSubtitle(s);
  text.append(name, sub);
  row.append(text);
  if (s.pr && s.pr.prUrl) {
    const pr = document.createElement("span");
    pr.className = "s-pr";
    pr.textContent = `#${s.pr.prNumber}`;
    pr.title = `Pull request ${s.pr.prUrl} — click to open`;
    pr.addEventListener("click", (e) => {
      e.stopPropagation();
      invoke("open_url", { url: s.pr.prUrl }).catch(() => {});
    });
    row.append(pr);
  }
  // Quick suspend (same as the context menu's), shown on hover like close.
  if (canSuspend(s)) {
    const sus = document.createElement("span");
    sus.className = "s-suspend";
    sus.textContent = "💤";
    sus.title = "Suspend (free memory) — resumable later";
    sus.addEventListener("click", (e) => {
      e.stopPropagation();
      suspendSession(s.id);
    });
    row.append(sus);
  }
  row.append(close);

  row.addEventListener("click", (e) => {
    if (justDragged || e.target === close || name.isContentEditable) return;
    if (s.suspended && !s.live) {
      requestWake(s.id); // confirm before re-spawning claude
      return;
    }
    setActive(s.id);
  });
  close.addEventListener("click", (e) => {
    e.stopPropagation();
    requestClose(s.id);
  });
  name.addEventListener("dblclick", (e) => {
    e.stopPropagation();
    startRenameSession(s, name);
  });
  row.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    e.stopPropagation();
    openContextMenu(e, "session", s.id);
  });
  setupLongPressContextMenu(row, (pos) =>
    openContextMenu(pos, "session", s.id),
  );
  row.addEventListener("mousedown", (e) => dragStart(e, "session", s.id, row));
  return row;
}

// --- drag-to-reorder (pointer-based; Tauri disables HTML5 drag events) ---
let drag = null; // { kind, id, startY, el, moved, section }
let justDragged = false; // set on drop so the ensuing click doesn't select/toggle

// `section` is the other machine's or profile's section a row is from
// ({ machine, profileId }); a drag stays within its own section.
function dragStart(e, kind, id, el, section = null) {
  if (
    e.button !== 0 ||
    e.target.closest(".s-close, .s-suspend") ||
    e.target.isContentEditable
  )
    return;
  justDragged = false;
  drag = { kind, id, startY: e.clientY, el, moved: false, section };
}

listEl.addEventListener("mousedown", (e) => {
  const el = e.target.closest(
    ".machine-row, .machine-group:not([data-group=''])",
  );
  if (!el) return;
  const section = {
    machine: el.dataset.machine,
    profileId: el.dataset.profile || null,
  };
  if (el.classList.contains("machine-row"))
    dragStart(e, "session", el.dataset.id, el, section);
  else dragStart(e, "group", el.dataset.group, el, section);
});

// A drop ends in a click on a section row or header; don't let it open or
// toggle (the window's own rows check justDragged themselves).
listEl.addEventListener(
  "click",
  (e) => {
    if (justDragged && e.target.closest("[data-machine]")) {
      justDragged = false;
      e.stopPropagation();
    }
  },
  true,
);

function clearDropMarks() {
  for (const el of listEl.querySelectorAll(
    ".drop-before, .drop-after, .drop-into",
  ))
    el.classList.remove("drop-before", "drop-after", "drop-into");
}

// The group header element for a group id (null = the Ungrouped header).
function groupHeaderEl(groupId) {
  if (groupId)
    return listEl.querySelector(`.group-header[data-group="${groupId}"]`);
  return [...listEl.querySelectorAll(".group-header")].find(
    (h) => !h.dataset.group,
  );
}

// The sidebar item under a y coordinate, and whether to drop before or after
// it, among the window's own rows or else a section's.
function dropTarget(y, section = null) {
  const items = [
    ...listEl.querySelectorAll(
      section
        ? `.machine-row${sectionSelector(section.machine, section.profileId)}, .machine-group${sectionSelector(section.machine, section.profileId)}`
        : ".session-row:not(.machine-row), .group-header:not(.machine-group, .machine-header, .profile-header)",
    ),
  ];
  if (!items.length) return null;
  for (const el of items) {
    const r = el.getBoundingClientRect();
    // First item the cursor is within or above; its half decides before/after.
    // (Using the bottom edge lets the lower half of a group's last row read as
    // "after" — the drop point for the end of a group.)
    if (y <= r.bottom) return { el, before: y < r.top + r.height / 2 };
  }
  return { el: items[items.length - 1], before: false };
}

document.addEventListener("mousemove", (e) => {
  if (!drag) return;
  if (!drag.moved) {
    if (Math.abs(e.clientY - drag.startY) < 4) return;
    drag.moved = true;
    document.body.classList.add("dragging");
    drag.el.classList.add("drag-src");
  }
  clearDropMarks();
  const t = dropTarget(e.clientY, drag.section);
  if (!t || t.el === drag.el) return;

  const onHeader = t.el.classList.contains("group-header");
  if (drag.section) {
    if (drag.kind === "session" && onHeader) t.el.classList.add("drop-into");
    else t.el.classList.add(t.before ? "drop-before" : "drop-after");
    return;
  }
  if (drag.kind === "session" && onHeader) {
    // Over a COLLAPSED group: expand it so its rows show and the session can be
    // dropped at an exact position (next mousemove computes it among the rows).
    const gid = t.el.dataset.group || null;
    const collapsedGroup =
      gid && groups.find((x) => x.id === gid && x.collapsed);
    if (collapsedGroup || (!gid && ungroupedCollapsed)) {
      if (collapsedGroup) collapsedGroup.collapsed = false;
      else ungroupedCollapsed = false;
      persist();
      renderSessionList();
      const again = listEl.querySelector(`.session-row[data-id="${drag.id}"]`);
      if (again) {
        drag.el = again; // re-acquire the dragged row after the re-render
        again.classList.add("drag-src");
      }
      return;
    }
    // Dropping on a header means "into this group" — ring only, no line
    // (avoids a doubled top line where the ring meets the drop line).
    groupHeaderEl(targetGroupId(t))?.classList.add("drop-into");
    return;
  }
  t.el.classList.add(t.before ? "drop-before" : "drop-after");
  // A session landing among another group's rows: also highlight that group.
  if (drag.kind === "session") {
    const s = sessions.get(drag.id);
    const tg = targetGroupId(t);
    if (s && (s.groupId ?? null) !== tg)
      groupHeaderEl(tg)?.classList.add("drop-into");
  }
});

document.addEventListener("mouseup", (e) => {
  if (!drag) return;
  const d = drag;
  drag = null;
  document.body.classList.remove("dragging");
  d.el.classList.remove("drag-src");
  clearDropMarks();
  if (!d.moved) return; // a plain click; let the click handler run
  justDragged = true;
  const t = dropTarget(e.clientY, d.section);
  if (t && d.section) dropInSection(d, t);
  else if (t) {
    if (d.kind === "session") dropSession(d.id, t);
    else dropGroup(d.id, t);
  }
});

// WebKitGTK ignores `user-select: none` alone here — also block selectstart in
// the sidebar (except while renaming, where the target may be a text node).
document.getElementById("sidebar").addEventListener("selectstart", (e) => {
  const node = e.target;
  const el = node.nodeType === 1 ? node : node.parentElement;
  if (el?.closest('[contenteditable="true"]')) return;
  e.preventDefault();
});

// Same for the settings dialog (WebKitGTK ignores user-select alone); inputs and
// textareas stay selectable so their text can still be edited.
document
  .getElementById("settings-modal")
  .addEventListener("selectstart", (e) => {
    const node = e.target;
    const el = node.nodeType === 1 ? node : node.parentElement;
    if (el?.closest('input, textarea, [contenteditable="true"]')) return;
    e.preventDefault();
  });

// The group a drop target belongs to ("" header → null / Ungrouped).
function targetGroupId(t) {
  if (t.el.classList.contains("group-header"))
    return t.el.dataset.group || null;
  const ts = sessions.get(t.el.dataset.id);
  return ts ? (ts.groupId ?? null) : null;
}

function dropSession(id, t) {
  const s = sessions.get(id);
  if (!s) return;
  if (!t.el.classList.contains("group-header") && t.el.dataset.id === id)
    return;
  s.groupId = targetGroupId(t);
  const oi = sessionOrder.indexOf(id);
  if (oi !== -1) sessionOrder.splice(oi, 1);

  if (t.el.classList.contains("group-header")) {
    // top of that group (or end if empty)
    const first = sessionOrder.findIndex(
      (x) => (sessions.get(x)?.groupId ?? null) === s.groupId,
    );
    if (first === -1) sessionOrder.push(id);
    else sessionOrder.splice(first, 0, id);
  } else {
    let ai = sessionOrder.indexOf(t.el.dataset.id);
    if (ai === -1) ai = sessionOrder.length - 1;
    else if (!t.before) ai += 1;
    sessionOrder.splice(ai, 0, id);
  }
  persist();
  renderSessionList();
}

function dropGroup(id, t) {
  const from = groups.findIndex((g) => g.id === id);
  if (from === -1) return;
  const targetGid = targetGroupId(t);
  const [g] = groups.splice(from, 1);
  let to = groups.findIndex((x) => x.id === targetGid);
  if (to === -1)
    groups.push(g); // dropped in the Ungrouped area → last
  else {
    if (!t.before) to += 1;
    groups.splice(to, 0, g);
  }
  persist();
  renderSessionList();
}

// dropSession and dropGroup for a section: the same places, through its API.
function dropInSection(d, t) {
  const { machine, profileId } = d.section;
  const onHeader = t.el.classList.contains("group-header");
  const groupOf = (id) =>
    machineSections.session(machine, id, profileId)?.groupId ?? null;
  const targetGroup = onHeader
    ? t.el.dataset.group || null
    : groupOf(t.el.dataset.id);
  const call = (command, args) =>
    callOn(machine === LOCAL ? null : machine, profileId, command, args).catch(
      reportError,
    );
  if (d.kind === "group") {
    const order = sectionGroups(d.section).map((g) => g.id);
    if (targetGroup === d.id) return;
    const beforeId = !targetGroup
      ? null
      : t.before
        ? targetGroup
        : (order[order.indexOf(targetGroup) + 1] ?? null);
    if (beforeId === d.id) return;
    return call("group_move", { id: d.id, beforeId });
  }
  let beforeId = null;
  if (onHeader) {
    const first = t.el.nextElementSibling;
    if (first?.classList.contains("machine-row")) beforeId = first.dataset.id;
  } else if (t.before) beforeId = t.el.dataset.id;
  else {
    const next = t.el.nextElementSibling;
    if (
      next?.classList.contains("machine-row") &&
      groupOf(next.dataset.id) === targetGroup
    )
      beforeId = next.dataset.id;
  }
  if (beforeId === d.id) return;
  if (beforeId == null && !onHeader && t.el.dataset.id === d.id) return;
  call("session_move", { id: d.id, groupId: targetGroup, beforeId });
}

// --- inline rename (shared by sessions and groups) ---
function editInline(el, current, commit) {
  el.contentEditable = "true";
  el.spellcheck = false;
  el.focus();
  const range = document.createRange();
  range.selectNodeContents(el);
  const sel = window.getSelection();
  sel.removeAllRanges();
  sel.addRange(range);

  el.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      el.blur();
    } else if (e.key === "Escape") {
      e.preventDefault();
      el.textContent = current;
      el.blur();
    }
  });
  el.addEventListener(
    "blur",
    () => {
      el.contentEditable = "false";
      const v = el.textContent.trim();
      if (v && v !== current) commit(v);
      renderSessionList();
    },
    { once: true },
  );
}

function startRenameSession(s, el) {
  editInline(el, s.name, (v) => {
    s.name = v;
    if (s.id === activeId) updateTitle();
    persist();
  });
}

function startRenameGroup(g, el) {
  editInline(el, g.name, (v) => {
    g.name = v;
    persist();
  });
}

const isRenameKey = (e) =>
  e.key === "F2" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey;

// F2: rename the sidebar row under the pointer, else the session shown.
function renameFromKeyboard() {
  const row =
    listEl.querySelector(
      ".session-row:hover, .group-header[data-group]:not([data-group='']):hover",
    ) ||
    listEl.querySelector(
      remoteView
        ? `.machine-row${sectionSelector(remoteView.machine, remoteView.profileId)}[data-id="${CSS.escape(remoteView.id)}"]`
        : `.session-row[data-id="${CSS.escape(activeId ?? "")}"]`,
    );
  const name = row?.querySelector(".s-name, .group-name");
  if (!name || !name.offsetParent || name.isContentEditable) return;
  if (row.dataset.machine !== undefined) return renameSectionFromKeyboard(row);
  const g = row.dataset.group && groups.find((x) => x.id === row.dataset.group);
  const s = !row.dataset.group && sessions.get(row.dataset.id);
  if (!g && !s) return;
  const back = document.activeElement;
  // Enter/Escape blur to nowhere; hand focus back (usually the terminal).
  name.addEventListener(
    "focusout",
    (e) => {
      if (!e.relatedTarget && back?.isConnected) back.focus();
    },
    { once: true },
  );
  if (g) startRenameGroup(g, name);
  else startRenameSession(s, name);
}

// --- right-click context menu ---
let contextMenuEl = null;

function closeContextMenu() {
  contextMenuEl?.remove();
  contextMenuEl = null;
}

// Position each fly-out submenu inside `container` so it stays on screen: flip it
// left when it would overflow the right edge, flip it up when it would overflow the
// bottom (and there's more room above), and clamp its height to the space left in
// the chosen direction. Submenus are display:none until hover, so each is measured
// by briefly forcing display:block (synchronous — no visible flash).
function positionSubmenus(container) {
  const margin = 6;
  for (const parent of container.querySelectorAll(".context-parent")) {
    const sub = parent.querySelector(".context-submenu");
    if (!sub) continue;
    sub.classList.remove("submenu-left", "submenu-up");
    sub.style.maxHeight = "";
    const prevDisplay = sub.style.display;
    sub.style.display = "block";
    const subW = sub.offsetWidth;
    const subH = sub.scrollHeight;
    sub.style.display = prevDisplay;

    const pr = parent.getBoundingClientRect();
    if (pr.right + subW + margin > window.innerWidth)
      sub.classList.add("submenu-left");

    const spaceBelow = window.innerHeight - (pr.top - 5) - margin;
    const spaceAbove = pr.bottom + 5 - margin;
    if (subH > spaceBelow && spaceAbove > spaceBelow)
      sub.classList.add("submenu-up");
    const avail = sub.classList.contains("submenu-up")
      ? spaceAbove
      : spaceBelow;
    if (subH > avail) sub.style.maxHeight = `${Math.max(120, avail)}px`;
  }
}

function execCommandCopy(text) {
  const prev = document.activeElement;
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.style.cssText = "position:fixed;opacity:0";
  document.body.appendChild(ta);
  ta.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    /* ignore */
  }
  ta.remove();
  prev?.focus?.(); // select() moved focus off the terminal's input
  return ok;
}

// Resolves once the text is on the clipboard; rejects with the reason if it
// couldn't be put there. Chrome can leave the async writeText() pending forever
// on a page that isn't focused or visible (neither resolving nor rejecting, so
// no fallback would ever run) — hence the timeout.
async function copyText(text) {
  // navigator.clipboard is undefined outright (not just failing) on an insecure
  // origin — e.g. a remote browser over plain http://<lan-ip> — and `a?.b().c()`
  // short-circuits the whole chain including .catch(), so that case needs its
  // own branch rather than relying on the promise rejecting into the fallback.
  if (navigator.clipboard?.writeText) {
    try {
      await Promise.race([
        navigator.clipboard.writeText(text),
        new Promise((_, reject) =>
          setTimeout(
            () =>
              reject(
                new Error("the browser didn't respond (is the tab focused?)"),
              ),
            2000,
          ),
        ),
      ]);
      return;
    } catch (e) {
      if (execCommandCopy(text)) return;
      throw e;
    }
  }
  if (!execCommandCopy(text)) throw new Error("the browser refused the copy");
}

let toastEl = null;
let toastTimer = null;
function showToast(msg, isError = false, ms = isError ? 4000 : 1500) {
  if (!toastEl) {
    toastEl = document.createElement("div");
    toastEl.id = "toast";
    document.body.appendChild(toastEl);
  }
  toastEl.textContent = msg;
  toastEl.classList.toggle("error", isError);
  toastEl.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    toastEl.hidden = true;
  }, ms);
}

// copyText plus a visible result: a copy that silently fails is
// indistinguishable from one that worked until the moment you try to paste.
async function copyWithFeedback(text) {
  try {
    await copyText(text);
    showToast(`Copied ${text.length} characters`);
  } catch (e) {
    showToast(`Couldn't copy: ${e?.message || e}`, true);
  }
}

// OSC 52 ("set clipboard"): `ESC ] 52 ; <targets> ; <base64> BEL`. This is how a
// program in the terminal puts text on the *viewer's* clipboard. claude does
// exactly that (alongside running a native clipboard tool on the machine it
// runs on) whenever you select text in its UI or run /copy — and it prints "copied
// N chars to clipboard" either way. The native tool only reaches the host's
// clipboard, which is no use when you're looking at this through a browser, and
// xterm.js ignores OSC 52 unless a handler is registered — so the copy
// succeeded, on the wrong machine.
const OSC52_MAX_CHARS = 1_000_000;
function handleOsc52(data) {
  const payload = data.slice(data.indexOf(";") + 1);
  // "?" asks us to *report* the clipboard back to the program — never answer
  // that, it would hand whatever you last copied to anything printing to the
  // terminal.
  if (data.indexOf(";") === -1 || !payload || payload === "?") return true;
  let text;
  try {
    const bytes = Uint8Array.from(atob(payload), (c) => c.charCodeAt(0));
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return true; // not valid base64/UTF-8 — ignore rather than copy garbage
  }
  if (!text) return true;
  if (text.length > OSC52_MAX_CHARS) {
    showToast("Ignored a terminal copy request over 1 MB", true);
    return true;
  }
  // Shown every time (never silent): any program printing to the terminal can
  // send this, including text from a file or web page claude was asked to read.
  copyWithFeedback(text);
  return true;
}

// The folder the session is actually in — for a -w session that's its worktree,
// recorded in the transcript — falling back to the folder it was started in
// (incognito sessions keep their transcript elsewhere).
async function openInEditor(s) {
  // A browser can't launch an editor on the host, so it opens VS Code in the
  // browser (served by the host under /editor) instead. The tab is opened
  // before the await below — browsers block window.open once the click's
  // user gesture is spent.
  const tab = IS_REMOTE ? window.open("", "_blank") : null;
  const cwd = await invoke("session_cwd", {
    id: s.id,
    profileId: profileOf(s),
  }).catch(() => null);
  if (IS_REMOTE) {
    if (!tab) return showToast("Allow pop-ups to open the editor", true);
    tab.location.href = `/editor/?folder=${encodeURIComponent(cwd || s.cwd)}`;
    return;
  }
  invoke("open_in_editor", {
    path: cwd || s.cwd,
    editor: settings.editorCommand || null,
  }).catch((e) => showToast(String(e), true));
}

async function openInTerminal(s) {
  const cwd = await invoke("session_cwd", {
    id: s.id,
    profileId: profileOf(s),
  }).catch(() => null);
  invoke("open_in_terminal", {
    path: cwd || s.cwd,
    terminal: settings.terminalCommand || null,
  }).catch((e) => showToast(String(e), true));
}

// The editor and terminal dropdowns: apps detected on this machine (fetched
// once, on the first open), the current choice ticked, then a way to type a
// custom command in Settings.
const editorMenu = document.getElementById("editor-menu");
const terminalMenu = document.getElementById("terminal-menu");
const launchMenus = {
  editor: {
    menu: editorMenu,
    detect: "detect_editors",
    setting: "editorCommand",
    fallback: () => "code",
    input: "set-editor",
    open: openInEditor,
  },
  terminal: {
    menu: terminalMenu,
    detect: "detect_terminals",
    setting: "terminalCommand",
    // Blank runs the first detected terminal (see open_in_terminal).
    fallback: (found) => found[0]?.command || "",
    input: "set-terminal",
    open: openInTerminal,
  },
};
const firstWord = (cmd) => (cmd || "").trim().split(/\s+/)[0];

// The app an icon was found for, else its initial on a tile.
function appIcon(app) {
  if (app?.icon) {
    return Object.assign(document.createElement("img"), {
      className: "app-icon",
      src: app.icon,
      alt: "",
    });
  }
  return Object.assign(document.createElement("span"), {
    className: "app-icon app-icon-letter",
    textContent: (app?.name || "?").trim().charAt(0).toUpperCase(),
  });
}

async function detectLaunchApps(kind) {
  const m = launchMenus[kind];
  m.detected ??= (await invoke(m.detect).catch(() => null)) || [];
  return m.detected;
}

// What the setting runs: a detected app, or a custom command shown with the
// icon of the detected app it starts (e.g. ghostty with extra flags).
function launchChoice(kind) {
  const m = launchMenus[kind];
  const found = m.detected || [];
  const command = settings[m.setting] || m.fallback(found);
  const exact = found.find((x) => x.command === command);
  if (exact) return { ...exact, custom: false };
  const base = found.find((x) => firstWord(x.command) === firstWord(command));
  return {
    name: command,
    command,
    icon: base?.icon,
    custom: !!settings[m.setting],
  };
}

function launchItem(app, current, className) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = className + (current ? " current" : "");
  b.title = app.command;
  const name = Object.assign(document.createElement("span"), {
    className: "launch-name",
    textContent: app.name,
  });
  b.append(appIcon(app), name);
  if (current) b.append("✓");
  return b;
}

function launchCustomItem(current, className) {
  const b = launchItem(
    { name: "Custom command…", command: "" },
    current,
    className,
  );
  b.querySelector(".app-icon").textContent = "…";
  return b;
}

async function buildLaunchMenu(kind) {
  const m = launchMenus[kind];
  await detectLaunchApps(kind);
  const choice = launchChoice(kind);
  const items = [...m.detected];
  if (choice.command && !items.some((x) => x.command === choice.command))
    items.unshift({ ...choice, name: `Custom: ${choice.command}` });
  m.menu.replaceChildren();
  for (const app of items) {
    const b = launchItem(app, app.command === choice.command, "launch-item");
    b.addEventListener("click", () => {
      settings[m.setting] = app.command;
      persist();
      const s = sessions.get(activeId);
      if (s) m.open(s);
    });
    m.menu.appendChild(b);
  }
  if (items.length)
    m.menu.appendChild(
      Object.assign(document.createElement("div"), {
        className: "dropdown-sep",
      }),
    );
  const custom = launchCustomItem(false, "launch-item");
  custom.addEventListener("click", () => {
    openSettings();
    showSettingsSection("general");
    editLaunchCustom(kind);
  });
  m.menu.appendChild(custom);
}

// Settings: the same choice as a dropdown, with a text box for a custom
// command, shown while one is in use or being typed.
async function renderLaunchSetting(kind) {
  const m = launchMenus[kind];
  await detectLaunchApps(kind);
  const choice = launchChoice(kind);
  document.getElementById(`${m.input}-icon`).replaceChildren(appIcon(choice));
  document.getElementById(`${m.input}-label`).textContent = choice.custom
    ? "Custom"
    : choice.name || "None found";
  document.getElementById(m.input).hidden = !choice.custom && !m.editingCustom;
}

function editLaunchCustom(kind) {
  const m = launchMenus[kind];
  m.editingCustom = true;
  const input = document.getElementById(m.input);
  input.hidden = false;
  input.focus();
}

function buildLaunchSettingMenu(kind) {
  const m = launchMenus[kind];
  const menu = document.getElementById(`${m.input}-menu`);
  const choice = launchChoice(kind);
  menu.replaceChildren();
  for (const app of m.detected || []) {
    const b = launchItem(
      app,
      !choice.custom && app.command === choice.command,
      "ns-menu-item launch-item",
    );
    b.addEventListener("click", () => {
      settings[m.setting] = app.command;
      document.getElementById(m.input).value = app.command;
      m.editingCustom = false;
      persist();
      menu.hidden = true;
      renderLaunchSetting(kind);
    });
    menu.appendChild(b);
  }
  if (m.detected?.length)
    menu.appendChild(
      Object.assign(document.createElement("div"), {
        className: "ns-menu-sep",
      }),
    );
  const custom = launchCustomItem(choice.custom, "ns-menu-item launch-item");
  custom.addEventListener("click", () => {
    menu.hidden = true;
    editLaunchCustom(kind);
  });
  menu.appendChild(custom);
}

for (const kind of Object.keys(launchMenus)) {
  const { input } = launchMenus[kind];
  const menu = document.getElementById(`${input}-menu`);
  document.getElementById(`${input}-btn`).addEventListener("click", (e) => {
    e.stopPropagation();
    const willOpen = menu.hidden;
    closeLaunchSettingMenus();
    if (willOpen) {
      buildLaunchSettingMenu(kind);
      menu.hidden = false;
    }
  });
}

function closeLaunchSettingMenus() {
  for (const { input } of Object.values(launchMenus))
    document.getElementById(`${input}-menu`).hidden = true;
}

function openContextMenu(e, kind, id) {
  closeContextMenu();
  const items = [];

  if (kind === "session") {
    const s = sessions.get(id);
    if (!s) return;
    items.push({
      label: "Rename",
      run: () => {
        const el = listEl.querySelector(
          `.session-row[data-id="${id}"] .s-name`,
        );
        if (el) startRenameSession(s, el);
      },
    });
    if (!IS_REMOTE) {
      items.push({ label: "Open in new window", run: () => popOutSession(id) });
    }
    items.push({ label: "Open in editor", run: () => openInEditor(s) });
    if (!IS_REMOTE)
      items.push({ label: "Open in terminal", run: () => openInTerminal(s) });
    if (s.live) {
      // Resume can't pass --remote-control (the CLI would fail reconnecting to a
      // dead registration), so enable it in-session — a fresh registration.
      items.push({
        label: "Enable remote control",
        run: () =>
          (s.kind === "chat"
            ? chatControl(s, { subtype: "remote_control", enabled: true })
            : invoke("write_pty", { id, data: "/remote-control\r" })
          ).catch(() => {}),
      });
    }
    if (s.live && s.kind !== "chat") {
      // A live session's PTY size is driven by whichever client last resized
      // it — see resize_pty/claim_control. If another client's window has been
      // driving it, force this client's actual current size through
      // immediately (not via fit(), which no-ops if xterm's own idea of its
      // size hasn't itself changed) rather than waiting for a real resize.
      items.push({
        label: "Take over display",
        run: () =>
          invoke("claim_control", { id, clientId: CLIENT_ID })
            .then(() =>
              invoke("resize_pty", {
                id,
                cols: s.term.cols,
                rows: s.term.rows,
                clientId: CLIENT_ID,
              }),
            )
            .catch(() => {}),
      });
    }
    if (canSuspend(s)) {
      items.push({
        label: "Suspend (free memory)",
        run: () => suspendSession(id),
      });
    }
    items.push({
      label: "YOLO mode (skip permissions)",
      current: !!s.wantYolo,
      run: () => toggleYolo(id),
    });
    items.push({
      label: s.live ? "Restart session" : "Start session",
      run: () => restartSession(id),
    });
    if (!s.incognito) {
      items.push({
        label:
          s.kind === "chat" ? "Switch to terminal view" : "Switch to chat view",
        run: () => switchView(id),
      });
    }
    items.push({
      label: "Mute notifications",
      current: !!s.muted,
      run: () => toggleMuted(id),
    });
    if (!s.incognito) {
      items.push({
        label: "Never auto-suspend",
        current: !!s.noSuspend,
        run: () => toggleNoSuspend(id),
      });
    }
    if (splitIds.includes(id)) {
      items.push({
        label: "Remove from split",
        run: () => removeFromSplit(id),
      });
    } else if (splitIds.length < SPLIT_MAX) {
      items.push({ label: "Add to split view", run: () => addToSplit(id) });
    }
    if (s.pr && s.pr.prUrl) {
      items.push({
        label: `Open PR #${s.pr.prNumber}`,
        run: () => invoke("open_url", { url: s.pr.prUrl }).catch(() => {}),
      });
    }
    items.push({
      label: "Copy session ID",
      run: () => copyWithFeedback(s.id),
    });
    items.push({ sep: true });
    const moveTo = [
      {
        label: "Ungrouped",
        current: s.groupId == null,
        run: () => moveSession(id, null),
      },
      ...groups.map((g) => ({
        label: g.name,
        current: g.id === s.groupId,
        run: () => moveSession(id, g.id),
      })),
      { sep: true },
      {
        label: "New group…",
        run: () => {
          const g = createGroup();
          moveSession(id, g.id);
        },
      },
    ];
    items.push({ label: "Move to group", submenu: moveTo });
    items.push({ sep: true });
    items.push({
      label: "Close session",
      danger: true,
      run: () => requestClose(id),
    });
  } else if (kind === "machine-session") {
    // The "session" menu above, for a session from another machine or
    // profile: what its API can do there.
    const info = id;
    const call = (command, args = {}) =>
      callOn(info.machine, info.profileId, command, {
        id: info.id,
        ...args,
      }).catch(reportError);
    items.push({ label: "Rename", run: () => renameSectionRow(info) });
    items.push(
      info.machine
        ? {
            label: "Open in its machine's window",
            run: () => openRemoteWindow(info.machine, info.id),
          }
        : {
            label: "Open in its profile's window",
            run: () =>
              invoke("open_profile_window", {
                id: info.profileId,
                name: info.profileName,
              }).catch(reportError),
          },
    );
    if (!info.machine) {
      items.push({ label: "Open in editor", run: () => openInEditor(info) });
      items.push({
        label: "Open in terminal",
        run: () => openInTerminal(info),
      });
    }
    if (info.live)
      items.push({
        label: "Enable remote control",
        run: () =>
          info.kind === "terminal"
            ? call("write_pty", { data: "/remote-control\r" })
            : call("chat_control", {
                request: { subtype: "remote_control", enabled: true },
              }),
      });
    if (info.live && info.kind === "terminal" && isRemoteShown(info))
      items.push({
        label: "Take over display",
        run: () => takeOverRemoteDisplay(remoteView),
      });
    if (info.live && !info.incognito)
      items.push({
        label: "Suspend (free memory)",
        run: () => remoteAction(info, "session_suspend"),
      });
    items.push({
      label: "YOLO mode (skip permissions)",
      current: !!info.wantYolo,
      run: () =>
        call("session_update", { patch: { wantYolo: !info.wantYolo } }),
    });
    if (!info.incognito) {
      items.push({
        label: info.live ? "Restart session" : "Start session",
        run: () => restartRemote(info),
      });
      items.push({
        label:
          info.kind === "terminal"
            ? "Switch to chat view"
            : "Switch to terminal view",
        run: () =>
          restartRemote(info, info.kind === "terminal" ? "chat" : "terminal"),
      });
    }
    items.push({
      label: "Mute notifications",
      current: !!info.muted,
      run: () => call("session_update", { patch: { muted: !info.muted } }),
    });
    if (!info.incognito)
      items.push({
        label: "Never auto-suspend",
        current: !!info.noSuspend,
        run: () =>
          call("session_update", { patch: { noSuspend: !info.noSuspend } }),
      });
    if (info.pr?.prUrl)
      items.push({
        label: `Open PR #${info.pr.prNumber}`,
        run: () => invoke("open_url", { url: info.pr.prUrl }).catch(() => {}),
      });
    items.push({
      label: "Copy session ID",
      run: () => copyWithFeedback(info.id),
    });
    items.push({ sep: true });
    const target = {
      machine: info.machine ?? LOCAL,
      profileId: info.profileId,
    };
    const moveTo = (groupId) => call("session_move", { groupId });
    items.push({
      label: "Move to group",
      submenu: [
        {
          label: "Ungrouped",
          current: info.groupId == null,
          run: () => moveTo(null),
        },
        ...sectionGroups(target).map((g) => ({
          label: g.name,
          current: g.id === info.groupId,
          run: () => moveTo(g.id),
        })),
        { sep: true },
        {
          label: "New group…",
          run: () => createSectionGroup(target, info.id),
        },
      ],
    });
    items.push({ sep: true });
    items.push({
      label: "Close session",
      danger: true,
      run: () => requestRemoteClose(info),
    });
  } else if (kind === "machine-header") {
    // The group, Ungrouped and blank-sidebar menus, for a section's headers.
    const target = id;
    if (target.kind === "group") {
      const g = sectionGroups(target).find((x) => x.id === target.groupId);
      if (!g) return;
      items.push({
        label: "New session here",
        run: () => openRemoteNewSession(target),
      });
      items.push({ sep: true });
      items.push({ label: "Rename", run: () => renameSectionGroup(target, g) });
      items.push({
        label: g.dir ? "Change auto-add folder…" : "Set auto-add folder…",
        run: () => setSectionGroupDir(target, g),
      });
      items.push({ sep: true });
      items.push({
        label: "Delete group",
        danger: true,
        run: () =>
          callOn(target.machine, target.profileId, "group_delete", {
            id: g.id,
          }).catch(reportError),
      });
    } else {
      items.push({
        label: target.kind === "ungrouped" ? "New session here" : "New session",
        run: () => openRemoteNewSession(target),
      });
      if (target.kind === "ungrouped") items.push({ sep: true });
      items.push({
        label: "New group",
        run: () => createSectionGroup(target, null),
      });
    }
  } else if (kind === "group") {
    const g = groups.find((x) => x.id === id);
    if (!g) return;
    items.push({ label: "New session here", run: () => openNewSession(id) });
    const tileable = sessionOrder.filter(
      (sid) =>
        sessions.get(sid)?.groupId === id && !sessions.get(sid).suspended,
    );
    if (tileable.length >= 2) {
      items.push({ label: "Tile group", run: () => tileGroup(id) });
    }
    items.push({ sep: true });
    items.push({
      label: "Rename",
      run: () => {
        const el = listEl.querySelector(
          `.group-header[data-group="${id}"] .group-name`,
        );
        if (el) startRenameGroup(g, el);
      },
    });
    items.push({
      label: g.dir ? "Change auto-add folder…" : "Set auto-add folder…",
      run: () => setGroupDir(g),
    });
    items.push({ sep: true });
    items.push({
      label: "Delete group",
      danger: true,
      run: () => deleteGroup(id),
    });
  } else if (kind === "profiles") {
    items.push({
      label: "Default",
      current: !PROFILE_ID,
      run: () => {
        if (IS_REMOTE) switchRemoteProfile(null);
        else if (PROFILE_ID) invoke("show_main_window").catch(() => {});
      },
    });
    for (const p of profiles) {
      items.push({
        label: p.name,
        current: p.id === PROFILE_ID,
        run: () =>
          IS_REMOTE
            ? switchRemoteProfile(p.id)
            : invoke("open_profile_window", { id: p.id, name: p.name }).catch(
                () => {},
              ),
      });
    }
    if (!IS_REMOTE && machines.length) {
      items.push({ sep: true });
      for (const m of machines)
        items.push({
          label: `${m.name} (machine)`,
          run: () => openMachineWindow(m),
        });
    }
    if (!IS_REMOTE) {
      items.push({ sep: true });
      items.push({
        label: "Manage profiles…",
        run: () => {
          openSettings();
          showSettingsSection("profiles");
        },
      });
    }
  } else if (kind === "ungrouped") {
    items.push({ label: "New session here", run: () => openNewSession(null) });
    items.push({ sep: true });
    items.push({ label: "New group", run: createGroupAndRename });
  } else {
    items.push({ label: "New session", run: () => openNewSession(null) });
    items.push({ label: "New group", run: createGroupAndRename });
  }

  const mkButton = (item, container) => {
    if (item.sep) {
      const sep = document.createElement("div");
      sep.className = "context-sep";
      container.appendChild(sep);
      return;
    }
    const btn = document.createElement("button");
    btn.textContent = item.label + (item.current ? "  ✓" : "");
    if (item.danger) btn.className = "danger";
    btn.addEventListener("click", () => {
      closeContextMenu();
      item.run();
    });
    container.appendChild(btn);
  };

  const menu = document.createElement("div");
  menu.className = "context-menu";
  for (const item of items) {
    if (item.submenu) {
      const parent = document.createElement("div");
      parent.className = "context-parent";
      const btn = document.createElement("button");
      btn.className = "context-parent-btn";
      const lbl = document.createElement("span");
      lbl.textContent = item.label;
      const chev = document.createElement("span");
      chev.className = "context-chevron";
      chev.textContent = "▸";
      btn.append(lbl, chev);
      const sub = document.createElement("div");
      sub.className = "context-submenu";
      for (const si of item.submenu) mkButton(si, sub);
      parent.append(btn, sub);
      menu.appendChild(parent);
      continue;
    }
    mkButton(item, menu);
  }

  document.body.appendChild(menu);
  const rect = menu.getBoundingClientRect();
  const x = Math.min(e.clientX, window.innerWidth - rect.width - 6);
  const y = Math.min(e.clientY, window.innerHeight - rect.height - 6);
  menu.style.left = `${Math.max(6, x)}px`;
  menu.style.top = `${Math.max(6, y)}px`;
  positionSubmenus(menu);
  contextMenuEl = menu;
}

listEl.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  openContextMenu(e, "sidebar", null);
});
window.addEventListener("blur", closeContextMenu);

// --- session lifecycle ---

const defaultKind = () => (settings.chatByDefault ? "chat" : "terminal");

// Register a session record (no terminal, no PTY yet).
function addSession(rec) {
  const s = {
    id: rec.id,
    cwd: rec.cwd,
    name: rec.name || baseName(rec.cwd),
    kind: rec.kind === "chat" ? "chat" : "terminal", // chat: stream-json view (chat.js)
    groupId: rec.groupId ?? null,
    spawnMode: rec.spawnMode || "resume", // how to spawn when materialized
    wantWorktree: !!rec.wantWorktree,
    wantModel: rec.wantModel || "",
    wantRemote: !!rec.wantRemote,
    incognito: !!rec.incognito, // isolated config dir, nothing saved to disk
    pr: rec.pr || null, // { prNumber, prUrl } if claude opened a PR in it
    live: !!rec.live, // a PTY is running for this session
    suspended: !!rec.suspended, // memory freed; dormant until resumed (shows 💤)
    noSuspend: !!rec.noSuspend, // exempt from idle auto-suspend (shows 📌)
    muted: !!rec.muted, // no bell, desktop or push notification (shows 🔕)
    wantYolo: !!rec.wantYolo, // --dangerously-skip-permissions on every spawn
    permissionMode: rec.permissionMode ?? null, // restored on respawn (chat.rs)
    createdBy: rec.createdBy ?? null, // the session whose create_session made it
    exited: false,
    term: null,
    fit: null,
    el: null,
  };
  sessions.set(s.id, s);
  if (!sessionOrder.includes(s.id)) sessionOrder.push(s.id);
  return s;
}

// Give a session an xterm + DOM node (kept detached until activated).
// Terminal font family stack: the chosen font first, then the bundled JetBrains
// Mono and generic monospace as fallbacks.
function terminalFontStack() {
  const f = (settings.terminalFont || "JetBrains Mono").trim();
  const base = '"JetBrains Mono", ui-monospace, monospace';
  return f && f !== "JetBrains Mono" ? `"${f}", ${base}` : base;
}

// Common programming ligatures (longest-first so e.g. "===" wins over "=="). The
// joiner tells xterm to render each match as one run; the CSS enables the font's
// contextual alternates so the ligature glyph actually forms (DOM renderer).
// ghostty-web has no character joiner API, so ligatures are xterm-only.
const ligaturesOn = () => !!settings.ligatures && terminalEngine === "xterm";
const LIGATURE_RE =
  /<==>|<-->|-->|<--|<->|===|!==|<=>|\.\.\.|->|<-|=>|==|!=|>=|<=|&&|\|\||\|>|<\||\+\+|--|::|:=|\/\/|\/\*|\*\/|\*\*|<<|>>|\.\.|~>|<~|\?\?/g;
function ligatureJoiner(text) {
  const ranges = [];
  LIGATURE_RE.lastIndex = 0;
  let m;
  while ((m = LIGATURE_RE.exec(text)) !== null) {
    ranges.push([m.index, m.index + m[0].length]);
  }
  return ranges;
}

// While selecting, auto-scroll when the pointer nears the top/bottom edge. xterm
// only scrolls when the pointer goes strictly PAST the rows, which in a full-
// height terminal is a sliver at the window edge — so extend it to a small edge
// zone (the region xterm ignores, so the two don't double up), re-driving xterm's
// selection at the clamped edge so it keeps growing as the buffer scrolls.
// xterm.js's own selection (SelectionService) is wired to mousedown/mousemove/
// mouseup only — verified against its actual source, not assumed — with no
// touch handling anywhere. A touch-drag was never going to produce a
// selection on any mobile browser regardless of what this does, so there's no
// competing gesture to protect: scroll unconditionally on drag.
const TOUCH_SCROLL_PX_PER_LINE = 20;
function setupTouchScroll(term, el) {
  let lastY = null;
  let accumPx = 0;
  el.addEventListener(
    "touchstart",
    (e) => {
      lastY = e.touches.length === 1 ? e.touches[0].clientY : null;
      accumPx = 0;
    },
    { passive: true },
  );
  el.addEventListener(
    "touchmove",
    (e) => {
      if (lastY === null || e.touches.length !== 1) return;
      const y = e.touches[0].clientY;
      accumPx += lastY - y; // dragging up = scroll down (content moves up)
      lastY = y;
      let lines = 0;
      while (Math.abs(accumPx) >= TOUCH_SCROLL_PX_PER_LINE) {
        const dir = accumPx > 0 ? 1 : -1;
        lines += dir;
        accumPx -= dir * TOUCH_SCROLL_PX_PER_LINE;
      }
      if (lines) term.scrollLines(lines);
      e.preventDefault();
    },
    { passive: false },
  );
  el.addEventListener(
    "touchend",
    () => {
      lastY = null;
    },
    { passive: true },
  );
}

// xterm.js has no touch-based text selection at all — see setupTouchScroll's
// comment — so there's no drag gesture to give mobile users a way to copy
// text. A long press with no meaningful movement copies the whole currently
// visible screen instead: coarser than a precise range, but a real, working
// affordance rather than relying on a gesture that can't produce one.
const LONG_PRESS_MS = 500;
const LONG_PRESS_MOVE_TOLERANCE_PX = 10;
function setupLongPressCopy(term, el) {
  let timer = null;
  let startX = 0;
  let startY = 0;
  const cancel = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
  };
  el.addEventListener(
    "touchstart",
    (e) => {
      cancel();
      if (e.touches.length !== 1) return;
      startX = e.touches[0].clientX;
      startY = e.touches[0].clientY;
      timer = setTimeout(() => {
        timer = null;
        const buf = term.buffer.active;
        const lines = [];
        for (let i = 0; i < term.rows; i++) {
          const line = buf.getLine(buf.viewportY + i);
          if (line) lines.push(line.translateToString(true));
        }
        copyWithFeedback(lines.join("\n"));
        flashCopyFeedback(el);
      }, LONG_PRESS_MS);
    },
    { passive: true },
  );
  el.addEventListener(
    "touchmove",
    (e) => {
      if (!timer || e.touches.length !== 1) return;
      const dx = e.touches[0].clientX - startX;
      const dy = e.touches[0].clientY - startY;
      if (Math.hypot(dx, dy) > LONG_PRESS_MOVE_TOLERANCE_PX) cancel();
    },
    { passive: true },
  );
  el.addEventListener("touchend", cancel, { passive: true });
}

function flashCopyFeedback(el) {
  el.classList.add("copy-flash");
  setTimeout(() => el.classList.remove("copy-flash"), 200);
}

// Mobile browsers don't reliably translate a long-press inside a scrollable
// list into a native `contextmenu` event (unclear which specific browser/OS
// gesture conflict is responsible, and not practical to pin down for
// certain) — drive it explicitly instead, the same way terminal long-press-
// copy already does. `handler` gets a plain {clientX, clientY} object, not a
// real event — openContextMenu only ever reads those two fields off it.
function setupLongPressContextMenu(el, handler) {
  let startX = 0;
  let startY = 0;
  let timer = null;
  const cancel = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
  };
  el.addEventListener(
    "touchstart",
    (e) => {
      cancel();
      if (e.touches.length !== 1) return;
      startX = e.touches[0].clientX;
      startY = e.touches[0].clientY;
      timer = setTimeout(() => {
        timer = null;
        handler({ clientX: startX, clientY: startY });
      }, LONG_PRESS_MS);
    },
    { passive: true },
  );
  el.addEventListener(
    "touchmove",
    (e) => {
      if (!timer || e.touches.length !== 1) return;
      const dx = e.touches[0].clientX - startX;
      const dy = e.touches[0].clientY - startY;
      if (Math.hypot(dx, dy) > LONG_PRESS_MOVE_TOLERANCE_PX) cancel();
    },
    { passive: true },
  );
  el.addEventListener("touchend", cancel, { passive: true });
}

const SELECTION_EDGE = 28;
function setupSelectionAutoscroll(s, el) {
  el.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || !s.term || s.term.buffer.active.type === "alternate")
      return;
    let last = e;
    let timer = null;
    const onMove = (ev) => (last = ev);
    const onUp = () => {
      document.removeEventListener("mousemove", onMove);
      document.removeEventListener("mouseup", onUp);
      if (timer) clearInterval(timer);
    };
    document.addEventListener("mousemove", onMove);
    document.addEventListener("mouseup", onUp);
    timer = setInterval(() => {
      if (!s.term) return;
      const screen =
        el.querySelector(".xterm-screen") || el.querySelector(".xterm");
      if (!screen) return;
      const r = screen.getBoundingClientRect();
      const y = last.clientY;
      let dir = 0;
      if (y >= r.bottom - SELECTION_EDGE && y <= r.bottom) dir = 1;
      else if (y <= r.top + SELECTION_EDGE && y >= r.top) dir = -1;
      if (!dir) return; // outside the edge zone (or beyond it — xterm's own job)
      s.term.scrollLines(dir);
      const clampedY = dir === 1 ? r.bottom - 1 : r.top + 1;
      screen.dispatchEvent(
        new MouseEvent("mousemove", {
          bubbles: true,
          clientX: last.clientX,
          clientY: clampedY,
        }),
      );
    }, 50);
  });
}

// Pane chrome (only shown in split view via CSS): a name label and a ✕ that
// removes the pane from the split without closing the session. Clicking anywhere
// in the host focuses that pane.
function addPaneChrome(s, el) {
  const paneLabel = document.createElement("span");
  paneLabel.className = "pane-label";
  paneLabel.textContent = s.name;
  const paneClose = document.createElement("button");
  paneClose.type = "button";
  paneClose.className = "pane-close";
  paneClose.textContent = "✕";
  paneClose.title = "Remove from split (keeps the session running)";
  paneClose.addEventListener("mousedown", (e) => e.stopPropagation());
  paneClose.addEventListener("click", (e) => {
    e.stopPropagation();
    removeFromSplit(s.id);
  });
  el.append(paneLabel, paneClose);
  el.addEventListener("mousedown", () => {
    if (viewMode === "split" && activeId !== s.id) setFocusedPane(s.id);
  });
}

// A session on another machine (the remote view) runs its commands there.
function callFor(s, command, args) {
  return s.machine
    ? invoke("machine_invoke", { machine: s.machine, command, args })
    : invoke(command, args);
}

const profileOf = (s) => (s.foreign ? (s.profileId ?? null) : PROFILE_ID);

function ptyWrite(s, data) {
  return s.machine
    ? invoke("machine_input", { machine: s.machine, id: s.id, data })
    : invoke("write_pty", { id: s.id, data });
}

function ptyResize(s, cols, rows) {
  return s.machine
    ? invoke("machine_resize", { machine: s.machine, id: s.id, cols, rows })
    : invoke("resize_pty", { id: s.id, cols, rows, clientId: CLIENT_ID });
}

function chatControl(s, request) {
  return callFor(s, "chat_control", { id: s.id, request });
}

function chatSend(s, text, images) {
  if (!s.live) return s.term?.note("Session isn't running.", "error");
  s.lastActivityMs = Date.now();
  callFor(s, "chat_send", { id: s.id, text, images }).catch((e) =>
    s.term?.note(`Couldn't send: ${e}`, "error"),
  );
}

// A chat session's stand-in for attachTerminal: a ChatView in s.term, which
// covers the slice of the terminal interface the shared plumbing uses.
function attachChat(s) {
  const el = document.createElement("div");
  el.className = "terminal-host chat-host";
  el.style.display = "none";
  termsEl.appendChild(el);
  const report = (e) => s.term?.note(`Error: ${e}`, "error");
  s.term = new ChatView(el, {
    cwd: s.cwd,
    model: s.wantModel,
    hooks: {
      send: (text, images) => chatSend(s, text, images),
      bash: (command) => {
        if (!s.live) return s.term?.note("Session isn't running.", "error");
        callFor(s, "chat_bash", { id: s.id, command }).catch(report);
      },
      interrupt: () => chatControl(s, { subtype: "interrupt" }).catch(report),
      control: (request) => chatControl(s, request).catch(report),
      queuedImages: (uuid) =>
        callFor(s, "chat_queued_images", { id: s.id, uuid }),
      copy: (text) => copyWithFeedback(text),
      selected: (text) => {
        if (copyOnSelect) copyWithFeedback(text);
      },
      location: () => callFor(s, "chat_location", { id: s.id, cwd: s.cwd }),
      answer: (requestId, response) =>
        callFor(s, "chat_permission", { id: s.id, requestId, response }).catch(
          report,
        ),
      openUrl: (url) =>
        IS_REMOTE
          ? window.open(url, "_blank", "noopener")
          : invoke("open_url", { url }).catch(report),
      pickFiles: IS_REMOTE
        ? undefined
        : async () => {
            try {
              const paths = await invoke("plugin:dialog|open", {
                options: { title: "Attach files", multiple: true },
              });
              if (paths?.length) await attachDroppedFiles(s, paths);
            } catch (e) {
              report(e);
            }
          },
      // The desktop attaches by path instead (pickFiles, drop).
      uploadFiles:
        IS_REMOTE && !s.machine
          ? (files) => uploadAndInsert(files, s.id)
          : undefined,
      image: (query) =>
        callFor(s, "chat_image", {
          id: s.id,
          profileId: profileOf(s),
          ...query,
        }),
    },
  });
  s.fit = { fit() {} };
  s.search = s.term.search;
  s.search.onDidChangeResults((r) => showFindResults(s, r));
  s.el = el;
  s.ligatureJoinerId = null;
  if (!s.foreign) addPaneChrome(s, el);
}

// Rebuild a chat view from the transcript (before this process) plus the
// backend's log of this process's events. Events arriving meanwhile are held
// and de-duplicated by seq; partial stream events can't be, so they're dropped.
// A session that isn't shown gets a dormant view from just its status, rebuilt
// by renderView on show: fetching and rendering every live session's whole
// conversation is what makes a slow device lag.
async function syncChat(s) {
  const view = s.term;
  if (s.kind !== "chat" || !view) return;
  const ended = view.ended;
  const dormant = !ended && !isShown(s);
  s.chatBuffer = [];
  try {
    if (dormant) {
      const status = await callFor(s, "chat_status", {
        id: s.id,
        profileId: profileOf(s),
      });
      if (s.term !== view) return;
      view.reset();
      view.dormant = true;
      view.setStatus(status);
    } else {
      const [history, snap] = await Promise.all([
        callFor(s, "chat_history", { id: s.id, profileId: profileOf(s) }),
        ended ? null : callFor(s, "chat_snapshot", { id: s.id }),
      ]);
      if (s.term !== view) return;
      view.reset();
      view.dormant = false;
      view.loadHistory(history);
      if (ended) view.markEnded();
      else view.applySnapshot(snap);
    }
    view.applyEvents(s.chatBuffer.filter((ev) => ev.type !== "stream_event"));
  } catch (e) {
    view.note(`Couldn't load the conversation: ${e}`, "error");
  } finally {
    s.chatBuffer = null;
  }
  if (!s.foreign) refreshBadge(s);
  // Shown while its status loaded (on reload, the active session is picked
  // after the syncs start).
  if (view.dormant && s.term === view && isShown(s)) syncChat(s);
}

function isShown(s) {
  return s.foreign ? remoteView === s : visibleIds().includes(s.id);
}

// A browser (often a phone) keeps only the most recently shown hidden chats
// rendered; the rest go back to dormant and rebuild on show.
const AWAKE_HIDDEN_CHATS = 5;
let showCount = 0;
function sleepHiddenChats(visible) {
  const awake = [...sessions.values()].filter(
    (s) =>
      s.kind === "chat" &&
      s.term &&
      !s.term.dormant &&
      !s.term.ended &&
      !s.chatBuffer &&
      !s.spawning &&
      !visible.includes(s.id),
  );
  awake.sort((a, b) => (b.shownAt || 0) - (a.shownAt || 0));
  for (const s of awake.slice(AWAKE_HIDDEN_CHATS)) s.term.sleep();
}

function attachTerminal(s) {
  if (s.term) return;
  if (s.kind === "chat") return attachChat(s);
  const el = document.createElement("div");
  el.className = "terminal-host";
  if (ligaturesOn()) el.classList.add("ligatures");
  el.style.display = "none";
  termsEl.appendChild(el);
  const ghostty = terminalEngine === "ghostty";
  const term = new (ghostty ? GhosttyWeb.Terminal : Terminal)({
    fontFamily: terminalFontStack(),
    fontSize: fontSizePx(),
    // ghostty-web redraws the cursor row every frame while blinking — in every
    // terminal, hidden ones too — which took ~a third of the main thread with
    // 16 sessions and made typing lag.
    cursorBlink: !ghostty,
    scrollback: 5000,
    scrollSensitivity: 3,
    fastScrollSensitivity: 6,
    allowProposedApi: true,
    theme: activeXtermTheme(),
  });
  const fit = ghostty ? new GhosttyWeb.FitAddon() : new FitAddon.FitAddon();
  term.loadAddon(fit);
  // ghostty-web has no search addon (and xterm's relies on xterm internals).
  const search = ghostty ? null : new SearchAddon.SearchAddon();
  if (search) term.loadAddon(search);
  term.open(el);
  // A paste with no text (e.g. an image on the clipboard) still has to reach the
  // app as an empty bracketed paste — claude takes that as its cue to read the
  // image from the clipboard. xterm sends it; ghostty-web drops empty pastes.
  if (ghostty) {
    el.addEventListener(
      "paste",
      (e) => {
        if (!e.clipboardData?.getData("text/plain")) term.paste("");
      },
      true,
    );
    // ghostty-web has no copy handler, so Cmd/Ctrl+C copied nothing. Serve the
    // terminal selection on the copy event as xterm does; cancelling beforecopy
    // is what makes WebKit enable Copy when there is no DOM selection.
    el.addEventListener("beforecopy", (e) => {
      if (term.hasSelection()) e.preventDefault();
    });
    el.addEventListener("copy", (e) => {
      const sel = term.getSelection();
      if (!sel || !e.clipboardData) return;
      e.clipboardData.setData("text/plain", sel);
      e.preventDefault();
    });
    // ghostty-web only does double-click (word); add triple-click (row).
    el.addEventListener("click", (e) => {
      const canvas = el.querySelector("canvas");
      if (e.detail !== 3 || !canvas) return;
      const r = canvas.getBoundingClientRect();
      const row = Math.floor((e.clientY - r.top) / (r.height / term.rows));
      term.selectLines(row, row);
    });
  }
  if (!s.foreign) addPaneChrome(s, el);
  // Let app shortcuts reach the document handler instead of the PTY:
  // Ctrl/Cmd + , = - _  and  Ctrl/Cmd+Shift+F (find in session).
  // Written to xterm's contract (false = don't handle); ghostty-web's is the
  // inverse (true = don't handle), hence the negation below.
  const keyHandler = (ev) => {
    // Shift+Enter → newline. Terminals send the same bytes for Enter and
    // Shift+Enter, and without an extended keyboard protocol (xterm.js has none)
    // claude can't distinguish key events — so inject a bare LF (0x0a), the byte
    // Ctrl+J sends, which claude treats as "insert newline". Crucially, Enter
    // fires BOTH keydown and keypress; we must swallow both, or xterm still emits
    // its default CR (submit) on the keypress. Inject once, on keydown.
    if (
      (ev.key === "Enter" ||
        ev.code === "Enter" ||
        ev.code === "NumpadEnter") &&
      ev.shiftKey &&
      !ev.ctrlKey &&
      !ev.metaKey &&
      !ev.altKey
    ) {
      if (ev.type === "keydown") ptyWrite(s, "\n").catch(() => {});
      if (ev.type === "keydown" || ev.type === "keypress") return false;
      return true;
    }
    if (ev.type !== "keydown") return true;
    if (isRenameKey(ev)) return false;
    if (
      (ev.ctrlKey || ev.metaKey) &&
      ev.shiftKey &&
      (ev.key === "F" || ev.key === "f")
    )
      return false;
    if (
      (ev.ctrlKey || ev.metaKey) &&
      !ev.shiftKey &&
      [",", "=", "+", "-", "_"].includes(ev.key)
    )
      return false;
    return true;
  };
  term.attachCustomKeyEventHandler(
    ghostty ? (ev) => !keyHandler(ev) : keyHandler,
  );
  search?.onDidChangeResults((r) => showFindResults(s, r));
  s.term = term;
  s.fit = fit;
  s.search = search;
  s.el = el;
  s.ligatureJoinerId = ligaturesOn()
    ? term.registerCharacterJoiner(ligatureJoiner)
    : null;
  setupSelectionAutoscroll(s, el);
  setupTouchScroll(term, el);
  setupLongPressCopy(term, el);
  term.onData((data) => {
    s.lastActivityMs = Date.now(); // typing counts as activity
    ptyWrite(s, data).catch(() => {});
  });
  term.onResize(({ cols, rows }) => ptyResize(s, cols, rows).catch(() => {}));
  // ghostty-web exposes no parser hooks, so OSC 52 is xterm-only.
  term.parser?.registerOscHandler(52, handleOsc52);
  // Opt-in, per-client (Settings → Behavior): copy a selection to the clipboard
  // the moment it's made, mirroring the classic X11-terminal convention — most
  // useful on a remote browser tab, where there's no native terminal copy
  // shortcut to fall back on.
  term.onSelectionChange(() => {
    if (!copyOnSelect) return;
    const sel = term.getSelection();
    if (sel) copyWithFeedback(sel);
  });
}

// Sidebar activity indicator. We don't parse the stream, so state is inferred
// from PTY output: while claude streams output the session is "working" (blue
// pulse); when output stops (or the bell rings) a background session flips to
// "needs attention" (amber) — meaning it finished a turn / is waiting for you.
// Titlebar bell: shown whenever any background session needs attention (visible
// even with the sidebar collapsed). Clicking opens a dropdown of those sessions;
// picking one opens it (which clears its attention, dropping it off the list).
const attentionDropdown = document.getElementById("attention-dropdown");
const attentionBtn = document.getElementById("attention-btn");
const attentionMenu = document.getElementById("attention-menu");

// A chat session with an unanswered question or permission prompt. Unlike
// `attention`, viewing the session doesn't clear it; answering does.
function isAsking(s) {
  return !!(s?.live && s.kind === "chat" && s.term?.pendingPermissions() > 0);
}

function groupAsking(groupId) {
  return [...sessions.values()].some(
    (s) =>
      isAsking(s) &&
      (groupId
        ? s.groupId === groupId
        : !groups.some((g) => g.id === s.groupId)),
  );
}

// Sessions on another machine or profile that want you: the ones on a prompt
// first, as the window's own are listed.
function remoteAttention() {
  const all = machineSections?.all() ?? [];
  return [
    ...all.filter((s) => s.waiting),
    ...all.filter((s) => !s.waiting && s.status === "needs-attention"),
  ];
}

function buildAttentionMenu() {
  attentionMenu.replaceChildren();
  const ids = sessionOrder.filter((id) => sessions.get(id)?.attention);
  const asking = sessionOrder.filter((id) => isAsking(sessions.get(id)));
  for (const id of [...new Set([...asking, ...ids])]) {
    const s = sessions.get(id);
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = isAsking(s) ? `${s.name} · Waiting for you` : s.name;
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      setActive(id); // clears attention; updateAttentionIndicator refreshes below
    });
    attentionMenu.appendChild(b);
  }
  for (const s of remoteAttention()) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = `${s.name} · ${s.waiting ? "Waiting for you · " : ""}${s.place}`;
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      attentionMenu.hidden = true;
      openRemote(s.machine ?? LOCAL, s.id, s.profileId);
    });
    attentionMenu.appendChild(b);
  }
}

function updateAttentionIndicator() {
  if (POPOUT) return;
  const remote = machineSections?.all() ?? [];
  const asking =
    [...sessions.values()].filter(isAsking).length +
    remote.filter((s) => s.waiting).length;
  const any =
    asking > 0 ||
    [...sessions.values()].some((x) => x.attention) ||
    remote.some((s) => s.status === "needs-attention");
  attentionDropdown.hidden = !any;
  attentionBtn.classList.toggle("asking", asking > 0);
  attentionBtn.dataset.count = asking;
  attentionBtn.title = asking
    ? `${asking} session${asking > 1 ? "s" : ""} waiting for your answer`
    : "Sessions that need your attention";
  if (!any) attentionMenu.hidden = true;
  else if (!attentionMenu.hidden) buildAttentionMenu(); // keep an open list fresh
}

if (!POPOUT) {
  attentionBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    const willOpen = attentionMenu.hidden;
    attentionMenu.hidden = true;
    if (willOpen) {
      buildAttentionMenu();
      attentionMenu.hidden = false;
    }
  });
}

function refreshBadge(s) {
  updateAttentionIndicator();
  s.askingShown = isAsking(s);
  const g = groups.find((g) => g.id === s.groupId);
  const collapsed = g ? g.collapsed : ungroupedCollapsed;
  groupHeaderEl(g?.id ?? null)?.classList.toggle(
    "asking",
    collapsed && groupAsking(g?.id ?? null),
  );
  const row = listEl.querySelector(`.session-row[data-id="${s.id}"]`);
  if (!row) return;
  const bg = s.id !== activeId;
  row.classList.toggle("has-attention", bg && !!s.attention);
  row.classList.toggle("working", bg && !!s.working && !s.attention);
  row.classList.toggle("asking", s.askingShown);
  const sub = row.querySelector(".s-sub");
  if (sub) sub.textContent = sessionSubtitle(s);
}

// The session list's second line on mobile: what the session is doing, then its
// latest reply (chat view) or its folder.
function sessionSubtitle(s) {
  const status = sessionStatus(s);
  const label = isAsking(s)
    ? "Waiting for you"
    : {
        working: "Working",
        suspended: "Suspended",
        exited: "Exited",
        "not-running": "Not running",
      }[status];
  const detail =
    (s.kind === "chat" && s.term?.lastReplyText?.()) ||
    (s.cwd || "").split("/").filter(Boolean).pop() ||
    s.cwd;
  return [label, detail].filter(Boolean).join(" · ");
}

// Global grace after this window loads: suppress the sound (but not the dot) so
// reconnecting/replaying sessions on startup don't ring. The backend's own
// warmup covers a resumed terminal's replay; this covers staggered resumes.
const STARTUP_GRACE_MS = 30000;
const APP_START_MS = Date.now();
const inStartupGrace = () => Date.now() - APP_START_MS < STARTUP_GRACE_MS;

// Look up the session's PR from its transcript (claude records one when it runs
// a PR git op). Refreshed when a turn ends, so a just-opened PR shows up soon.
function refreshSessionPr(s) {
  if (!s || s.incognito) return; // no local transcript for these
  return invoke("session_pr", { id: s.id, cwd: s.cwd, profileId: PROFILE_ID })
    .then((pr) => {
      if (JSON.stringify(pr ?? null) === JSON.stringify(s.pr ?? null)) return;
      s.pr = pr || null;
      renderSessionList();
      persist();
    })
    .catch(() => {});
}

// xterm has no audible bell — it only fires onBell. We play through Web Audio,
// not an <audio> element: WebKit blocks HTMLMediaElement.play() unless it has a
// recent user gesture, and the bell fires from a background PTY event with no
// gesture of its own — so <audio> stays silent while a resumed AudioContext
// plays fine. The sound is decoded once into an AudioBuffer (custom file or the
// bundled default); a short synth beep is the fallback if decoding is
// unavailable.
let bellAudioCtx = null;
let bellBuffer = null; // decoded AudioBuffer of the current bell sound
let bellBytes = null; // raw encoded bytes; decoded once a gesture-created ctx exists
let bellIdleTimer = null;

// A running AudioContext costs CPU even when silent, so suspend it between
// sounds. Once created under a gesture, it resumes without one.
function suspendAudioAfter(secs) {
  clearTimeout(bellIdleTimer);
  bellIdleTimer = setTimeout(
    () => bellAudioCtx?.suspend().catch(() => {}),
    (secs + 1) * 1000,
  );
}

function ensureAudioCtx() {
  if (!bellAudioCtx) {
    const AC = window.AudioContext || window.webkitAudioContext;
    if (AC) bellAudioCtx = new AC();
  }
  return bellAudioCtx;
}

async function decodeBell() {
  if (!bellAudioCtx || bellBuffer || !bellBytes) return;
  try {
    // decodeAudioData detaches its input, so decode a copy and keep bellBytes.
    bellBuffer = await bellAudioCtx.decodeAudioData(bellBytes.slice(0));
  } catch {
    bellBuffer = null; // undecodable → synth beep fallback
  }
}

// WebKit only lets an AudioContext output sound if it was CREATED under a user
// gesture — a context built at page load (no gesture) stays silent in secondary
// windows even after resume(). So we create it lazily HERE, on the first real
// interaction, then resume it and decode the sound. (This is why a fresh profile
// window was fully silent: its context had been built during startup.)
let audioUnlocked = false;
function unlockAudio() {
  if (audioUnlocked) return;
  audioUnlocked = true;
  const ctx = ensureAudioCtx(); // born inside this gesture
  if (!ctx) return;
  if (ctx.state === "suspended") ctx.resume().catch(() => {});
  decodeBell();
  suspendAudioAfter(0);
}
for (const ev of ["pointerdown", "keydown"])
  window.addEventListener(ev, unlockAudio, { capture: true, passive: true });

function b64ToArrayBuffer(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return bytes.buffer;
}

// Fetch the bell sound's raw bytes (a custom file via the backend, else the
// bundled default). Decoding is deferred to decodeBell() so the AudioContext is
// only ever created under a user gesture (see unlockAudio).
async function loadBellSound() {
  bellBuffer = null;
  bellBytes = null;
  try {
    const path = settings.bellSoundFile;
    if (path) {
      bellBytes = b64ToArrayBuffer(await invoke("read_audio_data", { path }));
    } else {
      bellBytes = await (await fetch("notification.mp3")).arrayBuffer();
    }
  } catch {
    bellBytes = null;
  }
  decodeBell(); // decode now if a ctx already exists (e.g. after a settings change)
}

function synthBeep() {
  try {
    const ctx = ensureAudioCtx();
    if (!ctx) return;
    if (ctx.state === "suspended") ctx.resume();
    const t = ctx.currentTime;
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = "sine";
    osc.frequency.value = 880;
    gain.gain.setValueAtTime(0.0001, t);
    gain.gain.exponentialRampToValueAtTime(0.15, t + 0.01);
    gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.22);
    osc.connect(gain).connect(ctx.destination);
    osc.start(t);
    osc.stop(t + 0.24);
    suspendAudioAfter(0.24);
  } catch {
    /* audio unavailable — ignore */
  }
}

function playBellSound() {
  if (!settings.bellSound) return;
  const ctx = ensureAudioCtx();
  if (!ctx) return;
  if (ctx.state === "suspended") ctx.resume().catch(() => {});
  if (!bellBuffer) decodeBell(); // not ready yet — kick a decode for next time
  if (bellBuffer) {
    try {
      const t = ctx.currentTime;
      const dur = bellBuffer.duration || 0.3;
      const src = ctx.createBufferSource();
      src.buffer = bellBuffer;
      // Play through a gain node with a hair of headroom and a short tail fade,
      // so the buffer doesn't end abruptly and click.
      const gain = ctx.createGain();
      gain.gain.setValueAtTime(0.9, t);
      gain.gain.setValueAtTime(0.9, t + Math.max(0, dur - 0.03));
      gain.gain.linearRampToValueAtTime(0.0001, t + dur);
      src.connect(gain).connect(ctx.destination);
      src.start(t);
      suspendAudioAfter(dur);
      return;
    } catch {
      /* fall through to synth beep */
    }
  }
  synthBeep();
}

// The webview's own focus is more reliable than Tauri's window focus event on
// GNOME/Wayland + WebKitGTK (where the blur event may never fire, leaving
// `appFocused` stuck true and silently suppressing every notification).
function appInForeground() {
  return document.hasFocus() && document.visibilityState !== "hidden";
}

// The backend holds back notifications while the user looks at this window.
// Polled too, because a blur event may never fire (see above).
if (!IS_REMOTE && !POPOUT) {
  let reported = null;
  const reportForeground = () => {
    const now = appInForeground();
    if (now === reported) return;
    reported = now;
    invoke("set_foreground", { foreground: now }).catch(() => {});
  };
  reportForeground();
  setInterval(reportForeground, 1000);
  window.addEventListener("focus", reportForeground);
  window.addEventListener("blur", reportForeground);
  document.addEventListener("visibilitychange", reportForeground);
}

// Stops animations while this window is in the background (see .unfocused in
// styles.css). Polled for the same reason as above.
const syncUnfocused = () =>
  document.body.classList.toggle("unfocused", !appInForeground());
syncUnfocused();
setInterval(syncUnfocused, 1000);
window.addEventListener("focus", syncUnfocused);
window.addEventListener("blur", syncUnfocused);
document.addEventListener("visibilitychange", syncUnfocused);

// Spawn the PTY for a materialized session. `new` forces a fresh session id
// (so it's resumable later); otherwise resume the existing conversation.
async function spawnSession(s) {
  if (s.live) return;
  if (s.kind === "chat") return spawnChat(s);
  s.suspending = false;
  s.suspended = false;
  s.lastActivityMs = Date.now();
  s.live = true;
  if (sessionFilter === "recent") renderSessionList(); // moves it to Active
  const args = {
    id: s.id,
    cwd: s.cwd,
    cols: s.term.cols,
    rows: s.term.rows,
    resume: null,
    sessionId: null,
    name: null,
    worktree: false,
    model: null,
    remoteControl: false,
    incognito: !!s.incognito,
    profileId: PROFILE_ID, // this window's profile (null = default ~/.claude)
    yolo: !!s.wantYolo, // skip permission prompts (fresh or resumed)
    prompt: null,
  };
  if (s.spawnMode === "new") {
    args.sessionId = s.id;
    args.name = s.name;
    args.worktree = s.wantWorktree;
    args.model = s.wantModel || null;
    args.remoteControl = !!s.wantRemote; // only a fresh session can register remote control
    args.prompt = s.wantPrompt || null; // first message, from create_session
    s.wantPrompt = null;
  } else {
    args.resume = s.id;
    // NB: --remote-control + --resume makes the CLI try to reattach to a dead
    // registration and fail ("Couldn't reconnect… start a fresh session without
    // --resume"); enable it in-session via /remote-control instead.
  }
  s.spawnMode = "resume"; // any later respawn resumes
  s.spawning = true; // live here before the backend lists it — see syncRemoteLiveState
  try {
    await invoke("open_pty", args);
  } catch (e) {
    s.term.writeln(`\r\n\x1b[31mFailed to start claude: ${e}\x1b[0m`);
    s.exited = true;
    s.live = false;
  } finally {
    s.spawning = false;
  }
  renderSessionList();
}

async function spawnChat(s) {
  s.suspending = false;
  s.suspended = false;
  s.exited = false;
  s.lastActivityMs = Date.now();
  s.live = true;
  if (sessionFilter === "recent") renderSessionList();
  const args = {
    id: s.id,
    cwd: s.cwd,
    resume: null,
    sessionId: null,
    name: null,
    worktree: false,
    model: null,
    profileId: PROFILE_ID,
    yolo: !!s.wantYolo,
    prompt: null,
  };
  if (s.spawnMode === "new") {
    args.sessionId = s.id;
    args.name = s.name;
    args.worktree = s.wantWorktree;
    args.model = s.wantModel || null;
    args.prompt = s.wantPrompt || null;
    s.wantPrompt = null;
  } else {
    args.resume = s.id;
  }
  s.spawnMode = "resume";
  s.spawning = true;
  try {
    await invoke("open_chat", args);
    await syncChat(s);
    // Unlike a terminal session, this works on resume too.
    if (s.wantRemote)
      chatControl(s, { subtype: "remote_control", enabled: true }).catch(
        () => {},
      );
  } catch (e) {
    s.term.note(`Failed to start claude: ${e}`, "error");
    s.exited = true;
    s.live = false;
  } finally {
    s.spawning = false;
  }
  renderSessionList();
}

// The session terminals to show right now: in split mode the tiled panes, else
// just the active one. Filtered to sessions that still exist.
function visibleIds() {
  const ids =
    viewMode === "split" && splitIds.length
      ? splitIds
      : activeId
        ? [activeId]
        : [];
  return ids.filter((sid) => sessions.has(sid));
}

// Lay out the terminal area: single (one terminal filling it) or a tiled grid.
// Shows/hides each terminal-host, marks the focused pane, and fits every visible
// terminal (fit() → term.onResize → resize_pty, so the PTY tracks its pane size).
function renderView() {
  if (activeId && remoteView) hideRemote();
  document.body.classList.toggle(
    "active-chat",
    !!remoteView || sessions.get(activeId)?.kind === "chat",
  );
  document.body.classList.toggle("no-active", !activeId && !remoteView);
  if (!activeId && !remoteView) document.body.classList.add("mobile-list");
  if (remoteView) {
    remoteView.el.style.display = "block";
    fitRemote();
  }
  const visible = visibleIds();
  const split = viewMode === "split" && visible.length > 1;
  termsEl.classList.toggle("split", split);
  termsEl.dataset.panes = split ? String(visible.length) : "";
  for (const [sid, x] of sessions) {
    if (!x.el) continue;
    const show = visible.includes(sid);
    x.el.style.display = show ? "block" : "none";
    x.el.classList.toggle("pane-focused", split && sid === activeId);
    if (show) {
      x.shownAt = ++showCount;
      const lbl = x.el.querySelector(".pane-label");
      if (lbl) lbl.textContent = x.name;
      if (x.term?.dormant && !x.chatBuffer && !x.spawning) syncChat(x);
    }
  }
  if (IS_REMOTE) sleepHiddenChats(visible);
  // Reading each host's size after the display/grid change forces layout, so a
  // synchronous fit picks up the final pane dimensions.
  for (const sid of visible) {
    const x = sessions.get(sid);
    if (x && x.fit && x.term) {
      try {
        x.fit.fit();
      } catch {
        /* ignore */
      }
    }
  }
  reportViewing();
}

// Tells the backend which sessions this page shows, so its idle auto-suspend
// leaves them running. Keyed per page: windows and tabs share CLIENT_ID.
const VIEWING_KEY = `${CLIENT_ID}:${newId()}`;
let viewingSent = null;
function reportViewing(again = false) {
  const ids = visibleIds();
  const key = ids.join(",");
  if (!again && key === viewingSent) return;
  viewingSent = key;
  invoke("set_viewing", { clientId: VIEWING_KEY, ids }).catch(() => {
    viewingSent = null;
  });
}

// --- another machine's session in the main area (machine_link.rs) ---
// One at a time, and only while shown: leaving it drops the view, and the
// backend relays its live output only while it is the one shown.
// This computer's other profiles show here the same way, with machine null.
function openRemote(machine, id, profileId = null) {
  const info = machineSections.session(machine, id, profileId);
  if (!info) {
    if (machine !== LOCAL) openRemoteWindow(machine, id);
    return;
  }
  // Clicking the shown session again starts it if it ended.
  const shown = isRemoteShown(info);
  if (shown && (remoteView.live || remoteView.resuming)) return;
  const show = () => showRemote({ ...info, live: shown ? false : info.live });
  // Like the window's own suspended sessions: confirm before starting claude.
  if (info.status === "suspended" && !info.live) confirmWake(info.name, show);
  else show();
}

const isRemoteShown = (info) =>
  !!remoteView &&
  remoteView.machine === info.machine &&
  remoteView.profileId === info.profileId &&
  remoteView.id === info.id;

async function showRemote(info) {
  hideRemote();
  if (viewMode === "split") {
    viewMode = "single";
    splitIds = [];
  }
  activeId = null;
  const s = {
    id: info.id,
    foreign: true,
    machine: info.machine,
    machineName: info.machineName,
    profileId: info.profileId,
    place: info.place,
    kind: info.kind === "terminal" ? "terminal" : "chat",
    cwd: info.cwd,
    name: info.name,
    live: info.live,
  };
  remoteView = s;
  attachTerminal(s);
  emptyEl.style.display = "none";
  renderView();
  machineSections.select(s.machine, s.id, s.profileId);
  updateTitle();
  persist();
  s.term.focus();
  // Its own key: on this computer, the window's own list holds VIEWING_KEY.
  const remoteViewing = (ids) =>
    callFor(s, "set_viewing", { clientId: `${VIEWING_KEY}:view`, ids }).catch(
      () => {},
    );
  remoteViewing([s.id]);
  remoteViewingTimer = setInterval(() => remoteViewing([s.id]), 60_000);
  s.unview = () => remoteViewing([]);
  if (s.machine)
    await invoke("machine_show", { machine: s.machine, session: s.id }).catch(
      () => {},
    );
  if (!s.live) {
    s.resuming = true;
    try {
      await callFor(s, "session_resume", { id: s.id, profileId: s.profileId });
      s.live = true;
    } catch (e) {
      remoteEnded(s, `Couldn't start it: ${e}`);
    }
    s.resuming = false;
  }
  if (remoteView !== s) return;
  if (s.live) callFor(s, "ack_attention", { id: s.id }).catch(() => {});
  remoteRedraw(s);
}

// Fills a remote view: a chat from its history and log, a terminal by making
// claude redraw the screen at this window's size.
function remoteRedraw(s) {
  if (s.kind === "chat") return syncChat(s);
  if (!s.live) return;
  fitRemote();
  ptyResize(s, s.term.cols, s.term.rows).catch(() => {});
  nudgeRepaint(s);
}

function remoteEnded(s, why) {
  s.live = false;
  if (s.kind === "chat") {
    s.term.markEnded();
    if (why) s.term.note(why, "error");
  } else {
    s.term.write(
      why
        ? `\r\n\x1b[31m${why}\x1b[0m\r\n`
        : "\r\n\x1b[90m[claude exited]\x1b[0m\r\n",
    );
  }
}

function fitRemote() {
  if (!remoteView?.term) return;
  try {
    remoteView.fit.fit();
  } catch {
    /* ignore */
  }
}

function openRemoteWindow(machine, id) {
  invoke("open_machine_window", { id: machine, session: id }).catch((e) =>
    alert(String(e)),
  );
}

// Copies local files to the session's machine; returns their paths there.
async function uploadToMachine(s, paths) {
  const saved = [];
  const failures = [];
  for (const [i, path] of paths.entries()) {
    const name = path.split(/[\\/]/).pop();
    showToast(
      `Copying ${name} to ${s.machineName} (${i + 1}/${paths.length})…`,
      false,
      600000,
    );
    try {
      saved.push(await invoke("machine_upload", { machine: s.machine, path }));
    } catch (e) {
      failures.push(`${name}: ${e?.message || e}`);
    }
  }
  if (failures.length) showToast(failures.join("; "), true, 6000);
  else showToast(`Copied ${saved.length} file${saved.length > 1 ? "s" : ""}`);
  return saved;
}

// A sidebar row's suspend and close buttons, for a session not in this list.
function remoteRowAction(action, machine, id, profileId) {
  const info = machineSections.session(machine, id, profileId);
  if (!info) return;
  if (action === "suspend") remoteAction(info, "session_suspend");
  else if (action === "rename") renameSectionRow(info);
  else requestRemoteClose(info);
}

// --- a new session on another machine, from its headers' menu ---
// The same dialog as this window's, filled from that machine's saved state.
async function openRemoteNewSession({ machine, profileId, groupId }) {
  const m = machineSections.entry(machine);
  const p = m?.profiles.find((x) => (x.id ?? null) === profileId);
  try {
    const store = await callOn(machine, profileId, "get_store");
    openNewSession(groupId, {
      machine,
      profileId,
      name: m?.local ? p?.name : (m?.name ?? ""),
      place: m?.local
        ? (p?.name ?? "")
        : p?.id
          ? `${m.name} · ${p.name}`
          : (m?.name ?? ""),
      groups: Array.isArray(store?.groups) ? store.groups : [],
      recentDirs: Array.isArray(store?.recentDirs) ? store.recentDirs : [],
      settings: store?.settings ?? {},
    });
  } catch (e) {
    showToast(String(e?.message || e), true, 6000);
  }
}

// createFromModal for another machine: the dialog's choices as
// session_create options; that machine applies the group's name prefix.
// Starts the dialog's session on its target; `resume` is a transcript from
// "Resume a session here" to continue instead.
async function createOnMachine(target, resume = null) {
  const options = {
    cwd: resume?.cwd ?? newSessionCwd,
    name: resume
      ? resume.name || undefined
      : nsName.value.trim() || baseName(newSessionCwd),
    resume: resume?.id,
    groupId: newSessionGroup || undefined,
    model: newSessionModel || undefined,
    worktree: nsWorktree.checked,
    remoteControl: nsRemote.checked,
    yolo: nsYolo.checked,
  };
  closeNewModal();
  try {
    const record = await callOn(
      target.machine,
      target.profileId,
      "session_create",
      { options },
    );
    await machineSections.refresh(target.machine);
    openRemote(target.machine, record.id, target.profileId);
  } catch (e) {
    showToast(String(e?.message || e), true, 6000);
  }
}

// A command for a sidebar section: on its machine (LOCAL or null: this one)
// with its profile.
function callOn(machine, profileId, command, args = {}) {
  const withProfile = { profileId, ...args };
  return machine
    ? invoke("machine_invoke", { machine, command, args: withProfile })
    : invoke(command, withProfile);
}

const reportError = (e) => showToast(String(e?.message || e), true, 6000);

function sectionGroups({ machine, profileId }) {
  const m = machineSections.entry(machine ?? LOCAL);
  const p = m?.profiles.find((x) => (x.id ?? null) === (profileId ?? null));
  return p?.groups ?? [];
}

const sectionSelector = (machine, profileId) =>
  `[data-machine="${CSS.escape(machine ?? LOCAL)}"][data-profile="${CSS.escape(profileId ?? "")}"]`;

function renameSectionRow(info) {
  const el = listEl.querySelector(
    `.machine-row${sectionSelector(info.machine, info.profileId)}[data-id="${CSS.escape(info.id)}"] .s-name`,
  );
  if (!el) return;
  el.textContent = info.name;
  editInline(el, info.name, (name) =>
    callOn(info.machine, info.profileId, "session_update", {
      id: info.id,
      patch: { name },
    }).catch(reportError),
  );
}

function renameSectionGroup(target, g) {
  const el = listEl.querySelector(
    `.machine-group${sectionSelector(target.machine, target.profileId)}[data-group="${CSS.escape(g.id)}"] .group-name`,
  );
  if (!el) return;
  editInline(el, g.name, (name) =>
    callOn(target.machine, target.profileId, "group_update", {
      id: g.id,
      patch: { name },
    }).catch(reportError),
  );
}

function renameSectionFromKeyboard(row) {
  const target = {
    machine: row.dataset.machine,
    profileId: row.dataset.profile || null,
  };
  if (row.dataset.group) {
    const g = sectionGroups(target).find((x) => x.id === row.dataset.group);
    if (g) renameSectionGroup(target, g);
    return;
  }
  const info = machineSections.session(
    target.machine,
    row.dataset.id,
    target.profileId,
  );
  if (info) renameSectionRow(info);
}

// A new group in a section, holding `sessionId` when given, then renamed
// in place like the window's own "New group".
async function createSectionGroup(target, sessionId) {
  try {
    const g = await callOn(target.machine, target.profileId, "group_create", {
      name: "New group",
    });
    if (sessionId)
      await callOn(target.machine, target.profileId, "session_move", {
        id: sessionId,
        groupId: g.id,
      });
    await machineSections.refresh(target.machine ?? LOCAL);
    renderSessionList();
    renameSectionGroup(target, g);
  } catch (e) {
    reportError(e);
  }
}

async function setSectionGroupDir(target, g) {
  const machine = target.machine || null;
  const title = `Auto-add sessions started under… (for "${g.name}")`;
  const dir = machine
    ? await browseFolders({
        title,
        defaultPath: g.dir,
        list: (path) =>
          invoke("machine_invoke", {
            machine,
            command: "browse_dir",
            args: { path },
          }),
      })
    : await pickFolder({ title, defaultPath: g.dir });
  if (dir)
    callOn(machine, target.profileId, "group_update", {
      id: g.id,
      patch: { dir },
    }).catch(reportError);
}

function remoteSessionMenu(e, machine, id, profileId = null) {
  const info = machineSections.session(machine, id, profileId);
  if (info) openContextMenu(e, "machine-session", info);
}

async function remoteAction(info, command) {
  try {
    await callFor(info, command, { id: info.id, profileId: info.profileId });
  } catch (e) {
    showToast(String(e?.message || e), true, 6000);
  }
}

// Restarts a section's session, in `kind`'s view when given. A shown one is
// hidden meanwhile and shown again in its new view.
async function restartRemote(info, kind) {
  const shown = isRemoteShown(info);
  if (shown) hideRemote();
  let next = info;
  try {
    await callOn(info.machine, info.profileId, "session_restart", {
      id: info.id,
      ...(kind ? { kind } : {}),
    });
    next = { ...info, kind: kind ?? info.kind, live: !kind || info.live };
  } catch (e) {
    reportError(e);
  }
  if (shown) showRemote(next);
}

function takeOverRemoteDisplay(s) {
  const { cols, rows } = s.term;
  (s.machine
    ? invoke("machine_resize", {
        machine: s.machine,
        id: s.id,
        cols,
        rows,
        claim: true,
      })
    : invoke("claim_control", { id: s.id, clientId: CLIENT_ID }).then(() =>
        ptyResize(s, cols, rows),
      )
  ).catch(reportError);
}

function hideRemote() {
  const s = remoteView;
  if (!s) return;
  remoteView = null;
  clearInterval(remoteViewingTimer);
  s.unview?.();
  s.term.dispose();
  s.el.remove();
  invoke("machine_show", { machine: null, session: null }).catch(() => {});
  machineSections.select(null);
  emptyEl.style.display = sessions.size ? "none" : "flex";
}

function onRemoteEvent({ machine, event, payload }) {
  const s = remoteView;
  if (!s || machine !== s.machine || payload?.id !== s.id) return;
  if (event === "chat-event" && s.kind === "chat") {
    if (s.chatBuffer) s.chatBuffer.push(...payload.events);
    else s.term.applyEvents(payload.events);
  } else if (event === "pty-output" && s.kind === "terminal") {
    s.term.write(base64ToBytes(payload.b64));
  } else if (event === "chat-exit" || event === "pty-exit") {
    if (s.live) remoteEnded(s);
  } else if (event === "session-status") {
    // Only live sessions report a status: started again from elsewhere.
    if (!s.live && !s.resuming) {
      s.live = true;
      remoteRedraw(s);
    } else if (
      payload.status === "needs-attention" &&
      document.visibilityState !== "hidden"
    )
      callFor(s, "ack_attention", { id: s.id }).catch(() => {});
  }
}

// Add a session as a split pane (entering split mode), materializing/resuming it.
function addToSplit(id) {
  const s = sessions.get(id);
  if (!s) return;
  if (splitIds.includes(id)) {
    setFocusedPane(id);
    return;
  }
  if (splitIds.length >= SPLIT_MAX) return; // cap reached
  // Suspended sessions must be resumed to tile — confirm first (re-spawns claude).
  if (s.suspended && !s.live) {
    requestWake(id, () => addToSplitNow(id));
    return;
  }
  addToSplitNow(id);
}

function addToSplitNow(id) {
  const s = sessions.get(id);
  if (!s || splitIds.includes(id) || splitIds.length >= SPLIT_MAX) return;
  const panes = splitIds.slice();
  if (panes.length === 0) {
    // Starting a fresh split needs a second pane: pair with the active session, or
    // (if this IS the active one) with another open, non-suspended session.
    let partner = activeId && activeId !== id ? activeId : null;
    if (!partner)
      partner =
        sessionOrder.find((sid) => sid !== id && sessions.get(sid)?.live) ??
        sessionOrder.find(
          (sid) =>
            sid !== id && sessions.has(sid) && !sessions.get(sid).suspended,
        );
    if (!partner) {
      alert(
        "Open another session first — a split needs at least two sessions.",
      );
      return;
    }
    panes.push(partner);
  }
  panes.push(id);
  splitIds = panes.slice(0, SPLIT_MAX);
  viewMode = "split";
  activeId = id;
  // Materialize every pane (attach a terminal + resume cold ones) before laying out.
  for (const sid of splitIds) {
    const x = sessions.get(sid);
    if (!x) continue;
    if (!x.term && !x.exited) attachTerminal(x);
    if (!x.live && !x.exited && x.term) spawnSession(x);
  }
  renderView();
  renderSessionList();
  persist();
}

// Drop a session from the split (keeps it running); collapse to single view when
// one or zero panes remain. Used by the pane ✕ and when a pane is closed/suspended.
function dropFromSplit(id) {
  const i = splitIds.indexOf(id);
  if (i === -1) return;
  splitIds.splice(i, 1);
  if (splitIds.length <= 1) {
    const survivor = splitIds[0] ?? null;
    splitIds = [];
    viewMode = "single";
    if (survivor && activeId === id) activeId = survivor;
  } else if (activeId === id) {
    activeId = splitIds[0];
  }
}

function removeFromSplit(id) {
  if (!splitIds.includes(id)) return;
  dropFromSplit(id);
  renderView();
  const a = sessions.get(activeId);
  if (a && a.term) a.term.focus();
  renderSessionList();
  persist();
}

// Tile a whole group: fill the split with its first (non-suspended) members.
function tileGroup(gid) {
  const members = sessionOrder.filter(
    (sid) => sessions.get(sid)?.groupId === gid && !sessions.get(sid).suspended,
  );
  const pick = members.slice(0, SPLIT_MAX);
  if (pick.length < 2) return; // nothing meaningful to tile
  if (members.length > SPLIT_MAX)
    console.log(
      `[mandor] Tile group: showing first ${SPLIT_MAX} of ${members.length} sessions`,
    );
  splitIds = [];
  viewMode = "split";
  for (const sid of pick) {
    const s = sessions.get(sid);
    if (s && !s.term && !s.exited) attachTerminal(s);
    splitIds.push(sid);
  }
  activeId = pick[0];
  renderView();
  for (const sid of pick) {
    const s = sessions.get(sid);
    if (s && !s.live && !s.exited && s.term) spawnSession(s);
  }
  renderSessionList();
  persist();
}

// Focus a pane without relaying out (used when clicking a tiled pane).
function setFocusedPane(id) {
  if (!sessions.has(id)) return;
  activeId = id;
  const s = sessions.get(id);
  if (s) {
    s.attention = false;
    s.alerted = false;
    s.lastActivityMs = Date.now();
    ackAttention(s);
  }
  const split = viewMode === "split" && visibleIds().length > 1;
  for (const [sid, x] of sessions)
    if (x.el) x.el.classList.toggle("pane-focused", split && sid === id);
  for (const row of listEl.querySelectorAll(".session-row"))
    row.classList.toggle("active", row.dataset.id === id);
  updateTitle();
  if (s && s.term) s.term.focus();
  persist();
}

// `stayInList`: a session picked for the user (e.g. after closing the active
// one) doesn't take a phone off the session list.
function setActive(id, stayInList = false) {
  const s = sessions.get(id);
  if (!stayInList) showMobileList(false);
  // In split view: focusing a tiled session just moves the highlight; selecting a
  // session that isn't tiled leaves split view for the normal single view.
  if (viewMode === "split" && splitIds.includes(id)) {
    setFocusedPane(id);
    for (const x of sessions.values()) refreshBadge(x);
    return;
  }
  if (viewMode === "split") {
    viewMode = "single";
    splitIds = [];
  }
  activeId = id;
  if (s) {
    s.attention = false; // viewing it clears any attention flag
    s.alerted = false; // and re-arms the once-per-episode sound/notification
    s.lastActivityMs = Date.now(); // focusing it counts as activity
    ackAttention(s);
  }
  // Materialize a cold session (restored across restart) on first activation.
  if (s && !s.term && !s.exited) attachTerminal(s);
  renderView();
  for (const row of listEl.querySelectorAll(".session-row")) {
    row.classList.toggle("active", row.dataset.id === id);
  }
  for (const x of sessions.values()) refreshBadge(x); // badges are relative to active
  emptyEl.style.display = sessions.size ? "none" : "flex";
  updateTitle();
  if (s && s.term) {
    s.fit.fit(); // size before spawn so the PTY opens at the right dimensions
    s.term.focus();
  }
  if (s && s.needsRepaint && s.live) {
    s.needsRepaint = false;
    nudgeRepaint(s);
  }
  if (s && !s.live && !s.exited && s.term) spawnSession(s);
  persist(); // remember the active session so it reopens on restart
}

// After reconnecting to a live PTY (webview reload) the fresh xterm is empty and
// claude only redraws on an actual size change — but the window size is
// unchanged across a reload, so a plain resize is a no-op. Briefly jiggle the
// PTY size (rows-1 → rows, spaced out) to force claude to reflow and repaint.
// Deferred so the output listener and layout are ready to catch the redraw.
function nudgeRepaint(s) {
  setTimeout(() => {
    if (!s.live || !s.term) return;
    const { cols, rows } = s.term;
    if (rows < 2) return;
    ptyResize(s, cols, rows - 1)
      .then(() =>
        new Promise((r) => setTimeout(r, 40)).then(() =>
          ptyResize(s, cols, rows),
        ),
      )
      .catch(() => {});
  }, 120);
}

// New session (modal) or resume (picker/restore). opts:
// { resume?, name?, groupId?, worktree? }. On resume, opts.resume is the claude
// session id and becomes this session's id.
function startSession(cwd, opts = {}) {
  const isResume = !!opts.resume;
  const id = isResume ? opts.resume : newId();
  if (sessions.has(id)) {
    const existing = sessions.get(id);
    if (opts.name && existing.name !== opts.name) {
      existing.name = opts.name; // adopt the -n name when resuming a restored pill
      renderSessionList();
      persist();
    }
    setActive(id); // already open — just focus it (also de-dupes resume)
    return;
  }
  addSession({
    id,
    cwd,
    name: opts.name,
    groupId: "groupId" in opts ? opts.groupId : autoGroupFor(cwd),
    kind: opts.kind,
    spawnMode: isResume ? "resume" : "new",
    wantWorktree: opts.worktree,
    wantModel: opts.model,
    // resume has no checkbox — fall back to the "remote by default" setting
    wantRemote:
      "remoteControl" in opts ? opts.remoteControl : settings.remoteByDefault,
    incognito: !!opts.incognito,
    wantYolo: !!opts.yolo,
    live: false,
  });
  addRecentDir(cwd);
  renderSessionList();
  persist();
  setActive(id); // attaches, sizes, and spawns
}

// Choose the session to focus when the active one goes away (closed, suspended,
// popped out). Prefer an already-live session, then any non-suspended one; never
// auto-focus a suspended session — setActive would re-spawn the claude its suspend
// freed. Returns null when only suspended (or no other) sessions remain.
function pickNextActive(excludeId) {
  const usable = (sid) => sid !== excludeId && sessions.has(sid);
  return (
    sessionOrder.find((sid) => usable(sid) && sessions.get(sid).live) ??
    sessionOrder.find((sid) => usable(sid) && !sessions.get(sid).suspended) ??
    null
  );
}

// Open a session in its own window. The main window then switches away from it
// so it doesn't fight the pop-out over the shared PTY's size.
function popOutSession(id) {
  const s = sessions.get(id);
  if (!s) return;
  invoke("open_session_window", { id, name: s.name }).catch((e) =>
    console.error(e),
  );
  const wasActive = activeId === id;
  const inSplit = splitIds.includes(id);
  dropFromSplit(id);
  if (wasActive && activeId === id) {
    const next = pickNextActive(id);
    if (next) setActive(next, true);
    else {
      activeId = null;
      updateTitle();
      renderView();
    }
  } else if (wasActive || inSplit) {
    renderView(); // active moved to a surviving pane, or a pane was dropped
    const a = sessions.get(activeId);
    if (a && a.term) a.term.focus();
    renderSessionList();
    persist();
  }
}

function closeBackend(s) {
  return invoke(s.kind === "chat" ? "close_chat" : "close_pty", { id: s.id });
}

// Live terminal and chat sessions alike, chats tagged kind "chat".
async function runningSessions(call = invoke) {
  const ptys = await call("running_ptys");
  const chats = await call("running_chats");
  return [...ptys, ...chats.map((c) => ({ ...c, kind: "chat" }))];
}

async function closeSession(id) {
  const s = sessions.get(id);
  if (!s) return;
  if (s.live) {
    try {
      await closeBackend(s);
    } catch (e) {
      console.error(e);
    }
  }
  if (s.term) s.term.dispose();
  if (s.el) s.el.remove();
  sessions.delete(id);
  const oi = sessionOrder.indexOf(id);
  if (oi !== -1) sessionOrder.splice(oi, 1);

  const wasActive = activeId === id;
  dropFromSplit(id); // remove from tiles if present (may reassign activeId)
  if (wasActive && activeId === id) {
    activeId = null;
    const next = pickNextActive(id);
    if (next) setActive(next, true);
    else {
      emptyEl.style.display = sessions.size ? "none" : "flex";
      updateTitle();
      renderView();
    }
  } else {
    // active unchanged, or moved to a surviving pane, or a non-active pane dropped
    renderView();
    const a = sessions.get(activeId);
    if (a && a.term) a.term.focus();
  }
  renderSessionList();
  updateAttentionIndicator();
  persist();
}

// A session can be suspended only if killing its PTY is safely reversible into a
// resumable pill: not incognito (its config dir is deleted on close).
function canSuspend(s) {
  return !!(s && s.live && !s.incognito);
}

// Exempt a session from idle auto-suspend (or un-exempt it). Manual suspend still
// works — this only holds off the automatic sweep, for sessions that must keep
// running (a long build, a dev server, an agent mid-task).
function toggleNoSuspend(id) {
  const s = sessions.get(id);
  if (!s) return;
  s.noSuspend = !s.noSuspend;
  renderSessionList();
  persist();
}

function toggleMuted(id) {
  const s = sessions.get(id);
  if (!s) return;
  s.muted = !s.muted;
  renderSessionList();
  persist();
}

// Toggle YOLO (--dangerously-skip-permissions) for a session. It takes effect on
// the next spawn, so a live session needs "Restart session" to pick it up — the
// toggle deliberately doesn't kill a running claude behind your back.
function toggleYolo(id) {
  const s = sessions.get(id);
  if (!s) return;
  s.wantYolo = !s.wantYolo;
  renderSessionList();
  persist();
}

// Restart a session in place: stop its claude and immediately resume the same
// conversation, so changed flags (YOLO) take effect without losing history.
async function restartSession(id) {
  const s = sessions.get(id);
  if (!s) return;
  if (s.live) {
    s.suspending = true; // an intentional close, not a crash
    try {
      await closeBackend(s);
    } catch (e) {
      console.error(e);
    }
    s.live = false;
    // Let the old process's pty-exit land while it's still flagged as intentional,
    // so the session isn't marked exited just as we respawn it.
    await sleep(200);
  }
  if (!s.term) attachTerminal(s);
  else s.term.reset(); // resume replays the transcript; don't stack it on old output
  await spawnSession(s); // clears suspending/suspended, spawns with current flags
  renderSessionList();
  persist();
}

// Reopen a session in the other view (terminal <-> chat), resuming the same
// transcript. The old process must be gone first: two processes resuming one
// transcript would corrupt it, so the backend refuses to start the second.
async function switchView(id) {
  const s = sessions.get(id);
  if (!s || s.incognito) return;
  const wasLive = s.live;
  if (wasLive) {
    s.suspending = true; // an intentional close, not a crash
    s.spawning = true; // keep syncRemoteLiveState off it until the respawn
    try {
      await closeBackend(s);
    } catch (e) {
      console.error(e);
    }
    s.live = false;
    await waitUntilStopped(id);
  }
  if (s.term) s.term.dispose();
  if (s.el) s.el.remove();
  s.term = null;
  s.el = null;
  s.kind = s.kind === "chat" ? "terminal" : "chat";
  s.exited = false;
  if (wasLive || visibleIds().includes(id)) {
    attachTerminal(s);
    renderView();
    s.fit.fit(); // size before spawn so a PTY opens at the pane's dimensions
    await spawnSession(s);
  }
  renderSessionList();
  persist();
}

async function waitUntilStopped(id) {
  for (let i = 0; i < 50; i++) {
    const running = await runningSessions().catch(() => []);
    if (!running.some((r) => r.id === id)) return;
    await sleep(100);
  }
}

// Suspend a session: kill its live `claude` (reclaiming ~250 MB) but keep it as a
// cold, resumable entry in the sidebar. Clicking it re-materializes via --resume,
// exactly like a session restored after a restart — the conversation history
// survives (it's the on-disk transcript); any in-flight state (unsent input, a
// pending tool/permission, the remote-control channel) does not.
async function suspendSession(id) {
  const s = sessions.get(id);
  if (!canSuspend(s)) return;
  s.suspending = true; // tell the pty-exit handler this close is intentional
  try {
    await closeBackend(s);
  } catch (e) {
    console.error(e);
  }
  if (s.term) {
    s.term.dispose();
    s.term = null;
  }
  if (s.el) {
    s.el.remove();
    s.el = null;
  }
  s.live = false;
  s.exited = false;
  s.working = false;
  s.suspended = true; // shows the 💤 chip until re-materialized
  const wasActive = activeId === id;
  dropFromSplit(id); // a suspended session can't stay tiled
  if (wasActive && activeId === id) {
    activeId = null;
    const next = pickNextActive(id);
    if (next) setActive(next, true);
    else {
      emptyEl.style.display = sessions.size ? "none" : "flex";
      updateTitle();
      renderView();
    }
  } else {
    // active unchanged, or moved to a surviving pane, or a non-active pane dropped
    renderView();
    const a = sessions.get(activeId);
    if (a && a.term) a.term.focus();
  }
  renderSessionList();
  updateAttentionIndicator();
  persist();
}

// The backend suspends idle sessions (client_api.rs); a report older than a
// few minutes no longer protects what this page shows.
setInterval(() => reportViewing(true), 60_000);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Opt-in: resume every restored (cold) session on startup, spawned one-by-one
// with a gap so N `claude` processes don't stampede at launch. Only the active
// session's terminal is visible; the rest stay detached until switched to
// (keeping the DOM light). Skips live/exited/incognito/suspended sessions.
async function resumeAllOnStart() {
  for (const id of [...sessionOrder]) {
    if (id === activeId) continue; // the active one is resumed by setActive
    const s = sessions.get(id);
    if (!s || s.live || s.exited || s.incognito || s.suspended) continue;
    if (!s.term) attachTerminal(s);
    await spawnSession(s);
    await sleep(400);
  }
}

// On launch: reconnect to PTYs that survived a webview reload, and restore
// persisted sessions from a full restart as cold entries (resumed on click).
async function restore() {
  await loadStore();
  applySidebarCollapsed();
  updateFilterButtons();
  applySettings();
  let running = await runningSessions(invokeWithRetry);
  // Each window owns its own sessions; running_ptys is global across windows, so
  // reconnect only to PTYs belonging to this window's profile.
  running = running.filter((r) => (r.profileId ?? null) === PROFILE_ID);
  const liveIds = new Set(running.map((r) => r.id));
  // Ground truth for idle-auto-suspend (output or input, seen backend-side across
  // every connected client) — not this client's own guess, which for a freshly
  // connected client (nothing observed yet) would otherwise read as "idle forever"
  // and suspend everything non-pinned within one sweep tick.
  const idleMsById = new Map(running.map((r) => [r.id, r.idleMs]));
  const startedAtById = new Map(running.map((r) => [r.id, r.startedAtMs]));
  const statusById = new Map(running.map((r) => [r.id, r.status]));

  // Chat became the default view: move saved terminal sessions over once. A live
  // terminal (webview reload) keeps its view until the next full restart.
  const migrateToChat = settings.chatByDefault && !settings.chatMigrated;
  let liveTerminals = false;
  for (let rec of savedSessions) {
    if (sessions.has(rec.id)) continue;
    const live = liveIds.has(rec.id);
    if (migrateToChat && rec.kind !== "chat" && !rec.incognito) {
      if (live) liveTerminals = true;
      else rec = { ...rec, kind: "chat" };
    }
    // A suspended session's PTY was killed, so it won't be live; if one somehow
    // reconnected as live, it isn't suspended anymore.
    addSession({
      ...rec,
      spawnMode: "resume",
      live,
      suspended: !!rec.suspended && !live,
    });
  }
  if (migrateToChat && !liveTerminals) settings.chatMigrated = true;
  // Live PTYs missing from storage: incognito ones (never persisted), or after a
  // storage wipe while the backend survived.
  for (const { id, cwd, incognito, kind } of running) {
    if (sessions.has(id)) continue;
    addSession({
      id,
      cwd,
      kind,
      name: baseName(cwd),
      groupId: autoGroupFor(cwd),
      spawnMode: "resume",
      incognito: !!incognito,
      live: true,
    });
  }
  // Attach terminals to live sessions now so their PTY output isn't dropped;
  // mark them for a repaint nudge on activation (claude lost the reloaded view).
  for (const id of sessionOrder) {
    const s = sessions.get(id);
    if (s.live && !s.term) {
      attachTerminal(s);
      if (s.kind === "chat") syncChat(s);
      else s.needsRepaint = true;
      seedStatus(s, statusById.get(id));
      if (idleMsById.has(id)) {
        s.lastActivityMs = Date.now() - idleMsById.get(id);
        s.ptyStartedAt = startedAtById.get(id);
      }
    }
  }
  renderSessionList();
  refreshRecent();
  persist();
  // Refresh each session's PR badge from its transcript (persisted value may be
  // stale, and cold-restored sessions have none yet). A couple at a time: all at
  // once queue the shown conversation's load behind them on a slow link.
  const prQueue = [...sessions.values()];
  const refreshPrs = async () => {
    while (prQueue.length) await refreshSessionPr(prQueue.shift());
  };
  refreshPrs();
  refreshPrs();
  // Reopen the session that was active last (whether live after a reload or cold
  // after a restart); otherwise prefer a live one, then the first non-suspended in
  // the list. Never auto-open a suspended session — that would re-spawn the claude
  // its suspend freed; it stays a dormant 💤 pill until the user clicks it.
  const first =
    (savedActiveId &&
    sessions.has(savedActiveId) &&
    !sessions.get(savedActiveId).suspended
      ? savedActiveId
      : null) ??
    sessionOrder.find((id) => sessions.get(id)?.live) ??
    sessionOrder.find((id) => {
      const s = sessions.get(id);
      return s && !s.suspended;
    });
  if (first) setActive(first);
  else {
    updateTitle(); // no session (or all suspended): still show the app name
    showMobileList(true);
  }
  // Restore a split layout — but only for panes whose PTY is live (reconnected).
  // Don't auto-spawn cold/suspended members; the user re-tiles those deliberately.
  if (savedViewMode === "split") {
    const liveTiled = savedSplitIds.filter((sid) => sessions.get(sid)?.live);
    if (liveTiled.length >= 2) {
      splitIds = liveTiled.slice(0, SPLIT_MAX);
      viewMode = "split";
      for (const sid of splitIds) {
        const s = sessions.get(sid);
        if (s && !s.term) attachTerminal(s);
      }
      if (!splitIds.includes(activeId)) activeId = splitIds[0];
      renderView();
      renderSessionList();
      persist();
    }
  }
  restoreDone = true;
  if (settings.resumeOnStart) resumeAllOnStart();
}

// Remote clients learn which sessions are live only once, in restore() above.
// But the host keeps changing that afterward — a Mandor restart kills every PTY
// and the desktop's resume-on-start respawns them one by one — and a remote tab
// never hears about it (pty-output for a session with no attached terminal is
// dropped, and `live` isn't part of the shared store). So a tab reloaded during
// that window, or left open across it, showed "no active sessions" forever even
// though the backend had them all. Poll the backend's ground truth instead and
// reconcile; the same poll doubles as the heartbeat driving the unreachable
// banner, independent of how (or whether) a proxy surfaces a websocket close.
let restoreDone = false;
let liveSyncBusy = false;
let liveSyncAgain = false; // asked for mid-pass, which may have looked too early
async function syncRemoteLiveState() {
  if (!restoreDone) return;
  if (liveSyncBusy) {
    liveSyncAgain = true;
    return;
  }
  liveSyncBusy = true;
  try {
    let running;
    try {
      running = await runningSessions();
    } catch {
      setConnected(false);
      return;
    }
    setConnected(true);
    running = running.filter((r) => (r.profileId ?? null) === PROFILE_ID);
    const liveIds = new Set(running.map((r) => r.id));
    let changed = false;

    // A PTY this tab has no (or a stale) view of: it came up, or was replaced,
    // after this tab looked. Its terminal either doesn't exist (output was
    // dropped) or holds the previous run's output while resume replays the
    // transcript — either way start from a clean, freshly-repainted terminal.
    const adopt = (s, startedAtMs, idleMs, status) => {
      s.live = true;
      seedStatus(s, status);
      s.exited = false;
      s.suspended = false;
      s.ptyStartedAt = startedAtMs;
      s.lastActivityMs = Date.now() - idleMs;
      if (s.term) s.term.reset();
      else attachTerminal(s);
      if (s.kind === "chat") {
        if (visibleIds().includes(s.id)) renderView();
        syncChat(s);
        changed = true;
        return;
      }
      s.needsRepaint = true;
      if (s.id === activeId) {
        renderView();
        nudgeRepaint(s);
        s.needsRepaint = false;
      }
      changed = true;
    };

    // Sessions unknown here are deliberately ignored: persisted ones reach this
    // tab as cold pills via store-update (and are adopted on the next pass),
    // and incognito ones are never shared between clients.
    let missedEvents = false;
    for (const { id, idleMs, startedAtMs, kind, seq, status } of running) {
      const s = sessions.get(id);
      if (!s || s.spawning) continue;
      // Mid view switch: the store hasn't told this client the new kind yet.
      if ((kind === "chat") !== (s.kind === "chat")) continue;
      if (!s.live) adopt(s, startedAtMs, idleMs, status);
      else if (s.ptyStartedAt === undefined) s.ptyStartedAt = startedAtMs;
      else if (s.ptyStartedAt !== startedAtMs)
        adopt(s, startedAtMs, idleMs, status);
      else if (kind === "chat" && s.term && !s.chatBuffer) {
        // Events the backend had a poll ago should have arrived by now.
        if (s.term.lastSeq < (s.backendSeq ?? 0)) {
          missedEvents = true;
          syncChat(s);
        }
      }
      if (kind === "chat") s.backendSeq = seq;
      // A status event missed while the socket was down.
      if (s.live && sessionStatus(s) !== status) {
        seedStatus(s, status);
        refreshBadge(s);
      }
    }
    if (missedEvents) reconnectEvents();

    for (const s of sessions.values()) {
      // `spawning`: live here but the backend doesn't list it until open_pty
      // lands — that gap isn't the session having died.
      if (!s.live || liveIds.has(s.id) || s.spawning || s.suspending) continue;
      s.live = false;
      s.ptyStartedAt = undefined;
      if (s.term) s.term.write("\r\n\x1b[90m[claude exited]\x1b[0m\r\n");
      changed = true;
    }
    if (changed) renderSessionList();
  } finally {
    liveSyncBusy = false;
    if (liveSyncAgain) {
      liveSyncAgain = false;
      syncRemoteLiveState();
    }
  }
}
// Not while hidden, where it only costs a phone data and battery; catch up as
// soon as the page is shown again.
if (IS_REMOTE && !POPOUT) {
  setInterval(() => {
    if (document.visibilityState !== "hidden") syncRemoteLiveState();
  }, 3000);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState !== "hidden") syncRemoteLiveState();
  });
}

// Pop-out window: render just the one session, reconnected to its running PTY.
async function runPopout() {
  applySettings();
  const running = await runningSessions(invokeWithRetry);
  const info = running.find((r) => r.id === POPOUT_ID);
  const s = addSession({
    id: POPOUT_ID,
    kind: info?.kind,
    cwd: info ? info.cwd : "",
    name: info ? baseName(info.cwd) : "session",
    groupId: null,
    spawnMode: "resume",
    live: !!info,
  });
  attachTerminal(s);
  setActive(POPOUT_ID);
  if (s.live) syncChat(s);
}

// --- PTY event routing ---
listen("pty-output", ({ payload }) => {
  const s = sessions.get(payload.id);
  if (!s || !s.term) return;
  const bytes = base64ToBytes(payload.b64);
  s.term.write(bytes);
});

listen("pty-exit", ({ payload }) => {
  const s = sessions.get(payload.id);
  if (!s || s.exited) return;
  if (s.suspending) return; // intentional suspend — suspendSession sets the cold state
  if (s.suspended) return; // suspended on another client, whose update came first
  s.exited = true;
  s.live = false;
  renderSessionList();
  if (s.term) s.term.write("\r\n\x1b[90m[claude exited]\x1b[0m\r\n");
});

// --- chat event routing (chat.rs) ---
listen("chat-event", ({ payload }) => {
  const s = sessions.get(payload.id);
  if (!s || s.kind !== "chat" || !s.term) return;
  if (s.chatBuffer) {
    s.chatBuffer.push(...payload.events);
    return;
  }
  s.term.applyEvents(payload.events);
  if (POPOUT) return;
  s.lastActivityMs = Date.now();
  if (isAsking(s) !== !!s.askingShown) refreshBadge(s);
});

listen("chat-exit", ({ payload }) => {
  const s = sessions.get(payload.id);
  if (!s || s.exited || s.suspending) return;
  if (s.suspended) return; // suspended on another client, whose update came first
  s.exited = true;
  s.live = false;
  s.working = false;
  s.term?.markEnded();
  renderSessionList();
  updateAttentionIndicator();
});

// --- session status ---
function sessionStatus(s) {
  if (s.live)
    return s.attention ? "needs-attention" : s.working ? "working" : "idle";
  if (s.suspended) return "suspended";
  return s.exited ? "exited" : "not-running";
}

// The backend owns each live session's status (runtime.rs) and shares it with
// every client; a client tells it when the user has seen a session.
function ackAttention(s) {
  if (!s.live) return;
  invoke("ack_attention", { id: s.id }).catch(() => {});
}

// Seeing a session clears its needs-attention, for every client.
function seen(s) {
  return s.id === activeId && document.visibilityState !== "hidden";
}

// From running_ptys/running_chats: no sound, it isn't news.
function seedStatus(s, status) {
  s.working = status === "working";
  s.attention = status === "needs-attention";
  if (s.attention && seen(s)) ackAttention(s);
}

listen("session-status", ({ payload }) => {
  const s = sessions.get(payload.id);
  if (!s || !s.live) return;
  const wasWorking = s.working;
  const attention = payload.status === "needs-attention";
  // Ring once per episode (re-armed when the session is viewed); the main
  // window rings, not a pop-out of the same session.
  if (attention && !s.attention && !POPOUT) {
    if (!s.alerted && !s.muted && !inStartupGrace()) playBellSound();
    s.alerted = true;
  }
  seedStatus(s, payload.status);
  if (wasWorking && !s.working) refreshSessionPr(s); // a PR may have just been opened
  refreshBadge(s);
});

document.addEventListener("visibilitychange", () => {
  const s = sessions.get(activeId);
  if (s?.attention && seen(s)) {
    s.attention = false;
    s.alerted = false;
    ackAttention(s);
    refreshBadge(s);
  }
});

// --- approvals (session_tools.rs) ---
// A session tool waiting on the user, e.g. close_session. Every client of the
// profile shows it, one at a time; the first answer wins and the backend then
// closes it on every client.
const approvals = [];

function showApproval() {
  const modal = document.getElementById("approve-modal");
  const okBtn = document.getElementById("approve-ok");
  const denyBtn = document.getElementById("approve-deny");
  const a = approvals[0];
  if (!a) {
    modal.hidden = true;
    okBtn.onclick = denyBtn.onclick = modal.onkeydown = null;
    return;
  }
  document.getElementById("approve-title").textContent = a.title;
  document.getElementById("approve-text").textContent = a.text;
  document
    .getElementById("approve-list")
    .replaceChildren(
      ...a.items.map((item) =>
        Object.assign(document.createElement("li"), { textContent: item }),
      ),
    );
  okBtn.textContent = a.okLabel;
  denyBtn.textContent = a.denyLabel;
  const answer = (approved) => {
    invoke("approval_reply", { id: a.id, approved }).catch(() => {});
    dropApproval(a.id);
  };
  okBtn.onclick = () => answer(true);
  denyBtn.onclick = () => answer(false);
  modal.onkeydown = (e) => {
    if (e.key === "Escape") answer(false);
  };
  modal.hidden = false;
  denyBtn.focus(); // a stray Enter keeps the sessions
}

function addApproval(a) {
  if ((a.profileId ?? null) !== (PROFILE_ID ?? null)) return;
  if (approvals.some((x) => x.id === a.id)) return;
  approvals.push(a);
  if (approvals.length === 1) showApproval();
}

function dropApproval(id) {
  const i = approvals.findIndex((x) => x.id === id);
  if (i === -1) return;
  approvals.splice(i, 1);
  if (i === 0) showApproval();
}

if (!POPOUT) {
  listen("approval-request", ({ payload }) => addApproval(payload));
  listen("approval-closed", ({ payload }) => dropApproval(payload.id));
  invoke("pending_approvals", { profileId: PROFILE_ID })
    .then((list) => list.forEach(addApproval))
    .catch(() => {});
}

// Another client on this same profile (a remote browser, another window)
// saved a change — pick it up here too. Skipped in POPOUT (it doesn't own a
// session list) and for a different profile's update.
if (!POPOUT) {
  listen("store-update", ({ payload }) => {
    if ((payload.profileId || null) !== (PROFILE_ID || null)) return;
    // Its own save echoes back too, and an echo can trail a newer save.
    if ((payload.value?.rev || 0) > storeRev) applyStore(payload.value);
  });
  // The other half of the race: the process may come up after its store save.
  listen("session-started", () => syncRemoteLiveState());
}

function applyStore(data) {
  // Update existing group objects in place: an open edit (rename, menu) holds
  // a reference to its group, and this client's own save echoes back here, so
  // swapping in fresh objects would drop that edit onto a detached copy.
  if (Array.isArray(data.groups)) {
    const byId = new Map(groups.map((g) => [g.id, g]));
    groups = data.groups.map((next) => {
      const g = byId.get(next.id);
      if (!g) return next;
      for (const k of Object.keys(g)) if (!(k in next)) delete g[k];
      return Object.assign(g, next);
    });
  }
  if (Array.isArray(data.recentDirs)) recentDirs = data.recentDirs;
  if (data.settings && typeof data.settings === "object") {
    // Every persist() (including this client's own — the emit isn't
    // self-excluded) resends the full settings blob; applySettings() redoes
    // real work (retheme every terminal, redecode the bell, an invoke call),
    // so only run it when something actually changed.
    const changed = JSON.stringify(data.settings) !== JSON.stringify(settings);
    settings = { ...settings, ...data.settings };
    if (changed) applySettings();
  }
  const { list, unsaved } = mergeSessions(
    Array.isArray(data.sessions) ? data.sessions : [],
    sharedSessions(),
    storeBaseIds,
  );
  storeRev = data.rev || 0;
  storeBaseIds = new Set((data.sessions || []).map((r) => r.id));
  reconcileSessionsFromStore(list);
  renderView();
  renderSessionList();
  updateAttentionIndicator();
  if (unsaved) persist();
}

const resizeObserver = new ResizeObserver(() => {
  fitRemote();
  for (const sid of visibleIds()) {
    const s = sessions.get(sid);
    if (s && s.fit && s.term) {
      try {
        s.fit.fit();
      } catch {
        /* ignore */
      }
    }
  }
});
resizeObserver.observe(termsEl);

const schemeQuery = window.matchMedia("(prefers-color-scheme: dark)");
schemeQuery.addEventListener("change", () => {
  const theme = activeXtermTheme();
  for (const s of sessions.values()) if (s.term) s.term.options.theme = theme;
});

// --- new-session modal ---
const newModal = document.getElementById("new-modal");
const newModalTitle = document.getElementById("new-title");
const nsName = document.getElementById("ns-name");
const nsNamePrefix = document.getElementById("ns-name-prefix");
const nsWorktree = document.getElementById("ns-worktree");
const nsRemote = document.getElementById("ns-remote");
const nsIncognito = document.getElementById("ns-incognito");
const nsYolo = document.getElementById("ns-yolo");
// Incognito shouldn't broadcast to the Claude app by default — turning it on
// clears remote control; turning it off restores the configured default. Either
// way the user can still toggle remote control manually afterward.
nsIncognito.addEventListener("change", () => {
  nsRemote.checked = nsIncognito.checked ? false : !!settings.remoteByDefault;
});
const nsCwdLabel = document.getElementById("ns-cwd-label");
const nsCwdPath = document.getElementById("ns-cwd-path");
const nsCwdMenu = document.getElementById("ns-cwd-menu");
const nsGroupLabel = document.getElementById("ns-group-label");
const nsGroupMenu = document.getElementById("ns-group-menu");
const nsModelLabel = document.getElementById("ns-model-label");
const nsModelMenu = document.getElementById("ns-model-menu");
const nsExistingWrap = document.getElementById("ns-existing-wrap");
const nsExistingList = document.getElementById("ns-existing-list");
const nsExistingFilter = document.getElementById("ns-existing-filter");
let nsSessions = []; // all resumable sessions, filtered by the picked folder
let nsSessionsLoaded = false;
let nsLoad = null; // the latest list_sessions request, so a stale one is dropped
const MODEL_OPTIONS = [
  { value: "", label: "Default" },
  { value: "fable", label: "Fable" },
  { value: "opus", label: "Opus" },
  { value: "sonnet", label: "Sonnet" },
  { value: "haiku", label: "Haiku" },
];
let newSessionModel = "";
let newSessionCwd = "";
let newSessionGroup = ""; // "" = Ungrouped
let nsNameEdited = false;
// Where the dialog creates the session: null for this window, else another
// machine's { machine, profileId, name, groups, recentDirs, settings }.
let nsTarget = null;
const nsGroups = () => nsTarget?.groups ?? groups;
const nsRecentDirs = () => nsTarget?.recentDirs ?? recentDirs;
const nsSettings = () => nsTarget?.settings ?? settings;

function setCwdLabel() {
  if (newSessionCwd) {
    nsCwdLabel.textContent = baseName(newSessionCwd);
    nsCwdLabel.title = newSessionCwd;
    nsCwdLabel.classList.remove("placeholder");
    nsCwdPath.textContent = newSessionCwd;
  } else {
    nsCwdLabel.textContent = "Choose a folder…";
    nsCwdLabel.removeAttribute("title");
    nsCwdLabel.classList.add("placeholder");
    nsCwdPath.textContent = "";
  }
}

function setGroupLabel() {
  const g = newSessionGroup && nsGroups().find((x) => x.id === newSessionGroup);
  nsGroupLabel.textContent = g ? g.name : "Ungrouped";
  // The prefix is a pinned chip in front of the name input, not pre-filled
  // text, so switching groups can't leave a stale prefix baked into what the
  // user already typed.
  const prefix = (g && g.namePrefix) || "";
  nsNamePrefix.textContent = prefix;
  nsNamePrefix.hidden = !prefix;
}

function modelLabelFor(value) {
  return (MODEL_OPTIONS.find((o) => o.value === value) || MODEL_OPTIONS[0])
    .label;
}

function setModelLabel() {
  nsModelLabel.textContent = modelLabelFor(newSessionModel);
}

function buildModelMenu() {
  nsModelMenu.replaceChildren();
  for (const o of MODEL_OPTIONS) {
    const b = document.createElement("button");
    b.type = "button";
    b.className =
      "ns-menu-item" + (newSessionModel === o.value ? " current" : "");
    b.textContent = o.label;
    b.addEventListener("click", () => {
      newSessionModel = o.value;
      setModelLabel();
      closeNsMenus();
    });
    nsModelMenu.appendChild(b);
  }
}

function suggestName() {
  if (!nsNameEdited)
    nsName.value = newSessionCwd ? baseName(newSessionCwd) : "";
}

function closeNsMenus() {
  nsCwdMenu.hidden = true;
  nsGroupMenu.hidden = true;
  nsModelMenu.hidden = true;
}

function toggleNsMenu(menu, build) {
  const willOpen = menu.hidden;
  closeNsMenus();
  if (willOpen) {
    build();
    menu.hidden = false;
  }
}

function selectCwd(dir) {
  newSessionCwd = dir;
  // reflect the group whose configured dir matches (same rule as auto-grouping),
  // unless the user already picked one explicitly
  if (!newSessionGroup) {
    newSessionGroup = autoGroupFor(dir, nsGroups()) || "";
    setGroupLabel();
  }
  setCwdLabel();
  suggestName();
  nsExistingFilter.value = "";
  renderNsExisting();
  closeNsMenus();
}

function nsExistingNote(text) {
  const li = document.createElement("li");
  li.className = "nse-empty";
  li.textContent = text;
  nsExistingList.appendChild(li);
}

// Show resumable sessions whose cwd is the picked folder or nested under it.
// Visible whenever a folder is selected; shows a note when there are none.
function renderNsExisting() {
  nsExistingList.replaceChildren();
  const cwd = newSessionCwd;
  if (!cwd) {
    nsExistingWrap.hidden = true;
    return;
  }
  nsExistingWrap.hidden = false;

  const scoped = nsSessions.filter(
    (s) => s.cwd === cwd || s.cwd.startsWith(cwd + "/"),
  );
  if (!nsSessionsLoaded) {
    nsExistingFilter.hidden = true;
    nsExistingNote("Loading…");
    return;
  }
  if (!scoped.length) {
    nsExistingFilter.hidden = true;
    nsExistingNote("No previous sessions in this folder.");
    return;
  }

  nsExistingFilter.hidden = false;
  const q = nsExistingFilter.value.trim().toLowerCase();
  const matches = q
    ? scoped.filter(
        (s) =>
          s.cwd.toLowerCase().includes(q) ||
          s.preview.toLowerCase().includes(q) ||
          (s.name || "").toLowerCase().includes(q),
      )
    : scoped;
  if (!matches.length) {
    nsExistingNote("No matches.");
    return;
  }
  for (const s of matches) {
    const li = document.createElement("li");
    li.className = "ns-existing-item";
    li.title = `${s.name ? s.name + "\n" : ""}${s.cwd}\n${s.preview}`;
    if (s.name) {
      const nm = document.createElement("div");
      nm.className = "nse-name";
      nm.textContent = s.name;
      li.append(nm);
    }
    const preview = document.createElement("div");
    preview.className = "nse-preview";
    preview.textContent = s.preview;
    li.append(preview);
    if (s.cwd !== cwd) {
      const sub = document.createElement("div");
      sub.className = "nse-path";
      sub.textContent = s.cwd;
      li.append(sub);
    }
    li.addEventListener("click", () => {
      if (nsTarget) return createOnMachine(nsTarget, s);
      closeNewModal();
      startSession(s.cwd, { resume: s.id, name: s.name, kind: defaultKind() });
    });
    nsExistingList.appendChild(li);
  }
}

nsExistingFilter.addEventListener("input", renderNsExisting);

async function browseCwd() {
  const machine = nsTarget?.machine;
  const defaultPath = newSessionCwd || nsRecentDirs()[0];
  const dir = machine
    ? await browseFolders({
        title: `Choose a folder on ${nsTarget.name}`,
        defaultPath,
        list: (path) =>
          invoke("machine_invoke", {
            machine,
            command: "browse_dir",
            args: { path },
          }),
      })
    : await pickFolder({ title: "Choose a folder…", defaultPath });
  if (dir) selectCwd(dir);
}

function buildCwdMenu() {
  nsCwdMenu.replaceChildren();
  const recent = nsRecentDirs();
  for (const d of recent) {
    const row = document.createElement("div");
    row.className =
      "ns-menu-item ns-recent" + (d === newSessionCwd ? " current" : "");
    const info = document.createElement("div");
    info.className = "ns-recent-info";
    const nm = document.createElement("span");
    nm.className = "ns-mi-name";
    nm.textContent = baseName(d);
    const pth = document.createElement("span");
    pth.className = "ns-mi-path";
    pth.textContent = d;
    info.append(nm, pth);
    info.addEventListener("click", () => selectCwd(d));
    const rm = document.createElement("button");
    rm.type = "button";
    rm.className = "ns-recent-remove";
    rm.textContent = "×";
    rm.title = "Remove from recent";
    rm.addEventListener("click", (e) => {
      e.stopPropagation();
      removeRecentDir(d);
    });
    row.append(info, ...(nsTarget ? [] : [rm]));
    nsCwdMenu.appendChild(row);
  }
  if (recent.length) {
    const sep = document.createElement("div");
    sep.className = "ns-menu-sep";
    nsCwdMenu.appendChild(sep);
  }
  const browse = document.createElement("button");
  browse.type = "button";
  browse.className = "ns-menu-item";
  browse.textContent = "Browse…";
  browse.addEventListener("click", browseCwd);
  nsCwdMenu.appendChild(browse);
}

function buildNsGroupMenu() {
  nsGroupMenu.replaceChildren();
  const add = (id, label) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className =
      "ns-menu-item" + (newSessionGroup === (id || "") ? " current" : "");
    b.textContent = label;
    b.addEventListener("click", () => {
      newSessionGroup = id || "";
      nsWorktree.checked = !!(
        id && nsGroups().find((x) => x.id === id)?.worktree
      );
      setGroupLabel();
      closeNsMenus();
    });
    nsGroupMenu.appendChild(b);
  };
  add("", "Ungrouped");
  for (const g of nsGroups()) add(g.id, g.name);
  if (nsTarget) return;
  const sep = document.createElement("div");
  sep.className = "ns-menu-sep";
  nsGroupMenu.appendChild(sep);
  const create = document.createElement("button");
  create.type = "button";
  create.className = "ns-menu-item";
  create.textContent = "New group…";
  create.addEventListener("click", () => {
    const g = createGroup();
    newSessionGroup = g.id;
    setGroupLabel();
    closeNsMenus();
  });
  nsGroupMenu.appendChild(create);
}

function openNewSession(presetGroupId = null, target = null) {
  nsTarget = target;
  const settings = nsSettings();
  const g = presetGroupId && nsGroups().find((x) => x.id === presetGroupId);
  newModalTitle.textContent = target
    ? `New session on ${target.place}`
    : "New session";
  nsIncognito.closest("label").hidden = !!target;
  newSessionGroup = presetGroupId || "";
  newSessionCwd = (g && g.dir) || settings.defaultCwd || "";
  // A group's model can be explicitly "Default" (""), which must still win over
  // the global default — so this checks "configured at all" (?? / null), not
  // truthiness (|| would treat the group's own explicit "" as unconfigured).
  newSessionModel = (g ? g.model : null) ?? settings.defaultModel ?? "";
  nsNameEdited = false;
  nsWorktree.checked = !!(g && g.worktree);
  nsRemote.checked = !!settings.remoteByDefault;
  nsIncognito.checked = false;
  nsYolo.checked = false; // never sticky: opting out of permissions is deliberate
  setCwdLabel();
  setGroupLabel();
  setModelLabel();
  suggestName();
  closeNsMenus();
  nsSessions = [];
  nsSessionsLoaded = false;
  nsExistingFilter.value = "";
  renderNsExisting();
  const load = (nsLoad = {});
  (target
    ? callOn(target.machine, target.profileId, "list_sessions")
    : invoke("list_sessions", { profileId: PROFILE_ID })
  )
    .then((items) => {
      if (nsLoad === load) nsSessions = items;
    })
    .catch(() => {})
    .finally(() => {
      if (nsLoad !== load) return;
      nsSessionsLoaded = true;
      renderNsExisting();
    });
  newModal.hidden = false;
  nsName.focus();
}

function closeNewModal() {
  newModal.hidden = true;
  closeNsMenus();
}

async function createFromModal() {
  if (!newSessionCwd) {
    toggleNsMenu(nsCwdMenu, buildCwdMenu); // nudge the user to pick a directory
    return;
  }
  if (nsTarget) return createOnMachine(nsTarget);
  const cwd = newSessionCwd;
  const groupId = newSessionGroup || null;
  const group = groupId && groups.find((x) => x.id === groupId);
  const namePrefix = (group && group.namePrefix) || "";
  const name = namePrefix + (nsName.value.trim() || baseName(cwd));
  const worktree = nsWorktree.checked;
  const model = newSessionModel;
  const remoteControl = nsRemote.checked;
  const incognito = nsIncognito.checked;
  const yolo = nsYolo.checked;
  // Incognito's isolated config dir isn't wired up for chat.
  const kind = incognito ? "terminal" : defaultKind();
  closeNewModal();
  startSession(cwd, {
    kind,
    name,
    groupId,
    worktree,
    model,
    remoteControl,
    incognito,
    yolo,
  });
}

document.getElementById("ns-cwd-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  toggleNsMenu(nsCwdMenu, buildCwdMenu);
});
document.getElementById("ns-group-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  toggleNsMenu(nsGroupMenu, buildNsGroupMenu);
});
document.getElementById("ns-model-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  toggleNsMenu(nsModelMenu, buildModelMenu);
});
nsName.addEventListener("input", () => {
  nsNameEdited = true;
});
nsName.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    createFromModal();
  }
});
document.getElementById("new-create").addEventListener("click", (e) => {
  e.stopPropagation(); // keep the "pick a directory" nudge menu open
  createFromModal();
});
document.getElementById("new-cancel").addEventListener("click", closeNewModal);
document.getElementById("new-close").addEventListener("click", closeNewModal);
document
  .getElementById("new-backdrop")
  .addEventListener("click", closeNewModal);

// --- resume picker ---
const resumeModal = document.getElementById("resume-modal");
const resumeList = document.getElementById("resume-list");
const resumeFilter = document.getElementById("resume-filter");
const resumeEmpty = document.getElementById("resume-empty");
let resumeItems = [];

function renderResume(query) {
  const q = query.toLowerCase();
  const filtered = resumeItems.filter(
    (s) =>
      s.cwd.toLowerCase().includes(q) ||
      s.preview.toLowerCase().includes(q) ||
      (s.name || "").toLowerCase().includes(q),
  );
  resumeList.replaceChildren();
  for (const s of filtered) {
    const li = document.createElement("li");
    li.className = "resume-item";

    const folder = document.createElement("div");
    folder.className = "r-folder";
    // prefer the session's name; fall back to the folder when it has none
    folder.textContent = s.name || baseName(s.cwd);
    const path = document.createElement("div");
    path.className = "r-path";
    path.textContent = s.cwd;
    const preview = document.createElement("div");
    preview.className = "r-preview";
    preview.textContent = s.preview;

    li.append(folder, path, preview);
    li.addEventListener("click", () => {
      closeResume();
      startSession(s.cwd, { resume: s.id, name: s.name, kind: defaultKind() });
    });
    resumeList.appendChild(li);
  }
  resumeEmpty.hidden = filtered.length > 0;
  if (!filtered.length) {
    resumeEmpty.textContent = resumeItems.length
      ? "No matches."
      : "No sessions found.";
  }
}

async function openResume() {
  resumeModal.hidden = false;
  resumeList.replaceChildren();
  resumeEmpty.hidden = false;
  resumeEmpty.textContent = "Loading…";
  resumeFilter.value = "";
  try {
    resumeItems = await invoke("list_sessions", { profileId: PROFILE_ID });
  } catch (e) {
    console.error(e);
    resumeItems = [];
  }
  renderResume("");
  resumeFilter.focus();
}

function closeResume() {
  resumeModal.hidden = true;
}

resumeFilter.addEventListener("input", () => renderResume(resumeFilter.value));
document.getElementById("resume-close").addEventListener("click", closeResume);
document
  .getElementById("resume-backdrop")
  .addEventListener("click", closeResume);
document.addEventListener("keydown", (e) => {
  // Block webview reload shortcuts in release. A stray Ctrl+R / F5 (Ctrl+R is
  // reverse-search in a shell/claude) would otherwise reload the whole webview,
  // which reruns restore() and snaps the active session back to the last-saved
  // one — looking like Mandor "randomly" jumping to a session. A focused terminal
  // consumes Ctrl+R first (xterm sends it to the PTY), so reverse-search still
  // works. Dev keeps reload for the Ctrl+R-reloads-UI workflow.
  if (
    !IS_DEV &&
    (e.key === "F5" ||
      ((e.ctrlKey || e.metaKey) && (e.key === "r" || e.key === "R")))
  ) {
    e.preventDefault();
    return;
  }
  if (isRenameKey(e)) {
    const t = e.target;
    // Both engines take keys through editable elements inside the terminal.
    const typing =
      !t.closest(".terminal-host") &&
      (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
    if (!typing && !document.querySelector(".modal:not([hidden])")) {
      e.preventDefault();
      renameFromKeyboard();
    }
    return;
  }
  if (e.ctrlKey || e.metaKey) {
    const findKey = e.key === "F" || e.key === "f";
    // A chat view has no terminal to pass plain Ctrl+F to.
    if (findKey && (e.shiftKey || sessions.get(activeId)?.kind === "chat")) {
      e.preventDefault();
      openFind();
      return;
    }
    if (e.shiftKey) return; // don't treat other shifted combos below
    if (e.key === ",") {
      e.preventDefault();
      openSettings();
      return;
    }
    if (e.key === "=" || e.key === "+") {
      e.preventDefault();
      changeFontSize(1);
      return;
    }
    if (e.key === "-" || e.key === "_") {
      e.preventDefault();
      changeFontSize(-1);
      return;
    }
  }
  if (e.key !== "Escape") return;
  if (!findBar.hidden) closeFind();
  if (!resumeModal.hidden) closeResume();
  if (!closeModal.hidden) closeCloseModal();
  if (!wakeModal.hidden) closeWakeModal();
  if (!restartModal.hidden) closeRestartModal();
  if (!quitModal.hidden) closeQuitModal();
  if (!pasteModal.hidden) closePasteModal();
  if (!attentionMenu.hidden) attentionMenu.hidden = true;
  editorMenu.hidden = true;
  terminalMenu.hidden = true;
  if (!settingsModal.hidden) closeSettings();
  if (!newModal.hidden) {
    if (!nsCwdMenu.hidden || !nsGroupMenu.hidden) closeNsMenus();
    else closeNewModal();
  }
  closeContextMenu();
});

// --- titlebar window controls + sidebar footer actions ---
document.addEventListener("click", () => {
  closeContextMenu();
  closeNsMenus();
  closeGroupModelMenus();
  setThemeMenu.hidden = true;
  setFontMenu.hidden = true;
  if (!POPOUT) attentionMenu.hidden = true;
  editorMenu.hidden = true;
  terminalMenu.hidden = true;
  closeLaunchSettingMenus();
});
document
  .getElementById("sidebar-settings")
  .addEventListener("click", openSettings);
document
  .getElementById("sidebar-new-group")
  .addEventListener("click", createGroupAndRename);
document
  .getElementById("sidebar-profiles")
  .addEventListener("click", async (e) => {
    e.stopPropagation(); // the document click handler would close the menu at once
    const r = e.currentTarget.getBoundingClientRect();
    await loadProfiles(); // pick up profiles added or renamed in another window
    if (!IS_REMOTE) await loadMachines();
    openContextMenu({ clientX: r.left, clientY: r.top }, "profiles", null);
  });

// A browser tab has no other windows, so it switches profile in place.
function switchRemoteProfile(id) {
  const qs = new URLSearchParams(location.search);
  if (id) qs.set("profile", id);
  else qs.delete("profile");
  const query = qs.toString();
  location.href = location.pathname + (query ? "?" + query : "");
}
// Quit stays one click away without the tray: GNOME shows no tray icon unless
// the AppIndicator extension is installed, and closing only hides to tray.
// Always confirmed — quitting stops every running session.
const quitModal = document.getElementById("quit-modal");
function closeQuitModal() {
  quitModal.hidden = true;
}
document.getElementById("sidebar-quit").addEventListener("click", () => {
  const live = [...sessions.values()].filter((x) => x.live);
  const working = live.filter((x) => x.working).length;
  document.getElementById("quit-msg").textContent = live.length
    ? `${live.length} running session${live.length === 1 ? "" : "s"}${
        working ? ` (${working} still working)` : ""
      } will stop. You can resume them once Mandor is back.`
    : "No sessions are running.";
  quitModal.hidden = false;
  document.getElementById("quit-confirm").focus();
});
document
  .getElementById("quit-cancel")
  .addEventListener("click", closeQuitModal);
document
  .getElementById("quit-backdrop")
  .addEventListener("click", closeQuitModal);
document
  .getElementById("quit-confirm")
  .addEventListener("click", () => invoke("quit_app"));
document.getElementById("quit-restart").addEventListener("click", () => {
  closeQuitModal();
  invoke("restart_app").catch(() => {});
});
if (IS_REMOTE)
  document.getElementById("open-editor-btn").title =
    "Open this session's folder in VS Code in a new tab";
document.getElementById("open-editor-btn").addEventListener("click", () => {
  const s = sessions.get(activeId);
  if (s) openInEditor(s);
});
document.getElementById("open-terminal-btn").addEventListener("click", () => {
  const s = sessions.get(activeId);
  if (s) openInTerminal(s);
});
for (const [kind, { menu }] of Object.entries(launchMenus)) {
  document
    .getElementById(`${kind}-pick-btn`)
    .addEventListener("click", async (e) => {
      e.stopPropagation();
      const wasOpen = !menu.hidden;
      editorMenu.hidden = terminalMenu.hidden = true;
      if (wasOpen) return;
      await buildLaunchMenu(kind);
      menu.hidden = false;
    });
}

const MAX_ICON =
  '<svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true"><rect x="1" y="1" width="8" height="8" rx="1" fill="none"/></svg>';
const RESTORE_ICON =
  '<svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true"><path d="M3 3V1h6v6H7" fill="none"/><rect x="1" y="3" width="6" height="6" rx="1" fill="none"/></svg>';
const winMax = document.getElementById("win-max");

async function syncMaxIcon() {
  if (IS_REMOTE) return; // no OS window to maximize; the server has no is_maximized
  const max = await invoke("is_maximized").catch(() => false);
  winMax.innerHTML = max ? RESTORE_ICON : MAX_ICON;
  winMax.title = max ? "Restore" : "Maximize";
  document.body.classList.toggle("maximized", max); // flatten the window border
  // macOS hides the traffic lights in native full screen, so drop the space
  // the titlebar keeps for them.
  if (document.body.classList.contains("native-frame")) {
    const full = await appWindow.isFullscreen().catch(() => false);
    document.body.classList.toggle("fullscreen", full);
  }
}

document
  .getElementById("win-min")
  .addEventListener("click", () => invoke("minimize_window"));
winMax.addEventListener("click", () =>
  invoke("toggle_maximize").then(syncMaxIcon),
);
document.getElementById("win-close").addEventListener("click", () => {
  // Pop-out / profile window: close just this window (its PTYs keep running in
  // the backend and reconnect when reopened). Main window: hide to tray.
  if (POPOUT || PROFILE_ID) appWindow.close();
  else invoke("hide_to_tray");
});

// Drag / double-click-maximize the titlebar. data-tauri-drag-region doesn't work
// on this Wayland setup, so drive it manually: single mousedown starts a drag,
// a double-click (detail === 2) toggles maximize instead.
document.getElementById("titlebar").addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target.closest("button, .dropdown-menu")) return;
  if (e.detail === 2) invoke("toggle_maximize").then(syncMaxIcon);
  else appWindow.startDragging();
});
appWindow.onResized(() => syncMaxIcon());
syncMaxIcon();
appWindow.onFocusChanged(({ payload }) => {
  appFocused = payload;
  if (payload) checkUpdate();
});

// "Restart to update": with no auto-updater, detect that the on-disk binary was
// replaced (a new .deb installed while running) and offer a restart. Checked on
// focus and on an interval; only in the main window.
const titlebarUpdate = document.getElementById("titlebar-update");
let updateShown = false;
async function checkUpdate() {
  if (POPOUT || updateShown) return;
  try {
    if (await invoke("update_available")) {
      updateShown = true;
      titlebarUpdate.hidden = false;
    }
  } catch {
    /* ignore */
  }
}
const restartModal = document.getElementById("restart-modal");
function closeRestartModal() {
  restartModal.hidden = true;
}
// Always confirmed, like quit: restart stops every running PTY. They come back
// cold/resumable, but active work is interrupted — so call that out.
function requestRestart() {
  const live = [...sessions.values()].filter((x) => x.live);
  const working = live.filter((x) => x.working).length;
  document.getElementById("restart-msg").textContent = live.length
    ? `${live.length} running session${live.length === 1 ? "" : "s"}${
        working
          ? ` (${working} still working — in-progress work is interrupted)`
          : ""
      } will stop. They can be resumed after the restart.`
    : "No sessions are running.";
  restartModal.hidden = false;
  document.getElementById("restart-confirm").focus();
}
if (!POPOUT) {
  document
    .getElementById("titlebar-update-restart")
    .addEventListener("click", requestRestart);
  document
    .getElementById("titlebar-update-dismiss")
    .addEventListener("click", () => (titlebarUpdate.hidden = true));
  document
    .getElementById("restart-cancel")
    .addEventListener("click", closeRestartModal);
  document
    .getElementById("restart-backdrop")
    .addEventListener("click", closeRestartModal);
  document.getElementById("restart-confirm").addEventListener("click", () => {
    closeRestartModal();
    invoke("restart_app").catch(() => {});
  });
  setInterval(checkUpdate, 60000);
}

// Dropping OS files onto the window types their path(s) into the active session,
// or attaches images in a chat session (Tauri intercepts native file drops, so
// HTML5 dnd events don't fire here).
const dropOverlay = document.getElementById("drop-overlay");
appWindow.onDragDropEvent((event) => {
  const p = event.payload;
  if (p.type === "enter" || p.type === "over") {
    dropOverlay.hidden = !activeId && !remoteView; // only with a session to drop into
    return;
  }
  dropOverlay.hidden = true; // drop / leave / cancel
  if (p.type !== "drop" || !Array.isArray(p.paths) || !p.paths.length) return;
  const s = remoteView ?? sessions.get(activeId);
  if (!s) return;
  if (s.kind === "chat") {
    attachDroppedFiles(s, p.paths);
    return;
  }
  (s.machine ? uploadToMachine(s, p.paths) : Promise.resolve(p.paths))
    .then((paths) => {
      if (paths.length) ptyWrite(s, pathsToTerminalText(paths)).catch(() => {});
    })
    .catch(() => {});
});

// A drag cancelled over the window doesn't always deliver a leave event on
// Linux, which left the overlay stuck. The webview gets no pointer events while
// a drag is in progress, so any pointer activity means the drag is over.
for (const type of ["pointermove", "pointerdown"]) {
  document.addEventListener(type, () => {
    if (!dropOverlay.hidden) dropOverlay.hidden = true;
  });
}
// Capture phase, so the Esc doesn't also reach the terminal and interrupt claude.
window.addEventListener(
  "keydown",
  (e) => {
    if (e.key !== "Escape" || dropOverlay.hidden) return;
    dropOverlay.hidden = true;
    e.preventDefault();
    e.stopPropagation();
  },
  true,
);

// Images become attachments, as if pasted; other files (and images that can't
// be read) become file chips, whose paths claude opens.
async function attachDroppedFiles(s, paths) {
  const files = await Promise.all(
    paths.map(async (path) => {
      const type = imageTypeForPath(path);
      if (!type) return path;
      try {
        const data = await invoke("read_image_data", { path });
        const name = path.split(/[\\/]/).pop();
        return new File([b64ToArrayBuffer(data)], name, { type });
      } catch {
        return path;
      }
    }),
  );
  const images = files.filter((f) => typeof f !== "string");
  const rest = files.filter((f) => typeof f === "string");
  if (images.length) s.term?.addImages(images);
  const named =
    s.machine && rest.length ? await uploadToMachine(s, rest) : rest;
  if (named.length) s.term?.addFiles(named);
}

function pathsToTerminalText(paths) {
  return quotePaths(paths) + " ";
}

// Browsers can't hand claude a local path, so a pasted/dropped/picked file is
// uploaded to the host and its path is typed in — the same end result as the
// desktop drop above. Paste (not raw write) so claude's bracketed-paste
// handling sees it, which is what turns an image path into an attachment.
const MAX_UPLOAD_BYTES = 50 * 1024 * 1024;
async function uploadAndInsert(fileList, id = activeId) {
  const files = [...fileList];
  if (!files.length) return;
  if (!id) {
    showToast("Open a session first", true);
    return;
  }
  const paths = [];
  const failures = [];
  for (const [i, file] of files.entries()) {
    if (file.size > MAX_UPLOAD_BYTES) {
      failures.push(`${file.name} is over 50 MB`);
      continue;
    }
    showToast(
      `Uploading ${file.name} (${i + 1}/${files.length})…`,
      false,
      600000,
    );
    try {
      paths.push(await uploadFile(file));
    } catch (e) {
      failures.push(`${file.name}: ${e?.message || e}`);
    }
  }
  if (paths.length) {
    const text = pathsToTerminalText(paths);
    const term = sessions.get(id)?.term;
    if (term?.addFiles) term.addFiles(paths);
    else if (term) term.paste(text);
    else invoke("write_pty", { id, data: text }).catch(() => {});
  }
  if (failures.length) showToast(failures.join("; "), true, 6000);
  else showToast(`Added ${paths.length} file${paths.length > 1 ? "s" : ""}`);
}

// A chat view attaches images itself; everything else uploads as a path.
function uploadOrAttach(fileList) {
  const s = sessions.get(activeId);
  const rest =
    s?.kind === "chat" && s.term ? s.term.addImages(fileList) : [...fileList];
  if (rest.length) uploadAndInsert(rest);
}

// A phone has no way to paste into the terminal: xterm's input is an off-screen
// textarea, so the OS paste callout never appears, and long-press is taken by
// copy-screen. Read the clipboard directly where the browser allows it (secure
// context, permission granted); otherwise paste into a real textarea first.
const pasteModal = document.getElementById("paste-modal");
const pasteText = document.getElementById("paste-text");
function closePasteModal() {
  pasteModal.hidden = true;
}
function pasteIntoActive(text) {
  const s = sessions.get(activeId);
  if (!s?.term || !text) return;
  s.term.paste(text);
  s.term.focus();
}
async function requestPaste() {
  if (!activeId) {
    showToast("Open a session first", true);
    return;
  }
  try {
    const text = await navigator.clipboard.readText();
    if (text) return pasteIntoActive(text);
  } catch {}
  pasteText.value = "";
  pasteModal.hidden = false;
  pasteText.focus();
}
document.getElementById("paste-confirm").addEventListener("click", () => {
  closePasteModal();
  pasteIntoActive(pasteText.value);
});
document
  .getElementById("paste-cancel")
  .addEventListener("click", closePasteModal);
document
  .getElementById("paste-backdrop")
  .addEventListener("click", closePasteModal);

// Phone keyboards have no Esc, Tab, arrows or Ctrl, which claude's prompts and
// menus depend on, so a touch browser gets a row of those keys.
const KEYBAR_BYTES = {
  esc: "\x1b",
  tab: "\t",
  btab: "\x1b[Z",
  ctrlc: "\x03",
  newline: "\n", // what Shift+Enter injects, see attachTerminal's keyHandler
};
const KEYBAR_ARROWS = { up: "A", down: "B", right: "C", left: "D" };
function keybarSend(key) {
  if (key === "paste") return requestPaste();
  const s = sessions.get(activeId);
  if (!s?.live || !s.term) return;
  if (s.kind === "chat") {
    if (key === "esc" || key === "ctrlc") s.term.hooks.interrupt();
    else if (key === "newline") s.term.paste("\n");
    return;
  }
  const data =
    key in KEYBAR_ARROWS
      ? (s.term.modes?.applicationCursorKeysMode ? "\x1bO" : "\x1b[") +
        KEYBAR_ARROWS[key]
      : KEYBAR_BYTES[key];
  s.lastActivityMs = Date.now();
  invoke("write_pty", { id: s.id, data }).catch(() => {});
}

// Push notifications for a remote browser (see push.rs and sw.js). iOS only
// offers push to a page added to the Home Screen, and every browser needs
// HTTPS, so the row explains whichever of those is missing.
const pushRow = document.getElementById("set-push-row");
const pushHint = document.getElementById("set-push-hint");
const pushBtn = document.getElementById("set-push-btn");
// Registered with the page's own query string, so a notification tap can
// reopen the same URL (token included) when no Mandor window is open.
const swReady =
  IS_REMOTE && "serviceWorker" in navigator
    ? navigator.serviceWorker
        .register("sw.js" + location.search)
        .catch(() => null)
    : Promise.resolve(null);
let pushSub = null;

function base64UrlToBytes(s) {
  const b64 = s.replace(/-/g, "+").replace(/_/g, "/");
  const bin = atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

async function refreshPushRow() {
  pushRow.hidden = false;
  const reg = await swReady;
  const standalone =
    matchMedia("(display-mode: standalone)").matches || navigator.standalone;
  const isIos =
    /iPhone|iPad|iPod/.test(navigator.userAgent) ||
    (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
  let canEnable = !!reg && "PushManager" in window;
  let hint =
    "Notify this device when a session finishes or needs you and the desktop app isn't in front.";
  if (!window.isSecureContext) {
    canEnable = false;
    hint = "Needs HTTPS: open Mandor through its https:// address.";
  } else if (isIos && !standalone) {
    canEnable = false;
    hint =
      "On iPhone and iPad, first use Share → Add to Home Screen, then turn this on in the home-screen app.";
  } else if (!canEnable) {
    hint = "This browser doesn't support push notifications.";
  } else if (Notification.permission === "denied") {
    canEnable = false;
    hint = "Notifications are blocked for this site in the browser's settings.";
  }
  pushSub = canEnable ? await reg.pushManager.getSubscription() : null;
  if (pushSub) {
    hint = "On for this device.";
    // Idempotent; re-registers a device the server has forgotten.
    invoke("push_subscribe", { subscription: pushSub.toJSON() }).catch(
      () => {},
    );
  }
  pushHint.textContent = hint;
  pushBtn.hidden = !canEnable;
  pushBtn.textContent = pushSub ? "Turn off" : "Turn on";
}

async function togglePush() {
  pushBtn.disabled = true;
  try {
    if (pushSub) {
      await invoke("push_unsubscribe", { endpoint: pushSub.endpoint });
      await pushSub.unsubscribe();
    } else {
      // First await in the tap handler: Safari only prompts from a user gesture.
      if ((await Notification.requestPermission()) !== "granted")
        throw new Error("notification permission wasn't granted");
      const reg = await swReady;
      const key = await invoke("push_public_key");
      const sub = await reg.pushManager.subscribe({
        userVisibleOnly: true,
        applicationServerKey: base64UrlToBytes(key),
      });
      await invoke("push_subscribe", { subscription: sub.toJSON() });
      showToast("Push notifications on");
    }
  } catch (e) {
    showToast(`Push notifications: ${e?.message || e}`, true, 6000);
  }
  pushBtn.disabled = false;
  refreshPushRow();
}

function openSessionFromPush(id) {
  if (id && sessions.has(id)) setActive(id);
}

if (IS_REMOTE) {
  refreshPushRow();
  pushBtn.addEventListener("click", togglePush);
  navigator.serviceWorker?.addEventListener("message", (e) => {
    if (e.data?.type === "open-session") openSessionFromPush(e.data.id);
  });

  const keybar = document.getElementById("keybar");
  keybar.hidden = !matchMedia("(pointer: coarse)").matches;
  // Keep focus where it is, so a tap neither opens nor dismisses the keyboard.
  keybar.addEventListener("mousedown", (e) => e.preventDefault());
  keybar.addEventListener("click", (e) => {
    const key = e.target.closest("button")?.dataset.key;
    if (key) keybarSend(key);
  });

  // iOS keeps the layout viewport (and dvh) full height under the on-screen
  // keyboard; size the window to the visible part so the key bar and input line
  // sit above it. Skipped while pinch-zoomed, where the visible part is smaller
  // on purpose.
  // iOS ignores user-scalable=no in the viewport meta; this blocks pinch.
  document.addEventListener("gesturestart", (e) => e.preventDefault());

  const vv = window.visualViewport;
  if (vv) {
    const syncHeight = () => {
      if (vv.scale > 1.01) return;
      document.documentElement.style.setProperty("--vvh", `${vv.height}px`);
      window.scrollTo(0, 0);
    };
    vv.addEventListener("resize", syncHeight);
    syncHeight();
  }

  const syncKeyboard = () => {
    const el = document.activeElement;
    const typing =
      el?.matches("input:not([type=checkbox]):not([type=radio]), textarea") ||
      el?.isContentEditable;
    document.documentElement.classList.toggle("keyboard-open", !!typing);
  };
  document.addEventListener("focusin", syncKeyboard);
  document.addEventListener("focusout", () => setTimeout(syncKeyboard));

  const uploadBtn = document.getElementById("upload-btn");
  const uploadInput = document.getElementById("upload-input");
  uploadBtn.hidden = false;
  uploadBtn.addEventListener("click", () => uploadInput.click());
  uploadInput.addEventListener("change", () => {
    uploadOrAttach(uploadInput.files);
    uploadInput.value = "";
  });

  // Capture phase so we run before xterm's own paste handler, which would
  // otherwise swallow a file paste as an empty text paste.
  termsEl.addEventListener(
    "paste",
    (e) => {
      if (!e.clipboardData?.files.length) return;
      e.preventDefault();
      e.stopPropagation();
      uploadOrAttach(e.clipboardData.files);
    },
    true,
  );

  const hasFiles = (e) => e.dataTransfer?.types.includes("Files");
  document.addEventListener("dragover", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dropOverlay.hidden = !activeId;
  });
  document.addEventListener("dragleave", (e) => {
    if (!e.relatedTarget) dropOverlay.hidden = true;
  });
  document.addEventListener("drop", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dropOverlay.hidden = true;
    uploadOrAttach(e.dataTransfer.files);
  });
}

document
  .getElementById("new-session")
  .addEventListener("click", () => openNewSession());
document.getElementById("resume-session").addEventListener("click", openResume);

function updateFilterButtons() {
  for (const b of document.querySelectorAll("#session-filter .filter-btn"))
    b.classList.toggle("active", b.dataset.filter === sessionFilter);
}
function setSessionFilter(f) {
  sessionFilter = f;
  updateFilterButtons();
  renderSessionList();
  refreshRecent();
  persist();
}
for (const b of document.querySelectorAll("#session-filter .filter-btn"))
  b.addEventListener("click", () => setSessionFilter(b.dataset.filter));

const sessionSearchInput = document.getElementById("session-search");
const sessionSearchClear = document.getElementById("session-search-clear");
sessionSearchInput.addEventListener("input", () => {
  sessionSearch = sessionSearchInput.value;
  sessionSearchClear.hidden = !sessionSearch;
  renderSessionList();
});
sessionSearchInput.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && sessionSearch) {
    e.stopPropagation(); // don't also fall through to the global Escape handler
    sessionSearchInput.value = "";
    sessionSearchInput.dispatchEvent(new Event("input"));
  }
});
sessionSearchClear.addEventListener("click", () => {
  sessionSearchInput.value = "";
  sessionSearchInput.focus();
  sessionSearchInput.dispatchEvent(new Event("input"));
});
let IS_DEV = false;
invoke("is_dev").then((dev) => {
  IS_DEV = !!dev;
  document.body.classList.toggle("dev", IS_DEV);
});

// --- close-session confirmation ---
const closeModal = document.getElementById("close-modal");
const closeMsg = document.getElementById("close-msg");
const closeWorktree = document.getElementById("close-worktree");
const closeWorktreeBox = document.getElementById("close-worktree-box");
const closeWorktreeText = document.getElementById("close-worktree-text");
let pendingCloseId = null;
let pendingCloseWorktree = null;
let pendingCloseRemote = null;
let closeRequestSeq = 0;

async function requestClose(id) {
  const s = sessions.get(id);
  if (!s) return;
  const seq = ++closeRequestSeq;
  const wt = await invoke("session_worktree", {
    id,
    profileId: PROFILE_ID,
  }).catch(() => null);
  if (seq !== closeRequestSeq || sessions.get(id) !== s) return;
  if (!s.live && !wt) {
    closeSession(id); // nothing running and nothing to offer: no need to confirm
    return;
  }
  pendingCloseId = id;
  pendingCloseWorktree = wt;
  closeWorktree.hidden = !wt;
  if (wt) {
    // Unticked by default; git refuses to remove a worktree with changes.
    closeWorktreeBox.checked = false;
    closeWorktreeBox.disabled = wt.dirty;
    closeWorktreeText.textContent = wt.dirty
      ? `Can't remove its worktree: ${wt.path} has uncommitted changes.`
      : `Also remove its worktree, ${wt.path}` +
        (wt.branch ? ` (branch ${wt.branch} is kept)` : "");
  }
  if (!s.live) {
    closeMsg.textContent = `“${s.name}” isn’t running.`;
  } else if (s.incognito) {
    closeMsg.textContent = `“${s.name}” is an incognito session. Closing it stops claude and permanently discards the conversation — it isn’t saved anywhere and can’t be resumed.`;
  } else {
    closeMsg.textContent = `“${s.name}” — its claude process will be stopped.`;
  }
  closeMsg.classList.toggle("close-warn", s.live && !!s.incognito);
  closeModal.hidden = false;
}

// Always confirmed: it's on another machine, so nobody here may be watching it.
function requestRemoteClose(info) {
  closeCloseModal();
  pendingCloseRemote = info;
  closeWorktree.hidden = true;
  closeMsg.textContent = info.live
    ? `“${info.name}” on ${info.place}: its claude process will be stopped.`
    : `“${info.name}” on ${info.place} isn’t running.`;
  closeMsg.classList.remove("close-warn");
  closeModal.hidden = false;
}

function closeCloseModal() {
  closeModal.hidden = true;
  pendingCloseId = null;
  pendingCloseWorktree = null;
  pendingCloseRemote = null;
}

// Confirm before resuming a suspended session — resuming re-spawns claude (the
// memory the suspend reclaimed), so make it a deliberate choice rather than a
// stray click.
const wakeModal = document.getElementById("wake-modal");
const wakeMsg = document.getElementById("wake-msg");
let pendingWakeId = null;
let pendingWakeAction = null; // what to run on confirm (default: focus the session)

function requestWake(id, onConfirm) {
  const s = sessions.get(id);
  if (!s) return;
  pendingWakeId = id;
  confirmWake(s.name, onConfirm || (() => setActive(id)));
}

function confirmWake(name, action) {
  pendingWakeAction = action;
  wakeMsg.textContent = `“${name}” was suspended to free memory. Resuming starts claude again and replays the conversation.`;
  wakeModal.hidden = false;
}

function closeWakeModal() {
  wakeModal.hidden = true;
  pendingWakeId = null;
  pendingWakeAction = null;
}

document
  .getElementById("wake-cancel")
  .addEventListener("click", closeWakeModal);
document
  .getElementById("wake-backdrop")
  .addEventListener("click", closeWakeModal);
document.getElementById("wake-confirm").addEventListener("click", () => {
  const act = pendingWakeAction;
  closeWakeModal();
  if (act) act(); // resumes the cold session (focus it, or add it to the split)
});

document
  .getElementById("close-cancel")
  .addEventListener("click", closeCloseModal);
document
  .getElementById("close-backdrop")
  .addEventListener("click", closeCloseModal);
document.getElementById("close-confirm").addEventListener("click", async () => {
  const id = pendingCloseId;
  const wt = closeWorktreeBox.checked ? pendingCloseWorktree : null;
  const remote = pendingCloseRemote;
  closeCloseModal();
  if (remote) {
    if (isRemoteShown(remote)) {
      hideRemote();
      renderView();
      updateTitle();
    }
    remoteAction(remote, "session_close");
    return;
  }
  if (!id) return;
  await closeSession(id);
  if (wt)
    invoke("remove_worktree", { path: wt.path })
      .then(() => showToast(`Removed worktree ${wt.path}`))
      .catch((e) => showToast(`Worktree not removed: ${e.message || e}`, true));
});

// --- sidebar collapse ---
// On a narrow screen the sidebar and the session are separate full-screen
// views; the saved desktop collapse state is left alone. Opening a session from
// the list adds a history entry, so the phone's back gesture returns to it.
const narrowQuery = matchMedia("(max-width: 700px)");
function showMobileList(show) {
  const body = document.body;
  if (show === body.classList.contains("mobile-list")) return;
  if (!show && narrowQuery.matches) history.pushState({ mandorSession: 1 }, "");
  body.classList.toggle("mobile-list", show);
}
function backToMobileList() {
  if (history.state?.mandorSession) history.back();
  else showMobileList(true);
}
addEventListener("popstate", () => {
  if (narrowQuery.matches) showMobileList(true);
});

function applySidebarCollapsed() {
  document.body.classList.toggle("sidebar-collapsed", sidebarCollapsed);
  const btn = document.getElementById("sidebar-toggle");
  if (narrowQuery.matches) {
    btn.textContent = "‹";
    btn.title = "Sessions";
  } else {
    btn.textContent = sidebarCollapsed ? "»" : "«";
    btn.title = sidebarCollapsed ? "Show sidebar" : "Hide sidebar";
  }
  const s = sessions.get(activeId);
  if (s && s.fit) s.fit.fit();
}

document.getElementById("sidebar-toggle").addEventListener("click", () => {
  if (narrowQuery.matches) {
    backToMobileList();
    return;
  }
  sidebarCollapsed = !sidebarCollapsed;
  applySidebarCollapsed();
  persist();
});
narrowQuery.addEventListener("change", applySidebarCollapsed);
document
  .getElementById("mobile-list-back")
  .addEventListener("click", () => showMobileList(false));

// --- window resize grips (native decorations are off) ---
for (const grip of document.querySelectorAll(".resizer")) {
  grip.addEventListener("mousedown", (e) => {
    e.preventDefault();
    appWindow.startResizeDragging(grip.dataset.dir);
  });
}

// --- settings ---
const settingsModal = document.getElementById("settings-modal");
const setDefcwdPath = document.getElementById("set-defcwd");
const setThemeMenu = document.getElementById("set-theme-menu");
const setThemeLabel = document.getElementById("set-theme-label");
const setFontMenu = document.getElementById("set-font-menu");
const setFontLabel = document.getElementById("set-font-label");

let fontListCache = null;

// Terminal font picker: a search box over the installed monospace families
// (JetBrains Mono first), each item previewed in its own font.
async function buildFontMenu() {
  setFontMenu.replaceChildren();
  if (!fontListCache) {
    try {
      fontListCache = await invoke("list_fonts");
    } catch {
      fontListCache = [];
    }
  }
  const families = [
    "JetBrains Mono",
    ...fontListCache.filter((f) => f && f !== "JetBrains Mono"),
  ];

  const filter = document.createElement("input");
  filter.className = "ns-input ns-menu-filter";
  filter.type = "text";
  filter.placeholder = "Search fonts…";
  filter.spellcheck = false;
  filter.addEventListener("click", (e) => e.stopPropagation()); // don't close the menu
  const list = document.createElement("div");
  list.className = "ns-menu-list";

  const renderItems = () => {
    list.replaceChildren();
    const q = filter.value.trim().toLowerCase();
    const shown = q
      ? families.filter((f) => f.toLowerCase().includes(q))
      : families;
    for (const fam of shown) {
      const b = document.createElement("button");
      b.type = "button";
      b.className =
        "ns-menu-item" + (settings.terminalFont === fam ? " current" : "");
      b.textContent = fam;
      b.style.fontFamily = `"${fam}", ui-monospace, monospace`;
      b.addEventListener("click", () => {
        settings.terminalFont = fam;
        setFontLabel.textContent = fam;
        applyTerminalFont();
        persist();
        setFontMenu.hidden = true;
      });
      list.appendChild(b);
    }
    if (!shown.length) {
      const empty = document.createElement("div");
      empty.className = "ns-menu-empty";
      empty.textContent = "No matching fonts";
      list.appendChild(empty);
    }
  };

  filter.addEventListener("input", renderItems);
  setFontMenu.append(filter, list);
  renderItems();
  filter.focus();
}

function themeLabel(value) {
  return (getTheme(value) || BUILTIN_THEMES.frappe).label;
}

// A compact preview strip: background, six ANSI accents, foreground.
function swatchStrip(theme) {
  const strip = document.createElement("span");
  strip.className = "theme-swatches";
  const t = theme.term;
  for (const col of [
    t.background,
    t.ansi[1],
    t.ansi[2],
    t.ansi[3],
    t.ansi[4],
    t.ansi[5],
    t.ansi[6],
    t.foreground,
  ]) {
    const sw = document.createElement("i");
    sw.style.background = col;
    strip.appendChild(sw);
  }
  return strip;
}

function buildThemeMenu() {
  setThemeMenu.replaceChildren();
  for (const [key, theme] of themeEntries()) {
    const b = document.createElement("button");
    b.type = "button";
    b.className =
      "ns-menu-item theme-item" + (settings.theme === key ? " current" : "");
    const name = document.createElement("span");
    name.className = "theme-name";
    name.textContent = theme.label;
    b.append(name, swatchStrip(theme));
    b.addEventListener("click", () => {
      settings.theme = key;
      setThemeLabel.textContent = theme.label;
      applyTheme();
      persist();
      setThemeMenu.hidden = true;
    });
    setThemeMenu.appendChild(b);
  }
}

function applyTheme() {
  const theme = getTheme(settings.theme) || BUILTIN_THEMES.frappe;
  const c = chromeFor(theme);
  const root = document.documentElement;
  root.style.setProperty("--bg", c.bg);
  root.style.setProperty("--bg-alt", c.bgAlt);
  root.style.setProperty("--border", c.border);
  root.style.setProperty("--fg", c.fg);
  root.style.setProperty("--fg-dim", c.fgDim);
  root.style.setProperty("--accent", c.accent);
  root.style.setProperty("--accent-bg", c.accentBg);
  root.style.setProperty("--red", c.red);
  root.style.setProperty("--titlebar", c.titlebar);
  root.dataset.mode = isDarkColor(c.bg) ? "dark" : "light";
  const xt = xtermTheme(theme.term);
  for (const s of sessions.values()) if (s.term) s.term.options.theme = xt;
}

// --- custom themes (paste a Ghostty palette) ---
function renderCustomThemes() {
  const box = document.getElementById("set-custom-themes");
  if (!box) return;
  box.replaceChildren();
  const list = settings.customThemes || [];
  if (!list.length) {
    const empty = document.createElement("div");
    empty.className = "set-hint";
    empty.textContent = "None yet.";
    box.appendChild(empty);
    return;
  }
  for (const t of list) {
    const row = document.createElement("div");
    row.className = "set-theme-row";
    const name = document.createElement("span");
    name.className = "set-theme-row-name";
    name.textContent = t.label;
    const del = document.createElement("button");
    del.type = "button";
    del.className = "set-theme-del";
    del.textContent = "✕";
    del.title = "Delete theme";
    del.addEventListener("click", () => deleteCustomTheme(t.id));
    row.append(swatchStrip(t), name, del);
    box.appendChild(row);
  }
}

function deleteCustomTheme(id) {
  settings.customThemes = (settings.customThemes || []).filter(
    (t) => t.id !== id,
  );
  if (settings.theme === id) {
    settings.theme = "frappe";
    setThemeLabel.textContent = themeLabel(settings.theme);
    applyTheme();
  }
  persist();
  renderCustomThemes();
}

function clearThemeForm() {
  document.getElementById("set-theme-name").value = "";
  document.getElementById("set-theme-paste").value = "";
  const err = document.getElementById("set-theme-err");
  err.hidden = true;
  err.textContent = "";
}

function saveCustomTheme() {
  const err = document.getElementById("set-theme-err");
  const parsed = parseGhosttyTheme(
    document.getElementById("set-theme-paste").value,
  );
  if (!parsed) {
    err.textContent =
      "Couldn't parse — need palette 0–15, background, and foreground.";
    err.hidden = false;
    return;
  }
  const label =
    document.getElementById("set-theme-name").value.trim() || "Custom theme";
  const id = "custom-" + newId();
  settings.customThemes = settings.customThemes || [];
  settings.customThemes.push({ id, label, term: parsed.term });
  settings.theme = id; // select the new theme right away
  setThemeLabel.textContent = label;
  applyTheme();
  persist();
  renderCustomThemes();
  document.getElementById("set-theme-form").hidden = true;
  clearThemeForm();
}

function applySettings() {
  applyTheme();
  applyTerminalFontSize();
  applyTerminalFont();
  loadBellSound();
  invoke("set_claude_path", { path: settings.claudePath || null }).catch(
    () => {},
  );
}

function applyTerminalFontSize() {
  const px = fontSizePx();
  document.documentElement.style.setProperty("--chat-font-size", `${px}px`);
  for (const s of sessions.values()) {
    if (!s.term) continue;
    s.term.options.fontSize = px;
    if (s.el && s.el.style.display !== "none") s.fit.fit();
  }
}

function applyTerminalFont() {
  const stack = terminalFontStack();
  for (const s of sessions.values()) {
    if (!s.term) continue;
    s.term.options.fontFamily = stack;
    s.el?.classList.toggle("ligatures", ligaturesOn());
    // Match the ligature joiner to the setting (register/deregister once).
    if (ligaturesOn() && s.ligatureJoinerId == null) {
      s.ligatureJoinerId = s.term.registerCharacterJoiner(ligatureJoiner);
    } else if (!ligaturesOn() && s.ligatureJoinerId != null) {
      s.term.deregisterCharacterJoiner(s.ligatureJoinerId);
      s.ligatureJoinerId = null;
    }
    if (s.el && s.el.style.display !== "none") s.fit.fit();
  }
}

// Ctrl/Cmd +/- : bump the terminal font size (clamped), live + persisted.
const fontHud = document.getElementById("font-hud");
let fontHudTimer = null;
function showFontHud(size) {
  fontHud.textContent = `${size}pt`;
  fontHud.hidden = false;
  clearTimeout(fontHudTimer);
  fontHudTimer = setTimeout(() => {
    fontHud.hidden = true;
  }, 1000);
}

function changeFontSize(delta) {
  const cur = settings.terminalFontSize || 11;
  const next = clampFontPt(cur + delta);
  if (next === cur) return;
  settings.terminalFontSize = next;
  applyTerminalFontSize();
  const fs = document.getElementById("set-fontsize");
  if (fs) fs.value = next;
  showFontHud(next);
  persist();
}

function setDefCwdLabelText() {
  setDefcwdPath.textContent = settings.defaultCwd || "— none —";
  setDefcwdPath.title = settings.defaultCwd || "";
}

function setBellFileLabel() {
  const el = document.getElementById("set-bell-file");
  el.textContent = settings.bellSoundFile
    ? baseName(settings.bellSoundFile)
    : "Default sound";
  el.title = settings.bellSoundFile || "";
}

function showSettingsSection(section) {
  for (const tab of settingsModal.querySelectorAll(".settings-tab")) {
    const on = tab.dataset.section === section;
    tab.classList.toggle("active", on);
    if (on)
      document.getElementById("settings-heading").textContent =
        tab.textContent.trim();
  }
  for (const sec of settingsModal.querySelectorAll(".settings-section"))
    sec.hidden = sec.dataset.section !== section;
  settingsModal.querySelector(".settings-body").scrollTop = 0;
}

// A row marked data-depends="<checkbox id>" only matters while that switch is
// on: dim it and disable its controls otherwise.
function syncSettingDeps() {
  for (const row of settingsModal.querySelectorAll("[data-depends]")) {
    const off = !document.getElementById(row.dataset.depends)?.checked;
    row.classList.toggle("is-off", off);
    for (const c of row.querySelectorAll("input, button")) c.disabled = off;
  }
}
settingsModal.addEventListener("change", syncSettingDeps);

// Ghost button used in the settings group manager.
function ghostBtn(label, onClick) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "set-ghost";
  b.textContent = label;
  b.addEventListener("click", onClick);
  return b;
}

// Only one per-group model dropdown (see renderSettingsGroups) is open at a
// time — mirrors the existing "one menu open" convention used for the app
// menu / context menus / New Session dropdowns.
let openGroupModelMenu = null;
function closeGroupModelMenus() {
  if (openGroupModelMenu) openGroupModelMenu.hidden = true;
  openGroupModelMenu = null;
}

function renderSettingsGroups() {
  const box = document.getElementById("set-groups");
  box.replaceChildren();
  if (!groups.length) {
    box.appendChild(
      Object.assign(document.createElement("div"), {
        className: "set-hint",
        textContent: "No groups yet.",
      }),
    );
    return;
  }
  for (const g of groups) {
    const row = document.createElement("div");
    row.className = "set-group-row set-group-card";
    const name = document.createElement("input");
    name.className = "set-group-name-input";
    name.value = g.name;
    name.spellcheck = false;
    name.addEventListener("change", () => {
      const v = name.value.trim();
      if (v) {
        g.name = v;
        persist();
        renderSessionList();
      } else {
        name.value = g.name;
      }
    });
    const prefix = document.createElement("input");
    prefix.className = "set-group-prefix-input";
    prefix.value = g.namePrefix || "";
    prefix.spellcheck = false;
    prefix.placeholder = "prefix";
    prefix.title = "Pinned in front of new session names created in this group";
    prefix.addEventListener("change", () => {
      g.namePrefix = prefix.value;
      persist();
    });
    const dir = Object.assign(document.createElement("span"), {
      className: "set-group-dir",
      textContent: g.dir || "— no folder —",
      title: g.dir || "",
    });
    // A custom dropdown (not a native <select>) — WebKit renders a <select>'s
    // open option list with native GTK popup styling that CSS can't reach, so
    // it always looks broken against a dark theme. This reuses the same
    // .ns-menu component the New Session modal's own model picker already
    // uses, so it's guaranteed theme-consistent.
    const modelWrap = document.createElement("div");
    modelWrap.className = "ns-dropdown set-group-model";
    const modelBtn = document.createElement("button");
    modelBtn.type = "button";
    modelBtn.className = "set-ghost set-group-model-btn";
    modelBtn.title = "Default model for new sessions in this group";
    const modelMenu = document.createElement("div");
    modelMenu.className = "ns-menu";
    modelMenu.hidden = true;
    // Both an unconfigured group (model == null) and one explicitly set to
    // "Default" show the same label — they only differ in whether they still
    // track the global default model as it changes; see openNewSession's ??
    // chain for the actual precedence.
    modelBtn.textContent = modelLabelFor(g.model) + " ▾";
    for (const o of MODEL_OPTIONS) {
      const item = document.createElement("button");
      item.type = "button";
      item.className =
        "ns-menu-item" + ((g.model ?? "") === o.value ? " current" : "");
      item.textContent = o.label;
      item.addEventListener("click", (e) => {
        e.stopPropagation();
        g.model = o.value;
        persist();
        closeGroupModelMenus();
        renderSettingsGroups();
      });
      modelMenu.appendChild(item);
    }
    modelBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const opening = modelMenu.hidden;
      closeGroupModelMenus();
      modelMenu.hidden = !opening;
      if (!modelMenu.hidden) openGroupModelMenu = modelMenu;
    });
    modelWrap.append(modelBtn, modelMenu);
    const worktree = document.createElement("label");
    worktree.className = "set-group-worktree";
    worktree.title =
      'Check "Create a git worktree" by default for new sessions in this group';
    const worktreeBox = document.createElement("input");
    worktreeBox.type = "checkbox";
    worktreeBox.checked = !!g.worktree;
    worktreeBox.addEventListener("change", () => {
      g.worktree = worktreeBox.checked;
      persist();
    });
    worktree.append(worktreeBox, "Worktree");
    const settingsLine = document.createElement("div");
    settingsLine.className = "set-group-line";
    settingsLine.append(
      name,
      prefix,
      modelWrap,
      worktree,
      ghostBtn("Delete", () => {
        deleteGroup(g.id);
        renderSettingsGroups();
      }),
    );
    const folderLine = document.createElement("div");
    folderLine.className = "set-group-line";
    folderLine.append(
      dir,
      ghostBtn(g.dir ? "Change" : "Set folder", async () => {
        await setGroupDir(g);
        renderSettingsGroups();
      }),
    );
    if (g.dir) {
      folderLine.append(
        ghostBtn("Clear", () => {
          g.dir = null;
          persist();
          renderSessionList();
          renderSettingsGroups();
        }),
      );
    }
    row.append(settingsLine, folderLine);
    box.appendChild(row);
  }
}

function renderSettingsProfiles() {
  const box = document.getElementById("set-profiles");
  box.replaceChildren();
  if (!profiles.length) {
    box.appendChild(
      Object.assign(document.createElement("div"), {
        className: "set-hint",
        textContent: "No profiles yet.",
      }),
    );
    return;
  }
  for (const p of profiles) {
    const row = document.createElement("div");
    row.className = "set-group-row";
    const name = document.createElement("input");
    name.className = "set-group-name-input";
    name.value = p.name;
    name.spellcheck = false;
    name.addEventListener("change", () => {
      const v = name.value.trim();
      if (v) {
        p.name = v;
        saveProfiles();
      } else {
        name.value = p.name;
      }
    });
    row.append(
      name,
      ghostBtn("Open window", () =>
        invoke("open_profile_window", { id: p.id, name: p.name }).catch(
          () => {},
        ),
      ),
    );
    // Delete is destructive (removes the profile's login + all its history), so
    // require a second click to confirm.
    let armed = false;
    const del = ghostBtn("Delete", () => {
      if (!armed) {
        armed = true;
        del.textContent = "Delete — sure?";
        setTimeout(() => {
          armed = false;
          del.textContent = "Delete";
        }, 3000);
        return;
      }
      deleteProfile(p.id);
      renderSettingsProfiles();
    });
    row.append(del);
    box.appendChild(row);
  }
}

// --- machines: other Mandor instances, each opened in its own window ---
// The backend keeps their tokens; this window only ever sees `hasToken`.
let machines = [];
let editingMachine = null;

async function loadMachines() {
  try {
    machines = await invoke("machines_list");
  } catch {
    machines = [];
  }
}

function openMachineWindow(m) {
  invoke("open_machine_window", { id: m.id }).catch((e) => alert(String(e)));
}

if (!IS_REMOTE && !POPOUT && PROFILE_ID === null) {
  machineSections = new MachineSections({
    invoke,
    open: openRemote,
    menu: remoteSessionMenu,
    headerMenu: (e, target) => openContextMenu(e, "machine-header", target),
    act: remoteRowAction,
    changed: () => {
      renderSessionList();
      updateAttentionIndicator(); // a section's prompts count too
    },
    storage: localStorage,
  });
  listen("machine-link", ({ payload }) => machineSections.onLink(payload));
  listen("machine-event", ({ payload }) => {
    machineSections.onEvent(payload);
    onRemoteEvent(payload);
  });
  // This computer's other profiles: their events reach every window.
  for (const event of [
    "store-update",
    "session-started",
    "session-status",
    "chat-event",
    "chat-exit",
    "pty-output",
    "pty-exit",
  ])
    listen(event, ({ payload }) => {
      machineSections.onEvent({ machine: LOCAL, event, payload });
      if (remoteView && !remoteView.machine)
        onRemoteEvent({ machine: null, event, payload });
    });
}

async function loadMachineSettings() {
  if (IS_REMOTE) return;
  invoke("app_info")
    .then((info) => {
      document.getElementById("set-machines-self").textContent = info.host;
    })
    .catch(() => {});
  closeMachineForm();
  await loadMachines();
  machineSections?.setMachines(machines);
  renderSettingsMachines();
}

function renderSettingsMachines() {
  const box = document.getElementById("set-machines");
  box.replaceChildren();
  if (!machines.length) {
    box.append(
      Object.assign(document.createElement("div"), {
        className: "set-hint",
        textContent: "No machines yet.",
      }),
    );
    return;
  }
  for (const m of machines) {
    const row = document.createElement("div");
    row.className = "set-group-row";
    const text = document.createElement("span");
    text.className = "set-row-text";
    const name = Object.assign(document.createElement("span"), {
      className: "set-label",
      textContent: m.name,
    });
    const status = Object.assign(document.createElement("span"), {
      className: "set-hint",
      textContent: m.url + (m.hasToken ? "" : " (no token)"),
    });
    text.append(name, status);
    const check = ghostBtn("Check", async () => {
      status.textContent = "Checking…";
      try {
        const info = await invoke("machine_check", { id: m.id });
        status.textContent = `Reachable: ${info.host}, Mandor ${info.version}`;
      } catch (e) {
        status.textContent = String(e);
      }
    });
    let armed = false;
    const del = ghostBtn("Remove", async () => {
      if (!armed) {
        armed = true;
        del.textContent = "Remove, sure?";
        setTimeout(() => {
          armed = false;
          del.textContent = "Remove";
        }, 3000);
        return;
      }
      await invoke("machine_delete", { id: m.id }).catch(() => {});
      loadMachineSettings();
    });
    row.append(
      text,
      ghostBtn("Open window", () => openMachineWindow(m)),
      check,
      ghostBtn("Edit", () => openMachineForm(m)),
      del,
    );
    box.append(row);
  }
}

function openMachineForm(m) {
  editingMachine = m || null;
  document.getElementById("set-machine-name").value = m?.name || "";
  document.getElementById("set-machine-url").value = m?.url || "";
  const token = document.getElementById("set-machine-token");
  token.value = "";
  token.placeholder = m?.hasToken
    ? "Access token (leave blank to keep the saved one)"
    : "Access token";
  document.getElementById("set-machine-err").hidden = true;
  document.getElementById("set-machine-form").hidden = false;
  document.getElementById("set-machine-name").focus();
}

function closeMachineForm() {
  editingMachine = null;
  document.getElementById("set-machine-token").value = "";
  document.getElementById("set-machine-form").hidden = true;
}

async function saveMachineForm() {
  const err = document.getElementById("set-machine-err");
  const save = document.getElementById("set-machine-save");
  const label = save.textContent;
  save.disabled = true;
  save.textContent = "Checking…";
  err.hidden = true;
  try {
    await invoke("machine_save", {
      machine: {
        id: editingMachine?.id ?? null,
        name: document.getElementById("set-machine-name").value,
        url: document.getElementById("set-machine-url").value,
        token: document.getElementById("set-machine-token").value || null,
      },
    });
  } catch (e) {
    err.textContent = String(e);
    err.hidden = false;
    return;
  } finally {
    save.disabled = false;
    save.textContent = label;
  }
  loadMachineSettings();
}

document
  .getElementById("set-add-machine")
  .addEventListener("click", () => openMachineForm(null));
document
  .getElementById("set-machine-cancel")
  .addEventListener("click", closeMachineForm);
document
  .getElementById("set-machine-save")
  .addEventListener("click", saveMachineForm);

function deleteProfile(id) {
  profiles = profiles.filter((p) => p.id !== id);
  saveProfiles();
  invoke("delete_profile", { id }).catch(() => {}); // remove the on-disk config dir
  try {
    localStorage.removeItem(STORE_KEY_BASE + "." + id); // its per-profile session list
  } catch {}
}

function clearProfileForm() {
  document.getElementById("set-profile-name").value = "";
  document.getElementById("set-profile-copylogin").checked = false;
  const err = document.getElementById("set-profile-err");
  err.hidden = true;
  err.textContent = "";
}

async function createProfileFromForm() {
  const nameEl = document.getElementById("set-profile-name");
  const errEl = document.getElementById("set-profile-err");
  const name = nameEl.value.trim();
  if (!name) {
    errEl.textContent = "Give the profile a name.";
    errEl.hidden = false;
    nameEl.focus();
    return;
  }
  const copyLogin = document.getElementById("set-profile-copylogin").checked;
  const id = newId();
  try {
    await invoke("create_profile", { id, copyLogin });
  } catch (e) {
    errEl.textContent = String(e);
    errEl.hidden = false;
    return;
  }
  profiles.push({ id, name });
  saveProfiles();
  document.getElementById("set-profile-form").hidden = true;
  clearProfileForm();
  renderSettingsProfiles();
  invoke("open_profile_window", { id, name }).catch(() => {}); // open it right away
}

function openSettings() {
  setThemeLabel.textContent = themeLabel(settings.theme);
  setThemeMenu.hidden = true;
  setFontLabel.textContent = settings.terminalFont || "JetBrains Mono";
  setFontMenu.hidden = true;
  document.getElementById("set-ligatures").checked = !!settings.ligatures;
  document.getElementById("set-engine-ghostty").checked =
    terminalEngine === "ghostty";
  document.getElementById("set-claude-path").value = settings.claudePath;
  document.getElementById("set-editor").value = settings.editorCommand || "";
  document.getElementById("set-terminal").value =
    settings.terminalCommand || "";
  closeLaunchSettingMenus();
  for (const kind of Object.keys(launchMenus)) {
    launchMenus[kind].editingCustom = false;
    renderLaunchSetting(kind);
  }
  document.getElementById("set-fontsize").value =
    settings.terminalFontSize || 11;
  document.getElementById("set-copy-on-select").checked = copyOnSelect;
  document.getElementById("set-notifications").checked =
    settings.notifications !== false;
  document.getElementById("set-notify-turn-done").checked =
    !!settings.notifyTurnDone;
  document.getElementById("set-push-while-focused").checked =
    !!settings.pushWhileFocused;
  document.getElementById("set-bell-sound").checked =
    settings.bellSound !== false;
  document.getElementById("set-resume-on-start").checked =
    !!settings.resumeOnStart;
  document.getElementById("set-start-hidden").checked = !!settings.startHidden;
  document.getElementById("set-suspend-idle").checked = !!settings.suspendIdle;
  document.getElementById("set-suspend-hours").value =
    settings.suspendIdleHours || 3;
  invoke("plugin:autostart|is_enabled")
    .then((on) => {
      document.getElementById("set-run-on-startup").checked = !!on;
    })
    .catch(() => {});
  setBellFileLabel();
  document.getElementById("set-remote-default").checked =
    !!settings.remoteByDefault;
  document.getElementById("set-chat-default").checked =
    !!settings.chatByDefault;
  document.getElementById("set-close-no-approval").checked =
    !!settings.closeWithoutApproval;
  setDefCwdLabelText();
  renderSettingsGroups();
  renderSettingsProfiles();
  document.getElementById("set-profile-form").hidden = true;
  loadMachineSettings();
  clearProfileForm();
  renderCustomThemes();
  document.getElementById("set-theme-form").hidden = true;
  clearThemeForm();
  showSettingsSection("general");
  syncSettingDeps();
  invoke("app_info")
    .then((info) => {
      document.getElementById("about-version").textContent = `v${info.version}`;
      document.getElementById("about-desc").textContent = info.description;
    })
    .catch(() => {});
  loadRemoteSettings();
  settingsModal.hidden = false;
}

// Remote-access config is a property of the whole running app process (one
// HTTP server for however many windows are open), not of any one profile — so
// unlike everything else in Settings it's only shown in the main window, and
// (being a bound network listener) only takes effect on the next restart.
function loadRemoteSettings() {
  if (PROFILE_ID || POPOUT || IS_REMOTE) return;
  invoke("get_remote_config")
    .then((cfg) => {
      document.getElementById("set-remote-enabled").checked = !!cfg.enabled;
      document.getElementById("set-remote-port").value = cfg.port || 7420;
      document.getElementById("set-remote-lan").checked = !!cfg.bindLan;
      document.getElementById("set-remote-token").value = cfg.token || "";
      syncSettingDeps(); // the enabled switch just changed under its sub-rows
      const urlEl = document.getElementById("set-remote-url");
      if (cfg.enabled) {
        const tokenQs = cfg.token
          ? `?token=${encodeURIComponent(cfg.token)}`
          : "";
        urlEl.textContent = cfg.bindLan
          ? `On this LAN: http://<this machine's LAN IP>:${cfg.port}${tokenQs} — reachable by any device on the network, no tunnel needed.`
          : `Locally: http://127.0.0.1:${cfg.port}${tokenQs} — publish this loopback port with your tunnel of choice (SSH -L, tailscale serve, …) to reach it elsewhere.`;
        urlEl.hidden = false;
      } else {
        urlEl.hidden = true;
      }
    })
    .catch(() => {});
}
document.getElementById("set-remote-save").addEventListener("click", () => {
  const enabled = document.getElementById("set-remote-enabled").checked;
  const port =
    parseInt(document.getElementById("set-remote-port").value, 10) || 7420;
  const bindLan = document.getElementById("set-remote-lan").checked;
  const token = document.getElementById("set-remote-token").value.trim();
  if (bindLan && !token) {
    const proceed = confirm(
      "LAN access with no token means anyone on this network can open your sessions. Save anyway?",
    );
    if (!proceed) return;
  }
  invoke("save_remote_config", { config: { enabled, port, bindLan, token } })
    .then(() => {
      loadRemoteSettings();
      alert("Saved — restart Mandor for this to take effect.");
    })
    .catch((e) => alert(String(e)));
});

function closeSettings() {
  settingsModal.hidden = true;
}

for (const tab of document.querySelectorAll(".settings-tab"))
  tab.addEventListener("click", () => showSettingsSection(tab.dataset.section));
document.getElementById("set-add-group").addEventListener("click", () => {
  createGroup();
  renderSettingsGroups();
  // focus the new group's name so it can be renamed immediately
  const inputs = document.querySelectorAll("#set-groups .set-group-name-input");
  const last = inputs[inputs.length - 1];
  if (last) {
    last.focus();
    last.select();
  }
});

document.getElementById("set-add-profile").addEventListener("click", () => {
  const f = document.getElementById("set-profile-form");
  f.hidden = !f.hidden;
  if (!f.hidden) document.getElementById("set-profile-name").focus();
});
document.getElementById("set-profile-cancel").addEventListener("click", () => {
  document.getElementById("set-profile-form").hidden = true;
  clearProfileForm();
});
document
  .getElementById("set-profile-create")
  .addEventListener("click", createProfileFromForm);

document.getElementById("set-theme-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  const willOpen = setThemeMenu.hidden;
  setThemeMenu.hidden = true;
  if (willOpen) {
    buildThemeMenu();
    setThemeMenu.hidden = false;
  }
});
document.getElementById("set-font-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  const willOpen = setFontMenu.hidden;
  setFontMenu.hidden = true;
  if (willOpen) {
    buildFontMenu();
    setFontMenu.hidden = false;
  }
});
document.getElementById("set-ligatures").addEventListener("change", (e) => {
  settings.ligatures = e.target.checked;
  applyTerminalFont();
  persist();
});
// Swapping engines needs fresh terminals; a reload rebuilds them and reconnects
// to the still-running PTYs (the backend keeps sessions alive across reloads).
document
  .getElementById("set-engine-ghostty")
  .addEventListener("change", (e) => {
    try {
      localStorage.setItem(ENGINE_KEY, e.target.checked ? "ghostty" : "xterm");
    } catch {
      e.target.checked = !e.target.checked;
      return;
    }
    location.reload();
  });
document.getElementById("set-add-theme").addEventListener("click", () => {
  const f = document.getElementById("set-theme-form");
  f.hidden = !f.hidden;
  if (!f.hidden) document.getElementById("set-theme-name").focus();
});
document.getElementById("set-theme-cancel").addEventListener("click", () => {
  document.getElementById("set-theme-form").hidden = true;
  clearThemeForm();
});
document
  .getElementById("set-theme-save")
  .addEventListener("click", saveCustomTheme);
document.getElementById("set-editor").addEventListener("change", (e) => {
  settings.editorCommand = e.target.value.trim();
  persist();
  renderLaunchSetting("editor");
});
document.getElementById("set-terminal").addEventListener("change", (e) => {
  settings.terminalCommand = e.target.value.trim();
  persist();
  renderLaunchSetting("terminal");
});
document.getElementById("set-claude-path").addEventListener("change", (e) => {
  settings.claudePath = e.target.value.trim();
  invoke("set_claude_path", { path: settings.claudePath || null }).catch(
    () => {},
  );
  persist();
});
document.getElementById("set-notifications").addEventListener("change", (e) => {
  settings.notifications = e.target.checked;
  persist();
});
document
  .getElementById("set-notify-turn-done")
  .addEventListener("change", (e) => {
    settings.notifyTurnDone = e.target.checked;
    persist();
  });
document
  .getElementById("set-push-while-focused")
  .addEventListener("change", (e) => {
    settings.pushWhileFocused = e.target.checked;
    persist();
  });
document.getElementById("set-bell-sound").addEventListener("change", (e) => {
  settings.bellSound = e.target.checked;
  if (e.target.checked) playBellSound(); // preview + unlock audio on the gesture
  persist();
});
document
  .getElementById("set-resume-on-start")
  .addEventListener("change", (e) => {
    settings.resumeOnStart = e.target.checked;
    persist();
  });
document
  .getElementById("set-copy-on-select")
  .addEventListener("change", (e) => {
    copyOnSelect = e.target.checked;
    persistClient();
  });
document.getElementById("set-start-hidden").addEventListener("change", (e) => {
  settings.startHidden = e.target.checked;
  persist();
});
document.getElementById("set-suspend-idle").addEventListener("change", (e) => {
  settings.suspendIdle = e.target.checked;
  persist();
});
document.getElementById("set-suspend-hours").addEventListener("change", (e) => {
  const n = parseInt(e.target.value, 10);
  settings.suspendIdleHours =
    Number.isFinite(n) && n > 0 ? Math.min(168, n) : 3;
  e.target.value = settings.suspendIdleHours;
  persist();
});
document
  .getElementById("set-run-on-startup")
  .addEventListener("change", async (e) => {
    const on = e.target.checked;
    try {
      await invoke(on ? "plugin:autostart|enable" : "plugin:autostart|disable");
    } catch (err) {
      console.error(err);
      e.target.checked = !on; // OS refused — reflect the real state
    }
  });
document
  .getElementById("set-remote-default")
  .addEventListener("change", (e) => {
    settings.remoteByDefault = e.target.checked;
    persist();
  });
document.getElementById("set-chat-default").addEventListener("change", (e) => {
  settings.chatByDefault = e.target.checked;
  persist();
});
document
  .getElementById("set-close-no-approval")
  .addEventListener("change", (e) => {
    settings.closeWithoutApproval = e.target.checked;
    persist();
  });
document.getElementById("set-fontsize").addEventListener("change", (e) => {
  const n = parseInt(e.target.value, 10);
  settings.terminalFontSize = clampFontPt(isNaN(n) ? 11 : n);
  e.target.value = settings.terminalFontSize;
  applyTerminalFontSize();
  persist();
});
document
  .getElementById("set-defcwd-btn")
  .addEventListener("click", async () => {
    const dir = await pickFolder({
      title: "Default directory for new sessions",
      defaultPath: settings.defaultCwd,
    });
    if (dir) {
      settings.defaultCwd = dir;
      setDefCwdLabelText();
      persist();
    }
  });
document.getElementById("set-defcwd-clear").addEventListener("click", () => {
  settings.defaultCwd = "";
  setDefCwdLabelText();
  persist();
});
document
  .getElementById("set-bell-file-btn")
  .addEventListener("click", async () => {
    try {
      const file = await invoke("plugin:dialog|open", {
        options: {
          title: "Choose a bell sound",
          filters: [
            {
              name: "Audio",
              extensions: [
                "wav",
                "mp3",
                "ogg",
                "oga",
                "opus",
                "flac",
                "m4a",
                "aac",
              ],
            },
          ],
        },
      });
      if (file) {
        settings.bellSoundFile = typeof file === "string" ? file : file.path;
        setBellFileLabel();
        await loadBellSound();
        playBellSound(); // preview + unlock audio on this gesture
        persist();
      }
    } catch (e) {
      console.error(e);
    }
  });
document.getElementById("set-bell-file-clear").addEventListener("click", () => {
  settings.bellSoundFile = "";
  setBellFileLabel();
  loadBellSound();
  persist();
});
document
  .getElementById("settings-close")
  .addEventListener("click", closeSettings);
document
  .getElementById("settings-backdrop")
  .addEventListener("click", closeSettings);

// --- find in session (Ctrl/Cmd+Shift+F) ---
const findBar = document.getElementById("find-bar");
const findInput = document.getElementById("find-input");
const findCount = document.getElementById("find-count");
const FIND_OPTS = {
  decorations: {
    matchBackground: "#5c4a1a",
    matchBorder: "#f4b45a",
    matchOverviewRuler: "#f4b45a",
    activeMatchBackground: "#f4b45a",
    activeMatchBorder: "#f4b45a",
    activeMatchColorOverviewRuler: "#f4b45a",
  },
};

function showFindResults(s, r) {
  if (s.id !== activeId) return;
  if (!r || r.resultCount === 0) {
    findCount.textContent = findInput.value ? "no results" : "";
  } else {
    findCount.textContent =
      r.resultIndex >= 0
        ? `${r.resultIndex + 1}/${r.resultCount}`
        : `${r.resultCount} found`;
  }
}

function runFind(prev) {
  const s = sessions.get(activeId);
  if (!s || !s.search) return;
  const q = findInput.value;
  if (!q) {
    s.search.clearDecorations?.();
    findCount.textContent = "";
    return;
  }
  if (prev) s.search.findPrevious(q, FIND_OPTS);
  else s.search.findNext(q, FIND_OPTS);
}

function openFind() {
  if (!sessions.get(activeId)?.search) return; // no search in ghostty-web
  findBar.hidden = false;
  findInput.focus();
  findInput.select();
  if (findInput.value) runFind(false);
}

function closeFind() {
  findBar.hidden = true;
  const s = sessions.get(activeId);
  s?.search?.clearDecorations?.();
  s?.term?.focus();
}

findInput.addEventListener("input", () => runFind(false));
findInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    runFind(e.shiftKey);
  } else if (e.key === "Escape") {
    e.preventDefault();
    closeFind();
  }
});
document
  .getElementById("find-next")
  .addEventListener("click", () => runFind(false));
document
  .getElementById("find-prev")
  .addEventListener("click", () => runFind(true));
document.getElementById("find-close").addEventListener("click", closeFind);
document.getElementById("find-open-btn").addEventListener("click", openFind);

// Load and initialise ghostty-web before any terminal exists (its WASM must be
// ready for `new Terminal`). Loaded only when chosen, so xterm mode pays nothing;
// any failure falls back to xterm rather than leaving the window without terminals.
async function prepareTerminalEngine() {
  if (terminalEngine === "ghostty") {
    try {
      await new Promise((resolve, reject) => {
        const el = document.createElement("script");
        el.src = "vendor/ghostty-web.js";
        el.onload = resolve;
        el.onerror = reject;
        document.head.append(el);
      });
      await GhosttyWeb.init();
    } catch (e) {
      console.error("ghostty-web failed to load; falling back to xterm.js", e);
      terminalEngine = "xterm";
    }
  }
  document.body.classList.toggle(
    "engine-ghostty",
    terminalEngine === "ghostty",
  );
}

prepareTerminalEngine()
  .then(() => (POPOUT ? runPopout() : restore()))
  .then(() => {
    if (machineSections)
      loadMachines().then(() => machineSections.setMachines(machines));
    openSessionFromHash();
    // Another Mandor's main window points an open one at a session this way.
    window.addEventListener("hashchange", openSessionFromHash);
  });

// Opened by tapping a push notification with no Mandor window open (sw.js), or
// from another machine's sidebar (machines.rs).
function openSessionFromHash() {
  const m = location.hash.match(/^#session=(.+)$/);
  if (!m) return;
  history.replaceState(null, "", location.pathname + location.search);
  openSessionFromPush(decodeURIComponent(m[1]));
}
