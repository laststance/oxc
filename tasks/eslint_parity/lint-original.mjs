/**
 * Runs one case through the published original, and describes what it reported.
 *
 * `run-original.mjs` calls it for recorded tests. The property tests call it for generated code.
 */
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, parse, relative, resolve } from "node:path";
import * as babelParser from "@babel/eslint-parser";
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter as Linter10 } from "eslint";
import { Linter as Linter9 } from "eslint-9";
import { loadRules } from "./original-rules.mjs";
import { MOCK_CWD, typedRootOf } from "./runner-case.mjs";

/** These plugins call APIs that ESLint 10 removed, so their peer range stops at ESLint 9. */
const NEEDS_ESLINT_9 = new Set(["eslint-plugin-import", "eslint-plugin-jsx-a11y", "eslint-plugin-react", "eslint-plugin-sort-keys-fix"]);

const loaded = new Map();
async function load(name) {
  if (!loaded.has(name)) loaded.set(name, loadRules(name));
  return loaded.get(name);
}

const isTypeScript = (testCase) => /typescript/.test(testCase.language.parser ?? "") || /\.[cm]?tsx?$/.test(testCase.filename ?? "");

/** Applies fixes that do not overlap, the way ESLint does in one pass. */
function applyFix(code, { range: [start, end], text }) {
  // ESLint lints the text without the byte order mark, so ranges count from behind it
  const bom = code.startsWith("\uFEFF") ? "\uFEFF" : "";
  const body = code.slice(bom.length);
  // A negative start means the fix removes the mark
  const removesBom = (start < 0 && end >= 0) || (start === 0 && text.startsWith("\uFEFF"));
  return (removesBom ? "" : bom) + body.slice(0, Math.max(0, start)) + text + body.slice(Math.max(0, end));
}

/**
 * Names an end that a byte span cannot name by the position it stands for. A few rules end a report
 * at column 0, which is the line break before that line, or on a line behind the last one, which is
 * the end of the file.
 */
function realEnd(code, { endLine, endColumn }) {
  const text = code.replace(/^\uFEFF/u, "");
  const starts = [0, ...Array.from(text.matchAll(/\r\n|[\r\n\u2028\u2029]/gu), (found) => found.index + found[0].length)];
  if (endLine > starts.length) return { endLine: starts.length, endColumn: text.length - starts.at(-1) + 1 };
  if (endLine === 0) return { endLine: 1, endColumn: 1 };
  // ESLint counts columns from 1 in a report, so 0 is one left of the line
  if (endColumn === 0) return { endLine: endLine - 1, endColumn: starts[endLine - 1] - starts[endLine - 2] };
  return { endLine, endColumn };
}

/** The file of a typed project that the last typed case replaced. */
let replaced;

/**
 * Gives the last typed case's file its text from the disk back.
 *
 * `lintWithOriginal` calls it before a typed case. typescript-eslint keeps every file open with the
 * text it last saw. A file without imports shares its names with the whole project, so the old text
 * would change the types of a case in another file.
 */
function restoreTypedFile(filename, parserOptions) {
  if (replaced && replaced.filename !== filename) {
    const text = fs.existsSync(replaced.filename) ? fs.readFileSync(replaced.filename, "utf8") : "";
    try {
      typescriptParser.parseForESLint(text, { ...replaced.parserOptions, filePath: replaced.filename });
    } catch {
      // A project that refused the file never opened it
    }
  }
  replaced = { filename, parserOptions };
}

/** TypeScript errors about something that is "referenced directly or indirectly" in itself. */
const CIRCULAR = new Set([2310, 2313, 2456, 2502, 2506, 2615, 7022, 7023, 7024]);

/**
 * Whether a typed program uses a variable, function or class to find its own type.
 *
 * The property test calls it for a program that differs. TypeScript gives such a type up at the
 * place where it notices the circle, and version 6 and 7 notice it at other places. So the program
 * says nothing about the rule.
 */
export function isCircular({ code, filename, language }) {
  const tsconfigRootDir = typedRootOf({ language });
  const filePath = join(tsconfigRootDir, filename ?? (language.jsx ? "react.tsx" : "file.ts"));
  const parserOptions = { ...language.parserOptions, tsconfigRootDir, ecmaFeatures: { jsx: language.jsx } };
  restoreTypedFile(filePath, parserOptions);
  const { services } = typescriptParser.parseForESLint(code, { ...parserOptions, filePath });
  const file = services.program.getSourceFile(filePath);
  return services.program.getSemanticDiagnostics(file).some((error) => CIRCULAR.has(error.code));
}

/**
 * Lints in a fixed folder where every JSON file holds `content`, as a test that mocks `fs` does.
 *
 * `lintWithOriginal` calls it for a case with `mockedFile`. The rule would read the real disk
 * otherwise, and name the folder that the script happened to start in.
 */
function withMockedFile(content, lint) {
  const { readFileSync } = fs;
  const { cwd } = process;
  fs.readFileSync = (path, ...rest) => (String(path).endsWith(".json") ? content : readFileSync(path, ...rest));
  process.cwd = () => MOCK_CWD;
  // Updates the `import { readFileSync } from "fs"` of the plugins
  syncBuiltinESMExports();
  try {
    return lint();
  } finally {
    fs.readFileSync = readFileSync;
    process.cwd = cwd;
    syncBuiltinESMExports();
  }
}

/**
 * Writes the project that a case carries to a new temp folder, and lints the case in it with type
 * information.
 *
 * `lintWithOriginal` calls it for a case with `project`. A rule that reads other files, or asks
 * the TypeScript checker, cannot run without them. `recorder.cjs` names the folder
 * `/recorded-project` in every path of the case.
 */
async function lintInProject(name, { project, ...testCase }) {
  const root = fs.mkdtempSync(join(fs.realpathSync(tmpdir()), "eslint-parity-project-"));
  const moved = (text) => text?.replaceAll("/recorded-project", root);
  try {
    for (const [file, content] of Object.entries(project)) {
      const path = join(root, file);
      fs.mkdirSync(dirname(path), { recursive: true });
      if (typeof content === "string") fs.writeFileSync(path, moved(content));
      else fs.symlinkSync(moved(content.link), path);
    }
    const { parserOptions } = testCase.language;
    const tsconfigRootDir = moved(parserOptions.tsconfigRootDir);
    // A test that hands over a built `ts.Program` leaves no project name behind
    const typed = parserOptions.project || parserOptions.projectService ? {} : { project: "./tsconfig.json" };
    const result = await lintWithOriginal(name, {
      ...testCase,
      cwd: moved(testCase.cwd) ?? tsconfigRootDir,
      filename: testCase.filename && moved(resolve(testCase.cwd ?? parserOptions.tsconfigRootDir, testCase.filename)),
      language: { ...testCase.language, parserOptions: { ...parserOptions, ...typed, tsconfigRootDir } },
    });
    // Errors name files, and the temp folder has a new name every time
    return JSON.parse(JSON.stringify(result).replaceAll(root, "/recorded-project"));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

/**
 * Whether TypeScript's parser lists a top-level statement twice. It reads a file without `import`
 * or `export` once as a script and then reparses each `await`, which can repeat what follows, as
 * after `(await\n caches.open())`. A rule then reports code that is not there.
 */
function hasRepeatedStatement(code, jsx, sourceType = "module") {
  if (!code.includes("await")) return false;
  try {
    const { body } = typescriptParser.parse(code, { range: true, sourceType, ecmaFeatures: { jsx }, jsx });
    return body.some((statement, index) => index > 0 && statement.range[0] < body[index - 1].range[1]);
  } catch {
    // The linter reports the parse error itself
    return false;
  }
}

/**
 * Whether TypeScript's parser read `await` as a name in a module, where it is none.
 *
 * It does so in a function that is not `async`, as in `await (x)`, while it reads the top-level
 * `await` of the same file as `await`. No module parser accepts that file, so Oxc reads all of
 * it as a script.
 */
function namesAwaitInModule(code, jsx, sourceType = "module") {
  if (sourceType !== "module" || !code.includes("await")) return false;
  // Keys under which `await` is the name of a property or of another module's export
  const isPropertyName = (node, key) =>
    (key === "property" || key === "key") ? !node.computed : key === "exported" || key === "imported";
  const names = (node) => {
    if (Array.isArray(node)) return node.some(names);
    if (typeof node?.type !== "string") return false;
    if (node.type === "Identifier" && node.name === "await") return true;
    return Object.entries(node).some(([key, child]) => key !== "parent" && !isPropertyName(node, key) && names(child));
  };
  try {
    return names(typescriptParser.parse(code, { sourceType, ecmaFeatures: { jsx }, jsx }));
  } catch {
    // The linter reports the parse error itself
    return false;
  }
}

/**
 * @param name - npm name of the original plugin.
 * @param testCase - A recorded case, or one made by a property test.
 * @returns Every report in source order, or `fatal` when the original cannot parse the code.
 */
export async function lintWithOriginal(name, testCase) {
  if (testCase.project) return lintInProject(name, testCase);
  const { rules, plugin } = await load(name);
  const { language } = testCase;
  const typescript = isTypeScript(testCase);
  const babel = /babel|hermes/.test(language.parser ?? "");
  const cwd = testCase.cwd ?? join(import.meta.dirname, "originals", name.replace("/", "__"));
  const jsx = language.jsx ?? (typescript ? /\.tsx$/.test(testCase.filename ?? "") : true);
  // RuleTester runs every rule under this plugin name, and some tests disable their rule by it
  const pluginName = testCase.code.includes("rule-to-test/") ? "rule-to-test" : plugin ? "p" : undefined;
  const ruleId = pluginName ? `${pluginName}/${testCase.rule}` : testCase.rule;
  if (typescript && hasRepeatedStatement(testCase.code, jsx, language.sourceType)) {
    return { fatal: "the TypeScript parser of the original lists a statement twice" };
  }
  if (typescript && namesAwaitInModule(testCase.code, jsx, language.sourceType)) {
    return { fatal: "the TypeScript parser of the original reads await as a name in a module" };
  }
  // A typed test names its project. Its file has to be one that project includes.
  const typedRoot = typedRootOf(testCase);
  const parserOptions = { ...language.parserOptions, ...(typedRoot && { tsconfigRootDir: typedRoot }), ecmaFeatures: { jsx, globalReturn: language.globalReturn } };
  const fileName = testCase.filename ?? (typescript ? (jsx ? "react.tsx" : "file.ts") : "test.js");
  const filename = isAbsolute(fileName) ? fileName : join(typedRoot ?? cwd, fileName);
  const config = {
    // ESLint skips non-JavaScript files when the only pattern is `**/*`
    files: ["**/*.*", "**/{*,.*}"],
    ...(pluginName && { plugins: { [pluginName]: { rules } } }),
    rules: { [ruleId]: ["error", ...testCase.options] },
    settings: testCase.settings ?? {},
    linterOptions: { reportUnusedDisableDirectives: "off" },
    languageOptions: {
      ...(language.ecmaVersion && { ecmaVersion: language.ecmaVersion }),
      ...(language.sourceType && { sourceType: language.sourceType }),
      globals: language.globals ?? {},
      parserOptions,
      ...(typescript && { parser: typescriptParser }),
      ...(babel && !typescript && {
        parser: babelParser.default ?? babelParser,
        parserOptions: { ...parserOptions, requireConfigFile: false, babelOptions: { babelrc: false, configFile: false, presets: ["@babel/preset-react", "@babel/preset-flow"] } },
      }),
    },
  };
  // The Babel parser has no scope manager for ESLint 10 yet
  const Linter = NEEDS_ESLINT_9.has(name) || (babel && !typescript) ? Linter9 : Linter10;
  if (typedRoot && typescript) restoreTypedFile(filename, parserOptions);
  let messages;
  try {
    // ESLint lints nothing outside its folder, and a test may name a file like `/app/layout.tsx`
    const base = relative(cwd, filename).startsWith("..") ? parse(filename).root : cwd;
    const verify = () => new Linter({ cwd: base }).verify(testCase.code, config, { filename });
    messages = testCase.mockedFile === undefined ? verify() : withMockedFile(testCase.mockedFile, verify);
  } catch (error) {
    return { crash: error.message.split("\n")[0] };
  }
  const fatal = messages.find((message) => message.fatal);
  // Some tests hold TypeScript but name no parser. Oxc reads both, so the original should too.
  if (fatal && !typescript) {
    const retry = await lintWithOriginal(name, { ...testCase, language: { ...language, parser: "@typescript-eslint/parser", jsx: true } });
    // Says so, because the Rust runner has to read this code as TypeScript too
    return retry.reports ? { ...retry, typescript: true } : { fatal: fatal.message };
  }
  if (fatal) return { fatal: fatal.message };
  // Without this check, a file ESLint never linted would count as clean
  const unlinted = messages.find((message) => message.ruleId === null && /No matching configuration|ignored/.test(message.message));
  if (unlinted) return { crash: unlinted.message.replace(/\/\S+/g, "<path>") };
  return {
    reports: messages
      // Problems with the config or a directive comment carry no rule
      .filter((message) => message.ruleId === ruleId)
      .map((message) => ({
        message: message.message,
        // A report on line 0 is about the whole file. A span can only name the first line.
        line: Math.max(message.line, 1),
        column: message.column,
        ...(message.endLine !== undefined && realEnd(testCase.code, message)),
        ...(message.fix && { fixed: applyFix(testCase.code, message.fix) }),
        ...(message.suggestions?.length && {
          suggestions: message.suggestions.map(({ desc, fix }) => ({ message: desc, fixed: applyFix(testCase.code, fix) })),
        }),
      })),
  };
}
