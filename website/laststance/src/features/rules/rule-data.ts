import { readFileSync } from "node:fs";
import { join } from "node:path";

export type ParityState = "equal" | "upstream behavior only" | "not supported";

interface Original {
  package: string;
  version: string;
  license: string;
}

/** One line of `generated/rules.json`. `tasks/eslint_parity/rule-data.mjs` writes it. */
export interface Rule {
  plugin: string;
  name: string;
  /** One sentence of Markdown. */
  description: string;
  docs: string;
  category: string;
  /** Name of the Rust `RuleFixMeta`, for example `conditional_suggestion`. */
  fix: string;
  typeAware: boolean;
  recommended: boolean;
  deprecated: { message: string | null; replacedBy: { name: string; url: string | null }[] } | null;
  /** Oxlint version that got the rule first. */
  version: string;
  options: Record<string, unknown> | null;
  optionsDocs: string | null;
  /** Page of the original, or the closest page Oxlint knows. */
  docsUrl: string | null;
  original: Original | null;
  otherOriginals: (Original & { equal: boolean })[];
  parity: ParityState;
  /** How many recorded cases of the original give the same result. */
  cases: { total: number; equal: number } | null;
  notSupported: { code: string; options: unknown[]; cause: string } | null;
  pluginOnByDefault: boolean;
  /** Whether `oxlint` runs a rule of its own for this name. */
  inOxlint: boolean;
  source: { upstream: string | null; eslintParity: string | null };
}

const data: { oxlintVersion: string; rules: Rule[] } = JSON.parse(
  readFileSync(join(process.cwd(), "generated/rules.json"), "utf8"),
);

export const { oxlintVersion, rules } = data;

/** Plugins that are on when a config has no `plugins` list. A `plugins` list replaces them. */
export const defaultPlugins = [
  ...new Set(
    rules
      .filter((rule) => rule.pluginOnByDefault && rule.plugin !== "eslint")
      .map((rule) => rule.plugin),
  ),
];

/** Plugins that only the fork has, because upstream ships none of their rules. */
export const addedPlugins = [...new Set(rules.map((rule) => rule.plugin))].filter((plugin) =>
  rules.every((rule) => rule.plugin !== plugin || rule.source.upstream === null),
);

/** `react/jsx-key`, the way a config writes it. ESLint core rules take no prefix. */
export const configName = (rule: Pick<Rule, "plugin" | "name">) =>
  rule.plugin === "eslint" ? rule.name : `${rule.plugin}/${rule.name}`;

/** `@laststance/react-next` holds a slash, which a folder name cannot. */
export const pluginSlug = (plugin: string) => plugin.replace("@", "").replace("/", "-");

export const rulePath = (rule: Pick<Rule, "plugin" | "name">) =>
  `/rules/${pluginSlug(rule.plugin)}/${rule.name}/`;
