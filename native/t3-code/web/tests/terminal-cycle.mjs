// The Rust panel is a single flat list. These are the v0.1.15 defaults
// inside its focused input, not a test of splits or the desktop keymap.
import assert from "node:assert/strict";

export async function testTerminalCycle({
  page, shells, requests, streams, next, select, open, hide, attach, snapshot,
}) {
  const start = requests.length;
  const input = page.getByLabel("터미널 입력", { exact: true });
  const composer = page.getByLabel("메시지", { exact: true });
  const focused = () => input.evaluate(el => el === document.activeElement);
  const publish = async ids => {
    shells.metadata = snapshot(ids, "two");
    await streams.terminals(shells.metadata);
  };
  const dispatch = (field, init) => field.evaluate((el, init) => {
    const event = new KeyboardEvent("keydown", { key: "]", code: "BracketRight",
      ctrlKey: true, altKey: true, cancelable: true, bubbles: true, ...init });
    el.dispatchEvent(event);
    return event.defaultPrevented;
  }, init);
  const platform = value => page.evaluate(value => {
    Object.defineProperty(navigator, "platform", { configurable: true, value });
  }, value);
  const original = await page.evaluate(() => navigator.platform);
  const cycle = async (keys, expected) => {
    assert.equal(await focused(), true);
    await attach(() => page.keyboard.press(keys), expected);
    assert.equal(await focused(), true);
  };
  const ids = ["omega", "alpha", "gamma"];
  await attach(() => publish(ids), "alpha");
  await platform("Linux x86_64");
  await cycle("Control+Alt+BracketRight", "gamma");
  await cycle("Control+Alt+BracketRight", "omega");
  await cycle("Control+Alt+BracketRight", "alpha");
  await cycle("Control+Alt+BracketLeft", "omega");
  await platform("MacIntel");
  await cycle("Meta+Shift+BracketRight", "alpha");
  await cycle("Meta+Shift+BracketLeft", "omega");
  await cycle("Meta+Shift+BracketLeft", "gamma");
  await hide();
  await attach(open, "gamma");
  assert.equal(requests.slice(start).some(({ tag }) => tag === "terminal.write"), false);
  console.log("OK  Terminal: both default key pairs wrap in visible order, refocus and remember without PTY input");

  await platform("Win32");
  const count = shells.attaches.length;
  assert.equal(await dispatch(input, { isComposing: true }), false);
  assert.equal(await dispatch(input, { keyCode: 229 }), false);
  assert.equal(await dispatch(input, { modifierAltGraph: true }), false);
  assert.equal(await dispatch(input, { repeat: true }), true);
  assert.equal(await dispatch(input, { ctrlKey: false, altKey: false, metaKey: true, shiftKey: true }), false);
  await input.dispatchEvent("compositionstart", { data: "" });
  assert.equal(await dispatch(input, {}), false);
  await input.dispatchEvent("compositionend", { data: "" });
  await composer.focus();
  assert.equal(await dispatch(input, {}), false);
  assert.equal(await dispatch(composer, {}), false);
  await hide();
  assert.equal(await dispatch(composer, {}), false);
  await streams.config();
  assert.equal(shells.attaches.length, count);
  await attach(open, "gamma");
  await publish(["gamma"]);
  await page.waitForFunction(() => document.querySelector(".terminal select")?.options.length === 1);
  assert.equal(await dispatch(input, {}), false);
  await streams.config();
  assert.equal(shells.attaches.length, count + 1);
  assert.equal(await select.inputValue(), "gamma");
  assert.equal(requests.slice(start).some(({ tag }) => tag === "terminal.write"), false);
  console.log("OK  Terminal: no cycling from IME/AltGr, held key, wrong platform, blur, hidden panel or single tab");

  // Plain text and the old non-Alt shell control combinations are not shortcuts.
  await publish(ids);
  await page.waitForFunction(() => document.querySelector(".terminal select")?.options.length === 3);
  for (const [keys, text] of [["BracketLeft", "["], ["BracketRight", "]"],
    ["Control+BracketLeft", "\x1b"], ["Control+BracketRight", "\x1d"]]) {
    await Promise.all([next("write:" + text), input.press(keys)]);
  }
  await streams.config();
  assert.equal(requests.slice(start).filter(({ tag }) => tag === "terminal.write").length, 4);
  assert.equal(shells.attaches.length, count + 1);
  assert.equal(await select.inputValue(), "gamma");
  await platform(original);
  console.log("OK  Terminal: ordinary brackets and Ctrl+[ / Ctrl+] remain literal and shell control input");
}
