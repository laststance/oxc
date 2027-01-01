/**
 * How ESLint reads a comment that configures rules, in the words of `port_cases/config_comment.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";

const { ConfigCommentParser } = createRequire(createRequire(import.meta.url).resolve("eslint"))("@eslint/plugin-kit");
const parser = new ConfigCommentParser();

/** No option of a rule takes these values, so the port gives `null` for all of them. */
const isOther = (value) => value === undefined || value instanceof Date || value instanceof RegExp || (typeof value === "number" && !Number.isFinite(value));
const plain = (value) => (isOther(value) ? null : Array.isArray(value) ? value.map(plain) : typeof value === "object" && value !== null ? Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, plain(entry)])) : value);

/** JavaScript puts a key such as `0` in front of the others. No rule and no option has such a name. */
const sortsKeys = (value) => typeof value === "object" && value !== null && ((!Array.isArray(value) && Object.keys(value).some((key) => /^\d+$/.test(key))) || Object.values(value).some(sortsKeys));

export function want({ comment }) {
  const directive = parser.parseDirective(comment);
  if (directive?.label !== "eslint") return "null\n";
  const { ok, config, error } = parser.parseJSONLikeConfig(directive.value);
  // `serde_json` refuses a number over 1.8e308, and JavaScript reads `Infinity`
  if ((ok && sortsKeys(config)) || /\de3\d\d/.test(comment)) return undefined;
  return `${JSON.stringify(ok ? { rules: plain(config) } : { error: error.message })}\n`;
}

export const seeds = () => [
  "eslint semi: 2", "eslint semi: \"error\"", "eslint semi: error, curly: off", "eslint semi: [2, 'always']", "eslint semi: [2, always], quotes: [\"error\", \"double\", { avoidEscape: true }]",
  "eslint \"semi\": 2, 'curly': \"warn\"", "eslint semi: 2 -- why", " eslint\n semi: 2,\n curly: [1, \"multi\"]\n", "eslint semi:2 \"curly\":2", "eslint semi", "eslint", "eslint-env node", "eslintsemi: 2", "eslint semi: {", "eslint semi: 3",
  "eslint a/b: [2, { \"max\": 1.0, c: null, d: [true, false], e: \"\\\"\", f: '\\u0041\\n' }]", "eslint @a/b: 2", "eslint { semi: 2 }", "eslint semi: (2, a)", "eslint semi: [2, /a/g, #1#, undefined, NaN]", "eslint semi: ",
].map((comment) => ({ comment }));

const PIECES = ["2\"curly\":2", "] \"semi\": 2", "/", "#", "/a, b/", "#a, b#", "semi", "curly", "a/b", "@a/b", "\"semi\"", "'curly'", ":", ":", ":", ": ", ",", ", ", " ", "\n", "[", "]", "{", "}", "(", ")", "0", "1", "2", "3", "1.0", "1e3", "0x2", "-1", "off", "warn", "error", "\"off\"", "\"error\"", "'warn'", "true", "false", "null", "always", "\"a b\"", "\"", "'", "\\", "\\\"", "\\n", "\\u0041", "\\u00", "-", " -- ", "--", "_", ".", "é", "\u00a0", "😀", "a:", "\"a\":"];

export function generate({ pick, chance, some }) {
  const value = (depth) => {
    if (depth > 0 && chance(20)) return `[${some(3, () => value(depth - 1)).join(pick([",", ", ", " , "]))}]`;
    if (depth > 0 && chance(20)) return `{${some(3, () => `${pick(["a", "\"a\"", "'b c'", "max"])}${pick([":", ": ", " : "])}${value(depth - 1)}`).join(pick([",", ", "]))}}`;
    return pick(["0", "1", "2", "3", "1.0", "0x1F", "off", "error", "\"warn\"", "'off'", "true", "false", "null", "always", "\"a b\"", "'\\''", "\"\\\"\"", "\"\\n\\u0041\"", "a b", "é", "",
      // These hold signs that otherwise end a token
      "\"a, b\"", "'[a]: {'", "\"a\\\", b\"", "\"a\\\", b", "/a,b/g", "/[a]/", "/a\\/, b/", "/a/x", "/", "/a", "#a, b#", "#1#2#", "#", "#a", "\"a'b\"", "\""]);
  };
  const setting = () => (chance(50) ? pick(["0", "1", "2", "off", "warn", "\"error\"", "3"]) : `[${[pick(["0", "1", "2", "off", "\"error\""]), ...some(2, () => value(2))].join(pick([",", ", "]))}]`);
  const rules = () => some(3, () => `${pick(["semi", "\"curly\"", "a/b", "@a/b", "'quotes'"])}${pick([":", ": ", " :"])}${setting()}`, 1).join(pick([",", ", ", ",\n", " "]));
  const loose = () => some(8, () => pick(PIECES)).join("");
  const text = chance(60) ? rules() : loose();
  // A broken comment is one with a piece too many or too few
  const at = chance(30) ? Math.floor(text.length / 2) : text.length;
  const broken = chance(25) ? text.slice(0, at) + pick(PIECES) + text.slice(at) : text;
  return { comment: `${pick(["eslint ", " eslint ", "\neslint\n", "eslint\t"])}${broken}${pick(["", "", " ", " -- why", "\n--- a: 2"])}` };
}
