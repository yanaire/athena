// Synthetic terminal inventory. No actual shell, device, account or PTY.
import assert from "node:assert/strict";

export async function testTerminalNeighbors({
  page, shells, requests, streams, next, select, open, hide, attach, snapshot,
}) {
  const ids = ["a","b","c","d"];
  const begin = requests.length;
  const activate = id => attach(() => select.selectOption(id),id);
  const list = async (entries, manager="neighbors") => {
    shells.metadata=snapshot(entries, manager);
    await streams.terminals(shells.metadata);
  };
  const remove = id => streams.activeTerminal({type:"closed",threadId:"thread",terminalId:id});
  shells.metadata=snapshot([...ids].reverse(),"neighbors");
  await attach(open,"a");
  await activate("b");
  await attach(() => list(["d","a","c"]),"c");
  const current = shells.attaches.length;
  await list(["c","d"]);
  await streams.config();
  assert.equal(await select.inputValue(),"c");
  assert.equal(shells.attaches.length,current);
  await list(ids);
  await activate("d");
  page.once("dialog", d=>d.accept());
  const [[close]] = await Promise.all([next("terminal-close"),page.getByRole("button",{name:"종료",exact:true}).click()]);
  assert.deepEqual(close.payload,{threadId:"thread",terminalId:"d"});
  close.ok(null);
  const afterClose=shells.attaches.length;
  await remove("d");
  await list(ids);
  await streams.terminals({type:"snapshot",managerId:"neighbors"});
  await streams.config();
  assert.equal(shells.attaches.length,afterClose);
  await attach(() => list(["c","b","a"]),"c");
  await hide();
  await attach(open,"c");
  console.log("OK  Neighbors: metadata-first chooses right; confirmed final-position close waits through stale metadata, restores left");

  await list(ids);
  await activate("b");
  await attach(() => list(["a","d"]),"d");
  await list(ids);
  shells.exited.add("e");
  await attach(() => list(["a","c","e"]),"e");
  await page.getByRole("button",{name:"재시작",exact:true}).waitFor();
  shells.exited.delete("e");
  await list([...ids,"e"]);
  await activate("b");
  await remove("b");
  // Explicit user focus between the stream and inventory wins.
  await activate("d");
  const count=shells.attaches.length;
  await list(["a","c","d"]);
  await streams.config();
  assert.equal(await select.inputValue(),"d");
  assert.equal(shells.attaches.length,count);
  await attach(() => list(["a","b","c","d"],"changed"),"a");
  await activate("c");
  await remove("c");
  await attach(() => list(["a","b","c","d"],"replacement"),"a");
  assert.equal(requests.slice(begin).filter(r=>r.tag==="terminal.close").length,1);
  assert.equal(requests.slice(begin).some(r=>r.tag==="terminal.write"),false);
  await hide();
  console.log("OK  Neighbors: multiple removals, listed new terminal, exited output, explicit activation and manager replacement");
}
