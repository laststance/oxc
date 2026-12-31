/**
 * What `ReferenceTracker` of `@eslint-community/eslint-utils` finds, in the words of
 * `port_cases/reference_tracker.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import { CALL, CONSTRUCT, READ, ReferenceTracker } from "@eslint-community/eslint-utils";
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint";

const linter = new Linter();

/** `[[name, {read, call, construct, properties}]]` as a trace map of the original. */
const traceMapOf = (entries = []) =>
  Object.fromEntries(entries.map(([name, map]) => [name, { ...traceMapOf(map.properties), ...(map.read && { [READ]: true }), ...(map.call && { [CALL]: true }), ...(map.construct && { [CONSTRUCT]: true }) }]));

export function want({ code, type, map }) {
  const found = [];
  const rule = {
    create: (context) => ({
      "Program:exit"(program) {
        const tracker = new ReferenceTracker(context.sourceCode.getScope(program));
        for (const { node, path } of tracker.iterateGlobalReferences(traceMapOf(map))) found.push(`${node.type}@${node.range[0]} ${path.join(".")}`);
      },
    }),
  };
  const config = {
    files: ["**/*.{js,ts}"],
    plugins: { p: { rules: { track: rule } } },
    rules: { "p/track": "error" },
    languageOptions: { sourceType: type === "script" ? "script" : "module", ...(type === "ts" && { parser: typescriptParser }) },
  };
  const messages = linter.verify(code, config, { filename: type === "ts" ? "file.ts" : "file.js" });
  if (messages.some((message) => message.fatal)) return undefined;
  if (messages.length > 0) throw new Error(`ESLint did not run the rule: ${messages[0].message}`);
  return found.map((line) => `${line}\n`).join("");
}

export const seeds = () => [];

const GLOBALS = ["Math", "JSON", "Object", "a", "b", "Reflect"];
const GLOBAL_OBJECTS = ["window", "globalThis", "self", "global"];
const PROPERTIES = ["a", "b", "PI", "max", "Math", "1", "prototype"];

export function generate(random) {
  const { pick, chance, some, below } = random;
  const type = pick(["module", "module", "script", "ts"]);
  /** A trace map that asks for some of the names, a few levels deep. */
  const entries = (names, depth) =>
    [...new Set(some(3, () => pick(names), 1))].map((name) => [
      name,
      { ...(chance(40) && { read: true }), ...(chance(50) && { call: true }), ...(chance(35) && { construct: true }), ...(depth > 0 && chance(60) && { properties: entries(PROPERTIES, depth - 1) }) },
    ]);
  const map = entries(GLOBALS, 2);
  const tracked = map.map(([name]) => name);
  const locals = ["x", "y", "z"];

  const global = () => (chance(70) ? pick(tracked) : pick([...GLOBALS, ...GLOBAL_OBJECTS]));
  const name = () => (chance(45) ? pick(locals) : global());
  const key = () => pick([() => `.${pick(PROPERTIES.filter((property) => property !== "1"))}`, () => `?.${pick(["a", "b", "Math"])}`, () => `["${pick(PROPERTIES)}"]`, () => `[\`${pick(PROPERTIES)}\`]`, () => `["M" + "ath"]`, () => `[${pick(["1", "0 + 1", "'P' + 'I'", "x", "null", "1n", "/a/"])}]`, () => `.${pick(tracked)}`, () => `["${pick(tracked)}"]`])();
  const reference = (depth) => {
    let text = chance(30) ? `${pick(GLOBAL_OBJECTS)}${chance(80) ? `.${pick(tracked)}` : key()}` : name();
    for (let index = below(3); index > 0; index--) text += key();
    if (depth > 0 && chance(30)) {
      text = pick([
        () => `(${reference(depth - 1)} || ${text})`,
        () => `(${text} && ${reference(depth - 1)})`,
        () => `(x ? ${text} : ${reference(depth - 1)})`,
        () => `(${text} ? x : y)`,
        () => `(x, ${text})`,
        () => `(${text}, x)`,
        () => `(${pick(locals)} ${pick(["=", "||=", "+="])} ${text})`,
        ...(type === "ts" ? [() => `(${text} as any)`, () => `${text}!`, () => `(${text} satisfies any)`, () => `(<any>${text})`, () => `${text}<string>`] : []),
      ])();
    }
    return text;
  };
  const use = () => pick([(value) => `${value}()`, (value) => `new (${value})()`, (value) => `${value}`, (value) => `${value}?.()`, (value) => `(${value})${key()}()`, (value) => `f(${value})`, (value) => `${value}${key()}`])(reference(2));
  const pattern = (depth) =>
    depth <= 0 || chance(35)
      ? pick(locals)
      : `{ ${some(3, () => pick([() => `${pick(PROPERTIES.filter((property) => property !== "1"))}: ${pattern(depth - 1)}`, () => `${pick(tracked)}: ${pattern(depth - 1)}`, () => pick(tracked), () => `${pick(tracked)} = x`, () => `"${pick(PROPERTIES)}": ${pattern(depth - 1)}`, () => `["${pick(tracked)}"]: ${pattern(depth - 1)} = y`, () => `[${pick(["'M' + 'ath'", "x", "1"])}]: ${pattern(depth - 1)}`, () => `...${pick(locals)}`])(), 1).join(", ")} }`;
  const statement = (depth) =>
    pick([
      () => `${use()};`,
      () => `${use()};`,
      () => `${pick(["var", "let", "const"])} ${pattern(2)} = ${reference(2)};`,
      () => `(${pattern(2)} = ${reference(2)});`,
      () => `[${pick(locals)} = ${reference(1)}] = [];`,
      () => `({ p: ${pick(locals)} = ${reference(1)} } = {});`,
      () => `({ ${pick(locals)} = ${reference(1)} } = {});`,
      () => `function f${below(99)}(${pattern(2)} = ${reference(1)}) { ${depth > 0 ? statement(depth - 1) : ""} }`,
      () => `${pick(locals)} = ${reference(2)};`,
      () => `${pick(locals)} = ${pick(locals)};`,
      () => `{ let ${name()} = ${reference(1)}; ${depth > 0 ? statement(depth - 1) : ""} }`,
      () => (chance(30) ? `${name()} = 1;` : `${name()}.p = 1;`),
      () => (chance(30) ? `var ${global()};` : `${use()};`),
      ...(type === "ts" ? [() => `class C implements ${global()}.${pick(PROPERTIES.filter((property) => property !== "1"))} {}`, () => `let t: typeof ${global()};`] : []),
    ])();
  const code = some(5, () => statement(2), 1).join("\n");
  // Only a name that ESLint knows as a global is tracked
  const known = [...new Set([...tracked, ...GLOBAL_OBJECTS])].filter(() => chance(85));
  return { code: `/* global ${known.join(", ")}, x */\n${code}`, type, map };
}
