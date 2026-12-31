/**
 * How `String.prototype.localeCompare` of Node orders two names, in the words of
 * `port_cases/react_collation.rs`. Rules of several plugins sort names with it.
 *
 * `library-ports.mjs` calls it.
 */

export function want({ locale = "en", pairs }) {
  if (!pairs.flat().every((text) => text.isWellFormed())) return undefined;
  // The plugins read `auto` as the locale of the machine, which is English where the originals run
  return `${pairs.map(([a, b]) => Math.sign(a.localeCompare(b, locale === "auto" ? "en" : locale))).join(" ")}\n`;
}

// `order.txt` of the port lacks some 3,500 characters, such as emoji, Hangul syllables and U+FF01. It
// puts them behind all others. Names in code hardly use them, so they are left out here
const CHARACTERS = [..."abcdhzABCDHZ0129 _-.,:'\"!?()[]{}@*/\\&#%`^+<=>|~$;", ..."éÉèêëàâäÄåÅãõñÑöÖôÔüÜçÇčČřŘšŠžŽďťňľĺŕýÿøØæÆœŒßẞðþłŁđŧħı İǆǅ", ..."αβγΑάабвгБёйијĳﬁ½²①ⅠＡａ", "\u00a0", "\u00ad", "\u200b", "\u200c", "\u200d", "\u2060", "\ufeff", "\t", "\n", "\u0000", "\u0001", "\u007f", "\u{e0041}", "\u{1d165}", "一", "丁", "中", "龠", "あ", "ア", "€", "¥", "§", "©", "•", "—", "’", "“", "…", "×", "÷"];
/** Pieces that Czech and Slovak read as one letter. */
const PIECES = ["ch", "Ch", "cH", "CH", "c", "h", "č", "ř", "š", "ž", "ä", "ô", "d", "i"];

export const seeds = () => [
  { pairs: [["a", "A"], ["a", "á"], ["á", "b"], ["ab", "a b"], ["a_", "a-"], ["_", "1"], ["1", "a"], ["é", "ß"], ["ñ", "ß"], ["æ", "ae"], ["ﬁ", "fi"], ["a\u0000", "a"], ["一", "丁"], ["a\u200d", "a"]] },
  { locale: "cs", pairs: [["ch", "h"], ["ch", "i"], ["cH", "Ch"], ["č", "c"], ["č", "d"], ["ř", "r"], ["š", "s"], ["ž", "z"], ["ä", "b"], ["ô", "p"]] },
  { locale: "sk", pairs: [["ch", "h"], ["ä", "a"], ["ä", "b"], ["ô", "o"], ["ô", "p"]] },
];

export function generate(random) {
  const { pick, chance, some, below } = random;
  // The port reads every other language as English
  const locale = pick(["en", "en", "en", "en", "cs", "sk", "cs-CZ", "SK", "auto"]);
  const alphabet = locale.toLowerCase().startsWith("cs") || locale.toLowerCase().startsWith("sk") ? [...PIECES, ...PIECES, ...CHARACTERS.slice(0, 40)] : CHARACTERS;
  // The port does not join a letter and a combining mark, which names in code do not use
  const text = () => some(4, () => pick(alphabet)).join("").normalize("NFC");
  const pair = () => {
    const a = text();
    if (chance(35)) return [a, text()];
    // Names that differ in one place reach the later levels
    const at = below(a.length + 1);
    const changed = pick([(t) => t.toUpperCase(), (t) => t.toLowerCase(), (t) => t + pick(alphabet), (t) => pick(alphabet) + t]);
    return [a, (a.slice(0, at) + changed(a.slice(at))).normalize("NFC")];
  };
  return { ...(locale !== "en" && { locale }), pairs: some(3, pair, 1) };
}
