//! Several edits as one replacement, which is what ESLint makes of a fix with several parts.

use oxc_span::Span;

/// Texts that replace parts of the source text.
#[derive(Debug, Default)]
pub struct Edits(Vec<(Span, String)>);

impl Edits {
    pub fn replace(&mut self, span: Span, text: impl Into<String>) {
        self.0.push((span, text.into()));
    }

    pub fn insert(&mut self, at: u32, text: impl Into<String>) {
        self.replace(Span::empty(at), text);
    }

    pub fn remove(&mut self, span: Span) {
        self.replace(span, "");
    }

    /// Joins the edits and the text between them.
    ///
    /// @returns `None` without any edit, or if two of them overlap, where ESLint throws.
    pub fn join(mut self, source_text: &str) -> Option<(Span, String)> {
        // The sort keeps the order of two edits at one place
        self.0.sort_by_key(|(span, _)| (span.start, span.end));
        let start = self.0.first()?.0.start;
        let mut end = start;
        let mut joined = String::new();
        for (span, text) in self.0 {
            joined.push_str(source_text.get(end as usize..span.start as usize)?);
            joined.push_str(&text);
            end = span.end;
        }
        Some((Span::new(start, end), joined))
    }
}
