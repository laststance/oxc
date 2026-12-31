// `prettierExceptions` gives these the layout of Prettier, where this formatter has one layout for all.

// A comment before a member's `.` puts the argument in parentheses (DIVERGENCES.md#return-member-comment-no-parens)
function* argument() {
  if (first) return words
    // c
    .filter((word) => word.length > 0);
  if (second) throw errors
    // c
    ?.at(0);
  yield words!
    // c
    .filter((word) => word.length > 0) ? yes : no;
  // Not one behind the object on its line, and not one inside of the arguments
  if (third) return words // c
    .filter((word) => word.length > 0);
  // The expressions break together with the parentheses
  if (fourth) return (firstExpressionOfTheSequence(first), secondExpressionOfTheSequence(second), 1);
  return words.map((word) => word
    // c
    .trim());
}

// A computed member keeps its object behind the `(` (DIVERGENCES.md#computed-member-object-paren-break)
const opener = (backtickOpenerPattern.exec(someLineOfText) ?? tildeOpenerPattern.exec(someLineOfText))?.[1];
(someVeryLongConditionOfThisLine ? someVeryLongConsequentValue : someVeryLongAlternateValue)[index];
// The same with a `.` breaks behind it
const input = (backtickOpenerPattern.exec(someLineOfText) ?? tildeOpenerPattern.exec(someLineOfText))?.input;

// A line comment before an `else` breaks the body (DIVERGENCES.md#head-body-comment-relocation)
if (roll < 0.4) service.stop(); // stops
else if (roll < 0.8) service = makeService(); // starts again
else service.sync(); // syncs
if (roll < 0.4) service.stop(); /* stops */
else service.sync();
if (roll < 0.4) {
  service.stop();
} // stops
else service.sync();

// A comma expression lines up with its `(` (DIVERGENCES.md#sequence-indent-in-parens)
call((firstExpressionOfTheSequence(argument), secondExpressionOfTheSequence(argument)), last);
value = (firstExpressionOfTheSequence(argument), secondExpressionOfTheSequence(argument));
const { property = (firstExpressionOfTheSequence(argument), secondExpressionOfTheSequence()) } = value;
// Not in an arrow's body and a unary's argument
const arrow = () => (firstExpressionOfTheSequence(argument), secondExpressionOfTheSequence(argument));
void (firstExpressionOfTheSequence(argument), secondExpressionOfTheSequence(argument), third);

// A `!` ends the member chain
const beforeValuesLoad = harness.postedMessages().slice(-1)[0]!.nodeHistoryPositions;
const withoutAssertion = harness.postedMessages().slice(-1)[0].nodeHistoryPositions1;
