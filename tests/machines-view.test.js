import { GlobalRegistrator } from "@happy-dom/global-registrator";
import { beforeEach, describe, expect, test } from "bun:test";

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
const { LOCAL, MachineSections, byGroup } =
  await import("../ui/machines-view.js");

const LIST = {
  rev: 3,
  groups: [{ id: "g1", name: "Backend" }],
  sessions: [
    {
      id: "s1",
      name: "api",
      cwd: "/home/x/api",
      groupId: "g1",
      status: "idle",
      live: true,
      waiting: false,
    },
    {
      id: "s2",
      name: "notes",
      cwd: "/home/x/notes",
      groupId: null,
      status: "suspended",
      live: false,
      waiting: false,
    },
  ],
};

function memoryStorage() {
  const data = new Map();
  return {
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => data.set(k, String(v)),
  };
}

const WORK_LIST = {
  rev: 1,
  groups: [],
  sessions: [
    {
      id: "w1",
      name: "report",
      cwd: "/home/x/report",
      groupId: null,
      status: "idle",
      live: true,
      waiting: false,
    },
  ],
};

let calls, opened, menus, headerMenus, acts, renders, view, remoteProfiles;

// What a machine (or this computer, for LOCAL) answers.
function answer(cmd, args) {
  if (cmd === "get_profiles") return structuredClone(remoteProfiles);
  if (cmd === "session_list")
    return structuredClone(args?.profileId ? WORK_LIST : LIST);
  return null;
}

beforeEach(() => {
  calls = [];
  opened = [];
  menus = [];
  headerMenus = [];
  acts = [];
  renders = 0;
  remoteProfiles = [];
  view = new MachineSections({
    invoke: async (cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "machine_invoke") return answer(args.command, args.args);
      return answer(cmd, args);
    },
    open: (machine, session, profile) =>
      opened.push([machine, session, profile]),
    menu: (e, machine, session, profile) =>
      menus.push([machine, session, profile]),
    headerMenu: (e, target) => headerMenus.push(target),
    act: (action, machine, session, profile) =>
      acts.push([action, machine, session, profile]),
    changed: () => renders++,
    storage: memoryStorage(),
  });
  view.setMachines([{ id: "m1", name: "studio-mac" }]);
});

function rendered(filter) {
  const box = document.createElement("div");
  const { el, matches } = view.render(filter);
  box.append(el);
  return { box, matches };
}

describe("machine sections", () => {
  test("watching follows the saved machines", () => {
    expect(calls[0]).toEqual(["machine_watch", { ids: ["m1"] }]);
    view.setMachines([]);
    expect(calls.at(-1)).toEqual(["machine_watch", { ids: [] }]);
  });

  test("a connected machine lists its sessions under their groups", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    expect(calls.slice(-2)).toEqual([
      ["machine_invoke", { machine: "m1", command: "get_profiles", args: {} }],
      ["machine_invoke", { machine: "m1", command: "session_list", args: {} }],
    ]);
    const { box, matches } = rendered();
    expect(matches).toBe(2);
    expect(box.querySelector(".machine-header .group-name").textContent).toBe(
      "studio-mac",
    );
    expect(
      [...box.querySelectorAll(".machine-group .group-name")].map(
        (g) => g.textContent,
      ),
    ).toEqual(["Backend", "Ungrouped"]);
    const rows = box.querySelectorAll(".machine-row");
    expect(rows[1].classList.contains("cold")).toBe(true);
    expect(rows[1].querySelector(".s-sub").textContent).toBe(
      "Suspended · notes",
    );
  });

  test("an offline machine says so, with the reason", () => {
    view.onLink({ machine: "m1", connected: false, error: "refused" });
    const header = rendered().box.querySelector(".machine-header");
    expect(header.classList.contains("offline")).toBe(true);
    expect(header.title).toBe("refused");
    expect(header.querySelector(".machine-state").textContent).toBe("offline");
  });

  test("a status event updates the row without reading the list again", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const before = calls.length;
    view.onEvent({
      machine: "m1",
      event: "session-status",
      payload: { id: "s1", status: "working" },
    });
    expect(calls.length).toBe(before);
    const row = rendered().box.querySelector('[data-id="s1"]');
    expect(row.classList.contains("working")).toBe(true);
  });

  test("a prompt turns the row red, and answering it clears it", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const row = () => rendered().box.querySelector('[data-id="s1"]');
    const status = (payload) =>
      view.onEvent({ machine: "m1", event: "session-status", payload });
    status({ id: "s1", status: "needs-attention", waiting: true });
    expect(row().classList.contains("asking")).toBe(true);
    expect(row().textContent).toContain("Waiting for you");
    // Only `waiting` changes when the answer goes in first.
    status({ id: "s1", status: "needs-attention", waiting: false });
    expect(row().classList.contains("asking")).toBe(false);
    expect(row().classList.contains("has-attention")).toBe(true);
  });

  test("a machine that sends no waiting flag keeps the listed one", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const row = () => rendered().box.querySelector('[data-id="s1"]');
    view.onEvent({
      machine: "m1",
      event: "session-status",
      payload: { id: "s1", status: "needs-attention", waiting: true },
    });
    expect(row().classList.contains("asking")).toBe(true);
    view.onEvent({
      machine: "m1",
      event: "session-status",
      payload: { id: "s1", status: "working" },
    });
    expect(row().classList.contains("asking")).toBe(true);
  });

  test("all() lists every section's sessions with where they live", async () => {
    view.onLink({ machine: "m1", connected: true });
    view.setLocalProfiles([{ id: "work", name: "Things" }]);
    await Bun.sleep(0);
    const all = view.all();
    expect(all.map((s) => [s.id, s.machine, s.profileId, s.place])).toEqual([
      ["w1", null, "work", "Things"],
      ["s1", "m1", null, "studio-mac"],
      ["s2", "m1", null, "studio-mac"],
    ]);
    expect(all.every((s) => s.foreign)).toBe(true);
  });

  test("a collapsed header stands in for a prompt it hides", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const header = () =>
      rendered().box.querySelector('.machine-header[data-machine="m1"]');
    const group = () =>
      rendered().box.querySelector('.machine-group[data-group="g1"]');
    view.onEvent({
      machine: "m1",
      event: "session-status",
      payload: { id: "s1", status: "needs-attention", waiting: true },
    });
    // Open, the row itself carries it.
    expect(header().classList.contains("asking")).toBe(false);
    expect(group().classList.contains("asking")).toBe(false);
    view.toggle("g:m1::g1");
    expect(group().classList.contains("asking")).toBe(true);
    view.toggle("m1");
    expect(header().classList.contains("asking")).toBe(true);
    view.onEvent({
      machine: "m1",
      event: "session-status",
      payload: { id: "s1", status: "idle", waiting: false },
    });
    expect(header().classList.contains("asking")).toBe(false);
  });

  test("list-changing events read the list again, once", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const before = calls.length;
    view.onEvent({ machine: "m1", event: "session-started", payload: {} });
    view.onEvent({
      machine: "m1",
      event: "store-update",
      payload: { profileId: "" },
    });
    view.onEvent({
      machine: "m1",
      event: "store-update",
      payload: { profileId: "work" },
    });
    await Bun.sleep(250);
    expect(calls.length).toBe(before + 2);
  });

  test("search and the active filter apply to remote rows", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    expect(rendered({ search: "NOTES" }).matches).toBe(1);
    expect(rendered({ liveOnly: true }).matches).toBe(1);
    const none = rendered({ search: "zzz" });
    expect(none.matches).toBe(0);
    expect(none.box.querySelector(".machine-header")).toBe(null);
  });

  test("collapsing hides the rows and is remembered", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    rendered().box.querySelector(".machine-header").click();
    const { box } = rendered();
    expect(box.querySelectorAll(".machine-row").length).toBe(0);
    expect(box.querySelector(".group-count").textContent).toBe("2");
  });

  test("clicking a row opens that session on its machine", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    rendered().box.querySelector('[data-id="s2"]').click();
    expect(opened).toEqual([["m1", "s2", null]]);
  });

  test("right-clicking a row asks for its menu, not to open it", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const row = rendered().box.querySelector('[data-id="s1"]');
    const e = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
    });
    row.dispatchEvent(e);
    expect(menus).toEqual([["m1", "s1", null]]);
    expect(opened).toEqual([]);
    expect(e.defaultPrevented).toBe(true);
  });

  test("events from an unknown machine are ignored", () => {
    const before = renders;
    view.onEvent({ machine: "gone", event: "session-started", payload: {} });
    view.onLink({ machine: "gone", connected: true });
    expect(renders).toBe(before);
  });

  test("the shown session is highlighted until cleared", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    view.select("m1", "s1");
    const active = () =>
      [...rendered().box.querySelectorAll(".machine-row.active")].map(
        (r) => r.dataset.id,
      );
    expect(active()).toEqual(["s1"]);
    view.select("m2", "s1");
    expect(active()).toEqual([]);
    view.select(null);
    expect(active()).toEqual([]);
  });

  test("a session is looked up with its machine's name", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    expect(view.session("m1", "s2")).toMatchObject({
      id: "s2",
      cwd: "/home/x/notes",
      machine: "m1",
      machineName: "studio-mac",
      profileId: null,
      place: "studio-mac",
    });
    expect(view.session("m1", "nope")).toBeNull();
    expect(view.session("gone", "s1")).toBeNull();
  });
});

describe("profiles", () => {
  test("a machine's other profiles get their own sections", async () => {
    remoteProfiles = [{ id: "work", name: "Work" }];
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    expect(calls.at(-1)).toEqual([
      "machine_invoke",
      {
        machine: "m1",
        command: "session_list",
        args: { profileId: "work" },
      },
    ]);
    const { box, matches } = rendered();
    expect(matches).toBe(3);
    expect(box.querySelector(".machine-header .group-count").textContent).toBe(
      "3",
    );
    const header = box.querySelector(".profile-header");
    expect(header.classList.contains("nested")).toBe(true);
    expect(header.querySelector(".group-name").textContent).toBe("Work");
    const row = box.querySelector('[data-id="w1"]');
    expect(row.dataset.profile).toBe("work");
    row.click();
    expect(opened).toEqual([["m1", "w1", "work"]]);
    expect(view.session("m1", "w1", "work")).toMatchObject({
      machine: "m1",
      profileId: "work",
      profileName: "Work",
      place: "studio-mac · Work",
    });
    expect(view.session("m1", "w1")).toBeNull();
  });

  test("a machine that can't list profiles shows its default one", async () => {
    remoteProfiles = "not a list";
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const { box, matches } = rendered();
    expect(matches).toBe(2);
    expect(box.querySelector(".profile-header")).toBe(null);
  });

  test("collapsing a profile hides only its rows", async () => {
    remoteProfiles = [{ id: "work", name: "Work" }];
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    rendered().box.querySelector(".profile-header").click();
    const { box } = rendered();
    expect(box.querySelector('[data-id="w1"]')).toBe(null);
    expect(box.querySelectorAll(".machine-row").length).toBe(2);
  });

  test("this computer's other profiles come first, without a machine header", async () => {
    view.setLocalProfiles([{ id: "work", name: "Things" }, { name: "bad" }]);
    await Bun.sleep(0);
    expect(calls.at(-1)).toEqual(["session_list", { profileId: "work" }]);
    const { box, matches } = rendered();
    expect(matches).toBe(1);
    const first = box.firstElementChild;
    expect(first.classList.contains("profile-header")).toBe(true);
    expect(first.classList.contains("nested")).toBe(false);
    box.querySelector('[data-id="w1"]').click();
    expect(opened).toEqual([[LOCAL, "w1", "work"]]);
    expect(view.session(LOCAL, "w1", "work")).toMatchObject({
      machine: null,
      machineName: null,
      profileId: "work",
      place: "Things",
    });
  });

  test("no local profiles, no local section and no reads", async () => {
    view.setLocalProfiles([]);
    const before = calls.length;
    view.onEvent({
      machine: LOCAL,
      event: "store-update",
      payload: { profileId: "work" },
    });
    await Bun.sleep(250);
    expect(calls.length).toBe(before);
    expect(rendered().matches).toBe(0);
  });

  test("this window's own store saves don't reread the local profiles", async () => {
    view.setLocalProfiles([{ id: "work", name: "Things" }]);
    await Bun.sleep(0);
    const before = calls.length;
    view.onEvent({
      machine: LOCAL,
      event: "store-update",
      payload: { profileId: null },
    });
    await Bun.sleep(250);
    expect(calls.length).toBe(before);
    view.onEvent({
      machine: LOCAL,
      event: "store-update",
      payload: { profileId: "work" },
    });
    await Bun.sleep(250);
    expect(calls.length).toBe(before + 1);
  });

  test("a local status event updates the row in place", async () => {
    view.setLocalProfiles([{ id: "work", name: "Things" }]);
    await Bun.sleep(0);
    view.onEvent({
      machine: LOCAL,
      event: "session-status",
      payload: { id: "w1", status: "needs-attention" },
    });
    const row = rendered().box.querySelector('[data-id="w1"]');
    expect(row.classList.contains("has-attention")).toBe(true);
  });

  test("the highlight matches the profile too", async () => {
    view.setLocalProfiles([{ id: "work", name: "Things" }]);
    await Bun.sleep(0);
    const active = () =>
      rendered().box.querySelectorAll(".machine-row.active").length;
    view.select(null, "w1", "other");
    expect(active()).toBe(0);
    view.select(null, "w1", "work");
    expect(active()).toBe(1);
  });
});

describe("groups and rows", () => {
  const session = (id, groupId, extra = {}) => ({
    id,
    name: id,
    cwd: `/home/x/${id}`,
    groupId,
    status: "idle",
    live: true,
    waiting: false,
    ...extra,
  });

  test("sessions are bucketed under their groups in the groups' order", () => {
    const groups = [
      { id: "g1", name: "Personal" },
      { id: "g2", name: "Mandor" },
      { id: "g3", name: "Empty" },
    ];
    const out = byGroup(groups, [
      session("a", "g2"),
      session("b", "g1"),
      session("c", "g2"),
      session("d", null),
      session("e", "gone"),
    ]);
    expect(
      out.map(([g, rows]) => [g?.name ?? null, rows.map((s) => s.id)]),
    ).toEqual([
      ["Personal", ["b"]],
      ["Mandor", ["a", "c"]],
      [null, ["d", "e"]],
    ]);
  });

  test("a group split by the saved order shows once", async () => {
    LIST.sessions.push(session("s3", "g1"));
    try {
      view.onLink({ machine: "m1", connected: true });
      await Bun.sleep(0);
      const names = [
        ...rendered().box.querySelectorAll(".machine-group .group-name"),
      ].map((g) => g.textContent);
      expect(names).toEqual(["Backend", "Ungrouped"]);
    } finally {
      LIST.sessions.pop();
    }
  });

  test("a group under a machine collapses on its own and is remembered", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const header = rendered().box.querySelector(
      '.machine-group[data-group="g1"]',
    );
    expect(header.classList.contains("group-header")).toBe(true);
    header.click();
    const { box } = rendered();
    expect(box.querySelector('[data-id="s1"]')).toBe(null);
    expect(box.querySelector('[data-id="s2"]')).not.toBe(null);
    expect(
      box.querySelector('.machine-group[data-group="g1"] .group-caret')
        .textContent,
    ).toBe("▸");
  });

  test("rows have the suspend and close buttons, and they don't open the row", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const { box } = rendered();
    const live = box.querySelector('[data-id="s1"]');
    live.querySelector(".s-suspend").click();
    live.querySelector(".s-close").click();
    const cold = box.querySelector('[data-id="s2"]');
    expect(cold.querySelector(".s-suspend")).toBe(null);
    expect(cold.querySelector(".s-suspended")).not.toBe(null);
    cold.querySelector(".s-close").click();
    expect(acts).toEqual([
      ["suspend", "m1", "s1", null],
      ["close", "m1", "s1", null],
      ["close", "m1", "s2", null],
    ]);
    expect(opened).toEqual([]);
  });

  test("rows carry the same marks as the window's own", async () => {
    const saved = LIST.sessions[0];
    LIST.sessions[0] = {
      ...saved,
      wantYolo: true,
      noSuspend: true,
      muted: true,
    };
    try {
      view.onLink({ machine: "m1", connected: true });
      await Bun.sleep(0);
      const row = rendered().box.querySelector('[data-id="s1"]');
      expect(row.querySelector(".s-yolo")).not.toBe(null);
      expect(row.querySelectorAll(".s-pinned").length).toBe(2);
    } finally {
      LIST.sessions[0] = saved;
    }
  });

  test("an exited session says so", async () => {
    const saved = LIST.sessions[1];
    LIST.sessions[1] = { ...saved, status: "exited" };
    try {
      view.onLink({ machine: "m1", connected: true });
      await Bun.sleep(0);
      const row = rendered().box.querySelector('[data-id="s2"]');
      expect(row.classList.contains("exited")).toBe(true);
      expect(row.querySelector(".s-name").textContent).toBe("notes (exited)");
    } finally {
      LIST.sessions[1] = saved;
    }
  });

  test("every header asks for its menu, saying what kind it is", async () => {
    remoteProfiles = [{ id: "work", name: "Work" }];
    view.setLocalProfiles([{ id: "things", name: "Things" }]);
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const { box } = rendered();
    const menu = (el) =>
      el.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
      );
    menu(box.querySelector(".machine-header"));
    menu(
      box.querySelector('.machine-group[data-machine="m1"][data-group="g1"]'),
    );
    menu(box.querySelector('.machine-group[data-machine="m1"][data-group=""]'));
    menu(box.querySelector(".profile-header.nested"));
    menu(box.querySelector(".profile-header:not(.nested)"));
    expect(headerMenus).toEqual([
      { machine: "m1", profileId: null, groupId: null, kind: "machine" },
      { machine: "m1", profileId: null, groupId: "g1", kind: "group" },
      { machine: "m1", profileId: null, groupId: null, kind: "ungrouped" },
      { machine: "m1", profileId: "work", groupId: null, kind: "profile" },
      { machine: LOCAL, profileId: "things", groupId: null, kind: "profile" },
    ]);
  });

  test("double-clicking a name asks to rename it, not to open it", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const name = rendered().box.querySelector('[data-id="s1"] .s-name');
    name.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(acts).toEqual([["rename", "m1", "s1", null]]);
  });

  test("a click inside a name being renamed doesn't open the session", async () => {
    view.onLink({ machine: "m1", connected: true });
    await Bun.sleep(0);
    const row = rendered().box.querySelector('[data-id="s1"]');
    const name = row.querySelector(".s-name");
    name.contentEditable = "true";
    name.click();
    expect(opened).toEqual([]);
    name.contentEditable = "false";
    row.click();
    expect(opened).toEqual([["m1", "s1", null]]);
  });
});
