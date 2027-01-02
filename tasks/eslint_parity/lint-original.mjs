/**
 * Runs one case through the published original, and describes what it reported.
 *
 * `run-original.mjs` calls it for recorded tests. The property tests call it for generated code.
 */
import fs from "node:fs";
import Module, { createRequire, syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, parse, relative, resolve } from "node:path";
import * as babelParser from "@babel/eslint-parser";
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter as Linter10 } from "eslint";
import { Linter as Linter9 } from "eslint-9";
import ts from "typescript";
import { readsAsName } from "./reads-as-name.mjs";
import { filesFolderOf, fixturesOf, withRealPaths, withRecordedPaths, withoutRealPaths } from "./case-files.mjs";
import { loadRules } from "./original-rules.mjs";
import { MOCK_CWD, typedRootOf } from "./runner-case.mjs";

// With `CI=true`, typescript-eslint keeps the types of the first text it saw for a file. Many cases
// share a file name, so later ones would get the types of another case.
process.env.TSESTREE_SINGLE_RUN = "false";

/** These plugins call APIs that ESLint 10 removed, so their peer range stops at ESLint 9. */
export const NEEDS_ESLINT_9 = new Set(["eslint-plugin-import", "eslint-plugin-jsx-a11y", "eslint-plugin-react", "eslint-plugin-sort-keys-fix"]);

// `no-extraneous-dependencies` of `eslint-plugin-import-x` names the tool that started this script
delete process.env.npm_config_user_agent;

const TABLE_RESOLVER = join(import.meta.dirname, "table-resolver.cjs");

// `no-unused-modules` of `eslint-plugin-import` lists files with a part of ESLint that 10 removed
const resolveFilename = Module._resolveFilename;
Module._resolveFilename = function (request, parent, ...rest) {
  const isForEslint9 = /^eslint($|\/)/.test(request) && /node_modules\/eslint-plugin-import\//.test(parent?.filename ?? "");
  return resolveFilename.call(this, isForEslint9 ? request.replace("eslint", "eslint-9") : request, parent, ...rest);
};

/** Syntax that `babel-eslint` reads without being asked. Its successor wants a list. */
const BABEL_SYNTAX = ["exportDefaultFrom"];
const BABEL_PRESETS = ["@babel/preset-react", "@babel/preset-flow"].map((name) => createRequire(import.meta.url).resolve(name));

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
 * Whether ESLint applies a fix.
 *
 * `import/order` can remove the space from 102 to 101 in `import a from "b"; const\n\nc = require("d")`.
 * `source-code-fixer.js` of ESLint leaves the report as it is then.
 */
const isApplied = ({ range: [start, end] }) => start <= end;

/**
 * The place of an edit, as a span can name it.
 *
 * A few originals go one character past the end of the file, and `import/no-empty-named-blocks` can end before it
 * starts. JavaScript cuts the text in the same places without that.
 */
function placeOf(code, { range: [start, end] }) {
  const { text } = linesOf(code);
  return [start, Math.max(start, Math.min(end, text.length))];
}

/** The text of the last file and where its lines start. A large file can have ten thousand reports. */
let lines;
function linesOf(code) {
  if (lines?.code === code) return lines;
  const text = code.replace(/^\uFEFF/u, "");
  const starts = [0, ...Array.from(text.matchAll(/\r\n|[\r\n\u2028\u2029]/gu), (found) => found.index + found[0].length)];
  lines = { code, text, starts };
  return lines;
}

/**
 * Names an end that a byte span cannot name by the position it stands for. A few rules end a report
 * at column 0, which is the line break before that line, or on a line behind the last one, which is
 * the end of the file.
 */
export function realEnd(code, { endLine, endColumn }) {
  const { text, starts } = linesOf(code);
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

/**
 * What Oxlint reports where a rule refuses a project with an error that starts with its own name.
 *
 * ESLint stops there and prints the text. Oxlint goes on, and the rule reports the text at the start of each file.
 * `lintWithOriginal` and `compare-targets.mjs` call it for each throw, so they compare the text.
 *
 * @returns The report, or `undefined` for any other throw.
 */
export function reportOfThrow(rule, error) {
  const [message] = error.message.split("\n");
  return message.startsWith(`${rule} `) ? { message, line: 1, column: 1, endLine: 1, endColumn: 1 } : undefined;
}

/** TypeScript errors about something that is "referenced directly or indirectly" in itself. */
const CIRCULAR = new Set([2310, 2313, 2456, 2502, 2506, 2615, 7022, 7023, 7024]);

/**
 * Whether a `.js` file declares something by an assignment, as in `Factory.a = 1`, `module.exports = {}`
 * or `this.a = 1` in a function that is no class. TypeScript 6 makes a namespace, a module or a class
 * of that. TypeScript 7 dropped a part of it.
 */
function declaresByAssignment(node) {
  const { None, ThisProperty } = ts.AssignmentDeclarationKind;
  const isConstructorFunction = node.symbol?.flags & ts.SymbolFlags.Class && !ts.isClassLike(node);
  const isDeclaration = ts.isBinaryExpression(node) && ![None, ThisProperty].includes(ts.getAssignmentDeclarationKind(node));
  return Boolean(isConstructorFunction || isDeclaration || ts.forEachChild(node, declaresByAssignment));
}

/**
 * Whether a `.js` file has `const a = require("b").c`. TypeScript 6 takes `a` for another name of `c`, so without the
 * module `a` has the error type. Version 7 reads a property there, and `a` has the type `any`.
 *
 * `dependsOnTypeScriptVersion` and `findExplained` in `compare-targets.mjs` call it.
 */
export function aliasesMemberOfRequire(node) {
  const isAlias = ts.isInJSFile(node) && ts.isVariableDeclarationInitializedToBareOrAccessedRequire(node) && !ts.isVariableDeclarationInitializedToRequire(node);
  return Boolean(isAlias || ts.forEachChild(node, aliasesMemberOfRequire));
}

/**
 * Whether the code has `exports[('a')] = 1`, or `f[('a')] = 1` for a function `f`, which works in a `.ts`
 * file too. Only TypeScript 7 looks through the parentheses and declares a member.
 */
function declaresNameInParentheses(node) {
  const key = ts.isBinaryExpression(node) && ts.isElementAccessExpression(node.left) && node.left.argumentExpression;
  const isInParentheses = key && ts.isParenthesizedExpression(key) && ts.isStringOrNumericLiteralLike(ts.skipParentheses(key));
  return Boolean(isInParentheses || ts.forEachChild(node, declaresNameInParentheses));
}

/** Whether the code has `(a satisfies T).b`. TypeScript 7 narrows it like `a.b`, and version 6 does not. */
function readsThroughSatisfies(node) {
  const isRead = ts.isAccessExpression(node) && ts.isSatisfiesExpression(ts.skipParentheses(node.expression));
  return Boolean(isRead || ts.forEachChild(node, readsThroughSatisfies));
}

/**
 * Whether the code has `let a = ([])` or `a = ([])`. TypeScript 6 looks through the parentheses and gives
 * `any[]`, which grows with each `a.push(b)`. Version 7 gives `never[]`.
 */
function storesEmptyArrayInParentheses(node) {
  const value = ts.isVariableDeclaration(node) ? node.initializer : ts.isBinaryExpression(node) ? node.right : undefined;
  const array = value && ts.isParenthesizedExpression(value) && ts.skipParentheses(value);
  return Boolean((array && ts.isArrayLiteralExpression(array) && array.elements.length === 0) || ts.forEachChild(node, storesEmptyArrayInParentheses));
}

/**
 * Whether the code has an alias with a parameter that its type does not use, as in `type A<T> = 1 | 2`.
 * `A<number>` and `A<string>` are one type in TypeScript 6. Version 7 keeps them apart.
 */
function hasUnusedAliasParameter(node) {
  if (ts.isTypeAliasDeclaration(node) && node.typeParameters) {
    const uses = (name, child) => (ts.isIdentifier(child) && child.text === name) || Boolean(ts.forEachChild(child, (inner) => uses(name, inner)));
    if (node.typeParameters.some((parameter) => !uses(parameter.name.text, node.type))) return true;
  }
  return Boolean(ts.forEachChild(node, hasUnusedAliasParameter));
}

/**
 * Whether a class has an accessor that an interface with the same name also declares, as in
 * `interface A { a: 1 } class A { get a() { return 1 } }` or with `accessor a = 1`. The type of `A`
 * then has the member of the interface in TypeScript 6, and can have the accessor in version 7.
 */
function repeatsAccessorOfInterface(node) {
  const children = [];
  ts.forEachChild(node, (child) => void children.push(child));
  const interfaces = children.filter(ts.isInterfaceDeclaration);
  const names = (members) => members.map(({ name }) => name?.getText());
  return children.filter(ts.isClassDeclaration).some(({ name, members }) =>
    interfaces.some((other) => other.name.text === name?.text && names(members.filter((member) => ts.isAccessor(member) || ts.hasAccessorModifier(member))).some((member) => names(other.members).includes(member)))) || children.some(repeatsAccessorOfInterface);
}

/**
 * Whether the code reads `a` where `a === 1` holds, and `a` has a type such as `string | number`.
 *
 * Both versions then give it the type `1`. As the value of a `return` or a new variable, TypeScript 6 widens it to
 * `number`, and version 7 keeps `1`.
 */
function readsUnionComparedWithLiteral(node, checker) {
  const { EqualsEqualsEqualsToken, ExclamationEqualsEqualsToken } = ts.SyntaxKind;
  if (ts.isBinaryExpression(node) && [EqualsEqualsEqualsToken, ExclamationEqualsEqualsToken].includes(node.operatorToken.kind)) {
    const isRead = ([value, literal]) => {
      const [type, wanted] = [value, literal].map((side) => checker.getTypeAtLocation(side));
      if (!type.isUnion() || !type.types.every(({ flags }) => flags & ts.TypeFlags.Primitive)) return false;
      if (!wanted.isLiteral() || !type.types.includes(checker.getBaseTypeOfLiteralType(wanted))) return false;
      const text = value.getText();
      const isReadAs = (child) => (child !== value && ts.isExpression(child) && child.getText() === text && checker.getTypeAtLocation(child) === wanted) || Boolean(ts.forEachChild(child, isReadAs));
      return isReadAs(node.getSourceFile());
    };
    if (isRead([node.left, node.right]) || isRead([node.right, node.left])) return true;
  }
  return Boolean(ts.forEachChild(node, (child) => readsUnionComparedWithLiteral(child, checker)));
}

/**
 * Whether an interface has only members with computed names, and one of these names depends on the interface
 * itself, as in `interface A { [a.b]: 1; [c]: 2 }` with `declare const a: A`.
 *
 * Version 7 loses the members behind that name. It takes an interface without plain names for one that it has not
 * read yet, and so reads it twice.
 */
function namesMemberByItself(node, checker) {
  if (ts.isInterfaceDeclaration(node) && !node.symbol.members?.size) {
    const own = checker.getTypeAtLocation(node);
    const seen = new Set();
    const isOwnOrNamedBy = (type) => {
      if (type === own) return true;
      if (seen.has(type)) return false;
      seen.add(type);
      return Boolean(type.symbol?.declarations?.some((declaration) => declaration.members?.some(isNamedByOwn)));
    };
    const isNamedByOwn = ({ name }) => {
      let key = name && ts.isComputedPropertyName(name) ? name.expression : undefined;
      for (; key && ts.isPropertyAccessExpression(key); key = key.expression) if (isOwnOrNamedBy(checker.getTypeAtLocation(key.expression))) return true;
      return false;
    };
    if (node.members.some(isNamedByOwn)) return true;
  }
  return Boolean(ts.forEachChild(node, (child) => namesMemberByItself(child, checker)));
}

/**
 * Whether a function without a return type returns `a as T`, or has a parameter `a = b as T`, with a `T` that the
 * checker writes in other words, as in `() => 1 as (any)` or `() => a as string | "b"`.
 *
 * The text of the function's type then has the `T` of the code in version 6, and the checker's words in version 7.
 */
function takesTypeFromAssertion(node, checker) {
  const result = ts.isReturnStatement(node) ? node.expression : ts.isArrowFunction(node) ? node.body : ts.isParameter(node) ? node.initializer : undefined;
  const value = result && ts.skipParentheses(result);
  if (value && ts.isAssertionExpression(value) && value.type.getText() !== checker.typeToString(checker.getTypeFromTypeNode(value.type))) return true;
  return Boolean(ts.forEachChild(node, (child) => takesTypeFromAssertion(child, checker)));
}

/**
 * Whether an error is about a wrong argument in a function that is itself an argument, as in `f(() => g(1))`.
 *
 * If `g` has a type parameter, its result has the constraint of it in version 6, and the type of the argument in
 * version 7.
 */
function isWrongArgumentInCallback(error, file) {
  if (error.code !== 2345) return false;
  const isCallback = (node) => {
    if (!ts.isFunctionExpressionOrArrowFunction(node) || node.type) return false;
    const around = ts.walkUpParenthesizedExpressions(node.parent);
    return ts.isCallOrNewExpression(around) && !ts.isNodeDescendantOf(node, around.expression);
  };
  return Boolean(ts.findAncestor(ts.getTokenAtPosition(file, error.start), isCallback));
}

/**
 * Whether the code has `E & 1` for an enum `E` with a member that has the value 1.
 *
 * It is `never` in TypeScript 6, and the member of `E` in version 7.
 */
function joinsEnumWithValue(node, checker) {
  if (ts.isIntersectionTypeNode(node)) {
    const parts = node.types.flatMap((part) => {
      const type = checker.getTypeFromTypeNode(part);
      return type.isUnion() ? type.types : [type];
    });
    const isMember = ({ flags }) => (flags & ts.TypeFlags.EnumLiteral) !== 0;
    const values = parts.filter((part) => part.isLiteral() && !isMember(part)).map(({ value }) => value);
    if (parts.some((part) => isMember(part) && values.includes(part.value))) return true;
  }
  return Boolean(ts.forEachChild(node, (child) => joinsEnumWithValue(child, checker)));
}

/** Compares the types of each `a as T`, as `no-unsafe-type-assertion` does. */
function compareAssertedTypes(node, checker) {
  if (ts.isAssertionExpression(node)) checker.isTypeAssignableTo(checker.getTypeAtLocation(node.expression), checker.getTypeAtLocation(node));
  ts.forEachChild(node, (child) => compareAssertedTypes(child, checker));
}

/**
 * Whether TypeScript 6, which the original uses, and TypeScript 7, which Oxlint uses, can give a typed
 * program other types. Such a program says nothing about the rule.
 *
 * The property test calls it for a program that differs. The first kind uses a variable, function or class
 * to find its own type. TypeScript gives such a type up at the place where it notices the circle, and
 * the versions notice it at other places. The others are JavaScript that declares by assignment or takes a
 * member of a module that it requires, an assignment to a name in parentheses, `satisfies` in front of a
 * property, an empty array in parentheses, an alias with a parameter that nothing uses, a class that repeats
 * a member of an interface as an accessor, a union that `===` narrows to a literal, an interface that names
 * its members by itself, a function that takes a type from an assertion, an intersection of an enum with the value
 * of a member, a wrong argument in a callback, and recursive types on which only TypeScript 6 runs out of stack.
 */
export async function dependsOnTypeScriptVersion({ code, filename, language, ...testCase }) {
  if (testCase.project) return askInProject({ code, filename, language, ...testCase }, dependsOnTypeScriptVersion);
  const tsconfigRootDir = typedRootOf({ language });
  const filePath = resolve(tsconfigRootDir, filename ?? (language.jsx ? "react.tsx" : "file.ts"));
  const parserOptions = { ...language.parserOptions, tsconfigRootDir, ecmaFeatures: { jsx: language.jsx } };
  restoreTypedFile(filePath, parserOptions);
  const { services } = typescriptParser.parseForESLint(code, { ...parserOptions, filePath });
  const file = services.program.getSourceFile(filePath);
  if (ts.isSourceFileJS(file) && declaresByAssignment(file)) return true;
  if ([aliasesMemberOfRequire, declaresNameInParentheses, readsThroughSatisfies, storesEmptyArrayInParentheses, hasUnusedAliasParameter, repeatsAccessorOfInterface].some((differs) => differs(file))) return true;
  const checker = services.program.getTypeChecker();
  if ([readsUnionComparedWithLiteral, namesMemberByItself, takesTypeFromAssertion, joinsEnumWithValue].some((differs) => differs(file, checker))) return true;
  try {
    compareAssertedTypes(file, checker);
    return services.program.getSemanticDiagnostics(file).some((error) => CIRCULAR.has(error.code) || isWrongArgumentInCallback(error, file));
  } catch (error) {
    if (error instanceof RangeError) return true;
    throw error;
  }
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
 * Writes the project that a case carries to a new temp folder, and asks something about the case in it.
 *
 * `lintWithOriginal` and `dependsOnTypeScriptVersion` call it for a case with `project`. A rule that reads
 * other files, or asks the TypeScript checker, cannot run without them. `recorder.cjs` names the folder
 * `/recorded-project` in every path of the case.
 *
 * @param ask - Gets the case with the paths of the temp folder.
 */
async function askInProject({ project, ...testCase }, ask) {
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
    const linted = testCase.filename && moved(resolve(testCase.cwd ?? parserOptions.tsconfigRootDir, testCase.filename));
    // The property test changes the code. Other files can read it from the disk through a link.
    if (linted && fs.existsSync(linted)) fs.writeFileSync(linted, testCase.code);
    // A test that hands over a built `ts.Program` leaves no project name behind
    const typed = parserOptions.project || parserOptions.projectService ? {} : { project: "./tsconfig.json" };
    const result = await ask({
      ...testCase,
      cwd: moved(testCase.cwd) ?? tsconfigRootDir,
      filename: linted,
      language: { ...testCase.language, parserOptions: { ...parserOptions, ...typed, tsconfigRootDir } },
    });
    // Errors name files, and the temp folder has a new name every time
    return JSON.parse(JSON.stringify(result).replaceAll(root, "/recorded-project"));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
    // The property test makes thousands of projects, and all of them together do not fit in memory
    typescriptParser.clearCaches();
    replaced = undefined;
  }
}

/** Puts recorded answers in place of the resolvers of a test that are JavaScript code. */
function withRecordedAnswers(settings, answers) {
  if (settings["import-x/resolver-next"]) {
    const { resolve: answer } = createRequire(import.meta.url)(TABLE_RESOLVER);
    const { name } = [settings["import-x/resolver-next"]].flat()[0];
    return { ...settings, "import-x/resolver-next": [{ name, interfaceVersion: 3, resolve: (specifier, file) => answer(specifier, file, { answers }) }] };
  }
  const key = "import-x/resolver" in settings ? "import-x/resolver" : "import/resolver";
  const resolvers = typeof settings[key] === "string" ? { [settings[key]]: null } : settings[key];
  return { ...settings, [key]: Object.fromEntries(Object.entries(resolvers).map(([name, options]) => (name === "webpack" ? [TABLE_RESOLVER, { answers }] : [name, options]))) };
}

/** Counts the cases with files, so that no case sees what the caches of the plugins kept for another. */
let round = 0;
const forgetful = new WeakSet();

/**
 * Makes a `ModuleCache` of the import plugins forget everything between two cases.
 *
 * Its entries hold for 30 seconds and ignore some options, so results would depend on the order.
 */
function forgetBetweenCases(ModuleCache) {
  if (!ModuleCache || forgetful.has(ModuleCache)) return;
  forgetful.add(ModuleCache);
  const { get, set } = ModuleCache.prototype;
  ModuleCache.prototype.set = function (key, value) {
    return set.call(this, `${round}:${key}`, value);
  };
  ModuleCache.prototype.get = function (key, settings) {
    return get.call(this, `${round}:${key}`, settings);
  };
}

/**
 * Lints a case of a package whose rules read other files, in the folder of those files.
 *
 * `lintWithOriginal` calls it. The rules take paths in options from the folder that ESLint was
 * started in, and some keep what they learned from one case for the next one.
 */
async function lintWithFiles(name, folder, testCase) {
  const { resolved, hidesPackageJson, ...real } = withRealPaths(testCase, folder);
  round++;
  forgetBetweenCases(createRequire(import.meta.url)("eslint-module-utils/ModuleCache").default);
  forgetBetweenCases((await import("eslint-plugin-import-x/utils")).ModuleCache);
  // `eslint-plugin-import-x` keeps the exports of a file by path and settings for the whole process. With
  // one worker, a case then sees what another one made of the same file
  real.settings = { ...real.settings, "eslint-parity/round": round };
  if (resolved) real.settings = withRecordedAnswers(real.settings, resolved);
  // `run-original.mjs` does this for its worker threads, which are not allowed to
  if (process.cwd() !== folder) process.chdir(folder);
  const { existsSync } = fs;
  const patched = async (run) => {
    if (hidesPackageJson) fs.existsSync = (path) => !String(path).endsWith("package.json") && existsSync(path);
    syncBuiltinESMExports();
    try {
      return await run();
    } finally {
      fs.existsSync = existsSync;
      syncBuiltinESMExports();
    }
  };
  // A test can run in a folder of its own inside the files
  const lint = (options) => patched(() => lintWithOriginal(name, { ...real, options, cwd: real.cwd ?? folder, inFiles: true }));
  // The rule keeps its list of exports as long as `src` stays the same, with changes that linted
  // code made to it. Another `src` makes it forget them.
  if (testCase.rule === "no-unused-modules") await lint([{ unusedExports: true, src: [join(fixturesOf(name), "bar.js")] }]);
  const result = await lint(real.options);
  return result.reports ? { ...result, reports: withRecordedPaths(result.reports, real.code, folder) } : JSON.parse(withoutRealPaths(JSON.stringify(result), folder));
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
const namesAwaitInModule = (code, jsx, sourceType = "module") => sourceType === "module" && readsAsName("await", code, { sourceType, ecmaFeatures: { jsx }, jsx });

/**
 * The name that the config gives the plugin.
 *
 * It is short, unless a comment such as `eslint-disable-line @next/next/no-img-element` uses the name
 * that configs usually give this plugin. Then the comment has to work.
 *
 * @param name - npm name of the plugin.
 * @param code - The program of the case.
 */
function pluginNameFor(name, code) {
  const usual = name.replace(/-eslint-plugin$/, "").replace(/(^|\/)eslint-plugin(?:-|$)/, "$1").replace(/\/$/, "");
  return /eslint(?:-(?:dis|en)able|\s)/.test(code) && code.includes(`${usual}/`) ? usual : "p";
}

/**
 * Whether a line break stands between `await` and `using`.
 *
 * The specification then sees two statements. TypeScript's parser still reads one `await using`
 * declaration. The property test puts line breaks between tokens and so finds this place.
 */
const splitsAwaitUsing = (code) => Array.from(code.matchAll(/\bawait\b((?:\s|\/\*[^]*?\*\/|\/\/[^\n]*)*)\busing\b/g)).some(([, between]) => between.includes("\n"));

/**
 * Turns on other rules next to the rule of a case, with their default options.
 *
 * `lintWithOriginal` calls it for a case with `also`. `metamorphic.mjs` names all other rules of the
 * plugin there. A recorded case names a rule of ESLint itself. A rule that needs types would end the
 * run of a case without a project, so it stays off there.
 */
function otherRules(names, rules, pluginName, isTyped) {
  const canRun = (rule) => isTyped || !rules[rule]?.meta?.docs?.requiresTypeChecking;
  return Object.fromEntries(names.filter(canRun).map((rule) => [pluginName && Object.hasOwn(rules, rule) ? `${pluginName}/${rule}` : rule, "error"]));
}

/**
 * @param name - npm name of the original plugin.
 * @param testCase - A recorded case, or one made by a property test. `also` names other rules to turn on. The
 *   reports of the ones of ESLint itself count too, for a rule that only changes what those report.
 * @returns Every report in source order, or `fatal` when the original cannot parse the code.
 */
export async function lintWithOriginal(name, testCase) {
  if (testCase.project) return askInProject(testCase, (moved) => lintWithOriginal(name, moved));
  const folder = filesFolderOf(name);
  if (folder && !testCase.inFiles) return lintWithFiles(name, folder, testCase);
  // `prettier/prettier` formats by the name of the file. Its tests read these with parsers or processors
  // for other languages, and Oxlint lints none of them.
  if (testCase.rule === "prettier" && /\.(graphql|json|mdx|vue)$/.test(testCase.filename ?? "")) {
    return { fatal: "a file of a language that Oxlint does not lint" };
  }
  const { rules, plugin } = await load(name);
  // The plugin keeps the version that it finds for `version: "detect"` as long as the process runs
  if (name === "eslint-plugin-react") createRequire(import.meta.url)("eslint-plugin-react/lib/util/version").resetDetectedVersion();
  const { language } = testCase;
  const typescript = isTypeScript(testCase);
  const babel = /babel|hermes/.test(language.parser ?? "");
  const cwd = testCase.cwd ?? join(import.meta.dirname, "originals", name.replace("/", "__"));
  const jsx = language.jsx ?? (typescript ? /\.tsx$/.test(testCase.filename ?? "") : true);
  // RuleTester runs every rule under this plugin name, and some tests disable their rule by it
  const pluginName = testCase.code.includes("rule-to-test/") ? "rule-to-test" : plugin ? pluginNameFor(name, testCase.code) : undefined;
  const ruleId = pluginName ? `${pluginName}/${testCase.rule}` : testCase.rule;
  if (typescript && hasRepeatedStatement(testCase.code, jsx, language.sourceType)) {
    return { fatal: "the TypeScript parser of the original lists a statement twice" };
  }
  if (typescript && namesAwaitInModule(testCase.code, jsx, language.sourceType)) {
    return { fatal: "the TypeScript parser of the original reads await as a name in a module" };
  }
  if (typescript && splitsAwaitUsing(testCase.code)) {
    return { fatal: "the TypeScript parser of the original reads one declaration over a line break between await and using" };
  }
  // A typed test names its project. Its file has to be one that project includes.
  const typedRoot = typedRootOf(testCase);
  const babelOptions = { requireConfigFile: false, babelOptions: { babelrc: false, configFile: false, presets: BABEL_PRESETS, parserOpts: { plugins: BABEL_SYNTAX } } };
  // Imported files can have another parser than the linted one
  const importsWithBabel = !babel && JSON.stringify(testCase.settings ?? {}).includes("@babel/eslint-parser");
  const parserOptions = { ...language.parserOptions, ...(importsWithBabel && babelOptions), ...(typedRoot && { tsconfigRootDir: typedRoot }), ecmaFeatures: { jsx, globalReturn: language.globalReturn } };
  const fileName = testCase.filename ?? (typescript ? (jsx ? "react.tsx" : "file.ts") : "test.js");
  const filename = isAbsolute(fileName) ? fileName : join(typedRoot ?? cwd, fileName);
  const config = {
    // ESLint skips non-JavaScript files when the only pattern is `**/*`
    files: ["**/*.*", "**/{*,.*}"],
    ...(pluginName && { plugins: { [pluginName]: { rules } } }),
    rules: { [ruleId]: ["error", ...testCase.options], ...(testCase.also && otherRules(testCase.also, rules, pluginName, Boolean(typedRoot))) },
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
        parserOptions: { ...parserOptions, ...babelOptions },
      }),
    },
  };
  // The Babel parser has no scope manager for ESLint 10 yet. Rules that only help a rule of ESLint itself
  // run without the removed APIs, and the ports of ESLint's rules follow version 10
  const helpsCoreRule = testCase.also?.some((rule) => !Object.hasOwn(rules, rule));
  const Linter = (NEEDS_ESLINT_9.has(name) && !helpsCoreRule) || (babel && !typescript) ? Linter9 : Linter10;
  if (typedRoot && typescript) restoreTypedFile(filename, parserOptions);
  let messages;
  try {
    // ESLint lints nothing outside its folder, and a test may name a file like `/app/layout.tsx`
    const base = relative(cwd, filename).startsWith("..") ? parse(filename).root : cwd;
    // ESLint leaves this folder out, and the tests of `eslint-plugin-prettier` turn that off
    const configs = filename.includes("/node_modules/") ? [{ ignores: ["!**/node_modules/"] }, config] : config;
    const verify = () => new Linter({ cwd: base }).verify(testCase.code, configs, { filename });
    messages = testCase.mockedFile === undefined ? verify() : withMockedFile(testCase.mockedFile, verify);
  } catch (error) {
    const report = reportOfThrow(testCase.rule, error);
    const crash = error.message.split("\n")[0];
    return report ? { reports: [report] } : { crash, ...(crash.startsWith('Key "rules":') && { refused: true }) };
  }
  const fatal = messages.find((message) => message.fatal);
  // Some tests hold TypeScript but name no parser. Oxc reads both, so the original should too.
  if (fatal && !typescript) {
    const retry = await lintWithOriginal(name, { ...testCase, language: { ...language, parser: "@typescript-eslint/parser", jsx: true } });
    // Says so, because the Rust runner has to read this code as TypeScript too
    return retry.reports ? { ...retry, typescript: true } : { fatal: fatal.message };
  }
  if (fatal) return { fatal: fatal.message };
  // The import plugins report what a resolver throws. A mistake in their own code is no answer about
  // the program, and its stack trace names places on this computer.
  const broken = messages.find(({ message }) => /^Resolve error: \w*Error: .*\n +at /u.test(message));
  if (broken) return { crash: broken.message.split("\n")[0] };
  // Without this check, a file ESLint never linted would count as clean
  const unlinted = messages.find((message) => message.ruleId === null && /No matching configuration|ignored/.test(message.message));
  if (unlinted) return { crash: unlinted.message.replace(/\/\S+/g, "<path>") };
  const counted = [ruleId, ...(testCase.also ?? []).filter((rule) => !Object.hasOwn(rules, rule))];
  return {
    reports: messages
      // Problems with the config or a directive comment carry no rule
      .filter((message) => counted.includes(message.ruleId))
      .map(({ fix, ...message }) => ({ ...message, ...(fix && isApplied(fix) && { fix }) }))
      .map((message) => ({
        // The full path would name the folder of this checkout. `case.rs` cuts it the same way.
        message: message.message.replaceAll(filename, fileName),
        // A report on line 0 is about the whole file. A span can only name the first line.
        line: Math.max(message.line, 1),
        column: message.column,
        ...(message.endLine !== undefined && realEnd(testCase.code, message)),
        ...(message.fix && { fixed: applyFix(testCase.code, message.fix) }),
        ...(message.suggestions?.length && {
          suggestions: message.suggestions.map(({ desc, fix }) => ({ message: desc, fixed: applyFix(testCase.code, fix) })),
        }),
        ...((message.fix || message.suggestions?.length) && { ranges: [message.fix, ...(message.suggestions ?? []).map(({ fix }) => fix)].filter(Boolean).map((fix) => placeOf(testCase.code, fix)) }),
      })),
  };
}
