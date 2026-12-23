import { describe, expect, test } from "bun:test";
import {
  BUILTIN_THEMES,
  DEFAULT_THEME,
  contrast,
  deriveRoles,
  parseGhosttyTheme,
} from "../ui/theme.js";

const ghostty = (background, foreground, ansi) =>
  parseGhosttyTheme(
    [
      ...ansi.map((c, i) => `palette = ${i}=${c}`),
      `background = ${background}`,
      `foreground = ${foreground}`,
    ].join("\n"),
  );
const ANSI = [
  ...["#073642", "#dc322f", "#859900", "#b58900"],
  ...["#268bd2", "#d33682", "#2aa198", "#eee8d5"],
  ...["#002b36", "#cb4b16", "#586e75", "#657b83"],
  ...["#839496", "#6c71c4", "#93a1a1", "#fdf6e3"],
];

const themes = [
  ...Object.entries(BUILTIN_THEMES),
  ["a pasted dark theme", ghostty("#002b36", "#93a1a1", ANSI)],
  ["a pasted light theme", ghostty("#ffffff", "#333333", ANSI)],
];

describe("deriveRoles", () => {
  test.each(themes)("text reads on every background: %s", (_, theme) => {
    const r = deriveRoles(theme);
    const low = [];
    const reading = ["surface", "raised", "box"];
    for (const [texts, bgs] of [
      [
        ["quiet", "faint", "needs"],
        [...reading, "canvas", "selected"],
      ],
      [["done", "add", "del"], reading],
    ])
      for (const text of texts)
        for (const bg of bgs)
          if (contrast(r[text], r[bg]) < 4.5) low.push(`${text} on ${bg}`);
    if (contrast(r.buttonText, r.button) < 4.5) low.push("button");
    expect(low).toEqual([]);
  });

  test("the neutral themes use the agreed colors as they are", () => {
    const pick = (key, names) =>
      names.map((n) => deriveRoles(BUILTIN_THEMES[key])[n]);
    const names = ["canvas", "surface", "raised", "selected", "control", "box"];
    const texts = ["text", "quiet", "faint", "needs", "done", "add", "del"];
    expect(pick("neutral-dark", names)).toEqual([
      ...["#080808", "#161616", "#232323", "#232323", "#303030", "#232323"],
    ]);
    expect(pick("neutral-dark", texts)).toEqual([
      ...["#ececec", "#a0a0a0", "#8d8d8d", "#ff7468"],
      ...["#6b93ff", "#7fc98f", "#ff8a80"],
    ]);
    expect(pick("neutral-light", names)).toEqual([
      ...["#f6f6f6", "#ffffff", "#f0f0f0", "#e6e6e6", "#e2e2e2", "#ffffff"],
    ]);
    expect(pick("neutral-light", texts)).toEqual([
      ...["#1b1b1b", "#5c5c5c", "#666666", "#c4291c"],
      ...["#2b5fe0", "#1f7a38", "#b3261e"],
    ]);
  });

  test("the default theme exists", () => {
    expect(BUILTIN_THEMES[DEFAULT_THEME]).toBeDefined();
  });
});
