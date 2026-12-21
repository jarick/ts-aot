use ts_aot_core::{Atom, FieldId, LocalId, Type, TypeTable};
use ts_aot_ir_hir::HirExpr;
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirPlaceBase, MirStmt};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::hir_expr_type_id;
use crate::hir_to_mir::converter::ExprConverter;

use super::rebind::RebindContext;

#[derive(PartialEq, Eq)]
enum RootKey<'a> {
    Global(&'a Atom),
    Local(LocalId),
}

struct ReceiverPath<'a> {
    root: RootKey<'a>,
    fields: Vec<FieldId>,
    index_depth: usize,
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
            index_depth: 0,
        }),
        MirExpr::Local(id) => Some(ReceiverPath {
            root: RootKey::Local(*id),
            fields: Vec::new(),
            index_depth: 0,
        }),
        MirExpr::Field { base, field, .. } => {
            let mut path = receiver_path(base)?;
            path.fields.push(*field);
            Some(path)
        }
        MirExpr::Index { base, .. } => {
            let mut path = receiver_path(base)?;
            path.index_depth += 1;
            Some(path)
        }
        MirExpr::OptionalChain { base, .. } => receiver_path(base),
        _ => None,
    }
}

fn place_base_path(base: &MirPlaceBase) -> Option<(RootKey<'_>, Vec<FieldId>, usize)> {
    match base {
        MirPlaceBase::Local(id) => Some((RootKey::Local(*id), Vec::new(), 0)),
        MirPlaceBase::Global(name) => Some((RootKey::Global(name), Vec::new(), 0)),
        MirPlaceBase::Field { base, field, .. } => {
            let (root, mut fields, depth) = place_base_path(base)?;
            fields.push(*field);
            Some((root, fields, depth))
        }
        MirPlaceBase::Index { .. } | MirPlaceBase::Chain { .. } => None,
    }
}

fn expr_base_path(expr: &MirExpr) -> Option<(RootKey<'_>, Vec<FieldId>, usize)> {
    match expr {
        MirExpr::Global(name) => Some((RootKey::Global(name), Vec::new(), 0)),
        MirExpr::Local(id) => Some((RootKey::Local(*id), Vec::new(), 0)),
        MirExpr::Field { base, field, .. } => {
            let (root, mut fields, depth) = expr_base_path(base)?;
            fields.push(*field);
            Some((root, fields, depth))
        }
        MirExpr::Index { base, .. } => {
            let (root, fields, depth) = expr_base_path(base)?;
            Some((root, fields, depth + 1))
        }
        MirExpr::OptionalChain { base, .. } => expr_base_path(base),
        _ => None,
    }
}

fn place_rebinds(place: &MirPlace, receiver: &ReceiverPath<'_>) -> bool {
    let (root, fields, depth) = match place {
        MirPlace::Local { id } => (RootKey::Local(*id), Vec::new(), 0),
        MirPlace::Global(name) => (RootKey::Global(name), Vec::new(), 0),
        MirPlace::Field { base, field, .. } => {
            let Some((root, mut fields, depth)) = place_base_path(base) else {
                return false;
            };
            fields.push(*field);
            (root, fields, depth)
        }
        MirPlace::Index { base, .. } => {
            let Some((root, fields, depth)) = expr_base_path(base) else {
                return false;
            };
            (root, fields, depth + 1)
        }
    };
    root_keys_match(&root, &receiver.root)
        && receiver.fields.starts_with(&fields)
        && depth <= receiver.index_depth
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
    fn index_key_may_reassign_receiver(
        &self,
        owner: &HirExpr,
        index: &HirExpr,
        types: &TypeTable,
    ) -> bool {
        let (program, name_to_function, function_globals) = self.rebind_sources();
        let rebind_ctx = RebindContext {
            program: &program,
            name_to_function: &name_to_function,
            function_globals: &function_globals,
            types,
            self_param: self.self_param,
        };
        self.rebind_facts
            .index_read_may_reassign(owner, index, &rebind_ctx)
    }

    fn index_key_may_lose_element_writes(
        &self,
        owner: &HirExpr,
        index: &HirExpr,
        types: &TypeTable,
    ) -> bool {
        let (program, name_to_function, function_globals) = self.rebind_sources();
        let rebind_ctx = RebindContext {
            program: &program,
            name_to_function: &name_to_function,
            function_globals: &function_globals,
            types,
            self_param: self.self_param,
        };
        self.rebind_facts
            .index_read_may_lose_element_writes(owner, index, &rebind_ctx)
    }

    fn is_simple_index(expr: &MirExpr) -> bool {
        matches!(
            expr,
            MirExpr::Int { .. }
                | MirExpr::Float { .. }
                | MirExpr::Bool(_)
                | MirExpr::Local(_)
                | MirExpr::Global(_)
        )
    }

    pub(super) fn materialize_index_if_needed(
        &mut self,
        index: MirExpr,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        if Self::is_simple_index(&index) {
            return index;
        }
        let temp = self.fresh_local();
        let declared = self
            .mir_expr_static_ty(&index, types)
            .filter(|ty| !matches!(types.resolve(*ty), None | Some(Type::Error)));
        match declared {
            Some(ty) => {
                self.push_temp_local(temp, ty);
                out.push(MirStmt::Let {
                    local: temp,
                    ty,
                    init: Some(index),
                    mutable: false,
                });
            }
            None => {
                let unknown = types.intern(&Type::Error);
                self.push_temp_local(temp, unknown);
                out.push(MirStmt::LetInfer {
                    local: temp,
                    init: index,
                });
            }
        }
        MirExpr::Local(temp)
    }

    pub(super) fn push_snapshot_read_guard(
        &mut self,
        snapshot: &MirExpr,
        index: &MirExpr,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) {
        let len_ty = types.intern(&Type::F64);
        let bool_ty = types.intern(&Type::Bool);
        let string_ty = types.intern(&Type::String);
        let len = self.fresh_local();
        self.push_temp_local(len, len_ty);
        out.push(MirStmt::Runtime {
            op: ts_aot_ir_mir::RuntimeOp::ArrayLen,
            args: vec![snapshot.clone()],
            dest: Some(len),
            ty: len_ty,
            target_ty: None,
        });
        let index_f64 = MirExpr::Cast {
            expr: Box::new(index.clone()),
            ty: len_ty,
        };
        let cond = MirExpr::Binary {
            op: ts_aot_ir_mir::BinaryOp::Ge,
            left: Box::new(index_f64),
            right: Box::new(MirExpr::Local(len)),
            ty: bool_ty,
        };
        let message = MirExpr::String {
            id: Atom::from(
                "RangeError: the array this read takes its receiver from was appended to by the \
                 index expression and then reassigned, so the receiver snapshot the read uses \
                 cannot hold the appended elements; read the elements into a local before the \
                 index expression runs",
            ),
            ty: string_ty,
        };
        out.push(MirStmt::If {
            cond,
            then_block: MirBlock {
                stmts: vec![MirStmt::Throw {
                    error: message,
                    error_ty: string_ty,
                }],
            },
            else_block: None,
        });
    }

    pub(super) fn snapshot_receiver_before_index(
        &mut self,
        receiver: MirExpr,
        owner: &HirExpr,
        index: &HirExpr,
        checkpoint: usize,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirExpr, bool, bool) {
        let receiver_is_global = matches!(receiver, MirExpr::Global(_));
        let is_place = receiver_path(&receiver).is_some();
        let rebinds = match receiver_path(&receiver) {
            Some(path) => {
                self.index_key_may_reassign_receiver(owner, index, types)
                    || out[checkpoint..]
                        .iter()
                        .any(|stmt| stmt_rebinds(stmt, &path))
            }
            None => !out[checkpoint..].is_empty(),
        };
        if !rebinds {
            return (receiver, is_place, false);
        }
        if is_place && self.index_key_may_lose_element_writes(owner, index, types) {
            ctx.error(
                "E0427",
                "an expression in this index may reassign the array the receiver denotes and also \
                 write that array's elements in place: JavaScript reads the receiver before it \
                 evaluates the index, so the read must observe the elements written into the array \
                 the receiver denoted, but this AOT target represents an array as a value and a \
                 reassignment replaces that value, so the mutated array has no sound emission. \
                 Read the element into a local before the expression runs, or bind the receiver \
                 into a local that the expression cannot reassign"
                    .to_owned(),
                owner.span(),
            );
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
        (MirExpr::Local(temp), false, !receiver_is_global)
    }
}
