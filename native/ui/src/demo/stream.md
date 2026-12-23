## What's happening

The server sends a heartbeat every **10 seconds**, but `stream.ts` only reconnects on an `error` event. When the laptop sleeps, the connection dies silently: the browser never sees an error, so the client waits forever.

Two smaller problems make it worse:

- `backoff.ts` resets its delay on every message, so a flapping server is retried at full speed.
- The sidebar ignores `session.updated` events that arrive before the first list loads.

## The fix

Treat silence as failure. If nothing arrives for 25 seconds, close the stream and reconnect:

```ts
const QUIET_MS = 25_000

function watchdog(stream: EventStream, reconnect: () => void) {
  let timer = setTimeout(fire, QUIET_MS)
  function fire() {
    stream.close()
    reconnect()
  }
  return () => {
    clearTimeout(timer)
    timer = setTimeout(fire, QUIET_MS)
  }
}
```
