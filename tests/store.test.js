import { describe, expect, test } from "bun:test";
import { mergeSessions } from "../ui/store.js";

const rec = (id, extra = {}) => ({ id, name: id, ...extra });
const ids = (r) => r.list.map((x) => x.id);

describe("mergeSessions", () => {
  test("nothing changed here: the store wins as is", () => {
    const stored = [rec("a", { name: "renamed" }), rec("b")];
    const r = mergeSessions(stored, [rec("a"), rec("b")], new Set(["a", "b"]));
    expect(r.list).toEqual(stored);
    expect(r.unsaved).toBe(false);
  });

  test("sessions closed elsewhere go, sessions added elsewhere arrive", () => {
    const r = mergeSessions(
      [rec("a"), rec("c")],
      [rec("a"), rec("b")],
      new Set(["a", "b"]),
    );
    expect(ids(r)).toEqual(["a", "c"]);
    expect(r.unsaved).toBe(false);
  });

  test("a client that slept through closes can't bring them back", () => {
    // It never saw the closes, so its base still lists them: the store wins.
    const r = mergeSessions(
      [rec("a")],
      [rec("a"), rec("x"), rec("y")],
      new Set(["a", "x", "y"]),
    );
    expect(ids(r)).toEqual(["a"]);
    expect(r.unsaved).toBe(false);
  });

  test("a session added here but not saved yet stays", () => {
    const r = mergeSessions(
      [rec("a"), rec("c")],
      [rec("a"), rec("new")],
      new Set(["a"]),
    );
    expect(ids(r)).toEqual(["a", "c", "new"]);
    expect(r.unsaved).toBe(true);
  });

  test("a session closed here but not saved yet stays gone", () => {
    const r = mergeSessions(
      [rec("a"), rec("b"), rec("c")],
      [rec("a")],
      new Set(["a", "b"]),
    );
    expect(ids(r)).toEqual(["a", "c"]);
    expect(r.unsaved).toBe(true);
  });

  test("an unsaved add the store already has isn't duplicated", () => {
    const r = mergeSessions([rec("a"), rec("n")], [rec("n")], new Set(["a"]));
    expect(ids(r)).toEqual(["n"]);
    expect(r.unsaved).toBe(true); // "a" was closed here
  });
});
