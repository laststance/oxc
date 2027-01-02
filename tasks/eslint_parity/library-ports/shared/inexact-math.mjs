/**
 * Lets a program run with another last digit in the functions of `Math` that no standard fixes.
 *
 * V8 has copies of them from fdlibm. Rust asks the C library of the machine, so each of them can differ in the
 * last digit for some numbers, and on each machine for others. `static_value.mjs` imports this first, because
 * `getStaticValue` keeps a list of the functions that it may call.
 */
const NAMES = ["acos", "acosh", "asin", "asinh", "atan", "atanh", "atan2", "cbrt", "cos", "cosh", "exp", "expm1", "log", "log1p", "log10", "log2", "pow", "sin", "sinh", "tan", "tanh"];

/** What each result is multiplied with. */
let change = 1;

/**
 * @param run - Evaluates the program.
 * @returns What it gives if the last digit of each result is one higher, and if it is one lower.
 */
export function withOtherLastDigits(run) {
  try {
    return [1 + Number.EPSILON, 1 - Number.EPSILON].map((factor) => {
      change = factor;
      return run();
    });
  } finally {
    change = 1;
  }
}

for (const name of NAMES) {
  const original = Math[name];
  const changed = { [name]: (...args) => {
    const value = original(...args);
    // `Math.log2(8)` is 3 everywhere
    return Number.isSafeInteger(value) ? value : value * change;
  } }[name];
  Math[name] = Object.defineProperty(changed, "length", { value: original.length });
}
