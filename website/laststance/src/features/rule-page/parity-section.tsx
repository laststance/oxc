import { CodeBlock } from "@/features/docs/code-block";
import type { Rule } from "@/features/rules/rule-data";
import { needsEslintParity } from "./config-example";

/** Says how close the rule is to its ESLint original, with the numbers behind it. The rule page renders it. */
export function ParitySection({ rule }: { rule: Rule }) {
  const { original, cases, notSupported } = rule;
  const name = original && (
    <a href={`https://www.npmjs.com/package/${original.package}/v/${original.version}`}>
      {original.package} {original.version}
    </a>
  );
  const equalCases =
    cases && `${cases.equal.toLocaleString("en")} of ${cases.total.toLocaleString("en")}`;

  return (
    <>
      <h2 id="eslint">Compared with ESLint</h2>
      {rule.parity === "equal" && (
        <p>
          <strong>Equal.</strong> This rule reports what {name} reports. All{" "}
          {cases?.total.toLocaleString("en")} recorded test cases give the same message, position,
          fix and suggestions.
        </p>
      )}
      {rule.parity === "upstream behavior only" && (
        <p>
          <strong>Upstream behavior only.</strong> This is the rule as Oxlint ships it.{" "}
          {original && cases ? (
            <>
              {equalCases} recorded test cases of {name} give the same message, position, fix and
              suggestions.
            </>
          ) : rule.docsUrl ? (
            "Nobody has compared it with its ESLint original yet, so messages and positions can differ."
          ) : (
            "It has no ESLint original to compare with."
          )}
        </p>
      )}
      {rule.parity === "not supported" && notSupported && (
        <>
          <p>
            <strong>Not supported in full.</strong>{" "}
            {equalCases && `${equalCases} recorded test cases of `}
            {equalCases ? <>{name} give the same result. </> : null}
            At least one program gives a different result. {notSupported.cause}
          </p>
          <CodeBlock
            code={notSupported.code}
            language="tsx"
            title="Smallest program with a different result"
          />
          {notSupported.options.length > 0 && (
            <CodeBlock
              code={JSON.stringify(notSupported.options, null, 2)}
              language="json"
              title="Its options"
            />
          )}
        </>
      )}
      {needsEslintParity(rule) && (
        <p>
          Oxlint ships its own version of this rule, and that version stays the default. The config
          above sets <code>options.eslintParity</code> to use the one described here.
        </p>
      )}
      {rule.otherOriginals.map((other) => (
        <p key={other.package}>
          {other.package} {other.version} ships a rule with the same name. This rule{" "}
          {other.equal ? "is equal to that one too" : "is not equal to that one"}.
        </p>
      ))}
    </>
  );
}
