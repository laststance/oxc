/**
 * The files that the tests of a package read, and one name for the folder they are in.
 *
 * Rules of the import plugins resolve and parse other files. Their fixtures are in
 * `crates/oxc_linter/eslint_parity_files/<package>/`, so the original, `compare.mjs` and
 * `cargo test` all read the same ones. No parent folder is called `src` or `fixtures`, because
 * patterns in options match those. Cases name that folder `/recorded-files`, because its real path differs
 * between machines.
 */
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { basename, dirname, join, resolve, sep } from "node:path";

/** What a case calls the folder of its package. Some tests write the path in capitals. */
export const FILES_ROOT = "/recorded-files";
const FILES_ROOT_IN_CAPITALS = FILES_ROOT.toUpperCase();

/**
 * Replaces the real path of the folder with its recorded name in a text.
 *
 * A relative path to the root of the disk, as in `../../../../../../../../../a`, has as many steps as
 * the folder is deep. It gets the steps that it has from the recorded name.
 */
export const withoutRealPaths = (text, folder) => text.replaceAll(folder, FILES_ROOT).replaceAll(folder.toUpperCase(), FILES_ROOT_IN_CAPITALS)
  .replaceAll("../".repeat(folder.split(sep).length - 1), "../");

/**
 * Takes the folder of the checkout out of a text, whichever checkout and computer wrote it.
 *
 * A path into a clone keeps `/tasks/eslint_parity/originals/…`, and `typedRootOf` finds the clone from
 * there. The files of a package get their recorded name. The repository is public, so no committed file
 * may hold more of a path. A test in `tests.rs` checks that.
 */
export const withoutCheckout = (text) => /eslint_parity/i.test(text)
  ? text.replaceAll(/(?:\/[^/\s"'`\\]+)+(?=\/tasks\/eslint_parity\/originals\/)/g, "")
    .replaceAll(/(?:\/[^/\s"'`\\]+)+\/crates\/oxc_linter\/eslint_parity_files\/[^/\s"'`\\]+/g, FILES_ROOT)
    .replaceAll(/(?:\/[^/\s"'`\\]+)+\/CRATES\/OXC_LINTER\/ESLINT_PARITY_FILES\/[^/\s"'`\\]+/g, FILES_ROOT_IN_CAPITALS)
  : text;

/**
 * Keeps a program that the original tests lack. `run-original.mjs` treats it like a recorded test.
 *
 * `property.mjs`, `kill-mutants.mjs` and `add-case.mjs` call it.
 *
 * @param name - npm name of the original plugin.
 * @param testCase - Rule, code, options, settings and language of the program.
 * @param from - The script that found it.
 */
export function addCounterexample(name, testCase, from) {
  const { id: _id, kind: _kind, from: _from, ...identity } = JSON.parse(withoutCheckout(JSON.stringify(testCase)));
  const id = createHash("sha256").update(JSON.stringify(identity)).digest("hex").slice(0, 16);
  const folder = join(import.meta.dirname, "counterexamples");
  mkdirSync(folder, { recursive: true });
  appendFileSync(join(folder, `${name.replace("/", "__")}.jsonl`), `${JSON.stringify({ id, ...identity, kind: "linter", from })}\n`);
}

const ORIGINALS = JSON.parse(readFileSync(join(import.meta.dirname, "originals.json"), "utf8"));
const FOLDERS = join(import.meta.dirname, "../../crates/oxc_linter/eslint_parity_files");

/**
 * @param name - npm name of the original plugin.
 * @returns The folder, or `undefined` for a package whose tests read no files.
 */
export const filesFolderOf = (name) => (ORIGINALS[name]?.files ? join(FOLDERS, name) : undefined);

/** Folder of the fixtures in it, where `filesFolderOf` also holds the packages they import. */
export const fixturesOf = (name) => join(FOLDERS, name, ORIGINALS[name].files);

/** Replaces the recorded name of the folder with its real path, anywhere in a JSON value. */
export const withRealPaths = (value, folder) => JSON.parse(JSON.stringify(value).replaceAll(FILES_ROOT, folder).replaceAll(FILES_ROOT_IN_CAPITALS, folder.toUpperCase()));

/**
 * Whether the code names a file with another casing than on disk.
 *
 * The original reports it only where the file system ignores casing, so `cargo test` leaves these
 * cases out on Linux, as the original's own tests do.
 */
export function ignoresCasing({ code, filename, settings }, folder) {
  const start = dirname(resolve(folder, filename ?? "file.js"));
  const relative = Array.from(withRealPaths(code, folder).matchAll(/["'`]([./][^"'`\n]*)["'`]/g), ([, specifier]) => resolve(start, specifier.replace(/\?.*/, "")));
  // A resolver can look for plain names in folders that the settings give
  const searched = ["import", "import-x"].flatMap((plugin) => settings?.[`${plugin}/resolver`]?.node?.paths ?? []);
  const named = searched.flatMap((path) => Array.from(code.matchAll(/["'`]([^./"'`\n][^"'`\n]*)["'`]/g), ([, specifier]) => resolve(folder, path, specifier)));
  return [...relative, ...named].some((path) => {
    // Outside of the folder, `/users/1` in a URL would look like `/Users` of a Mac
    if (!path.toLowerCase().startsWith(`${folder.toLowerCase()}/`)) return false;
    const spellingsIn = (parent) => (existsSync(parent) ? readdirSync(parent) : []).flatMap((name) => [name, name.replace(/\.[^.]+$/, "")]);
    // The path of the folder can be in capitals, and Linux then finds nothing in it
    const inside = folder + path.slice(folder.length);
    if (inside !== path && spellingsIn(dirname(inside)).includes(basename(inside))) return true;
    for (let current = inside; current.startsWith(`${folder}/`); current = dirname(current)) {
      const spellings = spellingsIn(dirname(current));
      const isSame = (name) => name.toLowerCase() === basename(current).toLowerCase();
      if (!spellings.includes(basename(current)) && spellings.some(isSame)) return true;
    }
    return false;
  });
}

/**
 * Names the folder in a report as the case does.
 *
 * `lint-original.mjs` calls it. A path in the code also moves every column behind it.
 *
 * @param code - The code with real paths, as the rule saw it.
 */
export function withRecordedPaths(reports, code, folder) {
  const lines = code.split(/\r\n|[\r\n\u2028\u2029]/u);
  const column = (line, at) => at - (folder.length - FILES_ROOT.length) * ((lines[line - 1] ?? "").slice(0, at - 1).toLowerCase().split(folder.toLowerCase()).length - 1);
  return JSON.parse(withoutRealPaths(JSON.stringify(reports.map((report) => ({
    ...report,
    column: column(report.line, report.column),
    ...(report.endLine !== undefined && { endColumn: column(report.endLine, report.endColumn) }),
  }))), folder));
}
