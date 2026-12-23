// Chat session view: renders a stream-json `claude -p` session (see chat.rs)
// as messages, tool cards and permission prompts, with a compose box. It only
// draws; app.js owns the session and passes in what talks to the backend.

const CONTEXT_LINES = 3;
const DIFF_MAX_CELLS = 200_000;
const WRITE_PREVIEW_LINES = 400;
const STREAM_RENDER_MS = 80;
const SUGGEST_MAX = 8;
// The API's limits are 5 MB of base64 and 8000 px per image, and it scales
// anything over ~1568 px down anyway.
const IMAGE_MAX_EDGE = 2000;
const IMAGE_MAX_BYTES = 3_700_000;
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const THUMB_EDGE = 240;

const PERMISSION_MODES = [
  ["default", "Ask"],
  ["acceptEdits", "Accept edits"],
  ["plan", "Plan"],
  ["auto", "Auto"],
];
const EFFORT_LEVELS = ["low", "medium", "high", "xhigh", "max"];
const EFFORT_LABELS = { xhigh: "Extra high" };
// [status, section label, summary word, section hint]
const MCP_SECTIONS = [
  ["failed", "Failed", "failed"],
  ["connected", "Connected", "connected"],
  ["pending", "Connecting", "connecting"],
  [
    "needs-auth",
    "Needs login",
    "need login",
    "Reconnect tries the saved login again (an expired one may need this); Log in opens the server's sign-in page in your browser.",
  ],
  ["disabled", "Disabled", "disabled"],
];
// The pending-op key for reload_connectors; server names are never empty.
const RELOAD_CONNECTORS = "";

function h(tag, cls, text) {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (text != null) el.textContent = text;
  return el;
}

// From lucide, ISC license: https://lucide.dev/license
const ICONS = {
  eye: '<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>',
  pen: '<path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z"/>',
  terminal: '<path d="M12 19h8"/><path d="m4 17 6-6-6-6"/>',
  search: '<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>',
  globe:
    '<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>',
  wrench:
    '<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z"/>',
  hammer:
    '<path d="m15 12-9.373 9.373a1 1 0 0 1-3.001-3L12 9"/><path d="m18 15 4-4"/><path d="m21.5 11.5-1.914-1.914A2 2 0 0 1 19 8.172v-.344a2 2 0 0 0-.586-1.414l-1.657-1.657A6 6 0 0 0 12.516 3H9l1.243 1.243A6 6 0 0 1 12 8.485V10l2 2h1.172a2 2 0 0 1 1.414.586L18.5 14.5"/>',
  brain:
    '<path d="M12 18V5"/><path d="M15 13a4.17 4.17 0 01-3-4 4.17 4.17 0 01-3 4"/><path d="M17.707 6.294A3 3 0 1012 5a3 3 0 10-5.707 1.294"/><path d="M17.996 5.125a4 4 0 012.526 5.77"/><path d="M18 18a4 4 0 002-7.465"/><path d="M19.967 17.482a4 4 0 11-7.967.517 4 4 0 11-7.967-.517"/><path d="M6 18a4 4 0 01-2-7.465"/><path d="M6.004 5.125a4 4 0 00-2.526 5.77"/>',
  bot: '<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>',
  todo: '<path d="M13 5h8"/><path d="M13 12h8"/><path d="M13 19h8"/><path d="m3 17 2 2 4-4"/><rect x="3" y="4" width="6" height="6" rx="1"/>',
  chevron: '<path d="m9 18 6-6-6-6"/>',
  chevronDown: '<path d="m6 9 6 6 6-6"/>',
  layers:
    '<path d="m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/>',
  arrowDown: '<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>',
  wrap: '<path d="m16 16-2 2 2 2"/><path d="M3 12h15a3 3 0 1 1 0 6h-4"/><path d="M3 18h7"/><path d="M3 6h18"/>',
  copy: '<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
  send: '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>',
  attach:
    '<path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551"/>',
  file: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>',
  folder:
    '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  branch:
    '<path d="M15 6a9 9 0 0 0-9 9V3"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/>',
};

// Parsed once per name and cloned: a long conversation draws hundreds.
const iconSvgs = new Map();

function icon(name, cls = "chat-icon") {
  let svg = iconSvgs.get(name);
  if (!svg) {
    const tpl = document.createElement("template");
    tpl.innerHTML = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name]}</svg>`;
    svg = tpl.content.firstChild;
    iconSvgs.set(name, svg);
  }
  const el = h("span", cls);
  el.append(svg.cloneNode(true));
  return el;
}

export function toolIcon(name) {
  const n = String(name || "");
  if (n.startsWith("mcp__")) return "hammer";
  if (/^(Read|NotebookRead)$/.test(n)) return "eye";
  if (/^(Edit|MultiEdit|Write|NotebookEdit)$/.test(n)) return "pen";
  if (/^(Bash|BashOutput|KillShell)$/.test(n)) return "terminal";
  if (/^(Grep|Glob|LS)$/.test(n)) return "search";
  if (/^(WebFetch|WebSearch)$/.test(n)) return "globe";
  if (/^(Task|Agent)$/.test(n)) return "bot";
  if (n === "TodoWrite") return "todo";
  return "wrench";
}

function markdown(text) {
  DOMPurify.addHook("afterSanitizeAttributes", markLocalImage);
  try {
    return DOMPurify.sanitize(marked.parse(text || "", { gfm: true }));
  } finally {
    DOMPurify.removeHook("afterSanitizeAttributes", markLocalImage);
  }
}

// A local file path can't load in the page (it would resolve against Mandor's
// own origin), so its image is looked up in the session's transcript instead.
export function markLocalImage(node) {
  if (node.nodeName !== "IMG") return;
  let src = node.getAttribute("src") || "";
  if (/^file:\/\//i.test(src)) src = src.slice("file://".length);
  else if (!src.startsWith("/") || src.startsWith("//")) return;
  try {
    src = decodeURI(src);
  } catch {}
  node.removeAttribute("src");
  node.setAttribute("data-local-src", src);
}

// Slash commands matching q, best first: name prefix, then a word in the name
// starting with q (work-on-jira for "jira"), then substring, then the letters
// of q in order.
export function matchCommands(commands, q) {
  q = q.toLowerCase();
  const rank = (name) => {
    if (name.startsWith(q)) return 0;
    const at = name.indexOf(q);
    if (at > 0) return /[-_:/ ]/.test(name[at - 1]) ? 1 : 2;
    let i = 0;
    for (const ch of name) if (ch === q[i]) i++;
    return i === q.length ? 3 : -1;
  };
  return commands
    .map((c, i) => ({ c, i, r: rank(c.name.toLowerCase()) }))
    .filter((x) => x.r >= 0)
    .sort((a, b) => a.r - b.r || a.i - b.i)
    .map((x) => x.c);
}

// Line diff of two texts with a few lines of context around the change:
// [[" " | "-" | "+", line], ...]. Falls back to remove-all/add-all when the
// changed region is too large for the LCS table.
export function lineDiff(before, after) {
  const a = (before ?? "").split("\n");
  const b = (after ?? "").split("\n");
  let pre = 0;
  while (pre < a.length && pre < b.length && a[pre] === b[pre]) pre++;
  let suf = 0;
  while (
    suf < a.length - pre &&
    suf < b.length - pre &&
    a[a.length - 1 - suf] === b[b.length - 1 - suf]
  )
    suf++;
  const ca = a.slice(pre, a.length - suf);
  const cb = b.slice(pre, b.length - suf);
  const out = a
    .slice(Math.max(0, pre - CONTEXT_LINES), pre)
    .map((l) => [" ", l]);
  if (ca.length * cb.length > DIFF_MAX_CELLS) {
    for (const l of ca) out.push(["-", l]);
    for (const l of cb) out.push(["+", l]);
  } else {
    const n = ca.length;
    const m = cb.length;
    const lcs = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
    for (let i = n - 1; i >= 0; i--)
      for (let j = m - 1; j >= 0; j--)
        lcs[i][j] =
          ca[i] === cb[j]
            ? lcs[i + 1][j + 1] + 1
            : Math.max(lcs[i + 1][j], lcs[i][j + 1]);
    let i = 0;
    let j = 0;
    while (i < n || j < m) {
      if (i < n && j < m && ca[i] === cb[j]) {
        out.push([" ", ca[i++]]);
        j++;
      } else if (i < n && (j === m || lcs[i + 1][j] >= lcs[i][j + 1])) {
        out.push(["-", ca[i++]]);
      } else {
        out.push(["+", cb[j++]]);
      }
    }
  }
  const tail = b.length - suf;
  for (const l of b.slice(tail, tail + CONTEXT_LINES)) out.push([" ", l]);
  return out;
}

// Keeps leading indentation, which is often meaningful (git status --short).
function trimBlankLines(s) {
  return String(s ?? "").replace(/^\s*\n|\s+$/g, "");
}

// What a user-role string from claude is: a typed message, a slash command
// echo, local command output, or bookkeeping that isn't shown.
export function classifyUserText(text) {
  text = unpasted(text);
  const t = String(text ?? "");
  const tag = (name) => {
    const m = t.match(new RegExp(`<${name}>([\\s\\S]*?)</${name}>`));
    return m ? m[1] : null;
  };
  if (t.includes("<local-command-caveat>")) return { kind: "hidden" };
  const command = tag("command-name");
  if (command != null) {
    const args = (tag("command-args") || "").trim();
    return { kind: "command", text: args ? `${command} ${args}` : command };
  }
  const stdout = tag("local-command-stdout");
  if (stdout != null)
    return stdout.trim()
      ? { kind: "output", text: stdout.trim() }
      : { kind: "hidden" };
  const bash = tag("bash-input");
  if (bash != null) return { kind: "command", text: `! ${bash}` };
  const bashOut = tag("bash-stdout");
  if (bashOut != null) {
    const all = [bashOut, tag("bash-stderr")]
      .map(trimBlankLines)
      .filter(Boolean)
      .join("\n");
    return all ? { kind: "output", text: all } : { kind: "hidden" };
  }
  if (/^\[Request interrupted by user[^\]]*\]$/.test(t.trim()))
    return { kind: "note", text: "Interrupted" };
  return { kind: "text", text: t };
}

// The one argument worth showing on a collapsed tool card.
export function toolArg(name, input, cwd = "") {
  const i = input || {};
  let v =
    i.command ??
    i.file_path ??
    i.notebook_path ??
    i.path ??
    i.pattern ??
    i.url ??
    i.query ??
    i.skill ??
    i.description ??
    i.prompt ??
    "";
  v = String(v);
  if (cwd && v.startsWith(cwd + "/")) v = v.slice(cwd.length + 1);
  return v.split("\n")[0];
}

// toLocale*String builds a formatter per call, which dominated rendering a
// long conversation.
const timeFormat = new Intl.DateTimeFormat([], {
  hour: "2-digit",
  minute: "2-digit",
});
const dayFormat = new Intl.DateTimeFormat([], {
  month: "short",
  day: "numeric",
});
const yearDayFormat = new Intl.DateTimeFormat([], {
  month: "short",
  day: "numeric",
  year: "numeric",
});

// When a message was sent or received: just the time today, the date added before.
export function messageTime(ms, now = new Date()) {
  const d = new Date(ms);
  const time = timeFormat.format(d);
  if (d.toDateString() === now.toDateString()) return time;
  const date = (
    d.getFullYear() !== now.getFullYear() ? yearDayFormat : dayFormat
  ).format(d);
  return `${date}, ${time}`;
}

// Notification text for the first question claude asks in `events`, or null
// when none of them waits on the user.
// What was pasted into claude's own terminal box, without the tags claude puts
// around it. Mandor pastes messages from other sessions there too.
export function unpasted(text) {
  const plain = String(text ?? "")
    .replace(/<pasted_content id="[^"\n]*">\n?/g, "")
    .replace(/\n?<\/pasted_content(?: id="[^"\n]*")?>/g, "");
  return plain === text ? plain : plain.replace(/^\n+|\n+$/g, "");
}

// A message another session sent with Mandor's send_message tool, or the brief
// it started this session with (session_tools.rs).
export function peerMessage(text) {
  const m = String(text ?? "").match(
    /^\[Mandor: (?:message from|this session was created by) session "([\s\S]*?)" \(id [^)]*\)(?: on machine "([^\n]*?)")?(?:; reply with send_message(?:, [^\n]*)?|\. To report back [^\n]*)\]\n+([\s\S]*)$/,
  );
  if (!m) return null;
  return { from: m[2] ? `${m[1]} · ${m[2]}` : m[1], body: m[3] };
}

function peerBubble({ from, body }) {
  const card = h("details", "chat-bubble chat-peer");
  const summary = h("summary");
  const preview = body.split("\n").find((l) => l.trim()) || "";
  summary.append(
    icon("bot"),
    h("span", "chat-peer-from", from),
    h("span", "chat-peer-preview", preview),
    icon("chevron", "chat-chevron"),
  );
  card.append(summary, h("div", "chat-bubble-text", body));
  return card;
}

export function questionText(events) {
  const ask = events.find(
    (ev) =>
      ev.type === "control_request" && ev.request?.subtype === "can_use_tool",
  );
  if (!ask) return null;
  const { tool_name, input } = ask.request;
  if (tool_name === "AskUserQuestion")
    return input?.questions?.[0]?.question || "Claude has a question";
  if (tool_name === "ExitPlanMode") return "Plan ready for review";
  return `Needs permission to use ${tool_name}`;
}

// On a touch screen, focusing the composer pops up the keyboard, so only a
// tap on it should do that.
const touchScreen = () => matchMedia("(pointer: coarse)").matches;

const INTERACTIVE = "a, button, input, textarea, select, summary, [tabindex]";
const CHORD_MS = 1500;

export function isImageFile(file) {
  return /^image\//.test(file?.type || "");
}

const IMAGE_EXTENSIONS = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  bmp: "image/bmp",
};

// Paths as typed into a prompt: space-separated, quoted when they have spaces.
export function quotePaths(paths) {
  return paths.map((p) => (/\s/.test(p) ? `"${p}"` : p)).join(" ");
}

// The image MIME type a dropped file's path implies, or null for other files.
export function imageTypeForPath(path) {
  const ext = /\.([^./\\]+)$/.exec(path)?.[1].toLowerCase();
  return IMAGE_EXTENSIONS[ext] || null;
}

// The size to draw an image at so its longest edge is at most `max`.
export function fitWithin(width, height, max) {
  const scale = Math.min(1, max / Math.max(width, height, 1));
  return [
    Math.max(1, Math.round(width * scale)),
    Math.max(1, Math.round(height * scale)),
  ];
}

function readDataUrl(blob) {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(r.result);
    r.onerror = () => reject(r.error);
    r.readAsDataURL(blob);
  });
}

function loadImage(url) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("not a readable image"));
    img.src = url;
  });
}

function drawTo(img, max, type, quality) {
  const [w, hgt] = fitWithin(img.naturalWidth, img.naturalHeight, max);
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = hgt;
  canvas.getContext("2d").drawImage(img, 0, 0, w, hgt);
  return new Promise((resolve, reject) =>
    canvas.toBlob(
      (b) => (b ? resolve(b) : reject(new Error("couldn't encode image"))),
      type,
      quality,
    ),
  );
}

// A pasted/dropped image as the API takes it, re-encoded only when it is too
// big or in a type the API doesn't accept, plus a small preview.
async function prepareImage(file) {
  const url = URL.createObjectURL(file);
  try {
    const img = await loadImage(url);
    let blob = file;
    const tooBig =
      file.size > IMAGE_MAX_BYTES ||
      Math.max(img.naturalWidth, img.naturalHeight) > IMAGE_MAX_EDGE;
    if (tooBig || !IMAGE_TYPES.includes(file.type)) {
      blob = await drawTo(img, IMAGE_MAX_EDGE, "image/png");
      if (blob.size > IMAGE_MAX_BYTES)
        blob = await drawTo(img, IMAGE_MAX_EDGE, "image/jpeg", 0.85);
    }
    const data = (await readDataUrl(blob)).split(",")[1];
    const thumb = await readDataUrl(
      await drawTo(img, THUMB_EDGE, "image/jpeg", 0.75),
    );
    return { media_type: blob.type, data, thumb };
  } finally {
    URL.revokeObjectURL(url);
  }
}

function imageThumb(src) {
  if (typeof src === "string" && src.startsWith("data:image/")) {
    const img = h("img", "chat-thumb");
    img.src = src;
    img.alt = "Image";
    return img;
  }
  return h("span", "chat-thumb chat-thumb-none", "Image");
}

function toolResultText(content) {
  if (typeof content === "string") return content;
  if (Array.isArray(content))
    return content
      .map((p) => (p.type === "text" ? p.text : `[${p.type}]`))
      .join("\n");
  return content == null ? "" : JSON.stringify(content, null, 2);
}

function diffView(before, after) {
  const box = h("div", "chat-diff");
  for (const [op, line] of lineDiff(before, after)) {
    const row = h("div", op === "+" ? "add" : op === "-" ? "del" : "ctx");
    row.textContent = `${op} ${line}`;
    box.append(row);
  }
  return box;
}

function toolInputView(name, input) {
  const i = input || {};
  if (name === "Edit" && "old_string" in i)
    return diffView(i.old_string, i.new_string);
  if (name === "MultiEdit" && Array.isArray(i.edits)) {
    const box = h("div");
    for (const e of i.edits) box.append(diffView(e.old_string, e.new_string));
    return box;
  }
  if (name === "Write" && typeof i.content === "string") {
    const lines = i.content.split("\n");
    const box = h("div", "chat-diff");
    for (const l of lines.slice(0, WRITE_PREVIEW_LINES))
      box.append(h("div", "add", `+ ${l}`));
    if (lines.length > WRITE_PREVIEW_LINES)
      box.append(
        h("div", "ctx", `... ${lines.length - WRITE_PREVIEW_LINES} more lines`),
      );
    return box;
  }
  if (name === "Bash" && i.command) return h("pre", "chat-pre", i.command);
  if (name === "TodoWrite" && Array.isArray(i.todos)) {
    const ul = h("ul", "chat-todos");
    for (const t of i.todos) {
      const mark =
        t.status === "completed" ? "✓" : t.status === "in_progress" ? "▸" : "○";
      ul.append(h("li", t.status, `${mark} ${t.content}`));
    }
    return ul;
  }
  return h("pre", "chat-pre", JSON.stringify(i, null, 2));
}

// WebKitGTK revalidates every highlighted range on each repaint, so thousands
// of matches (the first letter typed) freeze a streaming chat.
const MAX_HIGHLIGHTS = 200;

// Find in the conversation, with the interface the find bar uses for xterm's
// SearchAddon. Matches are painted with the CSS Custom Highlight API, so the
// log's DOM is left alone.
class ChatSearch {
  constructor(view) {
    this.view = view;
    this.query = "";
    this.index = -1;
    this.listeners = [];
  }

  onDidChangeResults(fn) {
    this.listeners.push(fn);
  }

  findNext(query) {
    this.find(query, 1);
  }

  findPrevious(query) {
    this.find(query, -1);
  }

  clearDecorations() {
    this.query = "";
    this.index = -1;
    CSS.highlights?.delete("chat-find");
    CSS.highlights?.delete("chat-find-current");
  }

  // Matches are plain offsets: a live Range per match (tens of thousands for
  // one letter) costs more to build and measure than the search itself.
  matches(query) {
    const re = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "gi");
    const filter = {
      acceptNode: (n) =>
        n.parentElement.closest("button, .chat-code-head")
          ? NodeFilter.FILTER_REJECT
          : NodeFilter.FILTER_ACCEPT,
    };
    const found = [];
    const rows = this.view.log.children;
    for (let row = 0; row < rows.length; row++) {
      const walker = document.createTreeWalker(
        rows[row],
        NodeFilter.SHOW_TEXT,
        filter,
      );
      for (let n; (n = walker.nextNode());)
        for (const m of n.data.matchAll(re))
          found.push({
            row,
            node: n,
            start: m.index,
            end: m.index + m[0].length,
          });
    }
    return found;
  }

  static range({ node, start, end }) {
    const r = document.createRange();
    r.setStart(node, start);
    r.setEnd(node, end);
    return r;
  }

  // The first match below the top of the view: a binary search for the first
  // row reaching past the top, then a short scan of the matches from that row
  // on, past any above the top or in collapsed cards.
  firstInView(found) {
    const top = this.view.scroller.getBoundingClientRect().top;
    const rows = this.view.log.children;
    let lo = 0;
    let hi = rows.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      let at = mid;
      // A row without a box (display: none) says nothing; use the next one.
      let box = rows[at].getBoundingClientRect();
      while (!box.height && at + 1 < hi)
        box = rows[++at].getBoundingClientRect();
      if (box.height && box.bottom <= top) lo = at + 1;
      else hi = mid;
    }
    const i = found.findIndex((m) => m.row >= lo);
    if (i < 0) return 0;
    const end = Math.min(found.length, i + MAX_HIGHLIGHTS);
    for (let j = i; j < end; j++)
      if (ChatSearch.range(found[j]).getBoundingClientRect().bottom > top)
        return j;
    return i;
  }

  find(query, dir) {
    const found = query ? this.matches(query) : [];
    const n = found.length;
    if (!n) this.index = -1;
    else if (query !== this.query || this.index < 0)
      this.index = this.firstInView(found);
    else this.index = (this.index + dir + n) % n;
    this.query = query;
    const current = n ? ChatSearch.range(found[this.index]) : null;
    if (current) this.reveal(current);
    if (typeof Highlight === "function" && CSS.highlights) {
      const from = Math.min(
        Math.max(0, this.index - MAX_HIGHLIGHTS / 2),
        Math.max(0, n - MAX_HIGHLIGHTS),
      );
      const shown = found
        .slice(from, from + MAX_HIGHLIGHTS)
        .map((m, i) =>
          from + i === this.index ? current : ChatSearch.range(m),
        );
      CSS.highlights.set("chat-find", new Highlight(...shown));
      const cur = new Highlight(...(current ? [current] : []));
      cur.priority = 1;
      CSS.highlights.set("chat-find-current", cur);
    }
    for (const fn of this.listeners)
      fn({ resultIndex: this.index, resultCount: n });
  }

  // Open the collapsed group or tool card holding the match, then scroll it
  // into view.
  reveal(range) {
    const { log, scroller } = this.view;
    for (let a = range.startContainer.parentElement; a && a !== log;) {
      if (a.tagName === "DETAILS") a.open = true;
      if (a.classList.contains("chat-group")) a.classList.add("open");
      a = a.parentElement;
    }
    // A long code block scrolls on its own, inside the log.
    const pre = range.startContainer.parentElement.closest(".chat-code > pre");
    if (pre) {
      const r = range.getBoundingClientRect();
      const box = pre.getBoundingClientRect();
      if (r.top < box.top || r.bottom > box.bottom)
        pre.scrollTop += r.top - box.top - box.height / 3;
    }
    const r = range.getBoundingClientRect();
    const box = scroller.getBoundingClientRect();
    if (r.top >= box.top && r.bottom <= box.bottom) return;
    this.view.follow = false;
    scroller.scrollTop += r.top - box.top - box.height / 3;
  }
}

// A button with a menu above it. Native <select> popups follow the GTK theme
// in WebKitGTK, not the CSS, so they can't match the app's theme.
class ChatPicker {
  constructor(cls, title, onPick) {
    this.items = [];
    this.value = null;
    this.onPick = onPick;
    this.el = h("div", `chat-picker ${cls}`);
    this.button = h("button", "chat-picker-btn");
    this.button.type = "button";
    this.button.title = title;
    this.label = h("span", "chat-picker-label");
    this.button.append(this.label, icon("chevronDown"));
    this.menu = h("div", "ns-menu chat-picker-menu");
    this.menu.hidden = true;
    this.el.append(this.button, this.menu);
    this.button.addEventListener("click", () =>
      this.menu.hidden ? this.open() : this.close(),
    );
    this.el.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !this.menu.hidden) {
        e.stopPropagation();
        this.close();
        this.button.focus();
      }
    });
    this.onOutside = (e) => {
      if (!this.el.contains(e.target)) this.close();
    };
  }

  // items: [{ value, label, description?, short? }]
  setItems(items) {
    this.items = items;
    if (this.value != null) this.set(this.value);
    else this.render();
  }

  set(value) {
    if (!this.items.some((i) => i.value === value))
      this.items = [...this.items, { value, label: value }];
    this.value = value;
    this.render();
  }

  render() {
    const current = this.items.find((i) => i.value === this.value);
    this.label.textContent = current ? current.short || current.label : "";
    this.menu.replaceChildren(
      ...this.items.map((i) => {
        const b = h(
          "button",
          "ns-menu-item" + (i.value === this.value ? " current" : ""),
        );
        b.type = "button";
        b.dataset.value = i.value;
        b.append(h("span", "ns-mi-name", i.label));
        if (i.description)
          b.append(h("span", "chat-picker-desc", i.description));
        b.addEventListener("click", () => this.pick(i.value));
        return b;
      }),
    );
  }

  pick(value) {
    this.close();
    if (value === this.value) return;
    this.set(value);
    this.onPick(value);
  }

  open() {
    this.menu.hidden = false;
    // Right-aligned to its button, a menu wider than the room to the button's
    // left (the first picker on a phone) would open off-screen: shift it back.
    this.menu.style.right = "";
    const overflow = 8 - this.menu.getBoundingClientRect().left;
    if (overflow > 0) this.menu.style.right = `${-overflow}px`;
    document.addEventListener("mousedown", this.onOutside, true);
  }

  close() {
    this.menu.hidden = true;
    document.removeEventListener("mousedown", this.onOutside, true);
  }
}

export class ChatView {
  // hooks: { send(text, images), interrupt(), answer(requestId, response),
  //          control(request), queuedImages(uuid), openUrl(url),
  //          pickFiles(), uploadFiles(files), image({ toolUseId } | { path }),
  //          selected(text) }
  constructor(el, { cwd = "", model = "", hooks }) {
    this.cwd = cwd;
    this.hooks = hooks;
    this.options = {}; // terminal-settings sink (font/theme), unused here
    this.cols = 80;
    this.rows = 24;
    this.commands = [];
    this.models = [];
    this.usage = { ctx: null, windows: {} };
    this.fullImages = new Map();
    this.images = new Map(); // transcript image key -> Promise<image | null>
    this.imageObserver = null;
    this.sent = [];
    this.sentIndex = -1;
    this.attachments = [];
    this.search = new ChatSearch(this);

    this.scroller = h("div", "chat-scroll");
    this.log = h("div", "chat-log");
    this.scroller.append(this.log);
    // Follow new output only while the user stays at the bottom. Scroll events
    // arrive a frame late, after streaming may have scrolled or grown the log,
    // so: leaving is also taken from the input itself, our own scrolls (at
    // autoTop) are ignored, and coming back counts the bottom as it was
    // at the previous scroll event or before the latest growth.
    this.follow = true;
    this.autoTop = -1;
    this.lastTop = 0;
    this.lastHeight = 0;
    this.height = 0;
    this.prevHeight = 0;
    const leave = () => (this.follow = false);
    this.scroller.addEventListener("wheel", (e) => e.deltaY < 0 && leave(), {
      passive: true,
    });
    this.scroller.addEventListener("keydown", (e) => {
      if (["ArrowUp", "PageUp", "Home"].includes(e.key)) leave();
    });
    this.scroller.addEventListener(
      "scroll",
      () => {
        const s = this.scroller;
        const top = s.scrollTop;
        if (top !== this.autoTop) {
          const bottom = top + s.clientHeight;
          const end = Math.min(
            s.scrollHeight,
            Math.max(this.lastHeight, this.prevHeight),
          );
          if (top < this.lastTop && s.scrollHeight - bottom > 24)
            this.follow = false;
          else if (top > this.lastTop && bottom >= end - 24) this.follow = true;
        }
        this.lastTop = top;
        this.lastHeight = s.scrollHeight;
        this.showToBottom();
      },
      { passive: true },
    );
    this.toBottom = h("button", "chat-to-bottom");
    this.toBottom.type = "button";
    this.toBottom.title = "Scroll to bottom";
    this.toBottom.setAttribute("aria-label", "Scroll to bottom");
    this.toBottom.append(icon("arrowDown"));
    this.toBottom.hidden = true;
    this.toBottom.addEventListener("click", () => this.scrollToEnd());
    const scrollWrap = h("div", "chat-scroll-wrap");
    scrollWrap.append(this.scroller, this.toBottom);
    // The composer growing (typing, attachments) shrinks the scroller without
    // moving its scrollTop, which would hide the end of the log.
    this.resizeObserver =
      typeof ResizeObserver === "function"
        ? new ResizeObserver(() => this.keepEnd())
        : null;
    this.resizeObserver?.observe(this.scroller);

    this.statusEl = h("div", "chat-status");
    this.statusText = h("span", "chat-status-text");
    const stop = h("button", "chat-stop", "Stop");
    stop.prepend(h("span", "chat-stop-mark"));
    stop.type = "button";
    stop.title = "Interrupt claude (Esc)";
    stop.addEventListener("click", () => this.hooks.interrupt());
    this.statusEl.append(h("span", "chat-spinner"), this.statusText, stop);

    this.suggestEl = h("div", "chat-suggest");
    this.suggestEl.hidden = true;
    this.input = h("textarea", "chat-input");
    this.input.rows = 1;
    this.input.placeholder = matchMedia("(max-width: 700px)").matches
      ? "Message claude"
      : "Message claude (/ for commands, ! to run a shell command)";
    this.defaultPlaceholder = this.input.placeholder;
    this.promptSuggestion = "";
    // Touch keyboards have no Tab to take the ghost text, so a chip does.
    this.promptSuggestEl = h("button", "chat-prompt-suggestion");
    this.promptSuggestEl.type = "button";
    this.promptSuggestEl.hidden = true;
    this.promptSuggestEl.addEventListener("click", () =>
      this.acceptPromptSuggestion(),
    );
    this.modePicker = new ChatPicker("chat-mode", "Permission mode", (mode) =>
      this.hooks.control({ subtype: "set_permission_mode", mode }),
    );
    this.modePicker.setItems(
      PERMISSION_MODES.map(([value, label]) => ({ value, label })),
    );
    this.modePicker.set("default");
    this.modelPicker = new ChatPicker("chat-model", "Model", (model) => {
      this.hooks.control({ subtype: "set_model", model });
      this.showEffortLevels();
      this.requestSettings();
    });
    this.modelPicker.set(model || "default");
    this.modelPicker.el.hidden = this.modelPicker.value === "default";
    this.effortPicker = new ChatPicker("chat-effort", "Effort", (effortLevel) =>
      this.hooks.control({
        subtype: "apply_flag_settings",
        settings: { effortLevel },
      }),
    );
    this.effortPicker.el.hidden = true;
    this.attachEl = h("div", "chat-attachments");
    this.attachEl.hidden = true;
    const picker = h("input");
    picker.type = "file";
    picker.multiple = true;
    picker.hidden = true;
    picker.addEventListener("change", () => {
      const rest = this.addImages(picker.files);
      if (rest.length) this.hooks.uploadFiles?.(rest);
      picker.value = "";
    });
    const attachBtn = h("button", "chat-attach");
    attachBtn.type = "button";
    attachBtn.title = "Attach files (or paste images)";
    attachBtn.setAttribute("aria-label", "Attach files");
    attachBtn.append(icon("attach"));
    // The desktop picks with the native dialog, which gives paths.
    attachBtn.addEventListener("click", () =>
      this.hooks.pickFiles ? this.hooks.pickFiles() : picker.click(),
    );
    const sendBtn = h("button", "chat-send");
    sendBtn.type = "button";
    sendBtn.title = "Send (Enter)";
    sendBtn.setAttribute("aria-label", "Send");
    sendBtn.append(icon("send"));
    sendBtn.addEventListener("click", () => this.submit());
    const bar = h("div", "chat-compose-bar");
    bar.append(
      attachBtn,
      picker,
      h("span", "chat-spacer"),
      this.modePicker.el,
      this.modelPicker.el,
      this.effortPicker.el,
      sendBtn,
    );
    const box = h("div", "chat-box");
    box.append(this.attachEl, this.input, bar);
    this.usageEl = h("div", "chat-usage");
    this.usageEl.hidden = true;
    this.pathEl = h("span", "chat-location-path");
    this.branchEl = h("span", "chat-location-branch");
    this.locationEl = h("button", "chat-location");
    this.locationEl.type = "button";
    this.locationEl.hidden = true;
    this.locationEl.append(icon("folder"), this.pathEl, this.branchEl);
    this.locationEl.addEventListener("click", () =>
      this.hooks.copy(this.location.cwd),
    );
    this.location = { cwd: "", branch: null };
    this.locationSeq = 0;
    this.tasksEl = h("button", "chat-tasks");
    this.tasksEl.type = "button";
    this.tasksEl.hidden = true;
    this.tasksListEl = h("ul", "chat-tasks-list");
    this.tasksListEl.hidden = true;
    this.tasksEl.addEventListener("click", () => {
      this.tasksListEl.hidden = !this.tasksListEl.hidden;
      this.tasksEl.setAttribute("aria-expanded", !this.tasksListEl.hidden);
    });
    this.mcpEl = h("button", "chat-mcp");
    this.mcpEl.type = "button";
    this.mcpEl.hidden = true;
    this.mcpEl.addEventListener("click", () => this.toggleMcp(true));
    this.mcpModal = this.buildMcpModal();
    const footer = h("div", "chat-footer");
    footer.append(this.locationEl, this.tasksEl, this.mcpEl, this.usageEl);
    const compose = h("div", "chat-compose");
    compose.append(
      this.suggestEl,
      this.promptSuggestEl,
      box,
      footer,
      this.tasksListEl,
    );

    this.root = h("div", "chat-root");
    this.root.append(scrollWrap, this.statusEl, compose, this.mcpModal);
    this.root.addEventListener("click", (e) => {
      const thumb = e.target.closest("img.chat-thumb");
      if (thumb) return this.lightbox(thumb.getAttribute("src"));
      if (e.target.closest(".modal")) return;
      if (e.target.closest(INTERACTIVE) || !getSelection().isCollapsed) return;
      this.focus();
    });
    el.append(this.root);
    this.refreshLocation();

    this.input.addEventListener("input", () => {
      this.autosize();
      this.updateSuggest();
      this.updatePromptSuggestion();
    });
    this.input.addEventListener("keydown", (e) => this.onKey(e));
    this.input.addEventListener("paste", (e) => {
      const data = e.clipboardData;
      let files = [...(data?.files || [])];
      if (!files.length)
        files = [...(data?.items || [])]
          .filter((i) => i.kind === "file")
          .map((i) => i.getAsFile())
          .filter(Boolean);
      // Other files upload where that is possible (a browser); otherwise the
      // paste goes ahead as usual.
      const upload = this.hooks.uploadFiles;
      if (!files.length || (!upload && !files.some(isImageFile))) return;
      e.preventDefault();
      const rest = this.addImages(files);
      if (rest.length) upload?.(rest);
    });
    // A selection made with the mouse in the conversation, for copy on select.
    this.log.addEventListener("mouseup", () => {
      const sel = document.getSelection();
      if (!sel || sel.isCollapsed) return;
      const { anchorNode, focusNode } = sel;
      if (!this.log.contains(anchorNode) || !this.log.contains(focusNode))
        return;
      const text = sel.toString();
      if (text.trim()) this.hooks.selected?.(text);
    });
    this.log.addEventListener("click", (e) => {
      const a = e.target.closest("a[href]");
      if (!a) return;
      e.preventDefault();
      if (/^https?:/i.test(a.href)) this.hooks.openUrl(a.href);
    });
    this.reset();
  }

  reset() {
    this.log.replaceChildren();
    this.lastReply = null;
    this.tools = new Map();
    this.perms = new Map();
    this.waiting = new Set();
    this.stream = null;
    this.lastSeq = 0;
    this.showPromptSuggestion("");
    this.ended = false;
    this.input.disabled = false;
    this.setBusy(false);
    this.showTasks([]);
    this.mcpServers = [];
    this.mcpOps = new Map();
    this.mcpEarly = new Map();
    // Sign-ins started here: server name to { authUrl, callbackExpected, pasted }.
    this.mcpLogins = new Map();
    this.mcpLoaded = false;
    this.showMcp();
  }

  requestMcpStatus() {
    if (!this.replaying) this.hooks.control?.({ subtype: "mcp_status" });
  }

  // Uses the app's shared modal styles; it lives in this view's root, so it
  // hides along with the session when another one is shown.
  buildMcpModal() {
    const modal = h("div", "modal chat-mcp-modal");
    modal.hidden = true;
    const backdrop = h("div", "modal-backdrop");
    backdrop.addEventListener("click", () => this.toggleMcp(false));
    const close = h("button", "modal-close", "×");
    close.type = "button";
    close.setAttribute("aria-label", "Close");
    close.addEventListener("click", () => this.toggleMcp(false));
    this.mcpSummaryEl = h("span", "chat-mcp-summary");
    const title = h("span", "chat-mcp-title", "MCP servers");
    title.append(this.mcpSummaryEl);
    const header = h("div", "modal-header");
    header.append(title, close);
    this.mcpFilterEl = h("input", "modal-filter");
    this.mcpFilterEl.placeholder = "Filter servers";
    this.mcpFilterEl.addEventListener("input", () => this.showMcp());
    this.mcpListEl = h("div", "chat-mcp-list");
    this.mcpListEl.addEventListener("click", (e) => {
      const btn = e.target.closest("button[data-action]");
      if (btn) this.mcpAction(btn.dataset.action, btn.dataset.server);
    });
    this.mcpListEl.addEventListener("input", (e) => {
      const login = this.mcpLogins.get(e.target.dataset.callbackFor);
      if (login) login.pasted = e.target.value;
    });
    this.mcpListEl.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && e.target.dataset.callbackFor)
        this.mcpAction("callback", e.target.dataset.callbackFor);
    });
    // Back from signing in: the server may be connected now.
    this.onMcpReturn = () => {
      if (this.mcpLogins.size && document.visibilityState === "visible")
        this.requestMcpStatus();
    };
    window.addEventListener("focus", this.onMcpReturn);
    document.addEventListener("visibilitychange", this.onMcpReturn);
    const note = h(
      "p",
      "chat-mcp-note",
      "Disable and Enable are saved for this folder, as with /mcp in the terminal.",
    );
    this.mcpReloadEl = h("button", "chat-mcp-action", "Reload connectors");
    this.mcpReloadEl.type = "button";
    this.mcpReloadEl.title =
      "Pick up claude.ai connectors you connected, added or removed on claude.ai";
    this.mcpReloadEl.addEventListener("click", () =>
      this.mcpAction("reload", RELOAD_CONNECTORS),
    );
    const foot = h("div", "chat-mcp-foot");
    foot.append(note, this.mcpReloadEl);
    const box = h("div", "modal-box chat-mcp-box");
    box.append(header, this.mcpFilterEl, this.mcpListEl, foot);
    modal.append(backdrop, box);
    this.onMcpKey = (e) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      this.toggleMcp(false);
    };
    return modal;
  }

  toggleMcp(open) {
    if (open === !this.mcpModal.hidden) return;
    this.mcpModal.hidden = !open;
    this.mcpEl.setAttribute("aria-expanded", open);
    if (open) {
      document.addEventListener("keydown", this.onMcpKey, true);
      this.mcpFilterEl.value = "";
      this.showMcp();
      this.requestMcpStatus();
      if (!touchScreen()) this.mcpFilterEl.focus();
    } else {
      document.removeEventListener("keydown", this.onMcpKey, true);
      this.focus();
    }
  }

  // Toggling persists per folder (disabledMcpServers in ~/.claude.json), as
  // the CLI's own /mcp does. Each op's response triggers a fresh status.
  // Log in asks claude for the server's sign-in page and opens it here. A
  // server that redirects to localhost on claude's machine finishes by itself
  // when the browser runs there; from elsewhere, the page the browser ends on
  // is pasted back (callback).
  async mcpAction(action, serverName) {
    const login = this.mcpLogins.get(serverName);
    if (action === "open" && login) return this.hooks.openUrl(login.authUrl);
    if (action === "cancel") {
      this.mcpLogins.delete(serverName);
      return this.showMcp();
    }
    const callbackUrl = login?.pasted.trim();
    if (action === "callback" && !callbackUrl) return;
    const request = {
      reload: { subtype: "reload_connectors" },
      reconnect: { subtype: "mcp_reconnect", serverName },
      login: { subtype: "mcp_authenticate", serverName },
      callback: { subtype: "mcp_oauth_callback_url", serverName, callbackUrl },
      enable: { subtype: "mcp_toggle", serverName, enabled: true },
      disable: { subtype: "mcp_toggle", serverName, enabled: false },
    }[action];
    if (!request) return;
    this.mcpOps.set(serverName, null);
    this.showMcp();
    const id = await this.hooks.control?.(request);
    const early = id && this.mcpEarly.get(id);
    if (!id || early) {
      this.mcpEarly.delete(id);
      return this.finishMcpOp(serverName, early);
    }
    if (this.mcpOps.has(serverName)) this.mcpOps.set(serverName, id);
  }

  finishMcpOp(serverName, r) {
    this.mcpOps.delete(serverName);
    const auth = r?.response;
    if (auth?.authUrl) {
      this.mcpLogins.set(serverName, {
        authUrl: auth.authUrl,
        callbackExpected: !!auth.callbackExpected,
        pasted: "",
      });
      this.hooks.openUrl(auth.authUrl);
    } else if (r?.subtype === "success") this.mcpLogins.delete(serverName);
    this.showMcp();
    this.requestMcpStatus();
  }

  // A server that connected has finished signing in.
  settleMcpLogins() {
    for (const s of this.mcpServers)
      if (s.status === "connected" && this.mcpLogins.delete(s.name))
        this.note(`Logged in to ${s.name}.`, "dim");
  }

  showMcp() {
    this.settleMcpLogins();
    const servers = this.mcpServers;
    const connected = servers.filter((s) => s.status === "connected").length;
    const failed = servers.some((s) => s.status === "failed");
    this.mcpEl.hidden = !servers.length;
    this.mcpEl.classList.toggle("failed", failed);
    this.mcpEl.textContent = `MCP ${connected}/${servers.length}`;
    this.mcpEl.title = failed ? "Some MCP servers failed" : "MCP servers";
    const reloading = this.mcpOps.has(RELOAD_CONNECTORS);
    this.mcpReloadEl.disabled = reloading;
    this.mcpReloadEl.textContent = reloading
      ? "Reloading…"
      : "Reload connectors";
    const count = (status) => servers.filter((s) => s.status === status).length;
    this.mcpSummaryEl.textContent = MCP_SECTIONS.map(([status, , summary]) =>
      count(status) ? `${count(status)} ${summary}` : "",
    )
      .filter(Boolean)
      .join(" · ");
    const q = this.mcpFilterEl.value.trim().toLowerCase();
    const shown = servers
      .filter((s) => s.name.toLowerCase().includes(q))
      .sort((a, b) => a.name.localeCompare(b.name));
    const known = new Set(MCP_SECTIONS.map(([status]) => status));
    const sections = [
      ...MCP_SECTIONS,
      ...[...new Set(shown.map((s) => s.status))]
        .filter((status) => !known.has(status))
        .map((status) => [status, String(status)]),
    ];
    const els = [];
    for (const [status, label, , hint] of sections) {
      const rows = shown.filter((s) => s.status === status);
      if (!rows.length) continue;
      const head = h("div", "chat-mcp-section", label);
      head.append(h("span", "chat-mcp-section-count", String(rows.length)));
      els.push(head);
      if (hint) els.push(h("p", "chat-mcp-hint", hint));
      els.push(...rows.map((s) => this.mcpRow(s)));
    }
    if (!els.length) {
      const empty = servers.length
        ? "No servers match."
        : this.mcpLoaded
          ? "No MCP servers are configured for this folder."
          : "Loading…";
      els.push(h("p", "chat-mcp-hint", empty));
    }
    const typing = document.activeElement?.dataset?.callbackFor;
    this.mcpListEl.replaceChildren(...els);
    if (typing)
      [...this.mcpListEl.querySelectorAll("input[data-callback-for]")]
        .find((i) => i.dataset.callbackFor === typing)
        ?.focus();
  }

  mcpRow(s) {
    const li = h("div", `chat-mcp-row ${s.status}`);
    const login = this.mcpLogins.get(s.name);
    const detail = login
      ? login.callbackExpected
        ? "Sign in, then wait here. If the browser ends on a page that won't load, paste its address below."
        : "Sign in on claude.ai, then use Reload connectors."
      : s.status === "connected"
        ? `${s.toolCount ?? 0} tool${s.toolCount === 1 ? "" : "s"}`
        : s.status === "failed"
          ? s.error || "Failed to connect"
          : "";
    const main = h("span", "chat-mcp-main");
    main.append(h("span", "chat-mcp-name", s.name));
    if (s.scope) main.append(h("span", "chat-mcp-scope", s.scope));
    li.append(h("span", "chat-mcp-dot"), main);
    if (detail) li.append(h("span", "chat-mcp-detail", detail));
    const actions = h("span", "chat-mcp-actions");
    const button = (action, label, title) => {
      const b = h("button", "chat-mcp-action", label);
      b.type = "button";
      b.title = title;
      b.dataset.action = action;
      b.dataset.server = s.name;
      actions.append(b);
    };
    if (this.mcpOps.has(s.name)) actions.append(h("span", "", "Working…"));
    else if (login) {
      button("open", "Open sign-in page", "Open the sign-in page again");
      button("cancel", "Cancel", "Stop waiting for this sign-in");
    } else if (s.status === "disabled")
      button("enable", "Enable", "Enable in this folder");
    else {
      if (s.status === "failed")
        button("reconnect", "Reconnect", "Try connecting again");
      if (s.status === "needs-auth") {
        button("reconnect", "Reconnect", "Try the saved login again");
        button("login", "Log in", "Open this server's sign-in page");
      }
      button("disable", "Disable", "Disable in this folder");
    }
    li.append(actions);
    if (login?.callbackExpected) {
      const form = h("div", "chat-mcp-callback");
      const input = h("input", "chat-mcp-callback-input");
      input.placeholder = "http://localhost:…/callback?code=…";
      input.value = login.pasted;
      input.dataset.callbackFor = s.name;
      const submit = h("button", "chat-mcp-action", "Submit");
      submit.type = "button";
      submit.dataset.action = "callback";
      submit.dataset.server = s.name;
      form.append(input, submit);
      li.append(form);
    }
    return li;
  }

  // Ambient tasks (watchers, transcript-less work) are not activity, so the
  // CLI asks hosts to leave them out of indicators.
  showTasks(tasks) {
    const active = (Array.isArray(tasks) ? tasks : []).filter(
      (t) => !t.ambient,
    );
    const n = active.length;
    this.tasksEl.hidden = !n;
    this.tasksEl.replaceChildren(
      h("span", "chat-tasks-dot"),
      h("span", "", `${n} background task${n === 1 ? "" : "s"}`),
    );
    this.tasksEl.title = active.map((t) => t.description).join("\n");
    this.tasksListEl.replaceChildren(
      ...active.map((t) => h("li", "", t.description || t.task_type)),
    );
    if (!n) {
      this.tasksListEl.hidden = true;
      this.tasksEl.setAttribute("aria-expanded", false);
    }
  }

  focus() {
    if (!touchScreen()) this.input.focus();
  }

  // The log keeps only previews; the full image is known to the client that
  // attached it.
  lightbox(thumb) {
    const box = h("div", "chat-lightbox");
    const img = h("img");
    img.src = this.fullImages.get(thumb) || thumb;
    img.alt = "Image";
    box.append(img);
    const close = () => {
      box.remove();
      document.removeEventListener("keydown", onKey, true);
    };
    const onKey = (e) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      close();
    };
    box.addEventListener("click", close);
    document.addEventListener("keydown", onKey, true);
    this.root.append(box);
  }

  dispose() {
    this.resizeObserver?.disconnect();
    this.imageObserver?.disconnect();
    clearInterval(this.timer);
    clearTimeout(this.renderTimer);
    this.modePicker.close();
    this.modelPicker.close();
    this.effortPicker.close();
    document.removeEventListener("keydown", this.onMcpKey, true);
    window.removeEventListener("focus", this.onMcpReturn);
    document.removeEventListener("visibilitychange", this.onMcpReturn);
    this.root.remove();
  }

  // Terminal-interface stand-ins used by shared session plumbing.
  paste(text) {
    const { selectionStart: a, selectionEnd: b, value } = this.input;
    this.input.value = value.slice(0, a) + text + value.slice(b);
    this.input.selectionStart = this.input.selectionEnd = a + text.length;
    this.autosize();
  }
  write(text) {
    if (typeof text !== "string") return;
    // eslint-disable-next-line no-control-regex
    const plain = text.replace(/\x1b\[[0-9;]*m/g, "").trim();
    if (plain) this.note(plain);
  }
  writeln(text) {
    this.write(text);
  }
  registerCharacterJoiner() {
    return null;
  }
  deregisterCharacterJoiner() {}

  // The last `count` lines of the conversation as plain text.
  text(count) {
    const parts = [...this.log.children]
      .flatMap((el) =>
        el.matches(".chat-group") ? [...el.lastChild.children] : [el],
      )
      .map((el) => el.dataset.plain ?? el.textContent)
      .filter(Boolean);
    return parts.join("\n\n").split("\n").slice(-count).join("\n");
  }

  markEnded() {
    this.ended = true;
    this.setBusy(false);
    this.showTasks([]);
    this.showPromptSuggestion("");
    for (const msg of this.log.querySelectorAll(".chat-msg.queued"))
      msg.classList.remove("queued");
    this.note("Session ended. Restart it from the session's menu.");
    this.input.disabled = true;
  }

  setInit(init) {
    if (!init) return;
    if (Array.isArray(init.commands)) this.commands = init.commands;
    if (init.current_permission_mode)
      this.setMode(init.current_permission_mode);
    if (Array.isArray(init.models)) {
      this.models = init.models;
      const named = (m) =>
        init.models.find(
          (o) => o.value !== m.value && o.resolvedModel === m.resolvedModel,
        )?.displayName || m.description;
      this.modelPicker.setItems(
        init.models.map((m) => ({
          value: m.value,
          label: m.displayName || m.value,
          description: m.description,
          short: m.value === "default" ? named(m) : undefined,
        })),
      );
      this.modelPicker.el.hidden = false;
    }
    this.showEffortLevels();
    this.requestSettings();
    this.requestContext();
    this.requestMcpStatus();
  }

  setMode(mode) {
    this.modePicker.set(mode);
  }

  requestContext() {
    if (!this.replaying) this.hooks.control?.({ subtype: "get_context_usage" });
  }

  showUsage() {
    const pct = (v) => `${Math.round(v)}%`;
    const time = (secs, withDay) =>
      new Date(secs * 1000).toLocaleString([], {
        ...(withDay && { weekday: "short" }),
        hour: "2-digit",
        minute: "2-digit",
        hourCycle: "h23",
      });
    const parts = [];
    if (this.usage.ctx != null) parts.push(`ctx ${pct(this.usage.ctx)}`);
    for (const [key, label, withDay] of [
      ["five_hour", "5h", false],
      ["seven_day", "7d", true],
    ]) {
      const w = this.usage.windows[key];
      if (!w || typeof w.utilization !== "number") continue;
      const reset = w.resetsAt ? ` → ${time(w.resetsAt, withDay)}` : "";
      parts.push(`${label} ${pct(w.utilization * 100)}${reset}`);
    }
    this.usageEl.textContent = parts.join(" · ");
    this.usageEl.hidden = !parts.length;
  }

  // The live effort is only reported by get_settings (applied.effort); its
  // response is handled in applyControlResponse.
  requestSettings() {
    this.hooks.control?.({ subtype: "get_settings" });
  }

  showEffortLevels() {
    const m = this.models.find((m) => m.value === this.modelPicker.value);
    const levels = m?.supportedEffortLevels?.length
      ? m.supportedEffortLevels
      : EFFORT_LEVELS;
    this.effortPicker.setItems(
      levels.map((value) => ({
        value,
        label: EFFORT_LABELS[value] || value[0].toUpperCase() + value.slice(1),
      })),
    );
    this.effortPicker.el.hidden =
      m?.supportsEffort === false || this.effortPicker.value == null;
  }

  showEffort(effort) {
    this.effortPicker.set(effort);
    this.showEffortLevels();
  }

  // The CLI reports the resolved model id (claude-opus-5-5), which several
  // aliases can share; keep the current pick if it resolves to that id.
  showModel(id) {
    const resolves = (value) =>
      value === id ||
      this.models.some((m) => m.value === value && m.resolvedModel === id);
    if (resolves(this.modelPicker.value)) return;
    const match =
      this.models.find((m) => m.value === id) ||
      this.models.find((m) => m.resolvedModel === id && m.value !== "default");
    this.modelPicker.set(match ? match.value : id);
    this.showEffortLevels();
  }

  setBusy(busy) {
    this.busy = !!busy;
    this.statusEl.hidden = !this.busy;
    clearInterval(this.timer);
    if (!this.busy) {
      this.statusDetail = "";
      return;
    }
    this.busySince ??= Date.now();
    const tick = () => {
      const secs = Math.round(
        (Date.now() - (this.busySince || Date.now())) / 1000,
      );
      this.statusText.textContent = `${this.statusDetail || "Working"} · ${secs}s`;
    };
    tick();
    this.timer = setInterval(tick, 1000);
  }

  loadHistory(entries) {
    for (const ev of entries) this.apply(ev, true);
    this.finishStaleTools();
    this.scrollToEnd();
  }

  // Where a dormant view starts: the backend's chat_status, not a replay.
  setStatus({ busy, seq, waiting, lastReply }) {
    this.lastSeq = seq;
    this.waiting = new Set(waiting);
    this.lastReply = lastReply ? { text: lastReply, plain: null } : null;
    this.setBusy(busy);
  }

  // Back to dormant, keeping what the session list reads.
  sleep() {
    const { busy, lastSeq, lastReply } = this;
    const waiting = [...this.perms]
      .filter(([, card]) => !card.classList.contains("resolved"))
      .map(([id]) => id);
    this.reset();
    this.dormant = true;
    this.setStatus({ busy, seq: lastSeq, waiting });
    this.lastReply = lastReply;
  }

  applySnapshot(snap) {
    this.setInit(snap.init);
    this.replaying = true;
    try {
      this.applyEvents(snap.events);
    } finally {
      this.replaying = false;
    }
    this.setBusy(snap.busy);
    this.scrollToEnd();
    this.refreshLocation();
  }

  // claude can move to another folder (a -w worktree) or switch branches during
  // a turn, and so can a ! command, so this re-reads after each.
  refreshLocation() {
    const seq = ++this.locationSeq;
    this.hooks
      .location?.()
      ?.then((loc) => {
        if (seq === this.locationSeq && loc) this.showLocation(loc);
      })
      .catch(() => {});
  }

  showLocation({ cwd, branch }) {
    this.location = { cwd, branch: branch || null };
    // The leading LRM keeps a path that starts with "/" reading left to right
    // inside the rtl box, which is there to elide the start, not the end.
    this.pathEl.textContent = "\u200e" + cwd;
    this.branchEl.replaceChildren();
    if (branch) this.branchEl.append(icon("branch"), h("span", null, branch));
    this.locationEl.title = `${cwd}${branch ? ` (${branch})` : ""}\nClick to copy the path`;
    this.locationEl.hidden = !cwd;
  }

  applyEvents(events) {
    for (const ev of events) {
      if (ev.seq) {
        if (ev.seq <= this.lastSeq) continue;
        this.lastSeq = ev.seq;
      }
      this.apply(ev, false);
    }
    if (!this.dormant) this.grown();
  }

  grown() {
    this.prevHeight = this.height;
    this.height = this.scroller.scrollHeight;
    if (this.follow) this.scrollToEnd();
    this.showToBottom();
  }

  showToBottom() {
    const s = this.scroller;
    this.toBottom.hidden = s.scrollHeight - s.scrollTop - s.clientHeight < 80;
  }

  scrollToEnd() {
    this.follow = true;
    this.scroller.scrollTop = this.scroller.scrollHeight;
    this.autoTop = this.scroller.scrollTop;
  }

  keepEnd() {
    if (this.follow) this.scrollToEnd();
    this.showToBottom();
  }

  add(el, plain) {
    if (plain != null) el.dataset.plain = plain;
    if (el.matches(".chat-tool, .chat-thinking")) this.addAction(el);
    else this.log.append(el);
    return el;
  }

  // Back-to-back tool calls and thinking share a group. Collapsed, it shows
  // only the latest action, so a running turn still shows what it is doing.
  addAction(el) {
    let group = this.log.lastElementChild;
    if (!group?.matches(".chat-group")) {
      group = h("div", "chat-group single");
      const head = h("button", "chat-group-head");
      head.type = "button";
      head.append(
        icon("layers"),
        h("span", "chat-tool-name"),
        icon("chevron", "chat-chevron"),
      );
      head.addEventListener("click", () => group.classList.toggle("open"));
      group.append(head, h("div", "chat-group-body"));
      this.log.append(group);
    }
    const body = group.lastChild;
    body.append(el);
    const n = body.children.length;
    group.classList.toggle("single", n < 2);
    group.querySelector(".chat-tool-name").textContent = `${n} actions`;
  }

  note(text, cls = "") {
    return this.add(h("div", `chat-note ${cls}`.trim(), text));
  }

  // `images`: a preview data URL per attached image, or null when there is
  // none to show (images from the transcript aren't kept).
  userMessage(
    text,
    images = [],
    peer = images.length ? null : peerMessage(text),
  ) {
    const msg = h("div", "chat-msg user");
    if (peer) {
      msg.classList.add("peer");
      msg.append(peerBubble(peer));
    } else {
      const bubble = h("div", "chat-bubble");
      if (images.length) {
        const row = h("div", "chat-thumbs");
        row.append(...images.map(imageThumb));
        bubble.append(row);
      }
      if (text) bubble.append(h("div", "chat-bubble-text", text));
      msg.append(bubble);
    }
    this.stamp(msg);
    const marks = images.map(() => "[image]").join(" ");
    return this.add(msg, `> ${[marks, text].filter(Boolean).join(" ")}`);
  }

  // A queued message stays in claude's queue until a turn takes it in: Edit
  // withdraws it into the composer, Send now stops the turn to run it.
  queuedActions(msg, ev) {
    msg.dataset.uuid = ev.uuid;
    const row = h("div", "chat-perm-actions chat-queued-actions");
    const button = (label, onClick) => {
      const b = h("button", null, label);
      b.type = "button";
      b.addEventListener("click", onClick);
      return b;
    };
    msg.classList.add("editable");
    msg.queuedText = ev.text;
    msg.queuedImages = !!ev.images?.length;
    row.append(button("Edit", () => this.editQueued(msg)));
    row.append(button("Send now", () => this.sendNow(ev.uuid)));
    msg.append(row);
  }

  // The full images are fetched first: the backend forgets them once claude
  // confirms the withdrawal.
  async editQueued(msg) {
    const uuid = msg.dataset.uuid;
    if (this.editing?.uuid === uuid) return;
    this.editing = { uuid, text: msg.queuedText, images: [] };
    if (msg.queuedImages) {
      try {
        this.editing.images = await this.hooks.queuedImages(uuid);
      } catch (e) {
        this.editing = null;
        return this.note(`Couldn't edit: ${e?.message || e}`, "error");
      }
    }
    this.hooks.control({ subtype: "cancel_async_message", message_uuid: uuid });
  }

  sendNow(uuid) {
    this.sendingNow = true;
    this.hooks.control({
      subtype: "interrupt",
      send_now: true,
      ...(uuid && { message_uuid: uuid }),
    });
  }

  // claude's answer to a withdrawal, from any client; only the one that asked
  // gets the text back.
  withdrawn(uuid, cancelled) {
    const mine = this.editing?.uuid === uuid ? this.editing : null;
    if (mine) this.editing = null;
    const msg = this.log.querySelector(`.chat-msg.queued[data-uuid="${uuid}"]`);
    if (!cancelled || !msg) {
      if (mine) this.note("Already sent to claude.", "dim");
      return;
    }
    msg.remove();
    if (!mine) return;
    this.input.value = [mine.text, this.input.value].filter(Boolean).join("\n");
    for (const img of mine.images) this.attachImage(img);
    this.autosize();
    this.focus();
  }

  commandOutput(text) {
    return this.add(
      this.copyable(h("pre", "chat-pre chat-output", text)),
      text,
    );
  }

  // Wraps a <pre> with a copy button; other elements pass through. A code
  // block gets a header with its language, a wrap toggle and the copy button.
  copyable(el, code = false) {
    if (el.tagName !== "PRE") return el;
    // A trailing newline selects as a full-width empty line.
    let end = el;
    while (end.lastChild) end = end.lastChild;
    if (end.nodeType === Node.TEXT_NODE) end.data = end.data.replace(/\n$/, "");
    const button = (cls, name, label, onClick) => {
      const btn = h("button", cls);
      btn.type = "button";
      btn.title = label;
      btn.setAttribute("aria-label", label);
      btn.append(icon(name));
      btn.addEventListener("click", onClick);
      return btn;
    };
    const copy = button("chat-copy", "copy", "Copy", () =>
      this.hooks.copy?.(el.textContent),
    );
    const wrap = h("div", "chat-copy-wrap");
    el.replaceWith(wrap);
    if (!code) {
      wrap.append(el, copy);
      return wrap;
    }
    wrap.classList.add("chat-code");
    const lang =
      el.querySelector("code")?.className.match(/language-(\S+)/)?.[1] ||
      "text";
    const toggle = button("chat-wrap", "wrap", "Wrap lines", () =>
      toggle.setAttribute(
        "aria-pressed",
        String(!wrap.classList.toggle("nowrap")),
      ),
    );
    toggle.setAttribute("aria-pressed", "true");
    const head = h("div", "chat-code-head");
    head.append(h("span", "chat-code-lang", lang), toggle, copy);
    wrap.append(head, el);
    return wrap;
  }

  setMarkdown(el, text) {
    el.innerHTML = markdown(text);
    for (const pre of el.querySelectorAll("pre")) this.copyable(pre, true);
    for (const img of el.querySelectorAll("img[data-local-src]"))
      img.replaceWith(this.imageSlot({ path: img.dataset.localSrc }));
  }

  // A placeholder for an image kept in the transcript, filled in once it
  // scrolls into view: a long chat may hold many, each fetched separately.
  imageSlot(query) {
    const slot = h("span", "chat-thumb chat-thumb-none", "Image");
    if (query.path) slot.title = query.path;
    slot.imageQuery = query;
    this.imageObserver ??= new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (!e.isIntersecting) continue;
          this.imageObserver.unobserve(e.target);
          this.loadImage(e.target);
        }
      },
      { root: this.scroller, rootMargin: "200px" },
    );
    this.imageObserver.observe(slot);
    return slot;
  }

  async loadImage(slot) {
    const q = slot.imageQuery;
    const key = q.toolUseId ? `tool:${q.toolUseId}` : `path:${q.path}`;
    if (!this.images.has(key))
      this.images.set(
        key,
        Promise.resolve(this.hooks.image?.(q)).catch(() => null),
      );
    const image = await this.images.get(key);
    if (!image) {
      slot.textContent = q.path
        ? `Image not available: ${q.path}`
        : "Image not available";
      return;
    }
    const img = h("img", "chat-thumb");
    img.src = `data:${image.mediaType};base64,${image.data}`;
    img.alt = q.path ? q.path.split("/").pop() : "Image";
    slot.replaceWith(img);
  }

  bashOutput(ev) {
    const text = [ev.stdout, ev.stderr]
      .map(trimBlankLines)
      .filter(Boolean)
      .join("\n");
    if (text) this.commandOutput(text);
    else this.note("No output", "dim");
    if (ev.code != null && ev.code !== 0 && !ev.timed_out)
      this.note(`Exit code ${ev.code}`, "dim");
  }

  assistantText(text, el) {
    const box = el || h("div", "chat-msg assistant chat-md");
    this.setMarkdown(box, text);
    box.dataset.plain = text;
    this.stamp(box);
    if (!el) this.add(box);
    this.lastReply = { text, plain: null };
    return box;
  }

  // The latest reply as one line of plain text, for the session list. Parsed
  // in an inert document so its images don't load.
  lastReplyText() {
    const r = this.lastReply;
    if (!r) return "";
    r.plain ??= new DOMParser()
      .parseFromString(markdown(r.text), "text/html")
      .body.textContent.replace(/\s+/g, " ")
      .trim();
    return r.plain;
  }

  thinking(text, el) {
    const box = el || h("details", "chat-thinking");
    if (!el) {
      const summary = h("summary");
      summary.append(
        icon("brain"),
        h("span", "chat-tool-name", "Thinking"),
        icon("chevron", "chat-chevron"),
      );
      box.append(summary, h("div", "chat-thinking-body"));
      box.dataset.plain = "";
      this.add(box);
    }
    box.lastChild.textContent = text;
    return box;
  }

  // Live events carry Mandor's receive time; transcript entries their own.
  stamp(el) {
    const ms = this.event?.at ?? Date.parse(this.event?.timestamp);
    if (ms) el.dataset.time = messageTime(ms);
  }

  apply(ev, history) {
    if (this.dormant) return this.track(ev);
    this.event = ev;
    switch (ev.type) {
      case "mandor_user": {
        if (!history) this.follow = true;
        this.showPromptSuggestion("");
        this.busySince = null;
        this.setBusy(true);
        const msg = this.userMessage(
          ev.text,
          Array.isArray(ev.images) ? ev.images : [],
        );
        if (ev.queued) {
          msg.classList.add("queued");
          msg.dataset.queued = ev.queued;
          if (ev.uuid) this.queuedActions(msg, ev);
        }
        return msg;
      }
      // From claude's own SendMessage tool; Mandor's arrive as mandor_user.
      case "mandor_peer":
        return this.userMessage(`Message from ${ev.from}:\n${ev.text}`, [], {
          from: ev.from,
          body: ev.text,
        });
      case "mandor_delivered":
        for (const id of ev.ids || [])
          this.log
            .querySelector(`.chat-msg.queued[data-queued="${Number(id)}"]`)
            ?.classList.remove("queued");
        return;
      case "mandor_bash":
        if (!history) this.follow = true;
        this.showPromptSuggestion("");
        return this.userMessage(`! ${ev.command}`);
      case "mandor_bash_output":
        if (!history && !this.replaying) this.refreshLocation();
        return this.bashOutput(ev);
      case "user":
        return this.applyUser(ev);
      case "assistant":
        return this.applyAssistant(ev, history);
      case "stream_event":
        return this.applyPartial(ev);
      case "result":
        if (!history) this.requestContext();
        if (!history && !this.replaying) this.refreshLocation();
        return this.applyResult(ev);
      case "rate_limit_event":
        this.usage.windows = {
          ...this.usage.windows,
          ...ev.rate_limit_info?.unifiedWindows,
        };
        return this.showUsage();
      case "system":
        return this.applySystem(ev);
      case "control_request":
        if (ev.request?.subtype === "can_use_tool") this.permission(ev);
        return;
      case "control_cancel_request":
        return this.resolve(ev.request_id, "Cancelled");
      case "mandor_resolved":
        return this.resolve(
          ev.request_id,
          ev.behavior === "allow" ? "Allowed" : "Denied",
        );
      case "control_response":
        return this.applyControlResponse(ev);
      case "prompt_suggestion":
        return this.showPromptSuggestion(ev.suggestion);
      case "conversation_reset":
        return this.note("Conversation cleared");
      case "mandor_stderr":
        return this.note(ev.text, "dim");
    }
  }

  // A dormant view (its session isn't shown) builds no DOM; it keeps only
  // what the session list reads, as apply() would set it, until app.js
  // rebuilds it on show.
  track(ev) {
    switch (ev.type) {
      case "mandor_user":
        this.busySince = null;
        return this.setBusy(true);
      case "assistant": {
        if (ev.parent_tool_use_id) return;
        this.setBusy(true);
        const content = ev.message?.content;
        const blocks = Array.isArray(content)
          ? content
          : [{ type: "text", text: String(content ?? "") }];
        for (const b of blocks)
          if (b.type === "text" && b.text?.trim())
            this.lastReply = { text: b.text, plain: null };
        return;
      }
      case "stream_event":
        if (!ev.parent_tool_use_id && ev.event?.type === "message_start")
          this.setBusy(true);
        return;
      case "result":
        this.busySince = null;
        return this.setBusy(false);
      case "system":
        if (ev.subtype === "init") this.setBusy(true);
        return;
      case "control_request":
        if (ev.request?.subtype === "can_use_tool")
          this.waiting.add(ev.request_id);
        return;
      case "control_cancel_request":
      case "mandor_resolved":
        this.waiting.delete(ev.request_id);
    }
  }

  applyUser(ev) {
    if (ev.isMeta) return;
    if (ev.isCompactSummary) return this.note("Conversation compacted");
    const content = ev.message?.content;
    // Live, claude injects text of its own as synthetic messages (compaction
    // summaries, skill bodies); only replayed command output is shown.
    if (ev.isSynthetic && (!ev.isReplay || typeof content === "string")) return;
    const parent = ev.parent_tool_use_id;
    if (Array.isArray(content)) {
      const images = parent ? [] : content.filter((b) => b.type === "image");
      const typed = [];
      for (const block of content) {
        if (block.type === "tool_result") this.toolResult(block);
        else if (block.type === "text" && !parent) {
          const c = classifyUserText(block.text);
          if (images.length && c.kind === "text") typed.push(c.text);
          else this.userText(block.text);
        }
      }
      if (images.length)
        this.userMessage(
          typed.join("\n"),
          images.map(() => null),
        );
      return;
    }
    if (typeof content === "string" && !parent) this.userText(content);
  }

  userText(text) {
    const c = classifyUserText(text);
    if (c.kind === "text") this.userMessage(c.text);
    else if (c.kind === "command") this.userMessage(c.text);
    else if (c.kind === "output") this.commandOutput(c.text);
    else if (c.kind === "note") this.note(c.text);
  }

  applyAssistant(ev, history) {
    const msg = ev.message || {};
    const blocks = Array.isArray(msg.content)
      ? msg.content
      : [{ type: "text", text: String(msg.content ?? "") }];
    const parent = ev.parent_tool_use_id;
    if (parent) {
      const tool = this.tools.get(parent);
      if (!tool) return;
      for (const b of blocks) {
        if (b.type === "tool_use")
          tool.sub.append(
            h("div", null, `${b.name} ${toolArg(b.name, b.input, this.cwd)}`),
          );
        else if (b.type === "text" && b.text?.trim())
          tool.sub.append(h("div", "dim", b.text.trim().split("\n")[0]));
      }
      return;
    }
    if (!history) this.setBusy(true);
    for (const b of blocks) {
      if (b.type === "text") {
        if (!b.text?.trim()) continue;
        this.assistantText(b.text, this.takeStreamed(msg.id, "text"));
      } else if (b.type === "thinking") {
        const el = this.takeStreamed(msg.id, "thinking");
        if (b.thinking?.trim()) this.thinking(b.thinking, el);
        else el?.remove();
      } else if (b.type === "tool_use") {
        this.toolCard(b);
      }
    }
  }

  // The element a streamed block was drawn in, so the final block replaces it.
  takeStreamed(msgId, type) {
    const s = this.stream;
    if (!s || s.id !== msgId) return null;
    const item = s.items.find((x) => !x.taken && x.type === type);
    if (!item) return null;
    item.taken = true;
    return item.el;
  }

  applyPartial(ev) {
    if (ev.parent_tool_use_id) return;
    const e = ev.event || {};
    if (e.type === "message_start") {
      this.stream = { id: e.message?.id, items: [], byIndex: new Map() };
      this.setBusy(true);
      return;
    }
    const s = this.stream;
    if (!s) return;
    if (e.type === "content_block_start") {
      const type = e.content_block?.type;
      if (type !== "text" && type !== "thinking") return;
      const el =
        type === "text"
          ? this.add(h("div", "chat-msg assistant chat-md streaming"))
          : this.thinking("");
      const item = { type, el, text: "" };
      s.items.push(item);
      s.byIndex.set(e.index, item);
    } else if (e.type === "content_block_delta") {
      const item = s.byIndex.get(e.index);
      if (!item || item.taken) return;
      if (e.delta?.type === "text_delta") {
        item.text += e.delta.text;
        this.scheduleStreamRender(item);
      } else if (e.delta?.type === "thinking_delta") {
        item.text += e.delta.thinking;
        item.el.lastChild.textContent = item.text;
      }
    }
  }

  scheduleStreamRender(item) {
    this.pendingRender = item;
    if (this.renderTimer) return;
    this.renderTimer = setTimeout(() => {
      this.renderTimer = null;
      const it = this.pendingRender;
      if (it && !it.taken) {
        this.setMarkdown(it.el, it.text);
        this.grown();
      }
    }, STREAM_RENDER_MS);
  }

  applyResult(ev) {
    this.setBusy(false);
    this.busySince = null;
    this.stream = null;
    this.finishStaleTools();
    for (const el of this.log.querySelectorAll(".streaming"))
      el.classList.remove("streaming");
    if (ev.subtype === "error_during_execution") {
      // An interrupt usually arrives as a "[Request interrupted…]" user event first.
      const last = this.log.lastElementChild;
      if (!last?.matches(".chat-note") || last.textContent !== "Interrupted")
        this.note("Interrupted");
    } else if (ev.is_error)
      this.note(`Error: ${ev.result || ev.subtype}`, "error");
  }

  applySystem(ev) {
    switch (ev.subtype) {
      case "init":
        this.setBusy(true);
        if (!this.replaying) this.refreshLocation();
        if (ev.model) this.showModel(ev.model);
        if (ev.permissionMode) this.setMode(ev.permissionMode);
        if (!this.commands.length && Array.isArray(ev.slash_commands))
          this.commands = ev.slash_commands.map((name) => ({ name }));
        if (Array.isArray(ev.mcp_servers)) this.mergeMcpStatus(ev.mcp_servers);
        return;
      case "status":
        if (ev.permissionMode) this.setMode(ev.permissionMode);
        this.statusDetail =
          ev.status === "compacting"
            ? "Compacting"
            : ev.status === "requesting"
              ? "Working"
              : this.statusDetail;
        return;
      case "compact_boundary":
        return this.note("Conversation compacted");
      case "bridge_state": {
        // claude reports the state again on every reconnect; note changes only.
        const text = `Remote control: ${ev.state}`;
        const last = this.log.lastElementChild;
        if (last?.matches(".chat-note") && last.textContent === text) return;
        return this.note(text, "dim");
      }
      case "background_tasks_changed":
        return this.showTasks(ev.tasks);
      case "task_notification":
        // A task started by a tool call (a Bash command, an agent) is already
        // shown by that call's card; its summary is often just the command.
        if (ev.summary && !this.tools.has(ev.tool_use_id))
          this.note(ev.summary, "dim");
        return;
    }
  }

  // A turn's init reports only name and status, and may leave out disabled
  // servers, so it updates what mcp_status reported rather than replacing it.
  mergeMcpStatus(list) {
    const servers = new Map(this.mcpServers.map((s) => [s.name, s]));
    for (const s of list)
      if (s?.name)
        servers.set(s.name, {
          ...servers.get(s.name),
          name: s.name,
          status: s.status,
        });
    this.mcpServers = [...servers.values()];
    this.showMcp();
  }

  applyControlResponse(ev) {
    const r = ev.response || {};
    if (r.request_id === "mandor_init" && r.response) {
      return this.setInit(r.response);
    }
    if (r.subtype === "error") this.note(`Error: ${r.error}`, "error");
    const op = [...this.mcpOps].find(([, id]) => id === r.request_id);
    if (op) this.finishMcpOp(op[0], r);
    else if (this.mcpOps.size && r.request_id)
      this.mcpEarly.set(r.request_id, r);
    if (Array.isArray(r.response?.mcpServers)) {
      this.mcpLoaded = true;
      this.mcpServers = r.response.mcpServers.filter((s) => s?.name);
      return this.showMcp();
    }
    if (typeof r.response?.cancelled === "boolean" && r.response.message_uuid)
      return this.withdrawn(r.response.message_uuid, r.response.cancelled);
    if (r.response?.send_now && this.sendingNow) {
      this.sendingNow = false;
      if (r.response.send_now === "nothing_waiting")
        this.note("Nothing waiting to send.", "dim");
    }
    if (typeof r.response?.model === "string") this.showModel(r.response.model);
    const effort = r.response?.applied?.effort;
    if (typeof effort === "string") this.showEffort(effort);
    const ctx = r.response?.contextUsage?.percentage;
    if (typeof ctx === "number") {
      this.usage.ctx = ctx;
      this.showUsage();
    }
    const url = r.response?.session_url;
    if (url) {
      const n = this.note("Remote control on: ");
      const a = h("a", null, url);
      a.href = url;
      n.append(a);
    }
  }

  toolCard(block) {
    const card = h("details", "chat-tool pending");
    const summary = h("summary");
    summary.append(
      icon(toolIcon(block.name)),
      h("span", "chat-tool-name", block.name),
      h("span", "chat-tool-arg", toolArg(block.name, block.input, this.cwd)),
      h("span", "chat-tool-state"),
      icon("chevron", "chat-chevron"),
    );
    const body = h("div", "chat-tool-body");
    body.append(this.copyable(toolInputView(block.name, block.input)));
    const sub = h("div", "chat-tool-sub");
    const result = h("pre", "chat-pre chat-tool-result");
    result.hidden = true;
    body.append(sub, result);
    card.append(summary, body);
    this.add(card, `[${block.name}] ${toolArg(block.name, block.input)}`);
    this.tools.set(block.id, { card, result, sub });
  }

  toolResult(block) {
    const tool = this.tools.get(block.tool_use_id);
    if (!tool) return;
    const parts = Array.isArray(block.content) ? block.content : null;
    const hasImage = parts?.some((p) => p.type === "image");
    const text = toolResultText(
      hasImage ? parts.filter((p) => p.type !== "image") : block.content,
    );
    tool.card.classList.remove("pending");
    tool.card.classList.add(block.is_error ? "error" : "done");
    if (text.trim()) {
      tool.result.textContent = text;
      tool.result.hidden = false;
    }
    if (hasImage && !tool.image) {
      tool.image = this.imageSlot({ toolUseId: block.tool_use_id });
      tool.result.before(tool.image);
    }
  }

  finishStaleTools() {
    for (const { card } of this.tools.values())
      if (card.classList.contains("pending")) {
        card.classList.remove("pending");
        card.classList.add("stopped");
      }
  }

  permission(ev) {
    const id = ev.request_id;
    if (this.perms.has(id)) return;
    const r = ev.request;
    const input = r.input || {};
    const card = h("div", "chat-perm");
    const buttons = h("div", "chat-perm-actions");
    const answer = (response) => {
      card.classList.add("busy");
      this.hooks.answer(id, response);
    };
    const button = (label, cls, fn) => {
      const b = h("button", cls, label);
      b.type = "button";
      b.addEventListener("click", fn);
      buttons.append(b);
      return b;
    };
    const feedback = h("input", "chat-perm-feedback");
    feedback.placeholder = "Optional: tell claude what to do instead";
    const deny = (fallback) =>
      answer({
        behavior: "deny",
        message: feedback.value.trim() || fallback,
      });

    if (r.tool_name === "AskUserQuestion") {
      card.append(h("div", "chat-perm-title", "Claude has a question"));
      const picks = [];
      for (const q of input.questions || []) {
        const box = h("div", "chat-question");
        box.append(h("div", "chat-question-text", q.question));
        const chosen = new Set();
        const opts = h("div", "chat-question-options");
        for (const o of q.options || []) {
          const b = h("button", "chat-option", o.label);
          b.type = "button";
          if (o.description) b.title = o.description;
          b.addEventListener("click", () => {
            if (!q.multiSelect) {
              chosen.clear();
              for (const x of opts.children) x.classList.remove("on");
            }
            if (chosen.has(o.label)) {
              chosen.delete(o.label);
              b.classList.remove("on");
            } else {
              chosen.add(o.label);
              b.classList.add("on");
            }
          });
          opts.append(b);
        }
        const other = h("input", "chat-perm-feedback");
        other.placeholder = "Other answer";
        box.append(opts, other);
        card.append(box);
        picks.push({ q, chosen, other });
      }
      button("Submit", "btn-primary", () => {
        const answers = {};
        for (const { q, chosen, other } of picks) {
          const val = other.value.trim() || [...chosen].join(", ");
          if (val) answers[q.question] = val;
        }
        answer({ behavior: "allow", updatedInput: { ...input, answers } });
      });
      button("Skip", "btn-secondary", () =>
        answer({ behavior: "deny", message: "The user skipped the question." }),
      );
    } else if (r.tool_name === "ExitPlanMode") {
      card.append(h("div", "chat-perm-title", "Ready to implement this plan?"));
      const plan = h("div", "chat-md chat-plan");
      this.setMarkdown(plan, input.plan || "");
      card.append(plan, feedback);
      button("Approve plan", "btn-primary", () =>
        answer({ behavior: "allow", updatedInput: input }),
      );
      button("Keep planning", "btn-secondary", () =>
        deny("The user wants to keep planning."),
      );
    } else {
      const name = r.display_name || r.tool_name;
      card.append(h("div", "chat-perm-title", `Allow ${name}?`));
      if (r.description) card.append(h("div", "chat-perm-desc", r.description));
      card.append(this.copyable(toolInputView(r.tool_name, input)));
      if (r.blocked_path)
        card.append(
          h("div", "chat-perm-desc", `Outside the project: ${r.blocked_path}`),
        );
      card.append(feedback);
      button("Allow", "btn-primary", () =>
        answer({ behavior: "allow", updatedInput: input }),
      );
      const rules = r.permission_suggestions;
      if (Array.isArray(rules) && rules.length)
        button("Always allow", "btn-secondary", () =>
          answer({
            behavior: "allow",
            updatedInput: input,
            updatedPermissions: rules,
          }),
        );
      button("Deny", "btn-secondary", () => deny("The user denied this."));
    }
    const state = h("div", "chat-perm-state");
    card.append(buttons, state);
    this.add(card, `[permission] ${r.tool_name}`);
    this.perms.set(id, card);
    this.scrollToEnd();
  }

  resolve(requestId, label) {
    const card = this.perms.get(requestId);
    if (!card || card.classList.contains("resolved")) return;
    card.classList.remove("busy");
    card.classList.add("resolved");
    for (const el of card.querySelectorAll("button, input")) el.disabled = true;
    card.querySelector(".chat-perm-state").textContent = label;
  }

  pendingPermissions() {
    if (this.dormant) return this.waiting.size;
    return [...this.perms.values()].filter(
      (c) => !c.classList.contains("resolved"),
    ).length;
  }

  autosize() {
    this.input.classList.toggle("bash", this.input.value.startsWith("!"));
    // Measuring collapses the textarea for a moment; hold the box's height
    // so the log doesn't grow and get its scroll position clamped, and keep
    // the textarea's own scroll position.
    const box = this.input.parentElement;
    const { scrollTop } = this.input;
    box.style.minHeight = `${box.offsetHeight}px`;
    this.input.style.height = "auto";
    const border = this.input.offsetHeight - this.input.clientHeight;
    const height = this.input.scrollHeight + border;
    this.input.style.height = `${Math.min(height, 240)}px`;
    this.input.style.overflowY = height > 240 ? "auto" : "hidden";
    box.style.minHeight = "";
    this.input.scrollTop = scrollTop;
  }

  // Take image files as attachments; returns the files that aren't images.
  addImages(files) {
    const rest = [];
    for (const file of [...files]) {
      if (!isImageFile(file)) {
        rest.push(file);
        continue;
      }
      const att = this.attach(
        h("div", "chat-attachment pending"),
        prepareImage(file),
      );
      const { chip } = att;
      att.ready.then(
        (img) => {
          this.fullImages.set(
            img.thumb,
            `data:${img.media_type};base64,${img.data}`,
          );
          chip.classList.remove("pending");
          chip.prepend(imageThumb(img.thumb));
        },
        (e) => {
          this.dropAttachment(att);
          this.note(
            `Couldn't attach ${file.name || "the image"}: ${e?.message || e}`,
            "error",
          );
        },
      );
    }
    this.attachEl.hidden = !this.attachments.length;
    if (rest.length < files.length) this.focus();
    return rest;
  }

  // An image that is already prepared, such as one taken back from the queue.
  attachImage(img) {
    const att = this.attach(h("div", "chat-attachment"), Promise.resolve(img));
    if (img.thumb)
      this.fullImages.set(
        img.thumb,
        `data:${img.media_type};base64,${img.data}`,
      );
    att.chip.prepend(imageThumb(img.thumb));
    this.attachEl.hidden = false;
  }

  // Other files as chips; their paths go into the message when it is sent.
  addFiles(paths) {
    for (const path of paths) {
      const chip = h("div", "chat-attachment chat-attachment-file");
      chip.title = path;
      const name = path.split(/[\\/]/).pop() || path;
      chip.append(icon("file"), h("span", "chat-attachment-name", name));
      this.attach(chip, Promise.resolve(null), path);
    }
    this.attachEl.hidden = !this.attachments.length;
    if (paths.length) this.focus();
  }

  attach(chip, ready, path = null) {
    const remove = h("button", "chat-attachment-remove", "×");
    remove.type = "button";
    remove.title = "Remove";
    chip.append(remove);
    const att = { chip, ready, path };
    remove.addEventListener("click", () => this.dropAttachment(att));
    this.attachments.push(att);
    this.attachEl.append(chip);
    return att;
  }

  dropAttachment(att) {
    this.attachments = this.attachments.filter((a) => a !== att);
    att.chip.remove();
    this.attachEl.hidden = !this.attachments.length;
  }

  async submit() {
    const text = this.input.value.trim();
    const pending = this.attachments;
    if ((!text && !pending.length) || this.ended) return;
    this.hideSuggest();
    if (/^\/clear(\s|$)/.test(text)) {
      this.note(
        "/clear isn't supported in chat sessions yet; start a new chat session instead.",
      );
      return;
    }
    if (/^\/mcp(\s|$)/.test(text)) {
      this.input.value = "";
      this.autosize();
      return this.toggleMcp(true);
    }
    if (text.startsWith("!")) {
      const command = text.slice(1).trim();
      if (!command) return;
      this.input.value = "";
      this.autosize();
      this.sent.push(text);
      this.sentIndex = -1;
      return this.hooks.bash(command);
    }
    this.input.value = "";
    this.autosize();
    this.attachments = [];
    this.attachEl.replaceChildren();
    this.attachEl.hidden = true;
    if (text) this.sent.push(text);
    this.sentIndex = -1;
    if (!pending.length) return this.hooks.send(text, []);
    const paths = pending.filter((a) => a.path).map((a) => a.path);
    const message = [text, quotePaths(paths)].filter(Boolean).join("\n");
    const settled = await Promise.allSettled(pending.map((a) => a.ready));
    const images = settled
      .filter((r) => r.status === "fulfilled" && r.value)
      .map((r) => r.value);
    if (!message && !images.length) return;
    this.hooks.send(message, images);
  }

  onKey(e) {
    if (e.isComposing) return;
    // The CLI's Ctrl+X Ctrl+S; a Ctrl+X with text selected still cuts.
    const ctrl = (key) => e.ctrlKey && e.key.toLowerCase() === key;
    if (!["Control", "Shift", "Alt", "Meta"].includes(e.key)) {
      const chord = Date.now() - (this.chordAt ?? 0) < CHORD_MS;
      this.chordAt = 0;
      if (chord && ctrl("s")) {
        e.preventDefault();
        return this.sendNow();
      }
      const { selectionStart, selectionEnd } = this.input;
      if (ctrl("x") && selectionStart === selectionEnd) {
        this.chordAt = Date.now();
        return;
      }
    }
    if (!this.suggestEl.hidden) {
      const items = [...this.suggestEl.children];
      const cur = items.findIndex((x) => x.classList.contains("on"));
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const next =
          (cur + (e.key === "ArrowDown" ? 1 : -1) + items.length) %
          items.length;
        items.forEach((x, i) => x.classList.toggle("on", i === next));
        return;
      }
      if ((e.key === "Tab" || e.key === "Enter") && cur >= 0) {
        e.preventDefault();
        this.pickSuggestion(items[cur].dataset.name);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        this.hideSuggest();
        return;
      }
    }
    if (
      (e.key === "Tab" || e.key === "ArrowRight") &&
      !this.input.value &&
      this.acceptPromptSuggestion()
    ) {
      e.preventDefault();
      return;
    }
    // Touch keyboards have no Shift+Enter: Enter adds a line, the button sends.
    if (
      e.key === "Enter" &&
      !e.shiftKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !matchMedia("(pointer: coarse)").matches
    ) {
      e.preventDefault();
      this.submit();
    } else if (e.key === "Escape" && this.busy) {
      e.preventDefault();
      this.hooks.interrupt();
    } else if (
      e.key === "ArrowUp" &&
      !this.input.value &&
      this.lastEditable()
    ) {
      e.preventDefault();
      this.editQueued(this.lastEditable());
    } else if (e.key === "ArrowUp" && !this.input.value && this.sent.length) {
      e.preventDefault();
      this.sentIndex =
        this.sentIndex < 0
          ? this.sent.length - 1
          : Math.max(0, this.sentIndex - 1);
      this.input.value = this.sent[this.sentIndex];
      this.autosize();
    }
  }

  lastEditable() {
    return [...this.log.querySelectorAll(".chat-msg.queued.editable")].pop();
  }

  // A /word at the caret, at the start or after a space, so a command (often a
  // skill) can be named mid-message; "/etc/hosts" stops matching at its second /.
  slashWordAtCaret() {
    const { value, selectionStart: pos, selectionEnd } = this.input;
    if (pos !== selectionEnd || /^\S/.test(value.slice(pos))) return null;
    const m = value.slice(0, pos).match(/(?:^|\s)\/([^\s/]*)$/);
    return m && { query: m[1], start: pos - m[1].length - 1, end: pos };
  }

  updateSuggest() {
    const word = this.slashWordAtCaret();
    if (!word) return this.hideSuggest();
    const hits = matchCommands(this.commands, word.query).slice(0, SUGGEST_MAX);
    if (!hits.length) return this.hideSuggest();
    this.suggestEl.replaceChildren(
      ...hits.map((c, i) => {
        const row = h("div", i === 0 ? "on" : "");
        row.dataset.name = c.name;
        row.append(h("span", "chat-cmd", `/${c.name}`));
        if (c.argumentHint) row.append(h("span", "dim", ` ${c.argumentHint}`));
        if (c.description)
          row.append(h("span", "chat-cmd-desc", c.description));
        row.addEventListener("mousedown", (e) => {
          e.preventDefault();
          this.pickSuggestion(c.name);
        });
        return row;
      }),
    );
    this.suggestEl.hidden = false;
  }

  pickSuggestion(name) {
    const word = this.slashWordAtCaret();
    if (!word) return this.hideSuggest();
    const { start, end } = word;
    const { value } = this.input;
    const inserted = `/${name} `;
    this.input.value =
      value.slice(0, start) + inserted + value.slice(end).replace(/^ /, "");
    const caret = start + inserted.length;
    this.input.setSelectionRange(caret, caret);
    this.autosize();
    this.hideSuggest();
    this.input.focus();
  }

  hideSuggest() {
    this.suggestEl.hidden = true;
  }

  // claude's predicted next prompt, shown until the next message is sent.
  showPromptSuggestion(text) {
    this.promptSuggestion = typeof text === "string" ? text.trim() : "";
    const touch = matchMedia("(pointer: coarse)").matches;
    this.input.placeholder =
      (!touch && this.promptSuggestion) || this.defaultPlaceholder;
    this.promptSuggestEl.textContent = this.promptSuggestion;
    this.promptSuggestEl.dataset.touch = touch;
    this.updatePromptSuggestion();
  }

  updatePromptSuggestion() {
    this.promptSuggestEl.hidden =
      !this.promptSuggestion ||
      this.promptSuggestEl.dataset.touch !== "true" ||
      !!this.input.value;
  }

  acceptPromptSuggestion() {
    if (!this.promptSuggestion || this.ended) return false;
    this.input.value = this.promptSuggestion;
    this.autosize();
    this.updatePromptSuggestion();
    this.input.focus();
    return true;
  }
}
