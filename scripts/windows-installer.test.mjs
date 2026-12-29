import { test } from "node:test";
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const template = readFileSync(resolve("app/src-tauri/windows/installer.nsi"), "utf8");
const code = template.split(/\r?\n/).filter((line) => !/^\s*;/.test(line)).join("\n");

// makensis keeps a solid installer's whole payload uncompressed in a data block of at most
// 2 GiB, and the shipped runtime is larger than that.
test("the Windows installer compresses each file on its own, not as one solid block", () => {
  const compressors = code.match(/^\s*SetCompressor\b.*$/gim) ?? [];
  assert.ok(compressors.length > 0, "the template sets a compressor");
  for (const line of compressors) assert.doesNotMatch(line, /\/SOLID\b/i);
});
