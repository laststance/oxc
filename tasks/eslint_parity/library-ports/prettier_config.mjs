/**
 * Which options Prettier finds for a file, and whether it ignores the file, in the words of
 * `port_cases/prettier_config.rs`.
 *
 * `library-ports.mjs` calls it. Every input is a small project in a temp folder. Oxlint cannot run a
 * config in JavaScript, so no input has one that counts.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const prettier = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-prettier/package.json"))("prettier");

// The YAML parser of Prettier warns about a tag that it does not know
process.emitWarning = () => {};

/** JSON with sorted keys. The order of options has no meaning. */
const inOrder = (value) => {
  if (value === Number.POSITIVE_INFINITY) return "Infinity";
  if (Array.isArray(value)) return `[${value.map(inOrder).join(",")}]`;
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${inOrder(value[key])}`).join(",")}}`;
};

export async function want({ files, file, settings }) {
  const root = mkdtempSync(join(realpathSync(tmpdir()), "prettier-config-"));
  const before = process.cwd();
  try {
    mkdirSync(join(root, ".git"));
    for (const [name, content] of Object.entries(files)) {
      mkdirSync(dirname(join(root, name)), { recursive: true });
      writeFileSync(join(root, name), content);
    }
    process.chdir(root);
    prettier.clearConfigCache();
    // The rule spreads the answer, so `null` is the same as no options
    const options = await prettier.resolveConfig(join(root, file), { editorconfig: true }).then((found) => inOrder(found ?? {}), () => "broken");
    const { ignored } = await prettier.getFileInfo(join(root, file), { resolveConfig: false, withNodeModules: false, ignorePath: ".prettierignore", ...settings });
    return `${options}\n${ignored ? "ignored" : "not ignored"}\n`;
  } finally {
    process.chdir(before);
    rmSync(root, { recursive: true, force: true });
  }
}

const FILES = ["a.js", "src/a.js", "src/b.test.ts", "src/deep/c.tsx", "src/.hidden/d.js", "lib/[id]/e.js", "lib/(x)/e.js", "lib/{y}/e.js", "lib/a?*/e.js", "node_modules/f.js", "src/a b.js", "docs/a.d.ts", "src/A.JS", "x/src/a.js"];
const FOLDERS = ["", "src", "src/deep", "lib", "lib/[id]", "lib/(x)", "lib/{y}", "lib/a?*"];
const GLOBS = ["*.js", "**/*.js", "*.ts", "*.{js,ts}", "src/**", "src/*.js", "src/**/*.tsx", "*.test.ts", "**/*.test.*", "a.js", "src/a.js", "./src/a.js", "././src/a.js", "/src/a.js", "!(*.d).ts", "*", "**", ".hidden/**", "**/.hidden/*", "[ab].js", "?.js", "*.d.ts", "lib/**/e.js", "!a.js", "!!a.js", "!src/*.js", "{src,lib}/**/*.js", "src", "src/", "deep/*", "*.jsx?", "+(a|b).js", "lib/[id]/*.js", "lib/[id]/e.js", "[id]/e.js", "lib/\\[id\\]/*.js", "*.(js|ts)", "**/*.(js|ts)", "(a|b).js", "@(a|b).js", "*(a|b).js", "?(a).js", "*.[jt]s", "*.[!t]s", "*.[^t]s", "[a-c].js", "{a,b}.js", "{a}.js", "*.{js}", "src/{a,b}*", "**.js", "src/**.js", "**/a.js", "**/src/**", "*/a.js", "*/*/c.tsx", "src/**/a.js", "a b.js", "src/a b.js", "A.js", "*.JS", "./*.js", ".\\*.js", "\\*.js", "*.js,*.ts", "src/**/", "**/", "/**/*.js", "*.{j,t}s", "*.{js,ts}x", "[[:alpha:]].js", "a.*", ".*", "*.*", "a", "js", ""];
const OPTIONS = { semi: [true, false], singleQuote: [true, false], tabWidth: [2, 4, 8], printWidth: [80, 100, 120], trailingComma: ["all", "es5", "none"], endOfLine: ["lf", "auto"], useTabs: [true, false], arrowParens: ["avoid", "always"] };

const PROPERTIES = ["indent_style = space", "indent_style = tab", "indent_style=Tab", "indent_size = 2", "indent_size = 4", "indent_size = tab", "tab_width = 8", "tab_width = 3", "max_line_length = 100", "max_line_length = off", "end_of_line = lf", "end_of_line = CRLF", "end_of_line = cr", "quote_type = single", "quote_type = double", "Indent_Size = 6", "INDENT_SIZE = 5", "indent_size = unset", "insert_final_newline = true", "# comment", "; comment", "", "indent_size = 0", "tab_width = 0", "tab_width = -1", "tab_width = 2.0", "tab_width = 2.5", "indent_size = 4.0", "max_line_length = 9007199254740991", "max_line_length = 9007199254740992", "max_line_length = 0", "max_line_length = 1e2", 'indent_style = "tab"', "quote_type = Single", "max_line_length = null", "tab_width = tab", "indent_size =", "  tab_width  =  7  ", "tab_width = 5 = 6", "charset = UTF-8", "tab_width = true"];
const SECTIONS = ["*", "*.js", "*.{js,ts}", "src/**", "src/**.js", "/src/*.js", "/*.js", "**/*.ts", "{a,b}.js", "[ab].js", "lib/**", "../x", "../src/*.js", "../**", "\\../*.js", "*.{ts,tsx}", "a b.js", "deep/*", "src/{a,b}*", "**", "?.js", "{1..3}.js", "", "*.js/", "e.js", "[id]/*.js", "root", "a.js", "#a.js", "!a.js", "\\a.js", "a\\\\.js", "[id]", "{y}/*.js"];
const IGNORED = ["*.js", "src", "src/", "/a.js", "/src/a.js", "!src/a.js", "**/deep", "deep/", "# comment", "", "*.test.ts", "node_modules", "!node_modules", "src/*", "!*.tsx", "lib/**", "a b.js", "[ab].js", "docs/*.d.ts", "\\#x", "src/**/c.tsx ", "a.js\\", "\uFEFFsrc", "../src"];

const project = (files, file = "src/a.js", settings = {}) => ({ files, file, settings });
/** Every way to write one value that a formatter needs as a number. */
const NUMBERS = ["2", "2.0", "4e0", "2.5", "-2", "0", "1e15", "9007199254740991", "9007199254740992"];

export const seeds = () => [
  project({}),
  // What a whole file can hold
  ...["", " ", "null", "false", "true", "0", "3", "0.0", '""', "[]", "{}", "~", "a: 1\na: 2", '{"semi": false, "semi": true}', "---\nsemi: false\n", "semi: false\n---\nsemi: true\n", "semi: false\n...\n", "semi: !!bool false", "tabWidth: !!int 4", "a: !foo b", "a: !foo {b: 1}", "a: !!str 1", "a: !!seq [1]", "a: !!map {b: 1}", "!!map {semi: false}", "!foo {semi: false}", "a: !!null ", "a: &x {semi: false}\nb: *x\n", "tabWidth: 0x10", "tabWidth: 0o10", "tabWidth: 010", "tabWidth: 1_000", "tabWidth: +4", "tabWidth: .5", "tabWidth: 1e1", "printWidth: .inf", "semi: yes", "semi: no", "semi: True", "semi: FALSE", "semi: Null", "semi: ~", "semi:", "? a\n: b", "{", "\tsemi: false", "\n \tsemi: false", "# a\n\tsemi: false", "\t{\"semi\": false}", "\t[]", "\t", "a:\n\tb: 1", "{\n\t\"semi\": false\n}", "{semi: false}", "\uFEFFsemi: false", '\uFEFF{"semi": false}', "a: 2001-01-01", "a: 'it''s'", 'a: "\\u0041\\n"', "a: |\n  text\n", "a: >\n  text\n  more\n", "# nothing", "semi: false # comment", "semi: false\r\ntabWidth: 4\r\n", "<<: {semi: false}\n", "$schema: x\nsemi: false", '{"$schema": "x", "semi": false}', "overrides:", "overrides: {}", "overrides: a", "overrides: 1", "overrides: []", "overrides: [null]", "overrides: [1]", "overrides: [{}]", "overrides: [{options: {semi: false}}]", "overrides: [{files: a.js}]", "overrides: [{files: 1, options: {semi: false}}]", "overrides: [{files: [1, a.js], options: {semi: false}}]", "overrides: [{files: [], options: {semi: false}}]", "overrides: [{files: '', options: {semi: false}}]", "overrides: [{files: a.js, options: null}]", "overrides: [{files: a.js, options: 1}]", "overrides: [{files: [[a.js], b.js], options: {semi: false}}]", "overrides: [{files: [[src/a.js]], options: {semi: false}}]", "overrides: [{files: [[1]], options: {semi: false}}]", "overrides: [{files: a.js, excludeFiles: [[a.js]], options: {semi: false}}]", "overrides: [{files: a.js, excludeFiles: [''], options: {semi: false}}]", "overrides: ''", "overrides: 0", "overrides: false", "overrides: [{files: a.js, excludeFiles: '', options: {semi: false}}]", "overrides: [{files: a.js, excludeFiles: null, options: {semi: false}}]", "overrides: [{files: a.js, excludeFiles: 1, options: {semi: false}}]", "overrides: [{files: a.js, excludeFiles: [], options: {semi: false}}]", "plugins: [a, 'b/c']"]
    .map((content) => project({ ".prettierrc": content })),
  ...["", "null", "0", "false", "3", '"a"', "[]", "{}", '{"semi": false}', '{"semi": false, "semi": true}', '{"semi": false,}', "// a\n{}", '\uFEFF{"semi": false}', '{"overrides": [{"files": "a.js", "options": {"semi": false}}]}'].map((content) => project({ ".prettierrc.json": content })),
  ...["", "null", "0", "{}", "[]", "{semi: false}", "{'semi': false,}", "{semi: false, semi: true}", "// a\n{semi: false} // b", "/* a */ {semi: false}", "{tabWidth: +4}", "{tabWidth: -4}", "{tabWidth: - 4}", "{tabWidth: --4}", "{tabWidth: -true}", "{tabWidth: +true}", "{tabWidth: +'4'}", "{tabWidth: 0x10}", "{tabWidth: .5}", "{tabWidth: 5.}", "{tabWidth: 010}", "{tabWidth: 0b11}", "{tabWidth: 1_0}", "{tabWidth: 4n}", "{tabWidth: Infinity}", "{tabWidth: +Infinity}", "{tabWidth: -Infinity}", "{a: NaN}", "{a: 'x\\\ny'}", "{a: '\\x41\\u0042'}", "{a: [1, [2], 'x',]}", "{a: [,1]}", "{a: [...b]}", "{a: null}", "{a: b}", "{semi}", "{Infinity}", "{NaN}", "{a() {}}", "{get a() { return 1 }}", "{[a]: 1}", "{['a']: 1}", "{1: 2}", "{...a}", "{a: (1)}", "({semi: false})", "{semi: false};", "{a: 1 + 1}", "{a: `x`}", "{a: /x/}", "{$a: 1, _b: 2, é: 3}", "{\\u0061: 1}", "{a: {b: {c: true}}}", "{overrides: [{files: 'a.js', options: {semi: false}}]}", "{if: 1, null: 2, true: 3}", "\uFEFF{semi: false}", "{semi: false} {}", "{a: 1} 2"].map((content) => project({ ".prettierrc.json5": content })),
  ...["", "semi = false", "semi = false\nsemi = true", "tabWidth = 4", "tabWidth = 4.0", "tabWidth = 4.5", "printWidth = inf", "a = 2001-01-01", "a = [{ b = 1.5 }]", "tabWidth = 0x10", "tabWidth = 1_000", "tabWidth = +4", "tabWidth = -4", "a = [1, 'b', true]", "a = { b = 1 }", "[a]\nb = 1", "[[overrides]]\nfiles = 'a.js'\n[overrides.options]\nsemi = false", "a", "a = ", '"$schema" = "x"', "\uFEFFsemi = false", "# nothing", "a = 'x' # y"].map((content) => project({ ".prettierrc.toml": content })),
  ...["{", "[]", "null", "{}", '{"prettier": null}', '{"prettier": 0}', '{"prettier": false}', '{"prettier": ""}', '{"prettier": 1}', '{"prettier": true}', '{"prettier": []}', '{"prettier": {}}', '{"prettier": {"semi": true}}', '{"prettier": "none"}'].map((content) => project({ "src/package.json": content, ".prettierrc": "semi: false" })),
  ...["", "a: b: c", "prettier:", "prettier: {}", "prettier: {semi: true}", "prettier: 1", "- a"].map((content) => project({ "src/package.yaml": content, ".prettierrc": "semi: false" })),
  ...NUMBERS.flatMap((number) => [project({ ".prettierrc": `{"tabWidth": ${number}}` }), project({ ".prettierrc": `tabWidth: ${number}` }), project({ ".prettierrc.json5": `{tabWidth: ${number}}` }), project({ ".editorconfig": `[*]\ntab_width = ${number}` }), project({ ".editorconfig": `[*]\nindent_style = space\nindent_size = ${number}` }), project({ ".editorconfig": `[*]\nmax_line_length = ${number}` })]),
  // A config that a package or a file holds
  ...["{\"semi\": false}", "null", "0", "false", '"a"', "[]", "{"].flatMap((content) => [
    project({ ".prettierrc": '"shared"', "node_modules/shared/package.json": '{"main": "index.json"}', "node_modules/shared/index.json": content }),
    project({ "package.json": '{"prettier": "./shared.json"}', "shared.json": content }),
  ]),
  project({ ".prettierrc": '"shared"', "node_modules/shared/index.json": '{"semi": false}' }),
  project({ ".prettierrc": '"@a/shared"', "node_modules/@a/shared/index.json": '{"semi": false, "overrides": [{"files": "src/*.js", "options": {"tabWidth": 8}}]}' }),
  project({ ".prettierrc": '"shared/other"', "node_modules/shared/package.json": "{}", "node_modules/shared/other.json": '{"semi": false}' }),
  project({ ".prettierrc": '"shared/other.json"', "node_modules/shared/package.json": '{"exports": {".": "./a.json"}}', "node_modules/shared/other.json": '{"semi": false}' }),
  ...["node", "require", "default", "browser"].map((name) => project({ ".prettierrc": '"shared"', "node_modules/shared/package.json": `{"exports": {".": {"${name}": "./a.json"}}}`, "node_modules/shared/a.json": '{"semi": false}' })),
  project({ "src/.prettierrc": '"./shared"', "src/shared.json": '{"semi": false}' }),
  project({ "src/.prettierrc": '"../shared.yaml"', "shared.yaml": "{\"semi\": false}" }),
  project({ "src/.prettierrc": '"none"' }),
  // Which config counts
  project({ "src/.prettierrc/x.js": "", ".prettierrc": "semi: false" }),
  project({ "src/.prettierrc.json": '{"semi": true}', "src/.prettierrc.toml": "semi = false", ".prettierrc": "tabWidth: 8" }),
  ...["src/.git", "src/.hg", "src/.hg/store", "src/.git/HEAD"].map((marker) => project({ [marker]: "", ".editorconfig": "[*]\ntab_width = 8", "src/.editorconfig": "[*]\nend_of_line = lf" })),
  ...["src/.git", "src/.hg", "src/.hg/store"].map((marker) => project({ [marker]: "", ".editorconfig": "[*]\ntab_width = 8" })),
  ...["root = true", "root = false", "Root = TRUE", "root = True", "root = 1", "root = 0", "root =", "root = null", "root = no", "root = true\n[root]\n", "root = true\nbroken", "[a.js]\nroot = true", "*.js = 1", "a = 1\nroot = true"].map((head) => project({ ".editorconfig": "[*]\ntab_width = 8", "src/.editorconfig": `${head}\n[*.js]\nend_of_line = lf` })),
  project({ "src/.editorconfig": "a.js = 1\n[*]\ntab_width = 3\n[a.js]\ntab_width = 5" }),
  project({ ".editorconfig": "[*.js]\ntab_width = 3\n[*]\ntab_width = 5\n[*.js]\nend_of_line = lf" }),
  project({ ".editorconfig": "[*]\nindent_size = 3\nINDENT_SIZE = 5\nindent_size = 4\nindent_style = space" }),
  project({ ".editorconfig": "[*]\r\ntab_width = 3\rend_of_line = lf\r\n" }),
  project({ ".editorconfig": "[*]\ntab_width = 8", "src/.editorconfig": "\uFEFFroot = true\n[*]\nend_of_line = lf" }),
  ...["[*", "[*]x", "x]", "[*] # a"].map((line) => project({ ".editorconfig": `[*.js]\ntab_width = 3\n${line}\nend_of_line = lf` })),
  // What `.prettierignore` leaves out
  ...["src/a.js\\\r\n", "src\r", "src\r\n", "\uFEFFsrc", "*.js\r\n!a.js", "src\\\r"].flatMap((content) => [project({ ".prettierignore": content }), project({ ".prettierignore": content }, "src/a.js", { withNodeModules: true })]),
  ...[true, false, null, 0, 1, "", "a", [], {}, undefined].map((withNodeModules) => project({}, "node_modules/f.js", { withNodeModules })),
  ...[[], "", null, [""], [null], ["other/.ignore"], "other/.ignore", ["none", "other/.ignore"], "none", "../x", ["", "other/.ignore"]].flatMap((ignorePath) => [project({ ".prettierignore": "a.js", "other/.ignore": "../src/a.js" }, "src/a.js", { ignorePath }), project({ "other/.ignore": "a.js" }, "other/a.js", { ignorePath }), project({}, "node_modules/f.js", { ignorePath }), project({}, "node_modules/f.js", { ignorePath, withNodeModules: true })]),
  // Each way to name files, for each file
  ...GLOBS.flatMap((files) => FILES.map((file) => project({ ".prettierrc": JSON.stringify({ overrides: [{ files, options: { semi: false } }] }) }, file))),
  ...["*.js", "a.js", "src/a.js", "src/*.js", "./src/a.js", "!a.js", "**/a.js", "[ab].js"].flatMap((excludeFiles) => ["*.js", "src/*.js", "src/a.js", ["*.js", "src/*.js"]].map((files) => project({ ".prettierrc": JSON.stringify({ overrides: [{ files, excludeFiles, options: { semi: false } }] }) }))),
  ...SECTIONS.flatMap((section) => FOLDERS.flatMap((folder) => FILES.filter((file) => file.startsWith(folder)).map((file) => project({ [join(folder, ".editorconfig")]: `[${section}]\ntab_width = 3` }, file)))),
];

export function generate({ pick, chance, some }) {
  const options = () => Object.fromEntries(some(3, () => pick(Object.keys(OPTIONS)), 1).map((name) => [name, pick(OPTIONS[name])]));
  const PIECES = ["*", "**", "?", "a", "b", "src", "deep", ".", "js", "ts", "tsx", "/", "/", ".js", "*.", "{a,b}", "{js,ts}", "[ab]", "[!a]", "(a|b)", "@(a|b)", "+(a|b)", "!(a)", "?(a)", "*(a|b)", ".hidden", "!", "./", "[id]", " ", "\\", "{", "}", "[", "]", "(", ")", "|", ",", "+", "$", "^", "\""];
  const glob = () => (chance(80) ? pick(GLOBS) : some(5, () => pick(PIECES), 1).join(""));
  const globs = (least) => (chance(50) ? glob() : some(3, glob, least));
  const config = () => ({
    ...(chance(20) && { $schema: "https://json.schemastore.org/prettierrc" }),
    ...options(),
    ...(chance(60) && {
      overrides: some(3, () => ({ files: globs(1), ...(chance(30) && { excludeFiles: globs(0) }), ...(chance(95) && { options: options() }) }), 1),
    }),
  });
  const toToml = ({ overrides = [], ...rest }) => {
    const lines = (values) => Object.entries(values).map(([key, value]) => `${key} = ${JSON.stringify(value)}\n`).join("");
    return lines(rest) + overrides.map(({ options: values, ...entry }) => `[[overrides]]\n${lines(entry)}${values ? `[overrides.options]\n${lines(values)}` : ""}`).join("");
  };
  const toYaml = ({ overrides, ...rest }) =>
    `# A comment\n${Object.entries(rest).map(([key, value]) => `${key}: ${typeof value === "string" && !value.includes(":") ? value : JSON.stringify(value)}\n`).join("")}` +
    (overrides ? `overrides:\n${overrides.map((entry) => `  - files: ${JSON.stringify(entry.files)}\n${entry.excludeFiles ? `    excludeFiles: ${JSON.stringify(entry.excludeFiles)}\n` : ""}${entry.options ? `    options:\n${Object.entries(entry.options).map(([key, value]) => `      ${key}: ${value}\n`).join("")}` : ""}`).join("")}` : "");
  const toJson5 = (value) => `// A comment\n${JSON.stringify(value, null, 2).replace(/"(\w+)":/g, "$1:").replace(/\n(\s*)\}/g, ",\n$1}").replace(/([{[,])\s*,/g, "$1")}\n`;
  const configFile = () => {
    const value = config();
    return pick([
      () => [".prettierrc", JSON.stringify(value)],
      () => [".prettierrc", toYaml(value)],
      () => [".prettierrc.json", `${chance(20) ? "\uFEFF" : ""}${JSON.stringify(value, null, 2)}`],
      () => [".prettierrc.yml", toYaml(value)],
      () => [".prettierrc.yaml", toYaml(value)],
      () => [".prettierrc.toml", toToml(value)],
      () => [".prettierrc.json5", toJson5(value)],
      () => ["package.json", JSON.stringify({ name: "x", ...(chance(70) && { prettier: value }) })],
      () => ["package.yaml", `name: x\n${chance(70) ? `prettier: ${JSON.stringify(value)}\n` : ""}`],
    ])();
  };
  const section = () => (chance(80) ? pick(SECTIONS) : some(4, () => pick(PIECES), 1).join(""));
  const editorConfig = () => {
    const head = chance(40) ? `${pick(["root = true", "root = false", "Root=true"])}\n` : "";
    return head + some(3, () => `[${section()}]\n${some(4, () => `${pick(PROPERTIES)}\n`).join("")}`, 1).join("") + (chance(5) ? "broken line\n" : "");
  };
  const files = {};
  for (const folder of FOLDERS) {
    if (chance(20)) {
      const [name, content] = configFile();
      files[join(folder, name)] = content;
    }
    if (chance(15)) files[join(folder, ".editorconfig")] = editorConfig();
  }
  if (chance(5)) files["src/.git"] = "";
  if (chance(50)) files[".prettierignore"] = some(4, () => pick(IGNORED), 1).join(chance(20) ? "\r\n" : "\n");
  if (chance(20)) files["other/.ignore"] = pick(["../src", "*.js", "../a.js"]);
  const settings = pick([{}, {}, {}, { withNodeModules: true }, { ignorePath: "other/.ignore" }, { ignorePath: [".prettierignore", "other/.ignore"] }, { ignorePath: null }]);
  return project(files, pick(FILES), settings);
}
