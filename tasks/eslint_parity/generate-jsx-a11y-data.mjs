/**
 * Writes the tables of `aria-query`, `axobject-query` and `jsx-ast-utils` that the `jsx_a11y`
 * parity rules read, to `utils/jsx_a11y_data.rs`, and the ones of `language-tags` to
 * `utils/language_tags_data.rs`.
 *
 * Run it after a change to the version of `eslint-plugin-jsx-a11y`:
 * `node generate-jsx-a11y-data.mjs`. The lists of schemas follow `isInteractiveElement.js` and
 * `isNonInteractiveElement.js` of the plugin.
 */
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

const require = createRequire(createRequire(import.meta.url).resolve("eslint-plugin-jsx-a11y/package.json"));
const { aria, dom, roles, elementRoles, roleElements } = require("aria-query");
const { AXObjects, elementAXObjects, AXObjectRoles } = require("axobject-query");
const { eventHandlersByType } = require("jsx-ast-utils");
const version = (name) => require(`${name}/package.json`).version;

const OUT = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/utils/jsx_a11y_data.rs");

const text = (value) => JSON.stringify(value);
const list = (values, of = text) => `&[${values.map(of).join(", ")}]`;
const option = (value) => (value === undefined ? "None" : `Some(${text(value)})`);
const schema = ({ name, attributes = [] }) =>
  `Schema { name: ${text(name)}, attributes: ${list(attributes, (attribute) => `(${text(attribute.name)}, ${option(attribute.value)})`)} }`;

// The two files of the plugin differ in whether `generic` counts
const isWidget = (name) => roles.get(name).superClass.some((classes) => classes.includes("widget"));
const concrete = roles.keys().filter((name) => !roles.get(name).abstract);
const nonInteractive = (skipped) => new Set(concrete.filter((name) => !skipped.includes(name) && !isWidget(name)).concat("progressbar"));
const interactive = (skipped) => new Set(concrete.filter((name) => !skipped.includes(name) && isWidget(name)).concat("toolbar"));
const schemasWith = (entries, test) => [...entries].filter(([, values]) => test(values)).map(([concept]) => concept);
const axTypes = (types) => (names) => names.every((name) => types.includes(AXObjects.get(name).type));

const tables = [];
const table = (doc, name, type, rows) => tables.push(`/// ${doc}\npub const ${name}: &[${type}] = &[\n${rows.map((row) => `    ${row},`).join("\n")}\n];`);

table("`aria`: the states and properties, in the order of `aria.keys()`.", "ARIA_PROPERTIES", "AriaProperty",
  [...aria.entries()].map(([name, { type, values = [], allowUndefined = false }]) =>
    `AriaProperty { name: ${text(name)}, kind: ${text(type)}, values: ${list(values, (value) => (typeof value === "boolean" ? `AriaValue::Bool(${value})` : `AriaValue::Text(${text(value)})`))}, allow_undefined: ${allowUndefined} }`));
table("`dom`: the HTML elements sorted by name, and whether each is reserved, so that it takes no ARIA.", "DOM_ELEMENTS", "(&str, bool)",
  [...dom.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, { reserved = false }]) => `(${text(name)}, ${reserved})`));
table("`roles`, sorted by name.", "ROLES", "Role",
  [...roles.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, role]) =>
    `Role { name: ${text(name)}, is_abstract: ${role.abstract}, is_widget: ${isWidget(name)}, props: ${list(Object.keys(role.props))}, required_props: ${list(Object.keys(role.requiredProps))} }`));
table("`roleElements`: the elements that have a role by themselves.", "ROLE_ELEMENTS", "(&str, &[Schema])",
  [...roleElements.entries()].map(([role, elements]) => `(${text(role)}, ${list([...elements], schema)})`));
table("Elements that `isInteractiveElement` takes as interactive by their role.", "INTERACTIVE_ROLE_SCHEMAS", "Schema",
  schemasWith(elementRoles, (names) => names.some((name) => interactive(["progressbar"]).has(name))).map(schema));
table("Elements that `isInteractiveElement` takes as not interactive by their role.", "NON_INTERACTIVE_ROLE_SCHEMAS", "Schema",
  schemasWith(elementRoles, (names) => names.every((name) => nonInteractive(["toolbar"]).has(name))).map(schema));
table("Elements that `isInteractiveElement` takes as interactive by their AX object.", "INTERACTIVE_AX_SCHEMAS", "Schema",
  schemasWith(elementAXObjects, axTypes(["widget"])).map(schema));
table("The same as `NON_INTERACTIVE_ROLE_SCHEMAS` for `isNonInteractiveElement`.", "STRICT_NON_INTERACTIVE_ROLE_SCHEMAS", "Schema",
  schemasWith(elementRoles, (names) => names.every((name) => nonInteractive(["toolbar", "generic"]).has(name))).map(schema));
table("The same as `INTERACTIVE_ROLE_SCHEMAS` for `isNonInteractiveElement`.", "STRICT_INTERACTIVE_ROLE_SCHEMAS", "Schema",
  schemasWith(elementRoles, (names) => names.some((name) => interactive(["progressbar", "generic"]).has(name))).map(schema));
table("Elements that `isNonInteractiveElement` takes as not interactive by their AX object.", "NON_INTERACTIVE_AX_SCHEMAS", "Schema",
  schemasWith(elementAXObjects, axTypes(["window", "structure"])).map(schema));
table("`elementAXObjects`, each with the roles of its AX objects, for `isSemanticRoleElement`.", "AX_ELEMENT_ROLES", "(Schema, &[&str])",
  [...elementAXObjects.entries()].map(([concept, names]) =>
    `(${schema(concept)}, ${list([...new Set([...names].flatMap((name) => (AXObjectRoles.get(name) ?? []).map((role) => role.name)))])})`));
for (const [kind, handlers] of Object.entries(eventHandlersByType)) {
  if (!["keyboard", "focus", "mouse", "image"].includes(kind)) continue;
  table(`\`eventHandlersByType.${kind}\` of \`jsx-ast-utils\`.`, `${kind.toUpperCase()}_HANDLERS`, "&str", handlers.map(text));
}

writeFileSync(OUT, `//! Generated by \`tasks/eslint_parity/generate-jsx-a11y-data.mjs\` from aria-query ${version("aria-query")},
//! axobject-query ${version("axobject-query")} and jsx-ast-utils ${version("jsx-ast-utils")}. Do not edit.

/// A state or property of \`aria\`.
pub struct AriaProperty {
    pub name: &'static str,
    /// \`type\`, such as \`token\`.
    pub kind: &'static str,
    pub values: &'static [AriaValue],
    pub allow_undefined: bool,
}

/// One of the permitted \`values\`.
pub enum AriaValue {
    Text(&'static str),
    Bool(bool),
}

/// A role of \`roles\`.
pub struct Role {
    pub name: &'static str,
    pub is_abstract: bool,
    /// Whether \`widget\` is one of its superclasses.
    pub is_widget: bool,
    /// The states and properties that it supports.
    pub props: &'static [&'static str],
    pub required_props: &'static [&'static str],
}

/// An element with the attributes that it needs to have.
pub struct Schema {
    pub name: &'static str,
    /// Name and, if only one counts, the value.
    pub attributes: &'static [(&'static str, Option<&'static str>)],
}

${tables.join("\n\n")}
`);
execFileSync(join(homedir(), ".cargo/bin/rustfmt"), ["--edition", "2024", OUT]);
console.log(`wrote ${OUT}`);

// `language-tags` reads the registry of IANA through `language-subtag-registry`
const fromTags = createRequire(require.resolve("language-tags/package.json"));
const index = fromTags("language-subtag-registry/data/json/index.json");
const registry = fromTags("language-subtag-registry/data/json/registry.json");
const KINDS = ["language", "extlang", "script", "region", "variant"];
const subtags = [];
const whole = [];
const suppressed = [];
for (const [code, types] of Object.entries(index).sort(([a], [b]) => (a < b ? -1 : 1))) {
  const listed = types.grandfathered ?? types.redundant;
  if (listed !== undefined) whole.push(`(${text(code)}, ${Boolean(registry[listed].Deprecated)})`);
  let flags = 0;
  KINDS.forEach((kind, bit) => {
    if (types[kind] === undefined) return;
    flags |= 1 << bit;
    if (registry[types[kind]].Deprecated) flags |= 32 << bit;
    // `if (types.language)` in `language-tags` is false for the first record
    if (types[kind] === 0) flags |= 1024;
  });
  if (!code.includes("-")) subtags.push(`(${text(code)}, ${flags})`);
  const script = types.language === undefined ? undefined : registry[types.language]["Suppress-Script"];
  if (script) suppressed.push(`(${text(code)}, ${text(script.toLowerCase())})`);
}
const packed = (rows) => {
  const lines = [""];
  for (const row of rows) {
    if (lines.at(-1).length + row.length > 94) lines.push("");
    lines[lines.length - 1] += lines.at(-1) ? ` ${row},` : `${row},`;
  }
  return lines.map((line) => `    ${line}`).join("\n");
};
const block = (doc, name, type, rows) => `/// ${doc}\n#[rustfmt::skip]\npub const ${name}: &[${type}] = &[\n${packed(rows)}\n];`;
const LANGUAGE_OUT = join(dirname(OUT), "language_tags_data.rs");
writeFileSync(LANGUAGE_OUT, `//! Generated by \`tasks/eslint_parity/generate-jsx-a11y-data.mjs\` from language-subtag-registry
//! ${fromTags("language-subtag-registry/package.json").version}. Do not edit.

${block("Every code without a `-`, sorted. Bit 0 to 4: it is a language, extlang, script, region or variant. Bit 5 to 9: that one is deprecated. Bit 10: \`index.json\` numbers one of them 0.", "SUBTAGS", "(&str, u16)", subtags)}

${block("Grandfathered and redundant tags, sorted, and whether each is deprecated.", "LISTED_TAGS", "(&str, bool)", whole)}

${block("Languages and the script that they are usually written in, sorted.", "SUPPRESSED_SCRIPTS", "(&str, &str)", suppressed)}
`);
execFileSync(join(homedir(), ".cargo/bin/rustfmt"), ["--edition", "2024", LANGUAGE_OUT]);
console.log(`wrote ${LANGUAGE_OUT}`);
