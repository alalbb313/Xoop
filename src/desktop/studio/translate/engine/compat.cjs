// Node supplies WebAssembly where the native translation module is unavailable.
// The parent verifies and streams the exact npm tarball, then a JSON request.
// Offsets are fixed for this digest. No npm install, file extraction, worker
// script lookup or network access takes place in the child.
const fs = require("node:fs"), vm = require("node:vm");
const input = fs.readFileSync(0);
const bytes = require("node:zlib").gunzipSync(input.subarray(0, 1852075));
const {models, text} = JSON.parse(input.toString("utf8", 1852075));
const glue = bytes.toString("utf8", 512, 512 + 80474);
const api = bytes.toString("utf8", 82944, 82944 + 17191);
const wasm = bytes.subarray(144896, 144896 + 5174294);
global.self = {
  location: new URL("file:///worker/"),
  fetch: async () => new Response(wasm, {headers: {"Content-Type": "application/wasm"}}),
  importScripts: () => vm.runInThisContext(glue),
  addEventListener() {}
};
const translator = vm.runInThisContext(api + "\nworker");
async function run() {
  await translator.initialize({});
  const tags = [];
  for (const {from, to, files} of models) {
    const tag = {from, to};
    const vectors = files.map(file => {
      const buf = fs.readFileSync(file.path);
      if (require("node:crypto").createHash("sha256").update(buf).digest("hex") !== file.hash)
        throw new Error("model mismatch");
      return buf;
    });
    const model = vectors.shift();
    const shortlist = files[1].lex ? vectors.shift() : new ArrayBuffer(0);
    translator.loadTranslationModel(tag, {model, shortlist, vocabs: vectors});
    tags.push(tag);
  }
  const texts = text.split("\n").map(line => ({text: line.trim(), html:false, qualityScores:false}));
  const output = translator.translate({models: tags, texts});
  process.stdout.write(output.map(r => r.target.text.replace(/[\n\r]/g, " ")).join("\n"));
}
run().catch(() => { process.exitCode = 1; });
