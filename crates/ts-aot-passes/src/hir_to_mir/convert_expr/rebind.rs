use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use ts_aot_core::{Atom, FunctionId, LocalId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirCallee, HirClass, HirDecl, HirExpr, HirFunction, HirProgram, HirStmt, Visitor,
    qualified_name, walk_expr,
};

use super::util::hir_expr_type_id;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Binding {
    Local(LocalId),
    Global(Atom),
    Field(FieldPlace),
    Unknown,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FieldPlace {
    root: FieldRoot,
    path: Vec<Atom>,
}

#[derive(Clone, PartialEq, Eq)]
enum FieldRoot {
    SelfParam,
    Local(LocalId),
    Global(Atom),
}

#[derive(Clone)]
enum ReceiverObject {
    Known(FieldPlace),
    Fresh,
    Unknown,
    Absent,
}

#[derive(Clone, PartialEq, Eq)]
enum AliasInit {
    Local(LocalId),
    Global(Atom),
    Field(Box<AliasInit>, Atom),
    Unknown,
}

enum Callee {
    Builtin,
    Closure(LocalId),
    Function(FunctionId),
    Opaque,
}

#[derive(Clone, Default)]
struct ClosureFacts {
    captures: HashSet<LocalId>,
    assigns_locals: HashSet<LocalId>,
    assigns_globals: HashSet<Atom>,
    assigns_fields: bool,
    element_writes: HashSet<(PathRoot, Vec<Atom>, usize)>,
    elements_opaque: bool,
    field_opaque: bool,
    calls: Vec<LocalId>,
    calls_functions: Vec<FunctionId>,
    opaque_call: bool,
}

impl ClosureFacts {
    fn join(&mut self, other: &Self) -> bool {
        let captures = self.captures.len();
        let locals = self.assigns_locals.len();
        let globals = self.assigns_globals.len();
        let calls = self.calls.len();
        let functions = self.calls_functions.len();
        let writes = self.element_writes.len();
        let flags = (
            self.assigns_fields,
            self.elements_opaque,
            self.field_opaque,
            self.opaque_call,
        );
        self.captures.extend(other.captures.iter().copied());
        self.assigns_locals
            .extend(other.assigns_locals.iter().copied());
        self.assigns_globals
            .extend(other.assigns_globals.iter().cloned());
        for id in &other.calls {
            if !self.calls.contains(id) {
                self.calls.push(*id);
            }
        }
        for id in &other.calls_functions {
            if !self.calls_functions.contains(id) {
                self.calls_functions.push(*id);
            }
        }
        self.assigns_fields |= other.assigns_fields;
        self.element_writes
            .extend(other.element_writes.iter().cloned());
        self.elements_opaque |= other.elements_opaque;
        self.field_opaque |= other.field_opaque;
        self.opaque_call |= other.opaque_call;
        captures != self.captures.len()
            || locals != self.assigns_locals.len()
            || globals != self.assigns_globals.len()
            || calls != self.calls.len()
            || functions != self.calls_functions.len()
            || writes != self.element_writes.len()
            || flags
                != (
                    self.assigns_fields,
                    self.elements_opaque,
                    self.field_opaque,
                    self.opaque_call,
                )
    }

    fn may_reassign(&self, binding: &Binding) -> bool {
        match binding {
            Binding::Local(id) => {
                self.captures.contains(id) && (self.assigns_locals.contains(id) || self.opaque_call)
            }
            Binding::Global(name) => self.assigns_globals.contains(name) || self.opaque_call,
            Binding::Field(place) => {
                self.assigns_fields
                    || self.field_opaque
                    || self.opaque_call
                    || match &place.root {
                        FieldRoot::Local(id) => self.assigns_locals.contains(id),
                        FieldRoot::Global(name) => self.assigns_globals.contains(name),
                        FieldRoot::SelfParam => false,
                    }
            }
            Binding::Unknown => {
                !self.assigns_locals.is_empty()
                    || !self.assigns_globals.is_empty()
                    || self.assigns_fields
                    || !self.element_writes.is_empty()
                    || self.elements_opaque
                    || self.field_opaque
                    || self.opaque_call
            }
        }
    }
}

pub(crate) struct RebindContext<'a> {
    pub(crate) program: &'a HirProgram,
    pub(crate) name_to_function: &'a HashMap<Atom, FunctionId>,
    pub(crate) function_globals: &'a HashMap<FunctionId, GlobalWriteSummary>,
    pub(crate) types: &'a TypeTable,
    pub(crate) self_param: Option<LocalId>,
}

impl<'a> Clone for RebindContext<'a> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a> Copy for RebindContext<'a> {}

#[derive(Default)]
pub(crate) struct RebindFacts {
    closures: HashMap<LocalId, ClosureFacts>,
    aliases: HashMap<LocalId, AliasInit>,
    distinct_locals: HashSet<LocalId>,
    construction_stack: RefCell<Vec<TypeId>>,
    summary_stack: RefCell<Vec<TypeId>>,
}

impl RebindFacts {
    pub(crate) fn build(body: &[HirStmt], ctx: &RebindContext<'_>) -> Self {
        let mut closures: HashMap<LocalId, ClosureFacts> = HashMap::new();
        loop {
            let mut changed = false;
            collect_bindings(body, &mut closures, ctx, &mut changed);
            if !changed {
                break;
            }
        }
        let mut aliases: HashMap<LocalId, AliasInit> = HashMap::new();
        let mut fresh: HashSet<LocalId> = HashSet::new();
        let mut assigned: HashSet<LocalId> = HashSet::new();
        collect_aliases(body, &mut aliases, &mut fresh, &mut assigned);
        for closure in closures.values() {
            assigned.extend(closure.assigns_locals.iter().copied());
        }
        fresh.retain(|id| !assigned.contains(id));
        Self {
            closures,
            aliases,
            distinct_locals: fresh,
            ..Self::default()
        }
    }

    fn roots_may_alias(&self, left: &FieldRoot, right: &FieldRoot) -> bool {
        if left == right {
            return true;
        }
        if let FieldRoot::Local(id) = left
            && self.distinct_locals.contains(id)
        {
            return false;
        }
        if let FieldRoot::Local(id) = right
            && self.distinct_locals.contains(id)
        {
            return false;
        }
        true
    }

    pub(crate) fn index_write_may_reassign(
        &self,
        owner: &HirExpr,
        index: &HirExpr,
        value: Option<&HirExpr>,
        ctx: &RebindContext<'_>,
    ) -> bool {
        let Some(binding) = self.owner_binding(owner, ctx) else {
            return false;
        };
        if self.expr_may_reassign(index, &binding, ctx, &mut HashSet::new(), false) {
            return true;
        }
        if self.expr_may_reassign(index, &binding, ctx, &mut HashSet::new(), true) {
            return false;
        }
        let Some(value) = value else {
            return false;
        };
        self.expr_may_reassign(value, &binding, ctx, &mut HashSet::new(), true)
    }

    pub(crate) fn index_read_may_reassign(
        &self,
        owner: &HirExpr,
        index: &HirExpr,
        ctx: &RebindContext<'_>,
    ) -> bool {
        let Some(binding) = self.owner_binding(owner, ctx) else {
            return false;
        };
        if self.expr_may_reassign(index, &binding, ctx, &mut HashSet::new(), true) {
            return true;
        }
        self.index_key_replaces_receiver_element(owner, index, ctx)
    }

    fn index_key_replaces_receiver_element(
        &self,
        owner: &HirExpr,
        index: &HirExpr,
        ctx: &RebindContext<'_>,
    ) -> bool {
        let Some(receiver) = owned_path(owner) else {
            return false;
        };
        let mut scan = ElementMutationScan {
            facts: self,
            ctx,
            receiver: receiver.normalized(ctx.self_param),
            seen: HashSet::new(),
            found: false,
            rebound: false,
        };
        scan.visit_expr(index);
        scan.rebound
    }

    pub(crate) fn index_read_may_lose_element_writes(
        &self,
        owner: &HirExpr,
        index: &HirExpr,
        ctx: &RebindContext<'_>,
    ) -> bool {
        let Some(receiver) = owned_path(owner) else {
            return false;
        };
        let mut scan = ElementMutationScan {
            facts: self,
            ctx,
            receiver: receiver.normalized(ctx.self_param),
            seen: HashSet::new(),
            found: false,
            rebound: false,
        };
        scan.visit_expr(index);
        scan.found
    }

    pub(crate) fn write_may_reassign_receiver(
        &self,
        owner: &HirExpr,
        value: &HirExpr,
        ctx: &RebindContext<'_>,
    ) -> bool {
        let Some(binding) = self.owner_binding(owner, ctx) else {
            return false;
        };
        self.expr_may_reassign(value, &binding, ctx, &mut HashSet::new(), true)
    }

    fn expr_may_reassign(
        &self,
        expr: &HirExpr,
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
        assignment_targets_rebind: bool,
    ) -> bool {
        match expr {
            HirExpr::Call { callee, args, .. } => {
                self.callee_may_reassign(callee, binding, ctx, seen)
                    || args.iter().any(|arg| {
                        self.expr_may_reassign(arg, binding, ctx, seen, assignment_targets_rebind)
                    })
            }
            HirExpr::New {
                callee, args, ty, ..
            } => {
                self.construction_may_reassign(*ty, binding, ctx, seen, assignment_targets_rebind)
                    || self.expr_may_reassign(callee, binding, ctx, seen, assignment_targets_rebind)
                    || args.iter().any(|arg| {
                        self.expr_may_reassign(arg, binding, ctx, seen, assignment_targets_rebind)
                    })
            }
            HirExpr::DefaultConstruct { ty, .. } => {
                self.construction_may_reassign(*ty, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Closure { captures, body, .. } => {
                let facts = closure_facts(captures, body, ctx);
                facts.may_reassign(binding)
                    || self.stmts_may_reassign(body, binding, ctx, seen, assignment_targets_rebind)
                    || facts.calls_functions.iter().any(|id| {
                        function_may_reassign(*id, binding, &ReceiverObject::Unknown, self, ctx)
                    })
            }
            HirExpr::Assignment { target, value, .. } => {
                (assignment_targets_rebind
                    && ((!is_self_assignment(target, value)
                        && self.target_rebinds(target, binding, ctx))
                        || self.expr_may_reassign(
                            target,
                            binding,
                            ctx,
                            seen,
                            assignment_targets_rebind,
                        )))
                    || self.expr_may_reassign(value, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::CompoundUpdate { target, rhs, .. } => {
                (assignment_targets_rebind
                    && (self.target_rebinds(target, binding, ctx)
                        || self.expr_may_reassign(
                            target,
                            binding,
                            ctx,
                            seen,
                            assignment_targets_rebind,
                        )))
                    || self.expr_may_reassign(rhs, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Field {
                owner, field_name, ..
            } => {
                self.getter_may_reassign(owner, field_name, binding, ctx)
                    || self.expr_may_reassign(owner, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Unary { expr: owner, .. }
            | HirExpr::TypeAssertion { expr: owner, .. }
            | HirExpr::OptionalChain { base: owner, .. }
            | HirExpr::Import { source: owner, .. } => {
                self.expr_may_reassign(owner, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Index { owner, index, .. } => {
                self.expr_may_reassign(owner, binding, ctx, seen, assignment_targets_rebind)
                    || self.expr_may_reassign(index, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Binary { lhs, rhs, .. } => {
                self.expr_may_reassign(lhs, binding, ctx, seen, assignment_targets_rebind)
                    || self.expr_may_reassign(rhs, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.expr_may_reassign(cond, binding, ctx, seen, assignment_targets_rebind)
                    || self.expr_may_reassign(
                        then_branch,
                        binding,
                        ctx,
                        seen,
                        assignment_targets_rebind,
                    )
                    || self.expr_may_reassign(
                        else_branch,
                        binding,
                        ctx,
                        seen,
                        assignment_targets_rebind,
                    )
            }
            HirExpr::ArrayLiteral { elements, .. }
            | HirExpr::Sequence {
                exprs: elements, ..
            } => elements.iter().any(|element| {
                self.expr_may_reassign(element, binding, ctx, seen, assignment_targets_rebind)
            }),
            HirExpr::Template { expressions, .. } => expressions.iter().any(|expression| {
                self.expr_may_reassign(expression, binding, ctx, seen, assignment_targets_rebind)
            }),
            HirExpr::Await { expr, .. } => {
                self.expr_may_reassign(expr, binding, ctx, seen, assignment_targets_rebind)
            }
            HirExpr::Yield { expr, .. } => expr.as_deref().is_some_and(|value| {
                self.expr_may_reassign(value, binding, ctx, seen, assignment_targets_rebind)
            }),
            HirExpr::StructLiteral { fields, .. } => fields.iter().any(|(_, value)| {
                self.expr_may_reassign(value, binding, ctx, seen, assignment_targets_rebind)
            }),
            HirExpr::ObjectLiteral { fields, .. } => fields.iter().any(|field| {
                self.expr_may_reassign(field.value(), binding, ctx, seen, assignment_targets_rebind)
            }),
            HirExpr::Unit(_)
            | HirExpr::Bool(_, _)
            | HirExpr::Int(_, _)
            | HirExpr::Float(_, _)
            | HirExpr::String(_, _)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Local { .. }
            | HirExpr::Global { .. }
            | HirExpr::RegExp { .. }
            | HirExpr::BigInt { .. } => false,
        }
    }

    fn construction_may_reassign(
        &self,
        ty: TypeId,
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
        assignment_targets_rebind: bool,
    ) -> bool {
        let Some((class, _)) =
            find_class_by_type(&ctx.program.declarations, &mut Vec::new(), ctx.types, ty)
        else {
            return false;
        };
        let key = normalized_ty(class.ty, ctx.types);
        if self.construction_stack.borrow().contains(&key) {
            return true;
        }
        self.construction_stack.borrow_mut().push(key);
        let result =
            self.construction_may_reassign_inner(ty, binding, ctx, seen, assignment_targets_rebind);
        self.construction_stack.borrow_mut().pop();
        result
    }

    fn construction_may_reassign_inner(
        &self,
        ty: TypeId,
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
        assignment_targets_rebind: bool,
    ) -> bool {
        let Some((class, path)) =
            find_class_by_type(&ctx.program.declarations, &mut Vec::new(), ctx.types, ty)
        else {
            return false;
        };
        let mut current = (class, path);
        for _ in 0..32 {
            let (class, path) = &current;
            if let Some(constructor) = class
                .methods
                .iter()
                .find(|method| method.name.as_str() == "constructor")
            {
                match ctx
                    .name_to_function
                    .get(&member_key(class, path, constructor.name.as_str()))
                {
                    Some(id) => {
                        if function_may_reassign(*id, binding, &ReceiverObject::Fresh, self, ctx) {
                            return true;
                        }
                    }
                    None => return true,
                }
            }
            for key in [Some(class.ty), class.pre_pass_ty] {
                let Some(inits) = key.and_then(|key| ctx.program.class_field_inits.get(&key))
                else {
                    continue;
                };
                for (_, init) in inits {
                    if self.expr_may_reassign(init, binding, ctx, seen, assignment_targets_rebind) {
                        return true;
                    }
                }
            }
            let Some(parent_name) = class.extends.as_ref() else {
                return false;
            };
            let Some(parent) =
                find_class_by_name(&ctx.program.declarations, &mut Vec::new(), parent_name)
            else {
                return false;
            };
            current = parent;
        }
        true
    }

    fn getter_may_reassign(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        binding: &Binding,
        ctx: &RebindContext<'_>,
    ) -> bool {
        let Some(id) = getter_function_id(owner, field_name, ctx) else {
            return false;
        };
        let receiver = self.receiver_object(owner, ctx);
        function_may_reassign(id, binding, &receiver, self, ctx)
    }

    fn stmts_may_reassign(
        &self,
        stmts: &[HirStmt],
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
        assignment_targets_rebind: bool,
    ) -> bool {
        stmts
            .iter()
            .any(|stmt| self.stmt_may_reassign(stmt, binding, ctx, seen, assignment_targets_rebind))
    }

    fn stmt_may_reassign(
        &self,
        stmt: &HirStmt,
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
        assignment_targets_rebind: bool,
    ) -> bool {
        match stmt {
            HirStmt::Block(stmts) => {
                self.stmts_may_reassign(stmts, binding, ctx, seen, assignment_targets_rebind)
            }
            HirStmt::Let { init, .. } => init.as_ref().is_some_and(|value| {
                self.expr_may_reassign(value, binding, ctx, seen, assignment_targets_rebind)
            }),
            HirStmt::Expr { expr } => {
                self.expr_may_reassign(expr, binding, ctx, seen, assignment_targets_rebind)
            }
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                self.expr_may_reassign(cond, binding, ctx, seen, assignment_targets_rebind)
                    || self.stmt_may_reassign(then, binding, ctx, seen, assignment_targets_rebind)
                    || otherwise.as_deref().is_some_and(|other| {
                        self.stmt_may_reassign(other, binding, ctx, seen, assignment_targets_rebind)
                    })
            }
            HirStmt::While { cond, body } | HirStmt::DoWhile { body, cond } => {
                self.expr_may_reassign(cond, binding, ctx, seen, assignment_targets_rebind)
                    || self.stmt_may_reassign(body, binding, ctx, seen, assignment_targets_rebind)
            }
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                self.expr_may_reassign(iter, binding, ctx, seen, assignment_targets_rebind)
                    || self.stmt_may_reassign(body, binding, ctx, seen, assignment_targets_rebind)
            }
            HirStmt::Switch { disc, cases } => {
                self.expr_may_reassign(disc, binding, ctx, seen, assignment_targets_rebind)
                    || cases.iter().any(|case| {
                        case.test.as_ref().is_some_and(|test| {
                            self.expr_may_reassign(
                                test,
                                binding,
                                ctx,
                                seen,
                                assignment_targets_rebind,
                            )
                        }) || self.stmts_may_reassign(
                            &case.body,
                            binding,
                            ctx,
                            seen,
                            assignment_targets_rebind,
                        )
                    })
            }
            HirStmt::Return { value } => value.as_ref().is_some_and(|value| {
                self.expr_may_reassign(value, binding, ctx, seen, assignment_targets_rebind)
            }),
            HirStmt::Throw { expr } => {
                self.expr_may_reassign(expr, binding, ctx, seen, assignment_targets_rebind)
            }
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.stmt_may_reassign(body, binding, ctx, seen, assignment_targets_rebind)
                    || catch.as_ref().is_some_and(|clause| {
                        self.stmt_may_reassign(
                            &clause.body,
                            binding,
                            ctx,
                            seen,
                            assignment_targets_rebind,
                        )
                    })
                    || finally.as_deref().is_some_and(|block| {
                        self.stmt_may_reassign(block, binding, ctx, seen, assignment_targets_rebind)
                    })
            }
            HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => false,
        }
    }

    fn callee_may_reassign(
        &self,
        callee: &HirCallee,
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
    ) -> bool {
        match classify_callee(callee, ctx) {
            Callee::Builtin => false,
            Callee::Closure(id) => self.closure_may_reassign(id, binding, ctx, seen),
            Callee::Function(id) => {
                let receiver = self.callee_receiver_object(callee, ctx);
                function_may_reassign(id, binding, &receiver, self, ctx)
            }
            Callee::Opaque => true,
        }
    }

    fn callee_receiver_object(
        &self,
        callee: &HirCallee,
        ctx: &RebindContext<'_>,
    ) -> ReceiverObject {
        let HirCallee::Indirect(inner) = callee else {
            return ReceiverObject::Absent;
        };
        let HirExpr::Field { owner, .. } = inner.as_ref() else {
            return ReceiverObject::Absent;
        };
        self.receiver_object(owner, ctx)
    }

    fn receiver_object(&self, owner: &HirExpr, ctx: &RebindContext<'_>) -> ReceiverObject {
        match self.expr_place(owner, ctx) {
            Some(place) => ReceiverObject::Known(place),
            None => ReceiverObject::Unknown,
        }
    }

    fn closure_may_reassign(
        &self,
        id: LocalId,
        binding: &Binding,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
    ) -> bool {
        if !seen.insert(id) {
            return false;
        }
        let Some(facts) = self.closures.get(&id) else {
            return true;
        };
        if facts.may_reassign(binding) {
            return true;
        }
        if facts.calls_functions.iter().any(|callee| {
            function_may_reassign(*callee, binding, &ReceiverObject::Unknown, self, ctx)
        }) {
            return true;
        }
        let calls = facts.calls.clone();
        calls
            .iter()
            .any(|callee| self.closure_may_reassign(*callee, binding, ctx, seen))
    }

    fn closure_may_mutate_elements(
        &self,
        id: LocalId,
        receiver: &OwnedPath,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
    ) -> bool {
        if !seen.insert(id) {
            return false;
        }
        let Some(facts) = self.closures.get(&id) else {
            return true;
        };
        if facts.elements_opaque || facts.opaque_call {
            return true;
        }
        for (root, fields, depth) in &facts.element_writes {
            let write = match root {
                PathRoot::SelfParam => {
                    let mut write = receiver.clone();
                    write.fields.extend(fields.iter().cloned());
                    write
                }
                PathRoot::Global(name) if receiver.root == PathRoot::Global(name.clone()) => {
                    OwnedPath {
                        root: PathRoot::Global(name.clone()),
                        fields: fields.clone(),
                        depth: *depth,
                    }
                }
                PathRoot::Local(write) if receiver.root == PathRoot::Local(*write) => OwnedPath {
                    root: PathRoot::Local(*write),
                    fields: fields.clone(),
                    depth: *depth,
                },
                PathRoot::Local(_) | PathRoot::Global(_) => continue,
            };
            if path_denotes_part_of(receiver, &write) {
                return true;
            }
        }
        if facts.calls_functions.iter().any(|callee| {
            ctx.function_globals.get(callee).is_none_or(|summary| {
                summary.opaque
                    || summary.elements_opaque
                    || summary.elements.iter().any(|(root, fields, depth)| {
                        record_touches_receiver(receiver, root, fields, *depth)
                    })
            })
        }) {
            return true;
        }
        let calls = facts.calls.clone();
        calls
            .iter()
            .any(|callee| self.closure_may_mutate_elements(*callee, receiver, ctx, seen))
    }

    fn owner_binding(&self, owner: &HirExpr, ctx: &RebindContext<'_>) -> Option<Binding> {
        match owner {
            HirExpr::Local { id, .. } => Some(Binding::Local(*id)),
            HirExpr::Global { name, .. } => Some(Binding::Global(name.clone())),
            HirExpr::Field {
                owner, field_name, ..
            } => match self.expr_place(owner, ctx) {
                Some(mut place) => {
                    place.path.push(field_name.clone());
                    Some(Binding::Field(place))
                }
                None => self.owner_binding(owner, ctx).map(|_| Binding::Unknown),
            },
            HirExpr::Index { owner, .. } => self.owner_binding(owner, ctx),
            HirExpr::TypeAssertion { expr, .. } => self.owner_binding(expr, ctx),
            HirExpr::OptionalChain { .. } => None,
            _ => None,
        }
    }

    fn expr_place(&self, expr: &HirExpr, ctx: &RebindContext<'_>) -> Option<FieldPlace> {
        match expr {
            HirExpr::Local { id, .. } => self.local_place(*id, ctx, &mut HashSet::new()),
            HirExpr::Global { name, .. } => Some(FieldPlace {
                root: FieldRoot::Global(name.clone()),
                path: Vec::new(),
            }),
            HirExpr::Field {
                owner, field_name, ..
            } => {
                let mut place = self.expr_place(owner, ctx)?;
                place.path.push(field_name.clone());
                Some(place)
            }
            HirExpr::TypeAssertion { expr, .. } => self.expr_place(expr, ctx),
            _ => None,
        }
    }

    fn local_place(
        &self,
        id: LocalId,
        ctx: &RebindContext<'_>,
        seen: &mut HashSet<LocalId>,
    ) -> Option<FieldPlace> {
        if ctx.self_param == Some(id) {
            return Some(FieldPlace {
                root: FieldRoot::SelfParam,
                path: Vec::new(),
            });
        }
        if !seen.insert(id) {
            return None;
        }
        match self.aliases.get(&id) {
            Some(init) => alias_place(init, self, ctx, seen),
            None => Some(FieldPlace {
                root: FieldRoot::Local(id),
                path: Vec::new(),
            }),
        }
    }

    fn target_rebinds(&self, target: &HirExpr, binding: &Binding, ctx: &RebindContext<'_>) -> bool {
        match target {
            HirExpr::Local { id, .. } => *binding == Binding::Local(*id),
            HirExpr::Global { name, .. } => *binding == Binding::Global(name.clone()),
            HirExpr::TypeAssertion { expr, .. } => self.target_rebinds(expr, binding, ctx),
            HirExpr::Field { .. } => match binding {
                Binding::Field(place) => self
                    .expr_place(target, ctx)
                    .is_some_and(|target_place| target_place == *place),
                _ => false,
            },
            _ => false,
        }
    }
}

fn alias_place(
    init: &AliasInit,
    facts: &RebindFacts,
    ctx: &RebindContext<'_>,
    seen: &mut HashSet<LocalId>,
) -> Option<FieldPlace> {
    match init {
        AliasInit::Local(id) => facts.local_place(*id, ctx, seen),
        AliasInit::Global(name) => Some(FieldPlace {
            root: FieldRoot::Global(name.clone()),
            path: Vec::new(),
        }),
        AliasInit::Field(owner, field_name) => {
            let mut place = alias_place(owner, facts, ctx, seen)?;
            place.path.push(field_name.clone());
            Some(place)
        }
        AliasInit::Unknown => None,
    }
}

fn normalized_ty(ty: TypeId, types: &TypeTable) -> TypeId {
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => *inner,
        _ => ty,
    }
}

fn type_matches(types: &TypeTable, candidate: TypeId, ty: TypeId) -> bool {
    if candidate == ty {
        return true;
    }
    match (types.resolve(candidate), types.resolve(ty)) {
        (Some(Type::Struct { id: left }), Some(Type::Struct { id: right })) => left == right,
        _ => false,
    }
}

fn class_type_matches(class: &HirClass, types: &TypeTable, ty: TypeId) -> bool {
    type_matches(types, normalized_ty(class.ty, types), ty)
        || class
            .pre_pass_ty
            .is_some_and(|pre| type_matches(types, normalized_ty(pre, types), ty))
}

pub(crate) fn find_class_by_type<'a>(
    decls: &'a [HirDecl],
    path: &mut Vec<String>,
    types: &TypeTable,
    ty: TypeId,
) -> Option<(&'a HirClass, Vec<String>)> {
    let ty = normalized_ty(ty, types);
    for decl in decls {
        match decl {
            HirDecl::Class(class) => {
                if class_type_matches(class, types, ty) {
                    return Some((class, path.clone()));
                }
            }
            HirDecl::Namespace { name, members } => {
                path.push(name.as_str().to_owned());
                let found = find_class_by_type(members, path, types, ty);
                path.pop();
                if found.is_some() {
                    return found;
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn find_class_by_name<'a>(
    decls: &'a [HirDecl],
    path: &mut Vec<String>,
    name: &Atom,
) -> Option<(&'a HirClass, Vec<String>)> {
    if let Some(found) = find_class_by_qualified_name(decls, path, name) {
        return Some(found);
    }
    find_class_by_leaf_name(decls, path, name)
}

fn find_class_by_qualified_name<'a>(
    decls: &'a [HirDecl],
    path: &mut Vec<String>,
    name: &Atom,
) -> Option<(&'a HirClass, Vec<String>)> {
    for decl in decls {
        match decl {
            HirDecl::Class(class) => {
                if qualified_name(path, class.name.as_str()) == *name {
                    return Some((class, path.clone()));
                }
            }
            HirDecl::Namespace {
                name: namespace,
                members,
            } => {
                path.push(namespace.as_str().to_owned());
                let found = find_class_by_qualified_name(members, path, name);
                path.pop();
                if found.is_some() {
                    return found;
                }
            }
            _ => {}
        }
    }
    None
}

fn find_class_by_leaf_name<'a>(
    decls: &'a [HirDecl],
    path: &mut Vec<String>,
    name: &Atom,
) -> Option<(&'a HirClass, Vec<String>)> {
    for decl in decls {
        match decl {
            HirDecl::Class(class) => {
                if class.name == *name {
                    return Some((class, path.clone()));
                }
            }
            HirDecl::Namespace {
                name: namespace,
                members,
            } => {
                path.push(namespace.as_str().to_owned());
                let found = find_class_by_leaf_name(members, path, name);
                path.pop();
                if found.is_some() {
                    return found;
                }
            }
            _ => {}
        }
    }
    None
}

fn member_key(class: &HirClass, path: &[String], member: &str) -> Atom {
    let key = qualified_name(path, class.name.as_str());
    let mut text = String::with_capacity(key.as_str().len() + member.len() + 2);
    text.push_str(key.as_str());
    text.push_str("::");
    text.push_str(member);
    Atom::from(text)
}

fn class_for_owner<'a>(
    owner: &HirExpr,
    ctx: &RebindContext<'a>,
) -> Option<(&'a HirClass, Vec<String>)> {
    if let HirExpr::Global { name, .. } = owner
        && let Some(found) = find_class_by_name(&ctx.program.declarations, &mut Vec::new(), name)
    {
        return Some(found);
    }
    find_class_by_type(
        &ctx.program.declarations,
        &mut Vec::new(),
        ctx.types,
        owner.ty(),
    )
}

fn method_function_id(
    owner: &HirExpr,
    member: &str,
    ctx: &RebindContext<'_>,
) -> Option<FunctionId> {
    let (class, path) = class_for_owner(owner, ctx)?;
    ctx.name_to_function
        .get(&member_key(class, &path, member))
        .copied()
}

fn find_callable_function<'a>(
    decls: &'a [HirDecl],
    qualified: &Atom,
    path: &[String],
) -> Option<&'a HirFunction> {
    for decl in decls {
        match decl {
            HirDecl::Function(function) => {
                if qualified_name(path, function.name.as_str()) == *qualified {
                    return Some(function);
                }
            }
            HirDecl::Class(class) => {
                for method in &class.methods {
                    if member_key(class, path, method.name.as_str()) == *qualified {
                        return Some(method);
                    }
                }
            }
            HirDecl::Namespace { name, members } => {
                let mut child = path.to_vec();
                child.push(name.as_str().to_owned());
                if let Some(found) = find_callable_function(members, qualified, &child) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn self_param_of(function: &HirFunction) -> Option<LocalId> {
    function
        .params
        .iter()
        .find(|param| param.name.as_str() == "this")
        .map(|param| param.id)
}

#[derive(Default, Clone)]
pub(crate) struct GlobalWriteSummary {
    globals: HashSet<Atom>,
    fields: HashSet<Vec<Atom>>,
    field_opaque: bool,
    opaque: bool,
    elements: HashSet<(PathRoot, Vec<Atom>, usize)>,
    elements_opaque: bool,
}

const SUMMARY_PATH_DEPTH_LIMIT: usize = 3;

#[derive(Default)]
struct DirectSummary {
    globals: HashSet<Atom>,
    fields: HashSet<Vec<Atom>>,
    field_opaque: bool,
    opaque: bool,
    elements: HashSet<(PathRoot, Vec<Atom>, usize)>,
    elements_opaque: bool,
    calls: Vec<(FunctionId, ReceiverObject)>,
}

pub(crate) fn global_write_summaries(
    ctx: &RebindContext<'_>,
) -> HashMap<FunctionId, GlobalWriteSummary> {
    let mut direct: HashMap<FunctionId, DirectSummary> = HashMap::new();
    for (name, id) in ctx.name_to_function {
        let Some(function) = find_callable_function(&ctx.program.declarations, name, &[]) else {
            continue;
        };
        let call_ctx = RebindContext {
            self_param: self_param_of(function),
            ..*ctx
        };
        let mut summary = DirectSummary::default();
        summary_body(&function.body, &mut summary, &call_ctx);
        direct.insert(*id, summary);
    }
    let mut summaries: HashMap<FunctionId, GlobalWriteSummary> = HashMap::new();
    loop {
        let mut changed = false;
        for (id, direct) in &direct {
            let mut summary = GlobalWriteSummary {
                globals: direct.globals.clone(),
                fields: direct.fields.clone(),
                field_opaque: direct.field_opaque,
                opaque: direct.opaque,
                elements: direct.elements.clone(),
                elements_opaque: direct.elements_opaque,
            };
            for (callee, receiver) in &direct.calls {
                let Some(callee_summary) = summaries.get(callee) else {
                    continue;
                };
                summary
                    .globals
                    .extend(callee_summary.globals.iter().cloned());
                summary.opaque |= callee_summary.opaque;
                summary.field_opaque |= callee_summary.field_opaque;
                summary.elements_opaque |= callee_summary.elements_opaque;
                match receiver {
                    ReceiverObject::Known(place) if place.root == FieldRoot::SelfParam => {
                        for path in &callee_summary.fields {
                            let mut full = place.path.clone();
                            full.extend(path.iter().cloned());
                            if full.len() > SUMMARY_PATH_DEPTH_LIMIT {
                                summary.field_opaque = true;
                            } else {
                                summary.fields.insert(full);
                            }
                        }
                        for (root, path, depth) in &callee_summary.elements {
                            if *root == PathRoot::SelfParam {
                                let mut full = place.path.clone();
                                full.extend(path.iter().cloned());
                                if full.len() > SUMMARY_PATH_DEPTH_LIMIT {
                                    summary.elements_opaque = true;
                                } else {
                                    summary.elements.insert((PathRoot::SelfParam, full, *depth));
                                }
                            } else {
                                summary
                                    .elements
                                    .insert((root.clone(), path.clone(), *depth));
                            }
                        }
                    }
                    ReceiverObject::Fresh => {}
                    ReceiverObject::Known(_) | ReceiverObject::Unknown | ReceiverObject::Absent => {
                        if !callee_summary.fields.is_empty() {
                            summary.field_opaque = true;
                        }
                        for (root, path, depth) in &callee_summary.elements {
                            if *root == PathRoot::SelfParam {
                                summary.elements_opaque = true;
                            } else {
                                summary
                                    .elements
                                    .insert((root.clone(), path.clone(), *depth));
                            }
                        }
                    }
                }
            }
            let previous = summaries.get(id);
            if previous.is_none_or(|previous| {
                previous.opaque != summary.opaque
                    || previous.elements != summary.elements
                    || previous.elements_opaque != summary.elements_opaque
                    || previous.globals != summary.globals
                    || previous.fields != summary.fields
                    || previous.field_opaque != summary.field_opaque
            }) {
                summaries.insert(*id, summary);
                changed = true;
            }
        }
        if !changed {
            return summaries;
        }
    }
}

fn function_may_reassign(
    id: FunctionId,
    binding: &Binding,
    receiver: &ReceiverObject,
    facts: &RebindFacts,
    ctx: &RebindContext<'_>,
) -> bool {
    match binding {
        Binding::Local(_) => false,
        Binding::Unknown => true,
        Binding::Global(name) => match ctx.function_globals.get(&id) {
            Some(summary) => summary.opaque || summary.globals.contains(name),
            None => true,
        },
        Binding::Field(place) => {
            let Some(summary) = ctx.function_globals.get(&id) else {
                return true;
            };
            if summary.opaque || summary.field_opaque {
                return true;
            }
            if let FieldRoot::Global(name) = &place.root
                && summary.globals.contains(name)
            {
                return true;
            }
            match receiver {
                ReceiverObject::Fresh => false,
                ReceiverObject::Known(receiver_place) => {
                    if !facts.roots_may_alias(&receiver_place.root, &place.root) {
                        return false;
                    }
                    if summary.fields.is_empty() {
                        return false;
                    }
                    if !(place.path.starts_with(&receiver_place.path)
                        || receiver_place.path.starts_with(&place.path))
                    {
                        return true;
                    }
                    summary.fields.iter().any(|path| {
                        let mut full = receiver_place.path.clone();
                        full.extend(path.iter().cloned());
                        place.path.starts_with(&full)
                    })
                }
                ReceiverObject::Unknown | ReceiverObject::Absent => !summary.fields.is_empty(),
            }
        }
    }
}

fn receiver_object_for(
    callee: &HirCallee,
    facts: &RebindFacts,
    ctx: &RebindContext<'_>,
) -> ReceiverObject {
    let HirCallee::Indirect(inner) = callee else {
        return ReceiverObject::Absent;
    };
    let HirExpr::Field { owner, .. } = inner.as_ref() else {
        return ReceiverObject::Absent;
    };
    match facts.expr_place(owner, ctx) {
        Some(place) => ReceiverObject::Known(place),
        None => ReceiverObject::Unknown,
    }
}

fn summary_body(stmts: &[HirStmt], summary: &mut DirectSummary, ctx: &RebindContext<'_>) {
    let facts = RebindFacts::build(stmts, ctx);
    summary_stmts(stmts, &facts, summary, ctx);
}

fn summary_stmts(
    stmts: &[HirStmt],
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    for stmt in stmts {
        summary_stmt(stmt, facts, summary, ctx);
    }
}

fn summary_stmt(
    stmt: &HirStmt,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    match stmt {
        HirStmt::Block(stmts) => summary_stmts(stmts, facts, summary, ctx),
        HirStmt::Let { init, .. } => {
            if let Some(init) = init {
                summary_expr(init, facts, summary, ctx);
            }
        }
        HirStmt::Expr { expr } => summary_expr(expr, facts, summary, ctx),
        HirStmt::If {
            cond,
            then,
            otherwise,
        } => {
            summary_expr(cond, facts, summary, ctx);
            summary_stmt(then, facts, summary, ctx);
            if let Some(otherwise) = otherwise {
                summary_stmt(otherwise, facts, summary, ctx);
            }
        }
        HirStmt::While { cond, body } | HirStmt::DoWhile { body, cond } => {
            summary_expr(cond, facts, summary, ctx);
            summary_stmt(body, facts, summary, ctx);
        }
        HirStmt::ForOf { iter, body, .. }
        | HirStmt::ForAwaitOf { iter, body, .. }
        | HirStmt::ForIn { iter, body, .. } => {
            summary_expr(iter, facts, summary, ctx);
            summary_stmt(body, facts, summary, ctx);
        }
        HirStmt::Switch { disc, cases } => {
            summary_expr(disc, facts, summary, ctx);
            for case in cases {
                if let Some(test) = &case.test {
                    summary_expr(test, facts, summary, ctx);
                }
                summary_stmts(&case.body, facts, summary, ctx);
            }
        }
        HirStmt::Return { value } => {
            if let Some(value) = value {
                summary_expr(value, facts, summary, ctx);
            }
        }
        HirStmt::Throw { expr } => summary_expr(expr, facts, summary, ctx),
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            summary_stmt(body, facts, summary, ctx);
            if let Some(catch) = catch {
                summary_stmt(&catch.body, facts, summary, ctx);
            }
            if let Some(finally) = finally {
                summary_stmt(finally, facts, summary, ctx);
            }
        }
        HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => {}
    }
}

fn summary_expr(
    expr: &HirExpr,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    match expr {
        HirExpr::Assignment { target, value, .. } => {
            if !is_self_assignment(target, value) {
                summary_target_globals(target, &mut summary.globals);
                summary_field_target(target, facts, summary, ctx);
                summary_element_target(target, facts, summary, ctx);
            }
            summary_expr(value, facts, summary, ctx);
        }
        HirExpr::CompoundUpdate { target, rhs, .. } => {
            summary_target_globals(target, &mut summary.globals);
            summary_field_target(target, facts, summary, ctx);
            summary_element_target(target, facts, summary, ctx);
            summary_expr(rhs, facts, summary, ctx);
        }
        HirExpr::Closure { body, .. } => summary_stmts(body, facts, summary, ctx),
        HirExpr::Call { callee, args, .. } => {
            match classify_callee(callee, ctx) {
                Callee::Builtin => summary_element_call(callee, facts, summary, ctx),
                Callee::Function(id) => {
                    let receiver = receiver_object_for(callee, facts, ctx);
                    summary.calls.push((id, receiver));
                }
                Callee::Closure(id) => {
                    summary_closure(id, facts, summary, &mut HashSet::new());
                }
                Callee::Opaque => summary.opaque = true,
            }
            for arg in args {
                summary_expr(arg, facts, summary, ctx);
            }
        }
        HirExpr::New {
            callee, args, ty, ..
        } => {
            summary_construction(*ty, facts, summary, ctx);
            summary_expr(callee, facts, summary, ctx);
            for arg in args {
                summary_expr(arg, facts, summary, ctx);
            }
        }
        HirExpr::DefaultConstruct { ty, .. } => {
            summary_construction(*ty, facts, summary, ctx);
        }
        HirExpr::Field {
            owner, field_name, ..
        } => {
            if let Some(id) = getter_function_id(owner, field_name, ctx) {
                let receiver = facts.receiver_object(owner, ctx);
                summary.calls.push((id, receiver));
            }
            summary_expr(owner, facts, summary, ctx);
        }
        HirExpr::Unary { expr: owner, .. }
        | HirExpr::TypeAssertion { expr: owner, .. }
        | HirExpr::OptionalChain { base: owner, .. }
        | HirExpr::Await { expr: owner, .. }
        | HirExpr::Import { source: owner, .. } => {
            summary_expr(owner, facts, summary, ctx);
        }
        HirExpr::Index { owner, index, .. } => {
            summary_expr(owner, facts, summary, ctx);
            summary_expr(index, facts, summary, ctx);
        }
        HirExpr::Binary { lhs, rhs, .. } => {
            summary_expr(lhs, facts, summary, ctx);
            summary_expr(rhs, facts, summary, ctx);
        }
        HirExpr::Ternary {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            summary_expr(cond, facts, summary, ctx);
            summary_expr(then_branch, facts, summary, ctx);
            summary_expr(else_branch, facts, summary, ctx);
        }
        HirExpr::ArrayLiteral { elements, .. }
        | HirExpr::Sequence {
            exprs: elements, ..
        } => {
            for element in elements {
                summary_expr(element, facts, summary, ctx);
            }
        }
        HirExpr::Template { expressions, .. } => {
            for expression in expressions {
                summary_expr(expression, facts, summary, ctx);
            }
        }
        HirExpr::Yield { expr, .. } => {
            if let Some(expr) = expr {
                summary_expr(expr, facts, summary, ctx);
            }
        }
        HirExpr::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                summary_expr(value, facts, summary, ctx);
            }
        }
        HirExpr::ObjectLiteral { fields, .. } => {
            for field in fields {
                summary_expr(field.value(), facts, summary, ctx);
            }
        }
        HirExpr::Unit(_)
        | HirExpr::Bool(_, _)
        | HirExpr::Int(_, _)
        | HirExpr::Float(_, _)
        | HirExpr::String(_, _)
        | HirExpr::Null(_)
        | HirExpr::Undefined(_)
        | HirExpr::Local { .. }
        | HirExpr::Global { .. }
        | HirExpr::RegExp { .. }
        | HirExpr::BigInt { .. } => {}
    }
}

fn summary_closure(
    id: LocalId,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    seen: &mut HashSet<LocalId>,
) {
    if !seen.insert(id) {
        return;
    }
    let Some(closure) = facts.closures.get(&id) else {
        summary.opaque = true;
        return;
    };
    summary
        .globals
        .extend(closure.assigns_globals.iter().cloned());
    summary.field_opaque |= closure.assigns_fields || closure.field_opaque;
    summary.elements_opaque |= closure.elements_opaque;
    summary
        .elements
        .extend(closure.element_writes.iter().cloned());
    for callee in &closure.calls_functions {
        summary.calls.push((*callee, ReceiverObject::Unknown));
    }
    summary.opaque |= closure.opaque_call;
    let nested = closure.calls.clone();
    for callee in nested {
        summary_closure(callee, facts, summary, seen);
    }
}

fn summary_field_target(
    target: &HirExpr,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    let target = match target {
        HirExpr::TypeAssertion { expr, .. } => expr.as_ref(),
        other => other,
    };
    if !matches!(target, HirExpr::Field { .. }) {
        return;
    }
    match facts.expr_place(target, ctx) {
        Some(place) if place.root == FieldRoot::SelfParam => {
            summary.fields.insert(place.path);
        }
        Some(_) | None => summary.field_opaque = true,
    }
}

const ARRAY_MUTATING_MEMBERS: &[&str] = &[
    "copyWithin",
    "fill",
    "pop",
    "push",
    "reverse",
    "shift",
    "sort",
    "splice",
    "unshift",
];

fn summary_element_target(
    target: &HirExpr,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    let target = match target {
        HirExpr::TypeAssertion { expr, .. } => expr.as_ref(),
        other => other,
    };
    let owner = match target {
        HirExpr::Index { owner, .. } => owner.as_ref(),
        HirExpr::Field {
            owner, field_name, ..
        } if field_name.as_str() == "length" => {
            if !length_write_targets_array(owner, ctx) {
                return;
            }
            owner.as_ref()
        }
        _ => return,
    };
    summary_element_owner(owner, facts, summary, ctx);
}

fn summary_element_call(
    callee: &HirCallee,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    if !builtin_callee_mutates_elements(callee) {
        return;
    }
    if builtin_callee_appends_elements(callee) {
        return;
    }
    let owner = match callee {
        HirCallee::Indirect(inner) => match inner.as_ref() {
            HirExpr::Field { owner, .. } => Some(owner.as_ref()),
            _ => None,
        },
        HirCallee::Function(_) | HirCallee::Closure(_) | HirCallee::Runtime { .. } => None,
    };
    match owner {
        Some(owner) => summary_element_owner(owner, facts, summary, ctx),
        None => summary.elements_opaque = true,
    }
}

fn summary_element_owner(
    owner: &HirExpr,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    match facts.expr_place(owner, ctx) {
        Some(place) => match path_root(&place, ctx.self_param) {
            PathRoot::SelfParam | PathRoot::Global(_) => {
                let root = path_root(&place, ctx.self_param);
                let depth = owned_path(owner).map_or(0, |path| path.depth);
                summary.elements.insert((root, place.path, depth));
            }
            PathRoot::Local(_) => summary.elements_opaque = true,
        },
        None => summary.elements_opaque = true,
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum PathRoot {
    Local(LocalId),
    Global(Atom),
    SelfParam,
}

#[derive(Clone)]
struct OwnedPath {
    root: PathRoot,
    fields: Vec<Atom>,
    depth: usize,
}

impl OwnedPath {
    fn normalized(mut self, self_param: Option<LocalId>) -> Self {
        if let PathRoot::Local(id) = self.root
            && Some(id) == self_param
        {
            self.root = PathRoot::SelfParam;
        }
        self
    }
}

fn path_root(place: &FieldPlace, self_param: Option<LocalId>) -> PathRoot {
    match &place.root {
        FieldRoot::SelfParam => PathRoot::SelfParam,
        FieldRoot::Local(id) if Some(*id) == self_param => PathRoot::SelfParam,
        FieldRoot::Local(id) => PathRoot::Local(*id),
        FieldRoot::Global(name) => PathRoot::Global(name.clone()),
    }
}

fn field_root(root: &PathRoot) -> FieldRoot {
    match root {
        PathRoot::SelfParam => FieldRoot::SelfParam,
        PathRoot::Local(id) => FieldRoot::Local(*id),
        PathRoot::Global(name) => FieldRoot::Global(name.clone()),
    }
}

fn owned_path(expr: &HirExpr) -> Option<OwnedPath> {
    match expr {
        HirExpr::Local { id, .. } => Some(OwnedPath {
            root: PathRoot::Local(*id),
            fields: Vec::new(),
            depth: 0,
        }),
        HirExpr::Global { name, .. } => Some(OwnedPath {
            root: PathRoot::Global(name.clone()),
            fields: Vec::new(),
            depth: 0,
        }),
        HirExpr::Field {
            owner, field_name, ..
        } => {
            let mut path = owned_path(owner)?;
            path.fields.push(field_name.clone());
            Some(path)
        }
        HirExpr::Index { owner, .. } => {
            let mut path = owned_path(owner)?;
            path.depth += 1;
            Some(path)
        }
        HirExpr::TypeAssertion { expr, .. } => owned_path(expr),
        _ => None,
    }
}

fn path_denotes_part_of(receiver: &OwnedPath, write_owner: &OwnedPath) -> bool {
    receiver.root == write_owner.root
        && write_owner.fields.starts_with(&receiver.fields)
        && (write_owner.fields.len() > receiver.fields.len() || write_owner.depth >= receiver.depth)
}

fn record_touches_receiver(
    receiver: &OwnedPath,
    root: &PathRoot,
    fields: &[Atom],
    depth: usize,
) -> bool {
    match root {
        PathRoot::SelfParam => true,
        PathRoot::Global(name) if receiver.root == PathRoot::Global(name.clone()) => {
            path_denotes_part_of(
                receiver,
                &OwnedPath {
                    root: PathRoot::Global(name.clone()),
                    fields: fields.to_vec(),
                    depth,
                },
            )
        }
        PathRoot::Local(id) if receiver.root == PathRoot::Local(*id) => path_denotes_part_of(
            receiver,
            &OwnedPath {
                root: PathRoot::Local(*id),
                fields: fields.to_vec(),
                depth,
            },
        ),
        PathRoot::Local(_) | PathRoot::Global(_) => false,
    }
}

fn builtin_callee_mutates_elements(callee: &HirCallee) -> bool {
    match callee {
        HirCallee::Runtime { name, .. } => ARRAY_MUTATING_MEMBERS
            .iter()
            .any(|member| name.as_str().contains(member)),
        HirCallee::Indirect(inner) => match inner.as_ref() {
            HirExpr::Field { field_name, .. } => {
                ARRAY_MUTATING_MEMBERS.contains(&field_name.as_str())
            }
            _ => false,
        },
        HirCallee::Function(_) | HirCallee::Closure(_) => false,
    }
}

fn builtin_callee_appends_elements(callee: &HirCallee) -> bool {
    match callee {
        HirCallee::Indirect(inner) => match inner.as_ref() {
            HirExpr::Field { field_name, .. } => field_name.as_str() == "push",
            _ => false,
        },
        HirCallee::Runtime { .. } | HirCallee::Function(_) | HirCallee::Closure(_) => false,
    }
}

struct ElementMutationScan<'a, 'b> {
    facts: &'b RebindFacts,
    ctx: &'b RebindContext<'a>,
    receiver: OwnedPath,
    seen: HashSet<LocalId>,
    found: bool,
    rebound: bool,
}

impl ElementMutationScan<'_, '_> {
    fn records_receiver_rebind(&mut self, target: &HirExpr) {
        let target = match target {
            HirExpr::TypeAssertion { expr, .. } => expr.as_ref(),
            other => other,
        };
        let HirExpr::Index { owner, .. } = target else {
            return;
        };
        let self_param = self.ctx.self_param;
        let Some(write) = owned_path(owner).map(|write| write.normalized(self_param)) else {
            return;
        };
        if write.root != self.receiver.root {
            return;
        }
        if !self.receiver.fields.starts_with(&write.fields) {
            return;
        }
        if self.receiver.depth > write.depth {
            self.rebound = true;
        }
    }

    fn write_replaces_receiver(&self, root: &PathRoot, fields: &[Atom], depth: usize) -> bool {
        if *root != self.receiver.root {
            return false;
        }
        if !self.receiver.fields.starts_with(fields) {
            return false;
        }
        self.receiver.depth > depth
    }

    fn callee_rebinds_receiver(&self, callee: &HirCallee) -> bool {
        match classify_callee(callee, self.ctx) {
            Callee::Closure(id) => self.facts.closures.get(&id).is_some_and(|facts| {
                facts
                    .element_writes
                    .iter()
                    .any(|(root, fields, depth)| self.write_replaces_receiver(root, fields, *depth))
            }),
            Callee::Builtin | Callee::Function(_) | Callee::Opaque => false,
        }
    }

    fn records_element_write(&mut self, target: &HirExpr) {
        let target = match target {
            HirExpr::TypeAssertion { expr, .. } => expr.as_ref(),
            other => other,
        };
        let owner = match target {
            HirExpr::Index { owner, .. } => owner.as_ref(),
            HirExpr::Field {
                owner, field_name, ..
            } if field_name.as_str() == "length" => {
                if !length_write_targets_array(owner, self.ctx) {
                    return;
                }
                owner.as_ref()
            }
            _ => return,
        };
        let self_param = self.ctx.self_param;
        if owned_path(owner)
            .map(|write_owner| write_owner.normalized(self_param))
            .is_none_or(|write_owner| path_denotes_part_of(&self.receiver, &write_owner))
        {
            self.found = true;
        }
    }

    fn callee_owner_path(&self, callee: &HirCallee) -> Option<OwnedPath> {
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        let HirExpr::Field { owner, .. } = inner.as_ref() else {
            return None;
        };
        let place = self.facts.expr_place(owner, self.ctx)?;
        Some(OwnedPath {
            root: path_root(&place, self.ctx.self_param),
            fields: place.path,
            depth: 0,
        })
    }

    fn path_may_be_part_of_receiver(&self, write: &OwnedPath) -> bool {
        if path_denotes_part_of(&self.receiver, write) {
            return true;
        }
        if write.root == self.receiver.root {
            return false;
        }
        self.facts
            .roots_may_alias(&field_root(&self.receiver.root), &field_root(&write.root))
    }

    fn callee_mutates_elements(&mut self, callee: &HirCallee) -> bool {
        match classify_callee(callee, self.ctx) {
            Callee::Builtin => {
                if !builtin_callee_mutates_elements(callee) {
                    return false;
                }
                match self.callee_owner_path(callee) {
                    Some(owner) => self.path_may_be_part_of_receiver(&owner),
                    None => true,
                }
            }
            Callee::Closure(id) => {
                let facts = self.facts;
                let ctx = self.ctx;
                let seen = &mut self.seen;
                let receiver = self.receiver.clone();
                facts.closure_may_mutate_elements(id, &receiver, ctx, seen)
            }
            Callee::Function(id) => {
                let Some(summary) = self.ctx.function_globals.get(&id) else {
                    return true;
                };
                if summary.opaque || summary.elements_opaque {
                    return true;
                }
                if summary.elements.is_empty() {
                    return false;
                }
                match self.callee_owner_path(callee) {
                    Some(owner) => summary.elements.iter().any(|(root, path, depth)| {
                        let write = match root {
                            PathRoot::SelfParam => {
                                let mut write = owner.clone();
                                write.fields.extend(path.iter().cloned());
                                write.depth += depth;
                                write
                            }
                            PathRoot::Global(name)
                                if owner.root == PathRoot::Global(name.clone()) =>
                            {
                                OwnedPath {
                                    root: PathRoot::Global(name.clone()),
                                    fields: path.clone(),
                                    depth: *depth,
                                }
                            }
                            PathRoot::Local(_) | PathRoot::Global(_) => return false,
                        };
                        self.path_may_be_part_of_receiver(&write)
                    }),
                    None => {
                        let PathRoot::Global(receiver_name) = &self.receiver.root else {
                            return false;
                        };
                        summary.elements.iter().any(|(root, path, depth)| {
                            let PathRoot::Global(write_name) = root else {
                                return false;
                            };
                            write_name == receiver_name
                                && path_denotes_part_of(
                                    &self.receiver,
                                    &OwnedPath {
                                        root: PathRoot::Global(write_name.clone()),
                                        fields: path.clone(),
                                        depth: *depth,
                                    },
                                )
                        })
                    }
                }
            }
            Callee::Opaque => true,
        }
    }
}

impl Visitor for ElementMutationScan<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } => {
                self.records_receiver_rebind(target);
                if !self.found {
                    self.records_element_write(target);
                }
            }
            HirExpr::Call { callee, .. } => {
                if self.callee_rebinds_receiver(callee) {
                    self.rebound = true;
                }
                if !self.found && self.callee_mutates_elements(callee) {
                    self.found = true;
                }
            }
            HirExpr::New { .. } | HirExpr::DefaultConstruct { .. } if !self.found => {
                self.found = true;
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

fn summary_construction(
    ty: TypeId,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    let Some((class, _)) =
        find_class_by_type(&ctx.program.declarations, &mut Vec::new(), ctx.types, ty)
    else {
        return;
    };
    let key = normalized_ty(class.ty, ctx.types);
    if facts.summary_stack.borrow().contains(&key) {
        return;
    }
    facts.summary_stack.borrow_mut().push(key);
    summary_construction_inner(ty, facts, summary, ctx);
    facts.summary_stack.borrow_mut().pop();
}

fn summary_construction_inner(
    ty: TypeId,
    facts: &RebindFacts,
    summary: &mut DirectSummary,
    ctx: &RebindContext<'_>,
) {
    let Some((class, path)) =
        find_class_by_type(&ctx.program.declarations, &mut Vec::new(), ctx.types, ty)
    else {
        return;
    };
    let init_ctx = RebindContext {
        self_param: None,
        ..*ctx
    };
    let mut current = (class, path);
    for _ in 0..32 {
        let (class, path) = &current;
        if let Some(constructor) = class
            .methods
            .iter()
            .find(|method| method.name.as_str() == "constructor")
        {
            match ctx
                .name_to_function
                .get(&member_key(class, path, constructor.name.as_str()))
            {
                Some(id) => summary.calls.push((*id, ReceiverObject::Fresh)),
                None => summary.opaque = true,
            }
        }
        for key in [Some(class.ty), class.pre_pass_ty] {
            let Some(inits) = key.and_then(|key| ctx.program.class_field_inits.get(&key)) else {
                continue;
            };
            for (_, init) in inits {
                summary_expr(init, facts, summary, &init_ctx);
            }
        }
        let Some(parent_name) = class.extends.as_ref() else {
            return;
        };
        let Some(parent) =
            find_class_by_name(&ctx.program.declarations, &mut Vec::new(), parent_name)
        else {
            return;
        };
        current = parent;
    }
}

fn summary_target_globals(target: &HirExpr, globals: &mut HashSet<Atom>) {
    match target {
        HirExpr::Global { name, .. } => {
            globals.insert(name.clone());
        }
        HirExpr::TypeAssertion { expr, .. } => summary_target_globals(expr, globals),
        _ => {}
    }
}
fn getter_function_id(
    owner: &HirExpr,
    field_name: &Atom,
    ctx: &RebindContext<'_>,
) -> Option<FunctionId> {
    let mut getter = String::with_capacity(field_name.as_str().len() + 6);
    getter.push_str("__get_");
    getter.push_str(field_name.as_str());
    method_function_id(owner, getter.as_str(), ctx)
}

fn classification_owner_is_builtin(owner: &HirExpr, ctx: &RebindContext<'_>) -> bool {
    if let HirExpr::Global { name, .. } = owner
        && !declares_name(&ctx.program.declarations, name)
    {
        return true;
    }
    matches!(
        ctx.types.resolve(owner.ty()),
        Some(
            Type::Array { .. }
                | Type::String
                | Type::F64
                | Type::F32
                | Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::Bool
                | Type::BigInt
                | Type::Symbol
                | Type::Date
                | Type::ArrayBuffer
                | Type::Int8Array
                | Type::Uint8Array
                | Type::Uint8ClampedArray
                | Type::Int16Array
                | Type::Uint16Array
                | Type::Int32Array
                | Type::Uint32Array
                | Type::Float32Array
                | Type::Float64Array
        )
    )
}

pub(super) fn declares_name(decls: &[HirDecl], name: &Atom) -> bool {
    decls.iter().any(|decl| match decl {
        HirDecl::Function(function) => function.name == *name,
        HirDecl::Global { name: global, .. } => global == name,
        HirDecl::Class(class) => class.name == *name,
        HirDecl::Namespace { members, .. } => declares_name(members, name),
        HirDecl::TypeAlias { .. } | HirDecl::Enum { .. } | HirDecl::Interface { .. } => false,
    })
}

fn classify_callee(callee: &HirCallee, ctx: &RebindContext<'_>) -> Callee {
    match callee {
        HirCallee::Runtime { .. } => Callee::Builtin,
        HirCallee::Closure(id) => Callee::Closure(*id),
        HirCallee::Function(id) => Callee::Function(*id),
        HirCallee::Indirect(inner) => match inner.as_ref() {
            HirExpr::Local { id, .. } => Callee::Closure(*id),
            HirExpr::Global { name, .. } => match ctx.name_to_function.get(name) {
                Some(id) => Callee::Function(*id),
                None if declares_name(&ctx.program.declarations, name) => Callee::Opaque,
                None => Callee::Builtin,
            },
            HirExpr::Field {
                owner, field_name, ..
            } => {
                if classification_owner_is_builtin(owner, ctx) {
                    Callee::Builtin
                } else if let Some(id) = method_function_id(owner, field_name.as_str(), ctx) {
                    Callee::Function(id)
                } else {
                    Callee::Opaque
                }
            }
            _ => Callee::Opaque,
        },
    }
}

fn closure_facts(captures: &[HirExpr], body: &[HirStmt], ctx: &RebindContext<'_>) -> ClosureFacts {
    let mut facts = ClosureFacts {
        captures: captures
            .iter()
            .filter_map(|capture| match capture {
                HirExpr::Local { id, .. } => Some(*id),
                _ => None,
            })
            .collect(),
        ..ClosureFacts::default()
    };
    collect_stmt_facts(body, &mut facts, ctx);
    facts
}

fn collect_bindings(
    stmts: &[HirStmt],
    out: &mut HashMap<LocalId, ClosureFacts>,
    ctx: &RebindContext<'_>,
    changed: &mut bool,
) {
    for stmt in stmts {
        match stmt {
            HirStmt::Let { id, init, .. } => {
                if let Some(init) = init {
                    record_binding(*id, init, out, ctx, changed);
                }
            }
            HirStmt::Expr { expr } => {
                if let HirExpr::Assignment { target, value, .. } = expr
                    && let HirExpr::Local { id, .. } = target.as_ref()
                {
                    record_binding(*id, value, out, ctx, changed);
                }
            }
            HirStmt::Block(stmts) => collect_bindings(stmts, out, ctx, changed),
            HirStmt::If {
                then, otherwise, ..
            } => {
                collect_bindings(std::slice::from_ref(then.as_ref()), out, ctx, changed);
                if let Some(otherwise) = otherwise {
                    collect_bindings(std::slice::from_ref(otherwise.as_ref()), out, ctx, changed);
                }
            }
            HirStmt::While { body, .. }
            | HirStmt::DoWhile { body, .. }
            | HirStmt::ForOf { body, .. }
            | HirStmt::ForAwaitOf { body, .. }
            | HirStmt::ForIn { body, .. } => {
                collect_bindings(std::slice::from_ref(body.as_ref()), out, ctx, changed);
            }
            HirStmt::Switch { cases, .. } => {
                for case in cases {
                    collect_bindings(&case.body, out, ctx, changed);
                }
            }
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                collect_bindings(std::slice::from_ref(body.as_ref()), out, ctx, changed);
                if let Some(catch) = catch {
                    collect_bindings(std::slice::from_ref(&catch.body), out, ctx, changed);
                }
                if let Some(finally) = finally {
                    collect_bindings(std::slice::from_ref(finally.as_ref()), out, ctx, changed);
                }
            }
            HirStmt::Return { .. }
            | HirStmt::Break { .. }
            | HirStmt::Continue { .. }
            | HirStmt::Throw { .. }
            | HirStmt::Decl(_) => {}
        }
    }
}

fn record_binding(
    id: LocalId,
    init: &HirExpr,
    out: &mut HashMap<LocalId, ClosureFacts>,
    ctx: &RebindContext<'_>,
    changed: &mut bool,
) {
    let facts = match init {
        HirExpr::Closure { captures, body, .. } => closure_facts(captures, body, ctx),
        HirExpr::Local { id: source, .. } => match out.get(source) {
            Some(facts) => facts.clone(),
            None => return,
        },
        HirExpr::Global { name, .. } => match ctx.name_to_function.get(name) {
            Some(id) => ClosureFacts {
                calls_functions: vec![*id],
                ..ClosureFacts::default()
            },
            None => ClosureFacts {
                opaque_call: true,
                ..ClosureFacts::default()
            },
        },
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => {
            record_binding(id, then_branch, out, ctx, changed);
            record_binding(id, else_branch, out, ctx, changed);
            return;
        }
        _ => return,
    };
    match out.entry(id) {
        std::collections::hash_map::Entry::Occupied(mut entry) => {
            if entry.get_mut().join(&facts) {
                *changed = true;
            }
        }
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(facts);
            *changed = true;
        }
    }
}

fn collect_stmt_facts(stmts: &[HirStmt], facts: &mut ClosureFacts, ctx: &RebindContext<'_>) {
    for stmt in stmts {
        match stmt {
            HirStmt::Block(stmts) => collect_stmt_facts(stmts, facts, ctx),
            HirStmt::Let { init, .. } => {
                if let Some(init) = init {
                    collect_expr_facts(init, facts, ctx);
                }
            }
            HirStmt::Expr { expr } => collect_expr_facts(expr, facts, ctx),
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                collect_expr_facts(cond, facts, ctx);
                collect_stmt_facts(std::slice::from_ref(then.as_ref()), facts, ctx);
                if let Some(otherwise) = otherwise {
                    collect_stmt_facts(std::slice::from_ref(otherwise.as_ref()), facts, ctx);
                }
            }
            HirStmt::While { cond, body } | HirStmt::DoWhile { body, cond } => {
                collect_expr_facts(cond, facts, ctx);
                collect_stmt_facts(std::slice::from_ref(body.as_ref()), facts, ctx);
            }
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                collect_expr_facts(iter, facts, ctx);
                collect_stmt_facts(std::slice::from_ref(body.as_ref()), facts, ctx);
            }
            HirStmt::Switch { disc, cases } => {
                collect_expr_facts(disc, facts, ctx);
                for case in cases {
                    if let Some(test) = &case.test {
                        collect_expr_facts(test, facts, ctx);
                    }
                    collect_stmt_facts(&case.body, facts, ctx);
                }
            }
            HirStmt::Return { value } => {
                if let Some(value) = value {
                    collect_expr_facts(value, facts, ctx);
                }
            }
            HirStmt::Throw { expr } => collect_expr_facts(expr, facts, ctx),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                collect_stmt_facts(std::slice::from_ref(body.as_ref()), facts, ctx);
                if let Some(catch) = catch {
                    collect_stmt_facts(std::slice::from_ref(&catch.body), facts, ctx);
                }
                if let Some(finally) = finally {
                    collect_stmt_facts(std::slice::from_ref(finally.as_ref()), facts, ctx);
                }
            }
            HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => {}
        }
    }
}

fn collect_expr_facts(expr: &HirExpr, facts: &mut ClosureFacts, ctx: &RebindContext<'_>) {
    match expr {
        HirExpr::Assignment { target, value, .. } => {
            if !is_self_assignment(target, value) {
                record_assignment_facts(target, facts, ctx);
            }
            collect_expr_facts(value, facts, ctx);
        }
        HirExpr::CompoundUpdate { target, rhs, .. } => {
            record_assignment_facts(target, facts, ctx);
            collect_expr_facts(rhs, facts, ctx);
        }
        HirExpr::Closure { captures, body, .. } => {
            let nested = closure_facts(captures, body, ctx);
            facts.assigns_locals.extend(nested.assigns_locals);
            facts.assigns_globals.extend(nested.assigns_globals);
            facts
                .element_writes
                .extend(nested.element_writes.iter().cloned());
            facts.elements_opaque |= nested.elements_opaque;
            facts.calls.extend(nested.calls);
            facts.calls_functions.extend(nested.calls_functions);
            facts.opaque_call |= nested.opaque_call;
        }
        HirExpr::Call { callee, args, .. } => {
            record_callee_facts(callee, facts, ctx);
            for arg in args {
                collect_expr_facts(arg, facts, ctx);
            }
        }
        HirExpr::New { callee, args, .. } => {
            collect_expr_facts(callee, facts, ctx);
            for arg in args {
                collect_expr_facts(arg, facts, ctx);
            }
        }
        HirExpr::Field { owner, .. }
        | HirExpr::Unary { expr: owner, .. }
        | HirExpr::TypeAssertion { expr: owner, .. }
        | HirExpr::OptionalChain { base: owner, .. }
        | HirExpr::Await { expr: owner, .. }
        | HirExpr::Import { source: owner, .. } => collect_expr_facts(owner, facts, ctx),
        HirExpr::Index { owner, index, .. } => {
            collect_expr_facts(owner, facts, ctx);
            collect_expr_facts(index, facts, ctx);
        }
        HirExpr::Binary { lhs, rhs, .. } => {
            collect_expr_facts(lhs, facts, ctx);
            collect_expr_facts(rhs, facts, ctx);
        }
        HirExpr::Ternary {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            collect_expr_facts(cond, facts, ctx);
            collect_expr_facts(then_branch, facts, ctx);
            collect_expr_facts(else_branch, facts, ctx);
        }
        HirExpr::ArrayLiteral { elements, .. }
        | HirExpr::Sequence {
            exprs: elements, ..
        } => {
            for element in elements {
                collect_expr_facts(element, facts, ctx);
            }
        }
        HirExpr::Template { expressions, .. } => {
            for expression in expressions {
                collect_expr_facts(expression, facts, ctx);
            }
        }
        HirExpr::Yield { expr, .. } => {
            if let Some(expr) = expr {
                collect_expr_facts(expr, facts, ctx);
            }
        }
        HirExpr::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                collect_expr_facts(value, facts, ctx);
            }
        }
        HirExpr::ObjectLiteral { fields, .. } => {
            for field in fields {
                collect_expr_facts(field.value(), facts, ctx);
            }
        }
        HirExpr::Unit(_)
        | HirExpr::Bool(_, _)
        | HirExpr::Int(_, _)
        | HirExpr::Float(_, _)
        | HirExpr::String(_, _)
        | HirExpr::Null(_)
        | HirExpr::Undefined(_)
        | HirExpr::Local { .. }
        | HirExpr::Global { .. }
        | HirExpr::DefaultConstruct { .. }
        | HirExpr::RegExp { .. }
        | HirExpr::BigInt { .. } => {}
    }
}

fn is_self_assignment(target: &HirExpr, value: &HirExpr) -> bool {
    match (target, value) {
        (HirExpr::Local { id: target, .. }, HirExpr::Local { id: value, .. }) => target == value,
        (HirExpr::Global { name: target, .. }, HirExpr::Global { name: value, .. }) => {
            target == value
        }
        _ => false,
    }
}

fn record_assignment_facts(target: &HirExpr, facts: &mut ClosureFacts, ctx: &RebindContext<'_>) {
    match target {
        HirExpr::Local { id, .. } => {
            facts.assigns_locals.insert(*id);
        }
        HirExpr::Global { name, .. } => {
            facts.assigns_globals.insert(name.clone());
        }
        HirExpr::Index { owner, .. } => {
            record_element_write(owner, facts, ctx);
        }
        HirExpr::Field {
            owner, field_name, ..
        } => {
            facts.assigns_fields = true;
            if field_name.as_str() == "length" && length_write_targets_array(owner, ctx) {
                record_element_write(owner, facts, ctx);
            }
            record_assignment_facts_owner(target, facts);
        }
        HirExpr::OptionalChain { base: owner, .. } => {
            record_assignment_facts_owner(owner, facts);
        }
        HirExpr::TypeAssertion { expr, .. } => record_assignment_facts(expr, facts, ctx),
        _ => {}
    }
}

fn length_write_targets_array(owner: &HirExpr, ctx: &RebindContext<'_>) -> bool {
    let ty = match owner {
        HirExpr::Global { name, .. } => {
            declared_global_ty(ctx.program, name).or_else(|| hir_expr_type_id(owner))
        }
        _ => hir_expr_type_id(owner),
    };
    ty.is_some_and(|ty| super::owner_is_array(ty, ctx.types))
}

fn declared_global_ty(program: &HirProgram, name: &Atom) -> Option<TypeId> {
    program.declarations.iter().find_map(|decl| match decl {
        HirDecl::Global {
            name: declared, ty, ..
        } if declared == name => Some(*ty),
        _ => None,
    })
}

fn record_element_write(owner: &HirExpr, facts: &mut ClosureFacts, ctx: &RebindContext<'_>) {
    let Some(path) = owned_path(owner) else {
        facts.elements_opaque = true;
        return;
    };
    let path = path.normalized(ctx.self_param);
    facts
        .element_writes
        .insert((path.root, path.fields, path.depth));
}

fn record_assignment_facts_owner(target: &HirExpr, facts: &mut ClosureFacts) {
    match target {
        HirExpr::Local { id, .. } => {
            facts.assigns_locals.insert(*id);
        }
        HirExpr::Global { name, .. } => {
            facts.assigns_globals.insert(name.clone());
        }
        HirExpr::Field { owner, .. } | HirExpr::OptionalChain { base: owner, .. } => {
            record_assignment_facts_owner(owner, facts);
        }
        _ => {}
    }
}

fn record_callee_facts(callee: &HirCallee, facts: &mut ClosureFacts, ctx: &RebindContext<'_>) {
    match classify_callee(callee, ctx) {
        Callee::Builtin => {
            if builtin_callee_mutates_elements(callee) {
                match callee {
                    HirCallee::Indirect(inner) => match inner.as_ref() {
                        HirExpr::Field { owner, .. } => record_element_write(owner, facts, ctx),
                        _ => facts.elements_opaque = true,
                    },
                    _ => facts.elements_opaque = true,
                }
            }
        }
        Callee::Closure(id) => facts.calls.push(id),
        Callee::Function(id) => facts.calls_functions.push(id),
        Callee::Opaque => facts.opaque_call = true,
    }
}

fn alias_init_from(expr: &HirExpr) -> Option<AliasInit> {
    match expr {
        HirExpr::Local { id, .. } => Some(AliasInit::Local(*id)),
        HirExpr::Global { name, .. } => Some(AliasInit::Global(name.clone())),
        HirExpr::Field {
            owner, field_name, ..
        } => Some(AliasInit::Field(
            Box::new(alias_init_from(owner)?),
            field_name.clone(),
        )),
        HirExpr::TypeAssertion { expr, .. } => alias_init_from(expr),
        _ => None,
    }
}

fn record_alias(id: LocalId, alias: AliasInit, aliases: &mut HashMap<LocalId, AliasInit>) {
    match aliases.get(&id) {
        Some(existing) if *existing == alias => {}
        Some(_) => {
            aliases.insert(id, AliasInit::Unknown);
        }
        None => {
            aliases.insert(id, alias);
        }
    }
}

fn collect_aliases(
    stmts: &[HirStmt],
    aliases: &mut HashMap<LocalId, AliasInit>,
    fresh: &mut HashSet<LocalId>,
    assigned: &mut HashSet<LocalId>,
) {
    for stmt in stmts {
        match stmt {
            HirStmt::Let { id, init, .. } => {
                let Some(init) = init else {
                    continue;
                };
                if let Some(alias) = alias_init_from(init) {
                    record_alias(*id, alias, aliases);
                } else if matches!(
                    init,
                    HirExpr::New { .. }
                        | HirExpr::DefaultConstruct { .. }
                        | HirExpr::ObjectLiteral { .. }
                ) {
                    fresh.insert(*id);
                }
            }
            HirStmt::Expr { expr } => match expr {
                HirExpr::Assignment { target, value, .. } => {
                    if is_self_assignment(target, value) {
                        continue;
                    }
                    if let HirExpr::Local { id, .. } = &**target {
                        assigned.insert(*id);
                        if let Some(alias) = alias_init_from(value) {
                            record_alias(*id, alias, aliases);
                        }
                    }
                }
                HirExpr::CompoundUpdate { target, .. } => {
                    if let HirExpr::Local { id, .. } = &**target {
                        assigned.insert(*id);
                    }
                }
                _ => {}
            },
            HirStmt::Block(inner) => collect_aliases(inner, aliases, fresh, assigned),
            HirStmt::If {
                then, otherwise, ..
            } => {
                collect_aliases(
                    std::slice::from_ref(then.as_ref()),
                    aliases,
                    fresh,
                    assigned,
                );
                if let Some(otherwise) = otherwise {
                    collect_aliases(
                        std::slice::from_ref(otherwise.as_ref()),
                        aliases,
                        fresh,
                        assigned,
                    );
                }
            }
            HirStmt::While { body, .. }
            | HirStmt::DoWhile { body, .. }
            | HirStmt::ForOf { body, .. }
            | HirStmt::ForAwaitOf { body, .. }
            | HirStmt::ForIn { body, .. } => {
                collect_aliases(
                    std::slice::from_ref(body.as_ref()),
                    aliases,
                    fresh,
                    assigned,
                );
            }
            HirStmt::Switch { cases, .. } => {
                for case in cases {
                    collect_aliases(&case.body, aliases, fresh, assigned);
                }
            }
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                collect_aliases(
                    std::slice::from_ref(body.as_ref()),
                    aliases,
                    fresh,
                    assigned,
                );
                if let Some(catch) = catch {
                    collect_aliases(std::slice::from_ref(&catch.body), aliases, fresh, assigned);
                }
                if let Some(finally) = finally {
                    collect_aliases(
                        std::slice::from_ref(finally.as_ref()),
                        aliases,
                        fresh,
                        assigned,
                    );
                }
            }
            HirStmt::Return { .. }
            | HirStmt::Break { .. }
            | HirStmt::Continue { .. }
            | HirStmt::Throw { .. }
            | HirStmt::Decl(_) => {}
        }
    }
}
