use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ts_aot_core::{Atom, FieldId, LocalId, Span, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirCallee, HirClass, HirDecl, HirExpr, HirField, HirFunction, HirProgram, HirStmt,
    ObjectLiteralField, Visitor, VisitorMut, walk_expr, walk_expr_mut, walk_stmt, walk_stmt_mut,
};

use crate::PassContext;

#[cfg(test)]
mod tests;

mod numeric;
mod upcast;

use numeric::widen_numeric_places;

pub use numeric::widen_numeric_places_after_specialization;
use upcast::{parent_map, retype_upcasts};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LowerClassesStats {
    pub flattened_classes: usize,
    pub inherited_fields: usize,
    pub inherited_methods: usize,
    pub overridden_methods: usize,
    pub cycles_detected: usize,
    pub missing_parents: usize,
}

enum CollectResult {
    Ok(Vec<Rc<HirClass>>),
    Missing,
    Cycle,
}

pub fn lower_classes(
    program: &mut HirProgram,
    types: &mut TypeTable,
    ctx: &mut PassContext,
) -> LowerClassesStats {
    let mut stats = LowerClassesStats::default();

    widen_numeric_places(program, types, ctx);
    let class_index = collect_class_index(&program.declarations);
    let parents = parent_map(&class_index);
    retype_upcasts(program, &class_index, types, ctx);
    let mut retyped_receivers: HashMap<(TypeId, Atom), TypeId> = HashMap::new();
    let own_inits = program.class_field_inits.clone();
    let flattened_inits = build_flattened_field_inits(&class_index, &own_inits, types, ctx);

    for decl in &mut program.declarations {
        walk_decl(
            decl,
            &class_index,
            &mut stats,
            &mut retyped_receivers,
            &flattened_inits,
            &mut program.class_field_inits,
            ctx,
        );
    }

    validate_retyped_receiver_uses(program, &retyped_receivers, &parents, types, ctx);

    stats
}

fn walk_decl(
    decl: &mut HirDecl,
    index: &HashMap<Atom, Rc<HirClass>>,
    stats: &mut LowerClassesStats,
    retyped_receivers: &mut HashMap<(TypeId, Atom), TypeId>,
    flattened_inits: &HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    field_inits: &mut HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    ctx: &mut PassContext,
) {
    match decl {
        HirDecl::Class(c) => flatten_class(
            c,
            index,
            stats,
            retyped_receivers,
            flattened_inits,
            field_inits,
            ctx,
        ),
        HirDecl::Namespace { members, .. } => {
            for m in members {
                walk_decl(
                    m,
                    index,
                    stats,
                    retyped_receivers,
                    flattened_inits,
                    field_inits,
                    ctx,
                );
            }
        }
        HirDecl::Function(_)
        | HirDecl::TypeAlias { .. }
        | HirDecl::Enum { .. }
        | HirDecl::Global { .. }
        | HirDecl::Interface { .. } => {}
    }
}

fn collect_class_index(decls: &[HirDecl]) -> HashMap<Atom, Rc<HirClass>> {
    let mut index = HashMap::new();
    collect_into(decls, &mut index);
    index
}

fn collect_into(decls: &[HirDecl], index: &mut HashMap<Atom, Rc<HirClass>>) {
    for decl in decls {
        match decl {
            HirDecl::Class(c) => {
                index.insert(c.name.clone(), Rc::new(c.clone()));
            }
            HirDecl::Namespace { members, .. } => collect_into(members, index),
            HirDecl::Function(_)
            | HirDecl::TypeAlias { .. }
            | HirDecl::Enum { .. }
            | HirDecl::Global { .. }
            | HirDecl::Interface { .. } => {}
        }
    }
}

fn merge_field_init(inits: &mut Vec<(Atom, HirExpr)>, name: &Atom, init: &HirExpr) {
    inits.push((name.clone(), init.clone()));
}

fn class_own_inits(
    class: &HirClass,
    own_inits: &HashMap<TypeId, Vec<(Atom, HirExpr)>>,
) -> Vec<(Atom, HirExpr)> {
    let mut out: Vec<(Atom, HirExpr)> = Vec::new();
    for key in [Some(class.ty), class.pre_pass_ty] {
        let Some(inits) = key.and_then(|key| own_inits.get(&key)) else {
            continue;
        };
        for (name, init) in inits {
            merge_field_init(&mut out, name, init);
        }
    }
    out
}

fn build_flattened_field_inits(
    index: &HashMap<Atom, Rc<HirClass>>,
    own_inits: &HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    types: &TypeTable,
    ctx: &mut PassContext,
) -> HashMap<TypeId, Vec<(Atom, HirExpr)>> {
    let mut memo: HashMap<TypeId, Vec<(Atom, HirExpr)>> = HashMap::new();
    for class in index.values() {
        flatten_class_field_inits(
            class,
            index,
            own_inits,
            &mut memo,
            &mut HashSet::new(),
            types,
            ctx,
        );
    }
    memo
}

fn flatten_class_field_inits(
    class: &HirClass,
    index: &HashMap<Atom, Rc<HirClass>>,
    own_inits: &HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    memo: &mut HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    visiting: &mut HashSet<TypeId>,
    types: &TypeTable,
    ctx: &mut PassContext,
) -> Vec<(Atom, HirExpr)> {
    if let Some(cached) = memo.get(&class.ty) {
        return cached.clone();
    }
    if !visiting.insert(class.ty) {
        return class_own_inits(class, own_inits);
    }
    let mut merged: Vec<(Atom, HirExpr)> = Vec::new();
    if let Some(parent) = class.extends.as_ref().and_then(|name| index.get(name)) {
        let parent_inits =
            flatten_class_field_inits(parent, index, own_inits, memo, visiting, types, ctx);
        for (name, init) in &parent_inits {
            merge_field_init(&mut merged, name, init);
        }
    }
    let own = class_own_inits(class, own_inits);
    let mut own_init_names: HashSet<Atom> = HashSet::new();
    for (name, init) in &own {
        own_init_names.insert(name.clone());
        merge_field_init(&mut merged, name, init);
    }
    for field in &class.fields {
        if field.declare {
            continue;
        }
        if own_init_names.contains(&field.name) {
            continue;
        }
        if !merged.iter().any(|(existing, _)| *existing == field.name) {
            continue;
        }
        if !crate::hir_to_mir::nullish::kinds_of_ty(field.ty, types).undefined {
            ctx.error(
                "E0428",
                format!(
                    "the field `{}` of class `{}` is declared without an initializer and overrides \
                     an initializer inherited from a base class, so JavaScript resets it to \
                     `undefined`; this AOT target cannot represent a value that is `undefined` in \
                     the field's declared type. Give the field an initializer, declare it as \
                     optional (`| undefined`), or mark it `declare` to keep the inherited value",
                    field.name.as_str(),
                    class.name.as_str()
                ),
                Span::new(0, 0),
            );
            continue;
        }
        merged.push((field.name.clone(), HirExpr::Undefined(Span::default())));
    }
    visiting.remove(&class.ty);
    memo.insert(class.ty, merged.clone());
    merged
}

fn flatten_class(
    c: &mut HirClass,
    index: &HashMap<Atom, Rc<HirClass>>,
    stats: &mut LowerClassesStats,
    retyped_receivers: &mut HashMap<(TypeId, Atom), TypeId>,
    flattened_inits: &HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    field_inits: &mut HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    ctx: &mut PassContext,
) {
    let extends = match c.extends.clone() {
        Some(e) => e,
        None => return,
    };

    let mut parents = match collect_parents(&extends, c.name.clone(), index, ctx) {
        CollectResult::Ok(p) => p,
        CollectResult::Missing => {
            stats.missing_parents += 1;
            c.extends = None;
            return;
        }
        CollectResult::Cycle => {
            stats.cycles_detected += 1;
            c.extends = None;
            return;
        }
    };

    parents.reverse();

    let merged_inits: Vec<(Atom, HirExpr)> =
        flattened_inits.get(&c.ty).cloned().unwrap_or_default();
    field_inits.insert(c.ty, merged_inits);

    let mut parent_fields: Vec<HirField> = Vec::new();
    for parent in &parents {
        for field in parent.fields.iter().cloned() {
            match parent_fields
                .iter_mut()
                .find(|existing| existing.name == field.name)
            {
                Some(existing) => *existing = field,
                None => parent_fields.push(field),
            }
        }
    }

    let inherited_field_count = parent_fields.len();

    let own_method_names: HashSet<Atom> = c.methods.iter().map(|m| m.name.clone()).collect();

    let mut kept_parent_methods: Vec<HirFunction> = Vec::new();
    let mut taken_names: HashSet<Atom> = own_method_names.clone();
    let mut override_count: usize = 0;

    for parent in parents.iter().rev() {
        for pm in parent.methods.iter().rev() {
            if taken_names.contains(&pm.name) {
                override_count += 1;
                continue;
            }
            taken_names.insert(pm.name.clone());
            kept_parent_methods.push(pm.clone());
        }
    }
    kept_parent_methods.reverse();
    let inherited_receiver_tys: Vec<TypeId> = parents.iter().map(|parent| parent.ty).collect();
    for method in &mut kept_parent_methods {
        let declared_ret = method.ret;
        let rejected_writes = retype_this(method, c.ty, &inherited_receiver_tys);
        report_rejected_receiver_writes(ctx, &c.name, &method.name, rejected_writes);
        if method.ret != declared_ret {
            retyped_receivers.insert((c.ty, method.name.clone()), method.ret);
        }
    }

    let inherited_method_count = kept_parent_methods.len();

    let mut super_ref_sources = kept_parent_methods.clone();
    super_ref_sources.extend(c.methods.iter().cloned());
    let class_name = c.name.clone();
    let (mut super_clones, rewrites) = build_super_method_clones(
        &super_ref_sources,
        c.ty,
        &class_name,
        &parents,
        index,
        retyped_receivers,
        ctx,
    );
    if !rewrites.is_empty() {
        let class_ty = c.ty;
        for method in kept_parent_methods.iter_mut().chain(c.methods.iter_mut()) {
            if let Some(new_ret) = apply_super_alias_rewrites(method, &rewrites) {
                retyped_receivers.insert((class_ty, method.name.clone()), new_ret);
            }
        }
        for clone in &mut super_clones {
            if let Some(new_ret) = apply_super_alias_rewrites(clone, &rewrites) {
                retyped_receivers.insert((class_ty, clone.name.clone()), new_ret);
            }
        }
    }
    c.methods.extend(super_clones);

    let mut merged_fields = parent_fields;
    for field in c.fields.iter().cloned() {
        if let Some(existing) = merged_fields
            .iter_mut()
            .find(|existing| existing.name == field.name)
        {
            *existing = field;
            continue;
        }
        merged_fields.push(field);
    }

    let mut merged_methods = kept_parent_methods;
    merged_methods.extend(c.methods.iter().cloned());

    c.fields = merged_fields;
    c.methods = merged_methods;
    c.extends = None;

    stats.flattened_classes += 1;
    stats.inherited_fields += inherited_field_count;
    stats.inherited_methods += inherited_method_count;
    stats.overridden_methods += override_count;
}

fn build_super_method_clones(
    methods: &[HirFunction],
    class_ty: TypeId,
    class_name: &Atom,
    ancestors: &[Rc<HirClass>],
    index: &HashMap<Atom, Rc<HirClass>>,
    retyped_receivers: &mut HashMap<(TypeId, Atom), TypeId>,
    ctx: &mut PassContext,
) -> (Vec<HirFunction>, SuperAliasRewrites) {
    let declared_members = declared_member_names(class_name, ancestors, index);
    let declared_alias_rets = declared_alias_rets(&declared_members, ancestors, index);
    let duplicate_members = duplicate_member_names(class_name, ancestors, index);
    let mut pending: Vec<Atom> = collect_super_method_refs(
        methods,
        &declared_members,
        &declared_alias_rets,
        &duplicate_members,
    );
    let ancestor_receiver_tys: Vec<TypeId> = ancestors.iter().map(|ancestor| ancestor.ty).collect();
    let mut cloned: HashSet<Atom> = HashSet::new();
    let mut taken_names: HashSet<Atom> = declared_members.clone();
    let mut rewrites = SuperAliasRewrites::default();
    let mut out: Vec<HirFunction> = Vec::new();
    while let Some(name) = pending.pop() {
        if !cloned.insert(name.clone()) {
            continue;
        }
        let Some((owner, method)) = parse_super_method_name(name.as_str()) else {
            continue;
        };
        let Some(owner_class) = index.get(&owner) else {
            ctx.error(
                "P0023",
                format!(
                    "the super alias `{}` names the unknown class `{}`; a super method must be \
                     an instance method of a declared ancestor",
                    name.as_str(),
                    owner.as_str()
                ),
                Span::new(0, 0),
            );
            continue;
        };
        let resolved = owner_class
            .methods
            .iter()
            .find(|m| m.name == method && !method_is_static(m));
        let Some(original) = resolved else {
            let message = if owner_class.methods.iter().any(|m| m.name == method) {
                format!(
                    "the super alias `{}` names the static method `{}.{}`, which has no instance \
                     receiver; a super method must be an instance method with a `this` parameter",
                    name.as_str(),
                    owner.as_str(),
                    method.as_str()
                )
            } else {
                format!(
                    "the super alias `{}` names no instance method `{}.{}`; a super method must \
                     be an instance method of a declared ancestor",
                    name.as_str(),
                    owner.as_str(),
                    method.as_str()
                )
            };
            ctx.error("P0023", message, Span::new(0, 0));
            continue;
        };
        if !ancestors.iter().any(|ancestor| ancestor.name == owner) {
            ctx.error(
                "P0023",
                format!(
                    "the super alias `{}` names the instance method `{}.{}`, but `{}` is not a \
                     declared ancestor of `{}`; a super method must be an instance method of a \
                     declared ancestor",
                    name.as_str(),
                    owner.as_str(),
                    method.as_str(),
                    owner.as_str(),
                    class_name.as_str()
                ),
                Span::new(0, 0),
            );
            continue;
        }
        let mut clone = original.clone();
        let declared_ret = clone.ret;
        let rejected_writes = retype_this(&mut clone, class_ty, &ancestor_receiver_tys);
        report_rejected_receiver_writes(ctx, class_name, &clone.name, rejected_writes);
        let mut clone_name = name.clone();
        if declared_members.contains(&name) {
            clone_name = fresh_super_alias_name(&name, &taken_names);
            rewrites.renames.insert(name.clone(), clone_name.clone());
            rewrites.alias_rets.insert(name.clone(), declared_ret);
        }
        taken_names.insert(clone_name.clone());
        if clone.ret != declared_ret {
            retyped_receivers.insert((class_ty, clone_name.clone()), clone.ret);
            rewrites
                .rets
                .insert(name.clone(), (declared_ret, clone.ret));
            rewrites
                .rets
                .insert(clone_name.clone(), (declared_ret, clone.ret));
            rewrites.alias_rets.insert(name.clone(), declared_ret);
        }
        clone.name = clone_name;
        pending.extend(collect_super_method_refs(
            std::slice::from_ref(&clone),
            &declared_members,
            &declared_alias_rets,
            &duplicate_members,
        ));
        out.push(clone);
    }
    (out, rewrites)
}

fn fresh_super_alias_name(base: &Atom, taken: &HashSet<Atom>) -> Atom {
    let mut suffix: u32 = 2;
    loop {
        let candidate = Atom::from(format!("{}_{}", base.as_str(), suffix));
        if !taken.contains(&candidate) {
            return candidate;
        }
        let Some(next) = suffix.checked_add(1) else {
            return candidate;
        };
        suffix = next;
    }
}

#[derive(Default)]
struct SuperAliasRewrites {
    renames: HashMap<Atom, Atom>,
    rets: HashMap<Atom, (TypeId, TypeId)>,
    alias_rets: HashMap<Atom, TypeId>,
}

impl SuperAliasRewrites {
    fn is_empty(&self) -> bool {
        self.renames.is_empty() && self.rets.is_empty()
    }
}

fn apply_super_alias_rewrites(
    method: &mut HirFunction,
    rewrites: &SuperAliasRewrites,
) -> Option<TypeId> {
    let mut rewriter = SuperAliasRewriter {
        rewrites,
        closure_depth: 0,
        retyped_return: None,
    };
    for stmt in &mut method.body {
        rewriter.visit_stmt_mut(stmt);
    }
    let retyped = rewriter.retyped_return?;
    let mut returns = ReturnTyScan::default();
    for stmt in &method.body {
        returns.visit_stmt(stmt);
    }
    if returns.bare || returns.types.is_empty() {
        return None;
    }
    if !returns.types.iter().all(|ty| *ty == retyped) {
        return None;
    }
    if rewrites
        .rets
        .values()
        .any(|(old, new)| *old == method.ret && *new == retyped)
    {
        method.ret = retyped;
        return Some(retyped);
    }
    None
}

fn validate_retyped_receiver_uses(
    program: &HirProgram,
    retyped_receivers: &HashMap<(TypeId, Atom), TypeId>,
    parents: &HashMap<TypeId, TypeId>,
    types: &TypeTable,
    ctx: &mut PassContext,
) {
    let index = ProgramIndex::collect(&program.declarations);
    let mut check = RetypedReceiverUseCheck {
        retyped_receivers,
        parents,
        types,
        functions: &index.functions,
        classes: &index.classes,
        classes_by_name: &index.classes_by_name,
        current_ret: None,
        errors: Vec::new(),
        flow_errors: Vec::new(),
    };
    for decl in &program.declarations {
        check.check_decl(decl);
    }
    for (class_ty, inits) in &program.class_field_inits {
        let Some(class) = check.classes.get(class_ty) else {
            continue;
        };
        for (name, init) in inits {
            check.check_expr(init, slot_expect(class.field_ty(name)));
        }
    }
    for (message, span) in check.errors {
        ctx.error("E0514", message, span);
    }
    for (message, span) in check.flow_errors {
        ctx.error("E0515", message, span);
    }
}

#[derive(Default)]
struct ProgramIndex {
    functions: HashMap<Atom, Vec<TypeId>>,
    classes: HashMap<TypeId, ClassSig>,
    classes_by_name: HashMap<Atom, TypeId>,
}

#[derive(Default)]
struct ClassSig {
    fields: Vec<(Atom, TypeId)>,
    methods: HashMap<Atom, Vec<TypeId>>,
}

impl ClassSig {
    fn field_ty(&self, name: &Atom) -> Option<TypeId> {
        self.fields
            .iter()
            .find(|(field_name, _)| field_name == name)
            .map(|(_, ty)| *ty)
    }

    fn field_at(&self, index: usize) -> Option<TypeId> {
        self.fields.get(index).map(|(_, ty)| *ty)
    }
}

impl ProgramIndex {
    fn collect(decls: &[HirDecl]) -> Self {
        let mut index = Self::default();
        index.collect_into(decls);
        index
    }

    fn collect_into(&mut self, decls: &[HirDecl]) {
        for decl in decls {
            match decl {
                HirDecl::Function(function) => {
                    let params = function.params.iter().map(|param| param.ty).collect();
                    self.functions.insert(function.name.clone(), params);
                }
                HirDecl::Class(class) => {
                    let fields = class
                        .fields
                        .iter()
                        .map(|field| (field.name.clone(), field.ty))
                        .collect();
                    let methods = class
                        .methods
                        .iter()
                        .map(|method| (method.name.clone(), method_param_tys(method)))
                        .collect();
                    self.classes.insert(class.ty, ClassSig { fields, methods });
                    self.classes_by_name.insert(class.name.clone(), class.ty);
                }
                HirDecl::Namespace { members, .. } => self.collect_into(members),
                HirDecl::TypeAlias { .. }
                | HirDecl::Enum { .. }
                | HirDecl::Global { .. }
                | HirDecl::Interface { .. } => {}
            }
        }
    }
}

fn method_param_tys(method: &HirFunction) -> Vec<TypeId> {
    let skip = usize::from(!method_is_static(method));
    method
        .params
        .iter()
        .skip(skip)
        .map(|param| param.ty)
        .collect()
}

fn retyped_use_message(name: &Atom) -> String {
    format!(
        "the method `{}` returns its receiver, and the generated Rust gives it the subclass type, \
         but this position requires a different type; a subclass and its parent are distinct \
         structs in this AOT target, so the value cannot be used here; bind the result with the \
         subclass type or avoid the receiver-returning method in this position",
        name.as_str()
    )
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum SlotVerdict {
    Accept,
    Reject,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    None,
    Strict,
    Slot(TypeId),
}

#[derive(Default)]
struct ExpectSet {
    list: Vec<Expect>,
}

impl ExpectSet {
    fn insert(&mut self, expect: Expect) {
        if self.list.contains(&Expect::Strict) {
            return;
        }
        if matches!(expect, Expect::Strict) {
            self.list.clear();
            self.list.push(Expect::Strict);
            return;
        }
        if !self.list.contains(&expect) {
            self.list.push(expect);
        }
    }
}

fn slot_expect(ty: Option<TypeId>) -> Expect {
    ty.map_or(Expect::None, Expect::Slot)
}

struct RetypedReceiverUseCheck<'a> {
    retyped_receivers: &'a HashMap<(TypeId, Atom), TypeId>,
    parents: &'a HashMap<TypeId, TypeId>,
    types: &'a TypeTable,
    functions: &'a HashMap<Atom, Vec<TypeId>>,
    classes: &'a HashMap<TypeId, ClassSig>,
    classes_by_name: &'a HashMap<Atom, TypeId>,
    current_ret: Option<TypeId>,
    errors: Vec<(String, Span)>,
    flow_errors: Vec<(String, Span)>,
}

impl RetypedReceiverUseCheck<'_> {
    fn instance_ty(&self, ty: TypeId) -> TypeId {
        match self.types.resolve(ty) {
            Some(Type::Optional { inner, .. }) => self.instance_ty(*inner),
            _ => ty,
        }
    }

    fn receiver_ty(&self, owner: &HirExpr) -> TypeId {
        let base = match owner {
            HirExpr::OptionalChain { base, .. } => base.as_ref(),
            other => other,
        };
        self.instance_ty(base.ty())
    }

    fn retyped_call(&self, expr: &HirExpr) -> Option<(Atom, TypeId)> {
        let HirExpr::Call {
            callee: HirCallee::Indirect(inner),
            ..
        } = expr
        else {
            return None;
        };
        let HirExpr::Field {
            owner, field_name, ..
        } = inner.as_ref()
        else {
            return None;
        };
        let new_ret = *self
            .retyped_receivers
            .get(&(self.receiver_ty(owner), field_name.clone()))?;
        Some((field_name.clone(), new_ret))
    }

    fn slot_verdict(&self, slot: TypeId, new_ret: TypeId) -> SlotVerdict {
        if slot == new_ret {
            return SlotVerdict::Accept;
        }
        match self.types.resolve(slot) {
            None | Some(Type::Error) => SlotVerdict::Unknown,
            Some(Type::Void) => SlotVerdict::Accept,
            Some(Type::Null) => SlotVerdict::Unknown,
            Some(Type::Optional { inner, .. }) => self.slot_verdict(*inner, new_ret),
            Some(Type::Union { variants }) => {
                let mut verdict = SlotVerdict::Unknown;
                for variant in variants {
                    if matches!(self.types.resolve(*variant), Some(Type::Null)) {
                        continue;
                    }
                    match self.slot_verdict(*variant, new_ret) {
                        SlotVerdict::Accept => return SlotVerdict::Accept,
                        SlotVerdict::Reject => verdict = SlotVerdict::Reject,
                        SlotVerdict::Unknown => {}
                    }
                }
                verdict
            }
            Some(_) => SlotVerdict::Reject,
        }
    }

    fn slot_rejects(&self, slot: TypeId, new_ret: TypeId) -> bool {
        self.slot_verdict(slot, new_ret) == SlotVerdict::Reject
    }

    fn unresolved_ty(&self, ty: TypeId) -> bool {
        matches!(self.types.resolve(ty), None | Some(Type::Error))
    }

    fn fn_params(&self, ty: TypeId) -> Option<Vec<TypeId>> {
        match self.types.resolve(ty) {
            Some(Type::Fn { params, .. }) => Some(params.clone()),
            _ => None,
        }
    }

    fn fn_ret(&self, ty: TypeId) -> Option<TypeId> {
        match self.types.resolve(ty) {
            Some(Type::Fn { ret, .. }) => Some(*ret),
            _ => None,
        }
    }

    fn array_element(&self, ty: Option<TypeId>) -> Option<TypeId> {
        match ty.and_then(|ty| self.types.resolve(ty)) {
            Some(Type::Array { element }) => Some(*element),
            _ => None,
        }
    }

    fn indirect_callee_params(&self, inner: &HirExpr) -> Option<Vec<TypeId>> {
        if let Some(params) = self.fn_params(inner.ty()) {
            return Some(params);
        }
        match inner {
            HirExpr::Global { name, .. } => self.functions.get(name).cloned(),
            HirExpr::Field {
                owner, field_name, ..
            } => self
                .classes
                .get(&self.receiver_ty(owner))
                .and_then(|class| class.methods.get(field_name).cloned()),
            _ => None,
        }
    }

    fn callee_params(&self, callee: &HirCallee) -> Option<Vec<TypeId>> {
        match callee {
            HirCallee::Indirect(inner) => self.indirect_callee_params(inner),
            HirCallee::Runtime { ty, .. } => self.fn_params(*ty),
            HirCallee::Function(_) | HirCallee::Closure(_) => None,
        }
    }

    fn call_arg_expectations(&self, callee: &HirCallee, arity: usize) -> Option<Vec<TypeId>> {
        if let HirCallee::Indirect(inner) = callee
            && let HirExpr::Field {
                owner, field_name, ..
            } = inner.as_ref()
            && field_name.as_str() == "push"
            && let Some(Type::Array { element }) = self.types.resolve(owner.ty())
        {
            return Some(vec![*element; arity]);
        }
        self.callee_params(callee)
    }

    fn constructor_params(&self, callee: &HirExpr) -> Option<Vec<TypeId>> {
        let HirExpr::Global { name, .. } = callee else {
            return self.fn_params(callee.ty());
        };
        let ty = self.classes_by_name.get(name)?;
        self.classes
            .get(ty)
            .and_then(|class| class.methods.get(&Atom::from("constructor")).cloned())
    }

    fn struct_field_ty(&self, ty: TypeId, field: FieldId) -> Option<TypeId> {
        self.classes
            .get(&ty)
            .and_then(|class| class.field_at(field.raw() as usize))
    }

    fn object_field_ty(&self, ty: TypeId, field: &ObjectLiteralField) -> Option<TypeId> {
        match field {
            ObjectLiteralField::Property { name, .. } => {
                self.classes.get(&ty).and_then(|class| class.field_ty(name))
            }
            ObjectLiteralField::Spread(_) => None,
        }
    }

    fn check_expr(&mut self, expr: &HirExpr, expect: Expect) {
        let expects = [expect];
        self.check_expr_all(expr, &expects);
    }

    fn check_expr_all(&mut self, expr: &HirExpr, expects: &[Expect]) {
        if let Some((name, new_ret)) = self.retyped_call(expr) {
            let rejects = expects.iter().any(|expect| match *expect {
                Expect::Strict => true,
                Expect::Slot(slot) => self.slot_rejects(slot, new_ret),
                Expect::None => false,
            });
            if rejects {
                self.errors.push((retyped_use_message(&name), expr.span()));
            }
        } else {
            self.check_upcast_flow(expr, expects);
        }
        self.walk_expr(expr, expects);
    }

    fn class_of(&self, ty: TypeId) -> Option<TypeId> {
        match self.types.resolve(ty) {
            Some(Type::Optional { inner, .. }) => self.class_of(*inner),
            _ => self.classes.contains_key(&ty).then_some(ty),
        }
    }

    fn class_name(&self, ty: TypeId) -> String {
        self.classes_by_name
            .iter()
            .find(|(_, class)| **class == ty)
            .map_or_else(|| format!("#{}", ty.raw()), |(name, _)| name.to_string())
    }

    fn contains_retyped_call(&self, expr: &HirExpr) -> bool {
        if self.retyped_call(expr).is_some() {
            return true;
        }
        match expr {
            HirExpr::TypeAssertion { expr, .. }
            | HirExpr::OptionalChain { base: expr, .. }
            | HirExpr::Unary { expr, .. }
            | HirExpr::Await { expr, .. } => self.contains_retyped_call(expr),
            HirExpr::Field { owner, .. } => self.contains_retyped_call(owner),
            HirExpr::Index { owner, index, .. } => {
                self.contains_retyped_call(owner) || self.contains_retyped_call(index)
            }
            HirExpr::Binary { lhs, rhs, .. } => {
                self.contains_retyped_call(lhs) || self.contains_retyped_call(rhs)
            }
            HirExpr::Assignment { value, .. } => self.contains_retyped_call(value),
            HirExpr::CompoundUpdate { target, .. } => self.contains_retyped_call(target),
            HirExpr::Sequence { exprs, .. }
            | HirExpr::ArrayLiteral {
                elements: exprs, ..
            } => exprs.iter().any(|item| self.contains_retyped_call(item)),
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.contains_retyped_call(cond)
                    || self.contains_retyped_call(then_branch)
                    || self.contains_retyped_call(else_branch)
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
            | HirExpr::Call { .. }
            | HirExpr::New { .. }
            | HirExpr::StructLiteral { .. }
            | HirExpr::ObjectLiteral { .. }
            | HirExpr::Closure { .. }
            | HirExpr::Yield { .. }
            | HirExpr::Template { .. }
            | HirExpr::DefaultConstruct { .. }
            | HirExpr::RegExp { .. }
            | HirExpr::BigInt { .. }
            | HirExpr::Import { .. } => false,
        }
    }

    fn check_upcast_flow(&mut self, expr: &HirExpr, expects: &[Expect]) {
        if self.contains_retyped_call(expr) {
            return;
        }
        let Some(actual) = self.class_of(self.instance_ty(expr.ty())) else {
            return;
        };
        for expect in expects {
            let Expect::Slot(slot) = *expect else {
                continue;
            };
            let Some(slot) = self.class_of(self.instance_ty(slot)) else {
                continue;
            };
            if slot == actual || !self.related(actual, slot) {
                continue;
            }
            self.flow_errors.push((
                format!(
                    "a value of class `{}` flows into a place declared as class `{}`: this AOT \
                     target lowers every class to its own Rust struct, so a subclass instance \
                     cannot be stored where the base class (or another subclass) is expected; \
                     construct the value with the declared class, or declare the place with the \
                     subclass type",
                    self.class_name(actual),
                    self.class_name(slot)
                ),
                expr.span(),
            ));
            break;
        }
    }

    fn related(&self, left: TypeId, right: TypeId) -> bool {
        let mut current = left;
        let mut steps = 0;
        while let Some(next) = self.parents.get(&current).copied() {
            if next == right {
                return true;
            }
            current = next;
            steps += 1;
            if steps > 64 {
                return false;
            }
        }
        let mut current = right;
        let mut steps = 0;
        while let Some(next) = self.parents.get(&current).copied() {
            if next == left {
                return true;
            }
            current = next;
            steps += 1;
            if steps > 64 {
                return false;
            }
        }
        false
    }

    fn check_assignment_value(&mut self, target: &HirExpr, value: &HirExpr, outer: &[Expect]) {
        let mut expects = ExpectSet::default();
        let storage = target.ty();
        let temporary = value.ty();
        if self.unresolved_ty(storage) || self.unresolved_ty(temporary) {
            expects.insert(Expect::Strict);
        } else {
            expects.insert(Expect::Slot(temporary));
            expects.insert(Expect::Slot(storage));
        }
        for expect in outer {
            if !matches!(expect, Expect::None) {
                expects.insert(*expect);
            }
        }
        self.check_expr_all(value, &expects.list);
    }

    fn ternary_value_ty(&self, then_branch: &HirExpr, else_branch: &HirExpr, ty: TypeId) -> TypeId {
        if !self.unresolved_ty(ty) {
            return ty;
        }
        let then_ty = then_branch.ty();
        if then_ty == else_branch.ty() {
            then_ty
        } else {
            ty
        }
    }

    fn ternary_branch_expect(&self, expect: Expect, value_ty: TypeId) -> Expect {
        match expect {
            Expect::Strict => Expect::Strict,
            Expect::Slot(slot) if self.slot_rejects(slot, value_ty) => Expect::Strict,
            Expect::None | Expect::Slot(_) if self.unresolved_ty(value_ty) => Expect::Strict,
            Expect::None | Expect::Slot(_) => Expect::Slot(value_ty),
        }
    }

    fn walk_expr(&mut self, expr: &HirExpr, expects: &[Expect]) {
        match expr {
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
            HirExpr::Field { owner, .. } => self.check_expr(owner, Expect::None),
            HirExpr::Index { owner, index, .. } => {
                self.check_expr(owner, Expect::None);
                self.check_expr(index, Expect::None);
            }
            HirExpr::Call { callee, args, .. } => {
                let expected_args = self.call_arg_expectations(callee, args.len());
                for (index, arg) in args.iter().enumerate() {
                    let arg_expected = slot_expect(
                        expected_args
                            .as_ref()
                            .and_then(|params| params.get(index).copied()),
                    );
                    self.check_expr(arg, arg_expected);
                }
                if let HirCallee::Indirect(inner) = callee {
                    self.check_expr(inner, Expect::None);
                }
            }
            HirExpr::Binary { lhs, rhs, .. } => {
                self.check_expr(lhs, Expect::None);
                self.check_expr(rhs, Expect::None);
            }
            HirExpr::Unary { expr, .. } => self.check_expr(expr, Expect::None),
            HirExpr::StructLiteral { ty, fields, .. } => {
                for (field, value) in fields {
                    let field_expected = slot_expect(self.struct_field_ty(*ty, *field));
                    self.check_expr(value, field_expected);
                }
            }
            HirExpr::ObjectLiteral { fields, ty, .. } => {
                for field in fields {
                    let field_expected = slot_expect(self.object_field_ty(*ty, field));
                    self.check_expr(field.value(), field_expected);
                }
            }
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ty,
                ..
            } => {
                self.check_expr(cond, Expect::None);
                let value_ty = self.ternary_value_ty(then_branch, else_branch, *ty);
                let mut branch = ExpectSet::default();
                for expect in expects {
                    branch.insert(self.ternary_branch_expect(*expect, value_ty));
                }
                self.check_expr_all(then_branch, &branch.list);
                self.check_expr_all(else_branch, &branch.list);
            }
            HirExpr::ArrayLiteral { elements, ty, .. } => {
                let mut element = ExpectSet::default();
                for expect in expects {
                    match *expect {
                        Expect::Strict => element.insert(Expect::Strict),
                        Expect::Slot(slot) => element.insert(slot_expect(
                            self.array_element(Some(slot))
                                .or_else(|| self.array_element(Some(*ty))),
                        )),
                        Expect::None => {
                            element.insert(slot_expect(self.array_element(Some(*ty))));
                        }
                    }
                }
                for item in elements {
                    self.check_expr_all(item, &element.list);
                }
            }
            HirExpr::Closure {
                captures, body, ty, ..
            } => {
                for capture in captures {
                    self.check_expr(capture, Expect::None);
                }
                let saved = self.current_ret;
                self.current_ret = self.fn_ret(*ty);
                for stmt in body {
                    self.check_stmt(stmt);
                }
                self.current_ret = saved;
            }
            HirExpr::Await { expr, .. } => self.check_expr(expr, Expect::None),
            HirExpr::Yield { expr, .. } => {
                if let Some(value) = expr {
                    self.check_expr(value, Expect::None);
                }
            }
            HirExpr::Template {
                tag, expressions, ..
            } => {
                if let Some(tag) = tag {
                    self.check_expr(tag, Expect::None);
                }
                for expression in expressions {
                    self.check_expr(expression, Expect::None);
                }
            }
            HirExpr::New { callee, args, .. } => {
                let expected_args = self.constructor_params(callee);
                for (index, arg) in args.iter().enumerate() {
                    let arg_expected = slot_expect(
                        expected_args
                            .as_ref()
                            .and_then(|params| params.get(index).copied()),
                    );
                    self.check_expr(arg, arg_expected);
                }
                self.check_expr(callee, Expect::None);
            }
            HirExpr::OptionalChain { base, .. } => self.check_expr(base, Expect::None),
            HirExpr::TypeAssertion { expr, target, .. } => {
                let mut operand = ExpectSet::default();
                for expect in expects {
                    match *expect {
                        Expect::Strict => operand.insert(Expect::Strict),
                        Expect::None => operand.insert(Expect::Slot(*target)),
                        Expect::Slot(slot) => {
                            operand.insert(Expect::Slot(*target));
                            if slot != *target {
                                operand.insert(Expect::Slot(slot));
                            }
                        }
                    }
                }
                self.check_expr_all(expr, &operand.list);
            }
            HirExpr::Assignment { target, value, .. } => {
                self.check_expr(target, Expect::None);
                self.check_assignment_value(target, value, expects);
            }
            HirExpr::CompoundUpdate { target, rhs, .. } => {
                self.check_expr(target, Expect::None);
                self.check_expr(rhs, Expect::Strict);
            }
            HirExpr::Sequence { exprs, .. } => {
                let last = exprs.len().saturating_sub(1);
                for (index, item) in exprs.iter().enumerate() {
                    if index == last {
                        self.check_expr_all(item, expects);
                    } else {
                        self.check_expr(item, Expect::None);
                    }
                }
            }
            HirExpr::Import { source, .. } => self.check_expr(source, Expect::None),
        }
    }

    fn check_stmt(&mut self, stmt: &HirStmt) {
        match stmt {
            HirStmt::Block(stmts) => {
                for stmt in stmts {
                    self.check_stmt(stmt);
                }
            }
            HirStmt::Let {
                ty,
                init: Some(init),
                ..
            } => self.check_expr(init, Expect::Slot(*ty)),
            HirStmt::Let { init: None, .. } => {}
            HirStmt::Expr { expr } => self.check_expr(expr, Expect::None),
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                self.check_expr(cond, Expect::None);
                self.check_stmt(then);
                if let Some(otherwise) = otherwise {
                    self.check_stmt(otherwise);
                }
            }
            HirStmt::While { cond, body } => {
                self.check_expr(cond, Expect::None);
                self.check_stmt(body);
            }
            HirStmt::DoWhile { body, cond } => {
                self.check_stmt(body);
                self.check_expr(cond, Expect::None);
            }
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                self.check_expr(iter, Expect::None);
                self.check_stmt(body);
            }
            HirStmt::Switch { disc, cases } => {
                self.check_expr(disc, Expect::None);
                for case in cases {
                    if let Some(test) = &case.test {
                        self.check_expr(test, Expect::None);
                    }
                    for stmt in &case.body {
                        self.check_stmt(stmt);
                    }
                }
            }
            HirStmt::Return { value: Some(value) } => {
                let ret = self.current_ret;
                self.check_expr(value, slot_expect(ret));
            }
            HirStmt::Return { value: None } | HirStmt::Break { .. } | HirStmt::Continue { .. } => {}
            HirStmt::Throw { expr } => self.check_expr(expr, Expect::None),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.check_stmt(body);
                if let Some(catch) = catch {
                    self.check_stmt(&catch.body);
                }
                if let Some(finally) = finally {
                    self.check_stmt(finally);
                }
            }
            HirStmt::Decl(decl) => self.check_decl(decl),
        }
    }

    fn check_decl(&mut self, decl: &HirDecl) {
        match decl {
            HirDecl::Function(function) => self.check_function(function),
            HirDecl::Class(class) => {
                for method in &class.methods {
                    self.check_function(method);
                }
            }
            HirDecl::Namespace { members, .. } => {
                for member in members {
                    self.check_decl(member);
                }
            }
            HirDecl::Global {
                init: Some(init), ..
            } => self.check_expr(init, Expect::Strict),
            HirDecl::TypeAlias { .. }
            | HirDecl::Enum { .. }
            | HirDecl::Global { .. }
            | HirDecl::Interface { .. } => {}
        }
    }

    fn check_function(&mut self, function: &HirFunction) {
        let saved = self.current_ret;
        self.current_ret = Some(function.ret);
        for stmt in &function.body {
            self.check_stmt(stmt);
        }
        self.current_ret = saved;
    }
}

#[derive(Default)]
struct ReturnTyScan {
    types: Vec<TypeId>,
    bare: bool,
}

impl Visitor for ReturnTyScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmt::Return { value } = stmt {
            match value {
                Some(value) => self.types.push(value.ty()),
                None => self.bare = true,
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr, HirExpr::Closure { .. }) {
            return;
        }
        walk_expr(self, expr);
    }
}

struct SuperAliasRewriter<'a> {
    rewrites: &'a SuperAliasRewrites,
    closure_depth: usize,
    retyped_return: Option<TypeId>,
}

impl SuperAliasRewriter<'_> {
    fn retyped_alias_call_ty(&self, expr: &HirExpr) -> Option<TypeId> {
        let HirExpr::Call {
            callee: HirCallee::Indirect(inner),
            ty,
            ..
        } = expr
        else {
            return None;
        };
        let HirExpr::Field {
            field_name,
            ty: field_ty,
            ..
        } = inner.as_ref()
        else {
            return None;
        };
        self.rewrites
            .rets
            .get(field_name)
            .filter(|(_, new)| new == field_ty && new == ty)
            .map(|(_, new)| *new)
    }
}

impl VisitorMut for SuperAliasRewriter<'_> {
    fn visit_stmt_mut(&mut self, stmt: &mut HirStmt) {
        if let HirStmt::Let {
            ty,
            init:
                Some(HirExpr::Call {
                    callee,
                    ty: call_ty,
                    ..
                }),
            ..
        } = stmt
            && let HirCallee::Indirect(inner) = callee
            && let HirExpr::Field {
                field_name,
                ty: field_ty,
                ..
            } = inner.as_mut()
            && *call_ty == *field_ty
            && self.rewrites.alias_rets.get(field_name) == Some(field_ty)
            && let Some((old_ret, new_ret)) = self.rewrites.rets.get(field_name).copied()
            && *ty == old_ret
        {
            *ty = new_ret;
        }
        walk_stmt_mut(self, stmt);
        if self.closure_depth == 0
            && let HirStmt::Return { value: Some(value) } = stmt
            && let Some(ty) = self.retyped_alias_call_ty(value)
        {
            self.retyped_return = Some(ty);
        }
    }

    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        if let HirExpr::Call {
            callee: HirCallee::Indirect(inner),
            ty: call_ty,
            ..
        } = expr
            && let HirExpr::Field {
                field_name,
                ty: field_ty,
                ..
            } = inner.as_mut()
            && *call_ty == *field_ty
            && self.rewrites.alias_rets.get(field_name) == Some(field_ty)
        {
            if let Some((_, new_ret)) = self.rewrites.rets.get(field_name).copied() {
                *field_ty = new_ret;
                *call_ty = new_ret;
            }
            if let Some(new_name) = self.rewrites.renames.get(field_name) {
                *field_name = new_name.clone();
            }
        }
        if matches!(expr, HirExpr::Closure { .. }) {
            self.closure_depth += 1;
            walk_expr_mut(self, expr);
            self.closure_depth -= 1;
            return;
        }
        walk_expr_mut(self, expr);
    }
}

fn declared_member_names(
    class_name: &Atom,
    ancestors: &[Rc<HirClass>],
    index: &HashMap<Atom, Rc<HirClass>>,
) -> HashSet<Atom> {
    let mut names = HashSet::new();
    for class in index.get(class_name).into_iter().chain(ancestors.iter()) {
        names.extend(class.fields.iter().map(|field| field.name.clone()));
        names.extend(class.methods.iter().map(|method| method.name.clone()));
    }
    names
}

fn declared_alias_rets(
    declared_members: &HashSet<Atom>,
    ancestors: &[Rc<HirClass>],
    index: &HashMap<Atom, Rc<HirClass>>,
) -> HashMap<Atom, TypeId> {
    let mut rets = HashMap::new();
    for name in declared_members {
        let Some((owner, method)) = parse_super_method_name(name.as_str()) else {
            continue;
        };
        if !ancestors.iter().any(|ancestor| ancestor.name == owner) {
            continue;
        }
        let Some(owner_class) = index.get(&owner) else {
            continue;
        };
        let Some(found) = owner_class
            .methods
            .iter()
            .find(|m| m.name == method && !method_is_static(m))
        else {
            continue;
        };
        rets.insert(name.clone(), found.ret);
    }
    rets
}

fn is_synthetic_super_ref(
    name: &Atom,
    field_ty: TypeId,
    declared_members: &HashSet<Atom>,
    alias_rets: &HashMap<Atom, TypeId>,
    duplicate_members: &HashSet<Atom>,
) -> bool {
    parse_super_method_name(name.as_str()).is_some()
        && !duplicate_members.contains(name)
        && (!declared_members.contains(name)
            || alias_rets.get(name).is_some_and(|ret| *ret == field_ty))
}

fn duplicate_member_names(
    class_name: &Atom,
    ancestors: &[Rc<HirClass>],
    index: &HashMap<Atom, Rc<HirClass>>,
) -> HashSet<Atom> {
    let mut fields = HashSet::new();
    let mut methods = HashSet::new();
    for class in index.get(class_name).into_iter().chain(ancestors.iter()) {
        fields.extend(class.fields.iter().map(|field| field.name.clone()));
        methods.extend(class.methods.iter().map(|method| method.name.clone()));
    }
    fields.intersection(&methods).cloned().collect()
}

fn collect_super_method_refs(
    methods: &[HirFunction],
    declared_members: &HashSet<Atom>,
    alias_rets: &HashMap<Atom, TypeId>,
    duplicate_members: &HashSet<Atom>,
) -> Vec<Atom> {
    struct SuperRefScan<'a> {
        declared_members: &'a HashSet<Atom>,
        alias_rets: &'a HashMap<Atom, TypeId>,
        duplicate_members: &'a HashSet<Atom>,
        found: Vec<Atom>,
    }
    impl Visitor for SuperRefScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match expr {
                HirExpr::Call {
                    callee: HirCallee::Indirect(inner),
                    ty: call_ty,
                    ..
                } => {
                    if let HirExpr::Field {
                        field_name,
                        ty: field_ty,
                        ..
                    } = inner.as_ref()
                        && *call_ty == *field_ty
                        && is_synthetic_super_ref(
                            field_name,
                            *field_ty,
                            self.declared_members,
                            self.alias_rets,
                            self.duplicate_members,
                        )
                    {
                        self.found.push(field_name.clone());
                    }
                }
                HirExpr::Field { field_name, .. }
                    if !self.declared_members.contains(field_name)
                        && parse_super_method_name(field_name.as_str()).is_some() =>
                {
                    self.found.push(field_name.clone());
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = SuperRefScan {
        declared_members,
        alias_rets,
        duplicate_members,
        found: Vec::new(),
    };
    for method in methods {
        for stmt in &method.body {
            scan.visit_stmt(stmt);
        }
    }
    scan.found
}

fn parse_super_method_name(name: &str) -> Option<(Atom, Atom)> {
    let rest = name.strip_prefix("__super_")?;
    let (len_text, after_len) = rest.split_once('_')?;
    let owner_len: usize = len_text.parse().ok()?;
    if owner_len == 0 {
        return None;
    }
    let owner_end = after_len
        .char_indices()
        .nth(owner_len)
        .map_or(after_len.len(), |(index, _)| index);
    let owner = after_len.get(..owner_end)?;
    let method = after_len.get(owner_end..)?.strip_prefix('_')?;
    if method.is_empty() {
        return None;
    }
    Some((Atom::from(owner), Atom::from(method)))
}

fn method_is_static(method: &HirFunction) -> bool {
    method
        .params
        .first()
        .is_none_or(|param| param.name.as_str() != "this")
}

fn retype_this(method: &mut HirFunction, class_ty: TypeId, receiver_tys: &[TypeId]) -> Vec<Span> {
    let Some(this_id) = method
        .params
        .first()
        .filter(|param| param.name.as_str() == "this")
        .map(|param| param.id)
    else {
        return Vec::new();
    };
    let declared_ret = method.ret;
    if let Some(param) = method.params.first_mut() {
        param.ty = class_ty;
    }
    let mut retyper = ThisRetyper {
        class_ty,
        this_id,
        receiver_locals: HashSet::new(),
        rejected_writes: Vec::new(),
        closure_depth: 0,
        saw_value_return: false,
        foreign_return: false,
    };
    for stmt in &mut method.body {
        retyper.visit_stmt_mut(stmt);
    }
    if receiver_tys.contains(&declared_ret) && retyper.returns_only_the_receiver() {
        method.ret = class_ty;
    }
    retyper.rejected_writes
}

fn report_rejected_receiver_writes(
    ctx: &mut PassContext,
    class_name: &Atom,
    method_name: &Atom,
    rejected_writes: Vec<Span>,
) {
    for span in rejected_writes {
        ctx.error(
            "P0024",
            format!(
                "the inherited method `{}.{}` writes a local bound to the receiver with a value \
                 that is not the receiver; the generated Rust represents a subclass and its parent \
                 as distinct structs, so one binding cannot hold both; keep the local bound to the \
                 receiver",
                class_name.as_str(),
                method_name.as_str()
            ),
            span,
        );
    }
}

struct ThisRetyper {
    class_ty: TypeId,
    this_id: LocalId,
    receiver_locals: HashSet<LocalId>,
    rejected_writes: Vec<Span>,
    closure_depth: usize,
    saw_value_return: bool,
    foreign_return: bool,
}

impl ThisRetyper {
    fn is_receiver(&self, expr: &HirExpr) -> bool {
        match expr {
            HirExpr::Local { id, .. } => *id == self.this_id || self.receiver_locals.contains(id),
            HirExpr::Global { name, .. } => name.as_str() == "this",
            HirExpr::TypeAssertion { expr, .. } => self.is_receiver(expr),
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => self.is_receiver(then_branch) && self.is_receiver(else_branch),
            _ => false,
        }
    }

    fn returns_only_the_receiver(&self) -> bool {
        self.saw_value_return && !self.foreign_return
    }
}

impl VisitorMut for ThisRetyper {
    fn visit_stmt_mut(&mut self, stmt: &mut HirStmt) {
        if let HirStmt::Let { id, ty, init, .. } = stmt {
            let bound_to_receiver = init.as_ref().is_some_and(|init| self.is_receiver(init));
            if bound_to_receiver {
                *ty = self.class_ty;
                self.receiver_locals.insert(*id);
            }
        }
        walk_stmt_mut(self, stmt);
        if self.closure_depth == 0 {
            match stmt {
                HirStmt::Return { value: Some(value) } => {
                    self.saw_value_return = true;
                    if !self.is_receiver(value) {
                        self.foreign_return = true;
                    }
                }
                HirStmt::Return { value: None } => self.foreign_return = true,
                _ => {}
            }
        }
    }

    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        match expr {
            HirExpr::Local { id, ty, .. }
                if *id == self.this_id || self.receiver_locals.contains(id) =>
            {
                *ty = self.class_ty;
            }
            HirExpr::Global { name, ty, .. } if name.as_str() == "this" => *ty = self.class_ty,
            HirExpr::TypeAssertion { expr, target, .. } if self.is_receiver(expr) => {
                *target = self.class_ty;
            }
            HirExpr::Assignment {
                target,
                value,
                span,
                ..
            } => {
                if let HirExpr::Local { id, .. } = target.as_ref()
                    && self.receiver_locals.contains(id)
                    && !self.is_receiver(value)
                {
                    self.rejected_writes.push(*span);
                }
            }
            HirExpr::CompoundUpdate {
                target, rhs, span, ..
            } => {
                if let HirExpr::Local { id, .. } = target.as_ref()
                    && self.receiver_locals.contains(id)
                    && !self.is_receiver(rhs)
                {
                    self.rejected_writes.push(*span);
                }
            }
            HirExpr::Closure { captures, body, .. } => {
                self.closure_depth += 1;
                for capture in captures.iter_mut() {
                    self.visit_expr_mut(capture);
                }
                self.visit_block_mut(body);
                self.closure_depth -= 1;
                return;
            }
            _ => {}
        }
        walk_expr_mut(self, expr);
    }
}

fn collect_parents(
    extends: &Atom,
    self_name: Atom,
    index: &HashMap<Atom, Rc<HirClass>>,
    ctx: &mut PassContext,
) -> CollectResult {
    let mut chain: Vec<Rc<HirClass>> = Vec::new();
    let mut current = extends.clone();
    let mut visited: HashSet<Atom> = HashSet::new();
    visited.insert(self_name);

    loop {
        if !visited.insert(current.clone()) {
            ctx.error(
                "P0008",
                format!("class extends cycle through {}", current.as_str()),
                Span::new(0, 0),
            );
            return CollectResult::Cycle;
        }
        let parent = match index.get(&current) {
            Some(p) => Rc::clone(p),
            None => {
                ctx.warning(
                    "P0009",
                    format!(
                        "class extends unknown class {}; the class is lowered without its parent",
                        current.as_str()
                    ),
                    Span::new(0, 0),
                );
                return CollectResult::Missing;
            }
        };
        let next_extends = parent.extends.clone();
        chain.push(parent);
        match next_extends {
            Some(ne) => current = ne,
            None => return CollectResult::Ok(chain),
        }
    }
}
