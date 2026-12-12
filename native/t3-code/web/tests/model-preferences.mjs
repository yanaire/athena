// The model preferences below live only on the synthetic config stream.
import assert from "node:assert/strict";

export async function testPreferences({ page, composer, config, streams, thread, requests, messages, selections, next }) {
  const original = structuredClone(config);
  const originalSelection = thread.modelSelection;
  const before = [...messages];
  const start = requests.length;
  const trigger = page.getByRole("button", { name: /^모델 선택:/ });
  const dialog = page.getByRole("dialog", { name: "제공자 및 모델 선택" });
  const search = dialog.getByRole("combobox", { name: "모델 검색" });
  const group = (name) => dialog.getByRole("toolbar").getByRole("button", { name, exact: true });
  const names = () => dialog.locator('[role="option"] .model-label > span').allTextContents();
  const draft = "모델과 초안을 확인할 때만 전송";
  const demo = original.providers[0];
  const prefs = { hiddenModels: ["extra", "hidden"], modelOrder: ["third", "offline", "second"] };
  const settings = { customModels: [{ slug: " extra ", name: "New custom" }, "extra", "hidden"] };
  config.settings.providerInstances = { demo: { driver: "codex", config: settings } };
  config.settings.providers = { codex: { customModels: ["legacy driver leak"] } };
  config.settings.providerModelPreferences = { demo: prefs };
  config.settings.favorites = [{provider:"demo",model:"old-hidden"}, {provider:"demo",model:"extra"}];
  config.providers = [
    { ...demo, models: [
      { name: "Test", slug: "offline", aliases: ["old-offline"] },
      { name: "Hidden", slug: "hidden", aliases: ["old-hidden"] },
      { name: "Second", slug: "second", isDefault: true },
      { name: "Third", slug: "third" },
      { name: "Stale custom", slug: "gone", isCustom: true },
    ] },
    { ...demo, instanceId:"lab", displayName:"연구팀", models: [
      { name: "Other account", slug: "hidden" },
    ] },
  ];
  await streams.config();
  thread.modelSelection = { instanceId: "demo", model: "OLD-OFFLINE", options: [{ id: "prior", value: true }] };
  await streams.detail();
  await composer.fill(draft);
  assert.match(await trigger.innerText(), /Test/);
  await trigger.click();
  assert.equal(await group("즐겨찾기").getAttribute("aria-pressed"), "true");
  assert.deepEqual(await names(), ["New custom"]);
  await group("Demo").click();
  assert.deepEqual(await names(), ["New custom", "Third", "Test", "Second"]);
  for (const query of ["legacy driver leak", "Stale custom", "old-hidden"]) {
    await search.fill(query);
    assert.deepEqual(await names(), []);
  }
  await search.fill("hidden");
  assert.deepEqual(await names(), ["Other account"]);
  await search.fill("extra");
  assert.deepEqual(await names(), ["New custom"]);
  await search.press("Enter");
  assert.match(await trigger.innerText(), /New custom/);
  assert.equal(await composer.inputValue(), draft);
  console.log("OK  Preferences: hidden favorites stay hidden, custom settings beat stale profiles, same-driver accounts remain separate");

  await trigger.click();
  await group("Demo").click();
  await search.press("ArrowDown");
  prefs.modelOrder = ["second", "third", "offline"];
  await streams.config();
  await dialog.waitFor({ state: "hidden" });
  await page.keyboard.press("Enter");
  assert.deepEqual(messages, before);
  assert.match(await trigger.innerText(), /New custom/);
  await trigger.click();
  await group("Demo").click();
  assert.deepEqual(await names(), ["New custom", "Second", "Third", "Test"]);
  settings.customModels = [];
  await streams.config();
  await dialog.waitFor({ state: "hidden" });
  assert.match(await trigger.innerText(), /Second/);
  assert.equal(await composer.inputValue(), draft);
  thread.modelSelection = { instanceId: "demo", model: "offline", options: [{ id:"prior",value:true }] };
  await streams.detail();
  assert.match(await trigger.innerText(), /Test/);
  await trigger.click();
  await search.fill("Test");
  prefs.modelOrder = ["third", "second"];
  prefs.hiddenModels.push("offline");
  await streams.config();
  await dialog.waitFor({ state: "hidden" });
  assert.match(await trigger.innerText(), /Second/); // same-instance default before display order
  assert.equal(await composer.inputValue(), draft);
  assert.deepEqual(messages, before);
  await Promise.all([next("message"), composer.press("Enter")]);
  assert.deepEqual(selections.at(-1), {instanceId:"demo", model:"second"});
  await page.waitForFunction(() => document.querySelector(".compose.owner textarea")?.value === "");
  console.log("OK  Preferences: live reordering cancels stale choice; same-account fallback dispatches only on explicit Enter without old options");

  await composer.fill(draft);
  prefs.hiddenModels.push("second");
  await streams.config();
  assert.match(await trigger.innerText(), /Third/);
  prefs.hiddenModels.push("third");
  await streams.config();
  assert.match(await trigger.innerText(), /모델 선택/);
  assert.ok(await page.locator(".compose.owner .primary").isDisabled());
  await composer.press("Enter");
  await streams.config();
  assert.deepEqual(messages,[...before,draft]);
  assert.equal(await composer.inputValue(),draft);
  await trigger.click();
  assert.equal(await group("Demo").count(),0);
  assert.deepEqual(await names(),["Other account"]);
  await search.press("Enter");
  assert.match(await trigger.innerText(),/Other account/);
  assert.ok(await page.locator(".compose.owner .primary").isEnabled());
  assert.deepEqual(messages,[...before,draft]);
  assert.ok(!requests.slice(start).some(r=>r.tag==="server.updateSettings" || r.tag==="server.refreshProviders"));
  await composer.fill("");
  thread.modelSelection = originalSelection;
  Object.assign(config, original);
  await page.reload();
  await composer.waitFor();
  console.log("OK  Preferences: no visible model disables Send; only explicit selection crosses to a different account");
}
