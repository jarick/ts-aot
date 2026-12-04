mod convert_expr;
mod convert_stmt;
mod converter;
pub(crate) mod nullish;
mod ops;
mod program;

#[cfg(test)]
mod tests;

use std::ops::Deref;

use ts_aot_ir_hir::HirStmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct HirBlock(pub Vec<HirStmt>);

impl Deref for HirBlock {
    type Target = [HirStmt];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub use converter::ExprConverter;
pub use program::convert_program;

#[cfg(test)]
pub(crate) use converter::{ClassPath, build_class_index, class_at_path, index_decl};

pub(crate) use nullish::optional_chain_result;
pub(crate) use program::qualified_name;

#[cfg(test)]
pub(crate) use convert_stmt::is_local_reassigned;

pub(crate) const PLACEHOLDER_FUNCTION: ts_aot_core::FunctionId =
    ts_aot_core::FunctionId::from_raw(u32::MAX);
