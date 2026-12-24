# What the web interface does that the native one doesn't

Compared on 2026-12-24 (web 0.11.1, native build 372) by reading the code of
both interfaces, not by using every item side by side. "Web" is `ui/`; "native"
is `native/ui/src/` unless a path says otherwise.

Numbers are fixed: tick an item when it is done, don't renumber. New finds go at
the end of their group with the next free number (42 next).

**Order to build:** group A from the top, then B. Group C only when someone
misses it.

**All 41 are done** as of 2026-12-24. What is left out on purpose is at the end.

## A. Missed in daily use

### Knowing what needs you

- [x] **1. List of sessions that need you.** Web: a bell with a count in the
      title bar; it lists waiting sessions first, then finished ones not seen
      yet, from other machines and profiles too, and a press opens one. Native:
      only "N sessions need you" at the bottom of the sidebar, which can't be
      pressed (`views/sidebar.rs`, `footer`).
- [x] **2. A lost connection isn't shown.** Web: a banner. Native: trouble is
      shown only when reading the list fails; when Mandor stops, the window
      keeps showing the last state (`api.rs`, `start_events`).
- [x] **3. "Exited", "suspended" and "not running" look the same** (a moon).
      Web says when a session exited by itself (`components/row.rs`).
- [x] **4. Bell sound without Mandor's window.** The sound is played by Mandor's
      own window, so nothing rings when Mandor runs without one. The settings
      also lack choosing a sound file, going back to the default and trying it
      out (`settings.rs`). Rune has an audio crate; not tried yet.
- [x] **5. MCP servers always visible.** Web: "connected/total" in the footer,
      coloured when one failed. Native: only in the usage menu or `/mcp`, so a
      failed server goes unnoticed.
- [x] **6. The 5-hour and weekly limits always visible,** with the time they
      reset. Native: behind a press on the usage ring.

### Getting to a session

- [x] **7. Reopen the last session at start.** Native restores a split only;
      otherwise it starts empty (`app/window.rs`, `Look`).
- [x] **8. After closing or suspending, show the next running session.** Native
      shows the empty panel (`app/menus.rs`, `leave`).
- [x] **9. Search also matches the folder.** Native: only the title
      (`sessions.rs`, `matches`).
- [x] **10. Remember which groups are folded** for "Ungrouped" and the groups of
      other machines and profiles. Native forgets on exit (`app.rs`,
      `collapsed`).
- [x] **11. Buttons on hover:** suspend and close on a session, "+" on a group.
      Native: right-click menu only.
- [x] **12. Tooltips:** a session's full name, folder and id; a group's folder.
- [x] **13. Machine and profile headings:** fold, count, right-click menu (new
      session, new group), and a highlight when folding hides a question.
- [x] **14. Group count** also while the group is open. Native: only folded.
- [x] **15. Marks on a session** for YOLO (no permission questions) and muted.
      Incognito is only a prefix in the name.

### Pull requests

- [x] **16. Pull request number on the session,** a press opens it. Native: a
      menu item only.
- [x] **17. Pull requests are looked up by the web page,** not by Mandor
      (`session_pr` is called from `ui/app.js`). With only the native window
      open, none is found or refreshed. Needs work in `src-tauri/`; do it before
      16.

### Reading and answering

- [x] **18. Answered permission requests and questions stay** in the
      conversation as "Allowed", "Denied" or "Cancelled". Native: they vanish.
- [x] **19. Several questions at once,** changeable before sending. Native: one
      at a time, no way back.
- [x] **20. Code blocks:** the language in the header, and a switch to wrap long
      lines (web wraps by default, native scrolls sideways).
- [x] **21. Time of a message** under messages and replies. Native has it but
      doesn't show it.
- [x] **22. Seconds in the status line** ("Working, 12s").
- [x] **23. The Stop button stays while typing.** Native replaces it with Send;
      Esc still stops.
- [x] **24. Pictures in replies:** `file://` and percent-encoded paths, and
      "Image not available" with the path when one can't be read. Native: plain
      absolute paths only, a failure is only logged (`conversation.rs`,
      `local_pictures`).

## B. Smaller

- [x] **25. Press the folder line to copy the path**
      (`components/composer.rs`, `path_line`).
- [x] **26. Copy on select** in the chat (a setting).
- [x] **27. Editor and terminal as one-press buttons**, with a choice of program
      and its icon. In the session's header.
- [x] **28. New session page:** remove a recent folder (needs an API command),
      make a new group from the group choice, type or paste a path, create a
      folder. Rune can open the system's folder dialog for this computer.
- [x] **29. Resume list shows sessions already in the sidebar** and goes to
      them. Native hides them.
- [x] **30. Rename in place:** double press on the name, and F2 on the session
      or group under the pointer. Native: a dialog, F2 only for the open one.
- [x] **31. Clear a group's folder.** Native can only change it. The group list
      in Settings also lacks the folder and Delete.
- [x] **32. Profiles:** rename one, and open a new one after adding it.
- [x] **33. "Restart to update"** is an icon beside the settings, and is checked every minute.
      Native checks only on focus and on connecting.
- [x] **34. Incognito session's menu:** rename, editor, terminal, remote
      control, restart, YOLO, mute, move to group, copy id.
- [x] **35. Small signs in the chat:** "Remote control on" as a link, a
      "Nothing waiting to send" note, a press on empty space puts the cursor in
      the message box, errors in their own colour and shown longer.
- [x] **36. Dropping a session on a folded group** opens that group.

## C. Belongs to the window or the program

- [x] **37. Window title names the session.** Native always says "Mandor". Rune
      has `Tx::set_title`.
- [x] **38. Remember the window's size and place.** Nothing found in our code or
      in Rune; check by hand first.
- [x] **39. Tray icon, closing to the tray, one window at a time, launch at
      login.** In the settings, for this window only. GNOME shows a tray icon only
      with an extension; starting the program again brings the window back too.
- [x] **40. A session, machine or profile in a window of its own**, from their
      menus. Each is a program of its own beside the main window.
- [x] **41. Settings:** remote access (on or off, port, local network, token,
      address), and colour samples in the theme choice.

## Not gaps

- **Different on purpose:** opening a suspended session shows its conversation
  and starts claude only when something is sent (the web interface asks first).
  New group, Profiles and Quit are in menus and Settings, not under the sidebar.
  No costs are shown.
- **Terminal view is frozen:** no choice of font, ligatures, second terminal
  engine, find or copy on select there.
- **For phones and browsers only:** key bar, push notifications, upload button,
  paste dialog, long press, the phone's session list.
- **Incognito sessions** can't be muted, moved, restarted or run without
  permission requests here: Mandor saves nothing of them. A new name stays in
  this window.
- **Place of the window:** its size comes back everywhere, its position not on
  Wayland, which tells no program where its window is.
- **In neither:** `/clear`; a press on a notification opening its session.

## Compared and equal

Groups, reordering, project tiles, filters and their empty texts, clearing the
search, background tasks, find in a conversation, jump to the end, compacting,
permission requests (always allow, paths outside the folder, feedback, plans),
question descriptions and own answers, notes, sub-agents, todos, stopped and
failed tools, attachments, large pictures, slash suggestions, sending queued
messages, MCP (reload, reconnect, sign in, on and off), usage, closing with a
worktree, approvals from all profiles, split view, machines, custom themes, idle
suspend, restart and quit.
