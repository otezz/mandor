// Serves the trial page on this computer and passes everything else on to Mandor, which also
// decides who may load the page:
//   bun native/web/serve.ts <folder> [port] [address of Mandor]
import { resolve, sep } from "node:path";

const [dir, port = "7430", mandor = "http://127.0.0.1:7420"] =
  process.argv.slice(2);
if (!dir) throw new Error("Which folder? The last line of build.sh says it.");
const root = resolve(dir);

type Link = { path: string; headers: Headers; there?: WebSocket };

function passed(req: Request) {
  const headers = new Headers(req.headers);
  headers.delete("accept-encoding");
  headers.delete("host");
  return headers;
}

async function own(path: string) {
  const file = resolve(root, "." + decodeURIComponent(path));
  if (!file.startsWith(root + sep)) return null;
  const found = Bun.file(file);
  return (await found.exists()) ? found : null;
}

const server = Bun.serve<Link>({
  hostname: "127.0.0.1",
  port: Number(port),
  maxRequestBodySize: 512 * 1024 * 1024,
  idleTimeout: 120,
  async fetch(req, server) {
    const { pathname, search } = new URL(req.url);
    const path = pathname + search;
    const headers = passed(req);
    if (pathname === "/ws") {
      return server.upgrade(req, { data: { path, headers } })
        ? undefined
        : new Response("not a WebSocket", { status: 400 });
    }
    const file =
      pathname.startsWith("/app/") && (await own(pathname.slice(4)));
    if (file) return new Response(file);
    const answer = await fetch(mandor + path, {
      method: req.method,
      headers,
      body: req.body,
      redirect: "manual",
    });
    if (pathname !== "/" || answer.status !== 200) return answer;
    // Mandor lets this browser in: our page instead of its own.
    const page = new Response(Bun.file(resolve(root, "index.html")));
    for (const cookie of answer.headers.getSetCookie())
      page.headers.append("set-cookie", cookie);
    page.headers.set("cache-control", "no-store");
    return page;
  },
  websocket: {
    maxPayloadLength: 512 * 1024 * 1024,
    open(here) {
      const { path, headers } = here.data;
      const cookie = headers.get("cookie") ?? "";
      const there = new WebSocket(mandor.replace("http", "ws") + path, {
        headers: { cookie },
      } as never);
      const early: (string | Buffer)[] = [];
      here.data.there = there;
      Object.assign(there, { early });
      there.onopen = () => early.splice(0).forEach((m) => there.send(m));
      there.onmessage = (e) => here.send(e.data);
      there.onclose = () => here.close();
    },
    message(here, text) {
      const there = here.data.there as WebSocket & { early: unknown[] };
      if (there.readyState === WebSocket.OPEN) there.send(text);
      else there.early.push(text);
    },
    close(here) {
      here.data.there?.close();
    },
  },
});
console.log(`http://127.0.0.1:${server.port} shows ${mandor}`);
