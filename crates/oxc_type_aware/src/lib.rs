//! TypeScript types for lint rules that compare with typescript-eslint.
//!
//! `oxc_linter` calls [`run`] once per lint run. It builds the TypeScript programs of all files
//! inside this process with the `tsrs` crates, and gives each file's [`TypeServices`] to the rules.

mod engine;
mod node_map;
mod services;
mod syntax;

pub use engine::{ConfigError, Request, Visitor, run};
pub use node_map::start_of;
pub use services::TypeServices;
pub use syntax::{SyntaxError, first_syntax_error};

pub use tsrs_ast as ast;
pub use tsrs_checker as checker;
pub use tsrs_compiler as compiler;
pub use tsrs_core as core;
pub use tsrs_scanner as scanner;
