/**
 * What `Date` of Node reads and writes, in the words of `port_cases/js_date.rs`.
 *
 * `library-ports.mjs` calls it.
 */

// `js_date.rs` counts the local time as UTC
process.env.TZ = "UTC";

const numberText = (number) => (Object.is(number, -0) ? "-0" : String(number));

export function want({ text, parts, time }) {
  if (text !== undefined) return `${numberText(Date.parse(text))}\n`;
  if (parts !== undefined) return `${numberText(new Date(...parts.map(Number)).getTime())}\n`;
  const date = new Date(Number(time));
  return `${numberText(date.getTime())} ${date}\n`;
}

const SYMBOLS = [":", "-", "+", ".", ")", "(", "/", ",", " ", "  ", "::", ":-", "\t", "\u00a0", "@", "[", "'", "\0", "é", "(a)", "(a(b)c)", "(", "(a"];
const WORDS = ["Jan", "feb", "MAR", "april", "mayor", "June", "jul", "Aug", "sept", "Oct", "nov", "Dec", "am", "PM", "a", "pmx", "Z", "z", "UT", "utc", "GMT", "utcx", "EDT", "edt", "CDT", "est", "CST", "mdt", "MST", "pdt", "PST", "T", "t", "Tue", "of", "ja", "é", "Thursday"];
const NUMBERS = ["0", "00", "000", "0000", "1", "01", "001", "2", "9", "10", "11", "12", "13", "23", "24", "25", "28", "29", "30", "31", "32", "49", "50", "59", "60", "61", "69", "70", "99", "100", "400", "530", "0530", "0930", "0060", "999", "1000", "1900", "1969", "1970", "1999", "2000", "2020", "2024", "2359", "2400", "9999", "10000", "012345", "002020", "271821", "275760", "000000", "123456", "0001", "0099", "12345678", "123456789", "1234567890", "0000000001", "5e3"];
const ISO_DATES = ["2020", "2020-02", "2020-02-29", "2021-02-31", "2020-12-31", "2020-13-01", "2020-00-10", "2020-01-32", "2020-01-00", "2020-1-02", "2020-01-2", "1970-01-01", "0000-01-01", "0099-03-01", "9999-12-31", "+002020-01-02", "-000001-01-01", "-000000-01-01", "+000000-01-01", "+275760-09-13", "+275760-09-14", "-271821-04-20", "-271821-04-19", "+02020-01-02", "-2020-01-02"];
const ISO_TIMES = ["", "T", "T03", "T03:04", "T03:04:05", "T03:04:05.6", "T03:04:05.06", "T03:04:05.678", "T03:04:05.6789", "T03:04:05.1234567890", "T03:04:05.", "T24:00", "T24:00:00", "T24:00:00.000", "T24:00:00.001", "T24:00:00.0000", "T24:00:00.0009", "T24:00:00.00000000000009", "T24:00:01", "T24:01", "T25:00", "T23:60", "T23:59:60", "T23:59:59.999", "t03:04", "T3:04", "T03:4", "T0304", " 03:04", " 03:04:05.678", "T03:04 "];
const ISO_ZONES = ["", "", "Z", "z", "+09:00", "-09:30", "+0900", "-0930", "+09", "+9:00", "+23:59", "+24:00", "+09:60", "+0960", "+2359", "+2360", "+2400", " Z", "Z ", "UTC", "+00:00", "-00:00", "+09:0", "+09-00"];

/** Texts that V8 reads although no standard names them, one for each way through its parser. */
const LEGACY = ["Jan 1 2020", "1 January 2020", "1 2 3", "13 2 3", "32 1 2", "0 1 2", "32 2", "1 2", "Feb 3 40", "Feb 40 3", "40 Feb 3", "Feb 3", "3 Feb", "Feb", "40 Feb", "Feb-3-2020", "3-Feb-2020", "1 1 49", "1 1 50", "1 1 99", "1 1 100", "1 2 3 4", "Thu, 01 Jan 1970 00:00:00 GMT", "2020/01/02", "2020-1-2", "1.2.2020", "1/2/2020 5", "1/2/2020 5:", "1/2/2020 5:6", "1/2/2020 5:6:7", "1/2/2020 5:6:7.8", "1/2/2020 5:6:7:8", "1/2/2020 5:6:7:8:9", "1/2/2020 5:6:7:8:9:", "1/2 5:6:7:1000", "1/2/2020 5:60:", "1/2/2020 5:6:60:", "1/2/2020 5:6:7:1000:", "1/2/2020 5::", "1/2/2020 5::6", "1/2/2020 5:6::", "1/2/2020 5:6.7", "1/2/2020 5:60", "1/2/2020 5:6:60", "1/2/2020 24:00", "1/2/2020 24:00:00.000", "1/2/2020 24:01", "1/2/2020 24:00:01", "1/2/2020 24:00:00.001", "1/2/2020 25:00", "1/2/2020 5:6 am", "1/2/2020 12:6 am", "1/2/2020 12:6 pm", "1/2/2020 13:6 pm", "1/2/2020 0:6 pm", "1/2/2020 5 pm", "1/2/2020 5:6 Z", "1/2/2020 5:6Z", "1/2/2020 5:6EST", "1/2/2020 5:6 EST", "1/2/2020 5:6 EDT", "1/2/2020 5:6 CST", "1/2/2020 5:6 CDT", "1/2/2020 5:6 MST", "1/2/2020 5:6 MDT", "1/2/2020 5:6 PST", "1/2/2020 5:6 PDT", "1/2/2020 5:6 UT", "1/2/2020 5:6+1", "1/2/2020 5:6+12", "1/2/2020 5:6+123", "1/2/2020 5:6+1234", "1/2/2020 5:6+12345", "1/2/2020 5:6+12:34", "1/2/2020 5:6-12:34", "1/2/2020 5:6+12:60", "1/2/2020 5:6+:30", "1/2/2020 5:6+", "1/2/2020 5:6+596523:14", "1/2/2020 5:6+596523:15", "1/2/2020 5:6+1193047:0", "1/2/2020 5:6-1193047:0", "1/2/2020 5:6 UTC+2", "1/2/2020 UTC+2", "1/2/2020 UTC", "1/2/2020 EST+2", "1/2/2020+2", "1/2/2020-2", "1/2/2020)", "(a) 1/2/2020", "1/2/2020 (a(b)c)", "1/2/2020 (a", "a 1/2/2020", "a1/2/2020", "1/2/2020 a", "T 1/2/2020", "Z 1/2/2020", "am 1/2/2020", "- 1/2/2020", "+ 1/2/2020", ") 1/2/2020", "-1/2/2020", "+1/2/2020", "+012345", "-000000", "+012345 1", "2020-01-02 5:6", "2020-01 5:6", "2020-01-02T05:06 1", "2020-01-02a", "2020-", "2020-01-", "2020-01-02-", "2020-01-02-3", "2020 T05:06"];
export const seeds = () => [
  ...["", " ", "a", ...ISO_DATES, ...LEGACY].map((text) => ({ text })),
  ...ISO_TIMES.map((time) => ({ text: `2020-01-02${time}` })),
  ...ISO_ZONES.map((zone) => ({ text: `2020-01-02T03:04${zone}` })),
  ...[[2020, 0], [99, 0], [100, 0], [0, 0], [-1, 0], [2020, 1, 29], [2021, 1, 29], [2020, -1], [2020, 12], [2020, 1, 1, 2, 3, 4, 5], ["NaN", 0], [2020, "Infinity"], [99.9, 1.9, 2.9, 3.9, 4.9, 5.9, 6.9], [275760, 8, 13], [275760, 8, 13, 0, 0, 0, 1], [1900, 1, 29], [2000, 1, 29], [2020, 0, 1, 0, 0, 0, 0, 9], [1e6, -9e6], [1e6 + 1, -9e6], [-1e6, 9e6], [-1e6 - 1, 9e6], [8e5, -1e7], [8e5, -1e7 - 1], [-8e5, 1e7], [-8e5, 1e7 + 1], [-5e5, 0, 183e6], [-399999, 0, 1461e5], [-4e5, 0, 1461e5]].map((parts) => ({ parts: parts.map(String) })),
  ...["0", "-0", "-0.5", "0.5", "1.9", "-1.9", "NaN", "Infinity", "8.64e15", "-8.64e15", "8640000000000001", "8640000000000000.5", "-1", "-86400000", "951782400000", "-62167219200000", "-62167219200001", "-62198755200000", "-8630731699200000", "1577836800000", "1609459199999"].map((time) => ({ time })),
];

export function generate(random) {
  const { pick, chance, some, below } = random;
  const number = () => (chance(60) ? pick(NUMBERS) : String(below(10 ** (1 + below(6)))));
  const token = () => pick([number, number, number, () => pick(SYMBOLS), () => pick(SYMBOLS), () => pick(WORDS)])();
  /** Leaves one character out, or puts another one in. */
  const broken = (text) => {
    const at = below(text.length + 1);
    return text.slice(0, at) + (chance(50) ? token() : "") + text.slice(at + below(2));
  };
  const time = () => {
    const parts = [number(), pick([number, () => String(below(60))])(), pick([number, () => String(below(60))])()].slice(0, 1 + below(3)).join(":");
    return `${parts}${chance(30) ? `${pick([".", ":"])}${number()}` : ""}${chance(35) ? `${pick(["", " "])}${pick(WORDS)}` : ""}${chance(30) ? `${pick(["", " "])}${pick(["+", "-"])}${number()}${chance(40) ? `:${number()}` : ""}` : ""}`;
  };
  const iso = () => `${pick(ISO_DATES)}${pick(ISO_TIMES)}${pick(ISO_ZONES)}`;
  const legacy = () => {
    const day = [number(), chance(40) ? pick(WORDS) : number(), number()].slice(0, 1 + below(3));
    const parts = [day.join(pick([" ", " ", "/", "-", ", "])), ...(chance(60) ? [time()] : [])];
    return (chance(80) ? parts : parts.reverse()).join(pick([" ", " ", "", "T", ","]));
  };
  if (chance(80)) {
    const text = pick([iso, iso, legacy, legacy, legacy, () => pick(LEGACY), () => some(8, token, 1).join("")])();
    return { text: chance(25) ? broken(text) : text };
  }
  /** A number of about the given size, now and then with a fraction. */
  const near = (size) => {
    const value = Math.trunc((random.below(2 ** 31) / 2 ** 30 - 1) * size);
    return chance(10) ? value + 0.5 : value;
  };
  const odd = () => pick(["NaN", "Infinity", "-Infinity", "-0", "1e300", "1e17", "-1e17"]);
  if (chance(50)) return { time: String(chance(5) ? odd() : near(pick([1e3, 1e8, 1e11, 1e13, 1e14, 8.7e15]))) };
  const years = () => pick([() => below(110) - 5, () => 1970 + below(130), () => near(280000), () => near(1.2e6)])();
  // A year that is too far away can come back by its months or days
  const months = () => pick([() => below(12), () => below(40) - 20, () => near(3000), () => near(1.1e7)])();
  const rest = [() => near(pick([31, 500, 1e8, 4e8])), ...[24, 60, 60, 1000].map((limit) => () => (chance(70) ? below(limit) : near(pick([1e3, 1e9, 1e14]))))];
  const parts = [years(), months(), ...rest.map((part) => part())].slice(0, 2 + below(6));
  if (chance(5)) parts[below(parts.length)] = odd();
  return { parts: parts.map(String) };
}
