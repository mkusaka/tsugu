import fs from "node:fs";
import create from "./ibus-runtime.mjs";
import * as p from "@ibus-web/protocol";
const spec = JSON.parse(fs.readFileSync("package/dist/manifest.json"));
const rt = await create({
  wasmMemory: new WebAssembly.Memory({
    initial: 6144,
    maximum: 32768,
    shared: true,
  }),
  ibuswebEngineThreads: 1,
});
const checked = (x) => {
  if (x < 0) throw Error("runtime returned " + x);
  return x;
};
const str = (s) => {
  const b = Buffer.from(s + "\0");
  const addr = rt._malloc(b.length);
  rt.HEAPU8.set(b, addr);
  return addr;
};
const wake = rt._malloc(4);
new Uint32Array(rt.HEAPU8.buffer)[wake >> 2] = 0;
checked(rt._ibusweb_runtime_init(wake));
const dir = (s) => {
  try {
    rt.FS.mkdir(s);
  } catch {}
};
const file = (name, data) => {
  const dest = str(name);
  const fd = checked(rt._creat(dest, 420));
  const ptr = rt._malloc(data.length);
  rt.HEAPU8.set(data, ptr);
  checked(rt._write(fd, ptr, data.length));
  rt._close(fd);
  rt._free(ptr);
  return dest;
};
for (const item of spec.data) {
  const root = "data/" + item.storePath.split("/").at(-1);
  const names = item.storePath.split("/");
  for (let n = 2; n <= names.length; ++n) dir(names.slice(0, n).join("/"));
  for (const rel of fs.readdirSync(root, { recursive: true })) {
    const target = item.storePath + "/" + rel;
    if (fs.statSync(root + "/" + rel).isDirectory()) dir(target);
    else file(target, fs.readFileSync(root + "/" + rel));
  }
}
dir("/user");
checked(rt._setenv(str("HOME"), str("/user"), 1));
checked(
  rt._setenv(str("GSETTINGS_SCHEMA_DIR"), str(spec.settingsSchemaDir), 1),
);
let current = "",
  composed = "";
const inbox = rt._malloc(65536),
  length = rt._malloc(4);
function request(ic, req) {
  const b = p.encodeRequest(ic, req);
  rt.HEAPU8.set(b, inbox);
  checked(rt._ibusweb_dispatch(inbox, b.length));
  rt._ibusweb_pump();
  const ptr = rt._ibusweb_output_peek(length);
  const n = new Uint32Array(rt.HEAPU8.buffer)[length >> 2],
    out = rt.HEAPU8.slice(ptr, ptr + n);
  for (let at = 0; at < n; ) {
    const { size, record: r } = p.decodeRecord(out, at);
    at += size;
    if (r._tag === "Log") console.error(r.message);
    if (r._tag === "CommitText") current += r.text.text;
    if (r._tag === "UpdatePreeditText") composed = r.text.text;
  }
  if (n) rt._ibusweb_output_consume(n);
}
request(
  0,
  new p.Init({
    version: p.PROTOCOL_VERSION,
    userDataWritable: false,
    settings: [],
    patterns: [],
  }),
);
const module = file("/engine.wasm", fs.readFileSync("package/dist/mozc.wasm"));
checked(rt._ibusweb_load_module(module, 0));
const key = (keyval, keycode = 0) => {
  for (const state of [0, 1 << 30])
    request(1, new p.ProcessKeyEvent({ keyval, keycode, state }));
};
for (const line of fs
  .readFileSync(process.argv[2], "utf8")
  .trim()
  .split("\n")) {
  const [id, raw] = line.split("\t");
  current = "";
  composed = "";
  request(1, new p.CreateEngine({ name: "mozc-on" }));
  request(1, new p.SetCapabilities({ capabilities: 47 }));
  request(1, new p.Enable({}));
  request(1, new p.FocusIn({}));
  for (const c of raw) key(c.codePointAt(0));
  const reading = composed;
  key(32, 57);
  key(0xff0d, 28);
  console.log(id + "\t" + current + "\t" + reading);
  request(1, new p.DestroyEngine({}));
}
process.exit(0);
