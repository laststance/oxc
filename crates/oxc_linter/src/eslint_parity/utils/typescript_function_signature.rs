//! `src/util/FunctionSignature.ts` of `@typescript-eslint/eslint-plugin`.

use oxc_type_aware::{
    ast::Node,
    checker::{Checker, Type},
    core::P,
};

use super::ts_api_utils::{is_rest_parameter, number_index_type};

/// Goes through the parameters of the signature that a call uses.
pub struct FunctionSignature {
    parameters: Vec<P<Type>>,
    rest: Option<Rest>,
    index: usize,
    has_consumed_arguments: bool,
}

enum Rest {
    Tuple(&'static [P<Type>]),
    Other(P<Type>),
}

impl FunctionSignature {
    pub fn new(checker: &mut Checker, node: P<Node>) -> Self {
        let signature = checker.get_resolved_signature_exported(node);
        let mut parameters = vec![];
        let mut rest = None;
        for parameter in signature.parameters() {
            let Some(ty) = checker.get_type_of_symbol_at_location(*parameter, Some(node)) else {
                continue;
            };
            if is_rest_parameter(*parameter) {
                let ty = checker.get_base_constraint_of_type(ty).unwrap_or(ty);
                rest = Some(if ty.is_tuple_type() {
                    Rest::Tuple(checker.get_type_arguments(ty))
                } else {
                    Rest::Other(number_index_type(checker, ty).unwrap_or(ty))
                });
                break;
            }
            parameters.push(ty);
        }
        Self { parameters, rest, index: 0, has_consumed_arguments: false }
    }

    /// Call it after a spread with an open end, whose values can be for any parameter.
    pub fn consume_remaining_arguments(&mut self) {
        self.has_consumed_arguments = true;
    }

    /// Type of the parameter for the next argument, or `None` if the function takes no more.
    pub fn next_parameter_type(&mut self) -> Option<P<Type>> {
        let index = self.index;
        self.index += 1;
        if !self.has_consumed_arguments
            && let Some(ty) = self.parameters.get(index)
        {
            return Some(*ty);
        }
        match self.rest.as_ref()? {
            Rest::Other(ty) => Some(*ty),
            Rest::Tuple(types) => {
                let at = index.checked_sub(self.parameters.len());
                at.filter(|_| !self.has_consumed_arguments)
                    .and_then(|at| types.get(at))
                    .or_else(|| types.last())
                    .copied()
            }
        }
    }
}
