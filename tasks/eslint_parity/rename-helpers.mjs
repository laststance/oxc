/**
 * Changes old helper names in `src/eslint_parity` to the ones that the helpers have now.
 *
 * `node rename-helpers.mjs [<checkout>]`. Run it in the merge of a branch that still writes rules with
 * the old names. It changes imports, paths and calls, and moves what the branch added to a helper file
 * that is gone. A second run changes nothing. It lists the places that a script cannot decide, and
 * exits with 1 if there are any.
 */
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, relative, resolve } from "node:path";

const checkout = resolve(process.argv[2] ?? join(import.meta.dirname, "../.."));
const SOURCE = join(checkout, "crates/oxc_linter/src/eslint_parity");

/** Old module, and the module that took what it has. */
const MODULES = {
  eslint_a: "ast_utils",
  eslint_b: "ast_utils",
  typescript_a: "typescript",
  typescript_b: "typescript",
  typescript_extends_b: "typescript_extends",
  member_name: "ast_utils",
  eslint_blocks: "eslint_tokens",
  eslint_spacing: "eslint_tokens",
  estree: "estree_nodes",
  eslint_react_dom_static_value: "static_value",
  react_collation: "collation",
};

/** Old modules that were written anew. What a branch changed there is most likely in the new one. */
const REWRITTEN = new Set(["eslint_react_dom_static_value"]);

/** Names that went to another module than the rest, or have another name now. */
const NAMES = {
  "eslint_a::EstreeIdentifier": "identifier_names::EstreeIdentifier",
  "eslint_a::NameParent": "identifier_names::NameParent",
  "eslint_a::NamePlace": "identifier_names::NamePlace",
  "eslint_a::NumberOr": "rule_options::NumberOr",
  "eslint_a::PatternProperty": "identifier_names::PatternProperty",
  "eslint_a::accessor_name": "accessors::accessor_name",
  "eslint_a::identifiers_of": "identifier_names::identifiers_of",
  "eslint_a::is_global_reference": "ast_utils::is_global_name",
  "eslint_a::is_import_attribute_key": "identifier_names::is_import_attribute_key",
  "eslint_a::is_start_of_expression_statement": "automatic_semicolons::is_start_of_expression_statement",
  "eslint_a::key_span": "identifier_names::key_span",
  "eslint_a::limit_of": "rule_options::limit_of",
  "eslint_a::name_places": "identifier_names::name_places",
  "eslint_a::needs_preceding_semicolon": "automatic_semicolons::needs_preceding_semicolon",
  "eslint_b::is_constant": "constant_expressions::is_constant",
  "eslint_b::is_constant_boolean_call": "constant_expressions::is_constant_boolean_call",
  "eslint_b::is_start_of_expression_statement": "automatic_semicolons::is_start_of_expression_statement",
  "eslint_b::is_undeclared_variable": "variables::is_known_global",
  "eslint_b::member_property": "global_object::member_property",
  "eslint_b::needs_preceding_semicolon": "automatic_semicolons::needs_preceding_semicolon",
  "eslint_blocks::EstreeNode": "estree_nodes::EstreeNode",
  "eslint_blocks::Member": "estree_nodes::Member",
  "eslint_blocks::is_heritage_member": "estree_nodes::is_heritage_member",
  "eslint_blocks::is_keyword_token": "eslint_tokens::is_keyword",
  "eslint_blocks::member_expression": "estree_nodes::member_expression",
  "eslint_blocks::push_estree_nodes": "estree_nodes::push_estree_nodes",
  "eslint_spacing::ecma_version": "scope_manager::ecma_version",
  "eslint_spacing::pattern_end": "estree_nodes::estree_span",
  "import::compare_text": "js_text::compare_text",
  "typescript::get_function_head_loc": "typescript::function_head_loc",
  "typescript::get_function_name_with_kind": "typescript::eslint_utils_function_name",
  "typescript::get_static_property_name": "member_names::static_member_value",
  "typescript::is_start_of_expression_statement": "automatic_semicolons::is_start_of_expression_statement",
  "typescript::name_from_member": "member_names::name_from_member",
  "typescript::requires_quoting": "member_names::requires_quoting",
  "typescript::upper_case_first": "ast_utils::upper_case_first",
  "typescript_a::MemberNameType": "member_names::MemberNameType",
  "typescript_a::ancestor_has_return_type": "typescript_return_types::ancestor_has_return_type",
  "typescript_a::collect_returns": "typescript_return_types::collect_returns",
  "typescript_a::compare_base_numeric": "collation::compare_base_numeric",
  "typescript_a::compare_code_units": "js_text::compare_text",
  "typescript_a::immediately_returns_function": "typescript_return_types::immediately_returns_function",
  "typescript_a::is_const_assertion": "typescript_return_types::is_const_assertion",
  "typescript_a::is_function_expression": "typescript_return_types::is_function_expression",
  "typescript_a::is_optional_accessor": "estree_nodes::is_optional_accessor",
  "typescript_a::is_typed_function_expression": "typescript_return_types::is_typed_function_expression",
  "typescript_a::is_valid_function_return_type": "typescript_return_types::is_valid_function_return_type",
  "typescript_a::literal_value": "member_names::literal_value",
  "typescript_a::member_name": "member_names::member_name",
  "typescript_a::name_from_member": "member_names::name_from_member",
  "typescript_a::requires_quoting": "member_names::requires_quoting",
  "typescript_a::returns_const_assertion": "typescript_return_types::returns_const_assertion",
  "typescript_a::static_member_value": "member_names::static_member_value",
  "typescript_b::deserialize_patterns": "rule_options::deserialize_patterns",
  "typescript_b::estree_parent": "estree_nodes::self",
  "typescript_b::is_global_type_name": "typescript::is_reference_to_global_function",
  "typescript_extends_b::ImportedName": "restricted_imports::ImportedName",
  "typescript_extends_b::LoopFunctionOptions": "loop_functions::LoopFunctionOptions",
  "typescript_extends_b::MagicNumber": "magic_numbers::MagicNumber",
  "typescript_extends_b::MagicNumberOptions": "magic_numbers::MagicNumberOptions",
  "typescript_extends_b::ModuleMatcher": "restricted_imports::ModuleMatcher",
  "typescript_extends_b::ModuleUse": "restricted_imports::ModuleUse",
  "typescript_extends_b::OuterVariable": "shadowed_variables::OuterVariable",
  "typescript_extends_b::PathOption": "restricted_imports::PathOption",
  "typescript_extends_b::PathsAndPatterns": "restricted_imports::PathsAndPatterns",
  "typescript_extends_b::PatternOption": "restricted_imports::PatternOption",
  "typescript_extends_b::PatternsOption": "restricted_imports::PatternsOption",
  "typescript_extends_b::RedeclareOptions": "redeclarations::RedeclareOptions",
  "typescript_extends_b::RestrictedImports": "restricted_imports::RestrictedImports",
  "typescript_extends_b::RestrictedImportsOptions": "restricted_imports::RestrictedImportsOptions",
  "typescript_extends_b::RestrictedPath": "restricted_imports::RestrictedPath",
  "typescript_extends_b::check_loop_functions": "loop_functions::check_loop_functions",
  "typescript_extends_b::check_magic_number": "magic_numbers::check_magic_number",
  "typescript_extends_b::check_redeclarations": "redeclarations::check_redeclarations",
  "typescript_extends_b::find_outer_variable": "shadowed_variables::find_outer_variable",
  "typescript_extends_b::has_rest_sibling": "used_variables::has_rest_sibling",
  "typescript_extends_b::is_in_first_value": "shadowed_variables::is_in_first_value",
  "typescript_extends_b::is_in_initializer": "shadowed_variables::is_in_initializer",
  "typescript_extends_b::is_init_pattern_node": "shadowed_variables::is_init_pattern_node",
  "typescript_extends_b::is_inside_blocks": "used_variables::is_inside_blocks",
  "typescript_extends_b::is_on_initializer": "shadowed_variables::is_on_initializer",
  "typescript_extends_b::is_signature": "shadowed_variables::is_signature",
  "typescript_extends_b::is_type_import": "typescript::is_type_import",
  "typescript_extends_b::is_used_variable": "used_variables::is_used_variable",
  "typescript_extends_b::is_value_variable": "shadowed_variables::is_value_variable",
  "typescript_extends_b::name_in_comment": "redeclarations::name_in_comment",
  "typescript_extends_b::outside_unions": "magic_numbers::outside_unions",
  "typescript_extends_b::trimmed_module": "restricted_imports::trimmed_module",
};

/** @returns The new `module::name`, or `undefined` if the old one stays. */
function renamed(module, name) {
  return NAMES[`${module}::${name}`] ?? (Object.hasOwn(MODULES, module) ? `${MODULES[module]}::${name}` : undefined);
}

const withoutBorrow = (text) => text.replace(/^&/, "");

/**
 * Calls whose arguments changed too, by their old name.
 *
 * Each function gets the arguments and returns the new call, or `undefined` if a person has to look.
 */
const CALLS = {
  "eslint_a::is_global_reference": ([, name, node]) => `is_global_name(${name}, ${node}, ctx)`,
  "eslint_b::is_undeclared_variable": ([context, , scope, name]) => `is_known_global(${name}, ${scope}, ${context})`,
  "eslint_b::needs_preceding_semicolon": ([context, start]) => start.endsWith(".start") ? `needs_preceding_semicolon(${start.slice(0, -".start".length)}, ${context})` : undefined,
  "eslint_blocks::can_tokens_be_adjacent": ([left, , right, text]) => text && `can_tokens_be_adjacent(${left}, ${right}, ${text})`,
  "eslint_blocks::is_keyword_token": ([kind]) => `is_keyword(${kind}, ctx.source_type().is_typescript(), ecma_version(ctx))`,
  "eslint_spacing::can_tokens_be_adjacent": ([source, left, right]) => {
    const [from, token, next] = [source, left, right].map(withoutBorrow);
    return `can_tokens_be_adjacent(${token}.kind(), Some(${next}.kind()), ${from}.value(${right}))`;
  },
  "eslint_spacing::is_keyword": ([token, ...rest]) => `is_keyword(${[`${withoutBorrow(token)}.kind()`, ...rest].join(", ")})`,
  "eslint_spacing::is_punctuator": ([token]) => `is_punctuator(${withoutBorrow(token)}.kind())`,
  "eslint_spacing::pattern_end": ([node, context]) => `estree_span(${context}, ${node}).end`,
  "typescript::get_function_head_loc": ([node, context]) => `function_head_loc(${context}.nodes().get_node(${node}.kind().node_id()), ${context})`,
  "typescript::get_function_name_with_kind": ([node, context]) => `eslint_utils_function_name(${context}.nodes().get_node(${node}.kind().node_id()), ${context})`,
  "typescript::is_start_of_expression_statement": ([node, context]) => `is_start_of_expression_statement(${context}.nodes().get_node(${node}), ${context})`,
  "typescript::name_from_member": ([key, context]) => `name_from_member(${key}, ${context}).0.into_owned()`,
  "typescript_b::estree_parent": ([node, context]) => `estree_nodes::parent(${node}, ${context})`,
  "typescript_b::is_global_type_name": ([span, node, context]) => span.endsWith(".span") ? `is_reference_to_global_function(&${span.slice(0, -".span".length)}.name, ${node}, ${span}, ${context})` : undefined,
};

const OLD_MODULES = new Set([...Object.keys(MODULES), ...Object.keys(NAMES).map((name) => name.split("::")[0])]);
const OLD_PATH = new RegExp(`(?<!\\w)(${[...OLD_MODULES].join("|")})::(\\w+)`, "g");
const USE = /^use (?:crate|super)::[\s\S]*?;\n/gm;

/** Reads a `use` statement into its paths, such as `["crate::a::b", "crate::a::c as d"]`. */
function readUse(statement) {
  const tokens = statement.slice(4).match(/\w+|::|[{},*;]/g);
  const paths = [];
  let at = 0;
  const readTree = (prefix) => {
    const path = [...prefix];
    for (;;) {
      if (tokens[at] === "{") {
        at += 1;
        while (tokens[at] !== "}") {
          readTree(path);
          if (tokens[at] === ",") at += 1;
        }
        at += 1;
        return;
      }
      path.push(tokens[at]);
      at += 1;
      if (tokens[at] !== "::") break;
      at += 1;
    }
    const alias = tokens[at] === "as" ? ` as ${tokens[at + 1]}` : "";
    if (alias) at += 2;
    paths.push(path.join("::") + alias);
  };
  readTree([]);
  return paths;
}

/** The opposite of `readUse`. `rustfmt` brings it into its usual form. */
function writeUse(paths) {
  const tree = new Map();
  for (const path of paths) {
    let node = tree;
    for (const segment of path.split("::")) {
      if (!node.has(segment)) node.set(segment, new Map());
      node = node.get(segment);
    }
    node.set("", new Map());
  }
  const write = (node) => {
    const parts = [...node].filter(([segment]) => segment !== "").map(([segment, inner]) => {
      const deeper = write(inner);
      if (deeper.length === 0) return segment;
      const own = inner.has("") ? ["self"] : [];
      return `${segment}::{${[...own, ...deeper].join(", ")}}`;
    });
    return parts;
  };
  return write(tree).map((path) => `use ${path};\n`).join("");
}

/** Splits the text behind an opening parenthesis into arguments. `end` is behind the closing one. */
function readArguments(text, start) {
  const values = [];
  let depth = 0;
  let from = start;
  for (let at = start; at < text.length; at += 1) {
    const char = text[at];
    const literal = /^(?:"(?:\\[\s\S]|[^"\\])*"|'(?:\\.[^']*|[^'\\])')/.exec(text.slice(at, at + 400));
    if (literal) {
      at += literal[0].length - 1;
    } else if ("([{".includes(char)) {
      depth += 1;
    } else if (depth === 0 && (char === "," || char === ")")) {
      const value = text.slice(from, at).trim();
      if (value) values.push(value);
      if (char === ")") return { values, end: at + 1 };
      from = at + 1;
    } else if (")]}".includes(char)) {
      depth -= 1;
    }
  }
  throw new Error("a call without its closing parenthesis");
}

const byHand = [];
const changed = new Set();

function renameIn(file) {
  const before = readFileSync(file, "utf8");
  if (/^<<<<<<< /m.test(before)) {
    byHand.push(`${relative(checkout, file)} has conflict markers, resolve them and run this again`);
    return;
  }
  const note = (text, at, reason) => byHand.push(`${relative(checkout, file)}:${text.slice(0, at).split("\n").length} ${reason}`);
  const oldNames = new Set();
  const seen = new Set();
  let addsVersion = false;
  let text = before.replace(USE, (statement) => {
    const paths = readUse(statement).map((path) => {
      const [, prefix, module, name, alias = ""] = /^(.*?::)?(?:(\w+)::)?(\w+|\*)( as \w+)?$/.exec(path);
      // `use …::utils::estree;` imports the module itself
      if (Object.hasOwn(MODULES, name) && (module === "utils" || module === undefined || module === "super")) return `${prefix ?? ""}${module ? `${module}::` : ""}${MODULES[name]}${alias}`;
      const next = module && renamed(module, name);
      if (!next) return path;
      oldNames.add(`${module}::${name}`);
      if (alias && CALLS[`${module}::${name}`]) note(before, before.indexOf(statement), `${name} has other arguments now, and its alias hides the calls`);
      return `${prefix ?? ""}${next}${alias}`;
    });
    // The statements before this one may import the same name already
    const fresh = paths.filter((path) => !seen.has(path) && seen.add(path));
    return paths.join() === readUse(statement).join() && fresh.length === paths.length ? statement : writeUse(fresh);
  });
  // Paths such as `estree::nodes_at(…)`, outside of the imports
  for (const [, module, name] of text.matchAll(OLD_PATH)) if (renamed(module, name)) oldNames.add(`${module}::${name}`);
  for (const old of oldNames) {
    const [module, name] = old.split("::");
    const [nextModule, nextName] = renamed(module, name).split("::");
    const pattern = new RegExp(`(?<!\\w)${module}::${name}\\b|(?<![\\w.:])${name}\\b`, "g");
    let result = "";
    let at = 0;
    const importsEnd = [...text.matchAll(USE)].reduce((end, use) => Math.max(end, use.index + use[0].length), 0);
    for (const found of text.matchAll(pattern)) {
      if (found.index < Math.max(at, importsEnd)) continue;
      const lineStart = text.lastIndexOf("\n", found.index) + 1;
      if (/^\s*\/\//.test(text.slice(lineStart, found.index))) continue;
      const path = found[0].includes("::") ? `${nextModule}::` : "";
      const isCall = text[found.index + found[0].length] === "(";
      result += text.slice(at, found.index);
      at = found.index + found[0].length;
      if (!CALLS[old]) {
        result += path + nextName;
        continue;
      }
      const call = isCall && readArguments(text, at + 1);
      const next = call && CALLS[old](call.values);
      if (!next) {
        note(text, found.index, `${old} is ${nextModule}::${nextName} now, with other arguments`);
        result += path + nextName;
        continue;
      }
      if (next.includes("ecma_version(ctx)")) {
        addsVersion = true;
        if (!/\bctx\b/.test(text.slice(Math.max(0, text.lastIndexOf("\nfn ", found.index)), found.index))) note(text, found.index, `${nextName} needs \`ctx\``);
      }
      result += path + next;
      at = call.end;
    }
    text = result + text.slice(at);
  }
  const version = "crate::eslint_parity::utils::scope_manager::ecma_version";
  if (addsVersion && !/^use [^;]*\becma_version\b/m.test(text)) {
    const [first] = text.match(USE);
    text = text.replace(first, () => writeUse([...readUse(first), version]));
  }
  if (text === before) return;
  writeFileSync(file, text);
  changed.add(file);
}

const ITEM = /^(?:pub(?:\(\w+\))? )?(?:const |unsafe )?(?:fn|struct|enum|trait|const|static|type)\s+(\w+)|^impl(?:<[^{]*?>)?\s+(?:[^{]*?\bfor\s+)?&?(?:'\w+ )?(\w+)/;

/** The top level items of a Rust file with their comments and attributes, by name. */
function readItems(text) {
  const lines = text.split("\n");
  const starts = lines.flatMap((line, at) => (ITEM.test(line) ? [at] : []));
  const begins = starts.map((start) => {
    let begin = start;
    while (begin > 0 && /^(?:\/\/\/|\/\/ |#\[)/.test(lines[begin - 1])) begin -= 1;
    return begin;
  });
  return new Map(starts.map((start, at) => {
    const [head, name, type] = ITEM.exec(lines[start]);
    return [head.startsWith("impl") ? `impl ${type}` : name, lines.slice(begins[at], begins[at + 1]).join("\n").trim()];
  }));
}

const git = (...args) => execFileSync("git", ["-C", checkout, ...args], { encoding: "utf8" }).trim();

/** Brings a change that a branch made to a helper into the new place of that helper. */
function carryOver(name, module, item, before, after) {
  const [nextModule, nextItem] = (renamed(module, item.replace("impl ", "")) ?? "").split("::");
  const wanted = item.startsWith("impl ") ? `impl ${nextItem}` : nextItem;
  const itemIn = (path) => (existsSync(path) ? readItems(readFileSync(path, "utf8")).get(wanted) : undefined);
  let file = join(SOURCE, "utils", `${nextModule}.rs`);
  // `NAMES` leaves out what is private, so that can be in another module
  if (itemIn(file) === undefined) {
    const places = readdirSync(join(SOURCE, "utils")).map((entry) => join(SOURCE, "utils", entry)).filter((path) => path.endsWith(".rs") && basename(path, ".rs") !== module && itemIn(path) !== undefined);
    if (places.length === 1) [file] = places;
  }
  const own = itemIn(file);
  const folder = mkdtempSync(join(tmpdir(), "rename-helpers-"));
  const files = [own ?? "", before, after].map((code, at) => {
    writeFileSync(join(folder, `${at}`), `${code}\n`);
    return join(folder, `${at}`);
  });
  const merged = spawnSync("git", ["merge-file", "-p", ...files], { encoding: "utf8" });
  rmSync(folder, { recursive: true });
  if (own === undefined || merged.status !== 0) {
    byHand.push(`${name} \`${item}\` changed on this branch, carry that over from \`git show MERGE_HEAD:${name}\``);
    return;
  }
  if (merged.stdout.trim() === own) return;
  writeFileSync(file, readFileSync(file, "utf8").replace(own, () => merged.stdout.trim()));
  changed.add(file);
}

/** Moves what a branch added to an old helper file, then deletes the file. */
function moveAdditions(module) {
  const file = join(SOURCE, "utils", `${module}.rs`);
  const target = join(SOURCE, "utils", `${MODULES[module]}.rs`);
  if (!existsSync(file) || !existsSync(target)) return;
  const name = relative(checkout, file);
  // The last text of the file before it went away
  const removal = git("log", "--all", "--diff-filter=D", "-1", "--format=%H", "--", name);
  if (!removal) return;
  const known = readItems(git("show", `${removal}~1:${name}`));
  const text = readFileSync(file, "utf8");
  const added = [];
  for (const [item, code] of readItems(text)) {
    if (known.get(item) === code) continue;
    const isNew = !known.has(item);
    if (REWRITTEN.has(module)) byHand.push(`${name} \`${item}\` is ${isNew ? "new" : "changed"} on this branch, look whether ${MODULES[module]} has that`);
    else if (!isNew) carryOver(name, module, item, known.get(item), code);
    else if (!readItems(readFileSync(target, "utf8")).has(item)) added.push(code);
    else if (readItems(readFileSync(target, "utf8")).get(item) !== code) byHand.push(`${name} \`${item}\` is new on this branch, but ${MODULES[module]} has another one`);
  }
  if (added.length > 0) {
    let next = readFileSync(target, "utf8");
    const words = new Set(added.join("\n").match(/\w+/g));
    const own = new Set(readItems(next).keys());
    const uses = /^use [\s\S]*?;\n/gm;
    const imported = new Set([...next.matchAll(uses)].flatMap(([use]) => readUse(use)).map((path) => path.split(/::| as /).at(-1)));
    const needed = [...text.matchAll(uses)].flatMap(([use]) => readUse(use)).filter((path) => {
      const last = path.split(/::| as /).at(-1);
      return words.has(last) && !imported.has(last) && !own.has(last);
    });
    const end = [...next.matchAll(uses)].reduce((at, use) => Math.max(at, use.index + use[0].length), 0);
    next = `${next.slice(0, end)}${writeUse(needed)}${next.slice(end).trimEnd()}\n\n${added.join("\n\n")}\n`;
    writeFileSync(target, next);
    changed.add(target);
  }
  rmSync(file);
}

if (!existsSync(join(SOURCE, "utils/eslint_tokens.rs"))) throw new Error(`${checkout} has no utils/eslint_tokens.rs yet, merge laststance/oxlint first`);
for (const module of Object.keys(MODULES)) moveAdditions(module);
for (const entry of readdirSync(SOURCE, { recursive: true })) {
  if (entry.endsWith(".rs") && basename(entry) !== "mod.rs") renameIn(join(SOURCE, entry));
  // Rules with a folder of their own keep their code in `mod.rs`
  else if (/rules\/\w+\/\w+\/mod\.rs$/.test(entry)) renameIn(join(SOURCE, entry));
}
if (changed.size > 0) {
  const format = spawnSync("rustfmt", ["--edition", "2024", "--config", "skip_children=true", ...changed], { cwd: checkout, encoding: "utf8" });
  if (format.status !== 0) spawnSync("rustfmt", ["--edition", "2024", ...changed], { cwd: checkout, stdio: "inherit" });
}
console.log(`changed ${changed.size} files. Run cargo lintgen next`);
for (const line of byHand) console.log(`by hand: ${line}`);
process.exit(byHand.length > 0 ? 1 : 0);
