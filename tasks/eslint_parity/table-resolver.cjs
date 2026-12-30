/**
 * An import resolver that gives recorded answers.
 *
 * `lint-original.mjs` puts it in place of a resolver that only the original's test has. The
 * recorder asked that one before, see `askResolvers` in `recorder.cjs`.
 */
exports.interfaceVersion = 2;
exports.resolve = (specifier, file, { answers }) => {
  const answer = answers[file]?.[specifier];
  return answer === undefined ? { found: false } : { found: true, path: answer };
};
