use crate::call_resolution::Program;
use crate::config::Config;
use crate::model::{Context, Finding, Function, Import, StructureSnapshot};
use crate::rules_common::{
    Edge, FunctionMap, ImportScopes, emit, is_exempt_similarity_pair, module_display,
    module_target, nested_statements, normalized, normalized_bindings, own_statements, prefix,
    renumbered, resolve_path, resolved_call, span_site, token_sequence, unique_functions,
};
use crate::rules_extended;
use crate::rules_guardrails::evaluate_guardrails;
use crate::rules_restricted::evaluate_restricted_uses;
use crate::rules_sans_io::evaluate_sans_io;
use crate::source::Inventory;
use proc_macro2::TokenTree;
use quote::ToTokens;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syn::spanned::Spanned;
use syn::visit::Visit;

pub fn evaluate(inv: &Inventory, config: &Config, context: &Context) -> Vec<Finding> {
    evaluate_with_structure(inv, config, context).0
}

pub fn evaluate_with_structure(
    inv: &Inventory,
    config: &Config,
    context: &Context,
) -> (Vec<Finding>, StructureSnapshot) {
    let mut findings = Vec::new();
    crate_dependencies(inv, config, context, &mut findings);
    let edges = imports(inv, config, context, &mut findings);
    cycles(&edges, config, context, &mut findings);
    for function in inv.functions.iter().filter(|f| f.selected) {
        function_rules(function, inv, config, context, &mut findings);
    }
    lifecycle(inv, config, context, &mut findings);
    history_and_call_paths(inv, config, context, &mut findings);
    if !config.sans_io_policies.is_empty() || !config.restricted_use_policies.is_empty() {
        let mut program = Program::new(inv);
        evaluate_sans_io(&mut program, inv, config, context, &mut findings);
        evaluate_restricted_uses(&mut program, inv, config, context, &mut findings);
    }
    evaluate_guardrails(inv, config, context, &mut findings);
    similarity(inv, config, context, &mut findings);
    rules_extended::evaluate_extended(inv, &edges, config, context, &mut findings);
    let structure = rules_extended::build_structure_snapshot(inv, &edges);
    findings.sort_by(|a, b| {
        (&a.path, a.line, a.column, a.rule, &a.message)
            .cmp(&(&b.path, b.line, b.column, b.rule, &b.message))
            .then_with(|| a.evidence.to_string().cmp(&b.evidence.to_string()))
    });
    findings.dedup_by(|a, b| {
        a.path == b.path
            && a.line == b.line
            && a.column == b.column
            && a.rule == b.rule
            && a.severity == b.severity
            && a.message == b.message
            && a.evidence == b.evidence
    });
    (findings, structure)
}

fn crate_dependencies(inv: &Inventory, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    for package in inv.packages.iter().filter(|p| p.selected) {
        for dep in &package.dependencies {
            check_crate_dependency(package, dep, config, context, out);
        }
    }
}

fn check_crate_dependency(
    package: &crate::source::Package,
    dep: &crate::source::Dependency,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let Some(site) = &dep.site else { return };
    for policy in &config.crate_policies {
        if !policy.packages.contains(&package.name) {
            continue;
        }
        if policy.forbidden.contains(&dep.name) {
            emit(
                out,
                config,
                context,
                "forbidden-crate-dependency",
                site,
                format!(
                    "{} declares {} under policy {}. Investigate whether the dependency can move behind an adapter; retain it if this package owns the integration.",
                    package.name, dep.name, policy.name
                ),
                json!({"policy":policy.name,"package":package.name,"dependency":dep.name,"rename":dep.rename,"kind":dep.kind,"optional":dep.optional,"target":dep.target}),
            );
        } else if !policy.allowed.is_empty() && !policy.allowed.contains(&dep.name) {
            emit(
                out,
                config,
                context,
                "forbidden-crate-dependency",
                site,
                format!(
                    "{} declares {} which is not in the allowed list for policy {}. Move the dependency behind an allowed boundary or update the policy if this layer owns it.",
                    package.name, dep.name, policy.name
                ),
                json!({"policy":policy.name,"mode":"allowed","allowed":policy.allowed,"package":package.name,"dependency":dep.name,"rename":dep.rename,"kind":dep.kind,"optional":dep.optional,"target":dep.target}),
            );
        }
    }
}

type AliasMap = BTreeMap<(String, String, String), Vec<String>>;
type ReexportMap = BTreeMap<(String, String), Vec<String>>;

fn import_aliases(inv: &Inventory) -> AliasMap {
    let mut aliases = BTreeMap::new();
    for import in &inv.imports {
        if let Some(alias) = &import.alias {
            aliases
                .entry((import.target.clone(), import.from.clone(), alias.clone()))
                .or_insert_with(Vec::new)
                .push(resolve_path(&import.from, &import.raw));
        }
    }
    aliases
}

fn public_reexports(inv: &Inventory) -> ReexportMap {
    let mut reexports = BTreeMap::new();
    for import in inv.imports.iter().filter(|import| import.public) {
        if let Some(alias) = &import.alias {
            reexports
                .entry((import.target.clone(), format!("{}::{alias}", import.from)))
                .or_insert_with(Vec::new)
                .push(resolve_path(&import.from, &import.raw));
        }
    }
    reexports
}

fn alias_resolved_path(import: &Import, aliases: &AliasMap) -> String {
    let mut path = resolve_path(&import.from, &import.raw);
    if let Some((head, tail)) = path.split_once("::") {
        if let Some(destinations) =
            aliases.get(&(import.target.clone(), import.from.clone(), head.to_string()))
            && destinations.len() == 1
        {
            path = format!("{}::{tail}", destinations[0]);
        }
    } else if let Some(destinations) =
        aliases.get(&(import.target.clone(), import.from.clone(), path.clone()))
        && destinations.len() == 1
    {
        path = destinations[0].clone();
    }
    path
}

fn resolved_import_path(import: &Import, aliases: &AliasMap, reexports: &ReexportMap) -> String {
    let mut path = alias_resolved_path(import, aliases);
    let mut seen = BTreeSet::new();
    let mut applied = BTreeSet::new();
    for _ in 0..32 {
        if !seen.insert(path.clone()) {
            break;
        }
        let replacement = reexports
            .iter()
            .filter(|((target, exported), destinations)| {
                *target == import.target
                    && !applied.contains(exported.as_str())
                    && prefix(exported, &path, "::")
                    && destinations.len() == 1
            })
            .max_by_key(|((_, exported), _)| exported.len());
        let Some(((_, exported), destinations)) = replacement else {
            break;
        };
        applied.insert(exported.as_str());
        let next = format!("{}{}", destinations[0], &path[exported.len()..]);
        if seen.contains(&next) {
            break;
        }
        path = next;
    }
    path
}

/// `std` and other crates can be forbidden by name. An `allowed` list only
/// describes the workspace's own modules, so it says nothing about them.
fn check_external_import(
    import: &Import,
    path: &str,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for policy in &config.module_policies {
        let covers = |list: &[String], path: &str| list.iter().any(|m| prefix(m, path, "::"));
        if !covers(&policy.modules, &import.from) || !covers(&policy.forbidden, path) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "forbidden-module-use",
            &import.site,
            format!(
                "{} imports {path} under policy {}. Investigate moving the use behind the intended boundary; retain it if this module owns the adapter.",
                import.from, policy.name
            ),
            json!({"policy":policy.name,"from_module":import.from,"to_module":path,"target":import.target,"raw_path":import.raw,"alias":import.alias}),
        );
    }
}

fn check_module_policies(
    import: &Import,
    destination: &str,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for policy in &config.module_policies {
        if !policy
            .modules
            .iter()
            .any(|module| prefix(module, &import.from, "::"))
        {
            continue;
        }
        if policy
            .forbidden
            .iter()
            .any(|module| prefix(module, destination, "::"))
        {
            emit(
                out,
                config,
                context,
                "forbidden-module-use",
                &import.site,
                format!(
                    "{} imports {} under policy {}. Investigate moving the use behind the intended boundary; retain it if this module owns the adapter.",
                    import.from, destination, policy.name
                ),
                json!({"policy":policy.name,"from_module":import.from,"to_module":destination,"target":import.target,"raw_path":import.raw,"alias":import.alias}),
            );
        } else if !policy.allowed.is_empty()
            && destination != import.from
            && !policy
                .allowed
                .iter()
                .any(|module| prefix(module, destination, "::"))
        {
            emit(
                out,
                config,
                context,
                "forbidden-module-use",
                &import.site,
                format!(
                    "{} imports {} which is outside allowed modules for policy {}. Route through an allowed layer or update the policy if this module owns the dependency.",
                    import.from, destination, policy.name
                ),
                json!({"policy":policy.name,"mode":"allowed","allowed":policy.allowed,"from_module":import.from,"to_module":destination,"target":import.target,"raw_path":import.raw,"alias":import.alias}),
            );
        }
    }
}

fn check_facade_policies(
    import: &Import,
    pre_reexport_path: &str,
    names: &BTreeSet<&str>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let Some(written_dest) = names
        .iter()
        .filter(|name| prefix(name, pre_reexport_path, "::"))
        .max_by_key(|name| name.len())
    else {
        return;
    };
    for policy in &config.facade_policies {
        if prefix(&policy.facade, &import.from, "::") {
            continue;
        }
        let bypasses = if policy.internal_prefixes.is_empty() {
            *written_dest != policy.facade && prefix(&policy.facade, written_dest, "::")
        } else {
            policy
                .internal_prefixes
                .iter()
                .any(|internal| prefix(internal, written_dest, "::"))
        };
        if !bypasses {
            continue;
        }
        emit(
            out,
            config,
            context,
            "facade-boundary-bypass",
            &import.site,
            format!(
                "{} imports internal module {} directly, bypassing facade {} under policy {}. Import through the facade instead; re-export the item at the facade if it belongs to the contract.",
                import.from, written_dest, policy.facade, policy.name
            ),
            json!({"policy":policy.name,"facade":policy.facade,"from_module":import.from,"to_module":written_dest,"target":import.target,"raw_path":import.raw}),
        );
    }
}

fn imports(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) -> Vec<Edge> {
    let aliases = import_aliases(inv);
    let reexports = public_reexports(inv);
    let mut modules: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for module in &inv.modules {
        modules
            .entry(&module.target)
            .or_default()
            .insert(&module.name);
    }
    let mut edges = Vec::new();
    for import in inv.imports.iter().filter(|import| import.selected) {
        let Some(names) = modules.get(import.target.as_str()) else {
            continue;
        };
        let pre_reexport = alias_resolved_path(import, &aliases);
        let Some(path) = resolve_internal_import(import, &aliases, &reexports, names, inv) else {
            let path = resolved_import_path(import, &aliases, &reexports);
            check_external_import(import, &path, config, context, out);
            continue;
        };
        let Some(destination) = names
            .iter()
            .filter(|name| prefix(name, &path, "::"))
            .max_by_key(|name| name.len())
        else {
            continue;
        };
        check_module_policies(import, destination, config, context, out);
        check_facade_policies(import, &pre_reexport, names, config, context, out);
        if *destination != import.from {
            edges.push(Edge {
                from: format!("{}|{}", import.target, import.from),
                to: format!("{}|{}", import.target, destination),
                is_reexport: import.public,
                site: import.site.clone(),
            });
        }
    }
    append_glob_reference_edges(inv, &modules, &mut edges);
    edges
}

fn append_glob_reference_edges(
    inv: &Inventory,
    modules: &BTreeMap<&str, BTreeSet<&str>>,
    edges: &mut Vec<Edge>,
) {
    let scopes = ImportScopes::new(inv);
    let mut seen = BTreeSet::new();
    for f in inv.functions.iter().filter(|f| f.selected && !f.is_test) {
        if !scopes.has_glob(&f.module) {
            continue;
        }
        let Some(names) = modules.get(f.target.as_str()) else {
            continue;
        };
        for raw_ty in f.param_types.iter().chain(&f.return_type_paths) {
            let Some(resolved) =
                scopes.resolve_glob_symbol(&f.module, raw_ty, &inv.symbols, &f.target)
            else {
                continue;
            };
            let Some(dest) = names
                .iter()
                .filter(|name| prefix(name, &resolved, "::"))
                .max_by_key(|name| name.len())
            else {
                continue;
            };
            if *dest != f.module && seen.insert((&f.target, &f.module, *dest)) {
                edges.push(Edge {
                    from: format!("{}|{}", f.target, f.module),
                    to: format!("{}|{}", f.target, dest),
                    is_reexport: false,
                    site: f.site.clone(),
                });
            }
        }
    }
}

fn resolve_internal_import(
    import: &Import,
    aliases: &AliasMap,
    reexports: &ReexportMap,
    names: &BTreeSet<&str>,
    inv: &Inventory,
) -> Option<String> {
    let path = resolved_import_path(import, aliases, reexports);
    if names.contains(path.as_str()) || inv.symbols.contains(&(import.target.clone(), path.clone()))
    {
        return Some(path);
    }
    if !import.raw.starts_with("crate::")
        && !import.raw.starts_with("self::")
        && !import.raw.starts_with("super::")
    {
        let child = format!("{}::{path}", import.from);
        if names.contains(child.as_str())
            || inv
                .symbols
                .contains(&(import.target.clone(), child.clone()))
        {
            return Some(child);
        }
    }
    None
}

fn is_cycle_exempt_edge(edge: &Edge) -> bool {
    let from = module_display(&edge.from);
    let to = module_display(&edge.to);
    if edge.is_reexport && !from.contains("::") {
        return true;
    }
    matches!(
        (
            to.strip_prefix(from).and_then(|s| s.strip_prefix("::")),
            from.strip_prefix(to).and_then(|s| s.strip_prefix("::")),
        ),
        (Some("private" | "sealed"), _) | (_, Some("private" | "sealed"))
    )
}

fn cycles(edges: &[Edge], config: &Config, context: &Context, out: &mut Vec<Finding>) {
    let active_edges: Vec<&Edge> = edges
        .iter()
        .filter(|edge| !is_cycle_exempt_edge(edge))
        .collect();
    let mut graph: BTreeMap<String, Vec<Edge>> = BTreeMap::new();
    for edge in &active_edges {
        graph
            .entry(edge.from.clone())
            .or_default()
            .push((*edge).clone());
    }
    for values in graph.values_mut() {
        values.sort_by(|a, b| {
            (&a.to, &a.site.path, a.site.line).cmp(&(&b.to, &b.site.path, b.site.line))
        });
    }
    let nodes: BTreeSet<String> = active_edges
        .iter()
        .flat_map(|e| [e.from.clone(), e.to.clone()])
        .collect();
    let mut reverse: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in &active_edges {
        reverse
            .entry(edge.to.clone())
            .or_default()
            .push(edge.from.clone());
    }
    let mut assigned = BTreeSet::new();
    for start in nodes {
        if assigned.contains(&start) {
            continue;
        }
        let forward = reachable(&start, |node| {
            graph
                .get(node)
                .into_iter()
                .flatten()
                .map(|e| e.to.clone())
                .collect()
        });
        let backward = reachable(&start, |node| {
            reverse.get(node).cloned().unwrap_or_default()
        });
        let members: BTreeSet<String> = forward.intersection(&backward).cloned().collect();
        assigned.extend(members.iter().cloned());
        if members.len() < 2 {
            continue;
        }
        let mut path = Vec::new();
        let mut visited = BTreeSet::from([start.clone()]);
        if let Some(witness) = cycle_from(&start, &start, &graph, &mut visited, &mut path) {
            emit_cycle(&members, &start, &witness, config, context, out);
        }
    }
}

fn emit_cycle(
    members: &BTreeSet<String>,
    start: &str,
    witness: &[Edge],
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let evidence: Vec<Value> = witness
        .iter()
        .map(|edge| {
            json!({
                "from_module":module_display(&edge.from),"to_module":module_display(&edge.to),
                "target":module_target(&edge.from),"path":edge.site.path,"line":edge.site.line
            })
        })
        .collect();
    let names: Vec<_> = members
        .iter()
        .map(|member| module_display(member))
        .collect();
    emit(
        out,
        config,
        context,
        "module-use-cycle",
        &witness[0].site,
        format!(
            "Resolved imports form a cycle through {}. Investigate a shared owner for the exchanged behavior; retain the modules if the mutual dependency is deliberate and clearer than extraction.",
            names.join(", ")
        ),
        json!({"members":names,"target":module_target(start),"edges":evidence}),
    );
}

fn reachable(start: &str, neighbors: impl Fn(&str) -> Vec<String>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![start.to_string()];
    while let Some(node) = pending.pop() {
        if seen.insert(node.clone()) {
            pending.extend(neighbors(&node));
        }
    }
    seen
}

fn cycle_from(
    start: &str,
    current: &str,
    graph: &BTreeMap<String, Vec<Edge>>,
    visited: &mut BTreeSet<String>,
    path: &mut Vec<Edge>,
) -> Option<Vec<Edge>> {
    for edge in graph.get(current).into_iter().flatten() {
        if edge.to == start && !path.is_empty() {
            let mut result = path.clone();
            result.push(edge.clone());
            return Some(result);
        }
        if visited.insert(edge.to.clone()) {
            path.push(edge.clone());
            if let Some(found) = cycle_from(start, &edge.to, graph, visited, path) {
                return Some(found);
            }
            // A module that failed once stays visited: any later way back to the
            // start would pass through a module that had already failed itself.
            path.pop();
        }
    }
    None
}

fn function_rules(
    f: &Function,
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    length_and_depth(f, config, context, out);
    error_string_rule(f, config, context, out);
    wrapper_rule(f, inv, config, context, out);
    hot_path_rules(f, config, context, out);
    outcome_rules(f, config, context, out);
}

fn length_and_depth(f: &Function, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    let lines = f.end_line.saturating_sub(f.site.line) + 1;
    if lines >= 60 {
        emit(
            out,
            config,
            context,
            "long-function",
            &f.site,
            format!(
                "Review this {lines}-line function: can a caller-facing step be named and extracted? Keep it together if the sequence is easier to verify as one unit."
            ),
            json!({"owner":f.name,"start_line":f.site.line,"end_line":f.end_line,"line_count":lines}),
        );
    }
    let mut depth = Depth::default();
    depth.visit_block(&f.body);
    if depth.max >= 4 {
        emit(
            out,
            config,
            context,
            "deep-nesting",
            &f.site,
            format!(
                "{} reaches control-flow depth {}. Investigate whether a decision can be named or returned early; retain the shape if the nested conditions express one auditable invariant.",
                f.name, depth.max
            ),
            json!({"owner":f.name,"depth":depth.max,"constructs":depth.best}),
        );
    }
}

fn error_string_rule(f: &Function, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    if !f.is_public || !f.is_library || !returns_string_result(&f.output) {
        return;
    }
    let mut conversions = ErrorStringSites::default();
    conversions.visit_block(&f.body);
    let Some(span) = conversions.sites.first() else {
        return;
    };
    let site = span_site(f, *span);
    emit(
        out,
        config,
        context,
        "error-string-erasure",
        &site,
        format!(
            "{} converts a result error to text. Investigate whether callers need a structured cause or partial outcome; keep text at a presentation boundary.",
            f.name
        ),
        json!({"owner":f.name,"signature_result":f.output.to_token_stream().to_string(),"conversion_line":site.line}),
    );
}

fn wrapper_rule(
    f: &Function,
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    if !f.is_public
        || f.body.stmts.len() != 1
        || config.review.compatibility_facades.contains(&f.name)
    {
        return;
    }
    let statement = &f.body.stmts[0];
    let Some(callee) = forwarded_callee(f, statement, inv) else {
        return;
    };
    emit(
        out,
        config,
        context,
        "pass-through-wrapper",
        &f.site,
        format!(
            "{} only forwards a call. Investigate whether callers would be clearer using the target directly; retain this wrapper if it owns a stable compatibility boundary.",
            f.name
        ),
        json!({"owner":f.name,"callee":callee,"call_line":statement.span().start().line,"body":statement.to_token_stream().to_string()}),
    );
}

fn hot_path_rules(f: &Function, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    for policy in &config.hot_path_policies {
        if !policy.functions.contains(&f.name) {
            continue;
        }
        for collection in &policy.collections {
            if !f.params.contains(collection) {
                continue;
            }
            let mut scans = CollectionScans {
                collection,
                sites: Vec::new(),
            };
            scans.visit_block(&f.body);
            let Some(span) = scans.sites.first() else {
                continue;
            };
            let site = span_site(f, *span);
            emit(
                out,
                config,
                context,
                "hot-path-collection-scan",
                &site,
                format!(
                    "{} scans {} on a named hot path. Measure decoded records and latency as history grows; retain the scan if its bound is fixed or required for verification.",
                    f.name, collection
                ),
                json!({"policy":policy.name,"owner":f.name,"collection":collection,"scan_line":site.line}),
            );
        }
    }
}

fn outcome_rules(f: &Function, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    for policy in &config.outcome_policies {
        if !policy.functions.contains(&f.name) {
            continue;
        }
        let mut branches = OutcomeBranches {
            outcome_fields: &policy.outcome_fields,
            receipt_fields: &policy.receipt_fields,
            spans: Vec::new(),
        };
        branches.visit_block(&f.body);
        for span in branches.spans {
            let site = span_site(f, span);
            emit(
                out,
                config,
                context,
                "committed-outcome-erasure",
                &site,
                format!(
                    "{} turns a configured post-commit outcome failure into an error without a structured receipt. Can its caller recover the receipt without parsing text? Return a receipt-bearing result if the operation committed; retain an ordinary error for a pre-commit failure.",
                    f.name
                ),
                json!({"policy":policy.name,"owner":f.name,"outcome_fields":policy.outcome_fields,"receipt_fields":policy.receipt_fields,"branch_line":site.line,"policy_assumption":"outcome is post-commit"}),
            );
        }
    }
}

struct OutcomeBranches<'a> {
    outcome_fields: &'a [String],
    receipt_fields: &'a [String],
    spans: Vec<proc_macro2::Span>,
}

impl<'ast> Visit<'ast> for OutcomeBranches<'_> {
    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        if let syn::Expr::Let(condition) = &*node.cond
            && let syn::Pat::TupleStruct(pattern) = &*condition.pat
            && pattern.path.is_ident("Err")
            && let syn::Expr::Field(field) = &*condition.expr
            && let syn::Member::Named(name) = &field.member
            && self.outcome_fields.iter().any(|item| name == item)
        {
            let mut returns = ErrorReturns {
                receipt_fields: self.receipt_fields,
                has_error: false,
                has_receipt_struct: false,
            };
            returns.visit_block(&node.then_branch);
            if returns.has_error && !returns.has_receipt_struct {
                self.spans.push(node.span());
            }
        }
        syn::visit::visit_expr_if(self, node);
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

struct ErrorReturns<'a> {
    receipt_fields: &'a [String],
    has_error: bool,
    has_receipt_struct: bool,
}
impl<'ast> Visit<'ast> for ErrorReturns<'_> {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*node.func
            && path.path.is_ident("Err")
        {
            self.has_error = true;
            let mut receipt = ReceiptStruct {
                fields: self.receipt_fields,
                found: false,
            };
            for argument in &node.args {
                receipt.visit_expr(argument);
            }
            self.has_receipt_struct |= receipt.found;
        }
        syn::visit::visit_expr_call(self, node);
    }
}

struct ReceiptStruct<'a> {
    fields: &'a [String],
    found: bool,
}
impl<'ast> Visit<'ast> for ReceiptStruct<'_> {
    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        if node.fields.iter().any(|field| {
            matches!(&field.member, syn::Member::Named(name) if self.fields.iter().any(|item| name == item))
        }) {
            self.found = true;
        }
        syn::visit::visit_expr_struct(self, node);
    }
}

#[derive(Default)]
struct Calls {
    paths: Vec<(String, proc_macro2::Span)>,
    methods: Vec<(String, proc_macro2::Span)>,
}
impl<'ast> Visit<'ast> for Calls {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*node.func {
            self.paths.push((
                path.path.to_token_stream().to_string().replace(' ', ""),
                node.span(),
            ));
        }
        syn::visit::visit_expr_call(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if let syn::Expr::Path(receiver) = &*node.receiver
            && receiver.path.is_ident("self")
        {
            self.methods.push((node.method.to_string(), node.span()));
        }
        syn::visit::visit_expr_method_call(self, node);
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

type CallGraph<'a> = BTreeMap<&'a str, Vec<(String, crate::model::Site)>>;

fn call_edges(
    function: &Function,
    inv: &Inventory,
    functions: &FunctionMap<'_>,
    imports: &ImportScopes,
) -> Vec<(String, crate::model::Site)> {
    let mut calls = Calls::default();
    calls.visit_block(&function.body);
    let module = inv
        .modules
        .iter()
        .filter(|candidate| prefix(&candidate.name, &function.name, "::"))
        .max_by_key(|candidate| candidate.name.len())
        .map_or("", |candidate| candidate.name.as_str());
    let owner = function
        .name
        .rsplit_once("::")
        .map_or("", |(owner, _)| owner);
    let mut edges = Vec::new();
    for (raw, span) in calls.paths {
        if let Some(destination) = resolved_call(module, &raw, functions, imports) {
            edges.push((destination, span_site(function, span)));
        }
    }
    for (method, span) in calls.methods {
        let destination = format!("{owner}::{method}");
        if functions.contains_key(destination.as_str()) {
            edges.push((destination, span_site(function, span)));
        }
    }
    edges.sort_by(|a, b| (&a.0, &a.1.path, a.1.line).cmp(&(&b.0, &b.1.path, b.1.line)));
    edges
}

fn history_graph<'a>(
    inv: &Inventory,
    functions: &FunctionMap<'a>,
    imports: &ImportScopes,
) -> CallGraph<'a> {
    functions
        .values()
        .map(|function| {
            (
                function.name.as_str(),
                call_edges(function, inv, functions, imports),
            )
        })
        .collect()
}

fn shortest_scanner_path(
    request: &str,
    scanners: &[String],
    graph: &CallGraph<'_>,
) -> Option<(Vec<String>, Vec<crate::model::Site>)> {
    let mut queue = VecDeque::from([(
        request.to_string(),
        vec![request.to_string()],
        Vec::<crate::model::Site>::new(),
    )]);
    let mut seen = BTreeSet::new();
    while let Some((current, path, sites)) = queue.pop_front() {
        if !seen.insert(current.clone()) {
            continue;
        }
        if path.len() > 1 && scanners.contains(&current) {
            return Some((path, sites));
        }
        for (next, site) in graph.get(current.as_str()).into_iter().flatten() {
            if seen.contains(next) {
                continue;
            }
            let mut next_path = path.clone();
            next_path.push(next.clone());
            let mut next_sites = sites.clone();
            next_sites.push(site.clone());
            queue.push_back((next.clone(), next_path, next_sites));
        }
    }
    None
}

fn history_and_call_paths(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    if config.history_path_policies.is_empty() && config.call_path_policies.is_empty() {
        return;
    }
    let imports = ImportScopes::new(inv);
    let functions = unique_functions(inv);
    let graph = history_graph(inv, &functions, &imports);
    emit_history_paths(&functions, &graph, config, context, out);
    emit_call_paths(&functions, &graph, config, context, out);
}

fn emit_history_paths(
    functions: &FunctionMap<'_>,
    graph: &CallGraph<'_>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for policy in &config.history_path_policies {
        for request in &policy.requests {
            let Some(function) = functions.get(request.as_str()) else {
                continue;
            };
            let Some((path, sites)) = shortest_scanner_path(request, &policy.scanners, graph)
            else {
                continue;
            };
            let Some(scanner) = path.last() else {
                continue;
            };
            let site = sites
                .first()
                .cloned()
                .unwrap_or_else(|| function.site.clone());
            emit(
                out,
                config,
                context,
                "request-history-scan-path",
                &site,
                format!(
                    "{} reaches configured full-history scanner {}. Measure decoded records as history grows; retain this path for bounded verification or startup replay when required.",
                    request, scanner
                ),
                json!({"policy":policy.name,"owner":request,"scanner":scanner,"call_path":path,"call_sites":sites.iter().map(|site| json!({"path":site.path,"line":site.line,"column":site.column})).collect::<Vec<_>>(),"policy_assumption":"scanner reads full history"}),
            );
        }
    }
}

fn emit_call_paths(
    functions: &FunctionMap<'_>,
    graph: &CallGraph<'_>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for policy in &config.call_path_policies {
        for source_fn in &policy.from {
            let Some(function) = functions.get(source_fn.as_str()) else {
                continue;
            };
            let Some((path, sites)) = shortest_scanner_path(source_fn, &policy.to, graph) else {
                continue;
            };
            let Some(target_fn) = path.last() else {
                continue;
            };
            let site = sites
                .first()
                .cloned()
                .unwrap_or_else(|| function.site.clone());
            let reason = policy
                .reason
                .as_deref()
                .unwrap_or("configured call-path policy");
            emit(
                out,
                config,
                context,
                "forbidden-call-path",
                &site,
                format!(
                    "{} reaches restricted target {} under policy {} ({}). Break the call chain via a boundary adapter or offload work; retain if this path is intentional.",
                    source_fn, target_fn, policy.name, reason
                ),
                json!({"policy":policy.name,"owner":source_fn,"target_function":target_fn,"call_path":path,"call_sites":sites.iter().map(|site| json!({"path":site.path,"line":site.line,"column":site.column})).collect::<Vec<_>>(),"reason":policy.reason}),
            );
        }
    }
}

fn forwarded_callee(f: &Function, statement: &syn::Stmt, inv: &Inventory) -> Option<String> {
    let syn::Stmt::Expr(expression, None) = statement else {
        return None;
    };
    match expression {
        syn::Expr::Call(call) => {
            let arguments: Vec<String> = call
                .args
                .iter()
                .map(|arg| arg.to_token_stream().to_string())
                .collect();
            (arguments == f.params)
                .then(|| resolved_callee(f, call, inv))
                .flatten()
        }
        syn::Expr::MethodCall(call) => {
            if call.turbofish.is_some()
                || !matches!(&*call.receiver, syn::Expr::Path(path) if path.path.is_ident("self"))
                || f.params.first().is_none_or(|name| name != "self")
            {
                return None;
            }
            let arguments: Vec<String> = call
                .args
                .iter()
                .map(|arg| arg.to_token_stream().to_string())
                .collect();
            if arguments != f.params[1..] {
                return None;
            }
            let owner = f.name.rsplit_once("::")?.0;
            let candidate = format!("{owner}::{}", call.method);
            (candidate != f.name
                && inv.functions.iter().any(|other| {
                    other.name == candidate
                        && other.is_public
                        && other.receiver_kind == f.receiver_kind
                }))
            .then_some(candidate)
        }
        _ => None,
    }
}

fn resolved_callee(f: &Function, call: &syn::ExprCall, inv: &Inventory) -> Option<String> {
    let syn::Expr::Path(path) = &*call.func else {
        return None;
    };
    if path
        .path
        .segments
        .last()
        .is_some_and(|seg| !matches!(seg.arguments, syn::PathArguments::None))
    {
        return None;
    }
    let written = path
        .path
        .segments
        .iter()
        .map(|part| part.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");
    let owner = f.name.rsplit_once("::")?.0;
    let candidate = if written.starts_with("crate::")
        || written.starts_with("self::")
        || written.starts_with("super::")
    {
        resolve_path(owner, &written)
    } else if written.contains("::") {
        written
    } else {
        format!("{owner}::{written}")
    };
    (candidate != f.name
        && inv
            .functions
            .iter()
            .any(|other| other.name == candidate && other.is_public))
    .then_some(candidate)
}

fn returns_string_result(output: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = output else {
        return false;
    };
    let syn::Type::Path(path) = &**ty else {
        return false;
    };
    let Some(result) = path.path.segments.last() else {
        return false;
    };
    if result.ident != "Result" {
        return false;
    }
    let syn::PathArguments::AngleBracketed(args) = &result.arguments else {
        return false;
    };
    let mut types = args.args.iter().filter_map(|arg| match arg {
        syn::GenericArgument::Type(ty) => Some(ty),
        _ => None,
    });
    let _ = types.next();
    matches!(types.next(), Some(syn::Type::Path(p)) if p.path.segments.last().is_some_and(|s| s.ident == "String"))
}

#[derive(Default)]
struct ErrorStringSites {
    sites: Vec<proc_macro2::Span>,
}
impl<'ast> Visit<'ast> for ErrorStringSites {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if matches!(&*node.func, syn::Expr::Path(p) if p.path.is_ident("Err"))
            && node.args.first().is_some_and(is_string_conversion)
        {
            self.sites.push(node.span());
        }
        syn::visit::visit_expr_call(self, node);
    }
    fn visit_expr_try(&mut self, node: &'ast syn::ExprTry) {
        if let syn::Expr::MethodCall(call) = &*node.expr
            && call.method == "map_err"
            && call.args.first().is_some_and(|arg| match arg {
                syn::Expr::Closure(closure) => is_to_string(&closure.body),
                _ => false,
            })
        {
            self.sites.push(call.span());
        }
        syn::visit::visit_expr_try(self, node);
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

fn is_to_string(expr: &syn::Expr) -> bool {
    matches!(expr, syn::Expr::MethodCall(call) if call.method == "to_string" && call.args.is_empty())
}

fn is_string_conversion(expr: &syn::Expr) -> bool {
    is_to_string(expr) || matches!(expr, syn::Expr::Macro(m) if m.mac.path.is_ident("format"))
}

struct CollectionScans<'a> {
    collection: &'a str,
    sites: Vec<proc_macro2::Span>,
}
impl<'ast> Visit<'ast> for CollectionScans<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        if matches!(&*node.expr, syn::Expr::Path(p) if p.path.is_ident(self.collection)) {
            self.sites.push(node.span());
        }
        syn::visit::visit_expr_for_loop(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if (node.method == "iter" || node.method == "into_iter")
            && matches!(&*node.receiver, syn::Expr::Path(p) if p.path.is_ident(self.collection))
        {
            self.sites.push(node.span());
        }
        syn::visit::visit_expr_method_call(self, node);
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

#[derive(Default)]
struct Depth {
    current: Vec<&'static str>,
    max: usize,
    best: Vec<&'static str>,
}
impl Depth {
    fn enter(&mut self, name: &'static str, block: &syn::Block) {
        self.current.push(name);
        if self.current.len() > self.max {
            self.max = self.current.len();
            self.best = self.current.clone();
        }
        syn::visit::visit_block(self, block);
        self.current.pop();
    }
}
impl<'ast> Visit<'ast> for Depth {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.enter("if", &node.then_branch);
        if let Some((_, other)) = &node.else_branch {
            self.visit_expr(other);
        }
    }
    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.enter("for", &node.body);
    }
    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.enter("while", &node.body);
    }
    fn visit_expr_loop(&mut self, node: &'ast syn::ExprLoop) {
        self.enter("loop", &node.body);
    }
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.current.push("match");
        if self.current.len() > self.max {
            self.max = self.current.len();
            self.best = self.current.clone();
        }
        for arm in &node.arms {
            self.visit_expr(&arm.body);
        }
        self.current.pop();
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

fn lifecycle(inv: &Inventory, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    for fact in inv.structs.iter().filter(|fact| fact.selected) {
        let Some(field) = &fact.status_field else {
            continue;
        };
        if fact.option_fields.len() < 2 {
            continue;
        }
        let mut comparisons = LifecycleComparisons {
            field,
            literals: BTreeMap::new(),
        };
        for f in &inv.functions {
            if !f.name.starts_with(&fact.module) {
                continue;
            }
            comparisons.visit_block(&f.body);
        }
        if comparisons.literals.len() >= 2 {
            emit(
                out,
                config,
                context,
                "stringly-lifecycle",
                &fact.site,
                format!(
                    "{} stores lifecycle state as text with optional fields. Investigate an enum carrying only valid data; retain this shape as a boundary DTO if decoding creates a validated type.",
                    fact.name
                ),
                json!({"owner":fact.name,"status_field":field,"option_fields":fact.option_fields,"literals":comparisons.literals}),
            );
        }
    }
}

struct LifecycleComparisons<'a> {
    field: &'a str,
    literals: BTreeMap<String, usize>,
}
impl<'ast> Visit<'ast> for LifecycleComparisons<'_> {
    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        if matches!(node.op, syn::BinOp::Eq(_) | syn::BinOp::Ne(_))
            && let Some((value, line)) = lifecycle_pair(&node.left, &node.right, self.field)
                .or_else(|| lifecycle_pair(&node.right, &node.left, self.field))
        {
            self.literals.insert(value, line);
        }
        syn::visit::visit_expr_binary(self, node);
    }
}

fn lifecycle_pair(
    field_expr: &syn::Expr,
    literal_expr: &syn::Expr,
    expected: &str,
) -> Option<(String, usize)> {
    let syn::Expr::Field(field) = field_expr else {
        return None;
    };
    let syn::Member::Named(name) = &field.member else {
        return None;
    };
    if name != expected {
        return None;
    }
    let syn::Expr::Lit(literal) = literal_expr else {
        return None;
    };
    let syn::Lit::Str(value) = &literal.lit else {
        return None;
    };
    Some((value.value(), literal.span().start().line))
}

/// Smaller functions belong to `micro-helper-duplication`.
const SIMILARITY_STATEMENTS: usize = 8;

type SimilarityCandidate<'a> = (&'a Function, Vec<String>);
type SimilarityMatch<'a> = (f64, &'a Function, &'a Function);

fn similarity_candidates(inv: &Inventory) -> Vec<SimilarityCandidate<'_>> {
    inv.functions
        .iter()
        .filter(|function| {
            function.selected
                && !function.is_test
                && nested_statements(function).len() >= SIMILARITY_STATEMENTS
        })
        .map(|function| (function, normalized(function)))
        .filter(|(_, tokens)| tokens.len() >= 30)
        .collect()
}

fn candidate_pairs(candidates: &[SimilarityCandidate<'_>]) -> BTreeSet<(usize, usize)> {
    let mut index: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for (position, (_, tokens)) in candidates.iter().enumerate() {
        for window in tokens.windows(5) {
            index
                .entry(window_key(window))
                .or_default()
                .insert(position);
        }
    }
    let mut pairs = BTreeSet::new();
    for posting in index.values() {
        for left in posting {
            for right in posting.range((left + 1)..) {
                pairs.insert((*left, *right));
            }
        }
    }
    pairs
}

fn scored_pairs<'a>(
    candidates: &[SimilarityCandidate<'a>],
    pairs: BTreeSet<(usize, usize)>,
    config: &Config,
) -> Vec<SimilarityMatch<'a>> {
    let mut matches = Vec::new();
    for (left, right) in pairs {
        let (a_function, a) = &candidates[left];
        let (b_function, b) = &candidates[right];
        if is_exempt_similarity_pair(&a_function.name, &b_function.name, config) {
            continue;
        }
        let ratio = a.len().min(b.len()) as f64 / a.len().max(b.len()) as f64;
        if ratio < 0.75 {
            continue;
        }
        let score = dice(a, b);
        if score >= 0.85 {
            matches.push((score, *a_function, *b_function));
        }
    }
    matches.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| (&a.1.name, &a.2.name).cmp(&(&b.1.name, &b.2.name)))
    });
    matches
}

fn emit_similarity_matches(
    matches: Vec<SimilarityMatch<'_>>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (score, left, right) in matches {
        let left_key = format!("{}:{}:{}", left.site.path, left.site.line, left.name);
        let right_key = format!("{}:{}:{}", right.site.path, right.site.line, right.name);
        if counts.get(&left_key).copied().unwrap_or(0) >= 3
            || counts.get(&right_key).copied().unwrap_or(0) >= 3
        {
            continue;
        }
        *counts.entry(left_key).or_default() += 1;
        *counts.entry(right_key).or_default() += 1;
        let site = if (&left.site.path, left.site.line) > (&right.site.path, right.site.line) {
            &left.site
        } else {
            &right.site
        };
        emit(
            out,
            config,
            context,
            "function-similarity",
            site,
            format!(
                "{} and {} have similar bodies ({score:.2}). Compare their contracts and callers before sharing a business rule; keep them separate for distinct boundaries or independent verification.",
                left.name, right.name
            ),
            json!({"left":{"name":left.name,"path":left.site.path,"start_line":left.site.line,"end_line":left.end_line},"right":{"name":right.name,"path":right.site.path,"start_line":right.site.line,"end_line":right.end_line},"score":score,"matching_statements":matching_statements(left,right),"differing_literals":differing_literals(left,right),"differing_calls":differing_calls(left,right)}),
        );
    }
}

fn similarity(inv: &Inventory, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    let candidates = similarity_candidates(inv);
    let pairs = candidate_pairs(&candidates);
    let matches = scored_pairs(&candidates, pairs, config);
    emit_similarity_matches(matches, config, context, out);
}

/// Finds the two longest statements, at any depth, that both functions contain. The second one
/// never overlaps the first.
fn matching_statements(left: &Function, right: &Function) -> Vec<Value> {
    let left = comparable_statements(left);
    let mut right = comparable_statements(right);
    let mut kept: Vec<(LineSpan, LineSpan)> = Vec::new();
    for (tokens, a) in left {
        let found = right.iter().position(|(other, b)| {
            *other == tokens && kept.iter().all(|(x, y)| !a.overlaps(x) && !b.overlaps(y))
        });
        if let Some(found) = found {
            kept.push((a, right.remove(found).1));
        }
        if kept.len() == 2 {
            break;
        }
    }
    kept.iter()
        .map(|(a, b)| json!({"left_start_line":a.start.line,"left_end_line":a.end.line,"right_start_line":b.start.line,"right_end_line":b.end.line}))
        .collect()
}

struct LineSpan {
    start: proc_macro2::LineColumn,
    end: proc_macro2::LineColumn,
}

impl LineSpan {
    fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

/// Lists a function's statements with their normalized tokens, longest first.
fn comparable_statements(function: &Function) -> Vec<(Vec<String>, LineSpan)> {
    let bindings = normalized_bindings(function);
    let mut statements: Vec<_> = nested_statements(function)
        .into_iter()
        .map(|statement| {
            let mut tokens = Vec::new();
            token_sequence(statement.to_token_stream(), &bindings, &mut tokens);
            let span = statement.span();
            let span = LineSpan {
                start: span.start(),
                end: span.end(),
            };
            (renumbered(&tokens), span)
        })
        .collect();
    statements.sort_by_key(|(tokens, _)| std::cmp::Reverse(tokens.len()));
    statements
}

fn differing_literals(left: &Function, right: &Function) -> Vec<String> {
    let mut a = BTreeSet::new();
    let mut b = BTreeSet::new();
    for statement in own_statements(left) {
        for token in statement.to_token_stream() {
            collect_literals(token, &mut a);
        }
    }
    for statement in own_statements(right) {
        for token in statement.to_token_stream() {
            collect_literals(token, &mut b);
        }
    }
    a.symmetric_difference(&b).cloned().collect()
}

fn differing_calls(left: &Function, right: &Function) -> Vec<String> {
    let mut a = CallPaths::default();
    let mut b = CallPaths::default();
    for statement in own_statements(left) {
        a.visit_stmt(statement);
    }
    for statement in own_statements(right) {
        b.visit_stmt(statement);
    }
    a.paths.symmetric_difference(&b.paths).cloned().collect()
}

#[derive(Default)]
struct CallPaths {
    paths: BTreeSet<String>,
}
impl<'ast> Visit<'ast> for CallPaths {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        self.paths.insert(node.func.to_token_stream().to_string());
        syn::visit::visit_expr_call(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        self.paths.insert(format!(".{}", node.method));
        syn::visit::visit_expr_method_call(self, node);
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

fn collect_literals(token: TokenTree, out: &mut BTreeSet<String>) {
    match token {
        TokenTree::Literal(lit) => {
            out.insert(lit.to_string());
        }
        TokenTree::Group(group) => {
            for nested in group.stream() {
                collect_literals(nested, out);
            }
        }
        _ => {}
    }
}

fn window_key(window: &[String]) -> String {
    renumbered(window).join("\u{1f}")
}

fn dice(a: &[String], b: &[String]) -> f64 {
    let mut first: BTreeMap<String, usize> = BTreeMap::new();
    let mut second: BTreeMap<String, usize> = BTreeMap::new();
    for window in a.windows(5) {
        *first.entry(window_key(window)).or_default() += 1;
    }
    for window in b.windows(5) {
        *second.entry(window_key(window)).or_default() += 1;
    }
    let overlap: usize = first
        .iter()
        .map(|(key, count)| count.min(second.get(key).unwrap_or(&0)))
        .sum();
    2.0 * overlap as f64 / (a.len() + b.len() - 8) as f64
}
