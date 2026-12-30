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
