/**
 * The files that the tests of a package read, and one name for the folder they are in.
 *
 * Rules of the import plugins resolve and parse other files. Their fixtures are in
 * `crates/oxc_linter/eslint_parity_files/<package>/`, so the original, `compare.mjs` and
 * `cargo test` all read the same ones. No parent folder is called `src` or `fixtures`, because
 * patterns in options match those. Cases name that folder `/recorded-files`, because its real path differs
 * between machines.
 */
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

/** What a case calls the folder of its package. Some tests write the path in capitals. */
export const FILES_ROOT = "/recorded-files";
const FILES_ROOT_IN_CAPITALS = FILES_ROOT.toUpperCase();

/** Replaces the real path of the folder with its recorded name in a text. */
export const withoutRealPaths = (text, folder) => text.replaceAll(folder, FILES_ROOT).replaceAll(folder.toUpperCase(), FILES_ROOT_IN_CAPITALS);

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
export function ignoresCasing({ code, filename }, folder) {
  const start = dirname(resolve(folder, filename ?? "file.js"));
  return Array.from(withRealPaths(code, folder).matchAll(/["'`]([./][^"'`\n]*)["'`]/g), ([, specifier]) => resolve(start, specifier)).some((path) => {
    // Outside of the folder, `/users/1` in a URL would look like `/Users` of a Mac
    for (let current = path; current.startsWith(`${folder}/`); current = dirname(current)) {
      const names = existsSync(dirname(current)) ? readdirSync(dirname(current)) : [];
      const spellings = names.flatMap((name) => [name, name.replace(/\.[^.]+$/, "")]);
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
