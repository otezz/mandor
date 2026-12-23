import { GlobalRegistrator } from "@happy-dom/global-registrator";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  test,
} from "bun:test";

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
globalThis.marked = (await import("marked")).marked;
globalThis.DOMPurify = (await import("dompurify")).default;
const {
  ChatView,
  classifyUserText,
  fitWithin,
  imageTypeForPath,
  isImageFile,
  lineDiff,
  markLocalImage,
  messageTime,
  matchCommands,
  peerMessage,
  unpasted,
  questionText,
  quotePaths,
  toolArg,
  toolIcon,
} = await import("../ui/chat.js");

describe("matchCommands", () => {
  const cmds = [
    "jiraless",
    "work-on-jira",
    "plugin:jira-sync",
    "majira",
    "just-in-review-again",
    "compact",
  ].map((name) => ({ name }));
  const names = (q) => matchCommands(cmds, q).map((c) => c.name);

  test("ranks prefix, word start, substring, then letters in order", () => {
    expect(names("jira")).toEqual([
      "jiraless",
      "work-on-jira",
      "plugin:jira-sync",
      "majira",
      "just-in-review-again",
    ]);
  });

  test("is case-insensitive and drops non-matches", () => {
    expect(names("WOJ")).toEqual(["work-on-jira"]);
    expect(names("zzz")).toEqual([]);
  });

  test("an empty query keeps every command in order", () => {
    expect(names("")).toEqual(cmds.map((c) => c.name));
  });
});

describe("toolIcon", () => {
  test("maps tools to their kind, with fallbacks", () => {
    expect(toolIcon("Read")).toBe("eye");
    expect(toolIcon("MultiEdit")).toBe("pen");
    expect(toolIcon("Bash")).toBe("terminal");
    expect(toolIcon("Glob")).toBe("search");
    expect(toolIcon("WebFetch")).toBe("globe");
    expect(toolIcon("Task")).toBe("bot");
    expect(toolIcon("TodoWrite")).toBe("todo");
    expect(toolIcon("mcp__mandor__list_sessions")).toBe("hammer");
    expect(toolIcon("SomethingNew")).toBe("wrench");
    expect(toolIcon(undefined)).toBe("wrench");
  });
});

describe("image helpers", () => {
  test("fitWithin scales the longest edge down, never up", () => {
    expect(fitWithin(4000, 2000, 2000)).toEqual([2000, 1000]);
    expect(fitWithin(1000, 3000, 1500)).toEqual([500, 1500]);
    expect(fitWithin(800, 600, 2000)).toEqual([800, 600]);
    expect(fitWithin(5000, 1, 100)).toEqual([100, 1]);
    expect(fitWithin(0, 0, 100)).toEqual([1, 1]);
  });

  test("isImageFile goes by MIME type", () => {
    expect(isImageFile({ type: "image/png" })).toBe(true);
    expect(isImageFile({ type: "application/pdf" })).toBe(false);
    expect(isImageFile({ type: "" })).toBe(false);
    expect(isImageFile(null)).toBe(false);
  });
});

describe("lineDiff", () => {
  test("marks a changed line with context around it", () => {
    const before = "a\nb\nc\nd\ne\nf\ng\nh";
    const after = "a\nb\nc\nd\nE\nf\ng\nh";
    expect(lineDiff(before, after)).toEqual([
      [" ", "b"],
      [" ", "c"],
      [" ", "d"],
      ["-", "e"],
      ["+", "E"],
      [" ", "f"],
      [" ", "g"],
      [" ", "h"],
    ]);
  });

  test("pure insertion and deletion", () => {
    expect(lineDiff("a\nc", "a\nb\nc")).toEqual([
      [" ", "a"],
      ["+", "b"],
      [" ", "c"],
    ]);
    expect(lineDiff("a\nb\nc", "a\nc")).toEqual([
      [" ", "a"],
      ["-", "b"],
      [" ", "c"],
    ]);
  });

  test("keeps unchanged lines inside the changed region", () => {
    const ops = lineDiff("x\nkeep\ny", "X\nkeep\nY").map(([op]) => op);
    expect(ops).toEqual(["-", "+", " ", "-", "+"]);
  });

  test("empty and missing inputs", () => {
    expect(lineDiff("", "new")).toEqual([
      ["-", ""],
      ["+", "new"],
    ]);
    expect(lineDiff(undefined, undefined)).toEqual([[" ", ""]]);
    expect(lineDiff("same", "same")).toEqual([[" ", "same"]]);
  });

  test("falls back to remove-all/add-all for huge changes", () => {
    const a = Array.from({ length: 600 }, (_, i) => `a${i}`).join("\n");
    const b = Array.from({ length: 600 }, (_, i) => `b${i}`).join("\n");
    const out = lineDiff(a, b);
    expect(out.length).toBe(1200);
    expect(out[0]).toEqual(["-", "a0"]);
    expect(out[600]).toEqual(["+", "b0"]);
  });
});

describe("classifyUserText", () => {
  test("typed text", () => {
    expect(classifyUserText("fix the bug")).toEqual({
      kind: "text",
      text: "fix the bug",
    });
  });

  test("slash command echo with and without args", () => {
    expect(
      classifyUserText(
        "<command-name>/model</command-name><command-message>model</command-message><command-args>haiku</command-args>",
      ),
    ).toEqual({ kind: "command", text: "/model haiku" });
    expect(
      classifyUserText(
        "<command-name>/context</command-name><command-args></command-args>",
      ),
    ).toEqual({ kind: "command", text: "/context" });
  });

  test("local command output, empty output and caveats", () => {
    expect(
      classifyUserText(
        "<local-command-stdout>Set model\n</local-command-stdout>",
      ),
    ).toEqual({ kind: "output", text: "Set model" });
    expect(
      classifyUserText("<local-command-stdout></local-command-stdout>"),
    ).toEqual({ kind: "hidden" });
    expect(
      classifyUserText(
        "<local-command-caveat>Caveat: generated by local commands</local-command-caveat>",
      ),
    ).toEqual({ kind: "hidden" });
  });

  test("bash mode input and output", () => {
    expect(classifyUserText("<bash-input>ls</bash-input>")).toEqual({
      kind: "command",
      text: "! ls",
    });
    expect(
      classifyUserText(
        "<bash-stdout>a.txt</bash-stdout><bash-stderr>warn</bash-stderr>",
      ),
    ).toEqual({ kind: "output", text: "a.txt\nwarn" });
    expect(
      classifyUserText(
        "<bash-stdout>\n M a.js\n M b.js\n\n</bash-stdout><bash-stderr></bash-stderr>",
      ),
    ).toEqual({ kind: "output", text: " M a.js\n M b.js" });
    expect(
      classifyUserText(
        "<bash-stdout> \n</bash-stdout><bash-stderr></bash-stderr>",
      ),
    ).toEqual({ kind: "hidden" });
  });

  test("interrupt markers", () => {
    expect(classifyUserText("[Request interrupted by user]").kind).toBe("note");
    expect(
      classifyUserText("[Request interrupted by user for tool use]").kind,
    ).toBe("note");
  });

  test("non-string input", () => {
    expect(classifyUserText(null)).toEqual({ kind: "text", text: "" });
  });
});

describe("messageTime", () => {
  const now = new Date(2026, 10, 30, 18, 0);
  const at = (...a) => new Date(...a).getTime();
  const clock = (ms) =>
    new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

  test("today shows only the time", () => {
    expect(messageTime(at(2026, 10, 30, 9, 5), now)).toBe(
      clock(at(2026, 10, 30, 9, 5)),
    );
  });

  test("an earlier day adds the date, and another year the year", () => {
    const ms = at(2026, 10, 29, 23, 59);
    const day = messageTime(ms, now);
    expect(day.endsWith(`, ${clock(ms)}`)).toBe(true);
    expect(day).not.toContain("2026");
    expect(messageTime(at(2025, 10, 30, 9, 5), now)).toContain("2025");
  });
});

describe("toolArg", () => {
  test("picks the meaningful field and trims the cwd", () => {
    expect(toolArg("Read", { file_path: "/w/p/src/a.rs" }, "/w/p")).toBe(
      "src/a.rs",
    );
    expect(toolArg("Bash", { command: "ls\necho hi" })).toBe("ls");
    expect(toolArg("Grep", { pattern: "foo" })).toBe("foo");
    expect(toolArg("X", null)).toBe("");
  });

  test("does not trim a sibling directory sharing the prefix", () => {
    expect(toolArg("Read", { file_path: "/w/p2/a" }, "/w/p")).toBe("/w/p2/a");
  });
});

describe("quotePaths", () => {
  test("quotes only paths with spaces", () => {
    expect(quotePaths(["/a/b.txt", "/a b/c.txt"])).toBe(
      '/a/b.txt "/a b/c.txt"',
    );
    expect(quotePaths([])).toBe("");
  });
});

describe("imageTypeForPath", () => {
  test("image extensions map to their type, in any case", () => {
    expect(imageTypeForPath("/home/u/shot.png")).toBe("image/png");
    expect(imageTypeForPath("/home/u/Photo.JPG")).toBe("image/jpeg");
    expect(imageTypeForPath("C:\\pics\\a.webp")).toBe("image/webp");
    expect(imageTypeForPath("/a b/my image.jpeg")).toBe("image/jpeg");
  });

  test("other files, and dots only in folder names, aren't images", () => {
    expect(imageTypeForPath("/home/u/notes.txt")).toBeNull();
    expect(imageTypeForPath("/home/u/Makefile")).toBeNull();
    expect(imageTypeForPath("/home/u/pics.png/readme")).toBeNull();
    expect(imageTypeForPath("/home/u/.png")).toBe("image/png");
  });
});

describe("peerMessage", () => {
  test("splits the sender from the body, even with quotes in the name", () => {
    expect(
      peerMessage(
        '[Mandor: message from session "say "hi"" (id x); reply with send_message]\na\nb',
      ),
    ).toEqual({ from: 'say "hi"', body: "a\nb" });
  });

  test("a sender on another machine is named with it", () => {
    const from =
      '[Mandor: message from session "lead" (id a1) on machine "Office PC"';
    const reply =
      'reply with send_message, session "a1" and machine "Office PC"';
    expect(peerMessage(`${from}; ${reply}]\nhi\n[x]\nthere`)).toEqual({
      from: "lead · Office PC",
      body: "hi\n[x]\nthere",
    });
    // The reply hint when this computer can't reach that machine.
    expect(
      peerMessage(
        `${from}; ${reply} (this machine doesn't have "Office PC" set up yet; ask the user to add it under Settings, Machines)]\nhi`,
      ),
    ).toEqual({ from: "lead · Office PC", body: "hi" });
  });

  test("the brief from the session that created this one is one too", () => {
    expect(
      peerMessage(
        '[Mandor: this session was created by session "lead" (id a). To report back or ask it something, use the mandor send_message tool with session "a".]\n\nDo it.\nNow.',
      ),
    ).toEqual({ from: "lead", body: "Do it.\nNow." });
  });

  test("claude's tags around a paste are left out", () => {
    const message =
      '[Mandor: message from session "api" (id 1); reply with send_message]\nhi\nyou';
    const pasted = `\n\n<pasted_content id="6d97">\n${message}\n</pasted_content id="6d97">\n`;
    expect(unpasted(pasted)).toBe(message);
    expect(
      unpasted('look: <pasted_content id="1">\na\n</pasted_content id="1"> ok'),
    ).toBe("look: a ok");
    expect(unpasted("\nplain\n")).toBe("\nplain\n");
    expect(unpasted("what is <pasted_content>?")).toBe(
      "what is <pasted_content>?",
    );
  });

  test("anything else is not a peer message", () => {
    expect(peerMessage("hello")).toBeNull();
    expect(peerMessage("[Mandor: message from session")).toBeNull();
    expect(peerMessage(undefined)).toBeNull();
  });
});

describe("questionText", () => {
  const ask = (tool_name, input = {}) => ({
    type: "control_request",
    request_id: "r1",
    request: { subtype: "can_use_tool", tool_name, input },
  });

  test("a turn end or plain output is not a question", () => {
    expect(questionText([])).toBeNull();
    expect(
      questionText([
        { type: "assistant", message: { content: [] } },
        { type: "result", subtype: "success" },
      ]),
    ).toBeNull();
    expect(
      questionText([
        { type: "control_request", request: { subtype: "interrupt" } },
      ]),
    ).toBeNull();
  });

  test("AskUserQuestion shows the first question", () => {
    const q = ask("AskUserQuestion", {
      questions: [{ question: "Which database?" }, { question: "Second?" }],
    });
    expect(questionText([{ type: "result" }, q])).toBe("Which database?");
    expect(questionText([ask("AskUserQuestion", { questions: [] })])).toBe(
      "Claude has a question",
    );
  });

  test("permission prompts name the tool", () => {
    expect(questionText([ask("Bash", { command: "ls" })])).toBe(
      "Needs permission to use Bash",
    );
    expect(questionText([ask("ExitPlanMode")])).toBe("Plan ready for review");
  });
});

describe("markLocalImage", () => {
  const mark = (src, tag = "img") => {
    const el = document.createElement(tag);
    el.setAttribute("src", src);
    markLocalImage(el);
    return [el.getAttribute("src"), el.dataset.localSrc];
  };

  test("moves a local path out of src, decoded", () => {
    expect(mark("/tmp/a%20b.png")).toEqual([null, "/tmp/a b.png"]);
    expect(mark("file:///tmp/x.png")).toEqual([null, "/tmp/x.png"]);
  });

  test("leaves web, protocol-relative, relative and non-image sources", () => {
    expect(mark("https://x.test/y.png")).toEqual([
      "https://x.test/y.png",
      undefined,
    ]);
    expect(mark("//cdn.test/y.png")).toEqual(["//cdn.test/y.png", undefined]);
    expect(mark("y.png")).toEqual(["y.png", undefined]);
    expect(mark("/tmp/a.png", "iframe")).toEqual(["/tmp/a.png", undefined]);
  });
});

describe("ChatView", () => {
  let host;
  let view;
  let calls;
  let queuedImages = [];
  let images = {};

  beforeAll(() => {
    host = document.createElement("div");
    document.body.append(host);
  });

  beforeEach(() => {
    view?.dispose();
    calls = [];
    view = new ChatView(host, {
      cwd: "/w",
      hooks: {
        send: (t, images) =>
          calls.push(images?.length ? ["send", t, images] : ["send", t]),
        bash: (c) => calls.push(["bash", c]),
        interrupt: () => calls.push(["interrupt"]),
        answer: (id, r) => calls.push(["answer", id, r]),
        control: (r) => calls.push(["control", r]),
        queuedImages: async (uuid) => {
          calls.push(["queuedImages", uuid]);
          return queuedImages;
        },
        openUrl: (u) => calls.push(["open", u]),
        copy: (t) => calls.push(["copy", t]),
        selected: (t) => calls.push(["selected", t]),
        image: async (q) => {
          calls.push(["image", q]);
          return images[q.toolUseId || q.path] ?? null;
        },
      },
    });
  });

  const assistant = (id, content, extra = {}) => ({
    type: "assistant",
    message: { id, content },
    ...extra,
  });
  const partial = (event) => ({ type: "stream_event", event });
  const log = () => view.log;

  test("messages show when they were sent or received", () => {
    const sent = Date.now();
    view.applyEvents([
      { type: "mandor_user", text: "hi", seq: 1, at: sent },
      partial({ type: "message_start", message: { id: "m1" } }),
      partial({
        type: "content_block_start",
        index: 0,
        content_block: { type: "text", text: "" },
      }),
    ]);
    const [user, streamed] = log().children;
    expect(user.dataset.time).toBe(messageTime(sent));
    expect(streamed.dataset.time).toBeUndefined();
    view.applyEvents([
      assistant("m1", [{ type: "text", text: "yo" }], { seq: 2, at: sent }),
      { type: "result", seq: 3, at: sent },
    ]);
    expect(streamed.dataset.time).toBe(messageTime(sent));
    expect(view.text()).not.toContain(messageTime(sent));
  });

  const PEER =
    '[Mandor: message from session "api work" (id abc-1); reply with send_message]\n\nBackend is merged.\nSecond line.';

  test("a message from another session shows collapsed, with its sender and first line", () => {
    view.applyEvents([{ type: "mandor_user", text: PEER, seq: 1 }]);
    const msg = log().querySelector(".chat-msg.user.peer");
    const card = msg.querySelector("details.chat-peer");
    expect(card.open).toBe(false);
    expect(card.querySelector(".chat-peer-from").textContent).toBe("api work");
    expect(card.querySelector(".chat-peer-preview").textContent).toBe(
      "Backend is merged.",
    );
    const body = card.querySelector(".chat-bubble-text").textContent;
    expect(body).toBe("Backend is merged.\nSecond line.");
    expect(body).not.toContain("[Mandor:");
  });

  test("a message from another session in history shows the same way", () => {
    view.applyEvents([
      { type: "user", message: { content: PEER } },
      { type: "user", message: { content: [{ type: "text", text: PEER }] } },
    ]);
    expect(log().querySelectorAll("details.chat-peer").length).toBe(2);
  });

  test("a message from claude's own SendMessage tool shows the same card", () => {
    const ev = { type: "mandor_peer", from: "lead", text: "Merged.\nMore." };
    view.applyEvents([{ ...ev, seq: 1, at: Date.now() }]);
    const card = log().querySelector(".chat-msg.user.peer details.chat-peer");
    expect(card.open).toBe(false);
    expect(card.querySelector(".chat-peer-from").textContent).toBe("lead");
    expect(card.querySelector(".chat-peer-preview").textContent).toBe(
      "Merged.",
    );
    expect(card.querySelector(".chat-bubble-text").textContent).toBe(
      "Merged.\nMore.",
    );
    expect(card.closest(".chat-msg").dataset.time).toBeTruthy();
    expect(view.text()).toContain("> Message from lead:\nMerged.\nMore.");
  });

  test("an ordinary message keeps its plain bubble", () => {
    view.applyEvents([{ type: "mandor_user", text: "hello", seq: 1 }]);
    const msg = log().querySelector(".chat-msg.user");
    expect(msg.classList.contains("peer")).toBe(false);
    expect(msg.querySelector("details")).toBeNull();
    expect(msg.querySelector(".chat-bubble-text").textContent).toBe("hello");
  });

  test("a message sent mid-turn shows as queued until claude takes it in", () => {
    view.applyEvents([
      { type: "mandor_user", text: "first", seq: 1 },
      { type: "mandor_user", text: "second", queued: 1, seq: 2 },
      { type: "mandor_user", text: "third", queued: 2, seq: 3 },
    ]);
    const queued = () =>
      [...log().querySelectorAll(".chat-msg.queued")].map((m) => m.textContent);
    expect(queued()).toEqual(["second", "third"]);
    view.applyEvents([{ type: "mandor_delivered", ids: [1], seq: 4 }]);
    expect(queued()).toEqual(["third"]);
    expect(log().children.length).toBe(3);
    view.markEnded();
    expect(queued()).toEqual([]);
  });

  describe("queued messages", () => {
    const queue = (extra = {}) =>
      view.applyEvents([
        { type: "mandor_user", text: "first", seq: 1 },
        {
          type: "mandor_user",
          text: "second",
          queued: 1,
          uuid: "u1",
          seq: 2,
          ...extra,
        },
      ]);
    const queuedMsg = () => log().querySelector(".chat-msg.queued");
    const buttons = () =>
      [...queuedMsg().querySelectorAll("button")].map((b) => b.textContent);
    const press = (label) =>
      [...queuedMsg().querySelectorAll("button")]
        .find((b) => b.textContent === label)
        .click();
    const answer = (response, seq = 3) =>
      view.applyEvents([
        {
          type: "control_response",
          response: { subtype: "success", request_id: "r", response },
          seq,
        },
      ]);
    const notes = () =>
      [...log().querySelectorAll(".chat-note")].map((n) => n.textContent);
    const key = (k, opts = {}) => {
      const e = new KeyboardEvent("keydown", {
        key: k,
        cancelable: true,
        ...opts,
      });
      view.input.dispatchEvent(e);
      return e;
    };

    test("Edit withdraws the message and puts it back in the composer", () => {
      queue();
      expect(buttons()).toEqual(["Edit", "Send now"]);
      expect(view.text()).not.toContain("Edit");
      view.input.value = "draft";
      press("Edit");
      press("Edit");
      expect(calls).toEqual([
        ["control", { subtype: "cancel_async_message", message_uuid: "u1" }],
      ]);
      expect(queuedMsg()).not.toBeNull();
      answer({ cancelled: true, message_uuid: "u1" });
      expect(queuedMsg()).toBeNull();
      expect(view.input.value).toBe("second\ndraft");
    });

    test("another client's withdrawal only removes the message", () => {
      queue();
      answer({ cancelled: true, message_uuid: "u1" });
      expect(queuedMsg()).toBeNull();
      expect(view.input.value).toBe("");
    });

    test("a withdrawal claude refused says the message was already sent", () => {
      queue();
      press("Edit");
      view.applyEvents([{ type: "mandor_delivered", ids: [1], seq: 3 }]);
      answer({ cancelled: false, message_uuid: "u1" }, 4);
      expect(notes()).toContain("Already sent to claude.");
      expect(view.input.value).toBe("");
      expect(log().querySelector('[data-uuid="u1"]')).not.toBeNull();
    });

    test("Send now asks claude to stop the turn and take the message", () => {
      queue();
      press("Send now");
      expect(calls).toEqual([
        [
          "control",
          { subtype: "interrupt", send_now: true, message_uuid: "u1" },
        ],
      ]);
      answer({ still_queued: ["u1"], send_now: "stopped" });
      expect(notes()).not.toContain("Nothing waiting to send.");
    });

    test("Edit puts a message's images back as attachments", async () => {
      const thumb = "data:image/jpeg;base64,dGh1bWI=";
      queuedImages = [{ media_type: "image/png", data: "ZnVsbA==", thumb }];
      queue({ images: [thumb] });
      expect(buttons()).toEqual(["Edit", "Send now"]);
      press("Edit");
      await Promise.resolve();
      await Promise.resolve();
      expect(calls).toEqual([
        ["queuedImages", "u1"],
        ["control", { subtype: "cancel_async_message", message_uuid: "u1" }],
      ]);
      answer({ cancelled: true, message_uuid: "u1" });
      expect(view.input.value).toBe("second");
      expect(view.attachments.length).toBe(1);
      expect(view.attachEl.querySelector("img.chat-thumb").src).toBe(thumb);
      calls = [];
      view.input.value = "edited";
      await view.submit();
      expect(calls).toEqual([["send", "edited", queuedImages]]);
      queuedImages = [];
    });

    test("Edit gives up when the images can't be fetched", async () => {
      view.hooks.queuedImages = async () => {
        throw new Error("chat session is not running");
      };
      queue({ images: [null] });
      press("Edit");
      await Promise.resolve();
      await Promise.resolve();
      expect(calls).toEqual([]);
      expect(notes()).toContain("Couldn't edit: chat session is not running");
      expect(queuedMsg()).not.toBeNull();
    });

    test("Up in an empty composer edits the last queued message", () => {
      queue();
      view.input.value = "x";
      key("ArrowUp");
      expect(calls).toEqual([]);
      view.input.value = "";
      expect(key("ArrowUp").defaultPrevented).toBe(true);
      expect(calls).toEqual([
        ["control", { subtype: "cancel_async_message", message_uuid: "u1" }],
      ]);
    });

    test("Ctrl+X Ctrl+S sends every queued message now", () => {
      queue();
      key("Control", { ctrlKey: true });
      key("x", { ctrlKey: true });
      key("Control", { ctrlKey: true });
      expect(key("s", { ctrlKey: true }).defaultPrevented).toBe(true);
      expect(calls).toEqual([
        ["control", { subtype: "interrupt", send_now: true }],
      ]);
      answer({ send_now: "nothing_waiting" });
      expect(notes()).toContain("Nothing waiting to send.");
    });

    test("Ctrl+S alone, or after cutting a selection, does nothing", () => {
      queue();
      expect(key("s", { ctrlKey: true }).defaultPrevented).toBe(false);
      key("x", { ctrlKey: true });
      key("a");
      key("s", { ctrlKey: true });
      view.input.value = "abc";
      view.input.setSelectionRange(0, 2);
      key("x", { ctrlKey: true });
      key("s", { ctrlKey: true });
      expect(calls).toEqual([]);
    });
  });

  test("history messages use the transcript's timestamps", () => {
    view.loadHistory([
      {
        type: "user",
        timestamp: "2026-11-30T09:15:00.000Z",
        message: { content: "hi" },
      },
      assistant("m1", [{ type: "text", text: "yo" }]),
    ]);
    const [user, reply] = log().children;
    expect(user.dataset.time).toBe(
      messageTime(Date.parse("2026-11-30T09:15:00.000Z")),
    );
    expect(reply.dataset.time).toBeUndefined();
  });

  test("streamed text is replaced by the final block, not duplicated", () => {
    view.applyEvents([
      { type: "mandor_user", text: "hi", seq: 1 },
      partial({ type: "message_start", message: { id: "m1" } }),
      partial({
        type: "content_block_start",
        index: 0,
        content_block: { type: "text" },
      }),
      partial({
        type: "content_block_delta",
        index: 0,
        delta: { type: "text_delta", text: "Hel" },
      }),
      assistant("m1", [{ type: "text", text: "Hello **there**" }], { seq: 2 }),
    ]);
    const msgs = log().querySelectorAll(".chat-msg.assistant");
    expect(msgs.length).toBe(1);
    expect(msgs[0].innerHTML).toContain("<strong>there</strong>");
    expect(view.busy).toBe(true);
    view.applyEvents([{ type: "result", subtype: "success", seq: 3 }]);
    expect(view.busy).toBe(false);
    expect(log().querySelector(".streaming")).toBeNull();
  });

  test("events are de-duplicated by seq", () => {
    const evs = [
      { type: "mandor_user", text: "one", seq: 1 },
      { type: "mandor_user", text: "two", seq: 2 },
    ];
    view.applyEvents(evs);
    view.applyEvents(evs);
    expect(log().querySelectorAll(".chat-msg.user").length).toBe(2);
  });

  // happy-dom is too incomplete for DOMPurify to sanitize correctly, so this
  // only checks that rendered markdown goes through it.
  test("markdown is passed through DOMPurify", () => {
    const real = DOMPurify.sanitize;
    const seen = [];
    DOMPurify.sanitize = (html) => (seen.push(html), "<p>clean</p>");
    try {
      view.applyEvents([assistant("m", [{ type: "text", text: "**x**" }])]);
    } finally {
      DOMPurify.sanitize = real;
    }
    expect(seen).toEqual(["<p><strong>x</strong></p>\n"]);
    expect(log().querySelector(".chat-md").innerHTML).toBe("<p>clean</p>");
  });

  test("a tool result's image loads from the transcript in place", async () => {
    images = { t1: { mediaType: "image/png", data: "QUJD" } };
    view.applyEvents([
      assistant("m", [{ type: "tool_use", id: "t1", name: "Read", input: {} }]),
      {
        type: "user",
        message: {
          content: [
            {
              type: "tool_result",
              tool_use_id: "t1",
              content: [{ type: "text", text: "read" }, { type: "image" }],
            },
          ],
        },
      },
    ]);
    const card = log().querySelector(".chat-tool");
    expect(card.querySelector(".chat-tool-result").textContent).toBe("read");
    const slot = card.querySelector(".chat-thumb-none");
    await view.loadImage(slot);
    expect(calls).toContainEqual(["image", { toolUseId: "t1" }]);
    expect(card.querySelector("img.chat-thumb").getAttribute("src")).toBe(
      "data:image/png;base64,QUJD",
    );
  });

  test("a markdown image at a local path loads once, or says it can't", async () => {
    images = {};
    const real = DOMPurify.sanitize;
    DOMPurify.sanitize = () => '<p><img data-local-src="/tmp/gone.png"></p>';
    try {
      view.applyEvents([assistant("m", [{ type: "text", text: "x" }])]);
    } finally {
      DOMPurify.sanitize = real;
    }
    const slot = log().querySelector(".chat-md .chat-thumb-none");
    expect(slot.title).toBe("/tmp/gone.png");
    await view.loadImage(slot);
    await view.loadImage(view.imageSlot({ path: "/tmp/gone.png" }));
    expect(slot.textContent).toBe("Image not available: /tmp/gone.png");
    expect(calls.filter((c) => c[0] === "image")).toEqual([
      ["image", { path: "/tmp/gone.png" }],
    ]);
  });

  test("a repeated remote-control state notes only its changes", () => {
    const bridge = (state) => ({
      type: "system",
      subtype: "bridge_state",
      state,
    });
    view.applyEvents(
      ["ready", "connected", "connected", "connected", "ready", "ready"].map(
        bridge,
      ),
    );
    const notes = [...log().querySelectorAll(".chat-note")].map(
      (n) => n.textContent,
    );
    expect(notes).toEqual([
      "Remote control: ready",
      "Remote control: connected",
      "Remote control: ready",
    ]);
  });

  test("each tool card draws its own copy of a shared icon", () => {
    view.applyEvents([
      assistant("m", [
        { type: "tool_use", id: "t1", name: "Read", input: {} },
        { type: "tool_use", id: "t2", name: "Read", input: {} },
      ]),
    ]);
    const eyes = [...log().querySelectorAll(".chat-tool svg")].filter((svg) =>
      svg.querySelector("circle"),
    );
    expect(eyes).toHaveLength(2);
    expect(eyes[0]).not.toBe(eyes[1]);
    expect(eyes[1].isEqualNode(eyes[0])).toBe(true);
  });

  test("tool card gets its result and an Edit shows a diff", () => {
    view.applyEvents([
      assistant("m", [
        {
          type: "tool_use",
          id: "t1",
          name: "Edit",
          input: { file_path: "/w/a.js", old_string: "a", new_string: "b" },
        },
      ]),
    ]);
    const card = log().querySelector(".chat-tool");
    expect(card.open).toBe(false);
    expect(card.classList.contains("pending")).toBe(true);
    expect(card.querySelector(".chat-tool-arg").textContent).toBe("a.js");
    expect(card.querySelector(".chat-diff .del").textContent).toBe("- a");
    view.applyEvents([
      {
        type: "user",
        message: {
          content: [{ type: "tool_result", tool_use_id: "t1", content: "ok" }],
        },
      },
    ]);
    expect(card.classList.contains("done")).toBe(true);
    expect(card.querySelector(".chat-tool-result").textContent).toBe("ok");
  });

  test("an interrupted turn marks pending tools stopped", () => {
    view.applyEvents([
      assistant("m", [
        {
          type: "tool_use",
          id: "t1",
          name: "Bash",
          input: { command: "sleep 9" },
        },
      ]),
      { type: "result", subtype: "error_during_execution", is_error: true },
    ]);
    expect(
      log().querySelector(".chat-tool").classList.contains("stopped"),
    ).toBe(true);
    expect(log().textContent).toContain("Interrupted");
  });

  test("an interrupt marker followed by its result notes it once", () => {
    view.applyEvents([
      assistant("m", [{ type: "text", text: "partial" }]),
      {
        type: "user",
        message: {
          content: [{ type: "text", text: "[Request interrupted by user]" }],
        },
      },
      { type: "result", subtype: "error_during_execution", is_error: true },
    ]);
    const notes = [...log().querySelectorAll(".chat-note")].map(
      (n) => n.textContent,
    );
    expect(notes).toEqual(["Interrupted"]);
  });

  test("subagent events go inside the parent tool card", () => {
    view.applyEvents([
      assistant("m", [
        {
          type: "tool_use",
          id: "t1",
          name: "Task",
          input: { description: "look" },
        },
      ]),
      assistant(
        "s",
        [{ type: "tool_use", id: "t2", name: "Grep", input: { pattern: "x" } }],
        { parent_tool_use_id: "t1" },
      ),
    ]);
    expect(log().querySelectorAll(".chat-tool").length).toBe(1);
    expect(log().querySelector(".chat-tool-sub").textContent).toBe("Grep x");
  });

  test("permission prompt: allow, always allow, deny with feedback", () => {
    const request = {
      subtype: "can_use_tool",
      tool_name: "Bash",
      input: { command: "rm x" },
      permission_suggestions: [{ type: "addRules" }],
    };
    view.applyEvents([{ type: "control_request", request_id: "r1", request }]);
    const card = log().querySelector(".chat-perm");
    expect(card.querySelectorAll(".chat-copy").length).toBe(1);
    const buttons = [...card.querySelectorAll("button:not(.chat-copy)")];
    expect(buttons.map((b) => b.textContent)).toEqual([
      "Allow",
      "Always allow",
      "Deny",
    ]);
    buttons[1].click();
    expect(calls.at(-1)).toEqual([
      "answer",
      "r1",
      {
        behavior: "allow",
        updatedInput: { command: "rm x" },
        updatedPermissions: [{ type: "addRules" }],
      },
    ]);
    card.querySelector(".chat-perm-feedback").value = "use trash";
    buttons[2].click();
    expect(calls.at(-1)[2]).toEqual({ behavior: "deny", message: "use trash" });
    expect(view.pendingPermissions()).toBe(1);
    view.applyEvents([
      { type: "mandor_resolved", request_id: "r1", behavior: "deny" },
    ]);
    expect(view.pendingPermissions()).toBe(0);
    expect(card.querySelector(".chat-perm-state").textContent).toBe("Denied");
    expect(buttons.every((b) => b.disabled)).toBe(true);
  });

  test("a repeated permission request isn't drawn twice", () => {
    const ev = {
      type: "control_request",
      request_id: "r1",
      request: { subtype: "can_use_tool", tool_name: "Read", input: {} },
    };
    view.applyEvents([ev]);
    view.applyEvents([ev]);
    expect(log().querySelectorAll(".chat-perm").length).toBe(1);
  });

  test("AskUserQuestion answers by question text", () => {
    const input = {
      questions: [
        {
          question: "Color?",
          multiSelect: false,
          options: [{ label: "Red" }, { label: "Blue" }],
        },
      ],
    };
    view.applyEvents([
      {
        type: "control_request",
        request_id: "q1",
        request: {
          subtype: "can_use_tool",
          tool_name: "AskUserQuestion",
          input,
        },
      },
    ]);
    const card = log().querySelector(".chat-perm");
    const opts = [...card.querySelectorAll(".chat-option")];
    opts[0].click();
    opts[1].click(); // single select: Blue replaces Red
    [...card.querySelectorAll("button")]
      .find((b) => b.textContent === "Submit")
      .click();
    expect(calls.at(-1)[2]).toEqual({
      behavior: "allow",
      updatedInput: { ...input, answers: { "Color?": "Blue" } },
    });
  });

  test("history renders commands, output and hides bookkeeping", () => {
    view.loadHistory([
      {
        type: "user",
        message: { content: "<local-command-caveat>c</local-command-caveat>" },
      },
      {
        type: "user",
        message: { content: "<command-name>/model</command-name>" },
      },
      {
        type: "user",
        message: {
          content: "<local-command-stdout>Set</local-command-stdout>",
        },
      },
      { type: "user", isMeta: true, message: { content: "meta" } },
      {
        type: "user",
        isCompactSummary: true,
        message: { content: "long summary" },
      },
      { type: "user", message: { content: "hello" } },
    ]);
    const text = log().textContent;
    expect(text).toContain("/model");
    expect(text).toContain("Set");
    expect(text).toContain("Conversation compacted");
    expect(text).not.toContain("long summary");
    expect(text).not.toContain("meta");
    expect(log().querySelectorAll(".chat-msg.user").length).toBe(2);
  });

  test("a task note shows only when no tool card covers it", () => {
    view.applyEvents([
      assistant("m1", [
        { type: "tool_use", id: "t1", name: "Bash", input: { command: "ls" } },
      ]),
      {
        type: "system",
        subtype: "task_notification",
        tool_use_id: "t1",
        summary: "ls",
      },
      {
        type: "system",
        subtype: "task_notification",
        summary: "Background job done",
      },
    ]);
    const notes = [...log().querySelectorAll(".chat-note")].map(
      (n) => n.textContent,
    );
    expect(notes).toEqual(["Background job done"]);
  });

  test("background tasks show a count, list and clear", () => {
    const chip = () => view.root.querySelector(".chat-tasks");
    const list = () => view.root.querySelector(".chat-tasks-list");
    expect(chip().hidden).toBe(true);
    view.applyEvents([
      {
        type: "system",
        subtype: "background_tasks_changed",
        tasks: [
          { task_id: "a", task_type: "local_bash", description: "dev server" },
          { task_id: "b", task_type: "local_agent", description: "research" },
          {
            task_id: "c",
            task_type: "monitor",
            description: "w",
            ambient: true,
          },
        ],
      },
    ]);
    expect(chip().hidden).toBe(false);
    expect(chip().textContent).toBe("2 background tasks");
    expect(list().hidden).toBe(true);
    chip().click();
    expect(list().hidden).toBe(false);
    expect([...list().children].map((li) => li.textContent)).toEqual([
      "dev server",
      "research",
    ]);
    view.applyEvents([
      {
        type: "system",
        subtype: "background_tasks_changed",
        tasks: [{ task_id: "a", task_type: "local_bash", description: "x" }],
      },
    ]);
    expect(chip().textContent).toBe("1 background task");
    view.applyEvents([
      { type: "system", subtype: "background_tasks_changed", tasks: [] },
    ]);
    expect(chip().hidden).toBe(true);
    expect(list().hidden).toBe(true);
  });

  test("lastReplyText is the latest reply as one plain line", () => {
    expect(view.lastReplyText()).toBe("");
    view.applyEvents([
      {
        type: "assistant",
        message: { id: "m1", content: [{ type: "text", text: "first" }] },
      },
      {
        type: "assistant",
        message: {
          id: "m2",
          content: [
            { type: "text", text: "## Done\n\nPushed **the** `branch`.\n" },
          ],
        },
      },
    ]);
    expect(view.lastReplyText()).toBe("Done Pushed the branch.");
    view.reset();
    expect(view.lastReplyText()).toBe("");
  });

  describe("a dormant view", () => {
    const ask = (id) => ({
      type: "control_request",
      request_id: id,
      request: { subtype: "can_use_tool", tool_name: "Bash", input: {} },
    });
    const history = [
      { type: "user", message: { content: "old question" } },
      assistant("h1", [{ type: "text", text: "old answer" }]),
    ];
    const steps = [
      [{ type: "mandor_user", text: "go", seq: 1 }],
      [partial({ type: "message_start", message: { id: "m1" } })],
      [assistant("m1", [{ type: "text", text: "on it" }], { seq: 2 })],
      [
        assistant("s1", [{ type: "text", text: "sub-agent text" }], {
          parent_tool_use_id: "t1",
          seq: 3,
        }),
      ],
      [ask("p1"), ask("p2")],
      [{ type: "mandor_resolved", request_id: "p1", behavior: "allow" }],
      [{ type: "control_cancel_request", request_id: "p2" }],
      [assistant("m2", "## All **done**", { seq: 4 })],
      [{ type: "result", seq: 5 }],
      [{ type: "system", subtype: "init", seq: 6 }],
    ];
    const status = (v) => [v.busy, v.pendingPermissions(), v.lastReplyText()];

    test("tracks what the session list reads exactly as a rendered one", () => {
      const dormant = new ChatView(document.createElement("div"), {
        cwd: "/w",
        hooks: {},
      });
      dormant.dormant = true;
      view.loadHistory(history);
      dormant.setStatus({
        busy: false,
        seq: 0,
        waiting: [],
        lastReply: "old answer",
      });
      expect(status(dormant)).toEqual(status(view));
      for (const events of steps) {
        view.applyEvents(events);
        dormant.applyEvents(events);
        expect(status(dormant)).toEqual(status(view));
      }
      expect(dormant.lastSeq).toBe(view.lastSeq);
      dormant.dispose();
    });

    test("starts from its status, builds no messages and skips events it has", () => {
      view.dormant = true;
      view.setStatus({ busy: true, seq: 7, waiting: ["p1"], lastReply: null });
      expect(view.lastReplyText()).toBe("");
      view.applyEvents([
        { type: "result", seq: 7 },
        { ...ask("p2"), seq: 8 },
        assistant("m1", [{ type: "text", text: "**new**" }], { seq: 9 }),
      ]);
      expect(log().children.length).toBe(0);
      expect(view.busy).toBe(true);
      expect(view.pendingPermissions()).toBe(2);
      expect(view.lastReplyText()).toBe("new");
      expect(view.lastSeq).toBe(9);
      expect(calls).toEqual([]);
    });

    test("a rendered view put to sleep keeps its status and draft, drops its messages", () => {
      view.loadHistory(history);
      for (const events of steps.slice(0, 6)) view.applyEvents(events);
      view.input.value = "half typed";
      const before = status(view);
      const seq = view.lastSeq;
      view.sleep();
      expect(view.dormant).toBe(true);
      expect(log().children.length).toBe(0);
      expect(status(view)).toEqual(before);
      expect(view.pendingPermissions()).toBe(1);
      expect(view.lastSeq).toBe(seq);
      expect(view.input.value).toBe("half typed");
      view.applyEvents([
        { ...ask("p9"), seq },
        { type: "control_cancel_request", request_id: "p2" },
        { type: "result", seq: seq + 1 },
      ]);
      expect(view.pendingPermissions()).toBe(0);
      expect(view.busy).toBe(false);
      expect(log().children.length).toBe(0);
    });

    test("an idle view put to sleep stays idle with no reply", () => {
      view.sleep();
      expect(status(view)).toEqual([false, 0, ""]);
      expect(view.dormant).toBe(true);
    });
  });

  test("prompt suggestion is ghost text that Tab takes, until the next send", () => {
    const placeholder = view.input.placeholder;
    view.applyEvents([
      { type: "prompt_suggestion", suggestion: "run the tests" },
    ]);
    expect(view.input.placeholder).toBe("run the tests");
    expect(view.root.querySelector(".chat-prompt-suggestion").hidden).toBe(
      true,
    );
    const tab = new KeyboardEvent("keydown", { key: "Tab", cancelable: true });
    view.input.dispatchEvent(tab);
    expect(tab.defaultPrevented).toBe(true);
    expect(view.input.value).toBe("run the tests");
    view.input.value = "";
    view.applyEvents([{ type: "mandor_user", text: "hi" }]);
    expect(view.input.placeholder).toBe(placeholder);
    const tab2 = new KeyboardEvent("keydown", { key: "Tab", cancelable: true });
    view.input.dispatchEvent(tab2);
    expect(tab2.defaultPrevented).toBe(false);
    expect(view.input.value).toBe("");
  });

  test("prompt suggestion is a tappable chip on touch screens", () => {
    const real = window.matchMedia;
    window.matchMedia = (q) => ({ matches: q === "(pointer: coarse)" });
    try {
      const placeholder = view.input.placeholder;
      view.applyEvents([
        { type: "prompt_suggestion", suggestion: "commit it" },
      ]);
      const chip = view.root.querySelector(".chat-prompt-suggestion");
      expect(view.input.placeholder).toBe(placeholder);
      expect(chip.hidden).toBe(false);
      expect(chip.textContent).toBe("commit it");
      chip.click();
      expect(view.input.value).toBe("commit it");
      expect(chip.hidden).toBe(true);
      view.input.value = "";
      view.input.dispatchEvent(new Event("input"));
      expect(chip.hidden).toBe(false);
      view.markEnded();
      expect(chip.hidden).toBe(true);
    } finally {
      window.matchMedia = real;
    }
  });

  test("ending the session clears background tasks", () => {
    view.applyEvents([
      {
        type: "system",
        subtype: "background_tasks_changed",
        tasks: [{ task_id: "a", task_type: "local_bash", description: "x" }],
      },
    ]);
    view.markEnded();
    expect(view.root.querySelector(".chat-tasks").hidden).toBe(true);
  });

  test("live synthetic compaction summary is hidden", () => {
    view.applyEvents([
      { type: "user", isSynthetic: true, message: { content: "summary text" } },
    ]);
    expect(log().textContent).not.toContain("summary text");
  });

  test("live compaction summary in blocks leaves only the boundary note", () => {
    view.applyEvents([
      { type: "system", subtype: "compact_boundary", seq: 1 },
      {
        type: "user",
        isReplay: false,
        isSynthetic: true,
        message: { content: [{ type: "text", text: "summary text" }] },
        seq: 2,
      },
    ]);
    const text = log().textContent;
    expect(text).not.toContain("summary text");
    expect(text.match(/Conversation compacted/g)).toHaveLength(1);
    expect(log().querySelectorAll(".chat-msg.user").length).toBe(0);
  });

  test("compaction summary without isReplay is hidden, and so is later synthetic text", () => {
    view.applyEvents([
      { type: "system", subtype: "compact_boundary", seq: 1 },
      {
        type: "user",
        isSynthetic: true,
        message: { content: [{ type: "text", text: "summary text" }] },
        seq: 2,
      },
      {
        type: "user",
        isSynthetic: true,
        message: { content: [{ type: "text", text: "skill body" }] },
        seq: 3,
      },
    ]);
    const text = log().textContent;
    expect(text).not.toContain("summary text");
    expect(text).not.toContain("skill body");
    expect(text.match(/Conversation compacted/g)).toHaveLength(1);
  });

  test("a skill's injected instructions don't render as user messages", () => {
    view.applyEvents([
      {
        type: "assistant",
        message: {
          content: [
            {
              type: "tool_use",
              id: "s1",
              name: "Skill",
              input: { skill: "review-pr-comments" },
            },
          ],
        },
        seq: 1,
      },
      {
        type: "user",
        message: {
          content: [
            {
              type: "tool_result",
              tool_use_id: "s1",
              content: "Launching skill: review-pr-comments",
            },
          ],
        },
        seq: 2,
      },
      {
        type: "user",
        isSynthetic: true,
        message: {
          content: [
            { type: "text", text: "(Re-invocation of /review-pr-comments)" },
          ],
        },
        seq: 3,
      },
      {
        type: "user",
        isSynthetic: true,
        message: { content: [{ type: "text", text: "## Context\n- Open PR" }] },
        seq: 4,
      },
    ]);
    expect(log().textContent).not.toContain("Re-invocation");
    expect(log().textContent).not.toContain("Open PR");
    expect(log().querySelectorAll(".chat-msg.user").length).toBe(0);
    expect(log().textContent).toContain("review-pr-comments");
  });

  test("a replayed synthetic message in blocks still renders", () => {
    view.applyEvents([
      {
        type: "user",
        isReplay: true,
        isSynthetic: true,
        message: {
          content: [
            {
              type: "text",
              text: "<local-command-stdout>Set</local-command-stdout>",
            },
          ],
        },
      },
    ]);
    expect(log().textContent).toContain("Set");
  });

  test("compose: Enter sends, Shift+Enter doesn't, /clear is refused", () => {
    const key = (k, opts = {}) =>
      view.input.dispatchEvent(
        new KeyboardEvent("keydown", { key: k, bubbles: true, ...opts }),
      );
    view.input.value = "line";
    key("Enter", { shiftKey: true });
    expect(calls).toEqual([]);
    key("Enter");
    expect(calls).toEqual([["send", "line"]]);
    expect(view.input.value).toBe("");
    view.input.value = "/clear";
    key("Enter");
    expect(calls.length).toBe(1);
    expect(log().textContent).toContain("/clear isn't supported");
  });

  const fakeAttachment = (ready) => {
    const chip = document.createElement("div");
    view.attachEl.append(chip);
    view.attachEl.hidden = false;
    const att = { chip, ready };
    view.attachments.push(att);
    return att;
  };
  const img = {
    media_type: "image/png",
    data: "QUJD",
    thumb: "data:image/jpeg;base64,QUJD",
  };

  test("compose: images send with the text, and alone", async () => {
    fakeAttachment(Promise.resolve(img));
    view.input.value = "what is this";
    await view.submit();
    expect(calls).toEqual([["send", "what is this", [img]]]);
    expect(view.attachments).toEqual([]);
    expect(view.attachEl.hidden).toBe(true);
    expect(view.attachEl.children.length).toBe(0);

    fakeAttachment(Promise.resolve(img));
    await view.submit();
    expect(calls[1]).toEqual(["send", "", [img]]);
    expect(view.sent).toEqual(["what is this"]);
  });

  test("compose: nothing is sent when every image failed and there's no text", async () => {
    const failed = Promise.reject(new Error("bad"));
    failed.catch(() => {});
    fakeAttachment(failed);
    await view.submit();
    expect(calls).toEqual([]);
    await view.submit(); // empty compose: no-op
    expect(calls).toEqual([]);
  });

  test("autosize keeps the box height while measuring and the input's scroll", () => {
    const box = view.input.parentElement;
    let heldDuringMeasure;
    Object.defineProperty(view.input, "scrollHeight", {
      get: () => ((heldDuringMeasure = box.style.minHeight), 400),
      configurable: true,
    });
    view.input.scrollTop = 120;
    view.input.value = "many\nlines";
    view.autosize();
    expect(heldDuringMeasure).not.toBe("");
    expect(box.style.minHeight).toBe("");
    expect(view.input.style.height).toBe("240px");
    expect(view.input.scrollTop).toBe(120);
  });

  test("compose: ! runs a shell command and keeps the attachments", async () => {
    const att = fakeAttachment(Promise.resolve(img));
    view.input.value = "!  git status ";
    view.autosize();
    expect(view.input.classList.contains("bash")).toBe(true);
    await view.submit();
    expect(calls).toEqual([["bash", "git status"]]);
    expect(view.input.value).toBe("");
    expect(view.input.classList.contains("bash")).toBe(false);
    expect(view.attachments).toEqual([att]);
    expect(view.sent).toEqual(["!  git status"]);
    view.input.value = "!";
    await view.submit();
    expect(calls.length).toBe(1);
  });

  test("! commands and their output render live", () => {
    view.applyEvents([
      { type: "mandor_bash", command: "ls", seq: 1 },
      {
        type: "mandor_bash_output",
        stdout: "a\n",
        stderr: "warn\n",
        code: 2,
        timed_out: false,
        seq: 2,
      },
      { type: "mandor_bash", command: "true", seq: 3 },
      { type: "mandor_bash_output", stdout: "", stderr: "", code: 0, seq: 4 },
    ]);
    expect(log().querySelector(".chat-bubble").textContent).toBe("! ls");
    expect(log().querySelector(".chat-output").textContent).toBe("a\nwarn");
    expect(log().textContent).toContain("Exit code 2");
    expect(log().textContent).toContain("No output");
    expect(log().textContent.match(/Exit code/g).length).toBe(1);
    expect(view.busy).toBeFalsy();
  });

  test("! context sent ahead of a message renders from history", () => {
    view.loadHistory([
      {
        type: "user",
        message: {
          role: "user",
          content: [
            { type: "text", text: "<bash-input>ls</bash-input>" },
            {
              type: "text",
              text: "<bash-stdout>a</bash-stdout><bash-stderr></bash-stderr>",
            },
            { type: "text", text: "what is a?" },
          ],
        },
      },
    ]);
    const bubbles = [...log().querySelectorAll(".chat-bubble")].map(
      (b) => b.textContent,
    );
    expect(bubbles).toEqual(["! ls", "what is a?"]);
    expect(log().querySelector(".chat-output").textContent).toBe("a");
  });

  test("a removed attachment isn't sent", async () => {
    const att = fakeAttachment(Promise.resolve(img));
    view.dropAttachment(att);
    expect(view.attachEl.hidden).toBe(true);
    view.input.value = "hi";
    await view.submit();
    expect(calls).toEqual([["send", "hi"]]);
  });

  test("dropped files show as chips and their paths go out on send", async () => {
    view.addFiles(["/w/notes.txt", "/w/my report.pdf"]);
    const chips = view.root.querySelectorAll(".chat-attachment-file");
    expect([...chips].map((c) => c.textContent)).toEqual([
      "notes.txt×",
      "my report.pdf×",
    ]);
    expect(view.input.value).toBe("");
    view.input.value = "summarise these";
    await view.submit();
    expect(calls).toEqual([
      ["send", 'summarise these\n/w/notes.txt "/w/my report.pdf"'],
    ]);
    expect(view.root.querySelector(".chat-attachments").hidden).toBe(true);
  });

  test("a file chip alone sends its path; a removed one sends nothing", async () => {
    view.addFiles(["/w/a.log", "/w/b.log"]);
    view.root.querySelector(".chat-attachment-remove").click();
    await view.submit();
    expect(calls).toEqual([["send", "/w/b.log"]]);
  });

  test("addImages hands back files that aren't images", () => {
    const pdf = new File(["x"], "a.pdf", { type: "application/pdf" });
    expect(view.addImages([pdf])).toEqual([pdf]);
    expect(view.attachments.length).toBe(0);
    expect(view.attachEl.hidden).toBe(true);
  });

  describe("selecting text", () => {
    const select = (node, start, end) => {
      const r = document.createRange();
      r.setStart(node, start);
      r.setEnd(node, end);
      const sel = document.getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      view.log.dispatchEvent(new Event("mouseup", { bubbles: true }));
    };
    const textNode = (root, text) => {
      const w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let n; (n = w.nextNode());) if (n.data.includes(text)) return n;
    };
    afterEach(() => document.getSelection().removeAllRanges());

    test("a selection in the conversation is reported", () => {
      view.applyEvents([
        assistant("m1", [{ type: "text", text: "hello world" }]),
      ]);
      select(textNode(log(), "hello world"), 0, 5);
      expect(calls).toEqual([["selected", "hello"]]);
    });

    test("a click, or a selection outside the conversation, isn't", () => {
      view.applyEvents([assistant("m1", [{ type: "text", text: "hello" }])]);
      select(textNode(log(), "hello"), 2, 2);
      const outside = document.createElement("p");
      outside.textContent = "elsewhere";
      document.body.append(outside);
      select(outside.firstChild, 0, 4);
      outside.remove();
      expect(calls).toEqual([]);
    });
  });

  describe("pasting files", () => {
    const paste = (files) => {
      const e = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(e, "clipboardData", { value: { files } });
      view.input.dispatchEvent(e);
      return e;
    };
    const pdf = new File(["x"], "a.pdf", { type: "application/pdf" });

    test("uploads files that aren't images when the host can", () => {
      view.hooks.uploadFiles = (files) => calls.push(["upload", files]);
      expect(paste([pdf]).defaultPrevented).toBe(true);
      expect(calls).toEqual([["upload", [pdf]]]);
      expect(view.attachments.length).toBe(0);
    });

    test("leaves the paste alone when the host can't upload", () => {
      expect(paste([pdf]).defaultPrevented).toBe(false);
      expect(calls).toEqual([]);
    });

    test("plain text pastes as usual", () => {
      view.hooks.uploadFiles = (files) => calls.push(["upload", files]);
      expect(paste([]).defaultPrevented).toBe(false);
      expect(calls).toEqual([]);
    });
  });

  test("user message shows image previews; transcript images get a placeholder", () => {
    view.applyEvents([
      { type: "mandor_user", text: "look", images: [img.thumb, null] },
    ]);
    const bubble = log().querySelector(".chat-bubble");
    expect(bubble.querySelector("img.chat-thumb").src).toBe(img.thumb);
    expect(bubble.querySelector(".chat-thumb-none").textContent).toBe("Image");
    expect(bubble.querySelector(".chat-bubble-text").textContent).toBe("look");
    expect(view.text(5)).toBe("> [image] [image] look");

    view.reset();
    view.loadHistory([
      {
        type: "user",
        message: {
          content: [
            { type: "image" },
            { type: "image" },
            { type: "text", text: "two shots" },
          ],
        },
      },
    ]);
    const msgs = log().querySelectorAll(".chat-msg.user");
    expect(msgs.length).toBe(1);
    expect(msgs[0].querySelectorAll(".chat-thumb-none").length).toBe(2);
    expect(msgs[0].textContent).toContain("two shots");
  });

  test("a preview that isn't an image data URL isn't loaded", () => {
    view.applyEvents([
      { type: "mandor_user", text: "", images: ["https://example.com/x.png"] },
    ]);
    expect(log().querySelector("img")).toBeNull();
    expect(log().querySelector(".chat-thumb-none")).not.toBeNull();
  });

  test("Escape interrupts only while busy", () => {
    const esc = () =>
      view.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    esc();
    expect(calls).toEqual([]);
    view.setBusy(true);
    esc();
    expect(calls).toEqual([["interrupt"]]);
  });

  test("slash autocomplete matches a word inside the name", () => {
    view.setInit({
      commands: [{ name: "jira-report" }, { name: "work-on-jira" }],
    });
    view.input.value = "/work";
    view.input.dispatchEvent(new Event("input"));
    expect([...view.suggestEl.children].map((r) => r.dataset.name)).toEqual([
      "work-on-jira",
    ]);
    view.input.value = "/wjira";
    view.input.dispatchEvent(new Event("input"));
    view.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab" }));
    expect(view.input.value).toBe("/work-on-jira ");
  });

  test("code blocks, commands and ! output get a copy button", () => {
    view.applyEvents([
      assistant("m1", [{ type: "text", text: "Run:\n\n```sh\nls -la\n```" }]),
      assistant("m2", [
        {
          type: "tool_use",
          id: "t1",
          name: "Bash",
          input: { command: "git log" },
        },
      ]),
      { type: "mandor_bash_output", stdout: "out\n", stderr: "", code: 0 },
    ]);
    const buttons = [...log().querySelectorAll(".chat-copy")];
    expect(buttons.length).toBe(3);
    for (const b of buttons) b.click();
    expect(calls).toEqual([
      ["copy", "ls -la"],
      ["copy", "git log"],
      ["copy", "out"],
    ]);
    expect(log().querySelector("pre code").textContent).toBe("ls -la");
    expect(view.text(100)).not.toContain("Copy");
  });

  test("a code block header shows the language and toggles wrapping", () => {
    // happy-dom's DOMPurify drops the language class.
    const real = DOMPurify.sanitize;
    DOMPurify.sanitize = (html) => html;
    try {
      view.applyEvents([
        assistant("m1", [
          { type: "text", text: "```sh\nls\n```\n\n```\nplain\n```" },
        ]),
      ]);
    } finally {
      DOMPurify.sanitize = real;
    }
    const [sh, plain] = log().querySelectorAll(".chat-code");
    const lang = (b) => b.querySelector(".chat-code-lang").textContent;
    expect(lang(sh)).toBe("sh");
    expect(lang(plain)).toBe("text");
    const toggle = sh.querySelector(".chat-wrap");
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    toggle.click();
    expect(sh.classList.contains("nowrap")).toBe(true);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    toggle.click();
    expect(sh.classList.contains("nowrap")).toBe(false);
    view.search.findNext("text");
    expect(view.search.matches("text").length).toBe(0);
  });

  test("a streamed code block keeps its copy button after re-render", async () => {
    view.applyEvents([
      {
        type: "stream_event",
        event: { type: "message_start", message: { id: "s1" } },
      },
      {
        type: "stream_event",
        event: {
          type: "content_block_start",
          index: 0,
          content_block: { type: "text", text: "" },
        },
      },
      {
        type: "stream_event",
        event: {
          type: "content_block_delta",
          index: 0,
          delta: { type: "text_delta", text: "Run:\n\n```\nnpm ci\n```" },
        },
      },
    ]);
    await new Promise((r) => setTimeout(r, 200));
    expect(log().querySelectorAll(".chat-copy").length).toBe(1);
  });

  test("slash autocomplete from the init command list", () => {
    view.setInit({
      commands: [
        { name: "compact", description: "Compact" },
        { name: "context", description: "Context" },
        { name: "model", description: "Model" },
      ],
    });
    view.input.value = "/co";
    view.input.dispatchEvent(new Event("input"));
    const rows = [...view.suggestEl.children].map((r) => r.dataset.name);
    expect(rows).toEqual(["compact", "context"]);
    view.input.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowDown" }),
    );
    view.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab" }));
    expect(view.input.value).toBe("/context ");
    expect(view.suggestEl.hidden).toBe(true);
  });

  test("slash autocomplete works mid-message and replaces only that word", () => {
    view.setInit({ commands: [{ name: "commit" }, { name: "compact" }] });
    const type = (value, caret = value.length) => {
      view.input.value = value;
      view.input.setSelectionRange(caret, caret);
      view.input.dispatchEvent(new Event("input"));
    };
    const rows = () => [...view.suggestEl.children].map((r) => r.dataset.name);
    type("then run /comm");
    expect(view.suggestEl.hidden).toBe(false);
    expect(rows()).toEqual(["commit"]);
    view.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab" }));
    expect(view.input.value).toBe("then run /commit ");
    type("run /comp please", "run /comp".length);
    expect(rows()).toEqual(["compact"]);
    view.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    expect(view.input.value).toBe("run /compact please");
    expect(view.input.selectionStart).toBe("run /compact ".length);
    for (const v of ["a/comm", "see /etc/co", "run /comp"]) {
      type(v, v === "run /comp" ? 6 : v.length);
      expect(view.suggestEl.hidden).toBe(true);
    }
  });

  test("text() returns the newest lines for read_session", () => {
    view.applyEvents([
      { type: "mandor_user", text: "q", seq: 1 },
      assistant("m", [{ type: "text", text: "a1\na2" }], { seq: 2 }),
    ]);
    expect(view.text(2)).toBe("a1\na2");
    expect(view.text(100)).toBe("> q\n\na1\na2");
  });

  test("back-to-back tool calls share a collapsible group", () => {
    const bash = (id, command) => ({
      type: "tool_use",
      id,
      name: "Bash",
      input: { command },
    });
    view.applyEvents([
      assistant("m1", [bash("t1", "ls")]),
      assistant("m2", [bash("t2", "pwd"), bash("t3", "whoami")]),
      assistant("m3", [{ type: "text", text: "Done." }]),
      assistant("m4", [bash("t4", "date")]),
    ]);
    const groups = log().querySelectorAll(".chat-group");
    expect(groups.length).toBe(2);
    const [first, second] = groups;
    expect(first.querySelectorAll(".chat-tool").length).toBe(3);
    expect(first.querySelector(".chat-group-head").textContent).toBe(
      "3 actions",
    );
    expect(first.classList.contains("single")).toBe(false);
    expect(second.classList.contains("single")).toBe(true);
    expect(first.nextElementSibling.textContent.trim()).toBe("Done.");
    first.querySelector(".chat-group-head").click();
    expect(first.classList.contains("open")).toBe(true);
    expect(view.text(100)).toContain("[Bash] pwd");
    expect(view.text(100)).not.toContain("actions");
  });

  describe("following new output", () => {
    // happy-dom has no layout: fake a 500px viewport over content that grows
    // by 100px per batch, with a browser-style clamped scrollTop. Scroll
    // events are dispatched by hand, as the browser does a frame later.
    let height, top, scroller;
    const fire = () => scroller.dispatchEvent(new Event("scroll"));
    const grow = () => {
      height += 100;
      view.applyEvents([{ type: "mandor_bash_output", stdout: "x", code: 0 }]);
    };
    beforeEach(() => {
      scroller = view.scroller;
      height = 2000;
      top = 0;
      Object.defineProperties(scroller, {
        scrollHeight: { get: () => height, configurable: true },
        clientHeight: { get: () => 500, configurable: true },
        scrollTop: {
          get: () => top,
          set: (v) => (top = Math.max(0, Math.min(v, height - 500))),
          configurable: true,
        },
      });
      view.scrollToEnd();
      fire();
    });

    test("streaming keeps the view at the bottom", () => {
      grow();
      fire();
      grow();
      expect(top).toBe(height - 500);
    });

    test("a small wheel scroll up is not undone by the next batch", () => {
      scroller.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
      grow(); // lands before the scroll is applied
      top -= 40;
      grow();
      fire();
      grow();
      expect(view.follow).toBe(false);
      expect(top).toBe(1460);
    });

    test("a scrollbar drag up stops following", () => {
      top -= 300;
      fire();
      grow();
      expect(top).toBe(1200);
    });

    test("scrolling back down to near the bottom resumes following", () => {
      top -= 300;
      fire();
      grow();
      top = height - 500;
      grow(); // the log grew before the scroll event arrived
      fire();
      grow();
      expect(view.follow).toBe(true);
      expect(top).toBe(height - 500);
    });

    test("scrolling down a little after much output does not resume", () => {
      top -= 300;
      fire();
      for (let i = 0; i < 10; i++) grow();
      top += 200;
      fire();
      grow();
      expect(view.follow).toBe(false);
      expect(top).toBe(1400);
    });

    test("scrolling down a little with no new output does not resume", () => {
      top -= 300;
      fire();
      top += 100;
      fire();
      grow();
      expect(view.follow).toBe(false);
      expect(top).toBe(1300);
    });

    test("a shrinking log keeps its end in view only while following", () => {
      height += 200;
      view.keepEnd(); // e.g. the composer grew
      expect(top).toBe(height - 500);
      top -= 300;
      fire();
      const kept = top;
      view.keepEnd();
      expect(top).toBe(kept);
    });

    test("the scroll-to-bottom button shows only away from the bottom", () => {
      expect(view.toBottom.hidden).toBe(true);
      top -= 300;
      fire();
      expect(view.toBottom.hidden).toBe(false);
      grow();
      expect(view.toBottom.hidden).toBe(false);
      view.toBottom.click();
      expect(top).toBe(height - 500);
      expect(view.follow).toBe(true);
      fire();
      expect(view.toBottom.hidden).toBe(true);
      grow();
      expect(top).toBe(height - 500);
    });

    test("content shrinking at the bottom keeps following", () => {
      height -= 50;
      top = top; // the browser clamps
      fire();
      grow();
      expect(top).toBe(height - 500);
    });

    test("sending a message jumps back to the bottom", () => {
      top -= 300;
      fire();
      view.applyEvents([{ type: "mandor_user", text: "next" }]);
      expect(top).toBe(height - 500);
    });
  });

  describe("find in conversation", () => {
    let results;
    beforeEach(() => {
      results = [];
      view.search.onDidChangeResults((r) => results.push(r));
      view.log.innerHTML = `
        <div class="chat-msg">Alpha beta ALPHA (a.b)</div>
        <button>alpha</button>
        <div class="chat-group single"><div class="chat-group-body">
          <details class="chat-tool"><summary>Bash</summary>
            <pre>alpha inside a tool</pre></details>
          <div>last</div></div></div>`;
    });
    const last = () => results.at(-1);

    test("counts case-insensitive matches outside buttons and cycles", () => {
      view.search.findNext("alpha");
      expect(last()).toEqual({ resultIndex: 0, resultCount: 3 });
      view.search.findNext("alpha");
      view.search.findNext("alpha");
      expect(last().resultIndex).toBe(2);
      view.search.findNext("alpha");
      expect(last().resultIndex).toBe(0);
      view.search.findPrevious("alpha");
      expect(last().resultIndex).toBe(2);
    });

    test("treats the query as plain text", () => {
      view.search.findNext("(a.b)");
      expect(last().resultCount).toBe(1);
      view.search.findNext("a.c");
      expect(last()).toEqual({ resultIndex: -1, resultCount: 0 });
    });

    test("opens the collapsed tool and group holding the current match", () => {
      const details = view.log.querySelector("details");
      const group = view.log.querySelector(".chat-group");
      view.search.findNext("inside");
      expect(details.open).toBe(true);
      expect(group.classList.contains("open")).toBe(true);
    });

    test("highlights only the matches around the current one", () => {
      const realHighlight = globalThis.Highlight;
      const realCSS = Object.getOwnPropertyDescriptor(globalThis, "CSS");
      const set = new Map();
      globalThis.Highlight = class {
        constructor(...ranges) {
          this.ranges = ranges;
        }
      };
      Object.defineProperty(globalThis, "CSS", {
        value: { highlights: { set: (k, v) => set.set(k, v) } },
        configurable: true,
      });
      try {
        view.log.innerHTML = `<div class="chat-msg">${"x ".repeat(1000)}</div>`;
        view.search.findNext("x");
        expect(last().resultCount).toBe(1000);
        expect(set.get("chat-find").ranges.length).toBe(200);
        expect(set.get("chat-find-current").ranges.length).toBe(1);
        view.search.findPrevious("x");
        expect(last().resultIndex).toBe(999);
        const shown = set.get("chat-find").ranges;
        const current = set.get("chat-find-current").ranges[0];
        expect(shown.length).toBe(200);
        expect(shown).toContain(current);
        expect(shown[0].startOffset).toBe(800 * 2);
      } finally {
        globalThis.Highlight = realHighlight;
        Object.defineProperty(globalThis, "CSS", realCSS);
      }
    });

    test("a changed query starts over; clearing resets", () => {
      view.search.findNext("alpha");
      view.search.findNext("alpha");
      view.search.findNext("alph");
      expect(last().resultIndex).toBe(0);
      view.search.clearDecorations();
      view.search.findNext("alph");
      expect(last().resultIndex).toBe(0);
    });
  });

  test("links open through the hook, not in the webview", () => {
    view.applyEvents([
      assistant("m", [{ type: "text", text: "[x](https://e.com/a)" }]),
    ]);
    log().querySelector("a").click();
    expect(calls).toEqual([["open", "https://e.com/a"]]);
  });

  const menuValues = (picker) =>
    [...picker.menu.children].map((b) => b.dataset.value);

  test("an unlisted permission mode is added once", () => {
    view.setMode("bypassPermissions");
    view.setMode("bypassPermissions");
    const values = menuValues(view.modePicker);
    expect(values.filter((v) => v === "bypassPermissions").length).toBe(1);
    expect(view.modePicker.label.textContent).toBe("bypassPermissions");
  });

  test("auto is a listed permission mode", () => {
    const n = menuValues(view.modePicker).length;
    view.setMode("auto");
    expect(menuValues(view.modePicker).length).toBe(n);
    expect(view.modePicker.label.textContent).toBe("Auto");
  });

  test("picking a permission mode sends set_permission_mode", () => {
    view.modePicker.button.click();
    expect(view.modePicker.menu.hidden).toBe(false);
    view.modePicker.menu.querySelector('[data-value="plan"]').click();
    expect(view.modePicker.menu.hidden).toBe(true);
    expect(view.modePicker.label.textContent).toBe("Plan");
    expect(calls).toEqual([
      ["control", { subtype: "set_permission_mode", mode: "plan" }],
    ]);
  });

  const MODELS = [
    {
      value: "default",
      displayName: "Default (recommended)",
      description: "Opus 5.5",
      resolvedModel: "claude-opus-5-5",
    },
    {
      value: "opus",
      displayName: "Opus 5.5",
      resolvedModel: "claude-opus-5-5",
    },
    {
      value: "sonnet",
      displayName: "Sonnet 5.5",
      resolvedModel: "claude-sonnet-5-5",
    },
    {
      value: "haiku",
      displayName: "Haiku 5.5",
      resolvedModel: "claude-haiku-5-5",
      supportsEffort: false,
    },
  ];
  const GET_SETTINGS = ["control", { subtype: "get_settings" }];
  const GET_CONTEXT = ["control", { subtype: "get_context_usage" }];
  const GET_MCP = ["control", { subtype: "mcp_status" }];
  const settings = (effort) => ({
    type: "control_response",
    response: {
      subtype: "success",
      request_id: "mandor_x",
      response: { effective: {}, applied: { model: "opus", effort } },
    },
  });

  test("the model menu comes from init and picking sends set_model", () => {
    view.setInit({ models: MODELS });
    expect(menuValues(view.modelPicker)).toEqual([
      "default",
      "opus",
      "sonnet",
      "haiku",
    ]);
    expect(view.modelPicker.label.textContent).toBe("Opus 5.5");
    view.modelPicker.button.click();
    view.modelPicker.menu.querySelector('[data-value="sonnet"]').click();
    expect(calls).toEqual([
      GET_SETTINGS,
      GET_CONTEXT,
      GET_MCP,
      ["control", { subtype: "set_model", model: "sonnet" }],
      GET_SETTINGS,
    ]);
    expect(view.modelPicker.label.textContent).toBe("Sonnet 5.5");
  });

  test("a resolved model id maps to its alias, keeping a matching pick", () => {
    view.setInit({ models: MODELS });
    view.applyEvents([
      { type: "system", subtype: "init", model: "claude-opus-5-5" },
    ]);
    expect(view.modelPicker.value).toBe("default");
    view.applyEvents([
      {
        type: "control_response",
        response: {
          subtype: "success",
          request_id: "x",
          response: { model: "claude-sonnet-5-5" },
        },
      },
    ]);
    expect(view.modelPicker.value).toBe("sonnet");
    view.showModel("claude-opus-5-5");
    expect(view.modelPicker.value).toBe("opus");
    view.showModel("claude-unknown-1");
    expect(view.modelPicker.label.textContent).toBe("claude-unknown-1");
  });

  test("the model passed at open is shown until init names it", () => {
    const el = document.createElement("div");
    const v = new ChatView(el, { model: "sonnet", hooks: {} });
    expect(v.modelPicker.label.textContent).toBe("sonnet");
    v.setInit({ models: MODELS });
    expect(v.modelPicker.label.textContent).toBe("Sonnet 5.5");
    expect(menuValues(v.modelPicker)).toEqual([
      "default",
      "opus",
      "sonnet",
      "haiku",
    ]);
  });

  test("the effort picker stays hidden until settings report the effort", () => {
    view.setInit({ models: MODELS });
    expect(calls).toEqual([GET_SETTINGS, GET_CONTEXT, GET_MCP]);
    expect(view.effortPicker.el.hidden).toBe(true);
    view.applyEvents([settings("high")]);
    expect(view.effortPicker.el.hidden).toBe(false);
    expect(view.effortPicker.label.textContent).toBe("High");
    expect(menuValues(view.effortPicker)).toEqual([
      "low",
      "medium",
      "high",
      "xhigh",
      "max",
    ]);
    expect(log().children.length).toBe(0);
  });

  test("picking an effort applies it as a flag setting", () => {
    view.setInit({ models: MODELS });
    view.applyEvents([settings("medium")]);
    calls.length = 0;
    view.effortPicker.button.click();
    view.effortPicker.menu.querySelector('[data-value="xhigh"]').click();
    expect(view.effortPicker.label.textContent).toBe("Extra high");
    expect(calls).toEqual([
      [
        "control",
        { subtype: "apply_flag_settings", settings: { effortLevel: "xhigh" } },
      ],
    ]);
  });

  test("effort levels follow the model and hide when it has none", () => {
    const models = MODELS.map((m) =>
      m.value === "sonnet"
        ? { ...m, supportsEffort: true, supportedEffortLevels: ["low", "high"] }
        : m,
    );
    view.setInit({ models });
    view.applyEvents([settings("high")]);
    view.modelPicker.pick("sonnet");
    expect(menuValues(view.effortPicker)).toEqual(["low", "high"]);
    view.modelPicker.pick("haiku");
    expect(view.effortPicker.el.hidden).toBe(true);
    view.modelPicker.pick("opus");
    expect(view.effortPicker.el.hidden).toBe(false);
  });

  test("the default model is named after what it resolves to", () => {
    const el = document.createElement("div");
    const v = new ChatView(el, { hooks: {} });
    expect(v.modelPicker.el.hidden).toBe(true);
    v.setInit({ models: MODELS });
    expect(v.modelPicker.el.hidden).toBe(false);
    expect(v.modelPicker.label.textContent).toBe("Opus 5.5");
    const menu = [...v.modelPicker.menu.children].map((b) => b.textContent);
    expect(menu[0]).toContain("Default (recommended)");
  });

  test("context and rate limits show below the composer", () => {
    expect(view.usageEl.hidden).toBe(true);
    const resets = new Date(2026, 10, 30, 22, 30).getTime() / 1000;
    view.applyEvents([
      {
        type: "rate_limit_event",
        rate_limit_info: {
          unifiedWindows: {
            five_hour: { utilization: 0.28, resetsAt: resets },
            seven_day: { utilization: 0.5 },
          },
        },
      },
      {
        type: "control_response",
        response: {
          subtype: "success",
          request_id: "mandor_x",
          response: { contextUsage: { percentage: 16 } },
        },
      },
    ]);
    expect(view.usageEl.hidden).toBe(false);
    const text = view.usageEl.textContent;
    expect(text).toStartWith("ctx 16% · 5h 28% → ");
    expect(text).toContain("22:30");
    expect(text).toEndWith(" · 7d 50%");
    expect(log().children.length).toBe(0);
  });

  test("a finished turn asks for context usage, a replayed one doesn't", () => {
    view.applyEvents([{ type: "result", subtype: "success" }]);
    expect(calls).toEqual([GET_CONTEXT]);
    calls.length = 0;
    view.applySnapshot({ events: [{ type: "result", subtype: "success" }] });
    expect(calls).toEqual([]);
  });

  const mcpStatus = (servers, request_id = "mandor_s") => ({
    type: "control_response",
    response: {
      subtype: "success",
      request_id,
      response: { mcpServers: servers },
    },
  });
  const SERVERS = [
    { name: "zeta", status: "connected", scope: "user", toolCount: 1 },
    { name: "alpha", status: "connected", scope: "project", toolCount: 3 },
    { name: "claude.ai Mail", status: "needs-auth", scope: "claudeai" },
    { name: "local", status: "needs-auth", scope: "local" },
    { name: "off", status: "disabled", scope: "user" },
    { name: "broken", status: "failed", scope: "user", error: "spawn ENOENT" },
  ];
  const mcpRows = () =>
    [...view.mcpListEl.querySelectorAll(".chat-mcp-row")].map((li) => [
      li.querySelector(".chat-mcp-name").textContent,
      li.querySelector(".chat-mcp-detail")?.textContent ?? "",
      [...li.querySelectorAll("button")].map((b) => b.textContent),
    ]);
  const mcpSections = () =>
    [...view.mcpListEl.querySelectorAll(".chat-mcp-section")].map(
      (el) => el.textContent,
    );

  test("the MCP button stays hidden until a status arrives", () => {
    expect(view.mcpEl.hidden).toBe(true);
    view.applyEvents([mcpStatus([])]);
    expect(view.mcpEl.hidden).toBe(true);
  });

  test("an mcp_status response fills the button and the sections", () => {
    view.applyEvents([mcpStatus(SERVERS)]);
    expect(view.mcpEl.hidden).toBe(false);
    expect(view.mcpEl.textContent).toBe("MCP 2/6");
    expect(view.mcpEl.classList.contains("failed")).toBe(true);
    expect(view.mcpSummaryEl.textContent).toBe(
      "1 failed · 2 connected · 2 need login · 1 disabled",
    );
    expect(mcpSections()).toEqual([
      "Failed1",
      "Connected2",
      "Needs login2",
      "Disabled1",
    ]);
    expect(view.mcpListEl.textContent).toContain(
      "sign-in page in your browser",
    );
    expect(mcpRows()).toEqual([
      ["broken", "spawn ENOENT", ["Reconnect", "Disable"]],
      ["alpha", "3 tools", ["Disable"]],
      ["zeta", "1 tool", ["Disable"]],
      ["claude.ai Mail", "", ["Reconnect", "Log in", "Disable"]],
      ["local", "", ["Reconnect", "Log in", "Disable"]],
      ["off", "", ["Enable"]],
    ]);
    expect(log().children.length).toBe(0);
  });

  test("an unknown status still gets a section", () => {
    view.applyEvents([mcpStatus([{ name: "x", status: "weird" }])]);
    expect(mcpSections()).toEqual(["weird1"]);
  });

  test("the filter narrows the list by name", () => {
    view.applyEvents([mcpStatus(SERVERS)]);
    view.mcpEl.click();
    view.mcpFilterEl.value = "AL";
    view.mcpFilterEl.dispatchEvent(new Event("input"));
    expect(mcpRows().map((r) => r[0])).toEqual(["alpha", "local"]);
    view.mcpFilterEl.value = "nope";
    view.mcpFilterEl.dispatchEvent(new Event("input"));
    expect(view.mcpListEl.textContent).toBe("No servers match.");
  });

  test("the modal opens with a fresh status and closes on ×, backdrop or Esc", () => {
    view.applyEvents([mcpStatus(SERVERS)]);
    const open = () => view.mcpEl.click();
    open();
    expect(view.mcpModal.hidden).toBe(false);
    expect(calls).toEqual([GET_MCP]);
    view.mcpModal.querySelector(".modal-close").click();
    expect(view.mcpModal.hidden).toBe(true);
    open();
    view.mcpModal.querySelector(".modal-backdrop").click();
    expect(view.mcpModal.hidden).toBe(true);
    open();
    const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true });
    document.body.dispatchEvent(esc);
    expect(view.mcpModal.hidden).toBe(true);
    expect(calls).toEqual([GET_MCP, GET_MCP, GET_MCP]);
    calls.length = 0;
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    expect(calls).toEqual([]);
  });

  test("typing /mcp opens the modal instead of sending", async () => {
    view.input.value = "/mcp";
    await view.submit();
    expect(view.input.value).toBe("");
    expect(view.mcpModal.hidden).toBe(false);
    expect(calls).toEqual([GET_MCP]);
    expect(view.mcpListEl.textContent).toBe("Loading…");
    view.applyEvents([mcpStatus([])]);
    expect(view.mcpModal.hidden).toBe(false);
    expect(view.mcpListEl.textContent).toBe(
      "No MCP servers are configured for this folder.",
    );
  });

  test("a replayed status shows, but replay asks for nothing", () => {
    view.applySnapshot({ events: [mcpStatus(SERVERS)] });
    expect(view.mcpEl.textContent).toBe("MCP 2/6");
    expect(calls).toEqual([]);
  });

  test("an action sends its request, then refreshes once it's answered", async () => {
    view.hooks.control = async (r) => {
      calls.push(["control", r]);
      return `mandor_${calls.length}`;
    };
    view.applyEvents([mcpStatus(SERVERS)]);
    const click = (name, label) =>
      [...view.mcpListEl.querySelectorAll("button")]
        .find((b) => b.dataset.server === name && b.textContent === label)
        .click();
    click("broken", "Reconnect");
    await Promise.resolve();
    expect(calls).toEqual([
      ["control", { subtype: "mcp_reconnect", serverName: "broken" }],
    ]);
    expect(mcpRows()[0][2]).toEqual([]);
    expect(view.mcpListEl.querySelector(".chat-mcp-row").textContent).toContain(
      "Working…",
    );
    view.applyEvents([
      {
        type: "control_response",
        response: { subtype: "success", request_id: "mandor_1" },
      },
    ]);
    expect(calls.at(-1)).toEqual(GET_MCP);
    expect(mcpRows()[0][2]).toEqual(["Reconnect", "Disable"]);
    click("off", "Enable");
    click("alpha", "Disable");
    await Promise.resolve();
    expect(calls.slice(-2)).toEqual([
      ["control", { subtype: "mcp_toggle", serverName: "off", enabled: true }],
      [
        "control",
        { subtype: "mcp_toggle", serverName: "alpha", enabled: false },
      ],
    ]);
  });

  test("Reload connectors sends reload_connectors, then refreshes", async () => {
    view.hooks.control = async (r) => {
      calls.push(["control", r]);
      return `mandor_${calls.length}`;
    };
    view.applyEvents([mcpStatus(SERVERS)]);
    view.toggleMcp(true);
    calls.length = 0;
    view.mcpReloadEl.click();
    await Promise.resolve();
    expect(calls).toEqual([["control", { subtype: "reload_connectors" }]]);
    expect(view.mcpReloadEl.disabled).toBe(true);
    expect(view.mcpReloadEl.textContent).toBe("Reloading…");
    expect(mcpRows()[0][2]).toEqual(["Reconnect", "Disable"]);
    view.applyEvents([
      {
        type: "control_response",
        response: { subtype: "success", request_id: "mandor_1" },
      },
    ]);
    expect(calls.at(-1)).toEqual(GET_MCP);
    expect(view.mcpReloadEl.disabled).toBe(false);
    expect(view.mcpReloadEl.textContent).toBe("Reload connectors");
  });

  test("a response that beats its request id still finishes the action", async () => {
    let answer;
    view.hooks.control = (r) => {
      calls.push(["control", r]);
      return new Promise((res) => (answer = res));
    };
    view.applyEvents([mcpStatus(SERVERS)]);
    view.mcpAction("reconnect", "broken");
    view.applyEvents([
      {
        type: "control_response",
        response: {
          subtype: "error",
          request_id: "mandor_r",
          error: "Server not found: broken",
        },
      },
    ]);
    answer("mandor_r");
    await Promise.resolve();
    await Promise.resolve();
    expect(view.mcpOps.size).toBe(0);
    expect(calls.at(-1)).toEqual(GET_MCP);
    expect(log().textContent).toContain("Server not found: broken");
  });

  const answered = (request_id, response, subtype = "success") => ({
    type: "control_response",
    response: { subtype, request_id, response },
  });
  const loginSetup = () => {
    view.hooks.control = async (r) => {
      calls.push(["control", r]);
      return `mandor_${calls.length}`;
    };
    view.hooks.openUrl = (u) => calls.push(["open", u]);
    view.applyEvents([mcpStatus(SERVERS)]);
    return (name, label) =>
      [...view.mcpListEl.querySelectorAll("button")]
        .find((b) => b.dataset.server === name && b.textContent === label)
        .click();
  };
  const AUTH_URL = "https://auth.example/authorize?state=s1";

  test("Log in opens the sign-in page, and connecting finishes it", async () => {
    const click = loginSetup();
    click("local", "Log in");
    await Promise.resolve();
    expect(calls).toEqual([
      ["control", { subtype: "mcp_authenticate", serverName: "local" }],
    ]);
    view.applyEvents([
      answered("mandor_1", { authUrl: AUTH_URL, callbackExpected: true }),
    ]);
    expect(calls.slice(1)).toEqual([["open", AUTH_URL], GET_MCP]);
    const row = () => mcpRows().find((r) => r[0] === "local");
    expect(row()[1]).toContain("paste its address below");
    expect(row()[2]).toEqual(["Open sign-in page", "Cancel", "Submit"]);
    click("local", "Open sign-in page");
    expect(calls.at(-1)).toEqual(["open", AUTH_URL]);
    view.applyEvents([
      mcpStatus(
        SERVERS.map((x) =>
          x.name === "local" ? { ...x, status: "connected" } : x,
        ),
      ),
    ]);
    expect(view.mcpLogins.size).toBe(0);
    expect(log().textContent).toContain("Logged in to local.");
  });

  test("a pasted redirect address is sent as the callback", async () => {
    const click = loginSetup();
    click("local", "Log in");
    await Promise.resolve();
    view.applyEvents([
      answered("mandor_1", { authUrl: AUTH_URL, callbackExpected: true }),
    ]);
    const input = () =>
      view.mcpListEl.querySelector("input[data-callback-for]");
    click("local", "Submit");
    await Promise.resolve();
    expect(
      calls.filter((c) => c[1]?.subtype === "mcp_oauth_callback_url"),
    ).toEqual([]);
    input().value = " http://localhost:5/callback?code=c&state=s1 ";
    input().dispatchEvent(new Event("input", { bubbles: true }));
    view.applyEvents([mcpStatus(SERVERS)]);
    expect(input().value).toBe(" http://localhost:5/callback?code=c&state=s1 ");
    input().dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
    await Promise.resolve();
    const sent = calls.findLast(
      (c) => c[1]?.subtype === "mcp_oauth_callback_url",
    );
    expect(sent[1]).toEqual({
      subtype: "mcp_oauth_callback_url",
      serverName: "local",
      callbackUrl: "http://localhost:5/callback?code=c&state=s1",
    });
    const id = `mandor_${calls.indexOf(sent) + 1}`;
    view.applyEvents([answered(id, undefined, "error")]);
    expect(view.mcpLogins.has("local")).toBe(true);
    click("local", "Submit");
    await Promise.resolve();
    const again = `mandor_${calls.length}`;
    view.applyEvents([answered(again, {})]);
    expect(view.mcpLogins.has("local")).toBe(false);
  });

  test("a claude.ai connector's sign-in points to Reload connectors, and Cancel drops it", async () => {
    const click = loginSetup();
    click("claude.ai Mail", "Log in");
    await Promise.resolve();
    view.applyEvents([
      answered("mandor_1", { authUrl: AUTH_URL, callbackExpected: false }),
    ]);
    const row = () => mcpRows().find((r) => r[0] === "claude.ai Mail");
    expect(row()[1]).toBe("Sign in on claude.ai, then use Reload connectors.");
    expect(row()[2]).toEqual(["Open sign-in page", "Cancel"]);
    click("claude.ai Mail", "Cancel");
    expect(row()[2]).toEqual(["Reconnect", "Log in", "Disable"]);
  });

  test("a turn's init updates statuses and keeps what it leaves out", () => {
    view.applyEvents([mcpStatus(SERVERS)]);
    view.applyEvents([
      {
        type: "system",
        subtype: "init",
        mcp_servers: [
          { name: "broken", status: "connected" },
          { name: "new", status: "pending" },
        ],
      },
    ]);
    expect(view.mcpEl.textContent).toBe("MCP 3/7");
    expect(view.mcpEl.classList.contains("failed")).toBe(false);
    const names = mcpRows().map((r) => r[0]);
    expect(names).toContain("off");
    expect(mcpRows().find((r) => r[0] === "alpha")[1]).toBe("3 tools");
  });

  test("clicking an image preview opens it full size; a click closes it", () => {
    const thumb = "data:image/jpeg;base64,AAAA";
    view.fullImages.set(thumb, "data:image/png;base64,FULL");
    view.applyEvents([{ type: "mandor_user", text: "see", images: [thumb] }]);
    log().querySelector("img.chat-thumb").click();
    const box = view.root.querySelector(".chat-lightbox");
    expect(box.querySelector("img").getAttribute("src")).toBe(
      "data:image/png;base64,FULL",
    );
    box.click();
    expect(view.root.querySelector(".chat-lightbox")).toBe(null);
    view.applyEvents([
      {
        type: "mandor_user",
        text: "old",
        images: ["data:image/jpeg;base64,B"],
      },
    ]);
    log().querySelectorAll("img.chat-thumb")[1].click();
    const img = view.root.querySelector(".chat-lightbox img");
    expect(img.getAttribute("src")).toBe("data:image/jpeg;base64,B");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(view.root.querySelector(".chat-lightbox")).toBe(null);
  });

  test("Escape and an outside click close the menu", () => {
    document.body.append(view.root);
    view.modelPicker.button.click();
    view.modelPicker.el.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    expect(view.modelPicker.menu.hidden).toBe(true);
    view.modelPicker.button.click();
    document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    expect(view.modelPicker.menu.hidden).toBe(true);
    view.root.remove();
  });

  test("the live init response fills commands, mode and asks for usage", () => {
    view.applyEvents([
      {
        type: "control_response",
        response: {
          subtype: "success",
          request_id: "mandor_init",
          response: {
            commands: [{ name: "review", description: "Review" }],
            current_permission_mode: "auto",
          },
        },
      },
    ]);
    expect(log().children.length).toBe(0);
    expect(view.modePicker.value).toBe("auto");
    expect(calls).toEqual([GET_SETTINGS, GET_CONTEXT, GET_MCP]);
    view.input.value = "/re";
    view.input.dispatchEvent(new Event("input"));
    const rows = [...view.suggestEl.children].map((r) => r.dataset.name);
    expect(rows).toEqual(["review"]);
  });

  test("markEnded disables the compose box; reset re-enables it", () => {
    view.markEnded();
    expect(view.input.disabled).toBe(true);
    view.reset();
    expect(view.input.disabled).toBe(false);
    expect(log().children.length).toBe(0);
  });
});

describe("composer focus", () => {
  let el, v;
  beforeEach(() => {
    el = document.createElement("div");
    document.body.append(el);
    v = new ChatView(el, { hooks: {} });
    v.applyEvents([{ type: "mandor_user", text: "hello there" }]);
    document.body.focus();
  });
  const withTouch = (fn) => {
    const real = window.matchMedia;
    window.matchMedia = (q) => ({ matches: q === "(pointer: coarse)" });
    try {
      fn();
    } finally {
      window.matchMedia = real;
    }
  };

  test("on desktop, clicking the chat focuses the composer", () => {
    v.log.querySelector(".chat-msg, div").click();
    expect(document.activeElement).toBe(v.input);
  });

  test("clicking a button or ending a text selection doesn't", () => {
    v.root.querySelector("button").click();
    expect(document.activeElement).not.toBe(v.input);
    const msg = v.log.querySelector(".chat-msg, div");
    getSelection().selectAllChildren(msg);
    msg.click();
    expect(document.activeElement).not.toBe(v.input);
    getSelection().removeAllRanges();
  });

  test("on a touch screen, only a tap on the composer focuses it", () =>
    withTouch(() => {
      v.focus();
      expect(document.activeElement).not.toBe(v.input);
      v.log.querySelector(".chat-msg, div").click();
      expect(document.activeElement).not.toBe(v.input);
      v.addFiles(["/w/a.txt"]);
      expect(document.activeElement).not.toBe(v.input);
    }));

  test("on desktop, focus() focuses the composer", () => {
    v.focus();
    expect(document.activeElement).toBe(v.input);
  });
});
