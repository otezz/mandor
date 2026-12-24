// Puts the built page where Mandor's own build picks it up, compressed:
//   bun native/web/pack.ts <folder>
import { mkdir, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { brotliCompress, constants } from "node:zlib";

const from = process.argv[2];
if (!from) throw new Error("Which folder? The last line of build.sh says it.");
const to = join(import.meta.dir, "dist");
const compress = promisify(brotliCompress);

const all = await Array.fromAsync(new Bun.Glob("**/*").scan(from));
const files = all.filter((f) => !f.endsWith(".d.ts") && f !== "assets.json");
if (!files.includes("index.html")) throw new Error(`No page in ${from}`);

await rm(to, { recursive: true, force: true });
const sizes = await Promise.all(
  files.map(async (file) => {
    const plain = await Bun.file(join(from, file)).bytes();
    const packed = await compress(plain, {
      params: {
        [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY,
        [constants.BROTLI_PARAM_LGWIN]: constants.BROTLI_MAX_WINDOW_BITS,
        [constants.BROTLI_PARAM_SIZE_HINT]: plain.length,
      },
    });
    const out = join(to, `${file}.br`);
    await mkdir(dirname(out), { recursive: true });
    await Bun.write(out, packed);
    return packed.length;
  }),
);
const total = sizes.reduce((sum, size) => sum + size, 0);
console.log(`${files.length} files, ${(total / 1e6).toFixed(1)} MB, in ${to}`);
