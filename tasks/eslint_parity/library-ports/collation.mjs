/**
 * How `String.prototype.localeCompare` of Node orders two names, in the words of
 * `port_cases/collation.rs`. Rules of several plugins sort names with it.
 *
 * `library-ports.mjs` calls it.
 */

const baseNumeric = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

export function want({ locale = "en", isBaseNumeric = false, pairs }) {
  if (isBaseNumeric) return `${pairs.map(([a, b]) => Math.sign(baseNumeric.compare(a, b))).join(" ")}\n`;
  // The plugins read `auto` as the locale of the machine, which is English where the originals run
  return `${pairs.map(([a, b]) => Math.sign(a.localeCompare(b, locale === "auto" ? "en" : locale))).join(" ")}\n`;
}

const CHARACTERS = [..."abcdhzABCDHZ0129 _-.,:'\"!?()[]{}@*/\\&#%`^+<=>|~$;", ..."éÉèêëàâäÄåÅãõñÑöÖôÔüÜçÇčČřŘšŠžŽďťňľĺŕýÿøØæÆœŒßẞðþłŁđŧħı İǆǅ", ..."αβγΑάабвгБёйијĳﬁ½²①ⅠＡａ", "\u00a0", "\u00ad", "\u200b", "\u200c", "\u200d", "\u2060", "\ufeff", "\t", "\n", "\u0000", "\u0001", "\u007f", "\u{e0041}", "\u{1d165}", "一", "丁", "中", "龠", "あ", "ア", "가", "글", "ㅂ", "바", "㉯", "ก", "ข", "เ", "แ", "ກ", "ຂ", "ເ", "ﺑ", "ﺒ", "ǽ", "😀", "！", "€", "¥", "§", "©", "•", "—", "’", "“", "…", "×", "÷"];
/**
 * Any character but an accent, which can end up behind a letter that has no form with it. `order.txt`
 * lacks Chinese outside of the basic plane.
 */
function anyCharacter({ below }) {
  const char = String.fromCodePoint(below(0x20000));
  return /[\p{Cn}\p{Co}\p{Cs}\p{M}]|[\u{20000}-\u{3ffff}]/u.test(char.normalize("NFKD")) ? "あ" : char;
}
/** Pieces that Czech and Slovak read as one letter. */
const PIECES = ["ch", "Ch", "cH", "CH", "c", "h", "č", "ř", "š", "ž", "ä", "ô", "a", "d", "i", "o", "r", "s", "z", "ṧ", "ǟ", "ố", "ộ", "cḩ", "cħ"];
const DIGITS = ["0", "0", "1", "2", "9", "10", "007", "1", "a", "A", "á", "b", " ", "-", ".", "²", "①", "１", "½", "٣", "\u0301", "\u200d", "เ", "ข", "ເ", "ຂ"];

export const seeds = () => [
  { pairs: [["a", "A"], ["a", "á"], ["á", "b"], ["ab", "a b"], ["a_", "a-"], ["_", "1"], ["1", "a"], ["é", "ß"], ["ñ", "ß"], ["æ", "ae"], ["ﬁ", "fi"], ["a\u0000", "a"], ["一", "丁"], ["a\u200d", "a"]] },
  { locale: "cs", pairs: [["ch", "h"], ["ch", "i"], ["cH", "Ch"], ["č", "c"], ["č", "d"], ["ř", "r"], ["š", "s"], ["ž", "z"], ["ä", "b"], ["ô", "p"]] },
  { isBaseNumeric: true, pairs: [["a10", "A9"], ["a010", "á10"], ["1", "a"], ["²", "10"], ["x1y2", "x1y10"], ["0", "00"], ["1 2", "12"], ["1", "１"], ["x\u0301", "x"], ["1\u03012", "12"]] },
  // A syllable is the same as the letters in it
  { pairs: [...[..."가힣글뷁"].map((syllable) => [syllable, syllable.normalize("NFD")]), ["각", "개"], ["ㅂ", "바"]] },
  // With a sign behind the first letter, the letters stay apart
  { pairs: [..."가각힣글"].flatMap((syllable) => { const [first, ...rest] = syllable.normalize("NFD"); return [[syllable, [first, "\u00ad", ...rest].join("")], [`${syllable}a`, `${[first, "\u00ad", ...rest].join("")}b`]]; }) },
  // The first character behind the line breaks, two runs of Chinese that meet, and what comes last
  { pairs: [["\u0085", "\t"], ["\u0085", ""], ["\u2028", "\r"], ["\u4e0c", "\u4e90"], ["龠", "\ufffd"], ["龠", "\u{e1000}"], ["æ", "ǽ"], ["ﺑ", "ﺒ"], ["áe", "æ"]] },
  // A combining mark behind its letter
  { pairs: [["e\u0301", "é"], ["e\u0301", "e"], ["e\u0301a", "eb"], ["a\u0323\u0302", "ậ"], ["a\u0302\u0323", "ậ"]] },
  { locale: "cs", pairs: [["c\u030cz", "czd"], ["c\u030c", "č"], ["c\u030ch", "ch"], ["ch\u030c", "cȟ"], ["s\u030ca", "sz"]] },
  { locale: "sk", pairs: [["ch", "h"], ["ä", "a"], ["ä", "b"], ["ô", "o"], ["ô", "p"]] },
  // Letters of their own in Slovak alone, also with one more accent
  ...["cs", "sk"].map((locale) => ({ locale, pairs: [["äa", "az"], ["ǟa", "az"], ["ǟ", "ä"], ["ôa", "oz"], ...[..."ốồổỗộ"].flatMap((letter) => [[`${letter}a`, "oz"], [letter, "ô"]])] })),
];

export function generate(random) {
  const { pick, chance, some, below } = random;
  // The port reads every other language as English
  const locale = pick(["en", "en", "en", "en", "cs", "sk", "cs-CZ", "SK", "auto"]);
  const alphabet = locale.toLowerCase().startsWith("cs") || locale.toLowerCase().startsWith("sk") ? [...PIECES, ...PIECES, ...CHARACTERS.slice(0, 40)] : CHARACTERS;
  const isBaseNumeric = locale === "en" && chance(35);
  // A letter and a combining mark count like the one character that stands for both. The port reads
  // them apart if a sign that nobody sees stands in between, so they are only taken apart at the end
  const written = (name) => (chance(35) ? name.normalize("NFD") : name);
  const text = () => some(isBaseNumeric ? 6 : 4, () => (chance(20) ? anyCharacter(random) : pick(isBaseNumeric && chance(75) ? DIGITS : alphabet))).join("").normalize("NFC");
  const pair = () => {
    const a = text();
    if (chance(35)) return [written(a), written(text())];
    // Names that differ in one place reach the later levels
    const at = below(a.length + 1);
    const changed = pick([(t) => t.toUpperCase(), (t) => t.toLowerCase(), (t) => t + pick(alphabet), (t) => pick(alphabet) + t]);
    return [written(a), written((a.slice(0, at) + changed(a.slice(at))).normalize("NFC"))];
  };
  return { ...(locale !== "en" && { locale }), ...(isBaseNumeric && { isBaseNumeric }), pairs: some(3, pair, 1) };
}
