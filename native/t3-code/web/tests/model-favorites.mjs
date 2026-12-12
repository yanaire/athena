// A delayed WebSocket fixture. No server profile, provider or browser favorites
// are touched. Use the shipped shortcuts rather than assuming default chords.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

export async function testFavorites({ page, composer, config, streams, key, messages, requests, permissions, next }) {
  const initial = structuredClone(config);
  const before = [...messages];
  const start = requests.length;
  const trigger = page.getByRole("button", { name: /^모델 선택:/ });
  const dialog = page.getByRole("dialog", { name: "제공자 및 모델 선택" });
  const search = dialog.getByRole("combobox", { name: "모델 검색" });
  const favorites = dialog.getByRole("button", { name: "즐겨찾기", exact: true });
  const options = dialog.getByRole("option");
  const active = dialog.locator("[data-highlighted=true]");
  const stars = dialog.locator("[data-model-star]");
  const star = (name) => dialog.getByRole("button", { name });
  const draft = "절대로 보내지 않는 초안";
  const writes = () => requests.slice(start).filter((r) => r.tag === "server.updateSettings");
  const change = async (act, ...edits) => {
    const [[rpc]] = await Promise.all([next("favorite"), act()]);
    assert.deepEqual(rpc.payload, { patch: { setModelFavorites: edits } });
    return rpc;
  };
  const set = async (list) => {
    config.settings.favorites = list;
    await streams.config();
  };
  const demo = { provider: "demo", model: "offline" };
  const lab = { provider: "lab", model: "offline" };
  const old = { ...lab, model: "former" };
  const hidden = { ...lab, model: "hidden" };
  const base = config.providers[0];
  config.keybindings = JSON.parse(readFileSync(new URL("../../server/contracts/keybindings.json", import.meta.url)));
  config.providers = [
    { ...base, models: [...base.models, { name: "Second", slug: "two" }] },
    { ...base, instanceId: "lab", models: [
      { ...base.models[0], aliases: ["former", "hidden"] },
      { slug: "hidden", name: "Not selectable", isUnavailable: true },
    ] },
  ];
  // A settings reader can navigate these tabs, not write preferences.
  await set([old, hidden]);
  await composer.fill(draft);
  await composer.press("Control+Shift+m");
  await favorites.waitFor();
  assert.equal(await favorites.getAttribute("aria-pressed"), "true");
  assert.equal(await options.count(), 1);
  assert.match(await options.first().innerText(), /Demo · lab/);
  assert.ok(await stars.first().isDisabled());
  await search.press("Control+Shift+ArrowDown");
  assert.equal(await options.count(), 2);
  await search.press("Meta+Shift+ArrowUp");
  await search.fill("Test");
  assert.equal(await options.count(), 2);
  assert.match(await options.first().innerText(), /Demo · lab/);
  await search.press("Escape");
  assert.equal(writes().length, 0);
  console.log("OK  Favorites: canonical alias, unavailable slug precedence, read-only tab, keyboard and cross-instance search ranking");

  permissions.push("settings:write");
  await page.reload();
  await composer.waitFor();
  assert.equal(await composer.inputValue(), draft);
  config.managedPolicy = { lockedSettings: ["favorites"] };
  await streams.config();
  await trigger.click();
  assert.ok(await stars.first().isDisabled());
  delete config.managedPolicy;
  await streams.config();
  const remove = star(/^즐겨찾기에서 제거: Test · Demo · lab$/);
  await remove.focus();
  for (const chord of ["Shift+Enter", "Alt+Enter", "Control+Enter", "Meta+Enter", "Shift+Space"]) {
    await page.keyboard.press(chord);
  }
  for (const event of [{ repeat: true }, { keyCode: 229 }, { isComposing: true }]) {
    assert.equal(await key(remove, event), true);
  }
  await streams.config();
  assert.equal(writes().length, 0);
  const removed = await change(() => remove.press("Enter"), { ...lab, favorite: false }, { ...old, favorite: false });
  removed.ok({ favorites: [hidden] });
  await set([hidden]);
  await dialog.getByText("즐겨찾기한 모델이 없습니다.").waitFor();
  assert.equal(await options.count(), 0);
  assert.equal(await composer.inputValue(), draft);
  console.log("OK  Favorites: managed lock, IME and modified activation guards, exact unstar plus only saved aliases");

  await search.fill("Test");
  const add = star(/^즐겨찾기 추가: Test · Demo · lab$/);
  // Second interaction is before *either* the first RPC or its stream echo.
  const first = await change(() => add.click(), { ...lab, favorite: true });
  await add.click();
  await streams.config(); // a WS acknowledgement fences the second click
  assert.equal(writes().length, 2, "the second same-model write raced the first response");
  const parallel = await change(() => star(/^즐겨찾기 추가: Test · Demo · demo$/).click(), { ...demo, favorite: true });
  assert.equal(writes().length, 3); // same slug but different provider must not wait
  const second = await change(() => first.ok({ favorites: [hidden, lab] }), { ...lab, favorite: false });
  await set([hidden, lab]);
  assert.match(await active.innerText(), /Demo · demo/); // keep the highlighted identity, not index 0
  assert.match(await options.first().innerText(), /Demo · lab/);
  second.ok({ favorites: [hidden] });
  await set([hidden]);
  parallel.ok({ favorites: [hidden, demo] });
  await set([hidden, demo]);
  await set([hidden]); // a separate client removed its star
  assert.equal(writes().length, 4);
  console.log("OK  Favorites: delayed same-model reversal waits for success; other instance can commit independently");

  const third = await change(() => add.click(), { ...lab, favorite: true });
  await add.click();
  await add.click();
  await streams.config();
  assert.equal(writes().length, 5); // two queued reversals cancel each other
  third.fail();
  await page.getByRole("alert").filter({ hasText: /즐겨찾기를 저장하지/ }).waitFor();
  assert.equal(await add.getAttribute("aria-pressed"), "false");
  await page.getByLabel("알림 닫기", { exact: true }).click();
  await trigger.click();
  await search.fill("Test");
  const fourth = await change(() => add.press("Space"), { ...lab, favorite: true });
  fourth.ok({ favorites: [hidden, lab] });
  await set([hidden, lab, demo]); // another client favorited its own row
  await search.fill("");
  await favorites.click();
  assert.equal(await options.count(), 2);
  assert.match(await options.first().innerText(), /Demo · demo/);
  assert.match(await active.innerText(), /Demo · demo/);
  await set([hidden, lab]);
  await search.press("Enter");
  assert.equal(await dialog.count(), 1);
  assert.equal(await active.count(), 0); // cannot choose another account on stale Enter
  await search.press("ArrowDown");
  assert.match(await active.innerText(), /Demo · lab/);
  assert.match(await trigger.innerText(), /Test/);
  await search.press("Escape");
  assert.equal(await composer.inputValue(), draft);
  assert.equal(writes().length, 6);
  console.log("OK  Favorites: rapid reversal, failure and retry, concurrent reordering, unchanged focus identity and stale Enter");

  // Closing this picker and mounting a different Chat must not resurrect a
  // second independent writer for the same environment and model.
  await trigger.click();
  const pending = await change(() => remove.click(), { ...lab, favorite: false });
  await page.getByTitle("Other conversation", { exact: true }).click();
  await page.waitForURL("**/thread/other");
  await trigger.click();
  await remove.click();
  await streams.config();
  assert.equal(writes().length, 7);
  const restore = await change(() => pending.ok({ favorites: [hidden] }), { ...lab, favorite: true });
  restore.ok({ favorites: [hidden, lab] });
  await set([hidden, lab]);
  await page.locator('.nav-row[title="Fixture"]').click();
  await page.waitForURL("**/thread/thread");
  assert.equal(await composer.inputValue(), draft);
  assert.equal(writes().length, 8);
  console.log("OK  Favorites: switching conversations preserves pending per-model ordering and separate drafts");

  await page.setViewportSize({ width: 390, height: 844 });
  await trigger.click();
  await favorites.waitFor();
  assert.equal(await favorites.getAttribute("aria-pressed"), "true");
  const box = await remove.boundingBox();
  assert.ok(box.x >= 0 && box.y >= 0 && box.x + box.width <= 390 && box.y + box.height <= 844);
  const delayed = await change(() => remove.click(), { ...lab, favorite: false });
  await remove.click();
  await streams.config();
  assert.equal(writes().length, 9);
  config.environment.environmentId = "env-other";
  await set(null);
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await composer.inputValue(), "");
  await trigger.click();
  await favorites.click();
  assert.equal(await options.count(), 0);
  delayed.ok({ favorites: [hidden] });
  await streams.config();
  assert.equal(await page.getByRole("alert").count(), 0);
  await search.fill("Test");
  const fresh = await change(() => add.click(), { ...lab, favorite: true });
  fresh.ok({ favorites: [lab] });
  await set([lab]);
  assert.ok(await remove.isVisible());
  assert.equal(await composer.inputValue(), "");
  assert.deepEqual(messages, before);
  assert.equal(writes().length, 10);
  for (const { tag, type } of requests.slice(start)) {
    // Reloading after the fake permission switch marks the viewed thread.
    if (tag === "orchestration.dispatchCommand") assert.equal(type, "thread.visit");
    assert.ok(!/^(?:server\.(?:refresh|install)|provider\.)/.test(tag), tag);
  }
  await search.press("Escape");
  await page.setViewportSize({ width: 1200, height: 850 });
  config.environment = initial.environment;
  config.providers = initial.providers;
  config.settings = initial.settings;
  delete config.keybindings;
  permissions.pop();
  await page.reload();
  await composer.waitFor();
  assert.equal(await composer.inputValue(), draft);
  await composer.fill("");
  console.log("OK  Favorites: touch-width controls, late result after environment switch, no message dispatch or provider changes");
}
