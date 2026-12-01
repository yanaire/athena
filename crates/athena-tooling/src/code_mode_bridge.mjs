import * as std from "qjs:std";

const grant = JSON.parse(std.loadFile("/workspace/grant.json"));
const send = (frame) => {
  std.out.puts(JSON.stringify(frame) + "\n");
  std.out.flush();
};
const receive = () => {
  const frame = std.in.getline();
  if (frame === null) throw new Error("The approved host closed the Code Mode session.");
  return JSON.parse(frame).value;
};
const fields = ({ id, version, hash, args }) => ({ id, version, hash, args });
const call = async (request) => {
  send({ type: "call", ...fields(request) });
  return receive();
};
globalThis.callBatch = async (requests) => {
  if (!Array.isArray(requests)) throw new TypeError("Expected an array of Code Mode calls.");
  const calls = requests.map(fields);
  send({ type: "callBatch", calls });
  return calls.map(receive);
};

const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
const source = std.loadFile("/workspace/source.txt");
const work = new AsyncFunction("call", "tools", "inputs", source);
const value = await work(call, grant.tools, grant.inputs);
send({ type: "done", value: value ?? null });
