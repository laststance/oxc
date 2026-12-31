/**
 * Answers "what does the original report for this code?" over stdin and stdout.
 *
 * The property tests keep one of these running per thread. Each request is one JSON line
 * `{ package, case }`, and each answer is one JSON line from `lintWithOriginal`. With
 * `asksForVersion: true` the answer is `{ dependsOnVersion }` from `dependsOnTypeScriptVersion`.
 */
import { dependsOnTypeScriptVersion, lintWithOriginal } from "./lint-original.mjs";

// Plugins print warnings, which would break the one-line-per-answer format
console.log = console.warn = console.error = console.info = () => {};

/** `node:readline` also breaks lines at U+2028 and U+2029, which JSON leaves as they are. */
async function* requests() {
  let pending = "";
  process.stdin.setEncoding("utf8");
  for await (const chunk of process.stdin) {
    const lines = (pending + chunk).split("\n");
    pending = lines.pop();
    yield* lines;
  }
}

for await (const line of requests()) {
  const { package: name, case: testCase, asksForVersion } = JSON.parse(line);
  let answer;
  try {
    answer = asksForVersion ? { dependsOnVersion: await dependsOnTypeScriptVersion(testCase) } : await lintWithOriginal(name, testCase);
  } catch (error) {
    answer = { crash: String(error.message).split("\n")[0] };
  }
  process.stdout.write(`${JSON.stringify(answer)}\n`);
}
