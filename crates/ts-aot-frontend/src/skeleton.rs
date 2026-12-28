use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use oxc_ast::ast::{Declaration, Expression, Program, Statement, TSType, TSTypeName};
use oxc_span::GetSpan;
use ts_aot_core::{
    Atom, Diagnostic, DiagnosticBag, LocalId, Span as CoreSpan, Type, TypeId, TypeTable,
};
use ts_aot_ir_hir::{
    Completion, HirBinaryOp, HirCallee, HirDecl, HirExport, HirExpr, HirFunction, HirParam,
    HirProgram, HirStmt, HirUnaryOp, Visitor, walk_expr, walk_stmt,
};

use crate::decl::report_calls_of_values_that_are_not_callable;
use crate::scope::{BodyScope, ClosureBody};
use crate::type_resolver::TypeParamMap;
use crate::util::core_span_from_oxc;

const ALIAS_CYCLE_CODE: &str = "E0401";
const UNSUPPORTED_BODY_CODE: &str = "E0500";
pub(crate) const NARROWED_UPDATE_MESSAGE: &str = "a compound update (`x += v`, `x++`) of a narrowed optional variable is only \
     supported as the whole expression of a statement or of a `let`/`const` initializer: inside \
     a larger expression the new value could not be written back to the variable's storage";
pub(crate) struct NarrowedUpdate {
    pub(crate) narrowed_id: LocalId,
    pub(crate) span: oxc_span::Span,
}
const RESERVED_NAME_MAIN_CODE: &str = "E0510";
const RESERVED_NAME_TLA_MAIN_CODE: &str = "E0511";
const RESERVED_NAME_TLA_GENERATED_CODE: &str = "E0512";
pub(crate) const ESCAPING_THIS_CAPTURE_CODE: &str = "E0513";
pub(crate) const ESCAPING_THIS_CAPTURE_MESSAGE: &str = "an arrow function that captures `this` escapes its method here, so it would \
     observe a snapshot copy of the receiver taken when the method was entered instead of the \
     caller's live receiver; call the arrow inside the method, or pass the values it needs in as \
     parameters/arguments";

fn reserved_name_reason(name: &str) -> Option<(&'static str, &'static str)> {
    if name == "main" {
        return Some((RESERVED_NAME_MAIN_CODE, "synthesized entry point"));
    }
    if name == "__ts_aot_tla_main" {
        return Some((RESERVED_NAME_TLA_MAIN_CODE, "mangled TLA main entry name"));
    }
    if is_tla_main_reserved_name(name) {
        return Some((
            RESERVED_NAME_TLA_GENERATED_CODE,
            "generated TLA main name namespace",
        ));
    }
    None
}
const TLA_MAIN_RESERVED_PREFIX: &str = "__tla_main_";
const TLA_MAIN_FIXED_NAME: &str = "__tla_main_0";

pub(crate) fn is_tla_main_reserved_name(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix(TLA_MAIN_RESERVED_PREFIX) else {
        return false;
    };
    !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
}

fn fixed_tla_main_name() -> Atom {
    Atom::from(TLA_MAIN_FIXED_NAME)
}

struct AwaitFinder {
    found: bool,
}

impl Visitor for AwaitFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if matches!(expr, HirExpr::Await { .. }) {
            self.found = true;
            return;
        }
        walk_expr(self, expr);
    }
}

fn body_contains_await(body: &[HirStmt]) -> bool {
    let mut finder = AwaitFinder { found: false };
    for stmt in body {
        if finder.found {
            break;
        }
        finder.visit_stmt(stmt);
    }
    finder.found
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ClassValueFieldBase {
    Local(u32, LocalId),
    Global(Atom),
}

pub(crate) type PendingClassValueFieldRead = (
    TypeId,
    Atom,
    Vec<TypeId>,
    oxc_span::Span,
    Option<ClassValueFieldBase>,
);

pub(crate) type ClassCaptureFields = HashMap<TypeId, Vec<(Atom, Atom, LocalId, TypeId, CoreSpan)>>;

#[derive(Clone, Copy, Default)]
pub(crate) struct ClassValuePoisonFacts {
    pub(crate) definitely_falsy: bool,
    pub(crate) definitely_nullish: bool,
}

pub(crate) const MERGED_CLASS_VALUE_BRANCH: u32 = u32::MAX;

#[derive(Clone, Default)]
pub(crate) struct ClassValuePoisonBases {
    pub(crate) bases: HashMap<ClassValueFieldBase, ClassValuePoisonFacts>,
    pub(crate) fact_depths: HashMap<ClassValueFieldBase, u32>,
    pub(crate) fact_branches: HashMap<ClassValueFieldBase, Option<u32>>,
    pub(crate) unknown_base: bool,
}

#[derive(Clone, Default)]
pub(crate) struct ClassValueFieldState {
    pub(crate) classes: HashMap<TypeId, HashMap<Atom, Vec<TypeId>>>,
    pub(crate) unknown: HashMap<TypeId, HashSet<Atom>>,
    pub(crate) bases: HashMap<TypeId, HashMap<Atom, ClassValuePoisonBases>>,
}

#[derive(Clone, Copy)]
pub(crate) struct ClassValueExit {
    pub(crate) position: usize,
    pub(crate) depth: u32,
    pub(crate) leaves_a_loop: bool,
}

#[derive(Default)]
pub(crate) struct ClassValueLoopFrame {
    pub(crate) breakable: u32,
    pub(crate) exits: Vec<ClassValueExit>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchCaseEventKind {
    Use,
    Decl,
    VarDecl,
}

#[derive(Clone)]
pub(crate) struct SwitchCaseEvent {
    pub(crate) local: LocalId,
    pub(crate) kind: SwitchCaseEventKind,
    pub(crate) name: Option<Atom>,
    pub(crate) shadowed: Option<LocalId>,
}

#[derive(Default)]
pub(crate) struct SwitchCaseFrame {
    pub(crate) scope_depth: usize,
    pub(crate) current: usize,
    pub(crate) outer: HashMap<Atom, LocalId>,
    pub(crate) events: Vec<Vec<SwitchCaseEvent>>,
}

#[derive(Default)]
pub(crate) struct ClassValueBranchFrame {
    pub(crate) start: usize,
    pub(crate) breakable: u32,
    pub(crate) exits: Vec<ClassValueExit>,
}

#[derive(Default)]
pub(crate) struct ClassValueBranchRecord {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) exits: Vec<ClassValueExit>,
}

pub(crate) fn state_holds_class_value(
    state: &ClassValueFieldState,
    owner_ty: TypeId,
    field: &Atom,
    base: &ClassValueFieldBase,
) -> bool {
    if state
        .unknown
        .get(&owner_ty)
        .is_some_and(|fields| fields.contains(field))
    {
        return false;
    }
    if state
        .classes
        .get(&owner_ty)
        .and_then(|fields| fields.get(field))
        .is_none_or(Vec::is_empty)
    {
        return false;
    }
    state
        .bases
        .get(&owner_ty)
        .and_then(|fields| fields.get(field))
        .is_none_or(|bases| !bases.unknown_base && !bases.bases.contains_key(base))
}

impl ClassValuePoisonBases {
    pub(crate) fn merge(&mut self, other: &Self) {
        self.unknown_base |= other.unknown_base;
        for (base, facts) in &other.bases {
            if let Some(existing) = self.bases.get_mut(base) {
                existing.definitely_falsy &= facts.definitely_falsy;
                existing.definitely_nullish &= facts.definitely_nullish;
            } else {
                self.bases.insert(base.clone(), *facts);
            }
        }
        for (base, depth) in &other.fact_depths {
            if let Some(existing) = self.fact_depths.get_mut(base) {
                *existing = (*existing).min(*depth);
            } else {
                self.fact_depths.insert(base.clone(), *depth);
            }
        }
        for (base, branch) in &other.fact_branches {
            if let Some(existing) = self.fact_branches.get_mut(base) {
                if *existing != *branch {
                    *existing = Some(MERGED_CLASS_VALUE_BRANCH);
                }
            } else {
                self.fact_branches
                    .insert(base.clone(), Some(MERGED_CLASS_VALUE_BRANCH));
            }
        }
    }

    fn established_branch_reaches(&self, base: &ClassValueFieldBase, active: &[u32]) -> bool {
        match self.fact_branches.get(base).copied().flatten() {
            None => true,
            Some(branch) => active.is_empty() || active.contains(&branch),
        }
    }

    pub(crate) fn restorable(
        &self,
        constraint: ClassValuePoisonConstraint,
        depth: u32,
        active_branches: &[u32],
    ) -> bool {
        if self.unknown_base {
            return constraint == ClassValuePoisonConstraint::Always;
        }
        let requires_dominance = constraint == ClassValuePoisonConstraint::Always;
        self.bases.iter().all(|(base, facts)| {
            let established = self.fact_depths.get(base).copied().unwrap_or(0);
            depth <= established
                && (!requires_dominance || self.established_branch_reaches(base, active_branches))
                && constraint.holds(*facts)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassValuePoisonConstraint {
    Always,
    DefinitelyFalsy,
    DefinitelyNullish,
}

impl ClassValuePoisonConstraint {
    fn holds(self, facts: ClassValuePoisonFacts) -> bool {
        match self {
            Self::Always => true,
            Self::DefinitelyFalsy => facts.definitely_falsy,
            Self::DefinitelyNullish => facts.definitely_nullish,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ClassValuePoisonWrite {
    pub(crate) owner_ty: TypeId,
    pub(crate) field: Atom,
    pub(crate) base: ClassValueFieldBase,
    pub(crate) facts: ClassValuePoisonFacts,
    pub(crate) plain_assign: bool,
    pub(crate) depth: u32,
    pub(crate) holds_class_value: bool,
    pub(crate) branch: Option<u32>,
}

#[derive(Clone)]
pub(crate) struct StaticMethodCapture {
    pub(crate) source: Atom,
    pub(crate) local: LocalId,
    pub(crate) body_id: u32,
    pub(crate) ty: TypeId,
}

#[derive(Clone)]
pub(crate) struct PrivateMember {
    pub(crate) lowered: Atom,
    pub(crate) is_static: bool,
    pub(crate) brand_is_field: bool,
}

pub(crate) struct PrivateClassFrame {
    pub(crate) ty: TypeId,
    pub(crate) class_name: Atom,
    pub(crate) members: HashMap<Atom, PrivateMember>,
}

pub(crate) fn rust_ident_escape(raw: &str) -> String {
    ts_aot_core::escape_rust_ident(raw)
}

pub(crate) fn private_member_hir_name(class_ty: TypeId, name: &str) -> Atom {
    Atom::from(format!(
        "__ps_{}_{}",
        class_ty.raw(),
        rust_ident_escape(name)
    ))
}

#[derive(Clone)]
pub(crate) struct LocalGeneratorAlias {
    pub(crate) lifted: Atom,
    pub(crate) call_ty: TypeId,
    pub(crate) fn_ty: TypeId,
}

#[derive(Clone)]
pub(crate) struct CaptureRecord {
    pub(crate) binding: LocalId,
    pub(crate) source: Atom,
    pub(crate) span: CoreSpan,
    pub(crate) construction_only: bool,
    pub(crate) mutable_reference: bool,
}

#[derive(Default)]
pub(crate) struct CaptureCheckFrame {
    pub(crate) captures: Vec<CaptureRecord>,
    pub(crate) inherited: Vec<(Atom, CoreSpan)>,
}

pub(crate) struct PendingClosureCaptures {
    pub(crate) enclosing_body_id: u32,
    pub(crate) closure_depth: u32,
    pub(crate) enclosing_bindings: HashMap<String, (LocalId, TypeId)>,
    pub(crate) required: Vec<(LocalId, TypeId, CoreSpan)>,
}

impl PendingClosureCaptures {
    pub(crate) fn require(&mut self, local: LocalId, ty: TypeId, span: CoreSpan) {
        if self.required.iter().any(|(id, _, _)| *id == local) {
            return;
        }
        self.required.push((local, ty, span));
    }
}

impl CaptureCheckFrame {
    pub(crate) fn record(&mut self, record: CaptureRecord) {
        if let Some(entry) = self
            .captures
            .iter_mut()
            .find(|entry| entry.binding.raw() == record.binding.raw())
        {
            entry.construction_only = entry.construction_only && record.construction_only;
            return;
        }
        self.captures.push(record);
    }

    pub(crate) fn inherit(&mut self, source: Atom, span: CoreSpan) {
        if self
            .inherited
            .iter()
            .any(|(name, _)| name.as_str() == source.as_str())
        {
            return;
        }
        self.inherited.push((source, span));
    }
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct SkeletonBuilder {
    pub(crate) source_len: u32,
    pub(crate) next_generic_param: u32,
    pub(crate) next_anon_class_id: u32,
    pub(crate) next_closure_id: u32,
    pub(crate) next_class_struct_id: u32,
    pub(crate) resolved_aliases: HashMap<String, TypeId>,
    pub(crate) class_types: HashMap<String, TypeId>,
    pub(crate) class_value_globals: HashMap<String, Vec<TypeId>>,
    pub(crate) module_lets: HashSet<String>,
    pub(crate) module_vars: HashSet<String>,
    pub(super) mutable_locals: HashSet<(u32, LocalId)>,
    pub(super) pending_class_value_global_reads: Vec<PendingGlobalRead>,
    pub(super) pending_global_receiver_calls: Vec<PendingGlobalReceiverCall>,
    pub(super) unknown_class_value_globals: HashSet<String>,
    pub(super) unknown_class_value_locals: HashMap<LocalId, String>,
    pub(super) capture_class_values: Vec<HashMap<String, CaptureClassValue>>,
    pub(super) pending_capture_class_value_reads: Vec<Vec<PendingCaptureRead>>,
    pub(super) loop_frames: Vec<Vec<PendingLoopRead>>,
    pub(super) module_init_depth: u32,
    pub(crate) class_value_locals: HashMap<ts_aot_core::LocalId, Vec<TypeId>>,
    pub(crate) class_value_fields: HashMap<TypeId, HashMap<Atom, Vec<TypeId>>>,
    pub(crate) class_value_field_initials: HashMap<TypeId, HashMap<Atom, Vec<TypeId>>>,
    pub(crate) unknown_class_value_fields: HashMap<TypeId, HashSet<Atom>>,
    pub(crate) fresh_field_bases: HashSet<ClassValueFieldBase>,
    pub(crate) fresh_field_classes: HashMap<(ClassValueFieldBase, TypeId, Atom), Vec<TypeId>>,
    pub(crate) class_value_field_poison_bases:
        HashMap<TypeId, HashMap<Atom, ClassValuePoisonBases>>,
    pub(crate) class_value_poison_writes: Vec<ClassValuePoisonWrite>,
    pub(crate) class_value_exits: Vec<ClassValueExit>,
    pub(crate) class_value_loop_frames: Vec<ClassValueLoopFrame>,
    pub(super) constant_int_locals: HashMap<LocalId, i128>,
    pub(crate) switch_case_frames: Vec<SwitchCaseFrame>,
    pub(crate) class_value_branch_frames: Vec<ClassValueBranchFrame>,
    pub(crate) class_value_branch_records: Vec<ClassValueBranchRecord>,
    pub(crate) class_value_branch_ids: Vec<u32>,
    pub(crate) class_value_breakable_depth: u32,
    pub(crate) next_class_value_branch_id: u32,
    pub(crate) class_value_poisoned_locals: HashMap<(u32, LocalId), ClassValuePoisonFacts>,
    pub(crate) class_value_poisoned_globals: HashMap<String, ClassValuePoisonFacts>,
    pub(super) pending_class_value_field_reads: Vec<PendingClassValueFieldRead>,
    pub(crate) class_value_tags: HashMap<TypeId, i64>,
    pub(crate) is_generator_stack: Vec<bool>,
    pub(crate) type_param_stack: Vec<TypeParamMap>,
    pub(crate) in_static_method: bool,
    pub(crate) current_super_class: Option<Atom>,
    pub(crate) module: bool,
    pub(crate) static_field_globals: HashMap<TypeId, HashMap<Atom, (Atom, TypeId)>>,
    pub(crate) declared_static_fields: HashMap<TypeId, HashMap<Atom, TypeId>>,
    pub(crate) module_static_class_types: HashSet<TypeId>,
    pub(crate) static_method_globals: HashMap<TypeId, HashMap<Atom, (Atom, TypeId, TypeId)>>,
    pub(crate) static_method_captures: HashMap<Atom, Vec<StaticMethodCapture>>,
    pub(crate) pending_static_captures: HashMap<(TypeId, Atom), Vec<(Atom, StaticMethodCapture)>>,
    pub(crate) capture_check_frames: Vec<CaptureCheckFrame>,
    pub(crate) class_capture_fields: ClassCaptureFields,
    pub(crate) class_decl_body: HashMap<TypeId, u32>,
    pub(crate) pending_closure_captures: Vec<PendingClosureCaptures>,
    pub(crate) body_depth: u32,
    pub(super) in_callee_position: bool,
    pub(crate) strict: bool,
    pub(crate) tla_main_body: Vec<TlaMainItem>,
    pub(crate) tla_main_name: Atom,
    pub(crate) tla_top_level_scope: BodyScope,
    pub(super) top_level_function_spans: HashMap<Atom, CoreSpan>,
    pub(super) narrowed_stack: Vec<HashMap<LocalId, (LocalId, TypeId)>>,
    pub(super) captured_stack: Vec<HashSet<LocalId>>,
    pub(super) declared_names_stack: Vec<HashSet<String>>,
    pub(super) generator_alias_stack: Vec<HashMap<String, LocalGeneratorAlias>>,
    pub(super) suppress_narrowing: u32,
    pub(super) conditional_depth: u32,
    pub(super) try_body_skips: Option<bool>,
    pub(super) own_statement_expr: bool,
    pub(super) pending_narrowed_updates: Vec<NarrowedUpdate>,
    pub(crate) array_literal_hints: HashMap<u32, TypeId>,
    pub(super) pending_fn_param_hints: Option<crate::param_infer::ParamHints>,
    pub(super) provable_array_facts: HashMap<ts_aot_core::LocalId, ProvableArrayFact>,
    pub(super) module_global_writes: crate::stmt::ModuleGlobalWrites,
    pub(crate) class_method_rets: HashMap<(TypeId, Atom, bool), TypeId>,
    pub(crate) class_accessor_names: HashMap<TypeId, HashSet<Atom>>,
    pub(crate) private_class_stack: Vec<PrivateClassFrame>,
    pub(super) hoisted_fn_decls: Vec<Vec<HirStmt>>,
    pub(super) current_class_ty: Option<TypeId>,
    pub(super) current_class_own_methods: Vec<Atom>,
    pub(super) this_local_stack: Vec<Option<LocalId>>,
    pub(super) this_capture_locals: Vec<HashSet<LocalId>>,
    pub(super) rust_scope_depth: u32,
    pub(crate) namespace_scopes: HashMap<String, HashMap<String, NamespaceBinding>>,
    pub(crate) namespace_aliases: HashMap<String, TypeId>,
    pub(crate) namespace_stack: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct NamespaceBinding {
    pub(crate) global: Atom,
    pub(crate) ty: TypeId,
    pub(crate) class_ty: Option<TypeId>,
    pub(crate) exported: bool,
}

pub(crate) struct SkeletonEnv<'b> {
    pub(crate) types: &'b mut TypeTable,
    pub(crate) diagnostics: &'b mut DiagnosticBag,
    pub(crate) program: &'b mut HirProgram,
    pub(crate) next_destructured_id: Cell<u32>,
    pub(crate) destructured_temp_ids: HashSet<(u32, LocalId)>,
    pub(crate) capture_types: Vec<HashMap<String, TypeId>>,
}

impl SkeletonEnv<'_> {
    pub(crate) fn capture_type(&self, name: &str) -> Option<TypeId> {
        self.capture_types
            .iter()
            .rev()
            .find_map(|frame| frame.get(name).copied())
    }
}

impl SkeletonEnv<'_> {
    pub(crate) fn error_ty(&mut self) -> TypeId {
        self.types.intern(&Type::Error)
    }

    pub(crate) fn bigint_ty(&mut self) -> TypeId {
        self.types.intern(&Type::BigInt)
    }

    pub(crate) fn record_export(&mut self, name: &str) {
        self.program.exports.push(HirExport {
            name: Atom::from(name),
            alias: None,
        });
    }

    pub(crate) fn report_unwalked(&mut self, message: &str, span: oxc_span::Span) {
        self.diagnostics.push(Diagnostic::warning(
            UNSUPPORTED_BODY_CODE,
            message,
            core_span_from_oxc(span),
        ));
    }

    pub(crate) fn report_narrowed_update(&mut self, span: oxc_span::Span) {
        self.report_unsupported(UNSUPPORTED_BODY_CODE, NARROWED_UPDATE_MESSAGE, span);
    }
}

pub(crate) enum TlaMainItem {
    Expr(HirExpr),
    Stmt(HirStmt),
}

pub(crate) struct ProvableArrayFact {
    pub(crate) presence: Vec<bool>,
    pub(crate) body_id: u32,
}

pub(crate) struct ProvableArrayFacts<'a> {
    pub(crate) facts: &'a HashMap<ts_aot_core::LocalId, ProvableArrayFact>,
    pub(crate) in_loop: bool,
    pub(crate) module_writes: &'a crate::stmt::ModuleGlobalWrites,
    pub(crate) read_order: Option<usize>,
}

pub(super) struct PendingGlobalRead {
    pub(super) name: String,
    pub(super) seen: Vec<TypeId>,
    pub(super) span: oxc_span::Span,
}

pub(super) const INDEX_PATH_COMPONENT: &str = "[]";

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum ReceiverRef {
    Global(String),
    StaticField {
        class: String,
        field: String,
    },
    Path {
        root: String,
        root_id: LocalId,
        body_id: u32,
        fields: Vec<String>,
    },
}

impl ReceiverRef {
    pub(super) fn describe(&self) -> String {
        match self {
            ReceiverRef::Global(name) => name.clone(),
            ReceiverRef::StaticField { class, field } => format!("{class}.{field}"),
            ReceiverRef::Path { root, fields, .. } if fields.is_empty() => root.clone(),
            ReceiverRef::Path { root, fields, .. } => format!("{root}.{}", fields.join(".")),
        }
    }

    fn root_local(&self) -> Option<LocalId> {
        match self {
            ReceiverRef::Path { root_id, .. } => Some(*root_id),
            ReceiverRef::Global(_) | ReceiverRef::StaticField { .. } => None,
        }
    }

    fn path_fields(&self) -> Option<&[String]> {
        match self {
            ReceiverRef::Path { fields, .. } => Some(fields.as_slice()),
            ReceiverRef::Global(_) | ReceiverRef::StaticField { .. } => None,
        }
    }
}

pub(super) struct PendingGlobalReceiverCall {
    pub(super) receiver: ReceiverRef,
    pub(super) owner_ty: TypeId,
    pub(super) method: String,
    pub(super) direct_write: bool,
    pub(super) opaque: bool,
    pub(super) call_sites: Vec<ReceiverCallSite>,
    pub(super) arg_bindings: Vec<ArgumentBody>,
    pub(super) span: oxc_span::Span,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum ReceiverCallTarget {
    Function(String),
    Method(TypeId, String),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum ArgumentBody {
    Closures(Vec<(ClosureBody, bool)>),
    Function(String),
    Method(TypeId, String),
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct ReceiverCallSite {
    pub(super) target: ReceiverCallTarget,
    pub(super) args: Vec<ArgumentBody>,
    pub(super) owner_path: Option<Vec<String>>,
}

pub(crate) fn may_hold_a_callable(init: &HirExpr) -> bool {
    !matches!(
        init,
        HirExpr::Unit(_)
            | HirExpr::Bool(..)
            | HirExpr::Int(..)
            | HirExpr::Float(..)
            | HirExpr::String(..)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::BigInt { .. }
            | HirExpr::RegExp { .. }
            | HirExpr::ArrayLiteral { .. }
            | HirExpr::ObjectLiteral { .. }
            | HirExpr::StructLiteral { .. }
            | HirExpr::New { .. }
            | HirExpr::DefaultConstruct { .. }
    )
}

pub(crate) fn closure_bodies_of(expr: &HirExpr) -> Option<Vec<ClosureBody>> {
    fn collect(expr: &HirExpr, out: &mut Vec<ClosureBody>) -> bool {
        match expr {
            HirExpr::Closure { params, body, .. } => {
                out.push(ClosureBody {
                    params: params.clone(),
                    body: body.clone(),
                });
                true
            }
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => {
                let then_ok = collect(then_branch, out);
                let else_ok = collect(else_branch, out);
                then_ok && else_ok
            }
            _ => false,
        }
    }
    let mut out = Vec::new();
    collect(expr, &mut out).then_some(out)
}

fn merge_argument_bodies(left: ArgumentBody, right: ArgumentBody) -> ArgumentBody {
    match (left, right) {
        (ArgumentBody::Closures(mut left), ArgumentBody::Closures(right)) => {
            left.extend(right);
            ArgumentBody::Closures(left)
        }
        (ArgumentBody::Function(left), ArgumentBody::Function(right)) if left == right => {
            ArgumentBody::Function(left)
        }
        (ArgumentBody::Method(left_ty, left), ArgumentBody::Method(right_ty, right))
            if left_ty == right_ty && left == right =>
        {
            ArgumentBody::Method(left_ty, left)
        }
        _ => ArgumentBody::Unknown,
    }
}

pub(super) struct ReceiverWriteScan<'c> {
    pub(super) receiver: ReceiverRef,
    pub(super) direct_write: bool,
    pub(super) opaque: bool,
    pub(super) call_sites: Vec<ReceiverCallSite>,
    local_closures: HashMap<LocalId, Vec<ClosureBody>>,
    local_aliases: HashMap<LocalId, Vec<ReceiverCallTarget>>,
    unknown_locals: HashSet<LocalId>,
    expanded_locals: HashSet<(LocalId, Vec<ArgumentBody>)>,
    caller_bodies: HashMap<LocalId, Vec<ClosureBody>>,
    class_types: &'c HashMap<String, TypeId>,
    shadowed_locals: HashMap<String, Option<TypeId>>,
    this_local: Option<LocalId>,
    this_place: Option<Vec<String>>,
    root_in_scope: bool,
}

impl<'c> ReceiverWriteScan<'c> {
    pub(super) fn new(
        receiver: ReceiverRef,
        local_closures: HashMap<LocalId, Vec<ClosureBody>>,
        class_types: &'c HashMap<String, TypeId>,
        shadowed_locals: HashMap<String, Option<TypeId>>,
    ) -> Self {
        let caller_bodies = local_closures
            .iter()
            .map(|(id, bodies)| (*id, bodies.clone()))
            .collect();
        Self {
            receiver,
            direct_write: false,
            opaque: false,
            call_sites: Vec::new(),
            local_closures,
            local_aliases: HashMap::new(),
            unknown_locals: HashSet::new(),
            expanded_locals: HashSet::new(),
            caller_bodies,
            class_types,
            shadowed_locals,
            this_local: None,
            this_place: None,
            root_in_scope: false,
        }
    }

    pub(super) fn enter_receiver_scope(
        &mut self,
        this_local: Option<LocalId>,
        this_place: Option<Vec<String>>,
        root_in_scope: bool,
    ) {
        self.this_local = this_local;
        self.this_place = this_place;
        self.root_in_scope = root_in_scope;
    }

    pub(super) fn enter_method(&mut self, params: &[HirParam], place: Option<Vec<String>>) {
        let this_local = params
            .iter()
            .find(|param| param.name.as_str() == "this")
            .map(|param| param.id);
        self.enter_receiver_scope(this_local, place, false);
    }

    fn forget_expansions(&mut self, id: LocalId) {
        self.expanded_locals.retain(|(local, ..)| *local != id);
    }

    fn reset_local(&mut self, id: LocalId) {
        self.local_closures.remove(&id);
        self.local_aliases.remove(&id);
        self.caller_bodies.remove(&id);
        self.forget_expansions(id);
        self.unknown_locals.remove(&id);
    }

    fn poison_local(&mut self, id: LocalId) {
        self.reset_local(id);
        self.unknown_locals.insert(id);
    }

    fn add_local_closure(&mut self, id: LocalId, body: ClosureBody) {
        if self.unknown_locals.contains(&id) {
            return;
        }
        let bodies = self.local_closures.entry(id).or_default();
        if !bodies.contains(&body) {
            bodies.push(body);
        }
        self.forget_expansions(id);
    }

    fn add_caller_body(&mut self, id: LocalId, body: ClosureBody) {
        let bodies = self.caller_bodies.entry(id).or_default();
        if !bodies.contains(&body) {
            bodies.push(body);
        }
    }

    fn remove_caller_body(&mut self, id: LocalId, body: &ClosureBody) {
        if let Some(bodies) = self.caller_bodies.get_mut(&id) {
            bodies.retain(|existing| existing != body);
        }
    }

    fn is_caller_body(&self, id: LocalId, body: &ClosureBody) -> bool {
        self.caller_bodies
            .get(&id)
            .is_some_and(|bodies| bodies.contains(body))
    }

    fn add_local_alias(&mut self, id: LocalId, target: ReceiverCallTarget) {
        if self.unknown_locals.contains(&id) {
            return;
        }
        let aliases = self.local_aliases.entry(id).or_default();
        if !aliases.contains(&target) {
            aliases.push(target);
        }
        self.forget_expansions(id);
    }

    fn bind_local(&mut self, id: LocalId, arg: &ArgumentBody) {
        match arg {
            ArgumentBody::Closures(bodies) => {
                for (body, caller_origin) in bodies {
                    self.add_local_closure(id, body.clone());
                    if *caller_origin {
                        self.add_caller_body(id, body.clone());
                    } else {
                        self.remove_caller_body(id, body);
                    }
                }
            }
            ArgumentBody::Function(name) => {
                self.caller_bodies.remove(&id);
                self.add_local_alias(id, ReceiverCallTarget::Function(name.clone()));
            }
            ArgumentBody::Method(ty, name) => {
                self.caller_bodies.remove(&id);
                self.add_local_alias(id, ReceiverCallTarget::Method(*ty, name.clone()));
            }
            ArgumentBody::Unknown => self.poison_local(id),
        }
        self.forget_expansions(id);
    }

    pub(super) fn bind_params(&mut self, params: &[HirParam], args: &[ArgumentBody]) {
        for (param, arg) in params
            .iter()
            .filter(|param| param.name.as_str() != "this")
            .zip(args)
        {
            self.bind_local(param.id, arg);
        }
    }

    fn is_class_type(&self, ty: TypeId) -> bool {
        self.class_types.values().any(|class_ty| *class_ty == ty)
    }

    fn owner_type(&self, owner: &HirExpr) -> Option<TypeId> {
        if let HirExpr::Global { name, .. } = owner {
            if let Some(shadowed) = self.shadowed_locals.get(name.as_str()) {
                return shadowed.filter(|ty| self.is_class_type(*ty));
            }
            if let Some(class_ty) = self.class_types.get(name.as_str()) {
                let node_ty = owner.ty();
                if node_ty != *class_ty && self.is_class_type(node_ty) {
                    return Some(node_ty);
                }
                return Some(*class_ty);
            }
        }
        Some(owner.ty())
    }

    pub(super) fn argument_body(&self, expr: &HirExpr) -> ArgumentBody {
        match expr {
            HirExpr::Closure { params, body, .. } => ArgumentBody::Closures(vec![(
                ClosureBody {
                    params: params.clone(),
                    body: body.clone(),
                },
                self.root_in_scope,
            )]),
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => merge_argument_bodies(
                self.argument_body(then_branch),
                self.argument_body(else_branch),
            ),
            HirExpr::Binary {
                op: HirBinaryOp::And | HirBinaryOp::Or | HirBinaryOp::Coalesce,
                lhs,
                rhs,
                ..
            } => merge_argument_bodies(self.argument_body(lhs), self.argument_body(rhs)),
            HirExpr::TypeAssertion { expr, .. } => self.argument_body(expr),
            HirExpr::Local { id, .. } => {
                if self.unknown_locals.contains(id) {
                    return ArgumentBody::Unknown;
                }
                let bodies = self.local_closures.get(id);
                let aliases = self.local_aliases.get(id);
                match (bodies, aliases) {
                    (Some(bodies), None) => ArgumentBody::Closures(
                        bodies
                            .iter()
                            .map(|body| (body.clone(), self.is_caller_body(*id, body)))
                            .collect(),
                    ),
                    (None, Some(aliases)) if aliases.len() == 1 => match &aliases[0] {
                        ReceiverCallTarget::Function(name) => ArgumentBody::Function(name.clone()),
                        ReceiverCallTarget::Method(ty, name) => {
                            ArgumentBody::Method(*ty, name.clone())
                        }
                    },
                    _ => ArgumentBody::Unknown,
                }
            }
            HirExpr::Global { name, .. } => ArgumentBody::Function(name.as_str().to_owned()),
            HirExpr::Field {
                owner, field_name, ..
            } => match self.owner_type(owner) {
                Some(ty) => ArgumentBody::Method(ty, field_name.as_str().to_owned()),
                None => ArgumentBody::Unknown,
            },
            _ => ArgumentBody::Unknown,
        }
    }

    fn argument_bodies(&self, args: &[HirExpr]) -> Vec<ArgumentBody> {
        args.iter().map(|arg| self.argument_body(arg)).collect()
    }

    fn push_call_site(
        &mut self,
        target: ReceiverCallTarget,
        args: &[HirExpr],
        owner_path: Option<Vec<String>>,
    ) {
        let bindings = self.argument_bodies(args);
        let owner_path = owner_path.filter(|path| {
            self.receiver
                .path_fields()
                .is_some_and(|fields| path.len() <= fields.len())
        });
        self.call_sites.push(ReceiverCallSite {
            target,
            args: bindings,
            owner_path,
        });
    }

    fn place_fields(&self, place: &HirExpr) -> Option<Vec<String>> {
        match place {
            HirExpr::Local { id, .. }
                if self.root_in_scope && Some(*id) == self.receiver.root_local() =>
            {
                Some(Vec::new())
            }
            HirExpr::Local { id, .. } if Some(*id) == self.this_local => self.this_place.clone(),
            HirExpr::Field {
                owner, field_name, ..
            } => {
                let mut fields = self.place_fields(owner)?;
                fields.push(field_name.as_str().to_owned());
                Some(fields)
            }
            HirExpr::Index { owner, .. } => {
                let mut fields = self.place_fields(owner)?;
                fields.push(INDEX_PATH_COMPONENT.to_owned());
                Some(fields)
            }
            _ => None,
        }
    }

    fn writes_receiver(&self, target: &HirExpr) -> bool {
        match (&self.receiver, target) {
            (ReceiverRef::Global(name), HirExpr::Global { name: target, .. }) => {
                target.as_str() == name
            }
            (
                ReceiverRef::StaticField { class, field },
                HirExpr::Field {
                    owner, field_name, ..
                },
            ) => {
                field_name.as_str() == field
                    && matches!(owner.as_ref(), HirExpr::Global { name, .. } if name.as_str() == class)
            }
            (ReceiverRef::Path { fields, .. }, _) => {
                let Some(written) = self.place_fields(target) else {
                    return false;
                };
                fields.starts_with(&written)
            }
            _ => false,
        }
    }
}

impl Visitor for ReceiverWriteScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmt::Let { id, init, .. } = stmt {
            match init {
                Some(HirExpr::Local { id: source, .. }) => {
                    let bodies = self.local_closures.get(source).cloned();
                    let aliases = self.local_aliases.get(source).cloned();
                    let unknown = self.unknown_locals.contains(source);
                    let caller_bodies = self.caller_bodies.get(source).cloned();
                    self.reset_local(*id);
                    for body in bodies.unwrap_or_default() {
                        self.add_local_closure(*id, body);
                    }
                    for alias in aliases.unwrap_or_default() {
                        self.add_local_alias(*id, alias);
                    }
                    for body in caller_bodies.unwrap_or_default() {
                        self.add_caller_body(*id, body);
                    }
                    if unknown {
                        self.unknown_locals.insert(*id);
                    }
                }
                Some(init) => {
                    let arg = self.argument_body(init);
                    self.reset_local(*id);
                    self.bind_local(*id, &arg);
                }
                None => self.reset_local(*id),
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr, HirExpr::Closure { .. }) {
            return;
        }
        match expr {
            HirExpr::Assignment { target, value, .. } => {
                if let HirExpr::Local { id, .. } = target.as_ref() {
                    let arg = self.argument_body(value);
                    self.bind_local(*id, &arg);
                }
                if self.writes_receiver(target) {
                    self.direct_write = true;
                }
            }
            HirExpr::CompoundUpdate { target, .. } => {
                if let HirExpr::Local { id, .. } = target.as_ref() {
                    self.poison_local(*id);
                }
                if self.writes_receiver(target) {
                    self.direct_write = true;
                }
            }
            HirExpr::Call { callee, args, .. } => match callee {
                HirCallee::Indirect(inner) => match inner.as_ref() {
                    HirExpr::Global { name, .. } => self.push_call_site(
                        ReceiverCallTarget::Function(name.as_str().to_owned()),
                        args,
                        None,
                    ),
                    HirExpr::Field {
                        owner, field_name, ..
                    } => match self.owner_type(owner) {
                        Some(ty) => {
                            let owner_path = self.place_fields(owner);
                            self.push_call_site(
                                ReceiverCallTarget::Method(ty, field_name.as_str().to_owned()),
                                args,
                                owner_path,
                            );
                        }
                        None => self.opaque = true,
                    },
                    HirExpr::Closure { params, body, .. } => {
                        let bindings = self.argument_bodies(args);
                        self.bind_params(params, &bindings);
                        for stmt in body {
                            self.visit_stmt(stmt);
                        }
                    }
                    HirExpr::Local { id, .. } => {
                        let targets = self.local_aliases.get(id).cloned();
                        let aliased = targets.as_ref().is_some_and(|targets| !targets.is_empty());
                        for target in targets.unwrap_or_default() {
                            self.push_call_site(target, args, None);
                        }
                        let bindings = self.argument_bodies(args);
                        if self.expanded_locals.insert((*id, bindings.clone())) {
                            let bodies = self.local_closures.get(id).cloned();
                            match bodies {
                                Some(bodies) => {
                                    for body in &bodies {
                                        let saved_root = self.root_in_scope;
                                        self.root_in_scope = self.is_caller_body(*id, body);
                                        self.bind_params(&body.params, &bindings);
                                        for stmt in &body.body {
                                            self.visit_stmt(stmt);
                                        }
                                        self.root_in_scope = saved_root;
                                    }
                                }
                                None => {
                                    if !aliased {
                                        self.opaque = true;
                                    }
                                }
                            }
                        }
                    }
                    _ => self.opaque = true,
                },
                HirCallee::Runtime { .. } => {}
                HirCallee::Function(_) | HirCallee::Closure(_) => self.opaque = true,
            },
            HirExpr::New { .. } => self.opaque = true,
            _ => {}
        }
        walk_expr(self, expr);
    }
}

struct ThisWriteScan {
    this_id: LocalId,
    writes: bool,
    calls_method: bool,
}

impl ThisWriteScan {
    fn roots_at_this(&self, place: &HirExpr) -> bool {
        match place {
            HirExpr::Local { id, .. } => *id == self.this_id,
            HirExpr::Field { owner, .. } | HirExpr::Index { owner, .. } => {
                self.roots_at_this(owner)
            }
            _ => false,
        }
    }
}

impl Visitor for ThisWriteScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } => {
                if self.roots_at_this(target) {
                    self.writes = true;
                }
            }
            HirExpr::Call {
                callee: HirCallee::Indirect(inner),
                ..
            } => {
                if let HirExpr::Field { owner, .. } = inner.as_ref()
                    && self.roots_at_this(owner)
                {
                    self.calls_method = true;
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

#[derive(Default, Clone)]
struct ClosureBinding {
    params: Vec<HirParam>,
    body: Vec<HirStmt>,
    body_dump: String,
    ambiguous: bool,
}

#[derive(Default)]
struct ReceiverBodyIndex<'p> {
    functions: HashMap<String, &'p HirFunction>,
    methods: HashMap<TypeId, HashMap<String, &'p HirFunction>>,
    bindings: HashMap<String, ClosureBinding>,
    aliases: HashMap<String, String>,
    aliases_ambiguous: HashSet<String>,
    classes: HashSet<TypeId>,
    classes_by_name: HashMap<String, TypeId>,
    parents: HashMap<TypeId, String>,
}

struct ClosureBindingScan<'i> {
    bindings: &'i mut HashMap<String, ClosureBinding>,
    aliases: &'i mut HashMap<String, String>,
    aliases_ambiguous: &'i mut HashSet<String>,
}

impl Visitor for ClosureBindingScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExpr::Assignment { target, value, .. } = expr
            && let HirExpr::Global { name, .. } = target.as_ref()
        {
            match value.as_ref() {
                HirExpr::Closure { params, body, .. } => {
                    let name = name.as_str().to_owned();
                    if self.aliases.contains_key(name.as_str()) {
                        self.aliases_ambiguous.insert(name.clone());
                    }
                    let body_dump = ts_aot_ir_hir::dump_stmts_text(body);
                    match self.bindings.get_mut(&name) {
                        Some(binding) => {
                            if binding.body_dump != body_dump {
                                binding.ambiguous = true;
                            }
                        }
                        None => {
                            self.bindings.insert(
                                name,
                                ClosureBinding {
                                    params: params.clone(),
                                    body: body.clone(),
                                    body_dump,
                                    ambiguous: false,
                                },
                            );
                        }
                    }
                }
                HirExpr::Global { name: function, .. } => {
                    let name = name.as_str().to_owned();
                    let function = function.as_str().to_owned();
                    if self.bindings.contains_key(name.as_str()) {
                        self.aliases_ambiguous.insert(name.clone());
                    }
                    match self.aliases.get(name.as_str()) {
                        Some(existing) if *existing != function => {
                            self.aliases_ambiguous.insert(name);
                        }
                        Some(_) => {}
                        None => {
                            self.aliases.insert(name, function);
                        }
                    }
                }
                _ => {}
            }
        }
        walk_expr(self, expr);
    }
}

impl<'p> ReceiverBodyIndex<'p> {
    fn new(program: &'p HirProgram, tla_items: &[TlaMainItem]) -> Self {
        let mut index = Self::default();
        for decl in &program.declarations {
            match decl {
                HirDecl::Function(function) => {
                    index
                        .functions
                        .insert(function.name.as_str().to_owned(), function);
                    index.collect_bindings(&function.body);
                }
                HirDecl::Class(class) => {
                    index.classes.insert(class.ty);
                    index
                        .classes_by_name
                        .insert(class.name.as_str().to_owned(), class.ty);
                    if let Some(parent) = &class.extends {
                        index.parents.insert(class.ty, parent.as_str().to_owned());
                    }
                    for method in &class.methods {
                        index
                            .methods
                            .entry(class.ty)
                            .or_default()
                            .insert(method.name.as_str().to_owned(), method);
                    }
                    for method in &class.methods {
                        index.collect_bindings(&method.body);
                    }
                }
                _ => {}
            }
        }
        index.collect_tla_items(tla_items);
        index
    }

    fn collect_bindings(&mut self, body: &[HirStmt]) {
        let mut scan = ClosureBindingScan {
            bindings: &mut self.bindings,
            aliases: &mut self.aliases,
            aliases_ambiguous: &mut self.aliases_ambiguous,
        };
        for stmt in body {
            scan.visit_stmt(stmt);
        }
    }

    fn collect_tla_items(&mut self, items: &[TlaMainItem]) {
        let mut scan = ClosureBindingScan {
            bindings: &mut self.bindings,
            aliases: &mut self.aliases,
            aliases_ambiguous: &mut self.aliases_ambiguous,
        };
        for item in items {
            match item {
                TlaMainItem::Expr(expr) => scan.visit_expr(expr),
                TlaMainItem::Stmt(stmt) => scan.visit_stmt(stmt),
            }
        }
    }

    fn function(&self, name: &str) -> Option<(&[HirParam], &[HirStmt])> {
        if let Some(function) = self.functions.get(name) {
            return Some((function.params.as_slice(), function.body.as_slice()));
        }
        if self.aliases_ambiguous.contains(name) {
            return None;
        }
        if let Some(binding) = self.bindings.get(name) {
            if binding.ambiguous {
                return None;
            }
            return Some((binding.params.as_slice(), binding.body.as_slice()));
        }
        let target = self.aliases.get(name)?;
        self.functions
            .get(target.as_str())
            .map(|function| (function.params.as_slice(), function.body.as_slice()))
    }

    fn method(&self, owner_ty: TypeId, name: &str) -> Option<(&[HirParam], &[HirStmt])> {
        let mut ty = owner_ty;
        for _ in 0..16 {
            if let Some(method) = self.methods.get(&ty).and_then(|methods| methods.get(name)) {
                return Some((method.params.as_slice(), method.body.as_slice()));
            }
            let parent = self.parents.get(&ty)?;
            ty = *self.classes_by_name.get(parent)?;
        }
        None
    }

    fn has_class(&self, ty: TypeId) -> bool {
        self.classes.contains(&ty)
    }
}

pub(super) struct CaptureClassValue {
    pub(super) id: LocalId,
    pub(super) classes: Option<Vec<TypeId>>,
    pub(super) pending_frame: usize,
}

pub(super) struct PendingCaptureRead {
    pub(super) name: String,
    pub(super) id: LocalId,
    pub(super) seen: Vec<TypeId>,
    pub(super) span: oxc_span::Span,
}

pub(super) struct PendingLoopRead {
    pub(super) name: Option<String>,
    pub(super) id: LocalId,
    pub(super) seen: Vec<TypeId>,
    pub(super) span: oxc_span::Span,
}

impl SkeletonBuilder {
    pub(crate) fn new(source_len: u32, module: bool) -> Self {
        let tla_main_name = if module {
            fixed_tla_main_name()
        } else {
            Atom::from("")
        };
        Self {
            source_len,
            next_generic_param: 0,
            next_anon_class_id: 0,
            next_closure_id: 0,
            next_class_struct_id: 0,
            resolved_aliases: HashMap::new(),
            class_types: HashMap::new(),
            class_value_globals: HashMap::new(),
            module_init_depth: 0,
            module_lets: HashSet::new(),
            module_vars: HashSet::new(),
            mutable_locals: HashSet::new(),
            pending_class_value_global_reads: Vec::new(),
            pending_global_receiver_calls: Vec::new(),
            unknown_class_value_globals: HashSet::new(),
            unknown_class_value_locals: HashMap::new(),
            capture_class_values: Vec::new(),
            pending_capture_class_value_reads: Vec::new(),
            loop_frames: Vec::new(),
            class_value_locals: HashMap::new(),
            class_value_fields: HashMap::new(),
            class_value_field_initials: HashMap::new(),
            unknown_class_value_fields: HashMap::new(),
            fresh_field_bases: HashSet::new(),
            fresh_field_classes: HashMap::new(),
            class_value_field_poison_bases: HashMap::new(),
            class_value_poison_writes: Vec::new(),
            class_value_exits: Vec::new(),
            class_value_loop_frames: Vec::new(),
            constant_int_locals: HashMap::new(),
            switch_case_frames: Vec::new(),
            class_value_branch_frames: Vec::new(),
            class_value_branch_records: Vec::new(),
            class_value_branch_ids: Vec::new(),
            class_value_breakable_depth: 0,
            next_class_value_branch_id: 0,
            class_value_poisoned_locals: HashMap::new(),
            class_value_poisoned_globals: HashMap::new(),
            pending_class_value_field_reads: Vec::new(),
            class_value_tags: HashMap::new(),
            is_generator_stack: Vec::new(),
            type_param_stack: Vec::new(),
            in_static_method: false,
            current_super_class: None,
            module,
            static_field_globals: HashMap::new(),
            declared_static_fields: HashMap::new(),
            module_static_class_types: HashSet::new(),
            static_method_globals: HashMap::new(),
            static_method_captures: HashMap::new(),
            pending_static_captures: HashMap::new(),
            capture_check_frames: Vec::new(),
            class_capture_fields: HashMap::new(),
            class_decl_body: HashMap::new(),
            pending_closure_captures: Vec::new(),
            body_depth: 0,
            in_callee_position: false,
            strict: module,
            tla_main_body: Vec::new(),
            tla_main_name,
            tla_top_level_scope: BodyScope::new(0),
            top_level_function_spans: HashMap::new(),
            narrowed_stack: Vec::new(),
            captured_stack: Vec::new(),
            declared_names_stack: Vec::new(),
            generator_alias_stack: Vec::new(),
            suppress_narrowing: 0,
            conditional_depth: 0,
            try_body_skips: None,
            own_statement_expr: false,
            pending_narrowed_updates: Vec::new(),
            array_literal_hints: HashMap::new(),
            pending_fn_param_hints: None,
            provable_array_facts: HashMap::new(),
            module_global_writes: crate::stmt::ModuleGlobalWrites::default(),
            class_method_rets: HashMap::new(),
            class_accessor_names: HashMap::new(),
            private_class_stack: Vec::new(),
            hoisted_fn_decls: Vec::new(),
            current_class_ty: None,
            current_class_own_methods: Vec::new(),
            this_local_stack: Vec::new(),
            this_capture_locals: Vec::new(),
            rust_scope_depth: 0,
            namespace_scopes: HashMap::new(),
            namespace_aliases: HashMap::new(),
            namespace_stack: Vec::new(),
        }
    }

    pub(crate) fn build(mut self, senv: &mut SkeletonEnv<'_>, program: &Program<'_>) {
        self.strict = self.module || crate::util::directives_have_use_strict(&program.directives);
        self.module_global_writes = crate::stmt::module_global_writes(program);
        self.pre_register_class_types(senv, program);
        Self::pre_register_hoisted_functions(senv, program);
        self.pre_resolve_all_aliases(senv, program);
        self.pre_register_class_fields(senv, program);
        self.pre_register_namespaces(senv, program);
        self.module_static_class_types = self.static_field_globals.keys().copied().collect();
        for (index, stmt) in program.body.iter().enumerate() {
            self.walk_top_level(senv, stmt, index);
        }
        self.finish_class_value_global_reads(senv);
        self.finish_global_receiver_calls(senv);
        self.verify_class_value_field_reads(senv);
        self.check_reserved_names(senv);
        self.finalize_tla_main(senv);
        self.recover_global_types(senv);
        coerce_declared_array_returns(senv.program, senv.types);
        align_contextual_fn_values(senv);
        crate::decl::report_array_literals_that_do_not_fit_their_declared_type(senv);
        crate::decl::report_optional_index_calls_over_a_known_empty_array(senv);
        senv.program.next_class_struct_id = self.next_class_struct_id;
    }

    pub(super) fn finish_class_value_global_reads(&mut self, senv: &mut SkeletonEnv<'_>) {
        let pending = std::mem::take(&mut self.pending_class_value_global_reads);
        for read in pending {
            let final_set = self
                .class_value_globals
                .get(&read.name)
                .cloned()
                .unwrap_or_default();
            let complete = !self.unknown_class_value_globals.contains(&read.name)
                && final_set.len() == read.seen.len()
                && final_set
                    .iter()
                    .all(|class_ty| read.seen.contains(class_ty));
            if !complete {
                senv.report_unsupported(
                    "E0419",
                    format!(
                        "`{}` is a module-level `let` holding a class value that is reassigned \
                         later in the module, so its class is not known when this read runs; use \
                         `const`, or name the class directly",
                        read.name
                    )
                    .as_str(),
                    read.span,
                );
            }
        }
    }

    pub(super) fn finish_global_receiver_calls(&mut self, senv: &mut SkeletonEnv<'_>) {
        let pending = std::mem::take(&mut self.pending_global_receiver_calls);
        if pending.is_empty() {
            return;
        }
        let refused: Vec<(ReceiverRef, oxc_span::Span)> = {
            let index = ReceiverBodyIndex::new(senv.program, &self.tla_main_body);
            pending
                .into_iter()
                .filter(|call| {
                    self.receiver_is_mutable_place(call)
                        && Self::argument_may_reassign(&index, call)
                })
                .map(|call| (call.receiver, call.span))
                .collect()
        };
        for (receiver, span) in refused {
            let described = receiver.describe();
            let message = match &receiver {
                ReceiverRef::Path { fields, .. } if fields.is_empty() => format!(
                    "`{described}` is a mutable place, so a receiver read from it is resolved \
                     before the arguments of the call run, but the call may reassign `{described}`; \
                     assign the receiver outside the call or declare it `const`"
                ),
                ReceiverRef::Path { .. } => format!(
                    "`{described}` is a mutable place, so a receiver read from it is resolved \
                     before the arguments of the call run, but the call may reassign `{described}`; \
                     read the receiver into a local before the call"
                ),
                ReceiverRef::Global(_) | ReceiverRef::StaticField { .. } => format!(
                    "`{described}` is a mutable module binding, so a receiver read from it is \
                     resolved before the arguments of the call run, but the call may reassign \
                     `{described}`; assign `{described}` outside the call or declare it `const`"
                ),
            };
            senv.report_unsupported("E0419", message.as_str(), span);
        }
    }

    pub(crate) fn private_member(&self, name: &str) -> Option<(TypeId, Atom, PrivateMember)> {
        let key = Atom::from(name);
        self.private_class_stack.iter().rev().find_map(|frame| {
            frame
                .members
                .get(&key)
                .map(|member| (frame.ty, frame.class_name.clone(), member.clone()))
        })
    }

    pub(crate) fn lowered_class_key_hir_name(
        &self,
        class_ty: TypeId,
        key: &oxc_ast::ast::PropertyKey<'_>,
    ) -> Option<Atom> {
        if let Some(private) = key.private_name() {
            return Some(self.private_member(private.as_str()).map_or_else(
                || private_member_hir_name(class_ty, private.as_str()),
                |(_, _, member)| member.lowered.clone(),
            ));
        }
        key.static_name().map(|name| Atom::from(name.as_ref()))
    }

    fn is_static_field_global(&self, name: &str) -> bool {
        self.static_field_globals
            .values()
            .any(|fields| fields.values().any(|(global, _)| global.as_str() == name))
    }

    fn receiver_is_mutable_place(&self, call: &PendingGlobalReceiverCall) -> bool {
        match &call.receiver {
            ReceiverRef::Global(name) => {
                self.module_lets.contains(name)
                    || self.module_vars.contains(name)
                    || self.is_static_field_global(name)
            }
            ReceiverRef::StaticField { class, field } => self
                .class_types
                .get(class)
                .and_then(|ty| self.static_field_globals.get(ty))
                .is_some_and(|fields| fields.keys().any(|name| name.as_str() == field)),
            ReceiverRef::Path {
                root,
                root_id,
                body_id,
                fields,
            } => {
                if !fields.is_empty() {
                    return true;
                }
                root.as_str() != "this" && self.mutable_locals.contains(&(*body_id, *root_id))
            }
        }
    }

    fn argument_may_reassign(
        index: &ReceiverBodyIndex<'_>,
        call: &PendingGlobalReceiverCall,
    ) -> bool {
        let local_place = call.receiver.path_fields().is_some();
        if call.direct_write || (call.opaque && !local_place) {
            return true;
        }
        let mut seen: HashSet<ReceiverCallSite> = HashSet::new();
        let mut queue: Vec<ReceiverCallSite> = call.call_sites.clone();
        if let Some((params, body)) = index.method(call.owner_ty, call.method.as_str()) {
            let mut scan = ReceiverWriteScan::new(
                call.receiver.clone(),
                HashMap::new(),
                &index.classes_by_name,
                HashMap::new(),
            );
            scan.enter_method(params, call.receiver.path_fields().map(<[String]>::to_vec));
            scan.bind_params(params, &call.arg_bindings);
            for stmt in body {
                scan.visit_stmt(stmt);
            }
            if scan.direct_write || (scan.opaque && !local_place) {
                return true;
            }
            queue.extend(scan.call_sites);
        }
        while let Some(site) = queue.pop() {
            if !seen.insert(site.clone()) {
                continue;
            }
            let body = match &site.target {
                ReceiverCallTarget::Function(name) => index.function(name.as_str()),
                ReceiverCallTarget::Method(ty, name) => {
                    if !index.has_class(*ty) {
                        if local_place {
                            continue;
                        }
                        return true;
                    }
                    index.method(*ty, name.as_str())
                }
            };
            let Some((params, body)) = body else {
                if local_place {
                    continue;
                }
                return true;
            };
            let mut scan = ReceiverWriteScan::new(
                call.receiver.clone(),
                HashMap::new(),
                &index.classes_by_name,
                HashMap::new(),
            );
            scan.enter_method(params, site.owner_path.clone());
            scan.bind_params(params, &site.args);
            for stmt in body {
                scan.visit_stmt(stmt);
            }
            if scan.direct_write || (scan.opaque && !local_place) {
                return true;
            }
            queue.extend(scan.call_sites);
        }
        false
    }

    pub(super) fn method_writes_this(
        senv: &SkeletonEnv<'_>,
        owner_ty: TypeId,
        method: &str,
    ) -> bool {
        let Some(class) = senv
            .program
            .declarations
            .iter()
            .find_map(|decl| match decl {
                HirDecl::Class(class) if class.ty == owner_ty => Some(class),
                _ => None,
            })
        else {
            return false;
        };
        let Some(decl) = class.methods.iter().find(|m| m.name.as_str() == method) else {
            return true;
        };
        let Some(this) = decl.params.first().filter(|p| p.name.as_str() == "this") else {
            return false;
        };
        let mut scan = ThisWriteScan {
            this_id: this.id,
            writes: false,
            calls_method: false,
        };
        for stmt in &decl.body {
            scan.visit_stmt(stmt);
        }
        scan.writes || scan.calls_method
    }

    pub(super) fn captured_local_id(&self, name: &str) -> Option<LocalId> {
        self.capture_class_values
            .iter()
            .rev()
            .find_map(|frame| frame.get(name))
            .map(|captured| captured.id)
    }

    pub(super) fn captured_class_value_local(&self, name: &str) -> Option<LocalId> {
        self.capture_class_values
            .iter()
            .rev()
            .find_map(|frame| frame.get(name))
            .filter(|captured| captured.classes.is_some())
            .map(|captured| captured.id)
    }

    pub(super) fn capture_class_value_map(
        &self,
        scope: &crate::scope::BodyScope,
        narrowed: &HashMap<LocalId, (LocalId, TypeId)>,
    ) -> HashMap<String, CaptureClassValue> {
        let mut map = HashMap::new();
        let Some(pending_frame) = self.pending_capture_class_value_reads.len().checked_sub(1)
        else {
            return map;
        };
        for name in scope.names() {
            let id = scope
                .visible_binding(&name)
                .unwrap_or_else(|| LocalId::from_raw(u32::MAX));
            let storage = narrowed.get(&id).map_or(id, |(storage, _)| *storage);
            map.insert(
                name,
                CaptureClassValue {
                    id: storage,
                    classes: self.class_value_locals.get(&storage).cloned(),
                    pending_frame,
                },
            );
        }
        map
    }

    pub(super) fn captured_class_values(
        &mut self,
        name: &str,
        span: oxc_span::Span,
    ) -> Option<Vec<TypeId>> {
        let (id, captured_classes, pending_frame) = self
            .capture_class_values
            .iter()
            .rev()
            .find_map(|frame| frame.get(name))
            .map(|captured| {
                (
                    captured.id,
                    captured.classes.clone(),
                    captured.pending_frame,
                )
            })?;
        let captured_classes = captured_classes?;
        let classes = self
            .class_value_locals
            .get(&id)
            .cloned()
            .unwrap_or(captured_classes);
        if let Some(pending) = self
            .pending_capture_class_value_reads
            .get_mut(pending_frame)
        {
            pending.push(PendingCaptureRead {
                name: name.to_owned(),
                id,
                seen: classes.clone(),
                span,
            });
        }
        Some(classes)
    }

    pub(super) fn record_loop_class_value_copies(
        &mut self,
        sources: &[(LocalId, Vec<TypeId>)],
        span: oxc_span::Span,
    ) {
        if self.loop_frames.is_empty() {
            return;
        }
        for (id, classes) in sources {
            for frame in &mut self.loop_frames {
                frame.push(PendingLoopRead {
                    name: None,
                    id: *id,
                    seen: classes.clone(),
                    span,
                });
            }
        }
    }

    pub(super) fn record_class_value_global_copy(&mut self, names: &[&str], span: oxc_span::Span) {
        for name in names {
            let seen = self
                .class_value_globals
                .get(*name)
                .cloned()
                .unwrap_or_default();
            self.pending_class_value_global_reads
                .push(PendingGlobalRead {
                    name: (*name).to_owned(),
                    seen,
                    span,
                });
        }
    }

    pub(super) fn verify_capture_class_value_reads(&mut self, senv: &mut SkeletonEnv<'_>) {
        let Some(pending) = self.pending_capture_class_value_reads.pop() else {
            return;
        };
        for read in pending {
            let known = !self.unknown_class_value_locals.contains_key(&read.id);
            if !known || self.class_value_locals.get(&read.id) != Some(&read.seen) {
                senv.report_unsupported(
                    "E0419",
                    format!(
                        "`{}` holds a class value captured by a closure, and the binding is \
                         rebound to another class or to a plain value afterwards, so the closure \
                         cannot know which class it holds; read the static in the enclosing \
                         function, or keep the binding unchanged",
                        read.name
                    )
                    .as_str(),
                    read.span,
                );
            }
        }
    }

    fn verify_class_value_field_reads(&mut self, senv: &mut SkeletonEnv<'_>) {
        let pending = std::mem::take(&mut self.pending_class_value_field_reads);
        for (owner_ty, field_name, seen, span, base) in pending {
            let poisoned = self
                .unknown_class_value_fields
                .get(&owner_ty)
                .is_some_and(|fields| fields.contains(&field_name));
            let fresh = base
                .as_ref()
                .is_some_and(|base| self.class_value_field_base_is_fresh(base));
            let complete = if fresh {
                let final_set = match &base {
                    Some(base) => self.fresh_field_base_classes(base, owner_ty, &field_name),
                    None => self.initial_class_value_field_classes(owner_ty, &field_name),
                };
                !poisoned && final_set == seen
            } else {
                !poisoned
                    && self
                        .class_value_fields
                        .get(&owner_ty)
                        .and_then(|fields| fields.get(&field_name))
                        == Some(&seen)
            };
            if !complete {
                senv.report_unsupported(
                    "E0419",
                    format!(
                        "`{field_name}` is a class-value field that is assigned another class or \
                         another value later, so its class is not known when this read runs; read \
                         the static through a `const` binding, or name the class directly"
                    )
                    .as_str(),
                    span,
                );
            }
        }
    }

    pub(super) fn snapshot_class_value_field_state(&self) -> ClassValueFieldState {
        ClassValueFieldState {
            classes: self.class_value_fields.clone(),
            unknown: self.unknown_class_value_fields.clone(),
            bases: self.class_value_field_poison_bases.clone(),
        }
    }

    pub(super) fn class_value_field_base_is_fresh(&self, base: &ClassValueFieldBase) -> bool {
        self.fresh_field_bases.contains(base)
    }

    pub(super) fn note_fresh_field_base(&mut self, base: ClassValueFieldBase) {
        self.fresh_field_classes
            .retain(|(other, _, _), _| other != &base);
        self.fresh_field_bases.insert(base);
    }

    pub(super) fn forget_fresh_field_base(&mut self, base: &ClassValueFieldBase) {
        self.fresh_field_bases.remove(base);
    }

    pub(super) fn fresh_field_base_classes(
        &self,
        base: &ClassValueFieldBase,
        owner_ty: TypeId,
        field: &Atom,
    ) -> Vec<TypeId> {
        let mut classes = self
            .fresh_field_classes
            .get(&(base.clone(), owner_ty, field.clone()))
            .cloned()
            .unwrap_or_else(|| self.initial_class_value_field_classes(owner_ty, field));
        for class_ty in self.escaping_field_extra_classes(owner_ty, field) {
            if !classes.contains(&class_ty) {
                classes.push(class_ty);
            }
        }
        classes
    }

    pub(super) fn escaping_field_extra_classes(
        &self,
        owner_ty: TypeId,
        field: &Atom,
    ) -> Vec<TypeId> {
        let initials = self.initial_class_value_field_classes(owner_ty, field);
        self.class_value_fields
            .get(&owner_ty)
            .and_then(|fields| fields.get(field))
            .map_or_else(Vec::new, |classes| {
                classes
                    .iter()
                    .filter(|class_ty| !initials.contains(class_ty))
                    .copied()
                    .collect()
            })
    }

    pub(super) fn set_fresh_field_base_classes(
        &mut self,
        base: &ClassValueFieldBase,
        owner_ty: TypeId,
        field: &Atom,
        classes: Vec<TypeId>,
    ) {
        self.fresh_field_classes
            .insert((base.clone(), owner_ty, field.clone()), classes);
    }

    pub(super) fn fresh_field_base_classes_or_initials(
        &self,
        base: &ClassValueFieldBase,
        owner_ty: TypeId,
        field: &Atom,
    ) -> Vec<TypeId> {
        self.fresh_field_classes
            .get(&(base.clone(), owner_ty, field.clone()))
            .cloned()
            .unwrap_or_else(|| self.initial_class_value_field_classes(owner_ty, field))
    }

    pub(super) fn restore_class_value_field_state(&mut self, state: &ClassValueFieldState) {
        self.class_value_fields.clone_from(&state.classes);
        self.unknown_class_value_fields.clone_from(&state.unknown);
        self.class_value_field_poison_bases.clone_from(&state.bases);
    }

    pub(super) fn class_value_field_names(&self, owner_ty: TypeId) -> Vec<Atom> {
        self.class_value_field_initials
            .get(&owner_ty)
            .map_or_else(Vec::new, |fields| fields.keys().cloned().collect())
    }

    pub(super) fn initial_class_value_field_classes(
        &self,
        owner_ty: TypeId,
        field: &Atom,
    ) -> Vec<TypeId> {
        self.class_value_field_initials
            .get(&owner_ty)
            .and_then(|fields| fields.get(field))
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn clear_class_value_field_base(
        &mut self,
        owner_ty: TypeId,
        field: &Atom,
        base: &ClassValueFieldBase,
    ) -> bool {
        if let Some(bases) = self
            .class_value_field_poison_bases
            .get_mut(&owner_ty)
            .and_then(|fields| fields.get_mut(field))
        {
            bases.bases.remove(base);
            bases.fact_depths.remove(base);
            bases.fact_branches.remove(base);
            if !bases.bases.is_empty() || bases.unknown_base {
                return false;
            }
            if let Some(fields) = self.class_value_field_poison_bases.get_mut(&owner_ty) {
                fields.remove(field);
            }
        }
        if let Some(unknown) = self.unknown_class_value_fields.get_mut(&owner_ty) {
            return unknown.remove(field);
        }
        false
    }

    pub(super) fn join_class_value_field_states(&mut self, branches: &[ClassValueFieldState]) {
        if branches.is_empty() {
            return;
        }
        let mut classes: HashMap<TypeId, HashMap<Atom, Vec<TypeId>>> = HashMap::new();
        let mut unknown: HashMap<TypeId, HashSet<Atom>> = HashMap::new();
        let mut bases: HashMap<TypeId, HashMap<Atom, ClassValuePoisonBases>> = HashMap::new();
        for branch in branches {
            for (owner_ty, fields) in &branch.classes {
                let owner = classes.entry(*owner_ty).or_default();
                for (field, branch_classes) in fields {
                    let target = owner.entry(field.clone()).or_default();
                    for class_ty in branch_classes {
                        if !target.contains(class_ty) {
                            target.push(*class_ty);
                        }
                    }
                }
            }
            for (owner_ty, fields) in &branch.unknown {
                unknown
                    .entry(*owner_ty)
                    .or_default()
                    .extend(fields.iter().cloned());
            }
            for (owner_ty, fields) in &branch.bases {
                let owner = bases.entry(*owner_ty).or_default();
                for (field, branch_bases) in fields {
                    if let Some(existing) = owner.get_mut(field) {
                        existing.merge(branch_bases);
                    } else {
                        owner.insert(field.clone(), branch_bases.clone());
                    }
                }
            }
        }
        self.class_value_fields = classes;
        self.unknown_class_value_fields = unknown;
        self.class_value_field_poison_bases = bases;
    }

    pub(super) fn verify_loop_class_value_reads(&mut self, senv: &mut SkeletonEnv<'_>) {
        let Some(pending) = self.loop_frames.pop() else {
            return;
        };
        for read in pending {
            let complete = !self.unknown_class_value_locals.contains_key(&read.id)
                && self.class_value_locals.get(&read.id) == Some(&read.seen);
            if !complete {
                let what = read
                    .name
                    .as_deref()
                    .map_or_else(|| "a class value".to_owned(), |name| format!("`{name}`"));
                senv.report_unsupported(
                    "E0419",
                    format!(
                        "{what} is read inside a loop and reassigned later in the loop body, so a \
                         later iteration holds a class this read was not lowered for; read the \
                         static before the loop, or keep the binding unchanged inside it"
                    )
                    .as_str(),
                    read.span,
                );
            }
        }
    }

    pub(super) fn merge_unknown_class_value_locals(&mut self, saved: HashMap<LocalId, String>) {
        for (id, name) in saved {
            self.unknown_class_value_locals.entry(id).or_insert(name);
        }
    }

    pub(super) fn note_switch_case_local_read(&mut self, id: LocalId) {
        for frame in &mut self.switch_case_frames {
            if let Some(events) = frame.events.get_mut(frame.current) {
                events.push(SwitchCaseEvent {
                    local: id,
                    kind: SwitchCaseEventKind::Use,
                    name: None,
                    shadowed: None,
                });
            }
        }
    }

    pub(super) fn note_switch_case_hoisted_decl(
        &mut self,
        id: LocalId,
        name: &Atom,
        scope_depth: usize,
    ) {
        let Some(frame) = self.switch_case_frames.last_mut() else {
            return;
        };
        if frame.scope_depth != scope_depth {
            return;
        }
        let shadowed = frame.outer.get(name).copied().filter(|outer| *outer != id);
        if let Some(events) = frame.events.get_mut(frame.current) {
            events.insert(
                0,
                SwitchCaseEvent {
                    local: id,
                    kind: SwitchCaseEventKind::Decl,
                    name: Some(name.clone()),
                    shadowed,
                },
            );
        }
    }

    pub(super) fn note_switch_case_declaration(
        &mut self,
        id: LocalId,
        name: &Atom,
        scope_depth: usize,
        kind: SwitchCaseEventKind,
    ) {
        let Some(frame) = self.switch_case_frames.last_mut() else {
            return;
        };
        if frame.scope_depth != scope_depth {
            return;
        }
        let shadowed = if kind == SwitchCaseEventKind::Decl {
            frame.outer.get(name).copied().filter(|outer| *outer != id)
        } else {
            None
        };
        if let Some(events) = frame.events.get_mut(frame.current) {
            events.push(SwitchCaseEvent {
                local: id,
                kind,
                name: Some(name.clone()),
                shadowed,
            });
        }
    }

    pub(super) fn snapshot_constant_int_locals(&self) -> HashMap<LocalId, i128> {
        self.constant_int_locals.clone()
    }

    pub(super) fn restore_constant_int_locals(&mut self, state: &HashMap<LocalId, i128>) {
        self.constant_int_locals.clone_from(state);
    }

    pub(super) fn intersect_constant_int_locals(&mut self, other: &HashMap<LocalId, i128>) {
        self.constant_int_locals
            .retain(|id, value| other.get(id) == Some(value));
    }

    pub(super) fn push_switch_case_frame(
        &mut self,
        scope_depth: usize,
        outer: HashMap<Atom, LocalId>,
    ) {
        self.switch_case_frames.push(SwitchCaseFrame {
            scope_depth,
            current: 0,
            outer,
            events: Vec::new(),
        });
    }

    pub(super) fn start_switch_case(&mut self) {
        let Some(frame) = self.switch_case_frames.last_mut() else {
            return;
        };
        frame.current = frame.events.len();
        frame.events.push(Vec::new());
    }

    pub(super) fn pop_switch_case_frame(&mut self) -> Option<SwitchCaseFrame> {
        let frame = self.switch_case_frames.pop()?;
        for frame in &mut self.switch_case_frames {
            frame.current = frame.current.min(frame.events.len().saturating_sub(1));
        }
        Some(frame)
    }

    pub(crate) fn class_value_tag(&mut self, ty: TypeId) -> i64 {
        let next = match i64::try_from(self.class_value_tags.len()) {
            Ok(len) => len.saturating_add(1),
            Err(_) => i64::MAX,
        };
        *self.class_value_tags.entry(ty).or_insert(next)
    }

    fn pre_register_class_types(&mut self, senv: &mut SkeletonEnv, program: &Program<'_>) {
        for stmt in &program.body {
            let class_opt: Option<&oxc_ast::ast::Class<'_>> =
                if let Some(decl) = stmt.as_declaration() {
                    if let Declaration::ClassDeclaration(c) = decl {
                        Some(c)
                    } else {
                        None
                    }
                } else if let Some(m) = stmt.as_module_declaration() {
                    if let oxc_ast::ast::ModuleDeclaration::ExportNamedDeclaration(e) = m
                        && let Some(Declaration::ClassDeclaration(c)) = e.declaration.as_ref()
                    {
                        Some(c)
                    } else {
                        None
                    }
                } else {
                    None
                };
            if let Some(class) = class_opt
                && let Some(id) = class.id.as_ref()
            {
                let name = id.name.as_str().to_owned();
                if !self.class_types.contains_key(&name) {
                    let struct_id = ts_aot_core::StructId::from_raw(self.next_class_struct_id);
                    self.next_class_struct_id = self.next_class_struct_id.saturating_add(1);
                    let ty = senv.types.intern(&Type::Struct { id: struct_id });
                    self.class_types.insert(name, ty);
                }
            }
        }
    }

    fn pre_register_hoisted_functions(senv: &mut SkeletonEnv, program: &Program<'_>) {
        for stmt in &program.body {
            let function: Option<&oxc_ast::ast::Function<'_>> =
                if let Some(decl) = stmt.as_declaration() {
                    if let Declaration::FunctionDeclaration(f) = decl {
                        Some(f.as_ref())
                    } else {
                        None
                    }
                } else if let Some(m) = stmt.as_module_declaration() {
                    if let oxc_ast::ast::ModuleDeclaration::ExportNamedDeclaration(e) = m
                        && let Some(Declaration::FunctionDeclaration(f)) = e.declaration.as_ref()
                    {
                        Some(f.as_ref())
                    } else {
                        None
                    }
                } else {
                    None
                };
            if let Some(function) = function
                && let Some(id) = function.id.as_ref()
            {
                senv.program
                    .hoisted_functions
                    .insert(Atom::from(id.name.as_str()));
            }
        }
    }

    fn check_reserved_names(&mut self, senv: &mut SkeletonEnv) {
        if !self.module {
            return;
        }
        let end = self.source_len;
        let fallback_span = CoreSpan::new(0, end);
        for decl in &senv.program.declarations {
            let (name, kind, span) = match decl {
                HirDecl::Function(f) => {
                    let span = self
                        .top_level_function_spans
                        .get(&f.name)
                        .copied()
                        .unwrap_or(fallback_span);
                    (f.name.as_str(), "function", span)
                }
                HirDecl::Global { name, .. } => (name.as_str(), "global", fallback_span),
                _ => continue,
            };
            if let Some((code, reason)) = reserved_name_reason(name) {
                senv.diagnostics.push(Diagnostic::error(
                    code,
                    format!(
                        "{kind} `{name}` is reserved in module mode (collides with {reason}); rename or remove"
                    ),
                    span,
                ));
            }
        }
    }

    fn finalize_tla_main(&mut self, senv: &mut SkeletonEnv) {
        if !self.module {
            return;
        }
        let items = std::mem::take(&mut self.tla_main_body);
        let unit_ty = senv.types.intern(&Type::Void);
        let mut body: Vec<HirStmt> = Vec::with_capacity(items.len());
        for item in items {
            match item {
                TlaMainItem::Expr(expr) => body.push(HirStmt::Expr { expr }),
                TlaMainItem::Stmt(stmt) => body.push(stmt),
            }
        }
        if body.is_empty() {
            return;
        }
        report_calls_of_values_that_are_not_callable(senv, &body);
        let is_async = body_contains_await(&body);
        let tla_main = HirDecl::Function(HirFunction {
            name: self.tla_main_name.clone(),
            params: Vec::<HirParam>::new(),
            ret: unit_ty,
            throws: None,
            body,
            is_async,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        });
        senv.program.declarations.push(tla_main);
        senv.program.tla_main_name = Some(self.tla_main_name.clone());
    }

    fn recover_global_types(&self, senv: &mut SkeletonEnv<'_>) {
        let mut function_rets: HashMap<String, TypeId> = HashMap::new();
        collect_function_returns(
            &senv.program.declarations,
            &mut Vec::new(),
            &mut function_rets,
        );
        let tla_body = senv
            .program
            .find_function_by_name(&self.tla_main_name)
            .map(|f| f.body.clone());
        let mut assignment_tys: HashMap<String, TypeId> = HashMap::new();
        if let Some(body) = &tla_body {
            let mut collector = AssignmentTypeCollector {
                types: &mut *senv.types,
                function_rets: &function_rets,
                out: &mut assignment_tys,
            };
            collector.visit_block(body);
        }
        let program = &mut *senv.program;
        let types = &mut *senv.types;
        recover_decl_types(
            &mut program.declarations,
            &mut Vec::new(),
            types,
            &function_rets,
            &assignment_tys,
        );
    }

    fn pre_resolve_all_aliases(&mut self, senv: &mut SkeletonEnv, program: &Program<'_>) {
        let names = Self::collect_alias_names(&program.body);
        let alias_set: HashSet<String> = names.iter().cloned().collect();
        let mut visiting: HashSet<String> = HashSet::new();
        for name in &names {
            self.resolve_alias_chain(senv, name, &alias_set, &mut visiting, program);
        }
    }

    fn collect_alias_names(stmts: &[Statement<'_>]) -> Vec<String> {
        let mut names = Vec::new();
        for stmt in stmts {
            if let Some(decl) = stmt.as_declaration()
                && let Declaration::TSTypeAliasDeclaration(a) = decl
            {
                names.push(a.id.name.to_string());
            } else if let Some(m) = stmt.as_module_declaration()
                && let oxc_ast::ast::ModuleDeclaration::ExportNamedDeclaration(e) = m
                && let Some(Declaration::TSTypeAliasDeclaration(a)) = e.declaration.as_ref()
            {
                names.push(a.id.name.to_string());
            }
        }
        names
    }

    fn resolve_alias_chain(
        &mut self,
        senv: &mut SkeletonEnv,
        name: &str,
        alias_set: &HashSet<String>,
        visiting: &mut HashSet<String>,
        program: &Program<'_>,
    ) {
        if self.resolved_aliases.contains_key(name) {
            return;
        }
        if !visiting.insert(name.to_string()) {
            self.record_alias_cycle(senv, name, program);
            let id = senv.types.intern(&Type::Error);
            self.resolved_aliases.insert(name.to_string(), id);
            return;
        }
        for stmt in &program.body {
            let annotation_opt: Option<&TSType<'_>> = if let Some(decl) = stmt.as_declaration() {
                if let Declaration::TSTypeAliasDeclaration(a) = decl
                    && a.id.name == name
                {
                    Some(&a.type_annotation)
                } else {
                    None
                }
            } else if let Some(m) = stmt.as_module_declaration() {
                if let oxc_ast::ast::ModuleDeclaration::ExportNamedDeclaration(e) = m
                    && let Some(Declaration::TSTypeAliasDeclaration(a)) = e.declaration.as_ref()
                    && a.id.name == name
                {
                    Some(&a.type_annotation)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(rhs) = annotation_opt {
                self.pre_resolve_aliases_in_type(senv, rhs, alias_set, visiting, program);
                let target_id = self.resolve_ts_type_silently(senv, Some(rhs));
                visiting.remove(name);
                self.resolved_aliases.insert(name.to_string(), target_id);
                return;
            }
        }
        visiting.remove(name);
        let id = senv.types.intern(&Type::Error);
        self.resolved_aliases.insert(name.to_string(), id);
    }

    fn pre_resolve_aliases_in_type(
        &mut self,
        senv: &mut SkeletonEnv,
        ty: &TSType<'_>,
        alias_set: &HashSet<String>,
        visiting: &mut HashSet<String>,
        program: &Program<'_>,
    ) {
        match ty {
            TSType::TSTypeReference(r) => {
                if let TSTypeName::IdentifierReference(id) = &r.type_name {
                    let dep_name = id.name.as_str();
                    if alias_set.contains(dep_name) && !self.resolved_aliases.contains_key(dep_name)
                    {
                        self.resolve_alias_chain(senv, dep_name, alias_set, visiting, program);
                    }
                }
                if let Some(type_args) = &r.type_arguments {
                    for arg in &type_args.params {
                        self.pre_resolve_aliases_in_type(senv, arg, alias_set, visiting, program);
                    }
                }
            }
            TSType::TSUnionType(u) => {
                for variant in &u.types {
                    self.pre_resolve_aliases_in_type(senv, variant, alias_set, visiting, program);
                }
            }
            TSType::TSIntersectionType(i) => {
                for part in &i.types {
                    self.pre_resolve_aliases_in_type(senv, part, alias_set, visiting, program);
                }
            }
            TSType::TSTupleType(t) => {
                for element in &t.element_types {
                    if let Some(ty) = element.as_ts_type() {
                        self.pre_resolve_aliases_in_type(senv, ty, alias_set, visiting, program);
                    }
                }
            }
            TSType::TSArrayType(a) => {
                self.pre_resolve_aliases_in_type(
                    senv,
                    &a.element_type,
                    alias_set,
                    visiting,
                    program,
                );
            }
            TSType::TSFunctionType(f) => {
                for p in &f.params.items {
                    if let Some(ann) = p.type_annotation.as_deref() {
                        self.pre_resolve_aliases_in_type(
                            senv,
                            &ann.type_annotation,
                            alias_set,
                            visiting,
                            program,
                        );
                    }
                }
                if let Some(rest) = &f.params.rest
                    && let Some(ann) = rest.type_annotation.as_deref()
                {
                    self.pre_resolve_aliases_in_type(
                        senv,
                        &ann.type_annotation,
                        alias_set,
                        visiting,
                        program,
                    );
                }
                self.pre_resolve_aliases_in_type(
                    senv,
                    &f.return_type.type_annotation,
                    alias_set,
                    visiting,
                    program,
                );
            }
            _ => {}
        }
    }

    fn record_alias_cycle(&mut self, senv: &mut SkeletonEnv, name: &str, program: &Program<'_>) {
        let span = Self::find_alias_span(name, program).unwrap_or_else(|| {
            let end = self.source_len;
            CoreSpan::new(0, end)
        });
        Self::report_alias_cycle_span(senv, name, span);
    }

    pub(crate) fn report_alias_cycle_span(senv: &mut SkeletonEnv, name: &str, span: CoreSpan) {
        senv.diagnostics.push(Diagnostic::error(
            ALIAS_CYCLE_CODE,
            format!("type alias `{name}` participates in a recursive cycle"),
            span,
        ));
    }

    fn find_alias_span(name: &str, program: &Program<'_>) -> Option<CoreSpan> {
        for stmt in &program.body {
            let span = stmt.span();
            if let Some(decl) = stmt.as_declaration()
                && let Declaration::TSTypeAliasDeclaration(a) = decl
                && a.id.name == name
            {
                return Some(CoreSpan::new(span.start, span.end));
            }
            if let Some(m) = stmt.as_module_declaration()
                && let oxc_ast::ast::ModuleDeclaration::ExportNamedDeclaration(e) = m
                && let Some(Declaration::TSTypeAliasDeclaration(a)) = e.declaration.as_ref()
                && a.id.name == name
            {
                return Some(CoreSpan::new(span.start, span.end));
            }
        }
        None
    }

    pub(crate) fn walk_top_level(
        &mut self,
        senv: &mut SkeletonEnv,
        stmt: &Statement<'_>,
        index: usize,
    ) {
        if let Some(decl) = stmt.as_declaration() {
            self.walk_declaration(senv, decl);
        } else if let Some(m) = stmt.as_module_declaration() {
            self.walk_module_declaration(senv, m);
        } else if let Statement::ExpressionStatement(expr_stmt) = stmt {
            if self.module {
                self.walk_tla_expression_statement(senv, expr_stmt, index);
            }
        } else if !matches!(stmt, Statement::EmptyStatement(_)) {
            senv.report_unsupported(
                "E0300",
                "top-level statement is not supported by foundation pass",
                stmt.span(),
            );
        }
    }

    fn walk_tla_expression_statement(
        &mut self,
        senv: &mut SkeletonEnv,
        expr_stmt: &oxc_ast::ast::ExpressionStatement<'_>,
        index: usize,
    ) {
        if self.lower_tla_destructuring_assignment(senv, &expr_stmt.expression, index) {
            return;
        }
        let expr = self.walk_top_level_expr(senv, &expr_stmt.expression);
        self.tla_main_body.push(TlaMainItem::Expr(expr));
    }

    fn lower_tla_destructuring_assignment(
        &mut self,
        senv: &mut SkeletonEnv,
        e: &oxc_ast::ast::Expression<'_>,
        index: usize,
    ) -> bool {
        if !crate::stmt::is_destructuring_assignment_expression(e) {
            return false;
        }
        let mut items = std::mem::take(&mut self.tla_main_body);
        let history: Vec<crate::stmt::ArrayStmtRef<'_>> = items
            .iter()
            .map(|item| match item {
                TlaMainItem::Expr(expr) => crate::stmt::ArrayStmtRef::Expr(expr),
                TlaMainItem::Stmt(stmt) => crate::stmt::ArrayStmtRef::Stmt(stmt),
            })
            .collect();
        let mut stmts: Vec<HirStmt> = Vec::new();
        self.is_generator_stack.push(false);
        self.module_init_depth = self.module_init_depth.saturating_add(1);
        let mut scope = std::mem::replace(&mut self.tla_top_level_scope, BodyScope::new(0));
        let lowered = self.lower_destructuring_assignment(
            senv,
            e,
            &history,
            &mut stmts,
            &mut scope,
            Some(index),
        );
        self.tla_top_level_scope = scope;
        self.module_init_depth = self.module_init_depth.saturating_sub(1);
        self.is_generator_stack.pop();
        drop(history);
        let mut nested = std::mem::take(&mut self.tla_main_body);
        items.append(&mut nested);
        if !lowered {
            self.tla_main_body = items;
            return false;
        }
        items.extend(stmts.into_iter().map(TlaMainItem::Stmt));
        self.tla_main_body = items;
        true
    }

    fn walk_top_level_expr(&mut self, senv: &mut SkeletonEnv, e: &Expression<'_>) -> HirExpr {
        self.is_generator_stack.push(false);
        self.module_init_depth = self.module_init_depth.saturating_add(1);
        let mut scope = std::mem::replace(&mut self.tla_top_level_scope, BodyScope::new(0));
        let result = self.walk_expr(senv, e, &mut scope);
        self.tla_top_level_scope = scope;
        self.module_init_depth = self.module_init_depth.saturating_sub(1);
        self.is_generator_stack.pop();
        result
    }

    pub(crate) fn walk_top_level_init(
        &mut self,
        senv: &mut SkeletonEnv,
        e: &Expression<'_>,
    ) -> HirExpr {
        self.walk_top_level_expr(senv, e)
    }

    pub(crate) fn merged_type_params(&self) -> Option<TypeParamMap> {
        if self.type_param_stack.is_empty() {
            return None;
        }
        let mut merged = TypeParamMap::new();
        for map in &self.type_param_stack {
            for (k, v) in map.iter_bindings() {
                merged.bind(k, v);
            }
        }
        Some(merged)
    }

    pub(super) fn narrowed_storage(&self, narrowed: LocalId) -> Option<(LocalId, TypeId)> {
        self.narrowed_stack
            .last()
            .and_then(|frame| frame.get(&narrowed).copied())
    }

    pub(super) fn declared_name_is_taken(&self, name: &str) -> bool {
        self.declared_names_stack
            .last()
            .is_some_and(|names| names.contains(name))
    }

    pub(super) fn visible_generator_alias(&self, name: &str) -> Option<LocalGeneratorAlias> {
        self.generator_alias_stack
            .iter()
            .rev()
            .find_map(|frame| frame.get(name))
            .cloned()
    }

    pub(super) fn generator_alias_declared_here(&self, name: &str) -> bool {
        self.generator_alias_stack
            .last()
            .is_some_and(|frame| frame.contains_key(name))
    }

    pub(super) fn generator_alias_shadows_outer(&self, name: &str) -> bool {
        self.generator_alias_stack
            .iter()
            .rev()
            .skip(1)
            .any(|frame| frame.contains_key(name))
    }

    pub(super) fn captured_name_is_visible(senv: &SkeletonEnv<'_>, name: &str) -> bool {
        senv.capture_types
            .last()
            .is_some_and(|types| types.contains_key(name))
    }

    pub(crate) fn push_pending_closure_captures(
        &mut self,
        scope: &BodyScope,
        narrowed: &HashMap<LocalId, (LocalId, TypeId)>,
    ) {
        self.pending_closure_captures.push(PendingClosureCaptures {
            enclosing_body_id: scope.body_id(),
            closure_depth: self.body_depth.saturating_add(1),
            enclosing_bindings: crate::expr::capture_binding_map(scope, narrowed),
            required: Vec::new(),
        });
    }

    pub(crate) fn finish_pending_closure_captures(&mut self, captures: &mut Vec<HirExpr>) {
        let Some(pending) = self.pending_closure_captures.pop() else {
            return;
        };
        for (id, ty, span) in pending.required {
            let present = captures.iter().any(
                |capture| matches!(capture, HirExpr::Local { id: existing, .. } if existing.raw() == id.raw()),
            );
            if !present {
                captures.push(HirExpr::Local { id, ty, span });
            }
        }
    }
}

struct AssignmentTypeCollector<'a, 'b> {
    types: &'a mut TypeTable,
    function_rets: &'b HashMap<String, TypeId>,
    out: &'a mut HashMap<String, TypeId>,
}

impl Visitor for AssignmentTypeCollector<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExpr::Assignment { target, value, .. } = expr
            && let HirExpr::Global { name, .. } = target.as_ref()
            && let Some(recovered) = recover_expr_ty(value, self.types, self.function_rets)
        {
            self.out
                .entry(name.as_str().to_owned())
                .or_insert(recovered);
        }
        walk_expr(self, expr);
    }
}

fn collect_function_returns(
    decls: &[HirDecl],
    path: &mut Vec<String>,
    out: &mut HashMap<String, TypeId>,
) {
    for decl in decls {
        match decl {
            HirDecl::Function(f) => {
                let qualified = ts_aot_ir_hir::qualified_name(path, f.name.as_str());
                out.entry(qualified.as_str().to_owned()).or_insert(f.ret);
                out.entry(f.name.as_str().to_owned()).or_insert(f.ret);
            }
            HirDecl::Namespace { name, members } => {
                path.push(name.as_str().to_owned());
                collect_function_returns(members, path, out);
                path.pop();
            }
            _ => {}
        }
    }
}

fn recover_decl_types(
    decls: &mut [HirDecl],
    path: &mut Vec<String>,
    types: &mut TypeTable,
    function_rets: &HashMap<String, TypeId>,
    assignment_tys: &HashMap<String, TypeId>,
) {
    for decl in decls.iter_mut() {
        match decl {
            HirDecl::Global {
                name,
                ty,
                init,
                inferred: _,
            } => {
                if !matches!(types.resolve(*ty), None | Some(Type::Error)) {
                    continue;
                }
                let recovered = init
                    .as_ref()
                    .and_then(|expr| recover_expr_ty(expr, types, function_rets))
                    .or_else(|| {
                        let qualified = ts_aot_ir_hir::qualified_name(path, name.as_str());
                        assignment_tys
                            .get(qualified.as_str())
                            .or_else(|| assignment_tys.get(name.as_str()))
                            .copied()
                    });
                if let Some(recovered) = recovered {
                    *ty = recovered;
                }
            }
            HirDecl::Namespace { name, members } => {
                path.push(name.as_str().to_owned());
                recover_decl_types(members, path, types, function_rets, assignment_tys);
                path.pop();
            }
            _ => {}
        }
    }
}

pub(crate) fn recover_init_ty(
    program: &HirProgram,
    types: &mut TypeTable,
    init: &HirExpr,
) -> Option<TypeId> {
    let mut function_rets: HashMap<String, TypeId> = HashMap::new();
    collect_function_returns(&program.declarations, &mut Vec::new(), &mut function_rets);
    recover_expr_ty(init, types, &function_rets)
}

fn recover_expr_ty(
    expr: &HirExpr,
    types: &mut TypeTable,
    function_rets: &HashMap<String, TypeId>,
) -> Option<TypeId> {
    if let Some(ty) = crate::expr::literal_hir_ty(types, expr) {
        return Some(ty);
    }
    if expr.has_static_type() {
        let ty = expr.ty();
        if !matches!(types.resolve(ty), None | Some(Type::Error)) {
            return Some(ty);
        }
    }
    match expr {
        HirExpr::Binary { op, lhs, rhs, .. } => {
            recover_binary_ty(*op, lhs, rhs, types, function_rets)
        }
        HirExpr::Unary { op, expr, .. } => match op {
            HirUnaryOp::Not => Some(types.intern(&Type::Bool)),
            HirUnaryOp::TypeOf => Some(types.intern(&Type::String)),
            HirUnaryOp::Neg | HirUnaryOp::BitNot => {
                let inner = recover_expr_ty(expr, types, function_rets)?;
                match types.resolve(inner) {
                    Some(Type::BigInt) => Some(inner),
                    Some(Type::F32 | Type::F64) => Some(types.intern(&Type::F64)),
                    _ => Some(types.intern(&Type::I64)),
                }
            }
            _ => None,
        },
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => {
            let then_ty = recover_expr_ty(then_branch, types, function_rets)?;
            let else_ty = recover_expr_ty(else_branch, types, function_rets)?;
            if then_ty == else_ty {
                Some(then_ty)
            } else {
                join_numeric_ty(then_ty, else_ty, types)
            }
        }
        HirExpr::Call { callee, .. } => match callee {
            HirCallee::Runtime { ty, .. } => Some(*ty),
            HirCallee::Indirect(inner) => match inner.as_ref() {
                HirExpr::Global { name, .. } => function_rets.get(name.as_str()).copied(),
                _ => None,
            },
            _ => None,
        },
        HirExpr::TypeAssertion { target, .. } => Some(*target),
        _ => None,
    }
}

fn recover_binary_ty(
    op: HirBinaryOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    types: &mut TypeTable,
    function_rets: &HashMap<String, TypeId>,
) -> Option<TypeId> {
    match op {
        HirBinaryOp::Eq
        | HirBinaryOp::Ne
        | HirBinaryOp::StrictEq
        | HirBinaryOp::StrictNe
        | HirBinaryOp::Lt
        | HirBinaryOp::Le
        | HirBinaryOp::Gt
        | HirBinaryOp::Ge
        | HirBinaryOp::In
        | HirBinaryOp::InstanceOf => Some(types.intern(&Type::Bool)),
        HirBinaryOp::And | HirBinaryOp::Or => recover_expr_ty(lhs, types, function_rets)
            .or_else(|| recover_expr_ty(rhs, types, function_rets)),
        HirBinaryOp::Coalesce => {
            let recovered = recover_expr_ty(lhs, types, function_rets);
            let inner = recovered.and_then(|ty| match types.resolve(ty) {
                Some(Type::Optional { inner, .. }) => Some(*inner),
                _ => None,
            });
            inner
                .or(recovered)
                .or_else(|| recover_expr_ty(rhs, types, function_rets))
        }
        HirBinaryOp::Add => {
            let then_ty = recover_expr_ty(lhs, types, function_rets);
            let else_ty = recover_expr_ty(rhs, types, function_rets);
            if is_string_ty(then_ty, types) || is_string_ty(else_ty, types) {
                Some(types.intern(&Type::String))
            } else {
                join_numeric_ty(then_ty?, else_ty?, types)
            }
        }
        HirBinaryOp::Div => {
            let then_ty = recover_expr_ty(lhs, types, function_rets)?;
            let else_ty = recover_expr_ty(rhs, types, function_rets)?;
            join_numeric_ty(then_ty, else_ty, types).map(|_| types.intern(&Type::F64))
        }
        HirBinaryOp::Sub
        | HirBinaryOp::Mul
        | HirBinaryOp::Mod
        | HirBinaryOp::BitAnd
        | HirBinaryOp::BitOr
        | HirBinaryOp::BitXor
        | HirBinaryOp::Shl
        | HirBinaryOp::Shr
        | HirBinaryOp::Usr
        | HirBinaryOp::Exp => {
            let then_ty = recover_expr_ty(lhs, types, function_rets)?;
            let else_ty = recover_expr_ty(rhs, types, function_rets)?;
            join_numeric_ty(then_ty, else_ty, types)
        }
    }
}

fn join_numeric_ty(a: TypeId, b: TypeId, types: &mut TypeTable) -> Option<TypeId> {
    if a == b {
        return Some(a);
    }
    let widen = |ty: TypeId| {
        matches!(
            types.resolve(ty),
            Some(Type::F32 | Type::F64 | Type::BigInt)
        )
    };
    if widen(a) || widen(b) {
        if matches!(types.resolve(a), Some(Type::BigInt))
            && matches!(types.resolve(b), Some(Type::BigInt))
        {
            return Some(a);
        }
        return Some(types.intern(&Type::F64));
    }
    if matches!(
        types.resolve(a),
        Some(
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
        )
    ) && matches!(
        types.resolve(b),
        Some(
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
        )
    ) {
        return Some(types.intern(&Type::I64));
    }
    None
}

fn is_string_ty(ty: Option<TypeId>, types: &TypeTable) -> bool {
    ty.is_some_and(|ty| matches!(types.resolve(ty), Some(Type::String)))
}

fn array_element_mismatch(ret: TypeId, value: &HirExpr, types: &TypeTable) -> bool {
    let HirExpr::ArrayLiteral { ty, .. } = value else {
        return false;
    };
    let Some(Type::Array { element: declared }) = types.resolve(ret) else {
        return false;
    };
    match types.resolve(*ty) {
        Some(Type::Array { element: actual }) => declared != actual,
        _ => true,
    }
}

fn peel_optional(types: &TypeTable, ty: TypeId) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => peel_optional(types, *inner),
        Some(_) => Some(ty),
        None => None,
    }
}

fn array_push_argument_ty(types: &TypeTable, callee: &HirCallee) -> Option<TypeId> {
    let HirCallee::Indirect(inner) = callee else {
        return None;
    };
    let HirExpr::Field {
        owner, field_name, ..
    } = inner.as_ref()
    else {
        return None;
    };
    if field_name.as_str() != "push" {
        return None;
    }
    let owner_ty = peel_optional(types, static_expr_ty(owner)?)?;
    match types.resolve(owner_ty) {
        Some(Type::Array { element }) => Some(*element),
        _ => None,
    }
}

pub(crate) fn coerce_array_literal_to_declared(
    value: &mut HirExpr,
    declared_ty: TypeId,
    types: &mut TypeTable,
) {
    if let HirExpr::Ternary {
        then_branch,
        else_branch,
        ..
    } = value
    {
        coerce_array_literal_to_declared(then_branch, declared_ty, types);
        coerce_array_literal_to_declared(else_branch, declared_ty, types);
        return;
    }
    if let HirExpr::New { callee, ty, .. } = value
        && matches!(callee.as_ref(), HirExpr::Global { name, .. } if name.as_str() == "Array")
    {
        *ty = peel_optional(types, declared_ty).unwrap_or(declared_ty);
        return;
    }
    let declared_ty = peel_optional(types, declared_ty).unwrap_or(declared_ty);
    let mismatch = array_element_mismatch(declared_ty, value, types);
    let HirExpr::ArrayLiteral { ty, elements, .. } = value else {
        return;
    };
    let declared_element = match types.resolve(declared_ty) {
        Some(Type::Array { element }) => *element,
        _ => return,
    };
    if mismatch {
        *ty = declared_ty;
    }
    for element in elements.iter_mut() {
        coerce_array_literal_to_declared(element, declared_element, types);
    }
}

fn coerce_return_array_literals(stmts: &mut [HirStmt], ret: TypeId, types: &mut TypeTable) {
    for stmt in stmts.iter_mut() {
        coerce_return_array_literal_stmt(stmt, ret, types);
    }
}

fn coerce_return_array_literal_stmt(stmt: &mut HirStmt, ret: TypeId, types: &mut TypeTable) {
    match stmt {
        HirStmt::Return { value: Some(value) } => {
            coerce_array_literal_to_declared(value, ret, types);
        }
        HirStmt::Block(stmts) => coerce_return_array_literals(stmts, ret, types),
        HirStmt::If {
            then, otherwise, ..
        } => {
            coerce_return_array_literal_stmt(then, ret, types);
            if let Some(otherwise) = otherwise {
                coerce_return_array_literal_stmt(otherwise, ret, types);
            }
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => coerce_return_array_literal_stmt(body, ret, types),
        HirStmt::Switch { cases, .. } => {
            for case in cases {
                coerce_return_array_literals(&mut case.body, ret, types);
            }
        }
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            coerce_return_array_literal_stmt(body, ret, types);
            if let Some(catch) = catch {
                coerce_return_array_literal_stmt(&mut catch.body, ret, types);
            }
            if let Some(finally) = finally {
                coerce_return_array_literal_stmt(finally, ret, types);
            }
        }
        HirStmt::Decl(decl) => match decl {
            HirDecl::Function(function) => {
                coerce_return_array_literals(&mut function.body, function.ret, types);
            }
            HirDecl::Class(class) => {
                for method in &mut class.methods {
                    coerce_return_array_literals(&mut method.body, method.ret, types);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

pub(crate) fn coerce_declared_array_returns(program: &mut HirProgram, types: &mut TypeTable) {
    for decl in &mut program.declarations {
        match decl {
            HirDecl::Function(function) => {
                coerce_return_array_literals(&mut function.body, function.ret, types);
            }
            HirDecl::Class(class) => {
                for method in &mut class.methods {
                    coerce_return_array_literals(&mut method.body, method.ret, types);
                }
            }
            _ => {}
        }
    }
}

pub(crate) const FN_VALUE_MISMATCH_CODE: &str = "E0422";

const FN_VALUE_UNALIGNED_CLOSURE_MESSAGE: &str = "this closure sits where a declared function type is expected, and its \
     return type cannot be reconciled with that type; this AOT target has no adapter that changes a function's return \
     type, so the generated crate would name a function-value variant the target enum does not have; give the closure \
     a return type annotation that matches the declared function type";

const FN_VALUE_UNALIGNED_VALUE_MESSAGE: &str = "this value has a function type whose return type differs from the declared \
     function type it is stored in or passed to; this AOT target has no adapter that changes a function's return type, \
     so the generated crate would name a function-value variant the target enum does not have; give both the same \
     return type";

const FN_VALUE_UNALIGNED_ABSENT_KIND_MESSAGE: &str = "this function value's return type and the declared function type it is \
     stored in or passed to disagree about the absent value: one records `null` and the other records `undefined`. The \
     AOT target stores `null` and `undefined` as one `Option::None` and has no adapter that changes a function value's \
     return type, so the generated crate would name a function-value variant the target enum does not have; a function \
     whose body can complete without returning a value has the `undefined` absent kind, so declare both with the same \
     absent kind (`T | null` or `T | undefined`), or return a value on every path";

#[derive(Default)]
struct FnValueLookups {
    fn_params: HashMap<Atom, Vec<TypeId>>,
    fn_rets: HashMap<Atom, TypeId>,
    method_params: HashMap<(TypeId, Atom), Vec<TypeId>>,
    ctor_params: HashMap<TypeId, Vec<TypeId>>,
    class_parent: HashMap<TypeId, TypeId>,
    field_ty: HashMap<(TypeId, Atom), TypeId>,
    class_by_name: HashMap<Atom, TypeId>,
}

#[derive(Clone)]
struct DeclaredFnSig {
    params: Vec<TypeId>,
    optional: Vec<bool>,
    ret: TypeId,
}

fn collect_fn_value_decl(decl: &HirDecl, out: &mut FnValueLookups) {
    match decl {
        HirDecl::Function(function) => {
            out.fn_params.insert(
                function.name.clone(),
                function.params.iter().map(|param| param.ty).collect(),
            );
            out.fn_rets.insert(function.name.clone(), function.ret);
        }
        HirDecl::Class(class) => {
            out.class_by_name.insert(class.name.clone(), class.ty);
            for field in &class.fields {
                out.field_ty
                    .insert((class.ty, field.name.clone()), field.ty);
            }
            for method in &class.methods {
                let instance = method
                    .params
                    .first()
                    .is_some_and(|param| param.name.as_str() == "this");
                let params: Vec<TypeId> = method
                    .params
                    .iter()
                    .skip(usize::from(instance))
                    .map(|param| param.ty)
                    .collect();
                if method.name.as_str() == "constructor" {
                    out.ctor_params.insert(class.ty, params);
                } else if instance {
                    out.method_params
                        .insert((class.ty, method.name.clone()), params);
                }
            }
        }
        HirDecl::Namespace { members, .. } => {
            for member in members {
                collect_fn_value_decl(member, out);
            }
        }
        _ => {}
    }
}

fn collect_class_parents(decls: &[HirDecl], out: &mut Vec<(TypeId, Atom)>) {
    for decl in decls {
        match decl {
            HirDecl::Class(class) => {
                if let Some(parent) = &class.extends {
                    out.push((class.ty, parent.clone()));
                }
            }
            HirDecl::Namespace { members, .. } => collect_class_parents(members, out),
            _ => {}
        }
    }
}

fn collect_fn_value_lookups(program: &HirProgram) -> FnValueLookups {
    let mut out = FnValueLookups::default();
    for decl in &program.declarations {
        collect_fn_value_decl(decl, &mut out);
    }
    for (class_ty, fields) in &program.class_fields {
        for field in fields {
            out.field_ty
                .insert((*class_ty, field.name.clone()), field.ty);
        }
    }
    let mut parents: Vec<(TypeId, Atom)> = Vec::new();
    collect_class_parents(&program.declarations, &mut parents);
    for (class_ty, parent) in parents {
        if let Some(parent_ty) = out.class_by_name.get(&parent).copied() {
            out.class_parent.insert(class_ty, parent_ty);
        }
    }
    out
}

fn static_expr_ty(expr: &HirExpr) -> Option<TypeId> {
    match expr {
        HirExpr::Unit(_)
        | HirExpr::Null(_)
        | HirExpr::Undefined(_)
        | HirExpr::Bool(_, _)
        | HirExpr::Int(_, _)
        | HirExpr::Float(_, _)
        | HirExpr::String(_, _) => None,
        other => Some(other.ty()),
    }
}

fn type_mentions_generic(types: &TypeTable, ty: TypeId) -> bool {
    match types.resolve(ty) {
        Some(Type::GenericParam { .. }) => true,
        Some(Type::Array { element } | Type::Optional { inner: element, .. }) => {
            type_mentions_generic(types, *element)
        }
        Some(Type::Result { ok, err }) => {
            type_mentions_generic(types, *ok) || type_mentions_generic(types, *err)
        }
        Some(Type::Promise { ok, err }) => {
            type_mentions_generic(types, *ok)
                || err.is_some_and(|e| type_mentions_generic(types, e))
        }
        Some(Type::WeakMap { key, value }) => {
            type_mentions_generic(types, *key) || type_mentions_generic(types, *value)
        }
        Some(Type::WeakSet { key }) => type_mentions_generic(types, *key),
        Some(Type::WeakRef { target }) => type_mentions_generic(types, *target),
        Some(Type::Fn {
            params, ret, err, ..
        }) => {
            params.iter().any(|p| type_mentions_generic(types, *p))
                || type_mentions_generic(types, *ret)
                || err.is_some_and(|e| type_mentions_generic(types, e))
        }
        Some(
            Type::Tuple { elements }
            | Type::Union { variants: elements }
            | Type::Intersection { parts: elements },
        ) => elements.iter().any(|e| type_mentions_generic(types, *e)),
        _ => false,
    }
}

fn is_numeric_ty(ty: Option<&Type>) -> bool {
    matches!(
        ty,
        Some(
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::F32
                | Type::F64
        )
    )
}

fn value_satisfies(value: &HirExpr, predicate: &impl Fn(&HirExpr) -> bool) -> bool {
    match value {
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => value_satisfies(then_branch, predicate) && value_satisfies(else_branch, predicate),
        other => predicate(other),
    }
}

fn returns_satisfy(stmts: &[HirStmt], predicate: &impl Fn(&HirExpr) -> bool) -> bool {
    stmts
        .iter()
        .all(|stmt| stmt_returns_satisfy(stmt, predicate))
}

fn stmt_returns_satisfy(stmt: &HirStmt, predicate: &impl Fn(&HirExpr) -> bool) -> bool {
    match stmt {
        HirStmt::Return { value: Some(value) } => value_satisfies(value, predicate),
        HirStmt::Return { value: None } => false,
        HirStmt::Block(inner) => returns_satisfy(inner, predicate),
        HirStmt::If {
            then, otherwise, ..
        } => {
            stmt_returns_satisfy(then, predicate)
                && otherwise
                    .as_deref()
                    .is_none_or(|otherwise| stmt_returns_satisfy(otherwise, predicate))
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => stmt_returns_satisfy(body, predicate),
        HirStmt::Switch { cases, .. } => cases
            .iter()
            .all(|case| returns_satisfy(&case.body, predicate)),
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            stmt_returns_satisfy(body, predicate)
                && catch
                    .as_ref()
                    .is_none_or(|catch| stmt_returns_satisfy(&catch.body, predicate))
                && finally
                    .as_deref()
                    .is_none_or(|finally| stmt_returns_satisfy(finally, predicate))
        }
        _ => true,
    }
}

fn only_array_literal_returns(stmts: &[HirStmt]) -> bool {
    returns_satisfy(stmts, &|value| {
        matches!(value, HirExpr::ArrayLiteral { .. })
    })
}

fn no_object_literal_returns(stmts: &[HirStmt]) -> bool {
    returns_satisfy(stmts, &|value| {
        !matches!(value, HirExpr::ObjectLiteral { .. })
    })
}

fn never_completes_normally(stmts: &[HirStmt]) -> bool {
    stmts
        .last()
        .is_some_and(|stmt| stmt.completion() == Completion::Throws)
}

fn void_completions_to_undefined(stmts: &mut [HirStmt], span: CoreSpan) {
    for stmt in stmts.iter_mut() {
        void_completion_to_undefined_stmt(stmt, span);
    }
}

fn void_completion_to_undefined_stmt(stmt: &mut HirStmt, span: CoreSpan) {
    match stmt {
        HirStmt::Return { value } => {
            if value.is_none() {
                *value = Some(HirExpr::Undefined(span));
            }
        }
        HirStmt::Block(inner) => void_completions_to_undefined(inner, span),
        HirStmt::If {
            then, otherwise, ..
        } => {
            void_completion_to_undefined_stmt(then, span);
            if let Some(otherwise) = otherwise {
                void_completion_to_undefined_stmt(otherwise, span);
            }
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => void_completion_to_undefined_stmt(body, span),
        HirStmt::Switch { cases, .. } => {
            for case in cases {
                void_completions_to_undefined(&mut case.body, span);
            }
        }
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            void_completion_to_undefined_stmt(body, span);
            if let Some(catch) = catch {
                void_completion_to_undefined_stmt(&mut catch.body, span);
            }
            if let Some(finally) = finally {
                void_completion_to_undefined_stmt(finally, span);
            }
        }
        _ => {}
    }
}

struct FnValueAligner<'a> {
    lookups: &'a FnValueLookups,
    types: &'a mut TypeTable,
    diagnostics: &'a mut DiagnosticBag,
}

impl FnValueAligner<'_> {
    fn fn_sig(&self, ty: TypeId) -> Option<DeclaredFnSig> {
        match self.types.resolve(ty) {
            Some(Type::Fn {
                params,
                optional,
                ret,
                ..
            }) => Some(DeclaredFnSig {
                params: params.clone(),
                optional: optional.clone(),
                ret: *ret,
            }),
            _ => None,
        }
    }

    fn named_fn_sig(&self, name: &Atom) -> Option<DeclaredFnSig> {
        let params = self.lookups.fn_params.get(name)?;
        let ret = self.lookups.fn_rets.get(name)?;
        Some(DeclaredFnSig {
            params: params.clone(),
            optional: Vec::new(),
            ret: *ret,
        })
    }

    fn expr_fn_sig(&self, expr: &HirExpr) -> Option<DeclaredFnSig> {
        if let HirExpr::Global { ty, .. } = expr
            && let Some(sig) = self.fn_sig(*ty)
        {
            return Some(sig);
        }
        match expr {
            HirExpr::Global { name, .. } => self.named_fn_sig(name),
            other => self.fn_sig(static_expr_ty(other)?),
        }
    }

    fn effective_ret(&self, ty: TypeId) -> TypeId {
        match self.types.resolve(ty) {
            Some(Type::Result { ok, .. }) => *ok,
            _ => ty,
        }
    }

    fn opaque_ret(&self, ty: TypeId) -> bool {
        matches!(
            self.types.resolve(ty),
            None | Some(
                Type::Error
                    | Type::Promise { .. }
                    | Type::Generator { .. }
                    | Type::GeneratorResult { .. }
                    | Type::GenericParam { .. }
            )
        )
    }

    fn ret_alignable(&self, own: TypeId, declared: TypeId) -> bool {
        if own == declared {
            return true;
        }
        let own_ty = self.types.resolve(own);
        let declared_ty = self.types.resolve(declared);
        if matches!(declared_ty, Some(Type::Void)) {
            return !matches!(own_ty, None | Some(Type::Error));
        }
        if matches!(own_ty, None | Some(Type::Error)) {
            return false;
        }
        if is_numeric_ty(own_ty) && is_numeric_ty(declared_ty) {
            return true;
        }
        if matches!(own_ty, Some(Type::Fn { .. })) && matches!(declared_ty, Some(Type::Fn { .. })) {
            return true;
        }
        if let Some(Type::Optional { inner, nullish }) = declared_ty {
            if matches!(own_ty, Some(Type::Null)) {
                return nullish.null;
            }
            if matches!(own_ty, Some(Type::Void)) {
                return nullish.undefined;
            }
            return self.ret_alignable(own, *inner);
        }
        matches!(declared_ty, Some(Type::Array { .. }))
            && matches!(own_ty, Some(Type::Array { .. }))
    }

    fn void_completion_to_undefined(&self, own: TypeId, declared: TypeId) -> bool {
        matches!(self.types.resolve(own), Some(Type::Void))
            && matches!(
                self.types.resolve(declared),
                Some(Type::Optional { nullish, .. }) if nullish.undefined
            )
    }

    fn opaque_ret_alignable(&self, body: &[HirStmt], own: TypeId, declared: TypeId) -> bool {
        if !matches!(self.types.resolve(own), None | Some(Type::Error))
            || !body.last().is_some_and(HirStmt::is_terminal)
        {
            return false;
        }
        match self.types.resolve(declared) {
            Some(Type::Array { .. }) => only_array_literal_returns(body),
            Some(Type::Promise { .. }) => no_object_literal_returns(body),
            _ => false,
        }
    }

    fn refuse(&mut self, span: CoreSpan, message: &str) {
        self.diagnostics
            .push(Diagnostic::error(FN_VALUE_MISMATCH_CODE, message, span));
    }

    fn absent_kind_mismatch(&self, own: TypeId, declared: TypeId) -> bool {
        match (self.types.resolve(own), self.types.resolve(declared)) {
            (
                Some(Type::Optional {
                    inner: own_inner,
                    nullish: own_kinds,
                }),
                Some(Type::Optional {
                    inner: declared_inner,
                    nullish: declared_kinds,
                }),
            ) => own_inner == declared_inner && own_kinds != declared_kinds,
            _ => false,
        }
    }

    fn check_signature(
        &mut self,
        span: CoreSpan,
        actual: Option<DeclaredFnSig>,
        declared: Option<DeclaredFnSig>,
    ) {
        let (Some(actual), Some(declared)) = (actual, declared) else {
            return;
        };
        let actual_ret = self.effective_ret(actual.ret);
        let declared_ret = self.effective_ret(declared.ret);
        if actual_ret == declared_ret
            || self.opaque_ret(actual_ret)
            || self.opaque_ret(declared_ret)
            || type_mentions_generic(self.types, actual_ret)
            || type_mentions_generic(self.types, declared_ret)
        {
            return;
        }
        if self.absent_kind_mismatch(actual_ret, declared_ret) {
            self.refuse(span, FN_VALUE_UNALIGNED_ABSENT_KIND_MESSAGE);
        } else {
            self.refuse(span, FN_VALUE_UNALIGNED_VALUE_MESSAGE);
        }
    }

    fn callee_params(&self, callee: &HirCallee) -> Option<Vec<TypeId>> {
        match callee {
            HirCallee::Indirect(inner) => self.callee_expr_params(inner),
            HirCallee::Runtime { ty, .. } => self.fn_sig(*ty).map(|sig| sig.params),
            _ => None,
        }
    }

    fn callee_expr_params(&self, inner: &HirExpr) -> Option<Vec<TypeId>> {
        match inner {
            HirExpr::Global { name, ty, .. } => {
                if let Some(sig) = self.fn_sig(*ty) {
                    return Some(sig.params);
                }
                self.lookups.fn_params.get(name).cloned()
            }
            HirExpr::Field {
                owner,
                field_name,
                ty,
                ..
            } => {
                if let Some(owner_ty) = static_expr_ty(owner)
                    && let Some(params) = self.method_params_for(owner_ty, field_name)
                {
                    return Some(params);
                }
                self.fn_sig(*ty).map(|sig| sig.params)
            }
            HirExpr::Local { ty, .. } => self.fn_sig(*ty).map(|sig| sig.params),
            other => static_expr_ty(other)
                .and_then(|ty| self.fn_sig(ty))
                .map(|sig| sig.params),
        }
    }

    fn method_params_for(&self, owner_ty: TypeId, name: &Atom) -> Option<Vec<TypeId>> {
        let mut current = match self.types.resolve(owner_ty) {
            Some(Type::Optional { inner, .. }) => *inner,
            _ => owner_ty,
        };
        for _ in 0..64 {
            if let Some(params) = self.lookups.method_params.get(&(current, name.clone())) {
                return Some(params.clone());
            }
            current = *self.lookups.class_parent.get(&current)?;
        }
        None
    }

    fn align_decls(&mut self, decls: &mut [HirDecl]) {
        for decl in decls {
            self.align_decl(decl);
        }
    }

    fn align_decl(&mut self, decl: &mut HirDecl) {
        match decl {
            HirDecl::Function(function) => {
                let ret = function.ret;
                self.align_block(&mut function.body, ret, false);
            }
            HirDecl::Class(class) => {
                for method in &mut class.methods {
                    let ret = method.ret;
                    self.align_block(&mut method.body, ret, false);
                }
            }
            HirDecl::Global {
                ty,
                init: Some(init),
                ..
            } => {
                let ty = *ty;
                self.align_expr(init, Some(ty));
            }
            HirDecl::Namespace { members, .. } => self.align_decls(members),
            _ => {}
        }
    }

    fn align_block(&mut self, stmts: &mut [HirStmt], ret: TypeId, void_body: bool) {
        for stmt in stmts {
            self.align_stmt(stmt, ret, void_body);
        }
    }

    fn align_stmt(&mut self, stmt: &mut HirStmt, ret: TypeId, void_body: bool) {
        let mut replacement: Option<HirStmt> = None;
        match stmt {
            HirStmt::Block(stmts) => self.align_block(stmts, ret, void_body),
            HirStmt::Let {
                ty,
                init: Some(init),
                ..
            } => {
                let ty = *ty;
                self.align_expr(init, Some(ty));
            }
            HirStmt::Expr { expr } => self.align_expr(expr, None),
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                self.align_expr(cond, None);
                self.align_stmt(then, ret, void_body);
                if let Some(otherwise) = otherwise {
                    self.align_stmt(otherwise, ret, void_body);
                }
            }
            HirStmt::While { cond, body } => {
                self.align_expr(cond, None);
                self.align_stmt(body, ret, void_body);
            }
            HirStmt::DoWhile { body, cond } => {
                self.align_stmt(body, ret, void_body);
                self.align_expr(cond, None);
            }
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                self.align_expr(iter, None);
                self.align_stmt(body, ret, void_body);
            }
            HirStmt::Switch { disc, cases } => {
                self.align_expr(disc, None);
                for case in cases {
                    if let Some(test) = &mut case.test {
                        self.align_expr(test, None);
                    }
                    self.align_block(&mut case.body, ret, void_body);
                }
            }
            HirStmt::Return { value: Some(value) } if void_body => {
                let span = value.span();
                let mut taken = std::mem::replace(value, HirExpr::Unit(span));
                self.align_expr(&mut taken, None);
                replacement = Some(HirStmt::Block(vec![
                    HirStmt::Expr { expr: taken },
                    HirStmt::Return { value: None },
                ]));
            }
            HirStmt::Return { value: Some(value) } => {
                if matches!(self.types.resolve(ret), Some(Type::Error)) {
                    self.align_expr(value, None);
                } else {
                    coerce_array_literal_to_declared(value, ret, self.types);
                    self.align_expr(value, Some(ret));
                }
            }
            HirStmt::Throw { expr } => self.align_expr(expr, None),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.align_stmt(body, ret, void_body);
                if let Some(catch) = catch {
                    self.align_stmt(&mut catch.body, ret, void_body);
                }
                if let Some(finally) = finally {
                    self.align_stmt(finally, ret, void_body);
                }
            }
            HirStmt::Decl(decl) => self.align_decl(decl),
            _ => {}
        }
        if let Some(replacement) = replacement {
            *stmt = replacement;
        }
    }

    fn align_expr(&mut self, expr: &mut HirExpr, expected: Option<TypeId>) {
        if matches!(expr, HirExpr::Closure { .. }) {
            self.align_closure(expr, expected);
            return;
        }
        if let Some(expected) = expected {
            let actual = self.expr_fn_sig(expr);
            if actual.is_some() {
                let declared = self.fn_sig(expected);
                self.check_signature(expr.span(), actual, declared);
            }
        }
        match expr {
            HirExpr::Call { callee, args, .. } => {
                let params = self.callee_params(callee);
                for (index, arg) in args.iter_mut().enumerate() {
                    let arg_expected = params
                        .as_ref()
                        .and_then(|params| params.get(index).copied())
                        .or_else(|| array_push_argument_ty(self.types, callee));
                    self.align_expr(arg, arg_expected);
                }
                if let HirCallee::Indirect(inner) = callee {
                    self.align_expr(inner, None);
                }
            }
            HirExpr::New {
                callee, args, ty, ..
            } => {
                if matches!(callee.as_ref(), HirExpr::Global { name, .. } if name.as_str() == "Array")
                    && matches!(
                        self.types.resolve(*ty),
                        None | Some(Type::Error | Type::Array { .. })
                    )
                {
                    let array = expected
                        .and_then(|expected| peel_optional(self.types, expected))
                        .filter(|expected| {
                            matches!(self.types.resolve(*expected), Some(Type::Array { .. }))
                        });
                    if let Some(array) = array {
                        *ty = array;
                    }
                }
                let ctor = self.lookups.ctor_params.get(ty).cloned();
                for (index, arg) in args.iter_mut().enumerate() {
                    let arg_expected = ctor.as_ref().and_then(|params| params.get(index).copied());
                    self.align_expr(arg, arg_expected);
                }
                self.align_expr(callee, None);
            }
            HirExpr::ArrayLiteral { elements, ty, .. } => {
                let direct_array = expected
                    .and_then(|expected| peel_optional(self.types, expected))
                    .filter(|expected| {
                        matches!(self.types.resolve(*expected), Some(Type::Array { .. }))
                    });
                if let Some(direct_array) = direct_array {
                    *ty = direct_array;
                }
                let peeled = expected.and_then(|expected| peel_optional(self.types, expected));
                let element = match peeled.and_then(|peeled| match self.types.resolve(peeled) {
                    Some(Type::Array { element }) => Some(*element),
                    _ => None,
                }) {
                    Some(element) => Some(element),
                    None => match self.types.resolve(*ty) {
                        Some(Type::Array { element }) => Some(*element),
                        _ => None,
                    },
                };
                let element = element.filter(|element| {
                    !matches!(self.types.resolve(*element), None | Some(Type::Error))
                });
                let tuple_elements = peeled.and_then(|peeled| match self.types.resolve(peeled) {
                    Some(Type::Tuple { elements }) => Some(elements.clone()),
                    _ => None,
                });
                if let Some(tuple_elements) = tuple_elements {
                    for (index, item) in elements.iter_mut().enumerate() {
                        self.align_expr(item, tuple_elements.get(index).copied());
                    }
                } else {
                    for item in elements.iter_mut() {
                        self.align_expr(item, element);
                    }
                }
            }
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ty,
                ..
            } => {
                self.align_expr(cond, None);
                let branch = expected.or(Some(*ty));
                self.align_expr(then_branch, branch);
                self.align_expr(else_branch, branch);
            }
            HirExpr::Sequence { exprs, ty, .. } => {
                let last = exprs.len().saturating_sub(1);
                let branch = expected.or(Some(*ty));
                for (index, item) in exprs.iter_mut().enumerate() {
                    if index == last {
                        self.align_expr(item, branch);
                    } else {
                        self.align_expr(item, None);
                    }
                }
            }
            HirExpr::Assignment { target, value, .. } => {
                self.align_expr(target, None);
                let target_ty = static_expr_ty(target);
                self.align_expr(value, target_ty);
            }
            HirExpr::Binary {
                op: HirBinaryOp::Coalesce,
                lhs,
                rhs,
                ..
            } => {
                self.align_expr(lhs, expected);
                self.align_expr(rhs, expected);
            }
            HirExpr::Binary { lhs, rhs, .. } => {
                self.align_expr(lhs, None);
                self.align_expr(rhs, None);
            }
            HirExpr::CompoundUpdate { target, rhs, .. } => {
                self.align_expr(target, None);
                self.align_expr(rhs, None);
            }
            HirExpr::TypeAssertion { expr, target, .. } => {
                let asserted = matches!(
                    self.types.resolve(*target),
                    Some(Type::Array { .. } | Type::Tuple { .. })
                )
                .then_some(*target);
                self.align_expr(expr, asserted);
            }
            HirExpr::Unary { expr, .. }
            | HirExpr::Await { expr, .. }
            | HirExpr::OptionalChain { base: expr, .. } => self.align_expr(expr, None),
            HirExpr::Field { owner, .. } => self.align_expr(owner, None),
            HirExpr::Index { owner, index, .. } => {
                self.align_expr(owner, None);
                self.align_expr(index, None);
            }
            HirExpr::StructLiteral { fields, .. } => {
                for (_, value) in fields {
                    self.align_expr(value, None);
                }
            }
            HirExpr::ObjectLiteral { fields, .. } => {
                for field in fields {
                    match field {
                        ts_aot_ir_hir::ObjectLiteralField::Property { value, .. }
                        | ts_aot_ir_hir::ObjectLiteralField::Spread(value) => {
                            self.align_expr(value, None);
                        }
                    }
                }
            }
            HirExpr::Template {
                tag, expressions, ..
            } => {
                if let Some(tag) = tag {
                    self.align_expr(tag, None);
                }
                for item in expressions {
                    self.align_expr(item, None);
                }
            }
            HirExpr::Yield {
                expr: Some(item), ..
            } => self.align_expr(item, None),
            HirExpr::Import { source, .. } => self.align_expr(source, None),
            HirExpr::DefaultConstruct { .. }
            | HirExpr::Unit(_)
            | HirExpr::Bool(_, _)
            | HirExpr::Int(_, _)
            | HirExpr::Float(_, _)
            | HirExpr::String(_, _)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Local { .. }
            | HirExpr::Global { .. }
            | HirExpr::Yield { expr: None, .. }
            | HirExpr::RegExp { .. }
            | HirExpr::BigInt { .. }
            | HirExpr::Closure { .. } => {}
        }
    }

    fn align_closure(&mut self, expr: &mut HirExpr, expected: Option<TypeId>) {
        let declared = expected.and_then(|expected| self.fn_sig(expected));
        let HirExpr::Closure { ty, body, span, .. } = expr else {
            return;
        };
        let span = *span;
        let own = self.fn_sig(*ty);
        let mut ret = own.as_ref().map_or(TypeId::from_raw(0), |sig| sig.ret);
        if let (Some(declared), Some(actual)) = (declared, own)
            && actual.params == declared.params
            && actual.optional == declared.optional
            && actual.ret != declared.ret
            && !type_mentions_generic(self.types, declared.ret)
        {
            let throw_only = matches!(self.types.resolve(actual.ret), Some(Type::Void))
                && !matches!(self.types.resolve(declared.ret), None | Some(Type::Error))
                && never_completes_normally(body);
            if self.ret_alignable(actual.ret, declared.ret)
                || self.opaque_ret_alignable(body, actual.ret, declared.ret)
                || throw_only
            {
                if self.void_completion_to_undefined(actual.ret, declared.ret) {
                    void_completions_to_undefined(body, span);
                    if !body.last().is_some_and(HirStmt::is_terminal) {
                        body.push(HirStmt::Return {
                            value: Some(HirExpr::Undefined(span)),
                        });
                    }
                }
                *ty = expected.expect("a declared signature implies an expected type");
                ret = declared.ret;
            } else {
                self.refuse(span, FN_VALUE_UNALIGNED_CLOSURE_MESSAGE);
            }
        }
        let void_body = matches!(self.types.resolve(ret), Some(Type::Void));
        self.align_block(body, ret, void_body);
    }
}

pub(crate) fn align_contextual_fn_values(senv: &mut SkeletonEnv<'_>) {
    let lookups = collect_fn_value_lookups(senv.program);
    let program = &mut *senv.program;
    let types = &mut *senv.types;
    let diagnostics = &mut *senv.diagnostics;
    let mut aligner = FnValueAligner {
        lookups: &lookups,
        types,
        diagnostics,
    };
    for (class_ty, entries) in &mut program.class_field_inits {
        for (name, init) in entries {
            if let Some(field_ty) = lookups.field_ty.get(&(*class_ty, name.clone())).copied() {
                aligner.align_expr(init, Some(field_ty));
            }
        }
    }
    aligner.align_decls(&mut program.declarations);
}
