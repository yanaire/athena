import assert from "node:assert/strict";
import { openPage } from "./web-fixture.mjs";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

// Feed the real browser audio graph from an in-memory Piper fixture. No
// permissions, operating system audio inputs or platform devices are needed.
async function microphone(page, cache) {
  const pcm = await readFile(join(cache, "phrase.raw"));
  await page.addInitScript((base64) => {
    const f32 = new Float32Array(Uint8Array.from(atob(base64), (x) => x.charCodeAt(0)).buffer);
    Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
      value: async (request) => {
        if (!request.audio || request.video) throw new Error("unexpected capture");
        const context = new AudioContext({ sampleRate: 16000 });
        await context.resume();
        const buffer = context.createBuffer(1, f32.length, 16000);
        buffer.copyToChannel(f32, 0);
        const node = context.createBufferSource();
        node.buffer = buffer;
        const dest = context.createMediaStreamDestination();
        node.connect(dest);
        const track = dest.stream.getAudioTracks()[0];
        const stop = track.stop.bind(track);
        Object.defineProperty(track, "stop", {
          value: () => {
            stop();
            node.stop();
            context.close();
          },
        });
        (window.captured ??= []).push(track);
        node.start(context.currentTime + 0.2);
        return dest.stream;
      },
    });
  }, pcm.toString("base64"));
}
// The stream POST returns a ticket, not audio. The host can still be
// loading a local engine or encoding MP3. Observe the actual completion
// and keep the original 6.8 s limit for browser playback after that.
export async function playMessage(page, button, origin) {
  const started = performance.now();
  const trace = {};
  const mark = (step) => (trace[step] ??= Math.round(performance.now() - started));
  // The reader removes its player on end/error. Latch events on the
  // clicked message before the click, including very short replies.
  const probe = await button.evaluateHandle((node) => {
    const row = node.closest(".assistant.message");
    const controller = new AbortController();
    const state = { status: "waiting", close: () => controller.abort() };
    const observe = (event) => {
      const target = event.target;
      if (!(target instanceof HTMLAudioElement) || !event.composedPath().includes(row)) return;
      const url = new URL(target.currentSrc || target.src, document.baseURI);
      if (url.origin !== location.origin || url.pathname !== "/api/voice/synthesis/audio") return;
      if (event.type === "error") state.status = "media error " + (target.error?.code || 0);
      else if (target.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA) state.status = "playing";
    };
    // Capture before Yew's delegated error handler removes the media src.
    for (const type of ["playing", "error"])
      window.addEventListener(type, observe, { capture: true, signal: controller.signal });
    return state;
  });
  try {
    let duration;
    const [completion] = await Promise.all([
      page.waitForResponse(
        async (response) => {
          const url = new URL(response.url());
          if (url.origin !== origin || !url.pathname.startsWith("/api/voice/synthesis/"))
            return false;
          const path = url.pathname.slice("/api/voice/synthesis/".length);
          if (!["local/stream", "audio", "timings"].includes(path)) return false;
          mark(path + " " + response.status());
          if (!response.ok()) return true;
          if (path !== "timings") return false;
          const result = await response.json().catch(() => null);
          if (!result) throw new Error("Invalid speech timing response");
          if (result.done !== true) return false;
          duration = result.durationSeconds;
          mark("done");
          return true;
        },
        { timeout: 45_000 },
      ),
      button.click(),
    ]);
    assert.ok(completion.ok(), "Speech request failed: HTTP " + completion.status());
    // The host omits durationSeconds for a job that finished in error.
    assert.ok(Number.isFinite(duration) && duration > 0, "Speech produced no audio");
    await page.waitForFunction((state) => state.status !== "waiting", probe, { timeout: 6800 });
    assert.equal(await probe.evaluate((state) => state.status), "playing");
  } catch (error) {
    // Only fixed route names, status codes and milliseconds. No URLs,
    // pairing credentials, speech text, or response bodies in diagnostics.
    console.error("Voice playback milestones (ms)", trace);
    throw error;
  } finally {
    await probe.evaluate((state) => state.close()).catch(() => {});
    await probe.dispose();
  }
}

export async function test({ origin, cookie, cache }) {
  const response = await fetch(origin + "/api/auth/pairing-token", {
    method: "POST",
    headers: { cookie, origin, "content-type": "application/json" },
    body: JSON.stringify({
      scopes: ["orchestration:read", "orchestration:operate", "settings:write"],
    }),
  });
  const { credential } = await response.json();
  const ui = await openPage(origin, { fakeMic: true });
  const page = ui.page;
  const button = (name) => page.getByRole("button", { name, exact: true });
  try {
    await microphone(page, cache);
    await page.goto(origin + "/pair#token=" + encodeURIComponent(credential));
    await page.locator(".home").waitFor();
    await button("+ 새 대화").click();
    await button("설정").click();
    await button("음성").click();
    await page.getByLabel("음성 언어").selectOption("en");
    await page.getByLabel("음성 제공자").selectOption("local");
    await page.getByLabel("읽기 모델", { exact: true }).selectOption("piper-lessac");
    await button("닫기").click();
    const input = page.getByLabel("메시지", { exact: true });
    await input.fill("Keep this");
    await button("받아쓰기").click();
    await page.locator(".voice-bar").filter({ hasText: "녹음 중" }).waitFor({ timeout: 10000 });
    await button("취소").click();
    assert.equal(await input.inputValue(), "Keep this");
    await page.waitForFunction(() => window.captured[0]?.readyState === "ended");
    await input.selectText();
    await button("받아쓰기").click();
    await page
      .locator(".voice-bar")
      .filter({ hasText: "녹음 중 · 3초" })
      .waitFor({ timeout: 8500 });
    await page.screenshot({ path: "target/workspace-dictation.png" });
    await page.waitForTimeout(625);
    await button("녹음 완료").click();
    await page.waitForFunction(
      () => /fox/i.test(document.querySelector(".owner textarea").value),
      null,
      { timeout: 8000 },
    );
    assert.ok(!(await input.inputValue()).includes("Keep this"));
    assert.ok(
      await page.evaluate(() => window.captured.every((track) => track.readyState === "ended")),
    );
    await button("전송").click();
    await playMessage(page, button("읽기").first(), origin);
    await page.screenshot({ path: "target/workspace-speaking.png" });
    ui.check();
    console.log(
      "OK  Paired Rust/Wasm microphone with synthetic capture, cancel, replace selection, send and MP3 player",
    );
  } catch (e) {
    await page.screenshot({ path: "target/workspace-speech-error.png" }).catch(() => {});
    throw e;
  } finally {
    await ui.browser.close();
  }
}
