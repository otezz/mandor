// Writes the built-in themes and their derived roles for the native client.
// Run `bun native/export-themes.js` after changing ui/theme.js.
import { BUILTIN_THEMES, chromeFor, deriveRoles } from "../ui/theme.js";

const forEachTheme = (fn) =>
  Object.fromEntries(
    Object.entries(BUILTIN_THEMES).map(([id, theme]) => [id, fn(theme)]),
  );
export const nativeThemes = () =>
  forEachTheme((theme) => ({ ...theme, chrome: chromeFor(theme) }));
export const nativeRoles = () => forEachTheme(deriveRoles);

if (import.meta.main) {
  const write = (path, value) =>
    Bun.write(
      new URL(path, import.meta.url),
      JSON.stringify(value, null, 2) + "\n",
    );
  await write("assets/themes.json", nativeThemes());
  await write("tests/fixtures/theme-roles.json", nativeRoles());
}
