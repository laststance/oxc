import { type FixGroup, fixGroup } from "@/features/rules/fix";
import {
  configName,
  pluginSlug,
  type ParityState,
  type Rule,
  rulePath,
} from "@/features/rules/rule-data";

/** What the list and the filters need. The browser gets one of these per rule, so it stays small. */
export interface RuleRow {
  /** Name in a config, for example `react/jsx-key`. */
  id: string;
  name: string;
  /** Plugin as a URL value, for example `laststance-react-next`. */
  plugin: string;
  /** Names an ESLint config uses for the same rule, if they differ from `id`. */
  aliases: string[];
  description: string;
  path: string;
  fix: FixGroup;
  typeAware: boolean;
  recommended: boolean;
  deprecated: boolean;
  parity: ParityState;
}

/** Prefix that an ESLint config gives a package: `@typescript-eslint/eslint-plugin` is `@typescript-eslint`. */
function eslintPrefix(packageName: string) {
  return packageName.replace(/\/eslint-plugin$/, "").replace(/(^|\/)eslint-plugin-/, "$1");
}

/** The search page calls this at build time. */
export function toRuleRow(rule: Rule): RuleRow {
  const id = configName(rule);
  const packages = [rule.original, ...rule.otherOriginals].flatMap(
    (original) => original?.package ?? [],
  );
  const aliases = packages
    .filter((name) => name !== "eslint")
    .map((name) => `${eslintPrefix(name)}/${rule.name}`);
  return {
    id,
    name: rule.name,
    plugin: pluginSlug(rule.plugin),
    aliases: aliases.filter((alias) => alias !== id),
    description: rule.description,
    path: rulePath(rule),
    fix: fixGroup(rule.fix),
    typeAware: rule.typeAware,
    recommended: rule.recommended,
    deprecated: rule.deprecated !== null,
    parity: rule.parity,
  };
}
