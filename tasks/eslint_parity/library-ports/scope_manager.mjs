/**
 * The scopes that `eslint-scope` and `@typescript-eslint/scope-manager` give ESLint, in the words of
 * `port_cases/scope_manager.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import * as typescriptParser from "@typescript-eslint/parser";
import { Linter } from "eslint";
import { changedProgram, recordedPrograms } from "./shared/programs.mjs";

const linter = new Linter();

const range = ({ range: [start, end] }) => `${start}-${end}`;
/** `function-expression-name` and `tsEnum` as the port names them. */
const kindOf = (type) => type.split("-").map((part) => part[0].toUpperCase() + part.slice(1)).join("");

function describe(manager) {
  const index = new Map(manager.scopes.map((scope, at) => [scope, at]));
  const lines = [];
  for (const scope of manager.scopes) {
    const block = scope.block.type === "Program" ? "program" : range(scope.block);
    lines.push(`${index.get(scope)} ${kindOf(scope.type)} ${block} upper ${scope.upper ? index.get(scope.upper) : "-"} variables of ${index.get(scope.variableScope)} strict ${scope.isStrict} children ${scope.childScopes.map((child) => index.get(child)).join(",")}`);
    let { variables } = scope;
    // The port keeps only the globals that the file mentions, in the order of their first mention
    if (scope.type === "global") variables = variables.filter((variable) => variable.defs.length > 0 || variable.references.length > 0).sort((a, b) => (a.name < b.name ? -1 : 1));
    for (const variable of variables) {
      const definitions = variable.defs.map((definition) => `${definition.type.replace(/^TS/, "Ts").replace("TsEnumMemberName", "TsEnumMember")}@${range(definition.name)}(${range(definition.node)})`);
      lines.push(` var ${variable.name} defs ${definitions.join(",")} ids ${variable.identifiers.map(range).join(",")} refs ${variable.references.map((reference) => range(reference.identifier)).join(",")}`);
    }
    for (const reference of scope.references) {
      const { identifier, resolved, writeExpr } = reference;
      lines.push(` ref ${identifier.name}@${range(identifier)} from ${index.get(reference.from)} read ${reference.isRead()} write ${reference.isWrite()} init ${Boolean(reference.init)} of ${writeExpr ? range(writeExpr) : "-"} to ${resolved ? `${index.get(resolved.scope)}:${resolved.name}` : "-"}`);
    }
    lines.push(` through ${scope.through.map((reference) => range(reference.identifier)).join(",")}`);
  }
  return lines.map((line) => `${line}\n`).join("");
}

const FILES = { script: "file.js", module: "file.mjs", commonjs: "file.cjs", ts: "file.ts" };

export function want({ code, type, config = {} }) {
  let found;
  const rule = { create: (context) => ({ Program: () => (found = describe(context.sourceCode.scopeManager)) }) };
  const { ecmaVersion, parserOptions } = config.settings?.languageOptions ?? {};
  const languageOptions = {
    sourceType: type === "ts" ? "module" : type,
    ...(ecmaVersion && { ecmaVersion }),
    ...(parserOptions && { parserOptions }),
    ...(config.globals && { globals: config.globals }),
    ...(type === "ts" && { parser: typescriptParser }),
  };
  const messages = linter.verify(code, { files: ["**/*.{js,mjs,cjs,ts}"], plugins: { p: { rules: { scopes: rule } } }, rules: { "p/scopes": "error" }, languageOptions }, { filename: FILES[type] });
  if (messages.some((message) => message.fatal)) return undefined;
  // Comments of the program can give warnings of their own
  if (found === undefined) throw new Error(`ESLint did not run the rule: ${messages[0]?.message}`);
  return found;
}

export const seeds = () => recordedPrograms().slice(0, 300);

export function generate(random) {
  const { pick, chance } = random;
  const input = changedProgram(random);
  const config = {
    ...(input.type !== "ts" && chance(10) && { settings: { languageOptions: { ecmaVersion: pick([3, 5, 2015]) } } }),
    ...(input.type === "script" && chance(10) && { settings: { languageOptions: { parserOptions: { ecmaFeatures: { globalReturn: true } } } } }),
    ...(chance(10) && { globals: { a: "writable", b: "readonly", foo: "off", x: "readonly" } }),
  };
  // ES3 and ES5 have neither modules nor blocks with scopes, and read newer words as names
  if (config.settings?.languageOptions.ecmaVersion <= 5) {
    if (/\b(let|const|class|yield|await)\b|=>|`|\.\.\.|\bof\b/.test(input.code)) delete config.settings;
    else input.type = "script";
  }
  return { ...input, ...(Object.keys(config).length > 0 && { config }) };
}
