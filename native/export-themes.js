// Writes the built-in themes and their derived roles for the native client.
// Run `bun native/export-themes.js` after changing ui/theme.js.
import { BUILTIN_THEMES, deriveRoles } from "../ui/theme.js";

export const nativeThemes = () => BUILTIN_THEMES;
export const nativeRoles = () =>
  Object.fromEntries(
    Object.entries(BUILTIN_THEMES).map(([id, t]) => [id, deriveRoles(t)]),
  );

if (import.meta.main) {
  const write = (path, value) =>
    Bun.write(
      new URL(path, import.meta.url),
      JSON.stringify(value, null, 2) + "\n",
    );
  await write("ui/assets/themes.json", nativeThemes());
  await write("ui/tests/fixtures/theme-roles.json", nativeRoles());
}
