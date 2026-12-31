/**
 * Writes `utils/collation/order.txt`: the order in which `localeCompare` sorts all characters.
 *
 * Usage: node record-collation.mjs. Run it again when a new version of Node.js sorts in another way. The
 * header of `utils/collation/mod.rs` says how to read the file.
 */
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const TARGET = join(import.meta.dirname, "../../crates/oxc_linter/src/eslint_parity/utils/collation/order.txt");
const [ACCENT, CASE, SECTION] = ["\uf8fe", "\uf8ff", "\n\uf8fc\n"];
/** All planes with characters but the Chinese ones. `not-supported.jsonl` says why the file lacks these. */
const PLANES = [[0, 0x1ffff], [0xe0000, 0xe0fff]];
/** Tangut, Nushu and Khitan sort by their numbers in front of Chinese. */
const NUMBERED = [[0x17000, 0x187ff], [0x18d00, 0x18d7f], [0x18800, 0x18aff], [0x18d80, 0x18dff], [0x1b170, 0x1b2ff], [0x18b00, 0x18cff]];
/** Signs that stand for a word, which Unicode does not take apart. */
const WORDS = "COOL,FREE,NEW,SOS,UP!,3D,2ND SCR,2K,4K,8K,5.1,7.1,22.2,60P,120P,HDR,HI RES,LOSSLESS,PPV,SHV,UHD,VOD".split(",");
/** Letters that sort like other text, and that Unicode takes apart in another way or not at all. */
const LETTERS = { ŀ: "l", Ŀ: "L", Ϗ: "Και", ϗ: "και", "\u0675": "\u0674\u0627", "\u0676": "\u0674\u0648", "\u0677": "\u0674\u06c7", "\u0678": "\u0674\u064a" };
/** Pairs of letters that others join, such as `æ` and `ʧ`. */
const JOINED = [..."abcdefghijklmnopqrstuvwxyzŋɕʃʒʑ"].flatMap((second) => [..."abcdefghijklmnopqrstuvwxyz"].map((first) => first + second));
const [compareBase, compareAccent, compareAll] = ["base", "accent", "variant"].map((sensitivity) => new Intl.Collator("en", { sensitivity }).compare);

const isBetween = (code, [first, last]) => first <= code && code <= last;
const isChinese = (char) => /\p{Unified_Ideograph}/u.test(char);
const isSyllable = (text) => /^[\uac00-\ud7a3]$/.test(text);
/** Line breaks, Korean syllables, private characters and the last one of all have rules of their own in Rust. */
const isLeftOut = (code) => [[9, 13], [0xac00, 0xd7a3], [0xd800, 0xf8ff], [0xfffd, 0xfffd], ...NUMBERED].some((range) => isBetween(code, range));

const chinese = [];
const chars = [];
/** Characters that sort like other text, each with that text. */
const wide = [];
for (const code of PLANES.flatMap(([first, last]) => Array.from({ length: last - first + 1 }, (_, index) => first + index))) {
  const char = String.fromCodePoint(code);
  if (isLeftOut(code) || /\p{Cn}/u.test(char)) continue;
  if (isChinese(char)) chinese.push(char);
  // A soft hyphen and the like count as nothing
  else if (compareAll(`a${char}b`, "ab") === 0) wide.push(char);
  else chars.push(char);
}
chinese.sort(compareAll);

/** The Chinese character that a radical or a sign in a circle sorts like. */
function chineseOf(char) {
  let [low, high] = [0, chinese.length];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (compareBase(chinese[middle], char) < 0) low = middle + 1;
    else high = middle;
  }
  return low < chinese.length && compareBase(chinese[low], char) === 0 ? chinese[low] : undefined;
}

/** What a character sorts like if that is other text: `ﬁ` like `fi`, `⓴` like `20`, `㉮` like `가`. */
function textOf(char) {
  if (LETTERS[char]) return LETTERS[char];
  const text = char.normalize("NFKD").normalize("NFC");
  if (text !== char && ([...text].length > 1 || isSyllable(text)) && compareBase(text, char) === 0) return text;
  if (/[\p{No}\p{So}]/u.test(char)) {
    const found = [...Array.from({ length: 91 }, (_, index) => String(index + 10)), ...WORDS, ...JOINED].find((word) => compareBase(word, char) === 0);
    if (found) return found;
  }
  if (/\p{Script=Latin}/u.test(char)) {
    const found = JOINED.find((letters) => compareBase(letters, char) === 0);
    if (found) return char === char.toLowerCase() ? found : found.toUpperCase();
  }
  return chineseOf(char);
}

const single = [];
/** Characters that sort like the same text, by that text. */
const alike = new Map();
for (const char of chars) {
  const text = textOf(char);
  if (text === undefined) single.push(char);
  else alike.set(text, [...(alike.get(text) ?? []), char]);
}
// One more sign for each step away from the text: `æ` and `ǽ`, or the four forms of an Arabic letter
for (const [text, same] of alike) {
  let [before, accents, cases] = [text, 0, 0];
  for (const char of same.sort(compareAll)) {
    if (compareAll(before, char) > 0) throw new Error(`${char} sorts in front of ${text}`);
    if (compareAccent(before, char) !== 0) [accents, cases] = [accents + 1, 0];
    else if (compareAll(before, char) !== 0) cases++;
    wide.push(`${char}${ACCENT.repeat(accents)}${CASE.repeat(cases)}${text}`);
    before = char;
  }
}

/** Divides sorted characters where two neighbors differ. */
function divide(sorted, compare) {
  const groups = [];
  for (const char of sorted) {
    if (groups.length > 0 && compare(groups.at(-1).at(-1), char) === 0) groups.at(-1).push(char);
    else groups.push([char]);
  }
  return groups;
}
const writeLetter = (sorted) => divide(sorted, compareAccent).map((accent) => divide(accent, compareAll).map((same) => same.join("")).join(CASE)).join(ACCENT);
const isMark = (char) => compareBase(`a${char}`, "a") === 0;
const letters = [
  writeLetter(single.filter(isMark).sort(compareAll)),
  ...divide(single.filter((char) => !isMark(char)).sort(compareAll), compareBase).map(writeLetter),
];

/** First and last character of each run in which the numbers follow each other. */
const runs = [];
for (const char of chinese) {
  if (runs.length > 0 && char.codePointAt(0) === runs.at(-1)[1].codePointAt(0) + 1) runs.at(-1)[1] = char;
  else runs.push([char, char]);
}
const numbered = NUMBERED.map((range) => range.map((code) => String.fromCodePoint(code)));
writeFileSync(TARGET, [letters.join("\n"), wide.join("\n"), `${[...numbered, ...runs].flat().join("")}\n`].join(SECTION));
console.log(`letters ${letters.length - 1}, characters that sort like other text ${wide.length}, runs ${numbered.length + runs.length}`);
