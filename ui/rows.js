// The sidebar's rows and headers, drawn the same for the window's own sessions
// (app.js) and for other profiles' and machines' (machines-view.js). Callers
// attach the events and set the state classes, which pick what the end slot
// shows: asking, has-attention, working, or else the age.

import { h, icon } from "./icons.js";

// White reads on all of them.
const TILE_COLORS = [
  "#a3296f",
  "#a8322b",
  "#12707f",
  "#6a4bb5",
  "#2f6b35",
  "#8a5510",
  "#2c5fae",
  "#5a6472",
];

function hash(text) {
  let n = 0;
  for (const ch of String(text)) n = (n * 31 + ch.codePointAt(0)) >>> 0;
  return n;
}

// A color for each group, from its id: it survives renaming and reordering.
// Groups share a color only when there are more groups than colors.
export function tileColors(groups) {
  const out = new Map();
  const free = new Set(TILE_COLORS.keys());
  for (const id of groups.map((g) => g.id).sort()) {
    if (!free.size) for (const i of TILE_COLORS.keys()) free.add(i);
    let i = hash(id) % TILE_COLORS.length;
    while (!free.has(i)) i = (i + 1) % TILE_COLORS.length;
    free.delete(i);
    out.set(id, TILE_COLORS[i]);
  }
  return out;
}

export function tile(name, color) {
  const letter = [...String(name || "").trim()][0] || "?";
  const el = h("span", "tile", letter.toUpperCase());
  el.style.setProperty("--tile", color);
  el.setAttribute("aria-hidden", "true");
  return el;
}

// A session's tile: its group's, or one for its folder when it has none.
export function sessionTile(session, group, colors) {
  if (group) return tile(group.name, colors.get(group.id));
  const folder = (session.cwd || "").split("/").filter(Boolean).pop() || "";
  return tile(folder, TILE_COLORS[hash(folder) % TILE_COLORS.length]);
}

// How long ago, as short as it gets: "now", "5m", "7h", "3d", "6w".
export function ageText(at, now = Date.now()) {
  if (!at) return "";
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  return days < 14 ? `${days}d` : `${Math.floor(days / 7)}w`;
}

const MARKS = [
  ["incognito", "s-incognito", "eyeOff", "Incognito: nothing saved to disk"],
  ["wantYolo", "s-yolo", "zap", "YOLO mode: runs tools without asking"],
  ["noSuspend", "s-pinned", "pin", "Exempt from idle auto-suspend"],
  ["muted", "s-pinned", "bellOff", "Notifications muted"],
];

function action(cls, name, label) {
  const el = icon(name, cls);
  el.title = label;
  el.setAttribute("role", "button");
  el.setAttribute("aria-label", label);
  return el;
}

// { row, name, suspend, close } for a session record; `suspend` is null when
// it can't be suspended now.
export function sessionRow(s, { tile, title, sub, at, canSuspend, exited }) {
  const row = h("div", "session-row");
  row.dataset.id = s.id;
  const name = h("span", "s-name", s.name + (exited ? " (exited)" : ""));
  name.title = title;
  const text = h("span", "s-text");
  text.append(name, h("span", "s-sub", sub));
  row.append(tile, text);
  for (const [key, cls, glyph, label] of MARKS)
    if (s[key]) {
      const mark = icon(glyph, `s-mark ${cls}`);
      mark.title = label;
      row.append(mark);
    }
  const state = h("span", "s-state");
  const done = h("span", "s-dot");
  done.setAttribute("role", "img");
  done.setAttribute("aria-label", "Finished");
  const working = h("span", "ticker");
  working.setAttribute("role", "img");
  working.setAttribute("aria-label", "Working");
  const age = h("span", "s-age", ageText(at));
  state.append(h("span", "s-ask", "Needs you"), done, working, age);
  const suspend = canSuspend
    ? action("s-suspend", "moon", "Suspend (free memory): resumable later")
    : null;
  const close = action("s-close", "close", "Close session");
  row.append(state, ...(suspend ? [suspend] : []), close);
  return { row, name, suspend, close };
}

// { header, name } for a group, machine or profile. `lead` is its tile or
// icon; `extra` goes before the count.
export function groupHeader(label, { lead, count, collapsed, extra }) {
  const header = h("div", "group-header");
  header.classList.toggle("collapsed", !!collapsed);
  const name = h("span", "group-name", label);
  header.append(
    lead,
    name,
    ...(extra ? [extra] : []),
    h("span", "group-ask", "Needs you"),
    h("span", "group-count", String(count)),
    icon("chevronDown", "group-caret"),
  );
  return { header, name };
}
