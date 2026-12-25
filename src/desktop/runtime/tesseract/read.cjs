// Run the pinned, self-contained LSTM core without a package manager or worker.
// The image is one gray byte per pixel on stdin. The only output is local TSV.
const fs = require("node:fs");
const [core, w, h, psm, languages, ...models] = process.argv.slice(1);

async function read() {
    const tess = await require(core)({print() {}, printErr() {}});
    const names = languages.split("+");
    for (const [i, name] of names.entries()) {
        tess.FS.writeFile(name + ".traineddata", fs.readFileSync(models[i]));
    }
    const api = new tess.TessBaseAPI();
    if (api.Init(null, languages, 1) !== 0) throw new Error();
    const width = Number(w), height = Number(h);
    const pixels = fs.readFileSync(0);
    if (pixels.length !== width * height) throw new Error();
    const ptr = tess._malloc(pixels.length);
    if (!ptr) throw new Error();
    try {
        tess.HEAPU8.set(pixels, ptr);
        api.SetImage(ptr, width, height, 1, width);
        api.SetPageSegMode(Number(psm));
        if (api.Recognize(null) !== 0) throw new Error();
        process.stdout.write(api.GetTSVText(0));
    } finally {
        api.End();
        tess.destroy(api);
        tess._free(ptr);
    }
}
read().catch(() => { process.exitCode = 1; });
