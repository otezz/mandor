import { GlobalRegistrator } from "@happy-dom/global-registrator";
import { beforeEach, describe, expect, test } from "bun:test";

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
const { MachineSections } = await import("../ui/machines-view.js");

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

let calls, opened, menus, renders, view;

beforeEach(() => {
  calls = [];
  opened = [];
  menus = [];
  renders = 0;
  view = new MachineSections({
    invoke: async (cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "machine_invoke") return structuredClone(LIST);
      return null;
    },
    open: (machine, session) => opened.push([machine, session]),
    menu: (e, machine, session) => menus.push([machine, session]),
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
    expect(calls.at(-1)).toEqual([
      "machine_invoke",
      { machine: "m1", command: "session_list", args: {} },
    ]);
    const { box, matches } = rendered();
    expect(matches).toBe(2);
    expect(box.querySelector(".machine-header .group-name").textContent).toBe(
      "studio-mac",
    );
    expect(
      [...box.querySelectorAll(".machine-group")].map((g) => g.textContent),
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
    expect(calls.length).toBe(before + 1);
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
    expect(opened).toEqual([["m1", "s2"]]);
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
    expect(menus).toEqual([["m1", "s1"]]);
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
    });
    expect(view.session("m1", "nope")).toBeNull();
    expect(view.session("gone", "s1")).toBeNull();
  });
});
