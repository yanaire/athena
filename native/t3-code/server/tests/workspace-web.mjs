import { join } from "node:path";
import { readFile, writeFile, rm } from "node:fs/promises";
import assert from "node:assert/strict";
import { openPage } from "./web-fixture.mjs";
const shot = (page, name) => page.screenshot({ path: "target/workspace-" + name + ".png" });
async function enter(origin, cookie, scopes) {
  const pair = await fetch(origin + "/api/auth/pairing-token", {
    method: "POST",
    headers: { origin, cookie, "content-type": "application/json" },
    body: JSON.stringify({ scopes }),
  });
  assert.equal(pair.status, 200);
  const { credential } = await pair.json();
  const browser = await openPage(origin);
  try {
    await browser.page.goto(origin + "/pair#token=" + encodeURIComponent(credential));
    await browser.page.locator(".home").waitFor();
    assert.equal(new URL(browser.page.url()).hash, "");
    return browser;
  } catch (e) {
    await browser.browser.close();
    throw e;
  }
}
async function scenario({ origin, cookie, workspace }) {
  const temp = join(workspace, "web-e2e.md");
  await writeFile(temp, "원본\n");
  const editor = await enter(origin, cookie);
  let viewer;
  const { page } = editor;
  const button = (name, container = page) => container.getByRole("button", { name, exact: true });
  const status = page.getByRole("alert").first();
  const prompt = page.getByLabel("메시지", { exact: true });
  const waitFor = async (locator) => {
    await locator.waitFor().catch(async (e) => {
      if (await status.isVisible())
        throw Error("UI error " + (await status.innerText()).slice(0, 150));
      throw e;
    });
  };
  try {
    await waitFor(button("+ 새 대화"));
    await button("+ 새 대화").click();
    await prompt.fill("웹에서 첫 번째 대화");
    await button("전송").click();
    await waitFor(page.locator(".assistant").first());
    await page
      .locator(".assistant")
      .getByText(/안녕하세요/)
      .first()
      .waitFor();
    assert.ok(page.url().includes("/thread/"));
    const target = page.url();
    await shot(page, "chat");
    viewer = await enter(origin, cookie, ["orchestration:read"]);
    const description = await (await fetch(origin + "/.well-known/t3/environment")).json();
    const threadId = new URL(target).pathname.split("/").at(-1);
    assert.equal((await fetch(origin + "/threads/wrong/" + threadId)).status, 404);
    await viewer.page.goto(origin + "/threads/" + description.environmentId + "/" + threadId);
    await viewer.page.locator(".assistant").first().waitFor();
    assert.equal(await viewer.page.getByLabel("메시지", { exact: true }).count(), 0);
    for (const name of ["터미널", "파일", "+ 새 대화", "대화 메뉴", "읽기", "받아쓰기"]) {
      assert.equal(await button(name, viewer.page).count(), 0);
    }
    await prompt.fill("approval");
    await button("전송").click();
    await waitFor(button("한 번 허용"));
    await viewer.page.getByLabel("대화 필터").selectOption("requests");
    await viewer.page.locator(".nav-row.selected").getByText("승인 필요").waitFor();
    await viewer.page.getByLabel("대화 필터").selectOption("");
    await shot(page, "approve");
    await button("한 번 허용").click();
    await viewer.page.locator(".assistant").nth(1).waitFor();
    console.log(
      "OK  Rust/Wasm pairing, live thread launch, permission approval and synchronized read-only browser",
    );
    await prompt.fill("보존할 입력");
    await page.reload();
    await prompt.waitFor();
    assert.equal(await prompt.inputValue(), "보존할 입력");
    await button("+ 새 대화").click();
    assert.equal(await prompt.inputValue(), "");
    await page.locator(".nav-row").filter({ hasText: "웹에서 첫 번째" }).first().click();
    await prompt.waitFor();
    assert.equal(await prompt.inputValue(), "보존할 입력");
    await page
      .locator("input#attachments")
      .setInputFiles({ name: "upload.txt", mimeType: "text/plain", buffer: Buffer.from("hello") });
    await page.locator("button.file").first().waitFor();
    await button("전송").click();
    await viewer.page.getByText("보존할 입력", { exact: true }).waitFor();
    await viewer.page
      .getByText(/upload\.txt/)
      .first()
      .waitFor();
    const downloaded = page.waitForEvent("download");
    await page
      .locator(".authorized-asset button")
      .filter({ hasText: "upload.txt" })
      .first()
      .click();
    const file = await downloaded;
    assert.equal(file.suggestedFilename(), "upload.txt");
    assert.equal(await readFile(await file.path(), "utf8"), "hello");
    console.log(
      "OK  Per-thread unsent text across reload, upload via scoped URL and second browser delivery",
    );
    await button("파일").click();
    await waitFor(page.getByText("web-e2e.md", { exact: true }));
    await page.getByText("web-e2e.md", { exact: true }).click();
    const field = page.getByLabel("파일 내용");
    await field.fill("바뀜");
    await writeFile(temp, "별도 수정\n");
    await button("저장").click();
    await waitFor(status);
    assert.match(await status.innerText(), /changed/);
    assert.equal(await readFile(temp, "utf8"), "별도 수정\n");
    await button("알림 닫기").click();
    page.once("dialog", (dialog) => dialog.accept());
    await button("다시 읽기").click();
    await page.waitForFunction(
      () => document.querySelector(".editor textarea")?.value === "별도 수정\n",
    );
    await field.fill("서버에서 변경\n");
    await button("저장").click();
    await page.waitForFunction(
      () =>
        document.querySelector(".editor textarea")?.readOnly === false &&
        document.querySelector(".editor button.primary")?.disabled === true,
    );
    assert.equal(await readFile(temp, "utf8"), "서버에서 변경\n");
    await shot(page, "files");
    await button("변경").click();
    await waitFor(page.locator(".explorer .scroll"));
    await button("터미널").click();
    await page.locator(".vt").waitFor();
    await button("종료").waitFor();
    const term = page.getByLabel("터미널 입력");
    await term.focus();
    await page.keyboard.insertText("printf 't3_term_%d\\n' 23");
    await page.keyboard.press("Enter");
    await page
      .locator(".vt")
      .getByText(/t3_term_23/)
      .first()
      .waitFor();
    await shot(page, "terminal");
    // A confirmed close removes the session. Neither metadata nor the final
    // stream event is guaranteed to reach the UI first.
    const tabs = page.getByLabel("터미널 선택", { exact: true });
    const options = tabs.locator("option");
    await options.first().waitFor({ state: "attached" });
    assert.equal(await options.count(), 1);
    const original = await tabs.inputValue();
    assert.ok(original);
    page.once("dialog", (dialog) => dialog.accept());
    await button("종료").click();
    await options.first().waitFor({ state: "detached" });
    await page.locator(".terminal").waitFor({ state: "detached" });
    assert.equal(await button("터미널").getAttribute("aria-pressed"), "false");
    assert.equal(await page.locator(".side-panel").count(), 0);
    assert.equal(await button("종료").count(), 0);
    assert.equal(await button("재시작").count(), 0);

    // Explicitly reopening an empty drawer starts the single default shell.
    // It can reuse the ID "main"; its previous output must not come back.
    await button("터미널").click();
    await button("종료").waitFor();
    await options.first().waitFor({ state: "attached" });
    assert.equal(await options.count(), 1);
    const fresh = await tabs.inputValue();
    assert.ok(fresh && (fresh !== original || fresh === "main"));
    assert.doesNotMatch(await page.locator(".vt").innerText(), /t3_term_23/);

    // Rust UI regression: keep an exited tab, its output and explicit restart.
    // The original writable drawer instead closes the tab on process exit.
    await term.focus();
    await page.keyboard.insertText("printf 't3_exit_%d\\n' 47; exit 0");
    await page.keyboard.press("Enter");
    await button("재시작").waitFor();
    assert.equal(await tabs.inputValue(), fresh);
    assert.equal(await options.count(), 1);
    assert.equal(await button("종료").count(), 0);
    assert.match(await page.locator(".vt").innerText(), /t3_exit_47/);
    await button("패널 닫기").click();
    console.log(
      "OK  Revision conflict, reload and edit; terminal close removes the tab, shell exit keeps output and restart",
    );
    await button("대화 메뉴").click();
    await button("읽지 않음으로 표시").click();
    const filter = viewer.page.getByLabel("대화 필터");
    await filter.selectOption("unread");
    const mirror = viewer.page.locator(".nav-row.selected");
    await mirror.locator(".dot.unread").waitFor();
    await button("대화 메뉴").click();
    await button("읽음으로 표시").click();
    await mirror.waitFor({ state: "detached" });
    await button("대화 메뉴").click();
    page.once("dialog", (dialog) => dialog.accept("검토"));
    await button("태그 추가…").click();
    await filter.selectOption("tag:검토");
    await mirror.waitFor();
    await button("대화 메뉴").click();
    await button("한 시간 후에 알림").click();
    await filter.selectOption("snoozed");
    await mirror.getByText("나중에", { exact: true }).waitFor();
    await shot(viewer.page, "later");
    await button("대화 메뉴").click();
    await button("대화 고정").click();
    await mirror.waitFor({ state: "detached" });
    await filter.selectOption("");
    await mirror.getByText("고정", { exact: true }).waitFor();
    console.log(
      "OK  Mobile activity link, dual-browser request filter, unread, tags, snooze and automatic wake on pin",
    );
    await page.locator(".nav-row.selected").getByText("고정").waitFor();
    await page.setViewportSize({ width: 390, height: 780 });
    await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
    await page.waitForFunction(() => matchMedia("(prefers-color-scheme:dark)").matches);
    await shot(page, "narrow");
    assert.ok(
      await page.evaluate(() => document.querySelector(".owner .bar.options").clientHeight <= 44),
    );
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await button("사이드바 전환").click();
    await button("설정").click();
    await shot(page, "settings");
    await button("음성").click();
    await page.getByLabel("음성 언어").selectOption("ko");
    await page.getByLabel("사용자 사전").fill("Rust = 러스트");
    await shot(page, "voice-phone");
    assert.ok(
      await page
        .locator(".voice-settings")
        .evaluate((node) => node.scrollWidth <= node.clientWidth + 1),
    );
    await button("일반").click();
    await button("이 브라우저 로그아웃").click();
    await page.locator("#pair-token").waitFor();
    assert.equal(
      await page.evaluate(
        async () => (await (await fetch("/api/auth/session")).json()).authenticated,
      ),
      false,
    );
    await viewer.page.locator(".assistant").first().waitFor();
    editor.check();
    viewer.check();
    console.log(
      "OK  Rust browser pinned threads, phone navigation, preferences and isolated logout",
    );
  } catch (e) {
    await shot(page, "failed").catch(() => {});
    throw e;
  } finally {
    await editor.browser.close();
    if (viewer) await viewer.browser.close();
    await rm(temp, { force: true });
  }
}
export async function webTest({ session, stop, workspace, Effect }) {
  try {
    await session(function* ({ origin, cookie }) {
      yield* Effect.promise(() => scenario({ origin, cookie, workspace }));
    });
  } finally {
    await stop();
  }
}
