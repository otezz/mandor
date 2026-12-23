// Sessions the main window's own list doesn't hold, in its sidebar: this
// computer's other profiles, then each other machine with all its profiles.
// Other machines stay live through the backend's relay (machine_link.rs):
// `machine-link` says whether a machine is reachable, `machine-event` carries
// its events, and `machine_invoke` runs its commands. Tokens never reach this
// window. This computer's events come in through onEvent with LOCAL.

const REFRESH_DELAY_MS = 200;
const COLLAPSED_KEY = "mandor.machineCollapsed";
// Events after which the session list is read again; status changes are
// applied in place instead.
const REFRESH_ON = new Set([
  "store-update",
  "session-started",
  "chat-exit",
  "pty-exit",
]);

const STATUS_LABEL = {
  working: "Working",
  "needs-attention": "Needs you",
  suspended: "Suspended",
  exited: "Exited",
  "not-running": "Not running",
};

// The machine id of this computer.
export const LOCAL = "";

// Sessions under their groups, in the groups' order, then the ungrouped
// (null): session_list keeps the saved order, which isn't grouped.
export function byGroup(groups, sessions) {
  const buckets = new Map(groups.map((g) => [g.id, []]));
  const ungrouped = [];
  for (const s of sessions) (buckets.get(s.groupId) ?? ungrouped).push(s);
  const out = groups
    .filter((g) => buckets.get(g.id).length)
    .map((g) => [g, buckets.get(g.id)]);
  if (ungrouped.length) out.push([null, ungrouped]);
  return out;
}

export class MachineSections {
  // invoke(cmd, args), open(machineId, sessionId, profileId), menu(event,
  // machineId, sessionId, profileId) for a row's context menu,
  // headerMenu(event, { machine, profileId, groupId }) for a machine's
  // headers, act(action, machineId, sessionId, profileId) for a row's
  // "suspend" and "close" buttons, changed() re-renders, and a Storage for
  // what is collapsed.
  constructor({ invoke, open, menu, headerMenu, act, changed, storage }) {
    this.invoke = invoke;
    this.open = open;
    this.menu = menu;
    this.headerMenu = headerMenu;
    this.act = act;
    this.changed = changed;
    this.storage = storage;
    this.local = {
      id: LOCAL,
      name: "",
      local: true,
      connected: true,
      error: null,
      extra: [],
      profiles: [],
      seq: 0,
    };
    this.machines = new Map();
    this.timers = new Map();
    this.active = null;
    this.collapsed = new Set(this.readCollapsed());
  }

  readCollapsed() {
    try {
      const ids = JSON.parse(this.storage?.getItem(COLLAPSED_KEY) || "[]");
      return Array.isArray(ids) ? ids : [];
    } catch {
      return [];
    }
  }

  entry(machineId) {
    return machineId === LOCAL ? this.local : this.machines.get(machineId);
  }

  call(machineId, command, args) {
    return machineId === LOCAL
      ? this.invoke(command, args)
      : this.invoke("machine_invoke", { machine: machineId, command, args });
  }

  // This computer's profiles other than the default, whose sessions the
  // window's own list doesn't show.
  setLocalProfiles(list) {
    this.local.extra = (Array.isArray(list) ? list : []).filter((p) => p?.id);
    if (!this.local.extra.length) {
      this.local.seq++;
      this.local.profiles = [];
      this.changed();
      return;
    }
    this.refresh(LOCAL);
  }

  // The saved machines (machines_list): keeps what is known about each, drops
  // removed ones and tells the backend which to stay connected to.
  setMachines(list) {
    const next = new Map();
    for (const m of list) {
      const known = this.machines.get(m.id);
      next.set(m.id, {
        id: m.id,
        name: m.name,
        local: false,
        connected: known?.connected ?? false,
        error: known?.error ?? null,
        profiles: known?.profiles ?? [],
        seq: known?.seq ?? 0,
      });
    }
    this.machines = next;
    this.invoke("machine_watch", { ids: [...next.keys()] }).catch(() => {});
    this.changed();
  }

  // What session_list said about one session, plus where it lives: its
  // machine (null for this one) and profile, and a label for both.
  session(machineId, id, profileId = null) {
    const m = this.entry(machineId);
    const p = m?.profiles.find((x) => (x.id ?? null) === (profileId ?? null));
    const s = p?.sessions.find((x) => x.id === id);
    return s ? this.info(m, p, s) : null;
  }

  info(m, p, s) {
    const place = m.local ? p.name : p.id ? `${m.name} · ${p.name}` : m.name;
    return {
      ...s,
      foreign: true,
      machine: m.local ? null : m.id,
      machineName: m.local ? null : m.name,
      profileId: p.id ?? null,
      profileName: p.id ? p.name : null,
      place,
    };
  }

  // Every section's sessions, in sidebar order, as session() describes one.
  all() {
    const out = [];
    for (const m of [this.local, ...this.machines.values()])
      for (const p of m.profiles)
        for (const s of p.sessions) out.push(this.info(m, p, s));
    return out;
  }

  // The row shown in the main area, highlighted; null for none.
  select(machineId, id, profileId = null) {
    this.active =
      id == null
        ? null
        : { machine: machineId ?? LOCAL, id, profile: profileId ?? null };
    this.changed();
  }

  onLink({ machine, connected, error }) {
    const m = this.machines.get(machine);
    if (!m) return;
    m.connected = connected;
    m.error = connected ? null : error || null;
    if (connected) this.refresh(machine);
    else this.changed();
  }

  onEvent({ machine, event, payload }) {
    const m = this.entry(machine);
    if (!m || (m.local && !m.extra.length)) return;
    if (event === "session-status") {
      let found = false;
      // Older machines send no `waiting`; theirs stays as session_list left it.
      const waiting = payload?.waiting;
      for (const p of m.profiles) {
        const s = p.sessions.find((x) => x.id === payload?.id);
        if (!s) continue;
        const asks = typeof waiting === "boolean" && !!s.waiting !== waiting;
        if (s.status === payload.status && !asks) continue;
        s.status = payload.status;
        if (typeof waiting === "boolean") s.waiting = waiting;
        s.live = true;
        found = true;
      }
      if (found) this.changed();
      return;
    }
    // This computer's default profile is the window's own list.
    if (event === "store-update" && m.local && !payload?.profileId) return;
    if (REFRESH_ON.has(event)) this.scheduleRefresh(machine);
  }

  scheduleRefresh(id) {
    clearTimeout(this.timers.get(id));
    this.timers.set(
      id,
      setTimeout(() => this.refresh(id), REFRESH_DELAY_MS),
    );
  }

  // Reads every profile's session list. A machine that can't list its
  // profiles (an older Mandor) shows its default profile only.
  async refresh(id) {
    const m = this.entry(id);
    if (!m) return;
    const seq = ++m.seq;
    try {
      let extra = m.extra;
      if (!m.local) {
        const listed = await this.call(id, "get_profiles", {}).catch(() => []);
        extra = (Array.isArray(listed) ? listed : []).filter((p) => p?.id);
      }
      const wanted = m.local
        ? extra
        : [{ id: null, name: "Default" }, ...extra];
      const lists = await Promise.all(
        wanted.map((p) =>
          this.call(id, "session_list", p.id ? { profileId: p.id } : {}),
        ),
      );
      if (m.seq !== seq || this.entry(id) !== m) return;
      m.profiles = wanted.map((p, i) => ({
        id: p.id,
        name: p.name || "Profile",
        groups: Array.isArray(lists[i]?.groups) ? lists[i].groups : [],
        sessions: Array.isArray(lists[i]?.sessions) ? lists[i].sessions : [],
      }));
      m.error = null;
    } catch (e) {
      if (m.seq !== seq) return;
      m.error = String(e);
    }
    this.changed();
  }

  toggle(key) {
    if (this.collapsed.has(key)) this.collapsed.delete(key);
    else this.collapsed.add(key);
    try {
      this.storage?.setItem(COLLAPSED_KEY, JSON.stringify([...this.collapsed]));
    } catch {}
    this.changed();
  }

  // The sidebar sections for `filter` ({ search, liveOnly }), and how many
  // sessions matched, for the sidebar's empty-state hint.
  render({ search = "", liveOnly = false } = {}) {
    const frag = document.createDocumentFragment();
    let matches = 0;
    const q = search.trim().toLowerCase();
    const filtering = !!q || liveOnly;
    const passes = (s) =>
      (!liveOnly || s.live) &&
      (!q ||
        (s.name || "").toLowerCase().includes(q) ||
        (s.cwd || "").toLowerCase().includes(q));

    for (const m of [this.local, ...this.machines.values()]) {
      if (m.local && !m.profiles.length) continue;
      const shown = m.profiles.map((p) => p.sessions.filter(passes));
      const total = shown.reduce((n, v) => n + v.length, 0);
      matches += total;
      if (!m.local) {
        if (filtering && !total) continue;
        const collapsed = this.collapsed.has(m.id);
        const header = this.header(m, total, collapsed);
        // Collapsed, it stands in for the prompts it hides.
        if (collapsed && shown.flat().some((s) => s.waiting))
          header.classList.add("asking");
        frag.append(header);
        if (collapsed) continue;
      }
      m.profiles.forEach((p, i) => {
        const vis = shown[i];
        if (p.id) {
          if (filtering && !vis.length) return;
          const key = `p:${m.id}:${p.id}`;
          const collapsed = this.collapsed.has(key);
          const header = this.profileHeader(
            key,
            p,
            vis.length,
            collapsed,
            !m.local,
          );
          this.onHeaderMenu(header, m, p.id, null, "profile");
          if (collapsed && vis.some((s) => s.waiting))
            header.classList.add("asking");
          frag.append(header);
          if (collapsed) return;
        }
        for (const [group, rows] of byGroup(p.groups, vis)) {
          const key = `g:${m.id}:${p.id ?? ""}:${group?.id ?? ""}`;
          const collapsed = this.collapsed.has(key);
          const label = this.groupLabel(
            m,
            p,
            group,
            key,
            rows.length,
            collapsed,
          );
          if (collapsed && rows.some((s) => s.waiting))
            label.classList.add("asking");
          frag.append(label);
          if (!collapsed) for (const s of rows) frag.append(this.row(m, p, s));
        }
      });
    }
    return { el: frag, matches };
  }

  // A group's header under a machine or profile, marked up like the
  // window's own group headers; null is "Ungrouped".
  groupLabel(m, p, group, key, count, collapsed) {
    const header = document.createElement("div");
    header.className = "group-header machine-group";
    header.dataset.machine = m.id;
    header.dataset.profile = p.id ?? "";
    header.dataset.group = group?.id ?? "";
    this.fillHeader(header, group?.name ?? "Ungrouped", count, collapsed);
    header.addEventListener("click", () => this.toggle(key));
    this.onHeaderMenu(
      header,
      m,
      p.id ?? null,
      group?.id ?? null,
      group ? "group" : "ungrouped",
    );
    return header;
  }

  // Headers get the menus the window's own headers have; `kind` is
  // "machine", "profile", "group" or "ungrouped".
  onHeaderMenu(el, m, profileId, groupId, kind) {
    el.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.headerMenu?.(e, { machine: m.id, profileId, groupId, kind });
    });
  }

  header(m, count, collapsed) {
    const header = document.createElement("div");
    header.className = "group-header machine-header";
    header.dataset.machine = m.id;
    if (!m.connected) header.classList.add("offline");
    const state = Object.assign(document.createElement("span"), {
      className: "machine-state",
      textContent: m.connected ? "" : "offline",
    });
    if (m.error) header.title = m.error;
    this.fillHeader(header, m.name, count, collapsed, state);
    header.addEventListener("click", () => this.toggle(m.id));
    this.onHeaderMenu(header, m, null, null, "machine");
    return header;
  }

  profileHeader(key, p, count, collapsed, nested) {
    const header = document.createElement("div");
    header.className = "group-header profile-header";
    if (nested) header.classList.add("nested");
    header.dataset.profile = p.id;
    this.fillHeader(header, p.name, count, collapsed);
    header.addEventListener("click", () => this.toggle(key));
    return header;
  }

  fillHeader(header, name, count, collapsed, extra) {
    const caret = Object.assign(document.createElement("span"), {
      className: "group-caret",
      textContent: collapsed ? "▸" : "▾",
    });
    const label = Object.assign(document.createElement("span"), {
      className: "group-name",
      textContent: name,
    });
    const countEl = Object.assign(document.createElement("span"), {
      className: "group-count",
      textContent: String(count),
    });
    header.append(caret, label, ...(extra ? [extra] : []), countEl);
  }

  // Marked up like the window's own rows (app.js buildRow): the same marks
  // and the same suspend and close buttons on hover.
  row(m, p, s) {
    const row = document.createElement("div");
    row.className = "session-row machine-row";
    row.dataset.machine = m.id;
    row.dataset.profile = p.id ?? "";
    row.dataset.id = s.id;
    const profile = p.id ?? null;
    const a = this.active;
    const active =
      a && a.machine === m.id && a.id === s.id && a.profile === profile;
    if (active) row.classList.add("active");
    const exited = s.status === "exited";
    if (exited) row.classList.add("exited");
    else if (!s.live) row.classList.add("cold");
    if (s.waiting) row.classList.add("asking");
    else if (!active && s.status === "needs-attention")
      row.classList.add("has-attention");
    else if (!active && s.status === "working") row.classList.add("working");
    const span = (className, textContent, title) =>
      Object.assign(document.createElement("span"), {
        className,
        textContent,
        title: title ?? "",
      });
    row.append(span("s-badge", ""));
    if (s.incognito)
      row.append(span("s-incognito", "🕶", "Incognito: nothing saved to disk"));
    if (s.wantYolo)
      row.append(span("s-yolo", "⚡", "YOLO mode: runs tools without asking"));
    if (s.noSuspend)
      row.append(span("s-pinned", "📌", "Pinned: not suspended for idling"));
    if (s.muted) row.append(span("s-pinned", "🔕", "Notifications muted"));
    if (s.status === "suspended")
      row.append(
        span("s-suspended", "💤", "Suspended to free memory: click to resume"),
      );
    const where = m.local ? p.name : m.name;
    const name = span(
      "s-name",
      s.name + (exited ? " (exited)" : ""),
      `${s.name}\n${where}: ${s.cwd || ""}\nsession: ${s.id}`,
    );
    const folder = (s.cwd || "").split("/").filter(Boolean).pop() || s.cwd;
    const sub = span(
      "s-sub",
      [s.waiting ? "Waiting for you" : STATUS_LABEL[s.status], folder]
        .filter(Boolean)
        .join(" · "),
    );
    const text = span("s-text", "");
    text.append(name, sub);
    row.append(text);
    name.addEventListener("dblclick", (e) => {
      e.stopPropagation();
      this.act?.("rename", m.id, s.id, profile);
    });
    const button = (className, textContent, title, action) => {
      const b = span(className, textContent, title);
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        this.act?.(action, m.id, s.id, profile);
      });
      return b;
    };
    if (s.live && !s.incognito)
      row.append(
        button(
          "s-suspend",
          "💤",
          "Suspend (free memory): resumable later",
          "suspend",
        ),
      );
    row.append(button("s-close", "✕", "Close session", "close"));
    row.addEventListener("click", () => {
      if (!name.isContentEditable) this.open(m.id, s.id, profile);
    });
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.menu?.(e, m.id, s.id, profile);
    });
    return row;
  }
}
