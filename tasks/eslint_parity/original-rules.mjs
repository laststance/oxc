/**
 * Loads the rules a published plugin really ships, so nothing depends on its source layout.
 *
 * `record-tests.mjs` uses the names. `run-original.mjs` runs the rules.
 *
 * @param name - npm name of the plugin, or `eslint` for the core rules.
 */
import { builtinRules } from "eslint/use-at-your-own-risk";

export async function loadRules(name) {
  if (name === "eslint") return { rules: Object.fromEntries(builtinRules), plugin: undefined };
  const loaded = await import(name);
  const plugin = [loaded.default, loaded, loaded.default?.default].find((candidate) => candidate?.rules);
  return { rules: plugin.rules, plugin };
}

/**
 * Finds rules that a plugin ships under a second name, like `x-no-children-map`.
 *
 * Both names have the same `create` function, and the original tests only use one of them. The object
 * around it can differ, as `imports-first` of `eslint-plugin-import` is `first` marked as deprecated.
 * `compare.mjs` runs each second name on the cases of the first.
 *
 * @param name - npm name of the plugin.
 * @param tested - Rule names that have recorded cases.
 * @param declared - `secondNames` of `originals.json`, for a package that wraps each rule once more.
 * @returns The second names of each tested rule. Rules without one are left out.
 */
export async function findAliases(name, tested, declared = {}) {
  const { rules } = await loadRules(name);
  const aliases = new Map();
  for (const rule of tested) {
    const others = Object.keys(rules).filter((other) => (rules[other].create === rules[rule].create || declared[rule]?.includes(other)) && !tested.has(other));
    if (others.length > 0) aliases.set(rule, others);
  }
  return aliases;
}
