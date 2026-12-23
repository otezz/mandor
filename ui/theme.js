// Theme registry: chrome colors + a full 16-color terminal palette. Terminal-style
// themes (Ghostty, pasted custom) omit `chrome` and have it derived from the
// palette. The interface itself is drawn with roles (design/README.md), which
// deriveRoles works out from the chrome; a theme's own `roles` win over those.
function hexToRgb(h) {
  h = h.replace("#", "");
  if (h.length === 3)
    h = h
      .split("")
      .map((c) => c + c)
      .join("");
  const n = parseInt(h, 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
function rgbToHex(rgb) {
  return (
    "#" +
    rgb
      .map((v) =>
        Math.max(0, Math.min(255, Math.round(v)))
          .toString(16)
          .padStart(2, "0"),
      )
      .join("")
  );
}
export function mixHex(a, b, t) {
  const A = hexToRgb(a);
  const B = hexToRgb(b);
  return rgbToHex(A.map((v, i) => v + (B[i] - v) * t));
}
export function luminance(hex) {
  const [r, g, b] = hexToRgb(hex).map((v) => {
    v /= 255;
    return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
// WCAG contrast ratio between two colors, 1 to 21.
export function contrast(a, b) {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}
export const isDarkColor = (hex) => luminance(hex) < 0.5;

export const DEFAULT_THEME = "neutral-dark";

export const BUILTIN_THEMES = {
  "neutral-dark": {
    label: "Neutral dark",
    chrome: {
      bg: "#161616",
      bgAlt: "#101010",
      border: "#303030",
      fg: "#ececec",
      fgDim: "#a0a0a0",
      accent: "#6b93ff",
      accentBg: "#303030",
      red: "#ff7468",
      titlebar: "#080808",
    },
    roles: {
      raised: "#232323",
      selected: "#232323",
      control: "#303030",
      box: "#232323",
      line: "#ffffff17",
      faint: "#8d8d8d",
      add: "#7fc98f",
      del: "#ff8a80",
      buttonText: "#161616",
    },
    term: {
      background: "#161616",
      foreground: "#ececec",
      cursor: "#ececec",
      cursorAccent: "#161616",
      selectionBackground: "#404040",
      ansi: [
        "#303030",
        "#ff7468",
        "#7fc98f",
        "#e0b870",
        "#6b93ff",
        "#c79bf2",
        "#6fc3c9",
        "#c8c8c8",
        "#8d8d8d",
        "#ff8a80",
        "#9adba8",
        "#f0d092",
        "#8fadff",
        "#dab8f8",
        "#93d8dd",
        "#ececec",
      ],
    },
  },
  "neutral-light": {
    label: "Neutral light",
    chrome: {
      bg: "#ffffff",
      bgAlt: "#f6f6f6",
      border: "#dcdcdc",
      fg: "#1b1b1b",
      fgDim: "#5c5c5c",
      accent: "#2b5fe0",
      accentBg: "#e6e6e6",
      red: "#c4291c",
      titlebar: "#f6f6f6",
    },
    roles: {
      raised: "#f0f0f0",
      selected: "#e6e6e6",
      control: "#e2e2e2",
      box: "#ffffff",
      line: "#00000019",
      faint: "#666666",
      add: "#1f7a38",
      del: "#b3261e",
      buttonText: "#ffffff",
    },
    term: {
      background: "#ffffff",
      foreground: "#1b1b1b",
      cursor: "#1b1b1b",
      cursorAccent: "#ffffff",
      selectionBackground: "#d4d4d4",
      ansi: [
        "#1b1b1b",
        "#b3261e",
        "#1f7a38",
        "#8a5a00",
        "#2b5fe0",
        "#8a3fb5",
        "#0f6f7c",
        "#5c5c5c",
        "#666666",
        "#c4291c",
        "#237c3c",
        "#946000",
        "#3466e6",
        "#9a4bc6",
        "#117786",
        "#1b1b1b",
      ],
    },
  },
  latte: {
    label: "Latte (light)",
    chrome: {
      bg: "#eff1f5",
      bgAlt: "#e6e9ef",
      border: "#ccd0da",
      fg: "#4c4f69",
      fgDim: "#6c6f85",
      accent: "#1e66f5",
      accentBg: "#ccd0da",
      red: "#d20f39",
      titlebar: "#dce0e8",
    },
    term: {
      background: "#eff1f5",
      foreground: "#4c4f69",
      cursor: "#dc8a78",
      cursorAccent: "#eff1f5",
      selectionBackground: "#acb0be",
      ansi: [
        "#bcc0cc",
        "#d20f39",
        "#40a02b",
        "#df8e1d",
        "#1e66f5",
        "#ea76cb",
        "#179299",
        "#5c5f77",
        "#acb0be",
        "#e7103f",
        "#46b02f",
        "#e49931",
        "#3878f6",
        "#ef95d7",
        "#19a1a8",
        "#6c6f85",
      ],
    },
  },
  frappe: {
    label: "Frappé",
    chrome: {
      bg: "#303446",
      bgAlt: "#292c3c",
      border: "#414559",
      fg: "#c6d0f5",
      fgDim: "#a5adce",
      accent: "#8caaee",
      accentBg: "#414559",
      red: "#e78284",
      titlebar: "#232634",
    },
    term: {
      background: "#303446",
      foreground: "#c6d0f5",
      cursor: "#f2d5cf",
      cursorAccent: "#303446",
      selectionBackground: "#626880",
      ansi: [
        "#51576d",
        "#e78284",
        "#a6d189",
        "#e5c890",
        "#8caaee",
        "#f4b8e4",
        "#81c8be",
        "#b5bfe2",
        "#626880",
        "#eda0a2",
        "#b9dba2",
        "#ecd7ae",
        "#adc2f3",
        "#f38ed8",
        "#98d2ca",
        "#a5adce",
      ],
    },
  },
  macchiato: {
    label: "Macchiato",
    chrome: {
      bg: "#24273a",
      bgAlt: "#1e2030",
      border: "#363a4f",
      fg: "#cad3f5",
      fgDim: "#a5adcb",
      accent: "#8aadf4",
      accentBg: "#363a4f",
      red: "#ed8796",
      titlebar: "#181926",
    },
    term: {
      background: "#24273a",
      foreground: "#cad3f5",
      cursor: "#f4dbd6",
      cursorAccent: "#24273a",
      selectionBackground: "#5b6078",
      ansi: [
        "#494d64",
        "#ed8796",
        "#a6da95",
        "#eed49f",
        "#8aadf4",
        "#f5bde6",
        "#8bd5ca",
        "#b8c0e0",
        "#5b6078",
        "#f2a7b2",
        "#bde3b0",
        "#f4e3c1",
        "#adc5f7",
        "#f493da",
        "#a5ded6",
        "#a5adcb",
      ],
    },
  },
  mocha: {
    label: "Mocha",
    chrome: {
      bg: "#1e1e2e",
      bgAlt: "#181825",
      border: "#313244",
      fg: "#cdd6f4",
      fgDim: "#a6adc8",
      accent: "#89b4fa",
      accentBg: "#313244",
      red: "#f38ba8",
      titlebar: "#11111b",
    },
    term: {
      background: "#1e1e2e",
      foreground: "#cdd6f4",
      cursor: "#f5e0dc",
      cursorAccent: "#1e1e2e",
      selectionBackground: "#585b70",
      ansi: [
        "#45475a",
        "#f38ba8",
        "#a6e3a1",
        "#f9e2af",
        "#89b4fa",
        "#f5c2e7",
        "#94e2d5",
        "#bac2de",
        "#585b70",
        "#f7aec2",
        "#c2ecbf",
        "#fcd682",
        "#aeccfc",
        "#f398da",
        "#b1eae1",
        "#a6adc8",
      ],
    },
  },
  "ghostty-dark": {
    label: "Ghostty Default Dark",
    term: {
      background: "#282c34",
      foreground: "#ffffff",
      cursor: "#ffffff",
      cursorAccent: "#353a44",
      selectionBackground: "#ffffff",
      selectionForeground: "#282c34",
      ansi: [
        "#1d1f21",
        "#cc6566",
        "#b6bd68",
        "#f0c674",
        "#82a2be",
        "#b294bb",
        "#8abeb7",
        "#c4c8c6",
        "#666666",
        "#d54e53",
        "#b9ca4b",
        "#e7c547",
        "#7aa6da",
        "#c397d8",
        "#70c0b1",
        "#eaeaea",
      ],
    },
  },
};

// Derive chrome vars from a terminal palette (for themes without hand-tuned
// chrome): shades off the background, dim the foreground, borrow accent/red.
export function deriveChrome(term) {
  const bg = term.background;
  const fg = term.foreground;
  const dark = isDarkColor(bg);
  const toward = dark ? "#000000" : "#ffffff";
  const away = dark ? "#ffffff" : "#000000";
  return {
    bg,
    bgAlt: mixHex(bg, toward, 0.35),
    titlebar: dark ? mixHex(bg, toward, 0.55) : mixHex(bg, away, 0.04),
    border: mixHex(bg, away, 0.14),
    accentBg: mixHex(bg, away, 0.14),
    fg,
    fgDim: mixHex(fg, bg, 0.4),
    accent: term.ansi[12] || term.ansi[4],
    red: term.ansi[9] || term.ansi[1],
  };
}
export const chromeFor = (theme) => theme.chrome || deriveChrome(theme.term);

const MIN_CONTRAST = 4.5;

// `color`, moved toward black or white only as far as it takes to read as text
// on every one of `backgrounds`.
function readable(color, backgrounds, toward) {
  for (let t = 0; t < 1; t += 0.04) {
    const c = mixHex(color, toward, t);
    if (backgrounds.every((bg) => contrast(c, bg) >= MIN_CONTRAST)) return c;
  }
  return toward;
}

// The colors the interface is drawn with, by role (design/README.md).
export function deriveRoles(theme) {
  const c = chromeFor(theme);
  const dark = isDarkColor(c.bg);
  const toward = dark ? "#ffffff" : "#000000";
  const own = theme.roles || {};
  const canvas = c.titlebar;
  const surface = c.bg;
  const raised = own.raised ?? mixHex(surface, c.fg, 0.07);
  const selected = own.selected ?? (dark ? raised : mixHex(canvas, c.fg, 0.09));
  const box = own.box ?? (dark ? raised : mixHex(surface, "#ffffff", 0.6));
  const reading = [surface, raised, box];
  const text = (color, on = [...reading, canvas, selected]) =>
    readable(color, on, toward);
  return {
    canvas,
    surface,
    raised,
    selected,
    control: own.control ?? mixHex(surface, c.fg, 0.17),
    box,
    line: own.line ?? c.fg + "1f",
    text: c.fg,
    quiet: text(c.fgDim),
    faint: text(own.faint ?? mixHex(c.fgDim, surface, 0.06)),
    needs: text(c.red),
    done: text(c.accent, reading),
    add: text(own.add ?? theme.term.ansi[2], reading),
    del: text(own.del ?? c.red, reading),
    button: c.fg,
    buttonText:
      own.buttonText ?? readable(canvas, [c.fg], dark ? "#000000" : "#ffffff"),
  };
}

const XTERM_ANSI_KEYS = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
];
// Build an xterm ITheme (bg/fg/cursor/selection + the 16 ANSI colors).
export function xtermTheme(term) {
  const t = {
    background: term.background,
    foreground: term.foreground,
    cursor: term.cursor,
    cursorAccent: term.cursorAccent || term.background,
    selectionBackground: term.selectionBackground,
  };
  if (term.selectionForeground)
    t.selectionForeground = term.selectionForeground;
  term.ansi.forEach((c, i) => (t[XTERM_ANSI_KEYS[i]] = c));
  return t;
}
// Parse a Ghostty-format palette (also matches iTerm2-Color-Schemes' ghostty
// files): `palette = N=#hex`, `background/foreground/cursor-color/...`.
// Returns { term } or null if the required colors (16 palette + bg + fg) are
// missing.
export function parseGhosttyTheme(text) {
  const ansi = new Array(16).fill(null);
  const hex6 = /^#?[0-9a-fA-F]{6}$/;
  const norm = (v) => (v.startsWith("#") ? v : "#" + v).toLowerCase();
  let background, foreground, cursor, cursorAccent, selBg, selFg;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    const eq = line.indexOf("=");
    if (!line || eq === -1) continue;
    const key = line.slice(0, eq).trim().toLowerCase();
    const val = line.slice(eq + 1).trim();
    if (key === "palette") {
      const m = val.match(/^(\d{1,2})\s*=\s*(#?[0-9a-fA-F]{6})$/);
      if (m && +m[1] >= 0 && +m[1] < 16) ansi[+m[1]] = norm(m[2]);
    } else if (key === "background" && hex6.test(val)) background = norm(val);
    else if (key === "foreground" && hex6.test(val)) foreground = norm(val);
    else if (key === "cursor-color" && hex6.test(val)) cursor = norm(val);
    else if (key === "cursor-text" && hex6.test(val)) cursorAccent = norm(val);
    else if (key === "selection-background" && hex6.test(val))
      selBg = norm(val);
    else if (key === "selection-foreground" && hex6.test(val))
      selFg = norm(val);
  }
  if (ansi.some((c) => !c) || !background || !foreground) return null;
  return {
    term: {
      background,
      foreground,
      cursor: cursor || foreground,
      cursorAccent: cursorAccent || background,
      selectionBackground: selBg || ansi[8],
      selectionForeground: selFg,
      ansi,
    },
  };
}
