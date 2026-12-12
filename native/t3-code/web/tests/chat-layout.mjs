// One completed turn shared with the pinned v0.1.15 AppRoot fixture.
// Geometry is in CSS pixels and intentionally allows different system fonts.
import assert from "node:assert/strict";

export async function testChatLayout({ page, composer, messages, next, events, preedit, commit, key, historyRow, show }) {
  const desktop = { width: 1200, height: 850 };
  const mobile = { width: 390, height: 844 };
  const original = messages.slice();
  const prompt = "pair-demo: question 0";
  const reply = "Answer 0 for pair-demo.\n\n- checked `Sidebar.tsx`\n- ran the tests\n\n" +
    "The width is now `clamp(next, MIN_WIDTH, MAX_WIDTH)`, so the layout no longer jumps.";
  const owner = page.locator(".message.user.own");
  const assistant = page.locator(".message.assistant");
  const send = page.getByRole("button", { name: "전송", exact: true });
  const form = page.locator("form.compose.owner");
  const copy = assistant.getByRole("button", { name: "복사", exact: true });
  const row = (id, text) => historyRow(id, text, { type: "assistant_message", createdBy: "agent" });
  const near = (a, b, label) => assert.ok(Math.abs(a - b) < 2, label + ": " + a + " vs " + b);
  await show([historyRow("layout-question", prompt), row("layout-answer", reply)]);
  await assistant.getByText("Answer 0 for pair-demo.").waitFor();
  await page.evaluate(() => document.fonts.ready);
  for (const viewport of [desktop, mobile]) {
    await page.setViewportSize(viewport);
    const wide = viewport.width > 800;
    const bubble = await owner.boundingBox();
    const response = await assistant.locator("p").first().boundingBox();
    const box = await form.boundingBox();
    assert.ok(bubble.width < box.width * 0.8 && bubble.width > 24);
    near(bubble.y, 76, "bubble start");
    near(bubble.x + bubble.width, box.x + box.width, "right edge");
    near(response.y, wide ? 169 : 173, "first answer");
    near(response.x, box.x + 4, "answer lane");
    near(box.width, wide ? 736 : 366, "composer width");
    near(box.height, wide ? 112 : 114, "composer height");
    near(viewport.height - box.y - box.height, wide ? 20 : 16, "bottom inset");
    assert.ok(await send.isDisabled());
    await copy.focus();
    assert.ok(await copy.evaluate(el => el === document.activeElement && getComputedStyle(el.parentElement).opacity === "1"));
    await composer.focus();
    await page.keyboard.press("Tab");
    assert.ok(await form.locator("input[type=file]").evaluate(el => el === document.activeElement));
    assert.ok(await form.locator(".file-add").evaluate(el => getComputedStyle(el).outlineStyle !== "none"));
    await form.getByLabel("전송 옵션").click();
    await form.locator(".branch-info").waitFor();
    assert.match(await form.locator(".send-hint").innerText(), /Enter/);
    const options = await form.locator(".option-card").boundingBox();
    assert.ok(options.x >= 0 && options.x + options.width <= viewport.width);
    await form.getByLabel("전송 옵션").click();
  }
  console.log("OK  Chat: right-aligned prompt, answer and editor lanes at 1200 / 390, keyboard copy and attachment focus");

  // Never conceal other authors when implicit owner labels collapse.
  await show([
    historyRow("guest-author", "", { context: { guest: { name: "손님", text: "방문자 제안" } } }),
    historyRow("agent-author", "다른 에이전트", { createdBy: "agent" }),
  ]);
  for (const author of ["손님 · 게스트", "에이전트"]) {
    const visibleName = page.locator(".user .byline").filter({ hasText: author });
    await visibleName.waitFor();
    assert.equal(await visibleName.evaluate(el => getComputedStyle(el).opacity), "1");
  }
  const longText = "긴문장ABC".repeat(80);
  await show([historyRow("mobile-question", longText), row("mobile-answer", "`" + longText + "`")]);
  await owner.getByText(longText).waitFor();
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await composer.fill(longText + "\n");
  await preedit("ㅎ");
  await preedit("한");
  assert.equal(await key(composer, { isComposing: true, keyCode: 229 }), false);
  await commit("한글");
  const text = longText + "\n한글";
  assert.equal(await composer.inputValue(), text);
  assert.ok(await composer.evaluate(el => el === document.activeElement && parseFloat(getComputedStyle(el).fontSize) >= 16));
  const chooser = page.waitForEvent("filechooser");
  await form.locator(".file-add").click();
  const file = { name: "attachment-" + "a".repeat(60) + ".txt", mimeType: "text/plain", buffer: Buffer.from("demo") };
  await Promise.all([next("uploading"), (await chooser).setFiles(file)]);
  assert.ok(await send.isDisabled());
  events.emit("finish-upload");
  await form.getByRole("button", { name: /attachment-/ }).waitFor();
  assert.deepEqual(messages, original);
  for (const loc of [owner, assistant, form, form.locator(".bar.options"), form.locator(".attachments")]) {
    assert.ok(await loc.evaluate(el => el.scrollWidth <= el.clientWidth + 1), String(loc));
  }
  assert.ok(await form.locator(".bar.options").evaluate(el => el.clientHeight <= 44));
  const button = await send.boundingBox();
  assert.ok(button.x + button.width <= mobile.width && button.y + button.height <= mobile.height);
  const [[request]] = await Promise.all([next("message"), send.click()]);
  assert.equal(request.text, text);
  assert.deepEqual(request.attachments.map(item => item.name), [file.name]);
  assert.deepEqual(messages, [...original, text]);
  await page.waitForFunction(() => !document.querySelector("form.compose.owner textarea").value);
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
  await page.setViewportSize(desktop);
  console.log("OK  Chat: attribution, long Korean draft and reply, IME composition, upload and single explicit send at 390");
}
