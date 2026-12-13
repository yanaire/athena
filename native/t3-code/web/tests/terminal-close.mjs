// The fixture returns only synthetic snapshots and explicit RPC replies.
// No shell process, PTY, account or network beyond the fixture is used.
import assert from "node:assert/strict";

export async function testLastTerminalClose({
  page, shells, requests, streams, next, select, open, hide, attach, snapshot,
}) {
  const button = name => page.getByRole("button", {name,exact:true});
  const end = button("종료");
  const terminal = page.locator(".terminal");
  const publish = async (ids, manager="close") => {
    shells.metadata = snapshot(ids,manager);
    await streams.terminals(shells.metadata);
  };
  const confirm = async (id, key = false) => {
    page.once("dialog", dialog => dialog.accept());
    const [[request]] = await Promise.all([next("terminal-close"),key ? end.press("Enter") : end.click()]);
    assert.deepEqual(request.payload,{threadId:"thread",terminalId:id});
    return request;
  };
  const gone = async () => {
    await terminal.waitFor({state:"detached"});
    assert.equal(await button("터미널").getAttribute("aria-pressed"),"false");
    assert.equal(await page.locator(".side-panel").count(),0);
  };
  const removed = terminalId => streams.activeTerminal({type:"closed",threadId:"thread",terminalId});
  const named = id => page.locator(".vt-line").filter({ hasText:"snap:thread:" + id }).first().waitFor();
  await hide();
  shells.metadata = snapshot(["alpha"],"close");
  await attach(open,"alpha");
  const begin = requests.length;
  const count = shells.attaches.length;
  page.once("dialog", dialog => dialog.dismiss());
  await end.click();
  await streams.config();
  assert.deepEqual(requests.slice(begin).filter(r=>r.tag === "terminal.close"),[]);
  const denied = await confirm("alpha");
  assert.equal(await end.isDisabled(),true);
  denied.fail("Close refused");
  await button("알림 닫기").click();
  assert.equal(await end.isEnabled(),true);
  await named("alpha");
  const accepted = await confirm("alpha",true);
  accepted.ok(null);
  await streams.config();
  assert.equal(await end.isDisabled(),true);
  await streams.terminals({type:"snapshot",managerId:"close"});
  await streams.terminals({...snapshot([],"close"),environmentId:"different"});
  await named("alpha");
  // A delayed terminal close must not dismiss the newly opened settings.
  await button("설정").click();
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  await publish([]);
  await terminal.waitFor({state:"detached"});
  assert.equal(await dialog.isVisible(),true);
  await dialog.getByRole("button",{name:"닫기",exact:true}).click();
  await gone();
  assert.equal(shells.attaches.length,count);
  console.log("OK  Last close: decline, failure and retry; matching empty inventory after success hides only the terminal");

  // A fresh user action opens one default shell, never an automatic reopen.
  const [[first]] = await Promise.all([next("terminal-attach"),open()]);
  assert.equal(first.terminalId,"main");
  assert.equal(first.restartIfNotRunning,false);
  await named("main");
  await publish(["main"]);
  assert.equal(await select.inputValue(),"main");
  const pending = await confirm("main");
  await removed("main");
  await publish(["main"]); // pre-removal metadata can race the closed event
  await streams.config();
  assert.equal(shells.attaches.length,count + 1);
  await publish([]);
  assert.equal(await terminal.isVisible(),true);
  pending.ok(null);
  await gone();
  assert.equal(shells.attaches.length,count + 1);
  console.log("OK  Last close: stream before inventory and RPC response; stale metadata never starts a replacement");

  shells.metadata = snapshot(["alpha","omega"],"close");
  await attach(open,"alpha");
  (await confirm("alpha")).ok(null);
  await removed("alpha");
  await attach(() => publish(["omega"]), "omega");
  assert.equal(await terminal.isVisible(),true);
  const previous = await confirm("omega");
  await attach(() => publish(["omega"],"next"), "omega");
  previous.ok(null);
  await streams.config();
  assert.equal(await end.isEnabled(),true);
  const old = await confirm("omega");
  const [[created]] = await Promise.all([next("terminal-attach"), button("+ 새 셸").click()]);
  assert.ok(created.terminalId && created.terminalId !== "omega");
  assert.equal(created.restartIfNotRunning,true);
  await publish([created.terminalId],"next");
  old.ok(null);
  await streams.config();
  assert.equal(await select.inputValue(),created.terminalId);
  const late = await confirm(created.terminalId);
  await publish([], "next");
  await button("파일").click();
  await page.locator(".explorer").waitFor();
  late.ok(null);
  await streams.config();
  assert.equal(await page.locator(".explorer").isVisible(),true);
  assert.equal(requests.slice(begin).filter(r=>r.tag==="terminal.close").length,7);
  assert.equal(requests.slice(begin).some(r=>r.tag==="terminal.write"),false);
  await hide();
  console.log("OK  Last close: sibling, replaced manager, explicit new shell and other panels survive earlier replies");
}
