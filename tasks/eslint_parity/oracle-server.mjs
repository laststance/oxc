/**
 * Answers "what does the original report for this code?" over stdin and stdout.
 *
 * The property tests keep one of these running per thread. Each request is one JSON line
 * `{ package, case }`, and each answer is one JSON line from `lintWithOriginal`.
 */
import { lintWithOriginal } from "./lint-original.mjs";

// Plugins print warnings, which would break the one-line-per-answer format
console.log = console.warn = console.error = console.info = () => {};

/** Splits at `\n` only. `node:readline` also splits at U+2028, which JSON leaves unescaped. */
async function* requests() {
  let pending = "";
  for await (const chunk of process.stdin.setEncoding("utf8")) {
    const lines = (pending + chunk).split("\n");
    pending = lines.pop();
    yield* lines;
  }
}

for await (const line of requests()) {
  const { package: name, case: testCase } = JSON.parse(line);
  let answer;
  try {
    answer = await lintWithOriginal(name, testCase);
  } catch (error) {
    answer = { crash: String(error.message).split("\n")[0] };
  }
  process.stdout.write(`${JSON.stringify(answer)}\n`);
}
