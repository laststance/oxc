/**
 * Lists the built-in objects of JavaScript that `getStaticValue` of `@eslint-community/eslint-utils`
 * can reach, with their names and properties.
 *
 * `node builtins.mjs` writes `static_value/builtins.txt`, which `utils/static_value.rs` reads.
 * `library-ports/static_value.mjs` imports `pathOf` to name a built-in the same way in both results.
 */
import { writeFileSync } from "node:fs";
import { join } from "node:path";

/** `builtinNames` of the original. */
const GLOBALS = ["Array", "ArrayBuffer", "BigInt", "BigInt64Array", "BigUint64Array", "Boolean", "DataView", "Date", "decodeURI", "decodeURIComponent", "encodeURI", "encodeURIComponent", "escape", "Float32Array", "Float64Array", "Function", "Infinity", "Int16Array", "Int32Array", "Int8Array", "isFinite", "isNaN", "isPrototypeOf", "JSON", "Map", "Math", "NaN", "Number", "Object", "parseFloat", "parseInt", "Promise", "Proxy", "Reflect", "RegExp", "Set", "String", "Symbol", "Uint16Array", "Uint32Array", "Uint8Array", "Uint8ClampedArray", "undefined", "unescape", "WeakMap", "WeakSet"];

const isObject = (value) => (typeof value === "object" && value !== null) || typeof value === "function";
const paths = new Map();
const see = (value, path) => void (isObject(value) && !paths.has(value) && paths.set(value, path));
for (const name of GLOBALS) see(globalThis[name], name);
// Prototypes before other properties, so that each one has its usual name
for (const name of GLOBALS) see(globalThis[name]?.prototype, `${name}.prototype`);
see(Object.getPrototypeOf(Int8Array), "TypedArray");
see(Object.getPrototypeOf(Int8Array.prototype), "TypedArray.prototype");
see(Object.getPrototypeOf([].keys()), "ArrayIterator.prototype");
see(Object.getPrototypeOf(new Map().keys()), "MapIterator.prototype");
see(Object.getPrototypeOf(new Set().keys()), "SetIterator.prototype");
see(Iterator.prototype, "Iterator.prototype");
/** `@@iterator` stands for `Symbol.iterator`. */
const nameOf = (key) => (typeof key === "symbol" ? key.description.replace("Symbol.", "@@") : key);
// A `Map` also visits what is added on the way
for (const [object, path] of paths) {
  see(Object.getPrototypeOf(object), `Object.getPrototypeOf(${path})`);
  for (const key of Reflect.ownKeys(object)) see(Object.getOwnPropertyDescriptor(object, key).value, `${path}.${nameOf(key)}`);
}

/** The name of a built-in object or function. */
export const pathOf = (value) => paths.get(value);

const write = (value) => {
  if (isObject(value)) return paths.get(value);
  if (typeof value === "symbol") return nameOf(value);
  return typeof value === "string" ? JSON.stringify(value) : `#${Object.is(value, -0) ? "-0" : value}`;
};

if (import.meta.main) {
  const lines = [...paths].map(([object, path]) => {
    const properties = Reflect.ownKeys(object).map((key) => {
      const descriptor = Object.getOwnPropertyDescriptor(object, key);
      const value = "value" in descriptor ? write(descriptor.value) : "!";
      // Most properties hold a function that has the same name
      return value === `${path}.${nameOf(key)}` ? nameOf(key) : `${nameOf(key)}=${value}`;
    });
    return [path, typeof object, paths.get(Object.getPrototypeOf(object)) ?? "", ...properties].join("\t");
  });
  const file = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/static_value/builtins.txt");
  writeFileSync(file, `${lines.join("\n")}\n`);
  console.log(`${lines.length} built-ins of Node ${process.version}`);
}
