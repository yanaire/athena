import * as std from "qjs:std";

const grant = JSON.parse(std.loadFile("/workspace/grant.json"));
const call = async ({ id, version, hash, args }) => {
  std.out.puts(JSON.stringify({ type: "call", id, version, hash, args }) + "\n");
  std.out.flush();
  const frame = std.in.getline();
  if (frame === null) throw new Error("The approved host closed the Code Mode session.");
  return JSON.parse(frame).value;
};

const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
const source = std.loadFile("/workspace/source.txt");
const work = new AsyncFunction("call", "tools", "inputs", source);
const value = await work(call, grant.tools, grant.inputs);
std.out.puts(JSON.stringify({ type: "done", value: value ?? null }) + "\n");
std.out.flush();
