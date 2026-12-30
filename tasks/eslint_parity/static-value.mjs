/**
 * Compares `utils/static_value.rs` with `getStaticValue` of `@eslint-community/eslint-utils` on
 * generated programs, the way `property.mjs` compares a rule.
 *
 * `node static-value.mjs [--cases 10000] [--seed 1]`. A program that differs goes to
 * `static_value/cases.jsonl` with the value of the original, and `cargo test` checks it from
 * then on. `node static-value.mjs --add '<code>'` adds one program by hand.
 */
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { join } from "node:path";
import { types } from "node:util";
import { getStaticValue } from "@eslint-community/eslint-utils";
import { Linter } from "eslint";
import * as typescriptParser from "@typescript-eslint/parser";
import { pathOf } from "./builtins.mjs";

// `static_value.rs` counts the local time as UTC
process.env.TZ = "UTC";
const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const at = args.indexOf(name);
  return at < 0 ? fallback : args.splice(at, 2)[1];
};
const count = Number(flag("--cases", "10000"));
const seed = Number(flag("--seed", "1"));
const added = flag("--add");

// #region Text of a value, the same as `describe` in `static_value.rs`

const drained = new WeakMap();
function describe(value) {
  if (value === null) return "null";
  if (typeof value === "string") return JSON.stringify(value);
  if (typeof value === "bigint") return `${value}n`;
  if (typeof value === "symbol") return `Symbol(${JSON.stringify(value.description)})`;
  if (Object.is(value, -0)) return "-0";
  if (typeof value !== "object" && typeof value !== "function") return String(value);
  const path = pathOf(value);
  if (path) return path;
  const all = (values) => values.map(describe).join(", ");
  if (Array.isArray(value)) return `[${Array.from(value, (item, index) => (index in value ? describe(item) : "hole")).join(", ")}]`;
  // Not `instanceof`, because `{ __proto__: new Map() }` is no map
  if (types.isRegExp(value)) return `RegExp(${JSON.stringify(String(value))})`;
  if (types.isMap(value)) return `Map(${[...value].map(all).join("; ")})`;
  if (types.isSet(value)) return `Set(${all([...value])})`;
  if (types.isDate(value)) return `Date(${value.getTime()})`;
  if (types.isBoxedPrimitive(value)) return `Object(${describe(value.valueOf())})`;
  const prototype = Object.getPrototypeOf(value);
  const [, className] = /^(\w+)\.prototype$/.exec(pathOf(prototype)) ?? [];
  if (className?.endsWith("Iterator")) {
    // An iterator gives its items only once, and a value can hold it twice
    if (!drained.has(value)) drained.set(value, [...value]);
    return `${className}(${all(drained.get(value))})`;
  }
  const entries = Reflect.ownKeys(value).map((key) => `${describe(key)}: ${describe(value[key])}`);
  if (prototype !== Object.prototype) entries.unshift(`__proto__: ${describe(prototype)}`);
  return `{${entries.join(", ")}}`;
}

// #endregion

// #region The value that the original gives

const linter = new Linter();
const rules = {
  value: {
    create: (context) => ({
      CallExpression(node) {
        if (node.callee.name !== "use") return;
        const found = getStaticValue(node.arguments[0], context.sourceCode.getScope(node.arguments[0]));
        context.report({ node, message: "{{value}}", data: { value: found ? describe(found.value) : "none" } });
      },
    }),
  },
};
const config = {
  files: ["**/*.ts"],
  plugins: { p: { rules } },
  rules: { "p/value": "error" },
  languageOptions: { parser: typescriptParser },
};

/** @returns The text of the value, or `undefined` if the parser refuses the program. */
function originalValue(code) {
  const [message] = linter.verify(code, config, { filename: "file.ts" });
  return message?.fatal ? undefined : message?.message;
}

// #endregion

// #region Programs

let state = seed;
/** Mulberry32, so that a seed gives the same programs again. */
function random() {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
const below = (limit) => Math.floor(random() * limit);
const pick = (list) => list[below(list.length)];
const chance = (percent) => random() * 100 < percent;

const STRINGS = () => ["", "a", "b", "abc", " a b ", "1", "-1.5", "0x1F", "1e3", "0", "é", "ß", "İ", "😀", "a😀b", "\\ud83d", "\\ude00", "%20", "%F0%9F%98%80", "%zz", "%u0041", "/a/", "javascript:", "https://a.b/c?d=e&f#g", "length", "a,b", "\\n", "__proto__", "NaN", "Infinity", "1n", "2020-01-02", "2020-01-02T03:04:05.678Z", "2020-13-01", "+012345-01-01", "2020-01-02T03:04+09:00", pick(DATES), "undefined", "z".repeat(12), "[a", "g", "gi", "NFC", "NFD", "ΑΣ"];
/** Formats that V8 reads although no standard names them. */
const DATES = ["Jan 1 2020", "1 January 2020", "Thu, 01 Jan 1970 00:00:00 GMT", "2020/01/02", "01/02/2020", "1/2/20", "2020-1-2", "2020 01 02 03:04", "Jan 1", "12:30", "Mar 5 2020 5:07 PM", "Mar 5 2020 13:07 PM", "Mar 5 2020 5:07:08.9", "Mar 5 2020 5:07 EST", "Mar 5 2020 5:07 UTC+2", "Mar 5 2020 5:07 GMT-0330", "Mar 5 2020 5:07 +5:30", "foo 2020", "foo2020", "2020 foo", "2020 (foo) 3", "2020-01-02T", "2020-01-02T24:00", "2020-01-02T24:01", "2020-01-02 03:04Z", "-000000-01-01", "-000001-01-01", "2020-01-02T03:04:05.6789123456Z", "2020-01-02T03:04+0930", "2020-02-31", "32 1 2020", "1.2.2020", "10 10 10 10", "2020-01-02T03:04:60Z", "Jan-1-2020", "1-Jan-2020", "20:00:00::", "5::07 1 2 2020"];
const NUMBERS = ["0", "1", "2", "-1", "10", "16", "36", "0.5", "1.5", "2.5", "-2.5", "0.1", "0.2", "1e21", "1.45", "1.005", "123.456", "1e-7", "0.000001234", "255", "NaN", "Infinity", "-Infinity", "-0", "4294967296", "9007199254740993", "1e300", "5e-324", "100", "101", "1577836800000", "8.64e15", "0.49999999999999994", "65519", "1e16"];
const BIGINTS = ["0n", "1n", "2n", "-3n", "10n", "0x1fn", "9007199254740993n", "123456789012345678901234567890n"];
const REGEXPS = ["/a/", "/a/g", "/[/]b/iu", "/\\//gimsuyd", "/(?:)/v"];
const GLOBALS = ["Array", "Boolean", "Date", "Function", "JSON", "Map", "Math", "Number", "Object", "RegExp", "Set", "String", "Symbol", "BigInt", "Promise", "Reflect", "WeakMap", "Int8Array", "parseInt", "parseFloat", "isNaN", "isFinite", "escape", "encodeURI", "decodeURIComponent", "isPrototypeOf", "undefined", "unknownGlobal"];
const KEYS = ["length", "0", "1", "a", "b", "name", "size", "source", "flags", "lastIndex", "prototype", "constructor", "toString", "valueOf", "__proto__", "description", "at", "trim", "values", "join", "MAX_SAFE_INTEGER", "PI", "unicodeSets", "raw", "foo", "global", "of", "isArray", "from", "caller", "call"];
const BINARY = ["==", "!=", "===", "!==", "<", "<=", ">", ">=", "<<", ">>", ">>>", "+", "+", "+", "-", "*", "/", "%", "**", "|", "^", "&", "in", "instanceof"];
const MATH = ["abs", "ceil", "clz32", "floor", "fround", "f16round", "imul", "max", "min", "round", "sign", "sqrt", "trunc", "hypot", "pow", "acos", "acosh", "asin", "asinh", "atan", "atanh", "atan2", "cbrt", "cos", "cosh", "exp", "expm1", "log", "log1p", "log10", "log2", "sin", "sinh", "tan", "tanh", "random"];
/** Arguments that a function takes, by a letter for each: string, number, function, any. */
const STATIC = { "Array.isArray": "a", "Array.of": "aa", "Array.from": "a", BigInt: "a", Boolean: "a", Date: "", "Date.parse": "s", "Date.now": "", decodeURI: "s", decodeURIComponent: "s", encodeURI: "s", encodeURIComponent: "s", escape: "s", isFinite: "a", isNaN: "a", isPrototypeOf: "a", Map: "", Number: "a", "Number.isFinite": "a", "Number.isNaN": "a", "Number.isInteger": "a", "Number.parseFloat": "s", "Number.parseInt": "sn", Object: "a", "Object.entries": "a", "Object.is": "aa", "Object.isExtensible": "a", "Object.isFrozen": "a", "Object.isSealed": "a", "Object.keys": "a", "Object.values": "a", "Object.freeze": "a", "Object.preventExtensions": "a", "Object.seal": "a", "Object.assign": "aa", parseFloat: "s", parseInt: "sn", RegExp: "ss", String: "a", "String.fromCharCode": "nn", "String.fromCodePoint": "nn", "String.raw": "aa", "Symbol.for": "s", "Symbol.keyFor": "y", unescape: "s", Symbol: "s" };
const STRING = { at: "n", charAt: "n", charCodeAt: "n", codePointAt: "n", concat: "aa", endsWith: "sn", includes: "sn", indexOf: "sn", lastIndexOf: "sn", normalize: "s", padEnd: "ns", padStart: "ns", slice: "nn", startsWith: "sn", substr: "nn", substring: "nn", toLowerCase: "", toString: "", toUpperCase: "", trim: "", trimEnd: "", trimLeft: "", trimRight: "", trimStart: "", repeat: "n", replace: "ss", split: "s" };
const ARRAY = { at: "n", concat: "aa", entries: "", every: "fa", filter: "fa", find: "fa", findIndex: "fa", flat: "n", includes: "an", indexOf: "an", join: "s", keys: "", lastIndexOf: "an", slice: "nn", some: "fa", toString: "", values: "", map: "f", push: "a" };
const NUMBER = { toExponential: "n", toFixed: "n", toPrecision: "n", toString: "n", toLocaleString: "", valueOf: "" };
const MAP = { entries: "", get: "a", has: "a", keys: "", values: "", set: "aa" };
const SET = { entries: "", has: "a", keys: "", values: "", add: "a" };
const CALLBACKS = ["Boolean", "Array.isArray", "isNaN", "Number.isFinite", "Number", "String", "Object.is", "parseInt", "'abc'.includes", "Object", "1"];
let names = [];

const literal = () => chance(45) ? `"${pick(STRINGS())}"` : chance(75) ? pick(NUMBERS) : pick(["true", "false", "null", "undefined", pick(BIGINTS), pick(REGEXPS)]);
const argument = (kind, depth) => {
  if (chance(8)) return expression(depth);
  if (kind === "s") return chance(80) ? `"${pick(STRINGS())}"` : string(depth);
  if (kind === "n") return chance(80) ? pick(NUMBERS) : expression(depth);
  if (kind === "f") return pick(CALLBACKS);
  if (kind === "y") return pick(["Symbol.iterator", `Symbol.for("${pick(STRINGS())}")`, "'a'"]);
  return expression(depth);
};
/** Leaves out some arguments at the end, and spreads one now and then. */
const call = (kinds, depth) => {
  const list = [...kinds].slice(0, chance(75) ? undefined : below(kinds.length + 1)).map((kind) => argument(kind, depth));
  if (chance(4)) list.push(`...${array(depth)}`);
  return `(${list.join(", ")})`;
};
const string = (depth) => depth <= 0 || chance(50) ? `"${pick(STRINGS())}"` : pick([() => `(${expression(depth - 1)} + "")`, () => `String(${expression(depth - 1)})`, () => `\`${pick(STRINGS())}\${${expression(depth - 1)}}${pick(STRINGS())}\``, () => `String.raw\`\\u{${expression(depth - 1)}\${${expression(depth - 1)}}\``])();
const array = (depth) => depth <= 0 ? pick(["[]", "[1, 2]", "['a']", "[,]", "[1, , 3]"]) : `[${Array.from({ length: below(4) }, () => chance(8) ? "" : chance(12) ? `...${pick([array, string, map, set])(depth - 1)}` : expression(depth - 1)).join(", ")}${chance(5) ? "," : ""}]`;
const key = (depth) => chance(70) ? pick(["a", "b", "length", "0", "1", "10", "raw", "__proto__", "join", "toString", "valueOf"]) : chance(50) ? `"${pick(STRINGS())}"` : chance(50) ? `[${expression(depth - 1)}]` : pick(["[Symbol.toStringTag]", "[Symbol.toPrimitive]", "[Symbol.iterator]", "0x10n", "1e3"]);
const object = (depth) => depth <= 0 ? pick(["{}", "{ a: 1 }", "{ b: 1, 2: 2, 1: 3 }"]) : `{ ${Array.from({ length: below(4) }, () => chance(10) ? `...${expression(depth - 1)}` : chance(2) ? "a() {}" : `${key(depth)}: ${chance(15) ? pick(CALLBACKS) : expression(depth - 1)}`).join(", ")} }`;
const map = (depth) => `new Map(${chance(85) ? `[${Array.from({ length: below(3) }, () => `[${expression(depth - 1)}, ${expression(depth - 1)}]`).join(", ")}]` : expression(depth - 1)})`;
const set = (depth) => `new Set(${chance(70) ? array(depth - 1) : expression(depth - 1)})`;
const date = (depth) => `new Date(${chance(50) ? `"${pick(STRINGS().filter((text) => /\d-\d/.test(text)))}"` : chance(50) ? pick(NUMBERS) : `${pick(["2020", "99", "-1", "1970"])}, ${pick(["0", "1", "12", "-1", "1.5"])}${chance(50) ? `, ${pick(["1", "31", "0", "40"])}, ${pick(NUMBERS)}` : ""}`})`;
const method = (object, methods, depth) => {
  const [name, kinds] = pick(Object.entries(methods));
  const dot = chance(6) ? "?." : ".";
  return `${object}${chance(8) ? `${dot === "." ? "" : dot}["${name}"]` : `${dot}${name}`}${chance(4) ? "?." : ""}${call(kinds, depth - 1)}`;
};
const wrap = (code) => /^[{/]|^new |^-|^\d|^String.raw/.test(code) ? `(${code})` : code;

/** One expression with at most `depth` levels below it. */
function expression(depth) {
  if (depth <= 0) return chance(80) || names.length === 0 ? literal() : pick(names);
  const next = depth - 1;
  const inner = () => expression(next);
  return pick([
    literal,
    () => (names.length ? pick(names) : literal()),
    () => (names.length ? `${pick(names)}.${pick(KEYS)}` : literal()),
    () => pick(GLOBALS),
    () => string(depth),
    () => array(depth),
    () => `(${object(depth)})`,
    () => pick([map, set, date])(depth),
    () => `(${inner()} ${pick(BINARY)} ${wrap(inner())})`,
    () => `(${wrap(inner())} ${pick(BINARY)} ${wrap(inner())})`,
    () => `(${pick(["-", "+", "!", "~", "typeof ", "void "])}${wrap(inner())})`,
    () => `(${inner()} ? ${inner()} : ${inner()})`,
    () => `(${wrap(inner())} ${pick(["||", "&&"])} ${inner()})`,
    () => `((${inner()}) ?? (${inner()}))`,
    () => `${wrap(inner())}${pick([".", ".", "?."])}${pick(KEYS)}`,
    () => `${wrap(inner())}${pick(["", "", "?."])}[${inner()}]`,
    () => `${wrap(inner())}?.${pick(KEYS)}.${pick(KEYS)}`,
    () => `${pick(GLOBALS)}.${pick(KEYS)}${chance(30) ? `.${pick(KEYS)}` : ""}`,
    () => { const [name, kinds] = pick(Object.entries(STATIC)); return `${name}${call(kinds, next)}`; },
    () => `new ${pick(["String", "Number", "Boolean", "Object", "RegExp", "Date", "Array", "Symbol", "parseInt"])}${call("aa", next)}`,
    () => method(wrap(string(depth)), STRING, depth),
    () => method(wrap(string(depth)), STRING, depth),
    () => method(array(depth), ARRAY, depth),
    () => method(array(depth), ARRAY, depth),
    () => method(`(${pick(NUMBERS)})`, NUMBER, depth),
    () => method(`(${pick(NUMBERS)})`, NUMBER, depth),
    () => method(`(${map(depth)})`, MAP, depth),
    () => method(`(${set(depth)})`, SET, depth),
    () => method(wrap(inner()), pick([STRING, ARRAY, NUMBER, MAP, SET]), depth),
    () => `Math.${pick(MATH)}${call("nn", next)}`,
    () => `[...${wrap(pick([map, set, string, array])(next))}${pick(["", "", ".keys()", ".entries()", ".values()"])}]`,
    () => `(${inner()} as any)`,
    () => `(${inner()}, ${inner()})`,
    () => `${wrap(inner())}!`,
    () => `(unknownName = ${inner()})`,
  ])();
}

/** Some variables, some code that changes them, and the expression to evaluate. */
function program() {
  names = [];
  const lines = [];
  for (let left = below(4); left > 0; left--) {
    const name = pick(["a", "b", "c", "d"]);
    const init = chance(92) ? ` = ${expression(2)}` : "";
    const kind = init ? pick(["const", "const", "const", "let", "var"]) : "let";
    // A second `const` of the same name does not parse
    const isNew = !names.includes(name);
    if (isNew) names.push(name);
    lines.push(isNew || kind === "var" ? `${kind} ${chance(4) ? `{ ${name} }` : name}${init};` : `${name}${init || "++"};`);
  }
  if (names.length && chance(20)) {
    const name = pick(names);
    lines.push(pick([`${name}.${pick(KEYS)} = 1;`, `${name}.push(1);`, `${name}["pu" + "sh"](1);`, `${name}.a.b++;`, `f(${name});`, `x[${name}] = 1;`, `${name}[${name}.a]();`, `${name}.slice();`]));
  }
  const use = `use(${expression(3)});`;
  // The name can mean another variable where it is used
  if (names.length && chance(15)) return `${lines.join("\n")}\nfunction g(${chance(50) ? pick(names) : "p"}) { ${chance(50) ? `const ${pick(names)} = ${expression(1)}; ` : ""}${use} }`;
  return [...lines, use].join("\n");
}

// #endregion

const programs = added === undefined ? Array.from({ length: count }, program) : [added];
const cases = programs.map((code) => ({ code, want: originalValue(code) })).filter(({ code, want }) =>
  want !== undefined
  // The time now is another one in each process
  && !/(?<!new )Date(\?\.)?\(|new Date\((\)|\.)/.test(code)
  // `static_value.rs` does not know the digits of such numbers in another radix
  && !/(1e16|1e21|1e300|9007199254740993)\)*(\?\.|\.)?(\[")?toString(\?\.|"\])?\([^)]/.test(code));
const run = spawnSync(join(import.meta.dirname, "../../target/debug/eslint_parity_static_value"), { input: cases.map(({ code }) => JSON.stringify(code)).join("\n"), encoding: "utf8", maxBuffer: 1 << 28 });
if (run.status !== 0) throw new Error(run.stderr || `exit ${run.status}`);
const results = run.stdout.split("\n").filter(Boolean).map((line) => JSON.parse(line));

/** The last digits of `Math.sin` and the like depend on the machine. */
const rounded = (text) => text.replaceAll(/\d+\.\d+/g, (number) => (number.length < 16 ? number : Number(number).toPrecision(12)));
const found = { value: 0, differences: [] };
cases.forEach(({ code, want }, index) => {
  if (want !== "none") found.value++;
  if (rounded(want) !== rounded(results[index])) found.differences.push({ code, want, got: results[index] });
});
found.differences.sort((a, b) => a.code.length - b.code.length);
for (const { code, want, got } of found.differences.slice(0, 40)) console.log(`---\n${code}\n  want ${want}\n  got  ${got}`);
console.log(`compared ${cases.length}, original has a value in ${found.value}, differences ${found.differences.length}`);
if (added !== undefined || args.includes("--save")) {
  const file = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/static_value/cases.jsonl");
  const kept = added === undefined ? found.differences : cases;
  appendFileSync(file, kept.map(({ code, want }) => `${JSON.stringify({ code, value: want })}\n`).join(""));
}
process.exit(found.differences.length === 0 ? 0 : 1);
