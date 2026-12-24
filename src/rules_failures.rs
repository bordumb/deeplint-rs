//! Rules about failures: ones that vanish into ordinary values, and panics.

use crate::config::Config;
use crate::model::{Context, Finding, Function};
use crate::rules_common::{emit, span_site};
use crate::source::Inventory;
use crate::source_facts::macro_exprs;
use proc_macro2::Span;
use quote::ToTokens;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::visit::Visit;

pub(crate) fn evaluate_failures(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    library_panic_surface(inv, config, context, out);
    silent_fallbacks(inv, config, context, out);
}

fn compact(node: &impl ToTokens) -> String {
    node.to_token_stream().to_string().replace(' ', "")
}

/// Strip wrappers that do not change which operation produced a value.
fn peel(mut expr: &syn::Expr) -> &syn::Expr {
    loop {
        expr = match expr {
            syn::Expr::Paren(inner) => &inner.expr,
            syn::Expr::Group(inner) => &inner.expr,
            syn::Expr::Reference(inner) => &inner.expr,
            syn::Expr::Await(inner) => &inner.base,
            _ => return expr,
        };
    }
}

fn is_self(expr: &syn::Expr) -> bool {
    matches!(peel(expr), syn::Expr::Path(path) if path.path.is_ident("self"))
}

fn is_literal(expr: &syn::Expr) -> bool {
    matches!(peel(expr), syn::Expr::Lit(_))
}

fn call_path(call: &syn::ExprCall) -> Option<Vec<String>> {
    let syn::Expr::Path(path) = &*call.func else {
        return None;
    };
    Some(
        path.path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect(),
    )
}

const DATA_FORMATS: &[&str] = &[
    "serde_json",
    "toml",
    "serde_yaml",
    "ron",
    "bincode",
    "postcard",
    "ciborium",
    "rmp_serde",
    "quick_xml",
    "csv",
];

/// Name the operation when `expr` itself is a call that fails on bad runtime
/// input: parsing, decoding or reading. Only recognizable standard and
/// data-format calls count; an unknown callee is not guessed at.
fn runtime_operation(expr: &syn::Expr) -> Option<&'static str> {
    match peel(expr) {
        syn::Expr::MethodCall(call) => method_operation(call),
        syn::Expr::Call(call) => {
            let path = call_path(call)?;
            let last = path.last()?.as_str();
            let qualifier = path.iter().rev().nth(1).map(String::as_str);
            path_operation(qualifier, last)
        }
        _ => None,
    }
}

fn method_operation(call: &syn::ExprMethodCall) -> Option<&'static str> {
    let name = call.method.to_string();
    match (name.as_str(), call.args.len()) {
        ("parse", 0)
            if !is_self(&call.receiver)
                && !is_literal(&call.receiver)
                && !is_locally_formatted(&call.receiver) =>
        {
            Some("parse")
        }
        ("read_to_string" | "read_to_end", 1) => Some("read"),
        _ => None,
    }
}

fn path_operation(qualifier: Option<&str>, name: &str) -> Option<&'static str> {
    match (qualifier, name) {
        (Some("fs"), "read" | "read_to_string" | "read_dir") | (Some("File"), "open") => {
            Some("read")
        }
        (Some(format), "from_str" | "from_slice" | "from_reader" | "from_value")
            if DATA_FORMATS.contains(&format) =>
        {
            Some("decode")
        }
        (Some("hex"), "decode") | (_, "from_utf8") => Some("decode"),
        (Some(_), "from_str" | "parse_from_str" | "parse_from_rfc3339" | "parse_from_rfc2822") => {
            Some("parse")
        }
        _ => None,
    }
}

/// The expression an operation reads: its receiver or first argument.
fn operation_input(operation: &syn::Expr) -> Option<&syn::Expr> {
    match peel(operation) {
        syn::Expr::MethodCall(call) => Some(peel(&call.receiver)),
        syn::Expr::Call(call) => call.args.first().map(peel),
        _ => None,
    }
}

/// The variable an operation reads directly, as in `raw.parse()`.
fn input_name(operation: &syn::Expr) -> Option<String> {
    variable(operation_input(operation)?)
}

/// The variable behind the input: `raw` in `raw.trim().parse()` or `raw[0].parse()`.
fn input_root(operation: &syn::Expr) -> Option<String> {
    let mut expr = operation_input(operation)?;
    loop {
        expr = match peel(expr) {
            syn::Expr::MethodCall(call) => &call.receiver,
            syn::Expr::Field(field) => &field.base,
            syn::Expr::Index(index) => &index.expr,
            other => return variable(other).filter(|name| name != "self"),
        };
    }
}

fn variable(expr: &syn::Expr) -> Option<String> {
    let syn::Expr::Path(path) = peel(expr) else {
        return None;
    };
    path.path.get_ident().map(ToString::to_string)
}

/// `n.to_string().parse()` reads back text this function just produced.
fn is_locally_formatted(expr: &syn::Expr) -> bool {
    match peel(expr) {
        syn::Expr::MethodCall(call) => call.method == "to_string" && call.args.is_empty(),
        syn::Expr::Macro(mac) => mac.mac.path.is_ident("format"),
        _ => false,
    }
}

// --- silent-fallback -------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    DefaultValue,
    DroppedItem,
}

impl Shape {
    fn as_str(self) -> &'static str {
        match self {
            Self::DefaultValue => "default-value",
            Self::DroppedItem => "dropped-item",
        }
    }
}

struct Fallback {
    shape: Shape,
    operation: &'static str,
    value: String,
    merged_with_absent: bool,
    /// Where the finding points.
    span: Span,
    /// First and last line of the expression, where comments belong to it.
    lines: (usize, usize),
    /// First line of the statement around it.
    statement: usize,
}

fn silent_fallbacks(inv: &Inventory, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    for f in inv.functions.iter().filter(|f| f.selected && !f.is_test) {
        if doc_explains_failure(&f.doc) {
            continue;
        }
        let mut collector = FallbackCollector {
            params: &f.params,
            statement: f.site.line,
            found: Vec::new(),
        };
        collector.visit_block(&f.body);
        let sites: Vec<(&Fallback, Option<String>)> = collector
            .found
            .iter()
            .map(|fallback| (fallback, nearby_comment(f, fallback)))
            .filter(|(_, comment)| !comment.as_deref().is_some_and(explains_failure))
            .collect();
        let Some((first, _)) = sites.first() else {
            continue;
        };
        let details: Vec<Value> = sites
            .iter()
            .map(|(fallback, comment)| fallback_evidence(f, fallback, comment.as_deref()))
            .collect();
        emit(
            out,
            config,
            context,
            "silent-fallback",
            &span_site(f, first.span),
            fallback_message(f, first, sites.len()),
            json!({"owner":f.name,"count":sites.len(),"sites":details}),
        );
    }
}

fn fallback_evidence(f: &Function, fallback: &Fallback, comment: Option<&str>) -> Value {
    let loc = span_site(f, fallback.span);
    json!({
        "shape": fallback.shape.as_str(),
        "operation": fallback.operation,
        "fallback": fallback.value,
        "absent_and_malformed_merged": fallback.merged_with_absent,
        "comment": comment,
        "line": loc.line,
        "column": loc.column,
    })
}

fn fallback_message(f: &Function, first: &Fallback, count: usize) -> String {
    let effect = match first.shape {
        Shape::DefaultValue => format!("becomes {}", first.value),
        Shape::DroppedItem => "drops the item".to_string(),
    };
    let more = if count > 1 {
        format!(" ({count} such sites)")
    } else {
        String::new()
    };
    format!(
        "{} hides a failed {}: it {effect} with no error, log or explanation{more}. Can a caller tell bad input from a real value? Return or record the failure; keep the fallback if it is intended, and say why beside it.",
        f.name, first.operation
    )
}

/// Words that show a comment is about the failure, not merely nearby.
fn explains_failure(text: &str) -> bool {
    const WORDS: &[&str] = &[
        "malformed",
        "invalid",
        "unparse",
        "unreadable",
        "corrupt",
        "missing",
        "fail",
        "error",
        "overflow",
        "clamp",
        "fallback",
        "fall back",
        "falls back",
        "best effort",
        "best-effort",
        "ignore",
        "skip",
    ];
    let lower = text.to_lowercase();
    WORDS.iter().any(|word| lower.contains(word))
}

/// Whether the summary above any heading explains what a failure becomes.
/// "Returns an error when …" describes a failure that is reported, not hidden.
fn doc_explains_failure(doc: &str) -> bool {
    let summary: Vec<&str> = doc
        .lines()
        .take_while(|line| !line.starts_with('#'))
        .collect();
    summary.join(" ").split(". ").any(|sentence| {
        let lower = sentence.to_lowercase();
        let reported = lower.contains("error") && lower.contains("return");
        !reported && explains_failure(&lower)
    })
}

/// Comments inside the expression, plus the unbroken comment blocks directly
/// above it and above its statement.
fn nearby_comment(f: &Function, fallback: &Fallback) -> Option<String> {
    let above = |line: usize| {
        let mut first = line;
        while f
            .comments
            .iter()
            .any(|comment| comment.standalone && comment.line + 1 == first)
        {
            first -= 1;
        }
        first..line
    };
    let (start, end) = fallback.lines;
    let ranges = [above(fallback.statement), above(start), start..end + 1];
    let text: Vec<&str> = f
        .comments
        .iter()
        .filter(|comment| ranges.iter().any(|range| range.contains(&comment.line)))
        .map(|comment| comment.text.as_str())
        .collect();
    (!text.is_empty()).then(|| text.join(" "))
}

struct Source {
    operation: &'static str,
    /// The variable holding the text or bytes that failed, when it is one.
    input: Option<String>,
    /// The operation runs inside a closure on an `Option`, so its failure ends
    /// up in the same `None` as an absent input.
    merged_with_absent: bool,
}

/// Follow a method chain back to a fallible operation whose error is unseen.
fn hidden_source(expr: &syn::Expr) -> Option<Source> {
    let expr = peel(expr);
    if let Some(operation) = runtime_operation(expr) {
        return Some(Source {
            operation,
            input: input_root(expr),
            merged_with_absent: false,
        });
    }
    let syn::Expr::MethodCall(call) = expr else {
        return None;
    };
    match call.method.to_string().as_str() {
        "and_then" | "map" => call
            .args
            .first()
            .and_then(closure_discards)
            .map(|operation| Source {
                operation,
                input: None,
                merged_with_absent: true,
            })
            .or_else(|| hidden_source(&call.receiver)),
        "ok" | "or" | "or_else" | "filter" | "flatten" | "as_ref" | "as_deref" | "cloned"
        | "copied" => hidden_source(&call.receiver),
        // `map_err`, `inspect_err` and anything unknown may observe the error.
        _ => None,
    }
}

/// The operation whose failure leaves a closure as `None`: `x.parse().ok()?`
/// anywhere, or a result ending in `.ok()`. An `Option` the closure inspects
/// itself is handled there, so it does not count.
fn closure_discards(expr: &syn::Expr) -> Option<&'static str> {
    let syn::Expr::Closure(closure) = expr else {
        return None;
    };
    let mut visitor = DiscardedByTry(None);
    visitor.visit_expr(&closure.body);
    visitor.0.or_else(|| {
        results(&closure.body)
            .into_iter()
            .find_map(operation_made_optional)
    })
}

/// `x.parse().ok()`, possibly followed by steps that keep the `Option`.
fn operation_made_optional(expr: &syn::Expr) -> Option<&'static str> {
    let syn::Expr::MethodCall(call) = peel(expr) else {
        return None;
    };
    if call.method == "ok" && call.args.is_empty() {
        runtime_operation(&call.receiver)
    } else if ["map", "filter", "and_then"]
        .iter()
        .any(|name| call.method == name)
    {
        operation_made_optional(&call.receiver)
    } else {
        None
    }
}

/// Every expression a block, `if` or `match` can evaluate to.
fn results(expr: &syn::Expr) -> Vec<&syn::Expr> {
    match peel(expr) {
        syn::Expr::Block(inner) => block_result(&inner.block).map_or_else(Vec::new, results),
        syn::Expr::If(branch) => {
            let mut found = block_result(&branch.then_branch).map_or_else(Vec::new, results);
            if let Some((_, otherwise)) = &branch.else_branch {
                found.extend(results(otherwise));
            }
            found
        }
        syn::Expr::Match(node) => node
            .arms
            .iter()
            .flat_map(|arm| results(&arm.body))
            .collect(),
        other => vec![other],
    }
}

fn block_result(block: &syn::Block) -> Option<&syn::Expr> {
    match block.stmts.last() {
        Some(syn::Stmt::Expr(last, None)) => Some(last),
        _ => None,
    }
}

struct DiscardedByTry(Option<&'static str>);

impl<'ast> Visit<'ast> for DiscardedByTry {
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_try(&mut self, node: &'ast syn::ExprTry) {
        if self.0.is_none() {
            self.0 = operation_made_optional(&node.expr);
        }
        syn::visit::visit_expr_try(self, node);
    }
}

/// A closure such as `|s| s.parse()` whose `Result` the caller then flattens.
fn closure_result(expr: &syn::Expr) -> Option<&'static str> {
    let syn::Expr::Closure(closure) = expr else {
        return None;
    };
    results(&closure.body)
        .into_iter()
        .find_map(runtime_operation)
}

struct FallbackCollector<'a> {
    params: &'a [String],
    /// First line of the innermost statement being visited.
    statement: usize,
    found: Vec<Fallback>,
}

impl FallbackCollector<'_> {
    /// The text of a fallback that hides the failure in `source`. A value the
    /// caller passed in was the caller's decision.
    fn hides(&self, fallback: &syn::Expr, source: &Source) -> Option<String> {
        let chosen = variable(fallback).is_some_and(|name| self.params.contains(&name));
        if chosen || keeps_input(fallback, source) {
            return None;
        }
        ordinary_value(fallback)
    }

    /// `Err(_) => 0`, or the `else` of `let Ok(v) = …` and `if let Ok(v) = …`.
    fn check_branch(&mut self, source: &Source, body: &syn::Expr, span: Span, around: Span) {
        if is_continue(body) {
            self.push(Shape::DroppedItem, source, String::new(), span, around);
        } else if let Some(value) = self.hides(returned(body), source) {
            self.push(Shape::DefaultValue, source, value, span, around);
        }
    }

    fn push(&mut self, shape: Shape, source: &Source, value: String, span: Span, around: Span) {
        self.found.push(Fallback {
            shape,
            operation: source.operation,
            value,
            merged_with_absent: source.merged_with_absent,
            span,
            lines: (around.start().line, around.end().line),
            statement: self.statement,
        });
    }

    fn check_default(&mut self, call: &syn::ExprMethodCall) {
        let fallback = match (call.method.to_string().as_str(), call.args.first()) {
            ("unwrap_or_default", None) => None,
            ("unwrap_or" | "map_or" | "unwrap_or_else" | "map_or_else", Some(arg)) => Some(arg),
            _ => return,
        };
        let Some(source) = hidden_source(&call.receiver) else {
            return;
        };
        let value = match fallback {
            None => Some("the type's default".to_string()),
            Some(arg) => self.hides(arg, &source),
        };
        if let Some(value) = value {
            let (span, around) = (call.method.span(), call.span());
            self.push(Shape::DefaultValue, &source, value, span, around);
        }
    }

    fn check_dropped(&mut self, call: &syn::ExprMethodCall) {
        let argument = call.args.first();
        let operation = match call.method.to_string().as_str() {
            "filter_map" => argument.and_then(|argument| {
                closure_discards(argument).or_else(|| {
                    // `.map(|s| s.parse()).filter_map(Result::ok)`
                    (compact(argument) == "Result::ok")
                        .then(|| mapped_result(&call.receiver))
                        .flatten()
                })
            }),
            "flat_map" => argument.and_then(|argument| {
                closure_discards(argument).or_else(|| closure_result(argument))
            }),
            "flatten" => mapped_result(&call.receiver),
            _ => None,
        };
        if let Some(operation) = operation {
            let source = Source {
                operation,
                input: None,
                merged_with_absent: false,
            };
            let (span, around) = (call.method.span(), call.span());
            self.push(Shape::DroppedItem, &source, String::new(), span, around);
        }
    }
}

/// The operation in an iterator step such as `.map(|s| s.parse())`.
fn mapped_result(receiver: &syn::Expr) -> Option<&'static str> {
    match peel(receiver) {
        syn::Expr::MethodCall(call) if call.method == "map" => {
            call.args.first().and_then(closure_result)
        }
        _ => None,
    }
}

impl<'ast> Visit<'ast> for FallbackCollector<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        let outer = std::mem::replace(&mut self.statement, node.span().start().line);
        syn::visit::visit_stmt(self, node);
        self.statement = outer;
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        for argument in macro_exprs(node).into_iter().flatten() {
            self.visit_expr(&argument);
        }
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        if let syn::Expr::Let(condition) = peel(&node.cond)
            && is_ok_pattern(&condition.pat)
            && let Some((_, otherwise)) = &node.else_branch
            && let Some(source) = hidden_source(&condition.expr)
        {
            let span = node.if_token.span;
            self.check_branch(&source, otherwise, span, node.span());
        }
        syn::visit::visit_expr_if(self, node);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.check_default(call);
        self.check_dropped(call);
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        if let Some(source) = hidden_source(&node.expr) {
            let handles_success = node.arms.iter().any(|arm| is_ok_pattern(&arm.pat));
            for arm in &node.arms {
                let ignored = ignores_error(&arm.pat)
                    || (handles_success && matches!(arm.pat, syn::Pat::Wild(_)));
                if ignored {
                    self.check_branch(&source, &arm.body, arm.pat.span(), node.span());
                }
            }
        }
        syn::visit::visit_expr_match(self, node);
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        if let Some(init) = &node.init
            && let Some((_, otherwise)) = &init.diverge
            && let Some(source) = hidden_source(&init.expr)
        {
            let span = node.let_token.span;
            self.check_branch(&source, otherwise, span, node.span());
        }
        syn::visit::visit_local(self, node);
    }
}

/// `Err(_) => Name::Text(raw)` still carries the input, so nothing is lost.
fn keeps_input(fallback: &syn::Expr, source: &Source) -> bool {
    source
        .input
        .as_deref()
        .is_some_and(|name| mentions(fallback.to_token_stream(), name))
}

/// Whether an identifier occurs anywhere, macro arguments included.
fn mentions(tokens: proc_macro2::TokenStream, name: &str) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Group(group) => mentions(group.stream(), name),
        proc_macro2::TokenTree::Ident(ident) => ident == name,
        _ => false,
    })
}

fn ignores_error(pat: &syn::Pat) -> bool {
    let syn::Pat::TupleStruct(tuple) = pat else {
        return false;
    };
    tuple.path.is_ident("Err")
        && tuple.elems.iter().all(|elem| match elem {
            syn::Pat::Wild(_) | syn::Pat::Rest(_) => true,
            syn::Pat::Ident(name) => name.ident.to_string().starts_with('_'),
            _ => false,
        })
}

fn is_ok_pattern(pat: &syn::Pat) -> bool {
    matches!(pat, syn::Pat::TupleStruct(tuple) if tuple.path.is_ident("Ok"))
}

/// `return 0` hides a failure just as `0` does.
fn returned(expr: &syn::Expr) -> &syn::Expr {
    match sole_expr(expr) {
        syn::Expr::Return(node) => node.expr.as_deref().unwrap_or(expr),
        other => other,
    }
}

/// The last expression of a block, when the block is nothing else.
fn sole_expr(expr: &syn::Expr) -> &syn::Expr {
    if let syn::Expr::Block(block) = expr
        && let [syn::Stmt::Expr(only, _)] = block.block.stmts.as_slice()
    {
        return sole_expr(only);
    }
    expr
}

fn is_continue(expr: &syn::Expr) -> bool {
    matches!(sole_expr(expr), syn::Expr::Continue(_))
}

/// Text of a fallback that looks like a legitimate value. `None`, booleans
/// (a probe's answer), errors, and code that logs or leaves are not.
fn ordinary_value(expr: &syn::Expr) -> Option<String> {
    let body = match expr {
        syn::Expr::Closure(closure) if closure.inputs.iter().all(ignored_input) => &*closure.body,
        syn::Expr::Closure(_) => return None,
        other => other,
    };
    let body = sole_expr(body);
    let mut visitor = Visible(false);
    visitor.visit_expr(body);
    let text = compact(body);
    let answer = matches!(
        text.as_str(),
        "None" | "Ok(None)" | "true" | "false" | "()" | "Ok(())" | "{}"
    );
    (!visitor.0 && !answer).then(|| text.chars().take(80).collect())
}

fn ignored_input(pat: &syn::Pat) -> bool {
    match pat {
        syn::Pat::Wild(_) => true,
        syn::Pat::Ident(name) => name.ident.to_string().starts_with('_'),
        _ => false,
    }
}

/// Whether a fallback shows the failure: it logs, leaves, or builds an error.
struct Visible(bool);

impl<'ast> Visit<'ast> for Visible {
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let data = mac
            .path
            .segments
            .last()
            .is_some_and(|name| name.ident == "vec" || name.ident == "format");
        self.0 |= !data;
    }
    fn visit_expr_return(&mut self, _: &'ast syn::ExprReturn) {
        self.0 = true;
    }
    fn visit_expr_break(&mut self, _: &'ast syn::ExprBreak) {
        self.0 = true;
    }
    fn visit_expr_continue(&mut self, _: &'ast syn::ExprContinue) {
        self.0 = true;
    }
    fn visit_ident(&mut self, ident: &'ast proc_macro2::Ident) {
        let name = ident.to_string();
        // `FALLBACK_REQUEST_ID` and `Outcome::Uncertain` say what happened.
        let lower = name.to_lowercase();
        self.0 |= name == "Err"
            || ["error", "invalid", "fallback", "unknown", "uncertain"]
                .iter()
                .any(|word| lower.contains(word));
    }
}

// --- library-panic-surface -------------------------------------------------

fn library_panic_surface(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for f in inv
        .functions
        .iter()
        .filter(|f| f.selected && f.is_library && !f.is_test && !f.is_index_impl)
    {
        let mut visitor = PanicCollector {
            params: &f.params,
            documented: f.doc.contains("# Panics"),
            strings: BTreeSet::new(),
            stated_invariants: 0,
            sites: Vec::new(),
        };
        visitor.visit_block(&f.body);
        let Some((_, first_span)) = visitor.sites.first() else {
            continue;
        };
        let site = span_site(f, *first_span);
        let details: Vec<Value> = visitor
            .sites
            .iter()
            .map(|(kind, span)| {
                let loc = span_site(f, *span);
                json!({"kind":kind,"line":loc.line,"column":loc.column})
            })
            .collect();
        emit(
            out,
            config,
            context,
            "library-panic-surface",
            &site,
            format!(
                "{} has {} panic site(s) in library code. If this fires, whose bug is it? Return an error for bad input or a failed operation; for an internal invariant, use expect() and state why it holds.",
                f.name,
                visitor.sites.len()
            ),
            json!({"owner":f.name,"count":visitor.sites.len(),"stated_invariants":visitor.stated_invariants,"sites":details}),
        );
    }
}

struct PanicCollector<'a> {
    params: &'a [String],
    documented: bool,
    /// Local variables that hold a `String`.
    strings: BTreeSet<String>,
    stated_invariants: usize,
    sites: Vec<(&'static str, Span)>,
}

impl PanicCollector<'_> {
    fn unwrap_kind(&self, receiver: &syn::Expr) -> Option<&'static str> {
        if self.documented || self.cannot_fail(receiver) {
            None
        } else if runtime_operation(receiver).is_some() {
            Some("runtime-input")
        } else if is_partial_cmp(receiver) {
            Some("float-ordering")
        } else {
            Some("unwrap")
        }
    }

    fn expect_kind(&mut self, call: &syn::ExprMethodCall) -> Option<&'static str> {
        // `Option::expect` takes text. A parser's own `expect(Token::Comma)`
        // does not, and the text behind a constant is not known here.
        let text = message_text(call.args.first()?)?;
        if self.documented || self.cannot_fail(&call.receiver) {
            None
        } else if self.reads_or_parses_parameter(&call.receiver) {
            Some("runtime-input")
        } else if restates_failure(&text) {
            Some("expect-restates-failure")
        } else {
            self.stated_invariants += 1;
            None
        }
    }

    fn cannot_fail(&self, receiver: &syn::Expr) -> bool {
        is_poison_check(receiver) || is_constant_input(receiver) || self.writes_to_string(receiver)
    }

    /// `write!(text, …)` into a local `String` always succeeds.
    fn writes_to_string(&self, receiver: &syn::Expr) -> bool {
        let syn::Expr::Macro(node) = peel(receiver) else {
            return false;
        };
        let name = node.mac.path.segments.last().map(|last| &last.ident);
        name.is_some_and(|name| name == "write" || name == "writeln")
            && macro_exprs(&node.mac)
                .and_then(|arguments| arguments.first().and_then(variable))
                .is_some_and(|target| self.strings.contains(&target))
    }

    /// Reading always depends on the environment. Parsing does when the text is
    /// this function's own parameter; otherwise a stated invariant may hold.
    fn reads_or_parses_parameter(&self, receiver: &syn::Expr) -> bool {
        match runtime_operation(receiver) {
            Some("read") => true,
            Some(_) => input_name(receiver)
                .is_some_and(|name| name != "self" && self.params.contains(&name)),
            None => false,
        }
    }
}

impl<'ast> Visit<'ast> for PanicCollector<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let kind = if node.method == "unwrap" && node.args.is_empty() {
            self.unwrap_kind(&node.receiver)
        } else if node.method == "expect" && node.args.len() == 1 {
            self.expect_kind(node)
        } else {
            None
        };
        if let Some(kind) = kind {
            self.sites.push((kind, node.method.span()));
        }
        syn::visit::visit_expr_method_call(self, node);
    }
    fn visit_local(&mut self, node: &'ast syn::Local) {
        if let syn::Pat::Ident(name) = &node.pat
            && let Some(init) = &node.init
            && creates_string(&init.expr)
        {
            self.strings.insert(name.ident.to_string());
        }
        syn::visit::visit_local(self, node);
    }
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(last) = node.path.segments.last() {
            let kind = match last.ident.to_string().as_str() {
                "panic" if !self.documented => Some("panic!"),
                "todo" => Some("todo!"),
                "unimplemented" => Some("unimplemented!"),
                _ => None,
            };
            if let Some(kind) = kind {
                self.sites.push((kind, node.path.span()));
            }
        }
        for argument in macro_exprs(node).into_iter().flatten() {
            self.visit_expr(&argument);
        }
    }
}

/// These fail only when another thread panicked. `wait` takes the guard, which
/// tells a condition variable from a child process.
fn is_poison_check(expr: &syn::Expr) -> bool {
    let syn::Expr::MethodCall(call) = peel(expr) else {
        return false;
    };
    let name = call.method.to_string();
    match call.args.len() {
        0 => matches!(name.as_str(), "lock" | "read" | "write" | "join"),
        _ => matches!(name.as_str(), "wait" | "wait_while" | "wait_timeout"),
    }
}

fn creates_string(expr: &syn::Expr) -> bool {
    match peel(expr) {
        syn::Expr::Call(call) => call_path(call).is_some_and(|path| {
            path.iter()
                .rev()
                .nth(1)
                .is_some_and(|owner| owner == "String")
        }),
        syn::Expr::Macro(node) => node.mac.path.is_ident("format"),
        _ => false,
    }
}

/// Every input is a literal, so the first test run settles whether it works.
fn is_constant_input(expr: &syn::Expr) -> bool {
    match peel(expr) {
        syn::Expr::Call(call) => !call.args.is_empty() && call.args.iter().all(is_literal),
        syn::Expr::MethodCall(call) => {
            is_literal(&call.receiver) && call.args.iter().all(is_literal)
        }
        _ => false,
    }
}

fn is_partial_cmp(expr: &syn::Expr) -> bool {
    matches!(peel(expr), syn::Expr::MethodCall(call) if call.method == "partial_cmp")
}

/// The words of an `expect` message written in place, including `&format!(…)`.
fn message_text(expr: &syn::Expr) -> Option<String> {
    match peel(expr) {
        syn::Expr::Lit(literal) => match &literal.lit {
            syn::Lit::Str(text) => Some(text.value()),
            _ => None,
        },
        syn::Expr::Macro(node) if node.mac.path.is_ident("format") => {
            macro_exprs(&node.mac)?.first().and_then(message_text)
        }
        _ => None,
    }
}

/// "failed to build client" says that it broke, not why it cannot.
fn restates_failure(message: &str) -> bool {
    const OPENERS: &[&str] = &[
        "fail",
        "could not",
        "couldn't",
        "cannot",
        "can't",
        "unable",
        "error",
        "bad ",
        "invalid",
        "unexpected",
    ];
    // "cannot be empty: the constructor checks it" does say why.
    const REASONS: &[&str] = &["because", "since ", "cannot be", "can't be", "cannot fail"];
    let lower = message.trim().to_lowercase();
    lower.is_empty()
        || (OPENERS.iter().any(|opener| lower.starts_with(opener))
            && !REASONS.iter().any(|reason| lower.contains(reason)))
}
