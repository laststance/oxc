/**
 * An import resolver that gives recorded answers.
 *
 * The recorder asked for each file, but a resolver gives all files of a folder the same answer.
 *
 * `lint-original.mjs` puts it in place of a resolver that only the original's test has. The
 * recorder asked that one before, see `askResolvers` in `recorder.cjs`.
 */
const { dirname } = require("node:path");

exports.interfaceVersion = 2;
exports.resolve = (specifier, file, { answers }) => {
  const inFolder = Object.keys(answers).filter((other) => dirname(other) === dirname(file) && specifier in answers[other]);
  const answer = answers[inFolder.at(-1)]?.[specifier];
  return answer === undefined ? { found: false } : { found: true, path: answer };
};
