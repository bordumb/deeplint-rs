use crate::config::Config;
use crate::model::{Context, EnumFact, Finding, Function, ReceiverKind, StructFact};
use crate::rules_common::{
    ImportScopes, ModuleAliasMap, emit, is_exempt_similarity_pair, nested_statements, normalized,
    prefix, resolve_type_or_call, span_site,
};
use crate::source::Inventory;
use proc_macro2::Span;
use quote::ToTokens;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::visit::Visit;

pub(crate) fn evaluate_slop(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    imports: &ImportScopes,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    boolean_state_machines(inv, config, context, out);
    wildcard_internal_enum_matches(inv, aliases, imports, config, context, out);
    weak_test_assertions(inv, config, context, out);
    micro_helper_duplications(inv, config, context, out);
}

fn boolean_state_machines(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let threshold = config.review.boolean_state_fields.unwrap_or(3);
    for s in inv
        .structs
        .iter()
        .filter(|s| s.selected && !s.is_test && !s.is_config_or_cli_dto)
    {
        if s.bool_fields.len() < threshold {
            continue;
        }
        let mutated = collect_mutated_bool_fields(s, inv);
        if mutated.len() < 2 {
            continue;
        }
        emit(
            out,
            config,
            context,
            "boolean-state-machine",
            &s.site,
            format!(
                "{} tracks mutable state across {} boolean fields ({} mutated after construction: {}). Consider modeling valid lifecycle phases with an enum so illegal flag combinations become unrepresentable; retain separate flags if every combination is independently valid.",
                s.name,
                s.bool_fields.len(),
                mutated.len(),
                mutated.join(", ")
            ),
            json!({
                "owner": s.name,
                "bool_fields": s.bool_fields,
                "mutated_fields": mutated,
                "option_fields": s.option_fields,
                "threshold": threshold,
            }),
        );
    }
}

fn collect_mutated_bool_fields(s: &StructFact, inv: &Inventory) -> Vec<String> {
    let Some(struct_ident) = s.name.rsplit("::").next() else {
        return Vec::new();
    };
    let bool_set: BTreeSet<&str> = s.bool_fields.iter().map(String::as_str).collect();
    let mut mutated = BTreeSet::new();
    for f in inv
        .functions
        .iter()
        .filter(|f| !f.is_test && prefix(&s.module, &f.module, "::"))
    {
        let target_vars = struct_receiver_vars(s, struct_ident, f);
        let mut visitor = BoolMutationVisitor {
            struct_ident,
            owns_value_self: f.receiver_kind == Some(ReceiverKind::Value)
                && target_vars.contains("self"),
            bool_set: &bool_set,
            target_vars: &target_vars,
            mutated: &mut mutated,
        };
        visitor.visit_block(&f.body);
    }
    s.bool_fields
        .iter()
        .filter(|field| mutated.contains(field.as_str()))
        .cloned()
        .collect()
}

fn struct_receiver_vars(s: &StructFact, struct_ident: &str, f: &Function) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    if impl_self_path(&f.name).as_deref() == Some(s.name.as_str()) {
        vars.insert("self".to_string());
    }
    let mentions_struct = f
        .param_types
        .iter()
        .any(|ty| ty.rsplit("::").next() == Some(struct_ident));
    if mentions_struct {
        vars.extend(f.params.iter().filter(|p| *p != "self").cloned());
    }
    let mut binder = LocalStructBinder {
        struct_ident,
        vars: &mut vars,
    };
    binder.visit_block(&f.body);
    vars
}

fn impl_self_path(fn_name: &str) -> Option<String> {
    let (owner, _) = fn_name.rsplit_once("::")?;
    Some(owner.split('<').next().unwrap_or(owner).to_string())
}

struct LocalStructBinder<'a> {
    struct_ident: &'a str,
    vars: &'a mut BTreeSet<String>,
}

impl<'ast> Visit<'ast> for LocalStructBinder<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_local(&mut self, node: &'ast syn::Local) {
        let init_mentions = node.init.as_ref().is_some_and(|init| {
            init.expr
                .to_token_stream()
                .to_string()
                .contains(self.struct_ident)
        });
        let pat_mentions = matches!(&node.pat, syn::Pat::Type(pt) if pt.ty.to_token_stream().to_string().contains(self.struct_ident));
        if (init_mentions || pat_mentions)
            && let Some(ident) = local_pat_ident(&node.pat)
        {
            self.vars.insert(ident);
        }
        syn::visit::visit_local(self, node);
    }
}

fn local_pat_ident(pat: &syn::Pat) -> Option<String> {
    match pat {
        syn::Pat::Ident(pi) => Some(pi.ident.to_string()),
        syn::Pat::Type(pt) => local_pat_ident(&pt.pat),
        _ => None,
    }
}

struct BoolMutationVisitor<'a> {
    struct_ident: &'a str,
    owns_value_self: bool,
    bool_set: &'a BTreeSet<&'a str>,
    target_vars: &'a BTreeSet<String>,
    mutated: &'a mut BTreeSet<String>,
}

impl<'ast> Visit<'ast> for BoolMutationVisitor<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
        if let Some(member) = target_field_member(&node.left, self.target_vars, self.bool_set) {
            self.mutated.insert(member);
        } else if expr_base_ident(&node.left).is_some_and(|id| self.target_vars.contains(&id))
            && let syn::Expr::Struct(st) = peel_deref_paren(&node.right)
            && st.rest.is_some()
        {
            record_struct_update_fields(&st.fields, self.bool_set, self.mutated);
        }
        syn::visit::visit_expr_assign(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let is_atomic_write = matches!(
            node.method.to_string().as_str(),
            "store"
                | "swap"
                | "fetch_or"
                | "fetch_and"
                | "fetch_xor"
                | "compare_exchange"
                | "compare_exchange_weak"
        );
        if is_atomic_write
            && let Some(member) =
                target_field_member(&node.receiver, self.target_vars, self.bool_set)
        {
            self.mutated.insert(member);
        }
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        let last = node.path.segments.last().map(|s| s.ident.to_string());
        let matches_self =
            last.as_deref() == Some(self.struct_ident) || last.as_deref() == Some("Self");
        let consumes_self = self.owns_value_self
            && node
                .rest
                .as_deref()
                .and_then(expr_base_ident)
                .is_some_and(|id| id == "self");
        if matches_self && consumes_self {
            record_struct_update_fields(&node.fields, self.bool_set, self.mutated);
        }
        syn::visit::visit_expr_struct(self, node);
    }
}

fn record_struct_update_fields(
    fields: &syn::punctuated::Punctuated<syn::FieldValue, syn::Token![,]>,
    bool_set: &BTreeSet<&str>,
    mutated: &mut BTreeSet<String>,
) {
    for fv in fields {
        if let syn::Member::Named(ident) = &fv.member {
            let name = ident.to_string();
            if bool_set.contains(name.as_str()) {
                mutated.insert(name);
            }
        }
    }
}

fn target_field_member(
    expr: &syn::Expr,
    target_vars: &BTreeSet<String>,
    bool_set: &BTreeSet<&str>,
) -> Option<String> {
    let syn::Expr::Field(field) = peel_deref_paren(expr) else {
        return None;
    };
    let syn::Member::Named(ident) = &field.member else {
        return None;
    };
    let member = ident.to_string();
    if !bool_set.contains(member.as_str()) {
        return None;
    }
    let base_name = expr_base_ident(&field.base)?;
    target_vars.contains(&base_name).then_some(member)
}

fn expr_base_ident(expr: &syn::Expr) -> Option<String> {
    let syn::Expr::Path(base) = peel_deref_paren(expr) else {
        return None;
    };
    (base.qself.is_none() && base.path.segments.len() == 1)
        .then(|| base.path.segments.first().map(|s| s.ident.to_string()))
        .flatten()
}

fn peel_deref_paren(mut expr: &syn::Expr) -> &syn::Expr {
    loop {
        match expr {
            syn::Expr::Paren(p) => expr = &p.expr,
            syn::Expr::Group(g) => expr = &g.expr,
            syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => expr = &u.expr,
            _ => return expr,
        }
    }
}

fn wildcard_internal_enum_matches(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    imports: &ImportScopes,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let max_variants = config.review.wildcard_enum_max_variants.unwrap_or(16);
    let eligible: Vec<&EnumFact> = inv
        .enums
        .iter()
        .filter(|e| {
            !e.is_test
                && !e.is_non_exhaustive
                && !e.ident.ends_with("Error")
                && (3..=max_variants).contains(&e.variants.len())
        })
        .collect();
    if eligible.is_empty() {
        return;
    }
    let resolver = EnumMatchContext {
        eligible: &eligible,
        inv,
        aliases,
        imports,
    };
    for f in inv.functions.iter().filter(|f| f.selected && !f.is_test) {
        check_function_enum_matches(f, &resolver, config, context, out);
    }
}

struct EnumMatchContext<'a> {
    eligible: &'a [&'a EnumFact],
    inv: &'a Inventory,
    aliases: &'a ModuleAliasMap,
    imports: &'a ImportScopes,
}

fn check_function_enum_matches(
    f: &Function,
    ctx: &EnumMatchContext<'_>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut collector = MatchCollector::default();
    collector.visit_block(&f.body);
    let mut reported = BTreeSet::new();
    for expr_match in collector.matches {
        let Some(hit) = analyze_enum_match(f, expr_match, ctx) else {
            continue;
        };
        if !reported.insert(hit.enum_name.clone()) {
            continue;
        }
        let loc = span_site(f, hit.arm_span);
        emit(
            out,
            config,
            context,
            "wildcard-internal-enum-match",
            &loc,
            format!(
                "{} matches {} of {} variants on {} and catches remaining variants ({}) with a wildcard arm. List the omitted variants explicitly so new variants fail to compile; retain the catch-all or use matches! if intentionally classifying a fixed subset.",
                f.name,
                hit.matched.len(),
                hit.total_variants,
                hit.enum_name,
                hit.omitted.join(", ")
            ),
            json!({
                "owner": f.name,
                "resolved_type": hit.enum_name,
                "matched_variants": hit.matched,
                "omitted_variants": hit.omitted,
                "arm_line": hit.arm_span.start().line,
            }),
        );
    }
}

#[derive(Default)]
struct MatchCollector<'a> {
    matches: Vec<&'a syn::ExprMatch>,
}

impl<'ast> Visit<'ast> for MatchCollector<'ast> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.matches.push(node);
        syn::visit::visit_expr_match(self, node);
    }
}

struct WildcardEnumHit {
    enum_name: String,
    total_variants: usize,
    matched: Vec<String>,
    omitted: Vec<String>,
    arm_span: Span,
}

#[derive(Default)]
struct ParsedMatchArms {
    qualifiers: BTreeSet<String>,
    variants: BTreeSet<String>,
    bare_idents: Vec<(String, bool, Span)>,
    wild_span: Option<Span>,
}

fn analyze_enum_match(
    f: &Function,
    expr_match: &syn::ExprMatch,
    ctx: &EnumMatchContext<'_>,
) -> Option<WildcardEnumHit> {
    let mut parsed = parse_match_arms(&expr_match.arms)?;
    let enum_fact = resolve_matched_enum(f, &parsed.qualifiers, &parsed.variants, ctx)?;
    let mut catch_all_span = parsed.wild_span;
    for (ident, unguarded, span) in parsed.bare_idents {
        if enum_fact.variants.contains(&ident) {
            parsed.variants.insert(ident);
        } else if unguarded && catch_all_span.is_none() {
            catch_all_span = Some(span);
        }
    }
    let arm_span = catch_all_span?;
    if parsed.variants.len() < 2 {
        return None;
    }
    let matched: Vec<String> = enum_fact
        .variants
        .iter()
        .filter(|v| parsed.variants.contains(*v))
        .cloned()
        .collect();
    let omitted: Vec<String> = enum_fact
        .variants
        .iter()
        .filter(|v| !parsed.variants.contains(*v))
        .cloned()
        .collect();
    (matched.len() >= 2 && !omitted.is_empty()).then_some(WildcardEnumHit {
        enum_name: enum_fact.name.clone(),
        total_variants: enum_fact.variants.len(),
        matched,
        omitted,
        arm_span,
    })
}

fn parse_match_arms(arms: &[syn::Arm]) -> Option<ParsedMatchArms> {
    let mut out = ParsedMatchArms::default();
    for arm in arms {
        let mut pats = Vec::new();
        collect_top_pats(&arm.pat, &mut pats);
        let unguarded = arm.guard.is_none();
        for pat in pats {
            classify_arm_pat(pat, unguarded, &mut out)?;
        }
    }
    (!out.qualifiers.is_empty()).then_some(out)
}

fn collect_top_pats<'a>(pat: &'a syn::Pat, out: &mut Vec<&'a syn::Pat>) {
    match pat {
        syn::Pat::Or(or_pat) => {
            for case in &or_pat.cases {
                collect_top_pats(case, out);
            }
        }
        syn::Pat::Reference(r) => collect_top_pats(&r.pat, out),
        syn::Pat::Paren(p) => collect_top_pats(&p.pat, out),
        other => out.push(other),
    }
}

fn classify_arm_pat(pat: &syn::Pat, unguarded: bool, out: &mut ParsedMatchArms) -> Option<()> {
    match pat {
        syn::Pat::Wild(w) => {
            if unguarded && out.wild_span.is_none() {
                out.wild_span = Some(w.span());
            }
            Some(())
        }
        syn::Pat::Ident(pi) if pi.subpat.is_none() => {
            out.bare_idents
                .push((pi.ident.to_string(), unguarded, pi.span()));
            Some(())
        }
        syn::Pat::Path(p) if p.qself.is_none() => record_variant_path(&p.path, out),
        syn::Pat::TupleStruct(ts) if ts.qself.is_none() => record_variant_path(&ts.path, out),
        syn::Pat::Struct(st) if st.qself.is_none() => record_variant_path(&st.path, out),
        _ => None,
    }
}

fn record_variant_path(path: &syn::Path, out: &mut ParsedMatchArms) -> Option<()> {
    if path.segments.len() < 2 {
        return None;
    }
    let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    let variant = segs.last()?.clone();
    let qualifier = segs[..segs.len() - 1].join("::");
    out.qualifiers.insert(qualifier);
    out.variants.insert(variant);
    Some(())
}

fn resolve_matched_enum<'a>(
    f: &Function,
    qualifiers: &BTreeSet<String>,
    variants: &BTreeSet<String>,
    ctx: &EnumMatchContext<'a>,
) -> Option<&'a EnumFact> {
    let mut resolved_set: BTreeMap<&str, &'a EnumFact> = BTreeMap::new();
    for qualifier in qualifiers {
        let found = resolve_single_enum_qualifier(f, qualifier, variants, ctx)?;
        resolved_set.insert(&found.name, found);
    }
    (resolved_set.len() == 1)
        .then(|| resolved_set.into_values().next())
        .flatten()
}

fn resolve_single_enum_qualifier<'a>(
    f: &Function,
    qualifier: &str,
    variants: &BTreeSet<String>,
    ctx: &EnumMatchContext<'a>,
) -> Option<&'a EnumFact> {
    let candidates = enum_qualifier_candidates(f, qualifier, ctx);
    let has_variants = |e: &&EnumFact| variants.iter().all(|v| e.variants.contains(v));
    if let Some(exact) = unique_enum(ctx.eligible.iter().copied().filter(|e| {
        has_variants(e) && candidates.contains(&e.name) && (e.target == f.target || e.is_public)
    })) {
        return Some(exact);
    }
    for cand in &candidates {
        if let Some((crate_head, rest)) = cand.split_once("::") {
            let ident = rest.rsplit("::").next().unwrap_or(rest);
            if let Some(reexported) = unique_enum(ctx.eligible.iter().copied().filter(|e| {
                e.is_public
                    && e.ident == ident
                    && prefix(crate_head, &e.module, "::")
                    && has_variants(e)
            })) {
                return Some(reexported);
            }
        }
    }
    None
}

fn enum_qualifier_candidates(
    f: &Function,
    qualifier: &str,
    ctx: &EnumMatchContext<'_>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if qualifier == "Self" {
        if let Some(owner) = impl_self_path(&f.name) {
            out.insert(owner);
        }
        return out;
    }
    out.insert(format!("{}::{qualifier}", f.module));
    let aliased = resolve_type_or_call(&f.target, &f.module, qualifier, ctx.aliases);
    out.insert(aliased);
    if let Some(globbed) =
        ctx.imports
            .resolve_glob_symbol(&f.module, qualifier, &ctx.inv.symbols, &f.target)
    {
        out.insert(globbed);
    }
    out
}

fn unique_enum<'a>(mut iter: impl Iterator<Item = &'a EnumFact>) -> Option<&'a EnumFact> {
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn weak_test_assertions(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut reported = BTreeSet::new();
    for w in inv.weak_tests.iter().filter(|w| w.selected) {
        if !reported.insert((&w.owner, w.kind, &w.detail)) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "weak-test-assertion",
            &w.site,
            weak_test_message(&w.owner, w.kind, &w.detail),
            json!({
                "owner": w.owner,
                "kind": w.kind,
                "detail": w.detail,
                "line": w.site.line,
            }),
        );
    }
}

fn weak_test_message(owner: &str, kind: &str, detail: &str) -> String {
    match kind {
        "no-assertion" => format!(
            "{owner} executes without an assertion or verifying helper ({detail}). Assert the expected output or state transition explicitly; return Result or add #[should_panic] if smoke execution is the contract."
        ),
        "opaque-error-assertion" => format!(
            "{owner} asserts {detail} without inspecting the failure reason. Match the specific error variant, code, or message so regressions failing for the wrong reason cannot pass; retain if any error satisfies the contract."
        ),
        _ => format!(
            "{owner} contains a tautological check ({detail}). Compare against an independent expected value; retain only when testing trait reflexivity directly."
        ),
    }
}

type MicroCandidate<'a> = (&'a Function, usize, usize);
type MicroMatch<'a> = (&'a Function, &'a Function, usize, usize);

fn micro_helper_duplications(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut buckets: BTreeMap<Vec<String>, Vec<MicroCandidate<'_>>> = BTreeMap::new();
    for f in inv
        .functions
        .iter()
        .filter(|f| is_micro_helper_candidate(f))
    {
        let stmts = nested_statements(f).len();
        if !(3..=7).contains(&stmts) {
            continue;
        }
        let tokens = normalized(f);
        let token_len = tokens.len();
        if token_len >= 24 {
            buckets
                .entry(tokens)
                .or_default()
                .push((f, stmts, token_len));
        }
    }
    let matches = collect_micro_matches(buckets, config);
    emit_micro_matches(matches, config, context, out);
}

fn is_micro_helper_candidate(f: &Function) -> bool {
    f.selected
        && !f.is_test
        && !f.is_trait_impl
        && f.receiver_kind.is_none()
        && f.name
            .rsplit_once("::")
            .is_some_and(|(owner, _)| owner == f.module)
}

fn collect_micro_matches<'a>(
    buckets: BTreeMap<Vec<String>, Vec<MicroCandidate<'a>>>,
    config: &Config,
) -> Vec<MicroMatch<'a>> {
    let mut pairs = Vec::new();
    for (_, mut group) in buckets {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| {
            (&a.0.name, &a.0.site.path, a.0.site.line).cmp(&(
                &b.0.name,
                &b.0.site.path,
                b.0.site.line,
            ))
        });
        append_bucket_pairs(&group, config, &mut pairs);
    }
    pairs.sort_by(|a, b| {
        (&a.0.name, &a.1.name, &a.0.site.path, a.0.site.line).cmp(&(
            &b.0.name,
            &b.1.name,
            &b.0.site.path,
            b.0.site.line,
        ))
    });
    pairs
}

fn append_bucket_pairs<'a>(
    group: &[MicroCandidate<'a>],
    config: &Config,
    pairs: &mut Vec<MicroMatch<'a>>,
) {
    for (idx, (left, stmts, token_len)) in group.iter().enumerate() {
        for (right, _, _) in &group[(idx + 1)..] {
            if left.module != right.module
                && !is_exempt_similarity_pair(&left.name, &right.name, config)
            {
                pairs.push((*left, *right, *stmts, *token_len));
            }
        }
    }
}

fn emit_micro_matches(
    matches: Vec<MicroMatch<'_>>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (left, right, stmts, token_len) in matches {
        let left_key = format!("{}:{}:{}", left.site.path, left.site.line, left.name);
        let right_key = format!("{}:{}:{}", right.site.path, right.site.line, right.name);
        if counts.get(&left_key).copied().unwrap_or(0) >= 3
            || counts.get(&right_key).copied().unwrap_or(0) >= 3
        {
            continue;
        }
        *counts.entry(left_key).or_default() += 1;
        *counts.entry(right_key).or_default() += 1;
        let loc = if (&left.site.path, left.site.line) > (&right.site.path, right.site.line) {
            &left.site
        } else {
            &right.site
        };
        emit(
            out,
            config,
            context,
            "micro-helper-duplication",
            loc,
            format!(
                "{} and {} are identical {stmts}-statement helpers across separate modules. Extract a shared helper in a common leaf module if they enforce one rule; keep separate if the modules represent independent domain boundaries.",
                left.name, right.name
            ),
            json!({
                "left": {
                    "name": left.name,
                    "path": left.site.path,
                    "start_line": left.site.line,
                    "end_line": left.end_line,
                },
                "right": {
                    "name": right.name,
                    "path": right.site.path,
                    "start_line": right.site.line,
                    "end_line": right.end_line,
                },
                "statement_count": stmts,
                "token_count": token_len,
            }),
        );
    }
}
