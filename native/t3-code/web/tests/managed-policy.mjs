// Exercise the built Yew application at /settings. Only loopback responses and
// a policy summary are mocked. No account, actual profile, or AI provider.
// T3_SOURCE=/path/to/t3code node web/tests/managed-policy.mjs
import assert from "node:assert/strict";
import { EventEmitter, once } from "node:events";
import { fileURLToPath } from "node:url";
import { join, resolve } from "node:path";
import { openPage } from "../../server/tests/web-fixture.mjs";

const web = fileURLToPath(new URL("../", import.meta.url));
const dist = resolve(process.env.T3_WEB_DIST || join(web, "../target/web-dist"));
const origin = "http://127.0.0.1:17777";
const files = new Map([
  ["/settings", [join(web, "index.html"), "text/html"]],
  ["/t3/ui.css", [join(web, "ui.css"), "text/css"]],
  ["/t3/t3.js", [join(dist, "t3.js"), "text/javascript"]],
  ["/t3/t3_bg.wasm", [join(dist, "t3_bg.wasm"), "application/wasm"]],
]);

async function exercise({ width, height, write }) {
  const { browser, page, check } = await openPage(origin, { viewport: { width, height } });
  const permissions = ["orchestration:read", "orchestration:operate"];
  if (write) permissions.push("settings:write", "access:write");
  const settings = { defaultRuntimeMode: "approval-required", promptSuggestionsEnabled: true };
  const config = {
    settings,
    managedPolicy: {
      organization: "Example Lab",
      lockedSettings: ["promptSuggestionsEnabled", "guestSharingEnabled"],
      limits: { maxRuntimeMode: "auto-accept-edits", connect: false },
    },
    providers: [{
      instanceId: "demo", driver: "codex", installed: true, enabled: true, displayName: "Demo",
      models: [{ name: "Test", slug: "offline" }],
      supportedRuntimeModes: ["approval-required", "auto-accept-edits", "auto", "full-access"],
    }],
  };
  const writes = [];
  const events = new EventEmitter();
  const next = (name) => once(events, name, { signal: AbortSignal.timeout(10_000) });
  let push, configStreamId;
  try {
    page.setDefaultTimeout(10_000);
    await page.route("**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.fallback();
      const entry = files.get(url.pathname);
      if (entry) return route.fulfill({ path: entry[0], contentType: entry[1] });
      if (url.pathname === "/api/auth/session")
        return route.fulfill({ json: { authenticated: true, permissions } });
      if (url.pathname === "/api/auth/websocket-ticket/rpc")
        return route.fulfill({ json: { ticket: "offline" } });
      return route.fulfill({ status: 404 });
    });
    await page.routeWebSocket("ws://127.0.0.1:17777/ws?*", (ws) => {
      ws.onMessage((text) => {
        const { _tag, tag, id: requestId, requestId: ackId, payload } = JSON.parse(text);
        if (_tag === "Ack" && ackId === configStreamId) events.emit("config-ack");
        if (_tag !== "Request") return;
        const chunk = (item) => ws.send(JSON.stringify({ _tag: "Chunk", requestId, values: [item] }));
        if (tag === "subscribeServerConfig") {
          configStreamId = requestId;
          push = () => chunk({ config });
          return push();
        }
        if (tag === "orchestration.subscribeShell")
          return chunk({ snapshot: { projects: [{ id: "p", title: "Fixture" }], threads: [] } });
        const finish = () => ws.send(JSON.stringify({
          _tag: "Exit", requestId, exit: { _tag: "Success", value: {} },
        }));
        if (tag === "server.updateSettings") {
          writes.push(payload.patch);
          // Hold the response so the controlled input really renders a pending state.
          events.emit("settings", async () => {
            const ack = next("config-ack");
            Object.assign(settings, payload.patch);
            push();
            await ack;
            finish();
          });
          return;
        }
        finish();
      });
    });
    await page.goto(origin + "/settings");
    const dialog = page.getByRole("dialog", { name: "설정" });
    const toggle = (name) => dialog.getByRole("checkbox", { name });
    const mode = dialog.getByLabel("새 대화의 권한");
    await dialog.getByText("Example Lab에서 관리하는 환경입니다.").waitFor();
    assert.ok(await toggle("다음 메시지 제안").isChecked());
    for (const name of ["다음 메시지 제안", "게스트 공유 허용", "새 Connect 기기 승인 필요"]) {
      const box = toggle(name);
      assert.ok(await box.isDisabled(), name);
      const note = await box.getAttribute("aria-describedby");
      assert.match(await dialog.locator("#" + note).innerText(), /Example Lab/);
      await box.dispatchEvent("change");
    }
    const linked = toggle("다른 환경 연결");
    assert.equal(await linked.isEnabled(), write);
    assert.equal(await linked.isChecked(), false);
    assert.equal(await mode.isEnabled(), write);
    assert.ok(await mode.locator('option[value="auto-accept-edits"]').evaluate((option) => !option.disabled));
    assert.ok(await mode.locator('option[value="auto"]').evaluate((option) => option.disabled));
    assert.ok(await mode.locator('option[value="full-access"]').evaluate((option) => option.disabled));
    assert.match(await dialog.locator("#mode-reason").innerText(), /편집 자동 승인/);
    assert.ok(await dialog.locator(".section").evaluate((node) => node.scrollWidth <= node.clientWidth));
    if (process.env.T3_POLICY_UI_IMAGES) await page.screenshot({
      path: join(process.env.T3_POLICY_UI_IMAGES, "settings-" + width + ".png"),
    });
    if (write) {
      // .check() asserts immediately, before the subscribed settings can commit.
      // Click once; check both the single requested change and the server-driven UI.
      const clicks = await linked.evaluateHandle((box) => {
        const probe = { count: 0 };
        box.addEventListener("click", () => { probe.count += 1; });
        return probe;
      });
      const [[commitLinked]] = await Promise.all([next("settings"), linked.click()]);
      assert.deepEqual(writes, [{ linkedEnvironmentsEnabled: true }]);
      const linkedState = (state) => dialog.getByRole("checkbox", { name: "다른 환경 연결", ...state });
      await linkedState({ disabled: true }).waitFor();
      await commitLinked();
      await linkedState({ disabled: false, checked: true }).waitFor();
      assert.ok(await linked.isChecked());
      assert.deepEqual(await clicks.jsonValue(), { count: 1 });
      await clicks.dispose();
      const [[commitMode]] = await Promise.all([next("settings"), mode.selectOption("auto-accept-edits")]);
      assert.deepEqual(writes, [{ linkedEnvironmentsEnabled: true }, { defaultRuntimeMode: "auto-accept-edits" }]);
      await commitMode();
      await linkedState({ disabled: false, checked: true }).waitFor();
      assert.equal(await mode.inputValue(), "auto-accept-edits");
    } else {
      assert.deepEqual(writes, []);
    }
    config.managedPolicy.lockedSettings.push("defaultRuntimeMode");
    push();
    await dialog.locator("#mode-reason").filter({ hasText: /잠긴 설정/ }).waitFor();
    assert.ok(await mode.isDisabled());
    const policy = config.managedPolicy;
    delete config.managedPolicy;
    push();
    await dialog.locator(".managed-by").waitFor({ state: "detached" });
    assert.equal(await toggle("다음 메시지 제안").isEnabled(), write);
    assert.equal(await mode.isEnabled(), write);
    assert.ok(await mode.locator('option[value="full-access"]').evaluate((option) => !option.disabled));
    assert.equal(await dialog.locator("#mode-reason").count(), 0);
    await dialog.getByRole("button", { name: "닫기" }).click();
    await page.locator('summary[aria-label="전송 옵션"]').click();
    const composer = page.locator('select[aria-label="권한"]');
    const full = composer.locator('option[value="full-access"]');
    assert.ok(await full.evaluate((option) => !option.disabled));
    config.managedPolicy = policy;
    push();
    await page.locator("#runtime-ceiling").filter({ hasText: /Example Lab/ }).waitFor();
    assert.ok(await full.evaluate((option) => option.disabled));
    assert.ok(await composer.isEnabled());
    check();
    console.log("OK  Yew /settings", width, write ? "writer" : "read-only");
  } finally {
    await browser.close();
  }
}
await exercise({ width: 1200, height: 850, write: true });
await exercise({ width: 390, height: 844, write: true });
await exercise({ width: 390, height: 844, write: false });
