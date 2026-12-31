/**
 * Copies the fixtures of an original's tests to `eslint_parity_files/<package>/`, where the cases run.
 *
 * `node copy-case-files.mjs [package]`. Run it before `record-tests.mjs` when the version of an
 * original with `files` in `originals.json` changes, or after a change in `own-case-files/`.
 * `record-tests.mjs` adds what tests write.
 */
import { cpSync, mkdirSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { filesFolderOf } from "./case-files.mjs";

const ROOT = import.meta.dirname;
const ORIGINALS = JSON.parse(readFileSync(join(ROOT, "originals.json"), "utf8"));
const only = process.argv[2];

/** Large files that no rule test reads. */
const UNUSED = /yarn-pnp\/(\.yarn|yarn\.lock)|\/\.npmrc$/;

/** Test files that lie between the fixtures. The recorder runs them from the clone. */
const TEST_FILES = { "@next/eslint-plugin-next": /\.test\.ts$/, "eslint-plugin-prettier": /\/prettier\.mjs$/ };

/** Files above the fixtures that a rule looks for, such as a config in the root of the repository. */
const ROOT_FILES = { "eslint-plugin-prettier": [".editorconfig", ".prettierignore", ".prettierrc"] };

/** A Prettier plugin for one more language, reduced to the list that Prettier picks a parser from. */
const prettierPlugin = (languages) => ({ "index.js": `module.exports = { languages: ${JSON.stringify(languages)} };\n` });

/**
 * Packages that the tests expect in `node_modules`, reduced to what a rule can see of them.
 *
 * The real ones are large, and only their names, entry points and exports matter.
 */
const PACKAGES = {
  "eslint-plugin-import": {
    "babel-register": { "index.js": "module.exports = {};\n" },
    chai: { "index.js": "module.exports = {};\n" },
    debug: { "index.js": "module.exports = {};\n", "node.js": "module.exports = {};\n" },
    doctrine: { "index.js": "module.exports = {};\n" },
    eslint: { "index.js": "module.exports = {};\n" },
    glob: { "index.js": "module.exports = {};\n" },
    lodash: { "index.js": "module.exports = {};\n" },
    "lodash.isarray": { "index.js": "module.exports = {};\n" },
    redux: {
      "package.json": { main: "lib/index.js", module: "es/index.js" },
      "lib/index.js": "module.exports = {};\n",
      "es/index.js": "export function createStore() {}\nexport function compose() {}\n",
    },
    typescript: { "index.js": "module.exports = {};\n", "index.d.ts": "declare namespace ts {\n  function createProgram(): void;\n}\nexport = ts;\n" },
  },
  "eslint-plugin-import-x": {
    "@babel/core": { "index.js": "module.exports = {};\n" },
    "@types/json-schema": { "package.json": { main: "", types: "index.d.ts" }, "index.d.ts": "export interface JSONSchema4 {}\n" },
    "@1stg/tsconfig": { "node.json": '{\n  "compilerOptions": {\n    "allowSyntheticDefaultImports": true,\n    "esModuleInterop": true,\n    "module": "CommonJS",\n    "moduleResolution": "Node",\n    "resolveJsonModule": true\n  }\n}\n' },
    "comment-parser": { "index.js": "module.exports = {};\n" },
    debug: { "index.js": "module.exports = {};\n", "src/node.js": "module.exports = {};\n" },
    eslint: { "index.js": "module.exports = {};\n" },
    "eslint-plugin-import-x": { "index.js": "export const importX = {};\nexport default importX;\n" },
    jest: { "index.js": "module.exports = {};\n" },
    "klaw-sync": { "index.js": "module.exports = klawSync;\nfunction klawSync() {}\n" },
    lodash: { "index.js": "module.exports = {};\n" },
    glob: { "index.js": "module.exports = {};\n" },
    redux: {
      "package.json": { main: "lib/index.js", module: "es/index.js" },
      "lib/index.js": "module.exports = {};\n",
      "es/index.js": "export function createStore() {}\nexport function compose() {}\n",
    },
    typescript: { "index.js": "module.exports = {};\n", "index.d.ts": "declare namespace ts {\n  function createProgram(): void;\n}\nexport = ts;\n" },
  },
  // Its `.prettierrc` names these. None of them changes how JavaScript or TypeScript is formatted.
  "eslint-plugin-prettier": {
    "@prettier/plugin-pug": prettierPlugin([{ name: "Pug", parsers: ["pug"], extensions: [".jade", ".pug"] }]),
    // It only adds to the parser of `package.json`
    "prettier-plugin-pkg": prettierPlugin([]),
    "prettier-plugin-svelte": prettierPlugin([{ name: "svelte", parsers: ["svelte"], extensions: [".svelte"] }]),
  },
};

const ODD_NEXT = "test/unit/eslint-plugin-next/with-odd-folders";

/**
 * Files that replace one of the original's, or that its tests lack.
 *
 * `no-unused-modules` needs a config file to exist, but does not use what it says. The original one
 * loads packages.
 */
const REPLACED = {
  "eslint-plugin-import": { "tests/files/.eslintrc.js": "module.exports = { root: true };\n" },
  "eslint-plugin-import-x": { "test/fixtures/.eslintrc.js": "module.exports = { root: true };\n" },
  // Folder and file names that `no-html-link-for-pages` treats apart
  "@next/eslint-plugin-next": {
    [`${ODD_NEXT}/file.js`]: "",
    [`${ODD_NEXT}/site/app/page.js`]: "",
    [`${ODD_NEXT}/#sharp/pages/hash.js`]: "",
    [`${ODD_NEXT}/.hidden/pages/secret.js`]: "",
    [`${ODD_NEXT}/app/(..)photo/[id].js`]: "",
    [`${ODD_NEXT}/app/(group)/grouped/[id].js`]: "",
    [`${ODD_NEXT}/app/layout.js`]: "",
    [`${ODD_NEXT}/app/page/list/[id].js`]: "",
    [`${ODD_NEXT}/app/route.js`]: "",
    [`${ODD_NEXT}/plain/app/layout.js`]: "",
  },
};

/** Packages that the original links into `node_modules` from its own fixtures, and two of `own-case-files/`. */
const LINKS = {
  "eslint-plugin-import": { "@test-scope/some-module": "tests/files/symlinked-module", "own-one": "own-files/repo/packages/one", "own-two": "own-files/repo/packages/two" },
  "eslint-plugin-import-x": { "@test-scope/some-module": "test/fixtures/symlinked-module", "own-one": "own-files/repo/packages/one", "own-two": "own-files/repo/packages/two" },
};

for (const [name, { files }] of Object.entries(ORIGINALS)) {
  if (!files || (only && only !== name)) continue;
  const clone = join(ROOT, "originals", name.replace("/", "__"));
  const folder = filesFolderOf(name);
  rmSync(folder, { recursive: true, force: true });
  cpSync(join(clone, files), join(folder, files), { recursive: true, verbatimSymlinks: true, filter: (path) => !UNUSED.test(path) && !TEST_FILES[name]?.test(path) });
  // Not every repository spells the license file the same way
  for (const file of readdirSync(clone).filter((entry) => /^(licen[sc]e|package\.json$)/i.test(entry))) cpSync(join(clone, file), join(folder, file));
  for (const file of ROOT_FILES[name] ?? []) cpSync(join(clone, file), join(folder, file));
  for (const [file, text] of Object.entries(REPLACED[name] ?? {})) {
    mkdirSync(dirname(join(folder, file)), { recursive: true });
    writeFileSync(join(folder, file), text);
  }
  for (const [module, contents] of Object.entries(PACKAGES[name] ?? {})) {
    const { "package.json": manifest = { main: "index.js" }, ...rest } = contents;
    for (const [file, text] of Object.entries({ "package.json": `${JSON.stringify({ name: module, version: "0.0.0", ...manifest }, null, 2)}\n`, ...rest })) {
      const path = join(folder, "node_modules", module, file);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, text);
    }
  }
  for (const [module, target] of Object.entries(LINKS[name] ?? {})) {
    const path = join(folder, "node_modules", module);
    mkdirSync(dirname(path), { recursive: true });
    symlinkSync(relative(dirname(path), join(folder, target)), path);
  }
  // Files that the tests of the import plugins lack, for cases of `add-case.mjs`
  if (name in LINKS) cpSync(join(ROOT, "own-case-files"), folder, { recursive: true, verbatimSymlinks: true });
  console.log(`copied ${folder}`);
}
