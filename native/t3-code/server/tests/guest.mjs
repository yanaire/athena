import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { randomUUID } from "node:crypto";
import { request } from "node:http";
import { createInterface } from "node:readline";
import { existsSync } from "node:fs";
import assert from "node:assert/strict";
const contracts = resolve(process.env.T3_SOURCE || "../..", "packages/contracts");
const require = createRequire(join(contracts, "package.json"));
const Schema = await import(pathToFileURL(require.resolve("effect/Schema")));
const { GuestStreamEvent } = await import(pathToFileURL(join(contracts, "src/guestStream.ts")));
const { boundedSnapshotProjection } = await import(
  pathToFileURL(join(contracts, "../shared/src/orchestrationV2BoundedSnapshot.ts"))
);
const readEvent = Schema.decodeUnknownSync(Schema.toCodecJson(GuestStreamEvent));

async function events(origin, url, cookie) {
  const stream = await new Promise((ok, bad) => {
    const req = request(new URL(url, origin), { headers: { host: "session.invalid", cookie } }, ok);
    req.on("error", bad);
    req.end();
  });
  assert.equal(stream.statusCode, 200);
  const lines = createInterface({ input: stream })[Symbol.asyncIterator]();
  const read = async (kind) => {
    while (true) {
      const { done, value } = await lines.next();
      if (done) throw Error("No event " + kind);
      if (!value.startsWith("data:")) continue;
      const item = readEvent(JSON.parse(value.slice(5)));
      if (item.type === kind) return item;
    }
  };
  return { read, close: () => stream.destroy() };
}

export function* test({
  client,
  launch,
  dispatch,
  send,
  wait,
  Effect,
  projectId,
  external,
  origin,
  root,
}) {
  const id = randomUUID();
  const settings = (guestSharingEnabled) =>
    client["server.updateSettings"]({ patch: { guestSharingEnabled } });
  const create = () => client["guestShare.create"]({ threadId: id });
  const propose = (shareId, cookie, text = "hello", files = []) =>
    postForm(shareId, cookie, text, files);
  const postForm = async (shareId, cookie, text, files) => {
    const body = new FormData();
    body.set("shareId", shareId);
    body.set("text", text);
    for (const [name, data, type] of files) {
      body.append("file", new Blob([data], { type }), name);
    }
    const req = new Request(origin, { method: "POST", body });
    return external(
      origin,
      "/api/guest/messages?share=" + shareId,
      { cookie, "content-type": req.headers.get("content-type") },
      Buffer.from(await req.arrayBuffer()),
    );
  };
  const joinAs = (credential, name = "운영 팀") =>
    external(
      origin,
      "/api/guest/redeem",
      { "content-type": "application/json" },
      JSON.stringify({ credential, name }),
    );
  yield* settings(false);
  assert.equal((yield* Effect.result(create())).failure.reason, "disabled");
  yield* settings(true);
  assert.equal((yield* Effect.result(create())).failure.reason, "thread_unavailable");
  yield* client["orchestration.launchThread"](launch(projectId, id, "guest demo"));
  yield* wait(id, (p) => p.runs[0]?.status === "completed");
  const { url, share } = yield* create();
  assert.equal(new URL(url).hostname, "session.invalid");
  const credential = new URL(url).hash.slice(1);
  assert.equal(credential.split(".")[0], share.id);
  assert.ok(!JSON.stringify(share).includes(credential));
  assert.equal((yield* Effect.promise(() => joinAs(credential, "Name\u202euser"))).status, 400);
  assert.equal((yield* Effect.promise(() => joinAs(credential + "0"))).status, 403);
  const attempts = yield* Effect.promise(() =>
    Promise.all([joinAs(credential), joinAs(credential)]),
  );
  assert.deepEqual(attempts.map((r) => r.status).sort(), [204, 409]);
  const raw = attempts.find((r) => r.status === 204).headers["set-cookie"][0];
  assert.match(raw, /HttpOnly/);
  assert.match(raw, /SameSite=Strict/);
  assert.match(raw, /Secure/);
  const cookie = raw.split(";")[0];
  const get = (op, extra = "", auth = cookie) =>
    external(origin, "/api/guest/" + op + "?share=" + share.id + extra, { cookie: auth });
  assert.equal((yield* Effect.promise(() => get("session"))).status, 204);
  assert.equal((yield* Effect.promise(() => get("session", "", ""))).status, 403);
  assert.equal((yield* Effect.promise(() => get("session", "", cookie + "A"))).status, 403);
  assert.equal(
    (yield* Effect.promise(() =>
      fetch(origin + "/api/guest/session?share=" + share.id, { headers: { cookie } }),
    )).status,
    403,
  );
  assert.equal(
    (yield* Effect.promise(() => external(origin, "/api/projects", { cookie }))).status,
    401,
  );
  const stream = yield* Effect.promise(() =>
    events(origin, "/api/guest/stream?share=" + share.id, cookie),
  );
  try {
    const view = yield* Effect.promise(() => stream.read("view"));
    assert.equal(view.view.guestName, "운영 팀");
    const data = (yield* Effect.promise(() => stream.read("thread"))).item;
    assert.equal(data.kind, "snapshot");
    assert.equal(data.projection.thread.id, id);
    assert.equal(data.turnItemsOmitLocalVisible, undefined);
    assert.ok(data.projection.turnItems.length > 0);
    const packed = yield* Effect.promise(() =>
      events(origin, "/api/guest/stream?share=" + share.id + "&compactTurnItems=1", cookie),
    );
    try {
      const snapshot = (yield* Effect.promise(() => packed.read("thread"))).item;
      assert.equal(snapshot.kind, "snapshot");
      assert.equal(snapshot.turnItemsOmitLocalVisible, true);
      assert.equal(snapshot.projection.turnItems.length, 0);
      assert.deepEqual(boundedSnapshotProjection(snapshot).turnItems, data.projection.turnItems);
    } finally {
      packed.close();
    }
    const row = data.projection.visibleTurnItems[0];
    assert.equal(
      JSON.parse((yield* Effect.promise(() => get("item", "&item=" + row.item.id))).body).item.id,
      row.item.id,
    );
    assert.equal(
      (yield* Effect.promise(() =>
        get("media", "&path=" + encodeURIComponent(join(root, "state", "t3-code.sqlite"))),
      )).status,
      403,
    );
    assert.equal((yield* Effect.promise(() => get("item", "&item=unavailable"))).status, 403);
    assert.equal((yield* Effect.promise(() => get("render", "&item=" + row.item.id))).status, 403);
    assert.equal(
      (yield* Effect.promise(() => get("command-output", "&item=" + row.item.id))).status,
      403,
    );
    console.log(
      "OK  Guest identity, simultaneous one-time redemption, host and share isolation, Effect stream schema",
    );
    const file = ["notes.txt", "My note", "text/plain"];
    const offer = (text, files = []) =>
      Effect.promise(() => propose(share.id, cookie, text, files));
    assert.equal((yield* offer(" ", [])).status, 400);
    assert.equal((yield* offer("x".repeat(4001))).status, 400);
    assert.equal((yield* offer("test", [["art.svg", "<svg />", "image/svg+xml"]])).status, 400);
    assert.equal((yield* offer("test", [["art.gif", "plain", "image/gif"]])).status, 400);
    assert.equal((yield* offer("test", Array(5).fill(file))).status, 400);
    assert.equal((yield* offer("", [file])).status, 204);
    assert.equal((yield* offer("review it")).status, 204);
    assert.equal((yield* offer("ignore this")).status, 204);
    assert.equal((yield* offer("too many")).status, 409);
    assert.equal((yield* Effect.result(create())).failure.reason, "thread_unavailable");
    const state = yield* wait(id, (p) => p.thread.guestShare.messages.length === 3);
    assert.equal(state.runs.length, 1);
    const [m1, m2, m3] = state.thread.guestShare.messages;
    const fileId = m1.attachments[0].id;
    const filePath = join(root, "state", "attachments", fileId);
    const loaded = yield* Effect.promise(() => get("attachment", "&id=" + fileId));
    assert.equal(loaded.body.toString(), "My note");
    assert.match(loaded.headers["content-disposition"], /attachment/);
    assert.ok(existsSync(filePath));
    yield* send(id, { type: "thread.guest-message.dismiss", guestMessageId: m1.id });
    assert.equal((yield* Effect.promise(() => get("attachment", "&id=" + fileId))).status, 403);
    yield* Effect.promise(async () => {
      for (let k = 0; k < 75 && existsSync(filePath); k++)
        await new Promise((r) => setTimeout(r, 20));
    });
    assert.equal(existsSync(filePath), false);
    const approve = (guestMessageId) =>
      send(id, { ...dispatch("do not send this body"), guestMessageId });
    yield* approve(m2.id);
    assert.equal((yield* Effect.result(approve(m2.id)))._tag, "Failure");
    const after = yield* wait(
      id,
      (p) => p.runs.at(-1).status === "completed" && p.runs.length === 2,
    );
    const user = after.messages.find((m) => m.context?.guest);
    assert.equal(user.context.guest.guestMessageId, m2.id);
    assert.equal(user.context.guest.shareId, share.id);
    assert.equal(user.text, "Message from guest 운영 팀, sent by the owner:\n\nreview it");
    assert.equal(after.thread.guestShare.messages[1].status, "sent");
    const queued = dispatch("queued");
    queued.dispatchMode = { type: "defer_start" };
    yield* send(id, { ...queued, guestMessageId: m3.id });
    const q = yield* wait(id, (p) => p.runs.length === 3);
    yield* send(id, { type: "queued-run.cancel", runId: q.runs[2].id });
    yield* wait(id, (p) => p.thread.guestShare.messages.at(-1).status === "dismissed");
    console.log(
      "OK  Guest limits, file access and cleanup, no execution before owner consent, send once and queue cancellation",
    );
    const next = yield* create();
    assert.notEqual(next.share.id, share.id);
    assert.equal((yield* Effect.promise(() => get("session"))).status, 403);
    assert.equal((yield* Effect.promise(() => joinAs(credential))).status, 403);
    yield* Effect.promise(() => stream.read("ended"));
    const token = new URL(next.url).hash.slice(1);
    const joined = yield* Effect.promise(() => joinAs(token));
    const other = joined.headers["set-cookie"][0].split(";")[0];
    const check = () =>
      external(origin, "/api/guest/session?share=" + next.share.id, { cookie: other });
    yield* settings(false);
    assert.equal((yield* Effect.promise(check)).status, 403);
    yield* settings(true);
    yield* send(id, { type: "thread.guest-share.close" });
    assert.equal((yield* Effect.promise(check)).status, 403);
    const last = yield* create();
    yield* send(id, { type: "thread.archive" });
    yield* send(id, { type: "thread.unarchive" });
    assert.equal(
      (yield* Effect.promise(() => joinAs(new URL(last.url).hash.slice(1)))).status,
      403,
    );
    if (process.env.T3_TEST_WEB) {
      const invite = yield* create();
      const ui = yield* Effect.promise(async () =>
        (await import("./web-fixture.mjs")).testGuest({ origin, invite, root }),
      );
      try {
        const submitted = yield* wait(id, (p) => p.thread.guestShare?.messages?.length === 1);
        assert.equal(submitted.thread.guestShare.guestName, "가람");
        assert.equal(submitted.thread.guestShare.messages[0].attachments[0].name, "meeting.txt");
        yield* send(id, { type: "thread.guest-share.close" });
        yield* Effect.promise(() => ui.verifyClosed());
      } finally {
        yield* Effect.promise(() => ui.close());
      }
      console.log(
        "OK  Rust/Wasm guest join, secure cookie reload, live text and file proposals, mobile layout and owner close",
      );
    }
    yield* settings(false);
    console.log(
      "OK  Guest replacement and end stream, disabled sharing, owner closure and archive revocation",
    );
  } finally {
    stream.close();
  }
}
