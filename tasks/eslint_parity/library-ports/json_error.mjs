/**
 * The text of the error that `JSON.parse` of Node throws, in the words of `port_cases/json_error.rs`.
 *
 * `library-ports.mjs` calls it.
 */

export function want({ text }) {
  try {
    JSON.parse(text);
    return "valid\n";
  } catch (error) {
    // A Rust text cannot hold half an emoji, so the port writes its number
    return `${error.message.replace(/\p{Surrogate}/gu, (half) => `\\u${half.charCodeAt(0).toString(16)}`)}\n`;
  }
}

const VALUES = ["1", "0", "-1", "-0", "1.5", "1e5", "1E+5", "1e-5", "true", "false", "null", '"a"', '""', '"\\n"', '"\\u00e9"', '"é"', '"😀"', "[]", "{}", "[1, 2]", '{"a": 1}', '{"a": {"b": [1]}}'];
const BROKEN = ["", "-", "01", "-01", "1.", "1.e5", "1e", "1e+", ".5", "+1", "0x1", "1a", "--1", "tru", "trux", "True", "falsy", "nul", "nope", "NaN", "Infinity", "undefined", "-Infinity", "'a'", '"a', '"\\', '"\\x"', '"\\u12"', '"\\u12g4"', '"\\u', '"a\nb"', '"\t"', '"\u0000"', '"\u001f"', '"\u007f"', "[1, ]", "[1 2]", "[", "[1", "[1,", "[,]", "{", '{"a"', '{"a" 1}', '{"a":', '{"a":}', '{"a": 1', '{"a": 1,', '{"a": 1,}', '{"a": 1 "b"}', "{a: 1}", "{'a': 1}", "{1: 1}", "{,}", "}", "]", ",", ":", "// a", "/* a */", "\ufeff{}", "\u00a01", "é", "😀", "\u2028", "[object Object]", "a\u0000", '"\\é"', '"\\\u0100"', '"\\😀"', '"\\u😀"', '"\\\u0000"'];
const SPACES = ["", "", "", " ", "  ", "\n", "\r\n", "\r", "\t", "\n\n", "\n\r", "\u000b"];

export const seeds = () => [
  ...[...VALUES, ...BROKEN].map((text) => ({ text })),
  ...BROKEN.flatMap((text) => [{ text: `{\n  "a": ${text}\n}` }, { text: `[1, 2, 3, 4, 5, 6, ${text}, 7, 8, 9, 10, 11]` }]),
  ...Array.from({ length: 13 }, (_, before) => [{ text: `${" ".repeat(before)}a${" ".repeat(20 - before)}` }, { text: `${" ".repeat(before)}a${" ".repeat(19 - before)}` }]).flat(),
  // The part around the mistake can cut an emoji
  ...Array.from({ length: 13 }, (_, before) => ({ text: `😀${" ".repeat(before)}a${" ".repeat(21 - before)}😀` })),
  ...Array.from({ length: 4 }, (_, before) => ({ text: `${" ".repeat(12)}😀${" ".repeat(7 + before)}a${" ".repeat(7 + before)}😀${" ".repeat(12)}` })),
  ...["\r", "\n", "\r\n", "\r\r", "\n\r", "\n\n"].map((space) => ({ text: `{${space}"a"${space}1}` })),
];

export function generate(random) {
  const { pick, chance, some, below } = random;
  const space = () => (chance(40) ? pick(SPACES) : "");
  const value = (depth) => {
    if (depth <= 0 || chance(35)) return pick(chance(6) ? BROKEN : VALUES);
    if (chance(50)) return `[${some(3, () => `${space()}${value(depth - 1)}${space()}`).join(",")}]`;
    return `{${some(3, () => `${space()}"${pick(["a", "name", "é", "😀", "\\u0041", ""])}"${space()}:${space()}${value(depth - 1)}${space()}`).join(",")}}`;
  };
  let text = `${space()}${value(3)}${space()}`;
  // One change in a valid text breaks it at any place
  for (let left = chance(75) ? 1 : below(3); left > 0; left--) {
    const at = below(text.length + 1);
    const added = chance(60) ? pick([...BROKEN, "a", "1", '"', "\\", ",", ":", "{", "}", "[", "]", "😀", "x", "\n", "\r"]) : "";
    text = text.slice(0, at) + added + text.slice(at + below(added ? 2 : 4));
  }
  return { text };
}
