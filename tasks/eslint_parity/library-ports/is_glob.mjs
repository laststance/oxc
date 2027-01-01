/**
 * What `is-glob` says about a text, in the words of `port_cases/is_glob.rs`.
 *
 * `library-ports.mjs` calls it.
 */
import { createRequire } from "node:module";
import { join } from "node:path";

const isGlob = createRequire(join(import.meta.dirname, "../node_modules/eslint-plugin-import/package.json"))("is-glob");

export const want = ({ text }) => `${isGlob(text)}\n`;

export const seeds = () => ["", "!", "!a", "a", "./src", "src/**/*.js", "a?b", "a?", "a.?", "{a,b}", "{}", "[]", "[a]", "@(a|b)", "(a|b)", "(?:a)", "(?!a)", "(?=a)", "\\*", "\\!a"].map((text) => ({ text }));

const PIECES = ["a", "b", "/", ".", "\\", "!", "?", "*", "+", "@", "|", ",", "(", ")", "[", "]", "{", "}", ":", "=", "\n", "\\{", "\\(", "\\[", "(?:", "(?!", "(?=", "(a|b)", "(|", "|)", "{a}", "[a]", "\\!", "!(", "(?:!", "é", "\u2028", "😀", "\\é!"];

export const generate = ({ some, pick }) => ({ text: some(9, () => pick(PIECES)).join("") });
