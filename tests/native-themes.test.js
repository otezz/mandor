import { expect, test } from "bun:test";
import { nativeRoles, nativeThemes } from "../native/export-themes.js";

const read = (path) => Bun.file(new URL(path, import.meta.url)).json();

test("the native client's themes match ui/theme.js", async () => {
  expect(await read("../native/ui/assets/themes.json")).toEqual(nativeThemes());
  expect(await read("../native/ui/tests/fixtures/theme-roles.json")).toEqual(
    nativeRoles(),
  );
});
