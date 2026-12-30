# Mandor design

The look agreed for Mandor's chat view and sidebar. `mockup.html` is the
reference: open it in a browser, it is one self-contained page with made-up
sessions. Where this file and the mockup disagree, the mockup wins.

The desktop app uses it first. The Android and iOS apps share the values and the
component rules, not the code.

## Principles

1. **Grey by default, colour means something.** Colour appears only on project
   tiles, session status, and added or removed lines.
2. **One loud element:** a permission request, docked onto the message box so it
   can't be scrolled past.
3. **Quiet until opened.** Thinking, tool use and messages from other sessions
   are one line each, and open in place.
4. **Few borders.** Layers come from background shades. Opened details hang from
   a thin line instead of sitting in another box.
5. **Text that doesn't fit fades out** instead of ending in "…". The
   conversation fades under the header and above the message box.
6. **No endless smooth animations.** They cost CPU while idle. The working
   indicator moves in steps, and stops under `prefers-reduced-motion`.

## Colours

| Role | Used for | Dark | Light |
| --- | --- | --- | --- |
| canvas | behind the sidebar and around the main panel | `#080808` | `#f6f6f6` |
| surface | main panel | `#161616` | `#ffffff` |
| raised | your messages, code, selected row | `#232323` | `#f0f0f0` (selected row `#e6e6e6`) |
| control | buttons, open pickers | `#303030` | `#e2e2e2` |
| box | message box | `#232323` | `#ffffff` with a soft shadow |
| line | hairlines | white at 9% | black at 10% |
| text | main text | `#ececec` | `#1b1b1b` |
| quiet | secondary text, idle sessions | `#a0a0a0` | `#5c5c5c` |
| faint | ages, placeholders | `#8d8d8d` | `#666666` |
| needs | a session needs you | `#ff7468` | `#c4291c` |
| done | finished, not seen yet; focus ring | `#6b93ff` | `#2b5fe0` |
| add / del | changed lines | `#7fc98f` / `#ff8a80` | `#1f7a38` / `#b3261e` |
| button | main button | `#ececec` on `#161616` | `#1b1b1b` on `#ffffff` |

Neutral dark and neutral light are new built-in themes, and neutral dark becomes
the default for new installs. Someone's saved theme never changes. Existing and
custom themes stay: they set nine colours, so
the roles above must be derived from those for any theme that doesn't set them.
The mockup's Frappé option shows the intended result.

Text needs a contrast of at least 4.5 to 1 against what it sits on.

## Sizes

- **Text:** 12 px small, 13 px interface, 14.5 px reading, 16.5 px headings. On
  phones the reading text and inputs are 16 px. The user's chat font size setting
  keeps scaling the reading text.
- **Fonts:** the system interface font, JetBrains Mono for code. Nothing to ship.
- **Spacing:** 4, 8, 12, 16, 24, 40 px.
- **Corners:** 6 px rows and small buttons, 10 px panels and code, 14 to 16 px
  message box and your messages.
- **Reading column:** 696 px. The message box is 12 px wider on each side.
- **Touch targets on phones:** at least 44 px, even where the drawn button is
  smaller.

## Components

- **Usage limits on phones:** one slim line above every page, numbers only: "5h 51% · 2h 10m" and
  "Week 73% · 1d 3h". A tap lists the exact reset times.
- **Usage limits everywhere:** of the claude account that the session uses, so the same in all its
  sessions. Yellow from 80%, red from 90%. "–" once a limit was reset and nobody has looked since:
  0% would say that somebody had.
- **Moving rows on phones:** hold a row until it lifts, then drag it. Letting go without moving
  opens its menu; a quick swipe still scrolls.
- **Session row:** 28 px (46 px on phones). Title fades. The end slot holds one
  thing: "Needs you" in red words, a blue dot (finished, not seen), the working
  indicator, or the age when there is no status. A bright title means there is something for you:
  those that need you or have something you haven't seen are in the text colour and bold. Running
  and working ones have the grey of the group names. Suspended ones are dimmer and in italics, with
  a small moon before the age. The open one is in the text colour too, but not on phones, where the
  list doesn't mark it. A pinned session, which isn't
  suspended for idling, has a small pin before all of that. One that a usage limit stopped says so
  there: "continues 01:10" or "limit until 01:10".
- **Filters:** All, Active with its count, Recent, as plain words with an
  underline on the selected one. All and Active are grouped. Recent has no groups:
  it is split into Active and Inactive, each row led by its project tile.
- **Project tile:** one letter on the project's colour, with a lighter edge.
- **Other machines and profiles:** a section under a hairline, headed by the
  name and a machine's connection state, with the same rows. The same under all
  three filters. With any of them there, this computer's own list has a heading too, so it folds.
- **Your message:** a raised bubble on the right, 80% wide at most. A queued one
  is an outline with Edit and Send now under it.
- **Claude's reply:** plain text on the surface, no bubble. No copy button:
  copying is in the right click menu.
- **Scrolled up:** three round buttons float above the message box: your previous
  message, your next one, and the latest. A message reached this way is at the top.
- **Tool use:** one line saying what happened ("Explored 2 files, edited 1"),
  opening to one row per call. Changed lines have a coloured bar at the left.
- **Message from another session:** one bordered line with the sender (and
  machine) and the first line, opening to the whole message.
- **Permission request:** joined to the top of the message box with a red
  outline. Question, what it wants to do, the exact command (scrolls when long),
  buttons, and "1 of 2" when more are waiting. You can still type below it.
- **Usage limit reached:** in the same place, without "1 of 2": when it resets, whether the session
  goes on by itself, and buttons to change that.
- **Cut off by a restart:** in the same place: "Continue" and "Dismiss", or "Don't continue" while it
  is about to go on by itself. Its row says "cut off" or "continues soon".
- **Message box:** the text, then one button for how the session runs ("Opus 5.6
  High", and the permissions when they aren't "Ask"), then a square send button
  that never shrinks. It becomes Stop while Claude works. While the session doesn't
  run, Resume takes the first button's place. That button's menu has
  the models (older ones on a page of their own), and lines for Effort,
  Ultracode and Permissions; on a phone it is a
  sheet from the bottom.

## Not in the mockup

Window buttons, right-click menus, dialogs, settings, split view, the terminal
view, groups with colours and collapse, drag to reorder, profiles, the find bar,
usage limits and the `/mcp` panel. They keep all their behaviour and take the
same colours, sizes and corners.
