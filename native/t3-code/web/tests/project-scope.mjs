// Real Rust/Wasm view, offline WS and HTTP. The current Rust server sends
// snapshot.projects even for compactShell:true; no packed ID table here.
import assert from "node:assert/strict";
import { EventEmitter, once } from "node:events";
import { join } from "node:path";
import { openPage } from "../../server/tests/web-fixture.mjs";

export async function testProjectScope({ origin, web, dist }, fixture = {}) {
  const ids = ["p-archive", "p-first", "p-a", "p-z", "p-y", "p-pinned"];
  const projects = fixture.ws ?? ids.map((id, i) => ({
    id, title: id, workspaceRoot: "/synthetic/" + id,
    archivedAt: i < 2 ? "2026-03-01T12:00:00.000Z" : null,
    pinnedAt: i === 5 ? "2026-03-07T12:00:00.000Z" : null, deletedAt: null,
  }));
  const compact = fixture.wsCompact ?? structuredClone(projects);
  assert.deepEqual(compact.map(p => p.id), ids);
  const allArchived = projects.map(p => ({ ...p, archivedAt:"2026-03-08T00:00:00.000Z" }));
  const live = { id:"same", projectId:"p-y", title:"Live thread", status:"completed", archivedAt:null };
  const archived = { ...live, id:"arch", projectId:"p-first", title:"Archived thread", archivedAt:"2026-03-01T12:00:00.000Z" };
  const snapshot = (projects, threads = [live]) => ({
    schemaVersion:2, snapshotSequence:7, projects, threads, archivedThreads:[],
  });
  const shell = (...args) => ({ kind:"snapshot", snapshot:snapshot(...args) });
  const { browser, page, check } = await openPage(origin);
  const button = name => page.getByRole("button", { name, exact:true });
  const composer = page.getByLabel("메시지", { exact:true });
  const title = page.locator("header .project-title");
  const row = name => page.locator('.nav-row[title="' + name + '"]');
  const nextPaint = () => page.evaluate(() => new Promise(resolve =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  const requests = [], events = new EventEmitter(), interrupted = new Set();
  let uploads = 0;
  const next = async event => (await once(events, event, {signal:AbortSignal.timeout(7000)}))[0];
  const assets = new Map([
    ["/t3/ui.css", [join(web,"ui.css"),"text/css"]],
    ["/t3/t3.js", [join(dist,"t3.js"),"text/javascript"]],
    ["/t3/t3_bg.wasm", [join(dist,"t3_bg.wasm"),"application/wasm"]],
  ]);
  const expectProject = async (id, text = "") => {
    await page.getByRole("heading", {name:id, exact:true}).waitFor();
    assert.equal(await title.textContent(), id);
    assert.equal(await composer.inputValue(), text);
  };
  const blocked = async () => {
    await nextPaint();
    assert.equal(await page.locator(".project,.nav-row,.compose.owner,.side-panel").count(), 0);
    assert.equal(await composer.count(), 0);
    assert.equal(await page.title(), "Code · Rust");
  };
  try {
    await page.route("**/*", async route => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.fallback();
      const asset = assets.get(url.pathname);
      if (asset) return route.fulfill({path:asset[0], contentType:asset[1]});
      if (url.pathname === "/" || url.pathname.startsWith("/threads/"))
        return route.fulfill({path:join(web,"index.html"), contentType:"text/html"});
      if (url.pathname === "/api/attachments/upload/scoped") {
        uploads++;
        return route.fulfill({status:204});
      }
      if (url.pathname === "/api/auth/session") return route.fulfill({json:{
        authenticated:true, sessionId:"fixture", sessionMethod:"browser-session-cookie",
        permissions:["orchestration:read","orchestration:operate","terminal:operate"],
      }});
      if (url.pathname === "/api/auth/websocket-ticket/rpc")
        return route.fulfill({json:{ticket:"offline"}});
      return route.fulfill({status:404});
    });
    await page.routeWebSocket("ws://127.0.0.1:*/ws?*", socket => {
      socket.onMessage(raw => {
        const event = JSON.parse(raw);
        if (event._tag === "Ack") return events.emit("ack:" + event.requestId);
        if (event._tag === "Interrupt") return interrupted.add(event.requestId);
        if (event._tag !== "Request") return;
        const {id:requestId, tag, payload} = event;
        requests.push({tag,payload});
        const push = item => socket.send(JSON.stringify({_tag:"Chunk",requestId,values:[item]}));
        const send = async item => {
          const ack = next("ack:" + requestId);
          push(item);
          await ack;
          await nextPaint();
        };
        const reply = value => socket.send(JSON.stringify({
          _tag:"Exit",requestId,exit:{_tag:"Success",value},
        }));
        if (tag === "subscribeServerConfig" || tag === "orchestration.subscribeShell")
          return events.emit(tag, {requestId,send,push});
        if (tag === "orchestration.getArchivedShellSnapshot") return events.emit("archive",reply);
        if (tag === "orchestration.searchThreads") return reply({threads:[
          {...live,id:"missing",title:"Unconfirmed archived project row"},
          {...live,projectId:"p-first",title:"Wrong archived project"},
          live,
        ]});
        if (tag === "attachments.createUploadUrl")
          return reply({attachmentId:"scoped",relativeUrl:"/api/attachments/upload/scoped"});
        if (tag === "orchestration.subscribeThread") {
          const thread = payload.threadId === live.id ? live : archived;
          return push({kind:"snapshot",snapshotSequence:7,projection:{thread,visibleTurnItems:[],runs:[]}});
        }
        reply({});
      });
    });
    const first = next("subscribeServerConfig");
    await page.goto(origin);
    const config = await first;
    const announce = id => config.send({config:{environment:{environmentId:id},
      settings:{defaultRuntimeMode:"approval-required"}, providers:[]}});
    const switchTo = async id => {
      const fresh = next("orchestration.subscribeShell");
      await announce(id);
      return fresh;
    };
    assert.equal(requests.filter(r => r.tag === "orchestration.subscribeShell").length, 0);
    const a1 = await switchTo("A");
    await a1.send(shell(projects));
    await expectProject("p-a");
    await button("p-y").click();
    await row(live.title).waitFor();
    await page.locator(".nav-row.selected").waitFor();
    assert.equal(await title.textContent(),"p-y");
    await composer.fill("A: existing thread");
    await a1.send(shell([...compact].reverse()));
    assert.equal(await title.textContent(),"p-y");
    assert.equal(await composer.inputValue(),"A: existing thread");
    await button("+ 새 대화").click();
    await expectProject("p-y");
    await button("p-z").click();
    await expectProject("p-z");
    await composer.fill("A: project draft");
    await a1.send(shell(compact));
    await expectProject("p-z","A: project draft");
    const oneLocked = compact.map(p => p.id === "p-z" ? {...p, archivedAt:"2026-03-08"} : p);
    await a1.send(shell(oneLocked));
    await expectProject("p-a");
    await a1.send(shell(compact));
    await button("p-z").click();
    await expectProject("p-z","A: project draft");
    await row(live.title).click();
    await composer.waitFor();
    assert.equal(await composer.inputValue(),"A: existing thread");
    const yArchived = compact.map(p => p.id === "p-y" ? {...p,archivedAt:"2026-03-08"} : p);
    const beforeArchiving = requests.length;
    await a1.send(shell(yArchived));
    assert.equal(await title.textContent(),"p-y");
    assert.equal(await composer.inputValue(),"A: existing thread");
    assert.equal(await page.locator(".nav-row.selected").count(),1);
    const folders = page.locator(".project");
    assert.deepEqual(await folders.locator(".project-name span.cut").allTextContents(),["p-a","p-z","p-pinned","p-y"]);
    assert.equal(await folders.last().getByRole("button",{name:"프로젝트에 대화 추가"}).count(),0);
    assert.equal(await button("+ 새 대화").count(),0);
    assert.equal(requests.length,beforeArchiving);
    await button("p-z").click();
    await expectProject("p-z","A: project draft");
    await a1.send(shell(allArchived)); // live row but no new draft target
    const empty = page.getByText("사용할 프로젝트를 열어 주세요.", {exact:true});
    await empty.waitFor();
    assert.equal(await composer.count(),0);
    assert.equal(await button("+ 새 대화").count(),0);
    assert.equal(await button("프로젝트에 대화 추가").count(),0);
    await page.keyboard.press("Control+Backquote");
    assert.equal(await folders.count(),1);
    assert.equal(await row(live.title).count(),1);
    assert.equal(await page.locator(".nav-row.selected").count(),0);
    assert.equal(requests.length,beforeArchiving);
    await row(live.title).click();
    await composer.waitFor();
    assert.equal(await composer.inputValue(),"A: existing thread");
    assert.equal(await button("+ 새 대화").count(),0);
    await a1.send(shell(allArchived,[]));
    await empty.waitFor();
    assert.equal(await folders.count(),0);
    await a1.send(shell(allArchived));
    await empty.waitFor();
    const search = page.getByRole("combobox",{name:"대화 검색"});
    await search.fill("archive");
    await row(live.title).waitFor();
    const choices = page.getByRole("listbox",{name:"대화 검색 결과"});
    await choices.waitFor();
    assert.equal(await choices.getByRole("option").count(),1);
    await search.press("Enter");
    await composer.waitFor();
    assert.equal(await title.textContent(),"p-y");
    assert.equal(await composer.inputValue(),"A: existing thread");
    assert.equal(await button("+ 새 대화").count(),0);
    await a1.send(shell(allArchived,[]));
    await empty.waitFor();
    await announce("A"); // fence the mock search response
    assert.equal(await choices.count(),0);
    await search.press("Enter");
    assert.equal(await composer.count(),0);
    await search.press("Escape");
    assert.equal(await search.inputValue(),"");
    assert.ok(requests.slice(beforeArchiving).every(r=>[
      "orchestration.searchThreads","orchestration.subscribeThread","orchestration.subscribePromptSuggestion",
    ].includes(r.tag) || (r.tag === "orchestration.dispatchCommand" && r.payload.type === "thread.visit")));
    console.log("OK  Projects: verified live threads under archived parents retain the current editor; explicit click and keyboard search work without a new target");
    await a1.send(shell(compact));
    await expectProject("p-a");
    await button("p-z").click();
    await expectProject("p-z","A: project draft");
    console.log("OK  Projects: first active, explicit thread and draft survive reordering, all archived has no launch target");

    const archive = async list => {
      const result = next("archive");
      await button("보관함").click();
      (await result)(snapshot(list,[archived]));
      await row(archived.title).click();
      await button("보관함에서 꺼내기").waitFor();
      assert.equal(await composer.count(),0);
      assert.equal(await title.textContent(),"p-first");
      await button("돌아가기").click();
      await row(live.title).click();
      await composer.waitFor();
      assert.equal(await composer.inputValue(),"A: existing thread");
    };
    await archive(fixture.archive ?? projects);
    await archive(fixture.archiveCompact ?? compact);
    console.log("OK  Projects: archived thread remains readable and distinct from a writable project draft");

    const archiveReply = next("archive");
    await button("보관함").click();
    const lateArchive = await archiveReply;
    const crossing = requests.length;
    const b1 = await switchTo("B");
    await blocked();
    assert.ok(interrupted.has(a1.requestId));
    assert.equal(new URL(page.url()).pathname,"/");
    await page.keyboard.press("Control+Backquote");
    a1.push(shell(projects));
    lateArchive(snapshot(projects,[archived]));
    await b1.send(shell([{id:"p-a",title:"Wrong environment",environmentId:"A"}]));
    await b1.send({...shell(projects),environmentId:"A"});
    await blocked();
    await b1.send(shell(compact));
    await expectProject("p-a");
    assert.equal(await page.locator(".nav-row.selected").count(),0);
    await button("p-z").click();
    await expectProject("p-z");
    await composer.fill("B: project draft");
    const a2 = await switchTo("A");
    await blocked();
    assert.ok(interrupted.has(b1.requestId));
    a1.push(shell([{id:"p-a",title:"Old A"}]));
    b1.push(shell([{id:"p-a",title:"Old B"}]));
    await announce("A");
    await blocked();
    await a2.send(shell(compact));
    await expectProject("p-a");
    await button("p-z").click();
    await expectProject("p-z","A: project draft");
    b1.push(shell(allArchived,[]));
    a1.push(shell(allArchived,[]));
    await announce("A");
    await expectProject("p-z","A: project draft");
    assert.ok(!requests.slice(crossing).some(r => ![
      "orchestration.subscribeShell","orchestration.getArchivedShellSnapshot",
    ].includes(r.tag)));
    console.log("OK  Projects: A-B-A drops late archives and untagged old subscriptions, no automatic detail, PTY, launch or send");

    await row(live.title).click();
    await composer.waitFor();
    assert.equal(await composer.inputValue(),"A: existing thread");
    await announce("");
    await blocked();
    const b2 = await switchTo("B");
    await b2.send(shell(compact));
    await expectProject("p-a");
    await button("p-z").click();
    await expectProject("p-z","B: project draft");

    const noRead = requests.length;
    await page.evaluate(() => {
      history.pushState("t3:home:A","","/thread/same");
      dispatchEvent(new PopStateEvent("popstate"));
    });
    await nextPaint();
    await expectProject("p-z","B: project draft");
    assert.equal(new URL(page.url()).pathname,"/");
    const a3 = await switchTo("A");
    await blocked();
    const b3 = await switchTo("B");
    a3.push(shell(projects)); // the intermediate visit never supplied a snapshot
    await announce("B");
    await blocked();
    await b3.send(shell(compact));
    await expectProject("p-a");
    assert.ok(requests.slice(noRead).every(r => r.tag === "orchestration.subscribeShell"));
    assert.ok(requests.every(r => [
      "subscribeServerConfig","orchestration.subscribeShell","orchestration.getArchivedShellSnapshot","orchestration.searchThreads",
      "orchestration.subscribeThread","orchestration.subscribePromptSuggestion",
    ].includes(r.tag) || (r.tag === "orchestration.dispatchCommand" && r.payload.type === "thread.visit")));
    console.log("OK  Projects: missing environment fails closed; each confirmed environment keeps its own unsent text");

    // This error happens on every write in this visit, not on a clean
    // reload. Neither another project nor a new visit may inherit the overlay.
    const notice = page.locator(".unsaved-draft");
    const file = page.getByRole("button", {name:/test-only.txt/});
    const recent = "B: newer unsaved text";
    const guard = requests.length;
    const storage = reject => page.evaluate(reject => {
      if (!window.originalSet) {
        window.originalSet = Storage.prototype.setItem;
        window.originalRemove = Storage.prototype.removeItem;
      }
      for (const [method,original] of [["setItem",window.originalSet],["removeItem",window.originalRemove]]) {
        Storage.prototype[method] = reject ? function (key, ...rest) {
          if (key.startsWith("t3/draft/")) throw new DOMException("quota", "QuotaExceededError");
          return original.call(this,key,...rest);
        } : original;
      }
    }, reject);
    await button("p-z").click();
    await expectProject("p-z","B: project draft");
    await storage(true);
    await composer.fill(recent);
    await notice.waitFor();
    await page.locator("#attachments").setInputFiles({
      name:"test-only.txt", mimeType:"text/plain", buffer:Buffer.from("synthetic"),
    });
    await file.waitFor();
    await b3.send(shell(oneLocked));
    await expectProject("p-a");
    assert.equal(await file.count(),0);
    assert.equal(await notice.count(),0);
    await b3.send(shell(compact));
    await button("p-z").click();
    await expectProject("p-z",recent);
    await file.waitFor();
    await notice.waitFor();
    await row(live.title).click();
    await composer.waitFor();
    assert.equal(await composer.inputValue(),"");
    assert.equal(await file.count(),0);
    await composer.fill("failed thread only");
    await notice.waitFor();
    await b3.send(shell(allArchived));
    assert.equal(await composer.inputValue(),"failed thread only");
    await notice.waitFor();
    await b3.send(shell(allArchived,[]));
    assert.equal(await composer.count(),0);
    await b3.send(shell(compact));
    await expectProject("p-a");
    await row(live.title).click();
    await composer.waitFor();
    assert.equal(await composer.inputValue(),"failed thread only");
    await notice.waitFor();
    await button("+ 새 대화").click();
    await expectProject("p-y");
    assert.equal(await notice.count(),0);
    await button("p-z").click();
    await expectProject("p-z",recent);
    await file.waitFor();
    await storage(false);
    await composer.fill("saved again");
    await notice.waitFor({state:"hidden"});
    assert.equal(uploads,1);
    console.log("OK  Projects: blocked storage keeps newer text and completed attachment in the original draft and live-thread text only under its original key");

    const a4 = await switchTo("A");
    await a4.send(shell(compact));
    await button("p-z").click();
    await expectProject("p-z","A: project draft");
    assert.equal(await file.count(),0);
    await storage(true);
    await composer.fill("");
    await notice.filter({hasText:"지우지 못했어요"}).waitFor();
    await a4.send(shell(oneLocked));
    await a4.send(shell(compact));
    await button("p-z").click();
    await expectProject("p-z");
    await storage(false);
    await composer.fill("deliberate replacement");
    assert.equal(await notice.count(),0);
    const b4 = await switchTo("B");
    await b4.send(shell(compact));
    await row(live.title).click();
    await composer.waitFor();
    assert.equal(await composer.inputValue(),"");
    assert.equal(await notice.count(),0);
    await button("p-z").click();
    await expectProject("p-z","saved again");
    await file.waitFor();
    assert.equal(uploads,1);
    assert.equal(requests.slice(guard).filter(r=>r.tag === "attachments.createUploadUrl").length,1);
    assert.ok(requests.slice(guard).every(r => [
      "orchestration.subscribeShell","orchestration.subscribeThread",
      "orchestration.subscribePromptSuggestion","attachments.createUploadUrl",
    ].includes(r.tag) || (r.tag === "orchestration.dispatchCommand" && r.payload.type === "thread.visit")));
    console.log("OK  Projects: failed clear shadows stale content, successful save wins; failed-only edits expire on a new visit, no send, file reload or delete");
    // A failed restore is not a successful draft edit: leave the
    // original stash intact until the user's next deliberate retry.
    await button("p-a").click();
    await expectProject("p-a");
    const stash = page.locator("[data-stash-badge]");
    const saved = "saved separately";
    const beforeRestore = requests.length;
    await composer.fill(saved);
    await composer.press("Control+s");
    await expectProject("p-a");
    await stash.waitFor();
    await storage(true);
    await composer.press("Control+s");
    await page.getByRole("alert").filter({hasText:/저장 공간/}).waitFor();
    await expectProject("p-a");
    assert.equal(await stash.count(),1);
    assert.equal(await notice.count(),0);
    await page.getByLabel("알림 닫기",{exact:true}).click();
    await storage(false);
    await composer.press("Control+s");
    await expectProject("p-a", saved);
    assert.equal(await stash.count(),0);
    assert.equal(requests.length,beforeRestore);
    console.log("OK  Projects: refused stash restore leaves its only copy intact until explicit successful retry");
    check();
  } finally {
    await browser.close();
  }
}
