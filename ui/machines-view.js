// Other machines' sessions in the main window's sidebar, kept live by the
// backend's relay (machine_link.rs): `machine-link` says whether a machine is
// reachable, `machine-event` carries its events, and `machine_invoke` runs its
// commands. Tokens never reach this window.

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

export class MachineSections {
  // invoke(cmd, args), open(machineId, sessionId), menu(event, machineId,
  // sessionId) for a row's context menu, changed() re-renders, and a Storage
  // for which machines are collapsed.
  constructor({ invoke, open, menu, changed, storage }) {
    this.invoke = invoke;
    this.open = open;
    this.menu = menu;
    this.changed = changed;
    this.storage = storage;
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

  // The saved machines (machines_list): keeps what is known about each, drops
  // removed ones and tells the backend which to stay connected to.
  setMachines(list) {
    const next = new Map();
    for (const m of list) {
      const known = this.machines.get(m.id);
      next.set(m.id, {
        id: m.id,
        name: m.name,
        connected: known?.connected ?? false,
        error: known?.error ?? null,
        groups: known?.groups ?? [],
        sessions: known?.sessions ?? [],
      });
    }
    this.machines = next;
    this.invoke("machine_watch", { ids: [...next.keys()] }).catch(() => {});
    this.changed();
  }

  // What session_list said about one session, plus its machine's id and name.
  session(machineId, id) {
    const m = this.machines.get(machineId);
    const s = m?.sessions.find((x) => x.id === id);
    return s ? { ...s, machine: machineId, machineName: m.name } : null;
  }

  // The row shown in the main area, highlighted; null for none.
  select(machineId, id) {
    this.active = machineId ? { machine: machineId, id } : null;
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
    const m = this.machines.get(machine);
    if (!m) return;
    if (event === "session-status") {
      const s = m.sessions.find((x) => x.id === payload?.id);
      if (s && s.status !== payload.status) {
        s.status = payload.status;
        s.live = true;
        this.changed();
      }
      return;
    }
    if (event === "store-update" && payload?.profileId) return;
    if (REFRESH_ON.has(event)) this.scheduleRefresh(machine);
  }

  scheduleRefresh(id) {
    clearTimeout(this.timers.get(id));
    this.timers.set(
      id,
      setTimeout(() => this.refresh(id), REFRESH_DELAY_MS),
    );
  }

  async refresh(id) {
    try {
      const list = await this.invoke("machine_invoke", {
        machine: id,
        command: "session_list",
        args: {},
      });
      const m = this.machines.get(id);
      if (!m) return;
      m.groups = Array.isArray(list?.groups) ? list.groups : [];
      m.sessions = Array.isArray(list?.sessions) ? list.sessions : [];
      m.error = null;
    } catch (e) {
      const m = this.machines.get(id);
      if (m) m.error = String(e);
    }
    this.changed();
  }

  toggle(id) {
    if (this.collapsed.has(id)) this.collapsed.delete(id);
    else this.collapsed.add(id);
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

    for (const m of this.machines.values()) {
      const vis = m.sessions.filter(passes);
      matches += vis.length;
      if (filtering && !vis.length) continue;
      const collapsed = this.collapsed.has(m.id);
      frag.append(this.header(m, vis.length, collapsed));
      if (collapsed) continue;
      const groupName = new Map(m.groups.map((g) => [g.id, g.name]));
      let lastGroup;
      for (const s of vis) {
        const group = groupName.get(s.groupId) ?? null;
        if (group !== lastGroup) {
          frag.append(
            Object.assign(document.createElement("div"), {
              className: "machine-group",
              textContent: group ?? "Ungrouped",
            }),
          );
          lastGroup = group;
        }
        frag.append(this.row(m, s));
      }
    }
    return { el: frag, matches };
  }

  header(m, count, collapsed) {
    const header = document.createElement("div");
    header.className = "group-header machine-header";
    header.dataset.machine = m.id;
    if (!m.connected) header.classList.add("offline");
    const caret = Object.assign(document.createElement("span"), {
      className: "group-caret",
      textContent: collapsed ? "▸" : "▾",
    });
    const name = Object.assign(document.createElement("span"), {
      className: "group-name",
      textContent: m.name,
    });
    const state = Object.assign(document.createElement("span"), {
      className: "machine-state",
      textContent: m.connected ? "" : "offline",
    });
    if (m.error) header.title = m.error;
    const countEl = Object.assign(document.createElement("span"), {
      className: "group-count",
      textContent: String(count),
    });
    header.append(caret, name, state, countEl);
    header.addEventListener("click", () => this.toggle(m.id));
    return header;
  }

  row(m, s) {
    const row = document.createElement("div");
    row.className = "session-row machine-row";
    row.dataset.machine = m.id;
    row.dataset.id = s.id;
    if (this.active?.machine === m.id && this.active.id === s.id)
      row.classList.add("active");
    if (!s.live) row.classList.add("cold");
    if (s.waiting) row.classList.add("asking");
    else if (s.status === "needs-attention") row.classList.add("has-attention");
    else if (s.status === "working") row.classList.add("working");
    const badge = Object.assign(document.createElement("span"), {
      className: "s-badge",
    });
    const text = Object.assign(document.createElement("span"), {
      className: "s-text",
    });
    const name = Object.assign(document.createElement("span"), {
      className: "s-name",
      textContent: s.name,
      title: `${s.name}\n${m.name}: ${s.cwd || ""}\nsession: ${s.id}`,
    });
    const folder = (s.cwd || "").split("/").filter(Boolean).pop() || s.cwd;
    const sub = Object.assign(document.createElement("span"), {
      className: "s-sub",
      textContent: [
        s.waiting ? "Waiting for you" : STATUS_LABEL[s.status],
        folder,
      ]
        .filter(Boolean)
        .join(" · "),
    });
    text.append(name, sub);
    row.append(badge, text);
    row.addEventListener("click", () => this.open(m.id, s.id));
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.menu?.(e, m.id, s.id);
    });
    return row;
  }
}
