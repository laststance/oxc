/**
 * What JavaScript reads from the text of a number, and the text it writes for one, in the words of
 * `port_cases/js_number.rs`. For a literal, it says whether `no-loss-of-precision` reports it.
 *
 * `library-ports.mjs` calls it.
 */
import { builtinRules } from "eslint/use-at-your-own-risk";
import * as espree from "espree";

const numberText = (number) => (Object.is(number, -0) ? "-0" : String(number));

/** @returns `undefined` if the text is no literal. */
function losesPrecision(literal) {
  let body;
  try {
    ({ body } = espree.parse(literal, { ecmaVersion: "latest", sourceType: "script" }));
  } catch {
    return undefined;
  }
  const node = body[0]?.expression;
  if (body.length !== 1 || typeof node?.value !== "number") return undefined;
  let isReported = false;
  builtinRules.get("no-loss-of-precision").create({ report: () => (isReported = true) }).Literal(node);
  return `${isReported}\n`;
}

/**
 * Whether V8 gives this answer on x64 only.
 *
 * It sums up the digits of a number with an odd base as a float, and ARM rounds once where x64 rounds twice:
 * `parseInt("590682970532", 34)` ends in 300 there and in 370 here. The port does what x64 does.
 * `library-ports.mjs` asks this, so a Mac neither compares such an input nor writes it again.
 */
export const dependsOnProcessor = ({ text, radix }) =>
  text !== undefined && radix !== undefined && ![2, 4, 8, 10, 16, 32].includes(radix) && Math.abs(parseInt(text, radix)) > Number.MAX_SAFE_INTEGER;

export function want({ text, radix, number, method, argument, literal }) {
  if (literal !== undefined) return losesPrecision(literal);
  if (text !== undefined) return `${numberText(parseInt(text, radix))} ${numberText(parseFloat(text))}\n`;
  try {
    return `${Number(number)[method](...(argument === undefined ? [] : [Number(argument)]))}\n`;
  } catch {
    return "throws\n";
  }
}

const NUMBERS = ["0", "-0", "1", "-1", "0.5", "1.5", "2.5", "-2.5", "0.05", "0.95", "0.995", "0.999", "9.5", "9.95", "99.5", "999.5", "1.45", "1.005", "1.255", "123.456", "0.1", "0.2", "0.3", "0.001", "0.000001", "0.0000015", "1e-7", "1.5e-7", "1e-3", "1e-5", "1e-6", "6e-7", "4e-7", "1e-10", "5e-324", "2.2250738585072014e-308", "1e20", "1e21", "123456789012345680000", "999999999999999900000", "1e22", "1e100", "1.7976931348623157e308", "255", "256", "4294967296", "4503599627370496.5", "9007199254740991", "9007199254740992", "9007199254740993", "9007199254740994", "18014398509481984", "36028797018963968", "NaN", "Infinity", "-Infinity", "0.3333333333333333", "0.6666666666666666", "0.49999999999999994", "0.9999999999999999", "35.99999999999999", "15.999999999999998"];
const METHODS = ["toString", "toString", "toFixed", "toExponential", "toPrecision"];
const PLACES = ["0", "1", "2", "3", "5", "6", "7", "10", "15", "16", "17", "20", "21", "22", "36", "37", "50", "99", "100", "101", "-1", "1.9", "0.9", "-0.9", "NaN", "Infinity"];
const SPACES = ["", "", "", " ", "\t\n", "\u00a0", "\ufeff", "\u180e", "\u0085"];
const LITERALS = ["0", "00", "000", "0.0", "0e5", "0x0", "0b0", "0o0", ".0", "0.", "5", "5.", "5.0", "5.e1", "5e0", "5e+1", "5e-1", "5E1", ".5", ".05", "0.5", "010", "017", "018", "08", "08.5", "0777777777777777777", "0400000000000000001", "9007199254740991", "9007199254740992", "9007199254740993", "9007199254740994", "900719925474099_3", "9_007_199_254_740_993", "900719925474099.30e1", "0x1FFFFFFFFFFFFF", "0x20000000000000", "0x20000000000001", "0X20000000000001", "0x20_0000_0000_0001", "0b11", "0B11", "0o17", "0O17", "0b100000000000000000000000000000000000000000000000000001", "0o400000000000000001", "0x3FFFFFFFFFFFFE", "0x7FFFFFFFFFFFFC", "0x7FFFFFFFFFFFFE", `0x1${"0".repeat(255)}`, `0x1${"0".repeat(256)}`, `0xF${"0".repeat(255)}`, `0b1${"0".repeat(1023)}`, `0b1${"0".repeat(1024)}`, `0o1${"0".repeat(341)}`, `0o2${"0".repeat(341)}`, "1e308", "1.8e308", "1e309", "1e400", "1.7976931348623157e308", "1.7976931348623159e308", "5e-324", "4e-324", "2e-324", "4.9e-324", "4.94065645841246544e-324", "2.2250738585072014e-308", "2.225073858507201e-308", "1.23e-310", "1e-400", "0.0000000000000000000000001", "0.10000000000000001", "0.1000000000000000055511151231257827", "123456789012345678901234567890", "100000000000000000000000", "1000000000000000000000001", "1.0000000000000000", "10.000000000000000", "0.000", `1.${"0".repeat(99)}`, `1.${"0".repeat(100)}`, `1.${"0".repeat(101)}`, `0.5${"0".repeat(99)}`, `0.5${"0".repeat(100)}`, `1${"0".repeat(100)}`, `1${"0".repeat(120)}`, "1e999999999999999999999", "0e999999999999999999999", "0.0e-5", "1e0000000000000000000000001", "1n"];

export const seeds = () => [
  ...["", " ", "0", "-0", "+0", "12", "-12", "+12", "+-12", "--1", "12px", "0x1F", "0X1f", "-0x1F", "0x", "0xg", "0b11", "1.5", "-1.5e3", "1e", "1e+", "1e+5x", "1.2.3", ".5", "-.5", "5.", ".", "-", "e5", "Infinity", "-Infinity", "+Infinity", "-Infinityx", "infinity", "inf", "nan", "NaN", "Infinit", " \u00a01", "\ufeff1", "\u180e1", "9007199254740993", "123456789012345678901234567890", "9".repeat(400), "1e1000", "1_000", "é1", "1é"].map((text) => ({ text })),
  ...[["z", 36], ["Z", 36], ["z", 35], ["102", 2], ["102", 3], ["0x1F", 16], ["0x1F", 10], ["0x1F", 36], ["0b11", 2], ["1", 1], ["1", 37], ["1", -1], ["1", 0], ["ff", 16], ["zzzzzzzzzzzzzzzzzzzz", 36], ["100000000000000000000000000000000000000000000000000001", 2], ["2000000000000100001", 16], ["2000000000000100000", 16], ["2000000000000300000", 16]].map(([text, radix]) => ({ text, radix })),
  ...NUMBERS.flatMap((number) => ["toString", "toFixed", "toExponential", "toPrecision"].map((method) => ({ number, method }))),
  ...NUMBERS.flatMap((number) => [["toString", "2"], ["toString", "10"], ["toString", "36"], ["toFixed", "0"], ["toFixed", "2"], ["toFixed", "100"], ["toExponential", "0"], ["toExponential", "3"], ["toExponential", "100"], ["toPrecision", "1"], ["toPrecision", "3"], ["toPrecision", "100"]].map(([method, argument]) => ({ number, method, argument }))),
  // The last place is rounded up, which goes on to the places before it
  ...[["0.5555555555555555", "3"], ["0.2222222222222222", "6"], ["0.2716049382716049", "3"], ["0.004132231404958677", "22"]].map(([number, argument]) => ({ number, method: "toString", argument })),
  ...LITERALS.map((literal) => ({ literal })),
];

export function generate(random) {
  const { pick, chance, some, below } = random;
  const digits = (most, least = 0, base = "0123456789") => some(most, () => pick(base), least).join("");
  const exponent = (letters) => (chance(35) ? `${pick(letters)}${pick(["", "+", "-"])}${pick([() => digits(1, 1), () => digits(2, 1), () => String(290 + below(40))])()}` : "");
  const decimal = () => pick([() => pick(NUMBERS), () => digits(18, 1), () => `${digits(4)}.${digits(20)}`, () => `0.${"0".repeat(below(9))}${digits(6, 1)}`, () => `${digits(4)}${pick(["9", "5", "49", "50"]).repeat(1 + below(8))}`, () => `${digits(3)}.${pick(["9", "5", "49", "50"]).repeat(1 + below(8))}`])();
  const kind = below(100);
  if (kind < 25) {
    const alphabet = "0123456789abcdefghijklmnopqrstuvwxyzABCXYZ_.-+é";
    const radix = pick([undefined, undefined, 0, 2, 8, 10, 16, 16, 36, below(40) - 1]);
    const number = pick([decimal, () => digits(30, 0, alphabet), () => `0${pick(["x", "X", "b", "o"])}${digits(20, 0, "0123456789abcdefABCDEFg")}`, () => pick(["Infinity", "infinity", "NaN", "Inf"])])();
    return { text: `${pick(SPACES)}${pick(["", "", "", "-", "+", "+-"])}${number}${exponent(["e", "E"])}${chance(20) ? pick(["x", " ", ".", "e", "+", "é", "_1", "\0"]) : ""}`, ...(radix !== undefined && { radix }) };
  }
  if (kind < 65) {
    const text = `${pick(["", "", "-"])}${decimal()}${exponent(["e"])}`;
    const number = Number(text);
    const method = pick(METHODS);
    const argument = chance(12) ? undefined : chance(20) ? pick(PLACES) : String(method === "toString" ? 2 + below(35) : below(pick([4, 22, 101])));
    return { number: numberText(Number.isNaN(number) ? 0 : number), method, ...(argument !== undefined && { argument }) };
  }
  // Half of the digits are zeros, because a run of them does not count at every place
  const sparse = (most, least, base) => some(most, () => (chance(50) ? "0" : pick(base)), least).join("");
  const separated = (text) => (chance(10) ? text.replace(/(?<=\d)(?=\d{2}$)/, "_") : text);
  const literal = pick([
    () => pick(LITERALS),
    () => `0${pick(["x", "X"])}${pick(["", "0", "1", "3", "7", "f"])}${pick([digits, sparse])(16, 1, "0123456789abcdefABCDEF")}${"0".repeat(chance(20) ? below(260) : 0)}`,
    () => `0${pick(["b", "B"])}${pick([digits, sparse])(60, 1, "01")}${"0".repeat(chance(20) ? below(1030) : 0)}`,
    () => `0${pick(["o", "O", "", ""])}${pick([digits, sparse])(20, 1, "01234567")}${"0".repeat(chance(20) ? below(345) : 0)}`,
    () => `${digits(20, 1)}${"0".repeat(below(6))}${exponent(["e", "E"])}`,
    () => `${digits(10)}.${sparse(20, 1, "0123456789")}${exponent(["e", "E"])}`,
    () => `${pick(["", "0"])}.${"0".repeat(below(30))}${digits(18, 1)}${exponent(["e", "E"])}`,
    // The shortest text of a number, and one that has a last digit too many
    () => `${Number(`${digits(17, 1)}e${below(600) - 300}`)}`.replace("e+", "e"),
    () => `${Number(`0.${digits(17, 1)}`)}${pick(["", "0", "1"])}`,
    () => `${digits(1, 1)}.${digits(17)}e-${300 + below(26)}`,
  ])();
  return { literal: separated(literal) };
}
