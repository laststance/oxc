import { configName, defaultPlugins, type Rule } from "@/features/rules/rule-data";

/** Whether the config has to ask for the version that matches ESLint, because Oxlint has its own. */
export const needsEslintParity = (rule: Rule) =>
  rule.source.upstream !== null && rule.source.eslintParity !== null;

/** Prints one JSON value on one line, with the spaces a person would write. */
const inline = (value: unknown) =>
  JSON.stringify(value, null, 1)
    .replaceAll(/\s*\n\s*/g, " ")
    .replaceAll(/\[ | \]/g, (bracket) => bracket.trim());

/**
 * Writes the smallest `.oxlintrc.json` that turns a rule on.
 *
 * The rule page shows it with a copy button. `tests/config-examples.mjs` runs every one of them
 * through the CLI.
 */
export function configExample(rule: Rule): string {
  const lines = [`"$schema": "./node_modules/oxlint/configuration_schema.json"`];
  // A `plugins` list replaces the default one, so it repeats the default plugins
  if (!rule.pluginOnByDefault) lines.push(`"plugins": ${inline([...defaultPlugins, rule.plugin])}`);
  const options = {
    ...(needsEslintParity(rule) && { eslintParity: true }),
    ...(rule.typeAware && { typeAware: true }),
  };
  if (Object.keys(options).length > 0) lines.push(`"options": ${inline(options)}`);
  lines.push(`"rules": {\n    ${JSON.stringify(configName(rule))}: "error"\n  }`);
  return `{\n  ${lines.join(",\n  ")}\n}`;
}
