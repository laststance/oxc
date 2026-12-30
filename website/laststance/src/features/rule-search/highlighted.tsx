/**
 * Marks the parts of a text that match the search words.
 *
 * The rule list uses it for names and descriptions. Text between backticks turns into code.
 *
 * @param words - Lower-case search words.
 */
export function Highlighted({ text, words }: { text: string; words: string[] }) {
  return text.split("`").map((part, index) => {
    const marked = markWords(part, words);
    // Every second part sat between two backticks
    return index % 2 === 1 ? <code key={index}>{marked}</code> : <span key={index}>{marked}</span>;
  });
}

function markWords(text: string, words: string[]) {
  if (words.length === 0) return text;
  const pattern = new RegExp(
    `(${words.map((word) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`,
    "gi",
  );
  // `split` with a group returns the matches at the odd positions
  return text
    .split(pattern)
    .map((part, index) => (index % 2 === 1 ? <mark key={index}>{part}</mark> : part));
}
