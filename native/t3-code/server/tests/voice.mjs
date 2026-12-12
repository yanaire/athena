// Real Effect codecs, isolated speech backends, no microphone or real account.
import { createRequire } from "node:module";
import { createServer } from "node:http";
import { randomUUID, createHash } from "node:crypto";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";
const contracts = resolve(process.env.T3_SOURCE || "../..", "packages/contracts");
const require = createRequire(join(contracts, "package.json"));
const S = await import(pathToFileURL(require.resolve("effect/Schema")));
const schemas = {
  ...(await import(pathToFileURL(join(contracts, "src/speech.ts")))),
  ...(await import(pathToFileURL(join(contracts, "src/readAloud.ts")))),
};
const decode = (name, value) => S.decodeUnknownSync(S.toCodecJson(schemas[name]))(value);
const options = {
  speechLanguage: "en",
  speechCustomWords: [{ term: "T3", aliases: ["tee three"] }],
  speechTranslateToEnglish: false,
  speechRemoveFillerWords: true,
  speechSilenceFiltering: true,
};
function payload(audio) {
  const header = Buffer.from(JSON.stringify(options)),
    len = Buffer.alloc(4);
  len.writeUInt32LE(header.length);
  return Buffer.concat([len, header, audio]);
}
function voice(origin, cookie) {
  return async (path, body, expect = 200, schema) => {
    const binary = Buffer.isBuffer(body);
    const headers = {
      origin,
      "content-type": binary ? "application/octet-stream" : "application/json",
    };
    if (cookie) headers.cookie = cookie;
    const r = await fetch(origin + "/api/voice/" + path, {
      method: body === undefined ? "GET" : "POST",
      headers,
      body: binary ? body : JSON.stringify(body),
    });
    const raw = await r.text();
    assert.equal(r.status, expect, path + " " + raw.slice(0, 140));
    if (raw) {
      const result = JSON.parse(raw);
      if (schema) decode(schema, result);
      return result;
    }
  };
}
async function restricted(origin, cookie, scopes) {
  const r = await fetch(origin + "/api/auth/pairing-token", {
    method: "POST",
    headers: { origin, cookie, "content-type": "application/json" },
    body: JSON.stringify({ scopes }),
  });
  const { credential } = await r.json();
  const auth = await fetch(origin + "/api/auth/browser-session", {
    method: "POST",
    headers: { origin, "content-type": "application/json" },
    body: JSON.stringify({ credential }),
  });
  assert.equal(auth.status, 200);
  return voice(origin, auth.headers.get("set-cookie").split(";")[0]);
}
async function real(origin, cookie, cache) {
  const api = voice(origin, cookie);
  const model = "handy-computer/whisper-tiny-gguf";
  const body = payload(await readFile(join(cache, "phrase.raw")));
  const d = await api("models/download", { modelId: model }, 200, "EnvironmentSpeechModelDownload");
  assert.equal(d.cancelled, false);
  await api("models/select", { modelId: model });
  await api("acceleration", { acceleration: "cpu" }, 200, "EnvironmentSpeechStatus");
  await api("models/prepare", {}, 204);
  const s = await api("status", undefined, 200, "EnvironmentSpeechStatus");
  assert.equal(s.modelLoadState, "loaded");
  assert.equal(s.modelId, model);
  const { text } = await api("transcribe", body, 200, "EnvironmentSpeechTranscriptionResult");
  assert.match(text, /quick brown fox/i);
  const { ticket } = await (
    await fetch(origin + "/api/auth/websocket-ticket/media", {
      method: "POST",
      headers: { origin, cookie },
    })
  ).json();
  const ws = new WebSocket(origin.replace("http:", "ws:") + "/ws/voice?wsTicket=" + ticket);
  let ready = false;
  const stream = new Promise((ok, bad) => {
    ws.addEventListener("open", () => ws.send(JSON.stringify({ type: "start", options })));
    ws.addEventListener("error", bad);
    ws.addEventListener("close", () => bad(Error("No transcript before speech stream closed")));
    ws.addEventListener("message", (e) => {
      try {
        const m = decode("SpeechStreamEvent", JSON.parse(e.data));
        if (m.type === "ready") {
          ready = true;
          const pcm = body.subarray(4 + body.readUInt32LE());
          for (let i = 0; i < pcm.length; i += 64000) ws.send(pcm.subarray(i, i + 64000));
          ws.send(JSON.stringify({ type: "finish" }));
        }
        if (m.type === "error") bad(Error(m.message));
        if (m.type === "finished") ok(m.text);
      } catch (err) {
        bad(err);
      }
    });
  });
  assert.equal(await stream, text);
  assert.ok(ready);
  ws.close();
  await api("models/unload", {}, 204);
  await api(
    "synthesis/local/models/download",
    { modelId: "piper-lessac" },
    200,
    "SpeechSynthesisCatalog",
  );
  const input = {
    text: "The quick brown fox jumps over the lazy dog.",
    language: "en",
    model: "piper-lessac",
    voice: "lessac",
    speed: 1,
  };
  const { token } = await api("synthesis/local/stream", input, 200, "SpeechSynthesisStream");
  const url = origin + "/api/voice/synthesis/audio?token=" + encodeURIComponent(token);
  const audio = await fetch(url);
  assert.equal(audio.headers.get("content-type"), "audio/mpeg");
  const bytes = Buffer.from(await audio.arrayBuffer());
  assert.ok(bytes.length > 5000);
  assert.equal(bytes[0], 255);
  const words = await api(
    "synthesis/timings",
    { token, after: 0, levelsAfter: 0 },
    200,
    "SpeechSynthesisTimings",
  );
  assert.equal(words.done, true);
  assert.equal(words.words.length, 9);
  assert.ok(words.levels.some((l) => l.level > 0) && words.durationSeconds > 1);
  const tail = await fetch(url + "&at=1");
  const trimmed = Buffer.from(await tail.arrayBuffer());
  assert.ok(trimmed.length < bytes.length);
  assert.deepEqual(trimmed, bytes.subarray(bytes.length - trimmed.length));
  console.log(
    "OK  Real local Whisper and Piper, multipart recordings, media ticket, word timings, replay and seek",
  );
}
export async function test({ session, stop, env, root, Effect }) {
  const key = "fixture-" + randomUUID(),
    received = [];
  let challenge, error;
  const fake = createServer(async (req, res) => {
    try {
      const chunks = [];
      for await (const c of req) chunks.push(c);
      const raw = Buffer.concat(chunks).toString("latin1"),
        [, provider] = req.url.split("/");
      const send = (value) => {
        res.setHeader("content-type", "application/json");
        res.end(JSON.stringify(value));
      };
      if (req.url.startsWith("/openrouter/api/v1/models?")) {
        return send({
          data: [
            { id: "test/voice", name: "Test", supported_voices: ["test"] },
            { id: "openrouter/auto" },
          ],
        });
      }
      if (req.url === "/openrouter/api/v1/auth/keys") {
        const data = JSON.parse(raw);
        assert.equal(data.code, "local-code");
        assert.equal(data.code_challenge_method, "S256");
        assert.equal(
          createHash("sha256").update(data.code_verifier).digest("base64url"),
          challenge,
        );
        return send({ key });
      }
      const matches =
        provider === "elevenlabs"
          ? req.headers["xi-api-key"] === key
          : req.headers.authorization === "Bearer " + key;
      assert.ok(matches, "Unexpected test provider credential");
      if (req.url === "/xai/v1/tts/voices") return send({ voices: [{ voice_id: "eve" }] });
      if (req.url === "/xai/v1/tts") {
        const { output_format } = JSON.parse(raw);
        assert.equal(output_format.sample_rate, 24000);
        const data = Buffer.alloc(48000);
        for (let n = 0; n < 24000; n++)
          data.writeInt16LE(Math.round(Math.sin(n / 10) * 15000), n * 2);
        res.setHeader("content-type", "audio/pcm");
        return res.end(data);
      }
      if (provider === "openrouter") {
        const data = JSON.parse(raw);
        assert.equal(data.provider.zdr, true);
        assert.equal(
          Buffer.from(data.input_audio.data, "base64").subarray(0, 4).toString(),
          "RIFF",
        );
      } else {
        assert.ok(raw.includes("RIFF") && raw.includes("dictation.wav"));
        assert.ok(
          raw.includes(
            provider === "openai" ? "keywords[]" : provider === "xai" ? "keyterm" : "keyterms",
          ),
        );
      }
      received.push(provider);
      send({ text: "Uh, tee three works." });
    } catch (e) {
      error = e;
      res.statusCode = 500;
      res.end();
    }
  });
  fake.listen(0, "127.0.0.1");
  await once(fake, "listening");
  env.T3_TEST_SPEECH_ORIGIN = "http://127.0.0.1:" + fake.address().port;
  env.T3_VOICE_CACHE = process.env.T3_TEST_VOICE_CACHE || join(root, "no-network");
  try {
    await session(function* ({ origin, cookie, client }) {
      const api = voice(origin, cookie);
      yield* Effect.promise(async () => {
        await voice(origin, null)("status", undefined, 401);
        const viewer = await restricted(origin, cookie, ["orchestration:read"]);
        await viewer("status", undefined, 403);
        await viewer("models/download", { modelId: "ignored" }, 403);
        const operator = await restricted(origin, cookie, [
          "orchestration:read",
          "orchestration:operate",
        ]);
        await operator("cloud/xai/key", { key }, 403);
        const status = await api("status", undefined, 200, "EnvironmentSpeechStatus");
        assert.equal(status.state, "missing-model");
        const { models } = await api(
          "models?benchmarks=1",
          undefined,
          200,
          "EnvironmentSpeechModels",
        );
        assert.ok(models.length > 50);
        const catalog = await api(
          "synthesis/local/models",
          undefined,
          200,
          "SpeechSynthesisCatalog",
        );
        assert.ok(catalog.models.length > 30);
        await api("model-unload-timeout", { timeout: "min_2" }, 200, "EnvironmentSpeechStatus");
        await api("models/download", { modelId: "unknown" }, 400);
        await api("transcribe", Buffer.from("invalid!"), 400);
        assert.equal(
          (
            await api(
              "synthesis/math",
              { language: "ko", formulas: [{ tex: "\\frac{1}{2}+x^2", display: false }] },
              200,
              "SpeechMath",
            )
          ).words[0],
          "2분의 1 더하기 x 제곱",
        );
        assert.deepEqual(
          Object.values(await api("cloud/keys", undefined, 200, "CloudSpeechKeys")),
          [false, false, false, false],
        );
        const recording = payload(Buffer.alloc(3200));
        const missing = await api("cloud/openai/transcribe", recording, 422);
        assert.equal(missing.reason, "missing-key");
        await api(
          "cloud/openrouter/sign-in",
          { callbackUrl: "http://untrusted.invalid/api/voice/cloud/openrouter/callback" },
          400,
        );
        const { authorizationUrl, state } = await api(
          "cloud/openrouter/sign-in",
          { callbackUrl: null },
          200,
          "OpenRouterSignIn",
        );
        challenge = new URL(authorizationUrl).searchParams.get("code_challenge");
        await api("cloud/openrouter/sign-in/code", { state, code: "local-code" }, 204);
        await api("cloud/openrouter/sign-in/code", { state, code: "local-code" }, 422);
        assert.equal((await api("cloud/openrouter/sign-in/status", { state })).status, "signed-in");
        const cloud = await api("cloud/openrouter/models", undefined, 200, "CloudSpeechModels");
        assert.equal(cloud.models.length, 1);
        await api("cloud/openrouter/transcribe?model=openrouter/auto", recording, 422);
        for (const provider of ["openai", "xai", "openrouter", "elevenlabs"]) {
          if (provider !== "openrouter") await api("cloud/" + provider + "/key", { key }, 204);
          const result = await operator(
            "cloud/" + provider + "/transcribe?model=test/voice",
            recording,
            200,
            "EnvironmentSpeechTranscriptionResult",
          );
          assert.equal(result.text, "T3 works.");
        }
        if (error) throw error;
        assert.deepEqual(received, ["openai", "xai", "openrouter", "elevenlabs"]);
        const catalogX = await api(
          "synthesis/xai/models",
          undefined,
          200,
          "SpeechSynthesisCatalog",
        );
        assert.deepEqual(catalogX.models[0].voices, ["eve"]);
        const { token } = await api(
          "synthesis/xai/stream",
          { text: "Hello world", model: "grok-tts", language: "en", voice: "eve", speed: 1 },
          200,
          "SpeechSynthesisStream",
        );
        await operator("synthesis/timings", { token, after: 0 }, 400);
        const res = await fetch(origin + "/api/voice/synthesis/audio?token=" + token);
        assert.ok((await res.arrayBuffer()).byteLength > 4000);
        const done = await api(
          "synthesis/timings",
          { token, after: 1, levelsAfter: 0 },
          200,
          "SpeechSynthesisTimings",
        );
        assert.equal(done.words.length, 1);
        assert.equal(done.done, true);
        assert.equal(
          (await fetch(origin + "/api/voice/synthesis/audio?token=invalid")).status,
          404,
        );
      });
      const settings = yield* client["server.getSettings"]({});
      assert.ok(!JSON.stringify(settings).includes(key));
    });
    await stop();
    assert.ok(!(await readFile(join(root, "state/t3-code.sqlite"))).includes(Buffer.from(key)));
    console.log(
      "OK  T3 voice codecs, scoped keys, OpenRouter sign-in, four dictation APIs and scoped playback",
    );
    // Only optional real-model sessions need a longer outer budget: they
    // include cold model loads, dictation, synthesis, and media playback.
    const offlineTimeout = process.env.T3_TEST_VOICE_CACHE ? "90 seconds" : undefined;
    await session(function* ({ origin, cookie }) {
      yield* Effect.promise(async () => {
        const api = voice(origin, cookie);
        assert.equal((await api("cloud/keys")).xai, true);
        for (const p of ["openai", "xai", "openrouter", "elevenlabs"])
          await api("cloud/" + p + "/key", { key: null }, 204);
        assert.deepEqual(Object.values(await api("cloud/keys")), [false, false, false, false]);
        if (process.env.T3_TEST_VOICE_CACHE) await real(origin, cookie, env.T3_VOICE_CACHE);
      });
    }, offlineTimeout);
    await stop();
    if (process.env.T3_TEST_WEB && process.env.T3_TEST_VOICE_CACHE) {
      await session(function* ({ origin, cookie }) {
        yield* Effect.promise(async () => {
          await (
            await import("./voice-web.mjs")
          ).test({ origin, cookie, cache: env.T3_VOICE_CACHE });
        });
      }, offlineTimeout);
      await stop();
    }
  } finally {
    fake.closeAllConnections();
    fake.close();
    delete env.T3_TEST_SPEECH_ORIGIN;
    delete env.T3_VOICE_CACHE;
    if (error) throw error;
  }
}
