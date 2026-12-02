use ts_aot_core::{Atom, FieldId, LocalId, Type, TypeTable};
use ts_aot_ir_hir::HirExpr;
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirPlaceBase, MirStmt};

use crate::hir_to_mir::convert_expr::util::hir_expr_type_id;
use crate::hir_to_mir::converter::ExprConverter;

#[derive(PartialEq, Eq)]
enum RootKey<'a> {
    Global(&'a Atom),
    Local(LocalId),
}

struct ReceiverPath<'a> {
    root: RootKey<'a>,
    fields: Vec<FieldId>,
}

fn root_keys_match(left: &RootKey<'_>, right: &RootKey<'_>) -> bool {
    match (left, right) {
        (RootKey::Global(left), RootKey::Global(right)) => left == right,
        (RootKey::Local(left), RootKey::Local(right)) => left == right,
        _ => false,
    }
}

fn receiver_path(expr: &MirExpr) -> Option<ReceiverPath<'_>> {
    match expr {
        MirExpr::Global(name) => Some(ReceiverPath {
            root: RootKey::Global(name),
            fields: Vec::new(),
        }),
        MirExpr::Local(id) => Some(ReceiverPath {
            root: RootKey::Local(*id),
            fields: Vec::new(),
        }),
        MirExpr::Field { base, field, .. } => {
            let mut path = receiver_path(base)?;
            path.fields.push(*field);
            Some(path)
        }
        MirExpr::Index { base, .. } | MirExpr::OptionalChain { base, .. } => receiver_path(base),
        _ => None,
    }
}

fn place_base_path(base: &MirPlaceBase) -> Option<(RootKey<'_>, Vec<FieldId>)> {
    match base {
        MirPlaceBase::Local(id) => Some((RootKey::Local(*id), Vec::new())),
        MirPlaceBase::Global(name) => Some((RootKey::Global(name), Vec::new())),
        MirPlaceBase::Field { base, field, .. } => {
            let (root, mut fields) = place_base_path(base)?;
            fields.push(*field);
            Some((root, fields))
        }
        MirPlaceBase::Index { .. } | MirPlaceBase::Chain { .. } => None,
    }
}

fn place_rebinds(place: &MirPlace, receiver: &ReceiverPath<'_>) -> bool {
    let (root, fields) = match place {
        MirPlace::Local { id } => (RootKey::Local(*id), Vec::new()),
        MirPlace::Global(name) => (RootKey::Global(name), Vec::new()),
        MirPlace::Field { base, field, .. } => {
            let Some((root, mut fields)) = place_base_path(base) else {
                return false;
            };
            fields.push(*field);
            (root, fields)
        }
        MirPlace::Index { .. } => return false,
    };
    root_keys_match(&root, &receiver.root) && receiver.fields.starts_with(&fields)
}

fn block_rebinds(block: &MirBlock, receiver: &ReceiverPath<'_>) -> bool {
    block.stmts.iter().any(|stmt| stmt_rebinds(stmt, receiver))
}

fn stmt_rebinds(stmt: &MirStmt, receiver: &ReceiverPath<'_>) -> bool {
    match stmt {
        MirStmt::Assign { target, .. } => place_rebinds(target, receiver),
        MirStmt::If {
            then_block,
            else_block,
            ..
        } => {
            block_rebinds(then_block, receiver)
                || else_block
                    .as_ref()
                    .is_some_and(|block| block_rebinds(block, receiver))
        }
        MirStmt::While { body, .. } | MirStmt::DoWhile { body, .. } => {
            block_rebinds(body, receiver)
        }
        MirStmt::ForOf { body, .. }
        | MirStmt::ForAwaitOf { body, .. }
        | MirStmt::ForIn { body, .. } => block_rebinds(body, receiver),
        MirStmt::Switch { cases, default, .. } => {
            cases.iter().any(|case| block_rebinds(&case.body, receiver))
                || default
                    .as_ref()
                    .is_some_and(|block| block_rebinds(block, receiver))
        }
        MirStmt::Try {
            body,
            catch,
            finally,
            ..
        } => {
            block_rebinds(body, receiver)
                || catch
                    .as_ref()
                    .is_some_and(|block| block_rebinds(block, receiver))
                || finally
                    .as_ref()
                    .is_some_and(|block| block_rebinds(block, receiver))
        }
        MirStmt::Let { .. }
        | MirStmt::LetInfer { .. }
        | MirStmt::Expr(_)
        | MirStmt::Return(_)
        | MirStmt::ReturnResultErr { .. }
        | MirStmt::Throw { .. }
        | MirStmt::Break
        | MirStmt::Continue
        | MirStmt::Runtime { .. } => false,
    }
}

impl ExprConverter {
    pub(super) fn snapshot_receiver_before_index(
        &mut self,
        receiver: MirExpr,
        owner: &HirExpr,
        checkpoint: usize,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        let rebinds = receiver_path(&receiver).is_some_and(|path| {
            out[checkpoint..]
                .iter()
                .any(|stmt| stmt_rebinds(stmt, &path))
        });
        if !rebinds {
            return receiver;
        }
        let temp = self.fresh_local();
        let declared = hir_expr_type_id(owner)
            .filter(|ty| !matches!(types.resolve(*ty), None | Some(Type::Error)))
            .or_else(|| {
                self.mir_expr_static_ty(&receiver, types)
                    .filter(|ty| !matches!(types.resolve(*ty), None | Some(Type::Error)))
            });
        match declared {
            Some(ty) => {
                self.push_temp_local(temp, ty);
                out.insert(
                    checkpoint,
                    MirStmt::Let {
                        local: temp,
                        ty,
                        init: Some(receiver),
                        mutable: false,
                    },
                );
            }
            None => {
                let unknown = types.intern(&Type::Error);
                self.push_temp_local(temp, unknown);
                out.insert(
                    checkpoint,
                    MirStmt::LetInfer {
                        local: temp,
                        init: receiver,
                    },
                );
            }
        }
        MirExpr::Local(temp)
    }
}
