/**
 * Writes `utils/collation/icu.postcard`: how ICU sorts the letters of every language.
 *
 * Usage: node record-collation.mjs. Run it again when Node.js has a new version of ICU, with the version of
 * `icu4x-datagen` that brings the same ICU. That has to be the version of the crate `icu_collator` too. Then
 * `node library-ports.mjs collation` compares the order with Node.js.
 *
 * The data inside of the crate sorts Chinese characters by their numbers. `unihan` sorts them by radical and
 * stroke, as the ICU of Node.js does.
 */
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const VERSION = "2.3.0";
const TARGET = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/utils/collation/icu.postcard");
const MARKERS = [
  ...["Diacritics", "Jamo", "Metadata", "Reordering", "Root", "SpecialPrimaries", "Tailoring"].map((name) => `Collation${name}V1`),
  "NormalizerNfdDataV1",
  "NormalizerNfdTablesV1",
];

const folder = mkdtempSync(join(tmpdir(), "collation-"));
try {
  execFileSync("cargo", ["install", "icu4x-datagen", "--version", VERSION, "--root", folder, "--quiet"], { stdio: "inherit" });
  const options = ["--format", "blob", "--collation-root-han", "unihan", "--locales", "full", ...MARKERS.flatMap((marker) => ["--markers", marker])];
  execFileSync(join(folder, "bin/icu4x-datagen"), [...options, "--overwrite", "--out", TARGET], { stdio: "inherit" });
} finally {
  rmSync(folder, { recursive: true, force: true });
}
