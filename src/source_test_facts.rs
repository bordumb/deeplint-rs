use crate::model::WeakTestFact;
use crate::source_facts::{self as facts, FactContext};
use crate::source_test_helpers::{
    self as helpers, TestHelperIndex, count_stream_idents, used_nested_fns,
};
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::Visit;

pub(crate) fn collect_weak_tests_in_module(
    ctx: &FactContext<'_>,
    items: &[syn::Item],
    index: &mut TestHelperIndex,
    out: &mut Vec<WeakTestFact>,
) {
    let active_fns = active_module_fns(ctx, items);
    index.record_imports(ctx, items);
    record_shared_helpers(ctx, items, &active_fns, index);
    if !active_fns.iter().any(|func| is_test_fn(&func.attrs)) {
        return;
    }
    let verifying_helpers = compute_verifying_helpers(ctx, items, &active_fns);
    for func in active_fns {
        if is_test_fn(&func.attrs) {
            inspect_test_fn(ctx, func, &verifying_helpers, index, out);
        }
    }
}

pub(crate) fn collect_weak_tests_cfg_mod(
    ctx: &FactContext<'_>,
    module_dir: &Path,
    item: &syn::ItemMod,
    index: &mut TestHelperIndex,
    out: &mut Vec<WeakTestFact>,
) {
    if facts::cfg_active(&item.attrs, ctx.features, ctx.target_triple, true) == Ok(false) {
        return;
    }
    let child_mod = format!("{}::{}", ctx.module, item.ident);
    if let Some((_, content)) = &item.content {
        let child_dir = module_dir.join(item.ident.to_string());
        let child_ctx = FactContext {
            module: &child_mod,
            is_test: true,
            is_non_prod: true,
            ..*ctx
        };
        scan_cfg_test_items(&child_ctx, &child_dir, content, index, out);
        return;
    }
    let file = facts::out_of_line_mod_file(ctx.path, module_dir, item);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    let Ok(ast) = syn::parse_file(&text) else {
        return;
    };
    let child_dir = file
        .parent()
        .unwrap_or(module_dir)
        .join(item.ident.to_string());
    let child_ctx = FactContext {
        path: &file,
        module: &child_mod,
        is_test: true,
        is_non_prod: true,
        ..*ctx
    };
    scan_cfg_test_items(&child_ctx, &child_dir, &ast.items, index, out);
}

fn scan_cfg_test_items(
    ctx: &FactContext<'_>,
    module_dir: &Path,
    items: &[syn::Item],
    index: &mut TestHelperIndex,
    out: &mut Vec<WeakTestFact>,
) {
    collect_weak_tests_in_module(ctx, items, index, out);
    for item in items {
        if let syn::Item::Mod(m) = item {
            collect_weak_tests_cfg_mod(ctx, module_dir, m, index, out);
        }
    }
}

fn active_module_fns<'a>(ctx: &FactContext<'_>, items: &'a [syn::Item]) -> Vec<&'a syn::ItemFn> {
    items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(func)
                if facts::cfg_active(&func.attrs, ctx.features, ctx.target_triple, true)
                    != Ok(false) =>
            {
                Some(func)
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn is_test_fn(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().segments.last().is_some_and(|seg| {
            matches!(
                seg.ident.to_string().as_str(),
                "test" | "rstest" | "test_case"
            )
        })
    })
}

/// Also true for `#[cfg_attr(condition, should_panic)]`.
fn has_should_panic(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let named = attr.path().segments.last();
        if named.is_some_and(|seg| seg.ident == "should_panic") {
            return true;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return false;
        };
        attr.path().is_ident("cfg_attr")
            && list
                .tokens
                .clone()
                .into_iter()
                .any(|token| matches!(token, TokenTree::Ident(name) if name == "should_panic"))
    })
}

/// Macros defined with `macro_rules!` directly in a module.
fn active_macros<'a>(
    ctx: &FactContext<'_>,
    items: &'a [syn::Item],
) -> Vec<(String, &'a syn::ItemMacro)> {
    let active = |attrs: &[syn::Attribute]| {
        facts::cfg_active(attrs, ctx.features, ctx.target_triple, true) != Ok(false)
    };
    items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Macro(mac) if active(&mac.attrs) => {
                Some((macro_key(mac.ident.as_ref()?), mac))
            }
            _ => None,
        })
        .collect()
}

/// Keeps macros apart from functions of the same name.
fn macro_key(name: &impl ToString) -> String {
    format!("{}!", name.to_string())
}

/// True for a helper such as `fn is_send<T: Send>() {}`. Its body is empty because the compiler
/// does the check: a call builds only if the type meets the bound.
fn is_compile_time_check(sig: &syn::Signature, block: &syn::Block) -> bool {
    let bounded = |bounds: &syn::punctuated::Punctuated<syn::TypeParamBound, syn::Token![+]>| {
        bounds.iter().any(|bound| {
            matches!(bound, syn::TypeParamBound::Trait(t)
                if matches!(t.modifier, syn::TraitBoundModifier::None))
        })
    };
    let generics = &sig.generics;
    let predicates = generics.where_clause.iter().flat_map(|w| &w.predicates);
    block.stmts.is_empty()
        && (generics.type_params().any(|param| bounded(&param.bounds))
            || predicates
                .into_iter()
                .any(|p| matches!(p, syn::WherePredicate::Type(t) if bounded(&t.bounds)))
            || sig.inputs.iter().any(|input| {
                matches!(input, syn::FnArg::Typed(arg)
                    if matches!(&*arg.ty, syn::Type::ImplTrait(t) if bounded(&t.bounds)))
            }))
}

fn compute_verifying_helpers(
    ctx: &FactContext<'_>,
    items: &[syn::Item],
    fns: &[&syn::ItemFn],
) -> BTreeSet<String> {
    let mut helpers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut verified = BTreeSet::new();
    for func in fns {
        if !is_test_fn(&func.attrs) {
            let summary = summarize_helper(&func.sig, &func.block);
            register_helper(
                func.sig.ident.to_string(),
                summary,
                &mut helpers,
                &mut verified,
            );
        }
    }
    for (_, method) in active_impl_methods(ctx, items, false) {
        let summary = summarize_helper(&method.sig, &method.block);
        register_helper(
            method.sig.ident.to_string(),
            summary,
            &mut helpers,
            &mut verified,
        );
    }
    for (name, mac) in active_macros(ctx, items) {
        register_helper(name, summarize_macro(mac), &mut helpers, &mut verified);
    }
    for _ in 0..6 {
        let mut changed = false;
        for (name, calls) in &helpers {
            if !verified.contains(name) && calls.iter().any(|callee| verified.contains(callee)) {
                verified.insert(name.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    verified
}

/// Records test-only helpers that tests in other modules of the target can call. Outside a test
/// module, only items marked `#[cfg(test)]` count, so production code never vouches for a test.
fn record_shared_helpers(
    ctx: &FactContext<'_>,
    items: &[syn::Item],
    fns: &[&syn::ItemFn],
    index: &mut TestHelperIndex,
) {
    let test_only = |attrs: &[syn::Attribute]| ctx.is_test || facts::has_cfg_test(attrs);
    for func in fns {
        if !is_test_fn(&func.attrs) && test_only(&func.attrs) {
            let asserts = summarize_helper(&func.sig, &func.block).direct_verify;
            index.record_function(ctx, func, asserts);
        }
    }
    for (self_ty, method) in active_impl_methods(ctx, items, !ctx.is_test) {
        let asserts = summarize_helper(&method.sig, &method.block).direct_verify;
        index.record_method(ctx, self_ty, method, asserts);
    }
    for (name, mac) in active_macros(ctx, items) {
        if test_only(&mac.attrs) && summarize_macro(mac).direct_verify {
            index.record_asserting_macro(name);
        }
    }
}

fn active_impl_methods<'a>(
    ctx: &FactContext<'_>,
    items: &'a [syn::Item],
    only_cfg_test: bool,
) -> Vec<(&'a syn::Type, &'a syn::ImplItemFn)> {
    let active = |attrs: &[syn::Attribute]| {
        facts::cfg_active(attrs, ctx.features, ctx.target_triple, true) != Ok(false)
    };
    let mut methods = Vec::new();
    for item in items {
        let syn::Item::Impl(imp) = item else {
            continue;
        };
        if !active(&imp.attrs) {
            continue;
        }
        for member in &imp.items {
            if let syn::ImplItem::Fn(method) = member
                && active(&method.attrs)
                && (!only_cfg_test
                    || facts::has_cfg_test(&imp.attrs)
                    || facts::has_cfg_test(&method.attrs))
            {
                methods.push((&*imp.self_ty, method));
            }
        }
    }
    methods
}

fn register_helper(
    name: String,
    summary: VerificationSummary,
    helpers: &mut BTreeMap<String, BTreeSet<String>>,
    verified: &mut BTreeSet<String>,
) {
    if summary.direct_verify {
        verified.insert(name.clone());
    }
    helpers
        .entry(name)
        .or_default()
        .extend(summary.called_leaves);
}

fn inspect_test_fn(
    ctx: &FactContext<'_>,
    func: &syn::ItemFn,
    verifying_helpers: &BTreeSet<String>,
    index: &mut TestHelperIndex,
    out: &mut Vec<WeakTestFact>,
) {
    let fn_name = func.sig.ident.to_string();
    let owner = format!("{}::{fn_name}", ctx.module);
    let summary = summarize_verification(&func.block, false);
    let calls_verifying = summary
        .called_leaves
        .iter()
        .any(|callee| verifying_helpers.contains(callee));
    let exempt_no_assert =
        has_should_panic(&func.attrs) || !matches!(func.sig.output, syn::ReturnType::Default);
    if !exempt_no_assert && !summary.direct_verify && !calls_verifying {
        let fact = weak_fact(
            ctx,
            &owner,
            "no-assertion",
            format!("fn {fn_name}"),
            func.sig.span(),
        );
        index.defer(fact, helpers::call_refs(ctx.module, None, &func.block));
    }
    collect_weak_assert_macros(ctx, &owner, &fn_name, &func.block, out);
}

fn push_fact(
    ctx: &FactContext<'_>,
    owner: &str,
    kind: &'static str,
    detail: String,
    span: Span,
    out: &mut Vec<WeakTestFact>,
) {
    out.push(weak_fact(ctx, owner, kind, detail, span));
}

fn weak_fact(
    ctx: &FactContext<'_>,
    owner: &str,
    kind: &'static str,
    detail: String,
    span: Span,
) -> WeakTestFact {
    WeakTestFact {
        owner: owner.to_string(),
        module: ctx.module.to_string(),
        kind,
        detail,
        site: facts::site(ctx.root, ctx.path, span),
        selected: ctx.selected,
    }
}

#[derive(Default)]
struct VerificationSummary {
    direct_verify: bool,
    called_leaves: BTreeSet<String>,
}

fn summarize_verification(block: &syn::Block, allow_err_return: bool) -> VerificationSummary {
    let mut scanner = VerificationScanner {
        allow_err_return,
        summary: VerificationSummary::default(),
    };
    scanner.visit_block(block);
    // A nested function may report through `Err`, as any other helper.
    scanner.allow_err_return = true;
    for nested in used_nested_fns(block) {
        if is_compile_time_check(&nested.sig, &nested.block) {
            scanner.summary.direct_verify = true;
        }
        scanner.visit_block(&nested.block);
    }
    scanner.summary
}

fn summarize_helper(sig: &syn::Signature, block: &syn::Block) -> VerificationSummary {
    let mut summary = summarize_verification(block, true);
    summary.direct_verify |= is_compile_time_check(sig, block);
    summary
}

fn summarize_macro(mac: &syn::ItemMacro) -> VerificationSummary {
    let mut summary = VerificationSummary::default();
    scan_tokens_for_verifiers(mac.mac.tokens.clone(), &mut summary);
    summary
}

struct VerificationScanner {
    allow_err_return: bool,
    summary: VerificationSummary,
}

impl<'ast> Visit<'ast> for VerificationScanner {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(seg) = mac.path.segments.last() {
            self.summary.direct_verify |= is_verifying_macro(&seg.ident.to_string());
            self.summary.called_leaves.insert(macro_key(&seg.ident));
        }
        scan_tokens_for_verifiers(mac.tokens.clone(), &mut self.summary);
        syn::visit::visit_macro(self, mac);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func
            && let Some(seg) = p.path.segments.last()
        {
            let leaf = seg.ident.to_string();
            if is_verifying_fn_name(&leaf)
                || (self.allow_err_return && leaf == "Err")
                || starts_case_runner(&p.path)
            {
                self.summary.direct_verify = true;
            }
            self.summary.called_leaves.insert(leaf);
        }
        syn::visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method = node.method.to_string();
        if matches!(method.as_str(), "assert" | "debug_assert") || is_verifying_fn_name(&method) {
            self.summary.direct_verify = true;
        }
        self.summary.called_leaves.insert(method);
        syn::visit::visit_expr_method_call(self, node);
    }
}

fn scan_tokens_for_verifiers(stream: TokenStream, summary: &mut VerificationSummary) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    for (idx, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Ident(ident) => {
                let name = ident.to_string();
                let is_mac =
                    matches!(tokens.get(idx + 1), Some(TokenTree::Punct(p)) if p.as_char() == '!');
                let is_call = matches!(tokens.get(idx + 1), Some(TokenTree::Group(g)) if g.delimiter() == proc_macro2::Delimiter::Parenthesis);
                if (is_mac && is_verifying_macro(&name)) || (is_call && is_verifying_fn_name(&name))
                {
                    summary.direct_verify = true;
                }
                if is_mac {
                    summary.called_leaves.insert(macro_key(&name));
                }
                if is_call {
                    summary.called_leaves.insert(name);
                }
            }
            TokenTree::Group(g) => scan_tokens_for_verifiers(g.stream(), summary),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

/// `trybuild` and `trycmd` compare every case with its expected output when the value is dropped.
fn starts_case_runner(path: &syn::Path) -> bool {
    let mut names = path.segments.iter().rev().map(|seg| &seg.ident);
    names.next().is_some_and(|name| name == "new")
        && names.next().is_some_and(|name| name == "TestCases")
}

fn is_verifying_macro(name: &str) -> bool {
    matches!(
        name,
        "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "panic"
            | "unreachable"
    ) || name.starts_with("assert_")
        || name.ends_with("_assert")
        || name.ends_with("_assert_eq")
        || name.ends_with("_assert_ne")
}

fn is_verifying_fn_name(name: &str) -> bool {
    // `unwrap_err` fails the test when the call succeeds.
    name == "unwrap_err"
        || name.starts_with("assert_")
        || name.starts_with("check_")
        || name.starts_with("verify_")
        || name.starts_with("expect_")
        || name.starts_with("must_")
}

fn collect_weak_assert_macros(
    ctx: &FactContext<'_>,
    owner: &str,
    fn_name: &str,
    block: &syn::Block,
    out: &mut Vec<WeakTestFact>,
) {
    let mut collector = MacroCollector::default();
    collector.visit_block(block);
    let usage = collect_ident_usage(block, &collector.macros);
    let allow_reflexive = is_reflexivity_test_name(fn_name);
    for mac in collector.macros {
        inspect_assert_macro(ctx, owner, mac, &usage, allow_reflexive, out);
    }
}

#[derive(Default)]
struct MacroCollector<'a> {
    macros: Vec<&'a syn::Macro>,
}

impl<'ast> Visit<'ast> for MacroCollector<'ast> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        self.macros.push(node);
        syn::visit::visit_macro(self, node);
    }
}

#[derive(Default)]
struct IdentUsage {
    total_tokens: BTreeMap<String, usize>,
    defs_and_assigns: BTreeMap<String, usize>,
    opaque_err_checks: BTreeMap<String, usize>,
}

fn collect_ident_usage(block: &syn::Block, macros: &[&syn::Macro]) -> IdentUsage {
    let mut usage = IdentUsage::default();
    count_stream_idents(block.to_token_stream(), &mut usage.total_tokens);
    let mut defs = DefAssignCounter {
        counts: &mut usage.defs_and_assigns,
    };
    defs.visit_block(block);
    for mac in macros {
        if let Some((_, Some(ident))) = opaque_is_err_target(mac) {
            *usage.opaque_err_checks.entry(ident).or_default() += 1;
        }
    }
    usage
}

struct DefAssignCounter<'a> {
    counts: &'a mut BTreeMap<String, usize>,
}

impl<'ast> Visit<'ast> for DefAssignCounter<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        *self.counts.entry(node.ident.to_string()).or_default() += 1;
        syn::visit::visit_pat_ident(self, node);
    }
    fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
        if let Some(ident) = single_path_ident(&node.left) {
            *self.counts.entry(ident).or_default() += 1;
        }
        syn::visit::visit_expr_assign(self, node);
    }
}

fn inspect_assert_macro(
    ctx: &FactContext<'_>,
    owner: &str,
    mac: &syn::Macro,
    usage: &IdentUsage,
    allow_reflexive: bool,
    out: &mut Vec<WeakTestFact>,
) {
    if let Some((detail, local_ident)) = opaque_is_err_target(mac) {
        let uninspected = local_ident.is_none_or(|ident| is_uninspected_err_binding(&ident, usage));
        if uninspected {
            push_fact(
                ctx,
                owner,
                "opaque-error-assertion",
                detail,
                mac.span(),
                out,
            );
            return;
        }
    }
    if let Some(detail) = tautological_assert_detail(mac, allow_reflexive) {
        push_fact(
            ctx,
            owner,
            "tautological-assertion",
            detail,
            mac.span(),
            out,
        );
    }
}

fn is_uninspected_err_binding(ident: &str, usage: &IdentUsage) -> bool {
    let total = usage.total_tokens.get(ident).copied().unwrap_or(0);
    let defs = usage.defs_and_assigns.get(ident).copied().unwrap_or(0);
    let checks = usage.opaque_err_checks.get(ident).copied().unwrap_or(0);
    total <= defs + checks
}

fn opaque_is_err_target(mac: &syn::Macro) -> Option<(String, Option<String>)> {
    let name = mac.path.segments.last()?.ident.to_string();
    let args = facts::macro_exprs(mac)?;
    let cond = match name.as_str() {
        "assert" | "debug_assert" => args.first()?,
        "assert_eq" | "debug_assert_eq" if args.len() >= 2 => {
            if is_bool_lit(&args[1], true) {
                &args[0]
            } else if is_bool_lit(&args[0], true) {
                &args[1]
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let receiver = extract_is_err_receiver(peel_expr(cond))?;
    let detail = compact_tokens(cond);
    Some((detail, single_path_ident(peel_ref(receiver))))
}

fn extract_is_err_receiver(expr: &syn::Expr) -> Option<&syn::Expr> {
    match expr {
        syn::Expr::MethodCall(call) if call.method == "is_err" && call.args.is_empty() => {
            Some(peel_expr(&call.receiver))
        }
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => {
            let syn::Expr::MethodCall(call) = peel_expr(&u.expr) else {
                return None;
            };
            (call.method == "is_ok" && call.args.is_empty()).then(|| peel_expr(&call.receiver))
        }
        _ => None,
    }
}

fn tautological_assert_detail(mac: &syn::Macro, allow_reflexive: bool) -> Option<String> {
    let name = mac.path.segments.last()?.ident.to_string();
    let args = facts::macro_exprs(mac)?;
    match name.as_str() {
        "assert" | "debug_assert" => tautological_cond(peel_expr(args.first()?), allow_reflexive),
        "assert_eq" | "debug_assert_eq" if !allow_reflexive && args.len() >= 2 => {
            same_pure_expr(&args[0], &args[1]).then(|| {
                format!(
                    "{name}!({}, {})",
                    compact_tokens(&args[0]),
                    compact_tokens(&args[1])
                )
            })
        }
        _ => None,
    }
}

fn tautological_cond(cond: &syn::Expr, allow_reflexive: bool) -> Option<String> {
    if is_bool_lit(cond, true) || is_negated_false(cond) {
        return Some(format!("assert!({})", compact_tokens(cond)));
    }
    let syn::Expr::Binary(bin) = cond else {
        return None;
    };
    if matches!(bin.op, syn::BinOp::Eq(_))
        && !allow_reflexive
        && same_pure_expr(&bin.left, &bin.right)
    {
        return Some(format!("assert!({})", compact_tokens(cond)));
    }
    let unsigned_ge_zero =
        (matches!(bin.op, syn::BinOp::Ge(_)) && is_len_expr(&bin.left) && is_zero_lit(&bin.right))
            || (matches!(bin.op, syn::BinOp::Le(_))
                && is_zero_lit(&bin.left)
                && is_len_expr(&bin.right));
    unsigned_ge_zero.then(|| format!("assert!({})", compact_tokens(cond)))
}

fn same_pure_expr(left: &syn::Expr, right: &syn::Expr) -> bool {
    let a = peel_expr(left);
    let b = peel_expr(right);
    compact_tokens(a) == compact_tokens(b) && is_effect_free_expr(a)
}

fn is_effect_free_expr(expr: &syn::Expr) -> bool {
    match peel_expr(expr) {
        syn::Expr::Path(_) | syn::Expr::Lit(_) => true,
        syn::Expr::Field(f) => is_effect_free_expr(&f.base),
        syn::Expr::Reference(r) => is_effect_free_expr(&r.expr),
        syn::Expr::Index(idx) => is_effect_free_expr(&idx.expr) && is_effect_free_expr(&idx.index),
        syn::Expr::MethodCall(call) => {
            call.args.is_empty()
                && matches!(
                    call.method.to_string().as_str(),
                    "len" | "is_empty" | "as_str" | "as_bytes" | "as_slice" | "as_ref"
                )
                && is_effect_free_expr(&call.receiver)
        }
        _ => false,
    }
}

fn is_len_expr(expr: &syn::Expr) -> bool {
    matches!(
        peel_expr(expr),
        syn::Expr::MethodCall(call) if call.method == "len" && call.args.is_empty()
    )
}

fn is_zero_lit(expr: &syn::Expr) -> bool {
    matches!(
        peel_expr(expr),
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Int(i), .. }) if i.base10_digits() == "0"
    )
}

fn is_bool_lit(expr: &syn::Expr, expected: bool) -> bool {
    matches!(
        peel_expr(expr),
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Bool(b), .. }) if b.value == expected
    )
}

fn is_negated_false(expr: &syn::Expr) -> bool {
    matches!(
        peel_expr(expr),
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) && is_bool_lit(&u.expr, false)
    )
}

fn is_reflexivity_test_name(fn_name: &str) -> bool {
    let lower = fn_name.to_ascii_lowercase();
    lower.contains("reflex")
        || lower.contains("partial_eq")
        || lower.contains("_eq")
        || lower.starts_with("eq_")
}

fn peel_expr(mut expr: &syn::Expr) -> &syn::Expr {
    loop {
        match expr {
            syn::Expr::Paren(p) => expr = &p.expr,
            syn::Expr::Group(g) => expr = &g.expr,
            _ => return expr,
        }
    }
}

fn peel_ref(mut expr: &syn::Expr) -> &syn::Expr {
    loop {
        match peel_expr(expr) {
            syn::Expr::Reference(r) => expr = &r.expr,
            other => return other,
        }
    }
}

fn single_path_ident(expr: &syn::Expr) -> Option<String> {
    let syn::Expr::Path(p) = peel_expr(expr) else {
        return None;
    };
    (p.qself.is_none() && p.path.segments.len() == 1)
        .then(|| p.path.segments.first().map(|s| s.ident.to_string()))
        .flatten()
}

fn compact_tokens(tokens: &impl ToTokens) -> String {
    tokens.to_token_stream().to_string().replace(' ', "")
}
