import {
  addedPlugins,
  configName,
  defaultPlugins,
  type Rule,
  rules,
} from "@/features/rules/rule-data";

/** Plugins that only the fork has, with their npm package and rule count. The install guide lists them. */
export const addedPluginRows = addedPlugins.map((plugin) => {
  const own = rules.filter((rule) => rule.plugin === plugin);
  return { plugin, original: own[0]?.original ?? null, count: own.length };
});

const ruleCount = (plugin: string) =>
  addedPluginRows.find((row) => row.plugin === plugin)?.count ?? 0;

/** Prefers a rule that most projects want and that is proven to match its original. */
const rate = (rule: Rule) =>
  Number(rule.recommended) * 2
  + Number(rule.parity === "equal")
  - Number(rule.deprecated !== null) * 4;

/** Rule for the plugin examples. It comes from the data, so the guide never names a rule that does not exist. */
export const exampleRule: Rule | undefined = rules
  .filter((rule) => addedPlugins.includes(rule.plugin))
  .sort((a, b) => rate(b) - rate(a) || ruleCount(b.plugin) - ruleCount(a.plugin))[0];

const list = (items: string[]) => `[${items.map((item) => JSON.stringify(item)).join(", ")}]`;

/** Config that turns on one rule of an added plugin. */
export const pluginConfig = (rule: Rule) => `{
  "plugins": ${list([...defaultPlugins, rule.plugin])},
  "rules": {
    ${JSON.stringify(configName(rule))}: "error"
  }
}`;

/** The part of a migrated config that still loads the JavaScript version. */
export const beforeMove = (rule: Rule) => `{
  "jsPlugins": [${JSON.stringify(rule.original?.package)}],
  "rules": {
    ${JSON.stringify(configName(rule))}: "error"
  }
}`;
