/**
 * Answers "what does the original report for this code?" over stdin and stdout.
 *
 * The property tests keep one of these running per thread. Each request is one JSON line
 * `{ package, case }`, and each answer is one JSON line from `lintWithOriginal`.
 */
import { createInterface } from "node:readline";
import { lintWithOriginal } from "./lint-original.mjs";

// Plugins print warnings, which would break the one-line-per-answer format
console.log = console.warn = console.error = console.info = () => {};

for await (const line of createInterface({ input: process.stdin })) {
  const { package: name, case: testCase } = JSON.parse(line);
  let answer;
  try {
    answer = await lintWithOriginal(name, testCase);
  } catch (error) {
    answer = { crash: String(error.message).split("\n")[0] };
  }
  process.stdout.write(`${JSON.stringify(answer)}\n`);
}
