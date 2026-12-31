use tsrs_ast::SourceFileParseOptions;
use tsrs_core::{ScriptKind, arena::Region, get_script_kind_from_file_name, tspath::Path};

/// A mistake in a file, in the words of TypeScript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub message: String,
    /// Offset in bytes.
    pub start: usize,
}

/// The first mistake that TypeScript's parser finds in a file.
///
/// typescript-eslint stops at it and prints it. The import rules call this for an imported file that Oxc
/// cannot parse, because Oxc has other words and often names another place.
///
/// @param path - Its extension tells whether the file can hold types and JSX.
/// @param text - The file without its byte order mark.
pub fn first_syntax_error(path: &str, text: &str) -> Option<SyntaxError> {
    // The tree and the text go away with the region, at the end of the function
    let region = Region::new_scratch(1 << 16);
    let _scope = region.enter();
    let options = SourceFileParseOptions {
        file_name: path.to_string(),
        path: Path::new(path),
        ..SourceFileParseOptions::default()
    };
    let kind = match get_script_kind_from_file_name(path) {
        // typescript-eslint takes such a file for TypeScript
        ScriptKind::Unknown => ScriptKind::TSX,
        kind => kind,
    };
    let file = tsrs_parser::parse_source_file_owned(options, text.to_string(), kind);
    let first = file.diagnostics().first()?;
    Some(SyntaxError { message: first.localize(), start: first.pos()? as usize })
}
