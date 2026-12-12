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
  await microphone(page, cache);
  const button = (name) => page.getByRole("button", { name, exact: true });
  try {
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
    await button("읽기").first().click();
    await page.waitForFunction(() => document.querySelector("audio")?.readyState >= 2, null, {
      timeout: 6800,
    });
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
