// Uses keyboard-ime.mjs's synthetic catalog, never a live provider or user profile.
import assert from "node:assert/strict";

export async function testPicker({ page, composer, config, streams, key, messages, selections, next }) {
  const trigger = page.getByRole("button", { name: /^모델 선택:/ });
  const dialog = page.getByRole("dialog", { name: "제공자 및 모델 선택" });
  const search = dialog.getByRole("combobox", { name: "모델 검색" });
  const groups = dialog.getByRole("toolbar", { name: "제공자" });
  const options = dialog.getByRole("option");
  const highlighted = dialog.locator("[data-highlighted=true]");
  const focused = (loc) => loc.evaluate((el) => el === document.activeElement);
  const checkDraft = async (draft) => assert.equal(await composer.inputValue(), draft);
  const previous = config.providers;
  const sent = [...messages];
  const base = previous[0];
  const team = { ...base, instanceId: "lab", displayName: "연구팀", models: [
    { slug: "offline", name: "Research Model", subProvider: "Copilot" },
    { slug: "cafe", name: "Café Pro" },
    { slug: "unavailable", name: "Unavailable", isUnavailable: true },
  ] };
  config.providers = [
    { ...base, models: [...base.models,
      { name: "GPT-6.1 Sol", slug: "sol-6.1" },
      { name: "GPT-6 Sol", slug: "sol-6" },
    ] }, team,
    { ...team, instanceId: "disabled", displayName: "Blocked", enabled: false },
    { ...team, instanceId: "absent", displayName: "Missing", installed: false },
    { ...team, instanceId: "denied", driver: "pi", displayName: "Denied" },
  ];
  config.managedPolicy = { limits: { providers: { allowedDrivers: ["codex"] } } };
  await streams.config();
  await composer.fill("초안을 그대로 유지");
  for (const options of [{ keyCode: 229 }, { isComposing: true }, { altKey: true }]) {
    assert.equal(await key(composer, { key: "M", code: "KeyM", ctrlKey: true, shiftKey: true, ...options }), false);
  }
  assert.equal(await dialog.count(), 0);
  await composer.press("Control+Shift+m");
  await search.waitFor();
  assert.ok(await focused(search));
  assert.equal(await groups.getByRole("button").count(), 3);
  assert.equal(await options.count(), 3);
  assert.match(await highlighted.innerText(), /Test/);
  await search.press("ArrowDown");
  assert.match(await highlighted.innerText(), /GPT-6.1 Sol/);
  await search.press("ArrowUp");
  await search.press("ArrowLeft");
  assert.ok(await focused(groups.getByRole("button", { name: "Demo" })));
  await page.keyboard.press("ArrowDown");
  assert.ok(await focused(groups.getByRole("button", { name: "연구팀" })));
  await page.keyboard.press("Enter");
  assert.ok(await focused(search));
  assert.equal(await options.count(), 2);
  await search.press("Meta+Shift+ArrowUp");
  assert.equal(await options.count(), 3);
  await search.press("Control+Shift+ArrowDown");
  assert.equal(await options.count(), 2);
  await search.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert.match(await trigger.innerText(), /Test/);
  assert.ok(await focused(composer));
  await checkDraft("초안을 그대로 유지");
  assert.deepEqual(messages, sent);
  console.log("OK  Model browser: instance groups, arrow focus, provider shortcuts and cancel without changing draft");

  await trigger.click();
  await search.fill("gpt-6 sol");
  assert.match(await highlighted.innerText(), /GPT-6 Sol/);
  assert.equal(await groups.count(), 0);
  await search.fill("Cafe\u0301 Pro");
  assert.match(await highlighted.innerText(), /Café Pro/);
  await search.fill("zzzzzz");
  assert.equal(await options.count(), 0);
  await search.press("Enter");
  assert.ok(await search.isVisible());
  await search.fill("연구팀 coplt");
  assert.match(await highlighted.innerText(), /Research Model/);
  for (const state of [{ isComposing: true }, { keyCode: 229 }]) {
    for (const k of ["ArrowUp", "Escape", "Enter"]) {
      assert.equal(await key(search, { key: k, code: k, ...state }), false);
      assert.ok(await search.isVisible());
      assert.match(await trigger.innerText(), /Test/);
    }
  }
  assert.equal(await key(search, { repeat: true }), true);
  assert.ok(await search.isVisible());
  await search.press("Enter");
  await dialog.waitFor({ state: "hidden" });
  assert.ok(await focused(composer));
  assert.match(await trigger.innerText(), /Research Model/);
  await checkDraft("초안을 그대로 유지");
  assert.deepEqual(messages, sent);
  await Promise.all([next("message"), composer.press("Enter")]);
  assert.deepEqual(selections.at(-1), { instanceId: "lab", model: "offline" });
  assert.deepEqual(messages, [...sent, "초안을 그대로 유지"]);
  await page.waitForFunction(() => document.querySelector(".compose.owner textarea")?.value === "");
  console.log("OK  Model search: exact/fuzzy/NFC ranking, IME, unavailable filters, paired instance + slug only on explicit send");

  await composer.press("Meta+Shift+m");
  await search.waitFor();
  await search.fill("GPT-6");
  // Never choose a replacement row at the original cursor after a live catalog change.
  config.providers[0].models = base.models;
  await streams.config();
  await dialog.waitFor({ state: "hidden" });
  assert.match(await trigger.innerText(), /Research Model/);
  await trigger.click();
  await page.getByLabel("대화 검색").click();
  await dialog.waitFor({ state: "hidden" });
  assert.ok(await focused(page.getByLabel("대화 검색")));
  await page.setViewportSize({ width: 390, height: 844 });
  await trigger.click();
  await dialog.waitFor();
  const box = await dialog.boundingBox();
  assert.ok(box.x >= 0 && box.y >= 0 && box.x + box.width <= 390 && box.y + box.height <= 844);
  await groups.getByRole("button", { name: "Demo" }).click();
  await options.first().click();
  await dialog.waitFor({ state: "hidden" });
  assert.match(await trigger.innerText(), /Test/);
  assert.deepEqual(messages, [...sent, "초안을 그대로 유지"]);
  await page.setViewportSize({ width: 1200, height: 850 });
  config.providers.push({ ...team, instanceId: "lab-two" });
  await streams.config();
  await trigger.click();
  await search.fill("연구팀");
  assert.equal(await dialog.getByRole("option", { name: /Research Model.*lab-two/ }).count(), 1);
  await search.press("Escape");
  config.keybindings = [{ command: "other", shortcut: { modKey: true, shiftKey: true, key: "m" } }];
  await streams.config();
  await composer.focus();
  assert.equal(await key(composer, { key: "M", code: "KeyM", ctrlKey: true, shiftKey: true }), false);
  assert.equal(await dialog.count(), 0);
  delete config.keybindings;
  config.providers = previous;
  delete config.managedPolicy;
  await streams.config();
  await checkDraft("");
  console.log("OK  Model picker: stale catalog, outside focus, phone width, same-label instances and custom shortcut guard");
}
