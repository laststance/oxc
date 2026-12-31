/**
 * Records which options Prettier finds for a file in random projects, and whether it ignores the file.
 *
 * `node record-prettier-config.mjs [--count 400] [--seed 1]` prints one project per line. The test in
 * `utils/prettier_config.rs` reads the output from
 * `crates/oxc_linter/eslint_parity_files/prettier-config.jsonl`, or from the file that
 * `PRETTIER_CONFIG_CASES` names. Run it after Prettier gets another version.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const prettier = createRequire(join(import.meta.dirname, "node_modules/eslint-plugin-prettier/package.json"))("prettier");
const args = process.argv.slice(2);
const flag = (name, fallback) => (args.includes(name) ? Number(args[args.indexOf(name) + 1]) : fallback);

let state = flag("--seed", 1);
/** The same seed gives the same projects, so the file only changes on purpose. */
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
};
const chance = (share) => random() < share;
const pick = (from) => from[Math.floor(random() * from.length)];
const list = (max, item) => Array.from({ length: 1 + Math.floor(random() * max) }, item);

const FILES = ["a.js", "src/a.js", "src/b.test.ts", "src/deep/c.tsx", "src/.hidden/d.js", "lib/[id]/e.js", "node_modules/f.js", "src/a b.js", "docs/a.d.ts"];
const FOLDERS = ["", "src", "src/deep", "lib"];
const GLOBS = ["*.js", "**/*.js", "*.ts", "*.{js,ts}", "src/**", "src/*.js", "src/**/*.tsx", "*.test.ts", "**/*.test.*", "a.js", "src/a.js", "./src/a.js", "/src/a.js", "!(*.d).ts", "*", "**", ".hidden/**", "**/.hidden/*", "[ab].js", "?.js", "*.d.ts", "lib/**/e.js", "!a.js", "{src,lib}/**/*.js", "src", "deep/*", "*.jsx?", "+(a|b).js"];
const OPTIONS = { semi: [true, false], singleQuote: [true, false], tabWidth: [2, 4, 8], printWidth: [80, 100, 120], trailingComma: ["all", "es5", "none"], endOfLine: ["lf", "auto"], useTabs: [true, false], arrowParens: ["avoid", "always"] };
const options = () => Object.fromEntries(list(3, () => pick(Object.keys(OPTIONS))).map((name) => [name, pick(OPTIONS[name])]));

const config = () => ({
  ...(chance(0.2) && { $schema: "https://json.schemastore.org/prettierrc" }),
  ...options(),
  ...(chance(0.6) && {
    overrides: list(3, () => ({
      files: chance(0.5) ? pick(GLOBS) : list(3, () => pick(GLOBS)),
      ...(chance(0.3) && { excludeFiles: chance(0.5) ? pick(GLOBS) : list(2, () => pick(GLOBS)) }),
      ...(chance(0.95) && { options: options() }),
    })),
  }),
});

const toToml = ({ overrides = [], ...rest }) => {
  const lines = (values) => Object.entries(values).map(([key, value]) => `${key} = ${JSON.stringify(value)}\n`).join("");
  return lines(rest) + overrides.map(({ options: values, ...entry }) => `[[overrides]]\n${lines(entry)}${values ? `[overrides.options]\n${lines(values)}` : ""}`).join("");
};
const toYaml = ({ overrides, ...rest }) =>
  `# A comment\n${Object.entries(rest).map(([key, value]) => `${key}: ${typeof value === "string" && !value.includes(":") ? value : JSON.stringify(value)}\n`).join("")}` +
  (overrides ? `overrides:\n${overrides.map((entry) => `  - files: ${JSON.stringify(entry.files)}\n${entry.excludeFiles ? `    excludeFiles: ${JSON.stringify(entry.excludeFiles)}\n` : ""}${entry.options ? `    options:\n${Object.entries(entry.options).map(([key, value]) => `      ${key}: ${value}\n`).join("")}` : ""}`).join("")}` : "");
const toJson5 = (value) => `// A comment\n${JSON.stringify(value, null, 2).replace(/"(\w+)":/g, "$1:").replaceAll('"', "'").replace(/\n(\s*)\}/g, ",\n$1}").replace(/([{[,])\s*,/g, "$1")}\n`;

/** Name and content of one config file. */
const configFile = () => {
  const value = config();
  return pick([
    () => [".prettierrc", JSON.stringify(value)],
    () => [".prettierrc", toYaml(value)],
    () => [".prettierrc.json", `\uFEFF${JSON.stringify(value, null, 2)}`],
    () => [".prettierrc.yml", toYaml(value)],
    () => [".prettierrc.yaml", toYaml(value)],
    () => [".prettierrc.toml", toToml(value)],
    () => [".prettierrc.json5", toJson5(value)],
    () => ["package.json", JSON.stringify({ name: "x", ...(chance(0.7) && { prettier: value }) })],
    () => ["package.yaml", `name: x\n${chance(0.7) ? `prettier: ${JSON.stringify(value)}\n` : ""}`],
    () => [".prettierrc", pick(["", "# nothing\n", "{", "a: 1\na: 2\n", "true\n", "3\n"])],
    () => ["package.json", pick(["{", "[]", '{"prettier": null}'])],
  ])();
};

const PROPERTIES = ["indent_style = space", "indent_style = tab", "indent_style=Tab", "indent_size = 2", "indent_size = 4", "indent_size = tab", "tab_width = 8", "tab_width = 3", "max_line_length = 100", "max_line_length = off", "end_of_line = lf", "end_of_line = CRLF", "quote_type = single", "quote_type = double", "Indent_Size = 6", "indent_size = unset", "insert_final_newline = true", "# comment", "; comment", ""];
const SECTIONS = ["*", "*.js", "*.{js,ts}", "src/**", "src/**.js", "/src/*.js", "**/*.ts", "{a,b}.js", "[ab].js", "lib/**", "../x", "*.{ts,tsx}", "a b.js", "deep/*", "src/{a,b}*", "**", "?.js", "{1..3}.js"];
const editorConfig = () => {
  const head = chance(0.4) ? `${pick(["root = true", "root = false", "Root=true"])}\n` : "";
  const broken = chance(0.05) ? "broken line\n" : "";
  return head + list(3, () => `[${pick(SECTIONS)}]\n${list(4, () => `${pick(PROPERTIES)}\n`).join("")}`).join("") + broken;
};

const IGNORED = ["*.js", "src", "src/", "/a.js", "/src/a.js", "!src/a.js", "**/deep", "deep/", "# comment", "", "*.test.ts", "node_modules", "!node_modules", "src/*", "!*.tsx", "lib/**", "a b.js", "[ab].js", "docs/*.d.ts", "\\#x", "src/**/c.tsx "];

for (let count = flag("--count", 400); count > 0; count--) {
  const files = {};
  for (const folder of FOLDERS) {
    if (chance(0.35)) {
      const [name, content] = configFile();
      files[join(folder, name)] = content;
    }
    if (chance(0.25)) files[join(folder, ".editorconfig")] = editorConfig();
  }
  if (chance(0.5)) files[".prettierignore"] = list(4, () => pick(IGNORED)).join(chance(0.2) ? "\r\n" : "\n");
  // `prettier` reads this one only if a setting names it
  if (chance(0.2)) files["other/.ignore"] = pick(["../src", "*.js", "../a.js"]);
  const settings = pick([{}, {}, {}, { withNodeModules: true }, { ignorePath: "other/.ignore" }, { ignorePath: [".prettierignore", "other/.ignore"] }, { ignorePath: null }]);
  const root = mkdtempSync(join(realpathSync(tmpdir()), "prettier-config-"));
  mkdirSync(join(root, ".git"));
  for (const [name, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), content);
  }
  process.chdir(root);
  const file = pick(FILES);
  const answer = {};
  try {
    const found = await prettier.resolveConfig(join(root, file), { editorconfig: true });
    // JSON has no `Infinity`. The Rust side has this number instead
    answer.options = found && Object.fromEntries(Object.entries(found).map(([key, value]) => [key, value === Number.POSITIVE_INFINITY ? 2 ** 32 - 1 : value]));
  } catch {
    answer.broken = true;
  }
  answer.ignored = (await prettier.getFileInfo(join(root, file), { resolveConfig: false, withNodeModules: false, ignorePath: ".prettierignore", ...settings })).ignored;
  process.chdir(tmpdir());
  rmSync(root, { recursive: true });
  console.log(JSON.stringify({ files, file, settings, ...answer }));
}
