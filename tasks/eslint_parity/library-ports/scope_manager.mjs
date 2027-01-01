/**
 * The scopes that `eslint-scope` and `@typescript-eslint/scope-manager` give ESLint, in the words of
 * `port_cases/scope_manager.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint";
import globals from "globals";
import { losesConstraint } from "../reads-as-name.mjs";
import { changedProgram, recordedPrograms } from "./shared/programs.mjs";

const linter = new Linter();

const range = ({ range: [start, end] }) => `${start}-${end}`;
/** `function-expression-name` and `tsEnum` as the port names them. */
const kindOf = (type) => type.split("-").map((part) => part[0].toUpperCase() + part.slice(1)).join("");

function describe(manager) {
  const index = new Map(manager.scopes.map((scope, at) => [scope, at]));
  const lines = [];
  for (const scope of manager.scopes) {
    const block = scope.block.type === "Program" ? "program" : range(scope.block);
    lines.push(`${index.get(scope)} ${kindOf(scope.type)} ${block} upper ${scope.upper ? index.get(scope.upper) : "-"} variables of ${index.get(scope.variableScope)} strict ${scope.isStrict} children ${scope.childScopes.map((child) => index.get(child)).join(",")}`);
    let { variables } = scope;
    // The port keeps only the globals that the file mentions, in the order of their first mention
    if (scope.type === "global") variables = variables.filter((variable) => variable.defs.length > 0 || variable.references.length > 0).sort((a, b) => (a.name < b.name ? -1 : 1));
    for (const variable of variables) {
      const definitions = variable.defs.map((definition) => `${definition.type.replace(/^TS/, "Ts").replace("TsEnumMemberName", "TsEnumMember")}@${range(definition.name)}(${range(definition.node)})`);
      const setting = variable.writeable === undefined ? "-" : variable.writeable ? "writable" : "readonly";
      lines.push(` var ${variable.name.toWellFormed()} global ${setting} defs ${definitions.join(",")} ids ${variable.identifiers.map(range).join(",")} refs ${variable.references.map((reference) => range(reference.identifier)).join(",")}`);
    }
    for (const reference of scope.references) {
      const { identifier, resolved, writeExpr } = reference;
      lines.push(` ref ${identifier.name}@${range(identifier)} from ${index.get(reference.from)} read ${reference.isRead()} write ${reference.isWrite()} init ${Boolean(reference.init)} type ${reference.isTypeReference ?? false} value ${reference.isValueReference ?? true} of ${writeExpr ? range(writeExpr) : "-"} to ${resolved ? `${index.get(resolved.scope)}:${resolved.name}` : "-"}`);
    }
    // A type of `lib.d.ts` is a variable that no value can refer to
    const state = (variable) => (variable?.defs.length > 0 ? " declared" : variable && scope.type === "global" ? " known" : "");
    lines.push(` through ${scope.through.map(({ identifier }) => `${range(identifier)}${state(scope.set.get(identifier.name))}`).join(",")}`);
  }
  return lines.map((line) => `${line}\n`).join("");
}

const FILES = { script: "file.js", module: "file.mjs", commonjs: "file.cjs", jsx: "file.jsx", ts: "file.ts", tsx: "file.tsx" };

export function want({ code, type, config = {} }) {
  let found;
  const rule = { create: (context) => ({ Program: () => (found = describe(context.sourceCode.scopeManager)) }) };
  const { ecmaVersion, parserOptions } = config.settings?.languageOptions ?? {};
  const isTypescript = type.startsWith("ts");
  const languageOptions = {
    sourceType: isTypescript || type === "jsx" ? "module" : type,
    ...(ecmaVersion && { ecmaVersion }),
    parserOptions: { ...parserOptions, ...(type.endsWith("sx") && { ecmaFeatures: { jsx: true } }) },
    // A flat config has no environments, so it lists their names
    globals: { ...Object.assign({}, ...Object.keys(config.env ?? {}).map((name) => globals[name])), ...config.globals },
    ...(isTypescript && { parser: typescriptParser }),
  };
  const messages = linter.verify(code, { files: ["**/*.{js,mjs,cjs,jsx,ts,tsx}"], plugins: { p: { rules: { scopes: rule } } }, rules: { "p/scopes": "error" }, languageOptions }, { filename: FILES[type] });
  if (messages.some((message) => message.fatal)) return undefined;
  if (isTypescript && losesConstraint(code, { ecmaFeatures: { jsx: type === "tsx" } })) return undefined;
  // Comments of the program can give warnings of their own
  if (found === undefined) throw new Error(`ESLint did not run the rule: ${messages[0]?.message}`);
  return found;
}

export const seeds = () => recordedPrograms().slice(0, 300);

const NAMES = ["a", "b", "React", "h", "F", "Foo", "Fragment", "Map", "T", "É"];

/** Elements, and the names that a JSX factory can have. */
function jsxProgram({ pick, chance, some }) {
  const name = () => pick(["Foo", "a", "h", "React", "a:b", "Foo:h", "this", "this.a", "Foo.a", "É", "é", "$a", "_a", "F", "a-b", "div"]);
  const element = (depth) => {
    const tag = name();
    const children = depth > 0 ? some(2, () => pick([() => element(depth - 1), () => `{${pick(NAMES)}}`, () => "text"])()).join("") : "";
    if (chance(20)) return `<>${children}</>`;
    const attributes = pick(["", "", ` b={${pick(NAMES)}}`, " F='a'", ` {...${pick(NAMES)}}`]);
    return chance(40) ? `<${tag}${attributes} />` : `<${tag}${attributes}>${children}</${tag}>`;
  };
  const comments = some(2, () => pick(["/** @jsx h */", "/* @jsx\n h.a x */", "/* @jsx a-b */", "/* @jsxFrag F */", "/* @jsxFrag a.b\n@jsx React */", "/* @jsxRuntime classic */", "/* @jsxRuntime automatic */", "/* @jsxImportSource x */", "// @jsx h", "/* @JSX h @jsxfrag F */", "/* @ @jsx h */", "/* @jsx */", "/* x@jsx h */", "/* @jsxRuntime  other */"]));
  const declarations = some(3, () => pick([`import ${pick(NAMES)} from "r";`, `import * as ${pick(NAMES)} from "r";`, `const ${pick(NAMES)} = 1;`, `function ${pick(NAMES)}() {}`, `/* @jsx ${pick(["h", "F"])} */`, "/* global React */"]));
  const body = some(3, () => pick([() => `${element(2)};`, () => `function g(${pick(NAMES)}) { return ${element(1)}; }`, () => `{ let ${pick(NAMES)}; ${element(1)}; }`])(), 1);
  if (chance(25)) comments.splice(pick([0, comments.length]), 0, '"use strict";');
  return { code: [...comments, ...declarations, ...body].join("\n"), type: pick(["jsx", "tsx", "tsx", "tsx"]) };
}

/** Targets of assignments with assertions around them, signatures and exports of TypeScript. */
function typescriptProgram({ pick, chance, some }) {
  const name = () => pick(["a", "b", "c", "T", "N", "Map", "Promise"]);
  const type = (depth) => pick([name, () => `${name()}.${name()}`, () => `typeof ${name()}`, () => (depth > 0 ? pick([() => `{ ${name()}: ${type(depth - 1)}; ${name()}(${name()}): ${name()} }`, () => `(${name()}: ${type(depth - 1)}, ...${name()}) => ${type(depth - 1)}`, () => `${type(depth - 1)} extends (infer ${name()}${chance(40) ? ` extends ${name()}` : ""})[] ? ${name()} : ${name()}`, () => `{ [${name()} in ${name()} as ${name()}]: ${name()} }`, () => `${name()}<${type(depth - 1)}>`])() : name())])();
  const target = (depth) => pick([name, () => `${name()}.${name()}`, () => `${name()}[${name()}]`, () => "this.#a", ...(depth > 0 ? [() => `(${target(depth - 1)} as ${type(1)})`, () => `(<${type(1)}>${target(depth - 1)})`, () => `${target(depth - 1)}!`, () => `(${target(depth - 1)} satisfies ${type(1)})`, () => `(${target(depth - 1)})`] : [])])();
  const pattern = () => pick([() => `[${target(2)}]`, () => `[${target(2)} = ${name()}, ...${target(1)}]`, () => `{ [${name()}]: ${target(2)}, ...${target(1)} }`, () => `{ a: ${target(2)} = ${name()} }`, () => target(3)])();
  const parameter = () => pick([name, () => `${name()} = ${name()}`, () => `{ ${name()}, [${name()}]: d = ${name()} }`, () => `[e = ${name()}]: ${type(1)}`])();
  const parameters = () => [...some(2, parameter), ...(chance(35) ? [`...${pick(["f", `[g = ${name()}, { [${name()}]: i }]`, `[j]: ${type(1)}`])}`] : [])].join(", ");
  const lines = some(3, () => pick([
    () => `(${pattern()} = ${name()});`, () => `(${pattern()} ${pick(["+=", "??="])} ${name()});`, () => `${target(3)}++;`, () => `--${target(3)};`,
    () => `for (${pattern()} ${pick(["of", "in"])} ${name()});`,
    () => `type ${name()} = ${type(2)};`, () => `interface ${name()} { m(${parameters()}): ${type(1)}; new <T>(${parameters()}): T; (this: T): ${name()} }`,
    () => `declare function k(${parameters()}): ${type(1)};`, () => `function l(${parameters()}) { var ${name()}; }`, () => `((${parameters()}) => ${name()});`,
    () => `export { ${chance(40) ? "type " : ""}${name()} as x${pick(["1", "2"])} };`, () => `export type { ${name()} as x3 };`,
    () => `let ${name()} = 1;`, () => `namespace ${name()} { export const ${name()} = 1; }`, () => `enum ${name()} { a, "b", c = a }`,
  ])(), 1);
  // A private name needs a class around it
  const code = lines.join("\n");
  return { code: code.includes("#a") && !/\b(export|namespace)\b/.test(code) ? `class K { #a; static { ${code} } }` : code.replaceAll("this.#a", "a"), type: "ts" };
}

/** Names that some versions of ECMAScript or some kinds of files have, and comments about them. */
function globalsProgram({ pick, chance, some }) {
  const name = () => pick(["a", "b", "Map", "Object", "JSON", "Promise", "BigInt", "Atomics", "WeakRef", "Iterator", "Float16Array", "Temporal", "globalThis", "toString", "exports", "module", "require", "global", "window"]);
  const setting = () => pick([name, () => `${name()}:writable`, () => `${name()} : true`, () => `${name()}: off`, () => `${name()}:`, () => `:${name()}`, () => `${name()} :`, () => `${name()}:readonly,`])();
  const comments = chance(60) ? some(2, () => `/* ${pick(["global", "globals", "global", "exported"])} ${some(3, setting, 1).join(pick([" ", ", ", ","]))} */`) : [];
  return { code: [...comments, ...some(4, () => pick([() => `${name()};`, () => `var ${name()};`, () => `${name()} = 1;`, () => `(function (a = ${name()}) { var ${name()}; })();`])(), 1)].join("\n"), type: pick(["script", "module", "commonjs", "ts"]) };
}

/** Before ES2015 no file is a module. */
const VERSIONS = [3, 5, 6, 8, 2015, 2017, 2020, 2021, 2024, 2025, 2026];

export function generate(random) {
  const { pick, chance } = random;
  if (chance(20)) {
    const options = { ...(chance(25) && { jsxPragma: pick(["h", "F", null]) }), ...(chance(25) && { jsxFragmentName: pick(["F", "Fragment"]) }) };
    return { ...jsxProgram(random), ...(Object.keys(options).length > 0 && { config: { settings: { languageOptions: { parserOptions: options } } } }) };
  }
  if (chance(25)) return typescriptProgram(random);
  if (chance(20)) {
    const input = globalsProgram(random);
    const ecmaVersion = pick(VERSIONS);
    const config = { ...(input.type !== "ts" && chance(60) && { settings: { languageOptions: { ecmaVersion } } }), ...(chance(20) && { globals: { a: "writable", b: "readonly", Map: "off" } }), ...(chance(20) && { env: { browser: true } }) };
    if (config.settings && ecmaVersion <= 5) input.type = "script";
    return { ...input, ...(Object.keys(config).length > 0 && { config }) };
  }
  const input = changedProgram(random);
  const config = {
    ...(input.type !== "ts" && chance(10) && { settings: { languageOptions: { ecmaVersion: pick([3, 5, 2015]) } } }),
    ...(input.type === "script" && chance(10) && { settings: { languageOptions: { parserOptions: { ecmaFeatures: { globalReturn: true } } } } }),
    ...(chance(10) && { globals: { a: "writable", b: "readonly", foo: "off", x: "readonly" } }),
  };
  // ES3 and ES5 have neither modules nor blocks with scopes, and read newer words as names
  if (config.settings?.languageOptions.ecmaVersion <= 5) {
    if (/\b(let|const|class|yield|await)\b|=>|`|\.\.\.|\bof\b/.test(input.code)) delete config.settings;
    else input.type = "script";
  }
  return { ...input, ...(Object.keys(config).length > 0 && { config }) };
}
