// spruce-journal: written by `spruce agent install pi`; `spruce agent uninstall pi` removes it.
// Hands each finished step to `spruce agent hook pi`, which records it when the project uses spruce.
// It never fails or changes what Pi does: an error or a timeout is passed over.
import { spawn } from "node:child_process";

const SPRUCE = "__SPRUCE__";

export default function (pi: any) {
  let queue: Promise<void> = Promise.resolve();
  let turn: number | undefined;
  let last: any; // the last reply of the agent
  let ended = false; // the agent ended, but nothing told yet that the turn did
  const inputs = new Map<string, unknown>();

  const run = (payload: object, timeout: number, cwd: string) =>
    new Promise<void>((done) => {
      try {
        const child = spawn(SPRUCE, ["agent", "hook", "pi"], { cwd, stdio: ["pipe", "ignore", "ignore"], timeout });
        child.on("error", () => done());
        child.on("exit", () => done());
        child.stdin.on("error", () => {});
        child.stdin.end(JSON.stringify(payload));
      } catch {
        done();
      }
    });

  // one after another: the journal has the steps in this order
  const send = (ctx: any, event: string, data: object = {}, seconds = 30) => {
    let payload: any;
    try {
      const sm = ctx.sessionManager;
      payload = { event, session: sm.getSessionId(), file: sm.getSessionFile(), cwd: ctx.cwd, turn, ...data };
    } catch {
      return queue;
    }
    queue = queue.then(() => run(payload, seconds * 1000, payload.cwd));
    return queue;
  };

  const stop = (ctx: any) => {
    if (!ended) return queue;
    ended = false;
    return send(ctx, "stop", { last: last?.timestamp, status: last?.stopReason }, 120);
  };

  pi.on("session_start", async (e: any, ctx: any) => {
    try {
      // a session that goes on: the turn its last prompt began
      const asked = ctx.sessionManager.getEntries().filter((x: any) => x.type === "message" && x.message?.role === "user");
      turn = asked.at(-1)?.message.timestamp;
    } catch {}
    if (e.reason !== "reload") await send(ctx, "session_start", { reason: e.reason ?? "startup", model: ctx.model?.id });
  });

  pi.on("message_end", async (e: any, ctx: any) => {
    const m = e.message;
    if (m?.role === "user") {
      await stop(ctx);
      turn = m.timestamp;
      const { role, content, timestamp } = m;
      await send(ctx, "prompt", { message: { role, content: words(content), timestamp } }, 60);
    } else if (m?.role === "assistant") {
      last = m;
      const { role, content, timestamp, model } = m;
      const said = words(content);
      if (said.length > 0) await send(ctx, "message", { message: { role, content: said, timestamp, model } });
    }
  });

  pi.on("tool_execution_start", (e: any) => {
    inputs.set(e.toolCallId, e.args);
  });

  pi.on("tool_execution_end", async (e: any, ctx: any) => {
    const input = inputs.get(e.toolCallId);
    inputs.delete(e.toolCallId);
    const result = { content: words(e.result?.content) };
    await send(ctx, "tool", { id: e.toolCallId, tool: e.toolName, input, result, isError: e.isError === true });
  });

  pi.on("session_compact", async (e: any, ctx: any) => {
    await send(ctx, "compact", { reason: e.reason });
  });

  pi.on("agent_start", () => {
    ended = false;
  });

  // agent_settled says that no retry or queued message follows; versions before 0.80 do not have it
  pi.on("agent_end", (_: any, ctx: any) => {
    ended = true;
    const timer = setTimeout(() => {
      try {
        if (ctx.isIdle?.() !== false) void stop(ctx);
      } catch {}
    }, 3000);
    (timer as any).unref?.();
  });

  pi.on("agent_settled", async (_: any, ctx: any) => {
    await stop(ctx);
  });

  pi.on("session_shutdown", async (e: any, ctx: any) => {
    await stop(ctx);
    if (e.reason !== "reload") await send(ctx, "session_shutdown", { reason: e.reason ?? "quit" }, 120);
  });
}

/** The text of a message, without images and the agent's reasoning. */
function words(content: any): any[] {
  if (typeof content === "string") return content ? [{ type: "text", text: content }] : [];
  return (Array.isArray(content) ? content : []).filter((c: any) => c?.type === "text" && c.text);
}
