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

export class MachineSections {
  // invoke(cmd, args), open(machineId, sessionId, profileId), menu(event,
  // machineId, sessionId, profileId) for a row's context menu, changed()
  // re-renders, and a Storage for which sections are collapsed.
  constructor({ invoke, open, menu, changed, storage }) {
    this.invoke = invoke;
    this.open = open;
    this.menu = menu;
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
    if (!s) return null;
    const place = m.local ? p.name : p.id ? `${m.name} · ${p.name}` : m.name;
    return {
      ...s,
      machine: m.local ? null : m.id,
      machineName: m.local ? null : m.name,
      profileId: p.id ?? null,
      profileName: p.id ? p.name : null,
      place,
    };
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
      for (const p of m.profiles) {
        const s = p.sessions.find((x) => x.id === payload?.id);
        if (s && s.status !== payload.status) {
          s.status = payload.status;
          s.live = true;
          found = true;
        }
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
        frag.append(this.header(m, total, collapsed));
        if (collapsed) continue;
      }
      m.profiles.forEach((p, i) => {
        const vis = shown[i];
        if (p.id) {
          if (filtering && !vis.length) return;
          const key = `p:${m.id}:${p.id}`;
          const collapsed = this.collapsed.has(key);
          frag.append(
            this.profileHeader(key, p, vis.length, collapsed, !m.local),
          );
          if (collapsed) return;
        }
        const groupName = new Map(p.groups.map((g) => [g.id, g.name]));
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
          frag.append(this.row(m, p, s));
        }
      });
    }
    return { el: frag, matches };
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

  row(m, p, s) {
    const row = document.createElement("div");
    row.className = "session-row machine-row";
    row.dataset.machine = m.id;
    row.dataset.profile = p.id ?? "";
    row.dataset.id = s.id;
    const profile = p.id ?? null;
    const a = this.active;
    if (a && a.machine === m.id && a.id === s.id && a.profile === profile)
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
    const where = m.local ? p.name : m.name;
    const name = Object.assign(document.createElement("span"), {
      className: "s-name",
      textContent: s.name,
      title: `${s.name}\n${where}: ${s.cwd || ""}\nsession: ${s.id}`,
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
    row.addEventListener("click", () => this.open(m.id, s.id, profile));
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.menu?.(e, m.id, s.id, profile);
    });
    return row;
  }
}
