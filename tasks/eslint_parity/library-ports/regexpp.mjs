/**
 * What `@eslint-community/regexpp` reads from a pattern, in the words of `port_cases/regexpp.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { RegExpParser, visitRegExpAST } from "@eslint-community/regexpp";
import * as espree from "espree";

const CASES = join(import.meta.dirname, "../../../crates/oxc_linter/src/eslint_parity/cases/eslint");

const character = ({ start, end, value }) => `${start}-${end}:${value.toString(16)}`;
const element = (node) => (node.type === "Character" ? character(node) : node.type === "CharacterClassRange" ? `[${character(node.min)} ${character(node.max)}]` : "other");

export function want({ pattern, flags = "", ecmaVersion = 2025 }) {
  // Half a surrogate pair cannot reach the port
  if (!pattern.isWellFormed()) return undefined;
  let tree;
  try {
    tree = new RegExpParser({ ecmaVersion }).parsePattern(pattern, 0, pattern.length, { unicode: flags.includes("u"), unicodeSets: flags.includes("v") });
  } catch (error) {
    return error.message.toWellFormed();
  }
  const lines = ["ok"];
  visitRegExpAST(tree, {
    onCharacterClassEnter: (node) => lines.push([`class ${node.start}-${node.end}`, ...node.elements.map(element)].join(" ")),
  });
  return lines.map((line) => `${line}\n`).join("");
}

/** The patterns of the recorded cases of the rules that read patterns. */
export function seeds() {
  const rules = ["no-invalid-regexp", "no-misleading-character-class", "no-regex-spaces", "no-useless-escape", "no-control-regex", "no-empty-character-class", "prefer-named-capture-group", "require-unicode-regexp", "no-useless-backreference", "prefer-regex-literals"];
  return rules.flatMap((rule) => {
    let lines;
    try {
      lines = readFileSync(join(CASES, `${rule}.jsonl`), "utf8").split("\n").filter(Boolean);
    } catch {
      return [];
    }
    return lines.flatMap((line) => {
      let tokens;
      try {
        tokens = espree.tokenize(JSON.parse(line).code, { ecmaVersion: "latest" });
      } catch {
        return [];
      }
      return tokens.filter(({ type }) => type === "RegularExpression").map(({ regex }) => ({ pattern: regex.pattern, flags: regex.flags }));
    });
  });
}

const PROPERTIES = ["L", "Lu", "gc=Ll", "General_Category=N", "Script=Greek", "sc=Latn", "scx=Kawi", "Script_Extensions=Hiragana", "Script=Unknown", "sc=Garay", "Script=Dogr", "Script=Elym", "Script=Chrs", "Script=Cpmn", "Emoji", "EBase", "Any", "ASCII", "Alpha", "Extended_Pictographic", "RGI_Emoji", "Basic_Emoji", "Emoji_Keycap_Sequence", "Foo", "Script", "gc", "L=L", "sc=", "=L"];
const CHARACTERS = ["a", "b", "z", "0", "9", "_", " ", "é", "👍", "𝒜", "\u200d", "\u200c", "-", ",", "=", "!", "<", ">", ":", "&", "~", "#", "@", "`", "%", ";", "/", "\\", "|", "(", ")", "[", "]", "{", "}", "*", "+", "?", ".", "^", "$", "\n"];

/** A random pattern, mostly built from the grammar. `ecma_regex.mjs` calls it too. */
export function patternOf(random, unicodeSets) {
  const { below, pick, chance, some } = random;
  let groups = 0;
  const name = () => pick(["a", "b", "a", "b1", "$_", "\\u0061", "\\u{62}", "𝒜", "\\ud835\\udc9c", "é", "\u200c", "a\u200d", "1", "", "-", "\\x61", "\\u00", "\\u{110000}"]);
  const digits = () => pick(["0", "1", "2", "7", "10", "99999999999999999999", "99999999999999999998", ""]);
  const escape = () => `\\${pick(["b", "B", "d", "D", "s", "S", "w", "W", "f", "n", "r", "t", "v", "cA", "cz", "c1", "c_", "c", "0", "00", "07", "1", "2", "3", "10", "377", "400", "8", "9", "x41", "x4", "x", "u0041", "u004", "u", "u{41}", "u{1F44D}", "u{10FFFF}", "u{110000}", "u{}", "uD83D\\uDC4D", "uD83D", "uD83D\\u0041", "uDC4D", "k", "k<a>", "k<b>", "k<", "k<>", "-", "/", "^", "$", "\\", ".", "*", "+", "?", "(", ")", "[", "]", "{", "}", "|", "&", "!", "#", "%", ",", ":", ";", "<", "=", ">", "@", "`", "~", "a", "y", "z", "_", "é", "👍", " ", "q", "p", "P"])}`;
  const property = () => `\\${pick(["p", "P"])}${chance(90) ? `{${pick(PROPERTIES)}${chance(92) ? "}" : ""}` : ""}`;
  const single = () => pick([() => pick(CHARACTERS), () => pick(["a", "b", "c", "0"]), escape, escape, property])();

  const classItem = (depth) => {
    const choices = [single, single, () => `${single()}-${single()}`, () => `${single()}-`];
    if (unicodeSets) {
      choices.push(
        () => `\\q{${some(3, () => some(3, single).join("")).join("|")}${chance(90) ? "}" : ""}`,
        () => pick(["&&", "--", "&", "~~", "!!", "##", "$$", "**", "++", "..", "::", "??", "^^"]),
      );
      if (depth > 0) choices.push(() => characterClass(depth - 1), () => characterClass(depth - 1));
    }
    return pick(choices)();
  };
  const characterClass = (depth) => {
    const open = `[${chance(30) ? "^" : ""}`;
    if (unicodeSets && chance(35)) {
      const operator = pick(["&&", "--"]);
      const operand = () => (depth > 0 && chance(50) ? characterClass(depth - 1) : chance(30) ? `\\q{${some(3, single).join("")}}` : single());
      return `${open}${some(2, operand, 2).join(chance(92) ? operator : pick(["&&", "--", ""]))}]`;
    }
    return `${open}${some(4, () => classItem(depth)).join("")}${chance(95) ? "]" : ""}`;
  };
  const quantifier = () => pick([() => "*", () => "+", () => "?", () => `{${digits()}}`, () => `{${digits()},}`, () => `{${digits()},${digits()}}`, () => `{${digits()}`, () => "{,1}"])() + (chance(30) ? "?" : "");
  const term = (depth) => {
    const atoms = [single, single, () => characterClass(depth), () => characterClass(depth), () => ".", () => pick(["^", "$", "\\b", "\\B"])];
    if (depth > 0) {
      const body = () => disjunction(depth - 1);
      const close = () => (chance(95) ? ")" : "");
      atoms.push(
        () => (groups++, `(${body()}${close()}`),
        () => `(?:${body()}${close()}`,
        () => (groups++, `(?<${name()}>${body()}${close()}`),
        () => `(?${pick(["=", "!", "<=", "<!"])}${body()}${close()}`,
        () => `(?${some(3, () => pick(["i", "m", "s", "i", "x"])).join("")}${chance(50) ? `-${some(3, () => pick(["i", "m", "s"])).join("")}` : ""}${chance(90) ? ":" : ""}${body()}${close()}`,
      );
    }
    return pick(atoms)() + (chance(30) ? quantifier() : "");
  };
  const disjunction = (depth) => some(chance(75) ? 1 : 3, () => some(3, () => term(depth)).join(""), 1).join("|");

  let pattern = disjunction(3);
  if (groups > 0 && chance(30)) pattern += pick(["\\1", "\\2", "\\k<a>", "\\k<b>"]);
  // Cut or double a piece, so that the errors are reached too
  if (chance(15) && pattern.length > 1) {
    const at = below(pattern.length);
    pattern = chance(50) ? pattern.slice(0, at) + pattern.slice(at + 1) : pattern.slice(0, at) + pick(CHARACTERS) + pattern.slice(at);
  }
  return pattern;
}

export function generate(random) {
  const flags = random.pick(["", "", "", "u", "u", "v", "v", "uv", "g"]);
  return {
    pattern: patternOf(random, flags.includes("v")),
    flags,
    ...(random.chance(25) && { ecmaVersion: random.pick([5, 2015, 2017, 2018, 2019, 2020, 2021, 2022, 2023, 2024]) }),
  };
}
