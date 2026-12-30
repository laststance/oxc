/** Renders the only Markdown a short description has: text between backticks. */
export function InlineCode({ text }: { text: string }) {
  // Every second part sat between two backticks
  return text
    .split("`")
    .map((part, index) => (index % 2 === 1 ? <code key={index}>{part}</code> : part));
}
