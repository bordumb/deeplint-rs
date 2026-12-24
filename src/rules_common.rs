use crate::config::Config;
use crate::model::{Context, Finding, Function, Severity, Site};
use crate::source::Inventory;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use syn::visit::Visit;

#[derive(Clone)]
pub(crate) struct Edge {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) is_reexport: bool,
    pub(crate) site: Site,
}

pub(crate) type FunctionMap<'a> = BTreeMap<&'a str, &'a Function>;

pub(crate) fn emit(
    out: &mut Vec<Finding>,
    config: &Config,
    context: &Context,
    rule: &'static str,
    site: &Site,
    message: String,
    evidence: Value,
) {
    emit_weighted(out, config, context, rule, site, message, 0, evidence);
}

/// Like `emit`. Among findings of one rule, a larger `weight` is listed first.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_weighted(
    out: &mut Vec<Finding>,
    config: &Config,
    context: &Context,
    rule: &'static str,
    site: &Site,
    message: String,
    weight: usize,
    mut evidence: Value,
) {
    let severity = config.severity(rule);
    if severity == Severity::Off || config.ignored(rule, &site.path) {
        return;
    }
    evidence["context"] = json!(context);
    out.push(Finding {
        schema_version: 1,
        record_type: "finding",
        rule,
        severity: severity.as_str(),
        path: site.path.clone(),
        line: site.line,
        column: site.column,
        message,
        evidence,
        weight,
    });
}

/// Examples and benchmarks repeat code on purpose, so each can be read alone. Cargo's folder
/// names count only outside `src`.
pub(crate) fn is_example(path: &str) -> bool {
    path.split('/')
        .take_while(|part| *part != "src")
        .any(|part| matches!(part, "examples" | "benches"))
}

pub(crate) fn prefix(prefix: &str, name: &str, separator: &str) -> bool {
    name == prefix
        || name
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(separator))
}

pub(crate) fn resolve_path(from: &str, raw: &str) -> String {
    let mut parts: Vec<&str> = from.split("::").collect();
    let mut path = raw;
    if let Some(rest) = path.strip_prefix("crate::") {
        return format!("{}::{rest}", parts[0]);
    }
    if let Some(rest) = path.strip_prefix("self::") {
        return format!("{from}::{rest}");
    }
    while let Some(rest) = path.strip_prefix("super::") {
        parts.pop();
        path = rest;
    }
    if path != raw {
        return format!("{}::{path}", parts.join("::"));
    }
    path.to_string()
}

pub(crate) fn module_display(identity: &str) -> &str {
    identity
        .split_once('|')
        .map_or(identity, |(_, module)| module)
}

pub(crate) fn module_target(identity: &str) -> &str {
    identity.split_once('|').map_or("", |(target, _)| target)
}

pub(crate) fn span_site(function: &Function, span: proc_macro2::Span) -> Site {
    Site {
        path: function.site.path.clone(),
        line: span.start().line,
        column: span.start().column + 1,
    }
}

pub(crate) fn unique_functions(inv: &Inventory) -> FunctionMap<'_> {
    let mut occurrences = BTreeMap::new();
    for function in inv.functions.iter().filter(|function| function.selected) {
        *occurrences.entry(function.name.as_str()).or_insert(0usize) += 1;
    }
    inv.functions
        .iter()
        .filter(|function| function.selected && occurrences.get(function.name.as_str()) == Some(&1))
        .map(|function| (function.name.as_str(), function))
        .collect()
}

#[derive(Default)]
pub(crate) struct ImportScopes {
    named: BTreeMap<(String, String), BTreeSet<String>>,
    globs: BTreeMap<String, BTreeSet<String>>,
    modules: BTreeSet<String>,
}

impl ImportScopes {
    pub(crate) fn new(inv: &Inventory) -> Self {
        let mut scopes = Self {
            modules: inv
                .modules
                .iter()
                .map(|module| module.name.clone())
                .collect(),
            ..Self::default()
        };
        for import in inv.imports.iter().filter(|item| item.module_level) {
            if let Some(namespace) = import.raw.strip_suffix("::*") {
                let destination = scopes.absolute(&import.from, namespace);
                scopes
                    .globs
                    .entry(import.from.clone())
                    .or_default()
                    .insert(destination);
            } else if let Some(alias) = &import.alias {
                let destination = scopes.absolute(&import.from, &import.raw);
                scopes
                    .named
                    .entry((import.from.clone(), alias.clone()))
                    .or_default()
                    .insert(destination);
            }
        }
        scopes
    }

    /// A path as written in `module`. It may start with another workspace
    /// crate, unless the module has a child of that name.
    fn absolute(&self, module: &str, raw: &str) -> String {
        let head = raw.split("::").next().unwrap_or(raw);
        if self.modules.contains(head) && !self.modules.contains(&format!("{module}::{head}")) {
            return raw.to_string();
        }
        absolute_import(module, raw)
    }

    pub(crate) fn has_glob(&self, module: &str) -> bool {
        self.globs.contains_key(module)
    }

    pub(crate) fn resolve_glob_symbol(
        &self,
        module: &str,
        raw: &str,
        symbols: &BTreeSet<(String, String)>,
        target: &str,
    ) -> Option<String> {
        let head = raw.split("::").next()?;
        let mut seen = BTreeSet::new();
        let mut matches = BTreeSet::new();
        self.walk_glob_symbol(
            &format!("{module}::{head}"),
            symbols,
            target,
            &mut seen,
            &mut matches,
        );
        (matches.len() == 1)
            .then(|| matches.into_iter().next())
            .flatten()
    }

    fn walk_glob_symbol(
        &self,
        path: &str,
        symbols: &BTreeSet<(String, String)>,
        target: &str,
        seen: &mut BTreeSet<String>,
        matches: &mut BTreeSet<String>,
    ) {
        if seen.len() >= 128 || path.len() > 512 || !seen.insert(path.to_string()) {
            return;
        }
        if symbols.contains(&(target.to_string(), path.to_string())) {
            matches.insert(path.to_string());
            return;
        }
        let Some((namespace, name)) = path.rsplit_once("::") else {
            return;
        };
        if let Some(dests) = self.named.get(&(namespace.to_string(), name.to_string())) {
            for dest in dests {
                self.walk_glob_symbol(dest, symbols, target, seen, matches);
            }
        }
        if let Some(globs) = self.globs.get(namespace) {
            for dest in globs {
                self.walk_glob_symbol(&format!("{dest}::{name}"), symbols, target, seen, matches);
            }
        }
    }

    pub(crate) fn resolve_via_globs(&self, module: &str, raw: &str) -> Option<String> {
        let (head, tail) = raw.split_once("::").map_or((raw, ""), |(h, t)| (h, t));
        let mut seen = BTreeSet::new();
        let mut matches = BTreeSet::new();
        self.walk_named_through_globs(module, head, &mut seen, &mut matches);
        if matches.len() != 1 {
            return None;
        }
        let dest = matches.into_iter().next()?;
        Some(if tail.is_empty() {
            dest
        } else {
            format!("{dest}::{tail}")
        })
    }

    fn walk_named_through_globs(
        &self,
        namespace: &str,
        name: &str,
        seen: &mut BTreeSet<String>,
        matches: &mut BTreeSet<String>,
    ) {
        if seen.len() >= 64 || !seen.insert(namespace.to_string()) {
            return;
        }
        if let Some(dests) = self.named.get(&(namespace.to_string(), name.to_string())) {
            matches.extend(dests.iter().cloned());
        }
        if let Some(globs) = self.globs.get(namespace) {
            for dest in globs {
                self.walk_named_through_globs(dest, name, seen, matches);
            }
        }
    }
}

pub(crate) fn absolute_import(from: &str, raw: &str) -> String {
    let parts: Vec<&str> = from.split("::").collect();
    if raw == "crate" {
        parts[0].to_string()
    } else if raw == "self" {
        from.to_string()
    } else if raw == "super" {
        parts[..parts.len().saturating_sub(1)].join("::")
    } else if let Some(rest) = raw.strip_prefix("crate::") {
        format!("{}::{rest}", parts[0])
    } else if let Some(rest) = raw.strip_prefix("self::") {
        format!("{from}::{rest}")
    } else if raw.starts_with("std::") || raw.starts_with("core::") || raw.starts_with("alloc::") {
        raw.to_string()
    } else {
        let mut level = parts.len();
        let mut rest = raw;
        while let Some(next) = rest.strip_prefix("super::") {
            level = level.saturating_sub(1);
            rest = next;
        }
        format!("{}::{rest}", parts[..level].join("::"))
    }
}

pub(crate) fn resolved_call(
    module: &str,
    raw: &str,
    functions: &BTreeMap<&str, &Function>,
    imports: &ImportScopes,
) -> Option<String> {
    let path = imports.absolute(module, raw);
    let mut seen = BTreeSet::new();
    let mut matches = BTreeSet::new();
    resolve_imported_path(&path, functions, imports, &mut seen, &mut matches);
    (matches.len() == 1)
        .then(|| matches.into_iter().next())
        .flatten()
}

fn resolve_imported_path(
    path: &str,
    functions: &BTreeMap<&str, &Function>,
    imports: &ImportScopes,
    seen: &mut BTreeSet<String>,
    matches: &mut BTreeSet<String>,
) {
    if seen.len() >= 256 || path.len() > 1024 || !seen.insert(path.to_string()) {
        return;
    }
    if functions.contains_key(path) {
        matches.insert(path.to_string());
    }
    let mut prefix_path = path;
    loop {
        let suffix = &path[prefix_path.len()..];
        let direct_child = suffix
            .strip_prefix("::")
            .and_then(|rest| rest.split("::").next())
            .is_some_and(|child| imports.modules.contains(&format!("{prefix_path}::{child}")));
        if !direct_child && let Some(globs) = imports.globs.get(prefix_path) {
            for destination in globs {
                resolve_imported_path(
                    &format!("{destination}{suffix}"),
                    functions,
                    imports,
                    seen,
                    matches,
                );
            }
        }
        let Some((namespace, name)) = prefix_path.rsplit_once("::") else {
            break;
        };
        if let Some(destinations) = imports
            .named
            .get(&(namespace.to_string(), name.to_string()))
        {
            for destination in destinations {
                resolve_imported_path(
                    &format!("{destination}{suffix}"),
                    functions,
                    imports,
                    seen,
                    matches,
                );
            }
        }
        prefix_path = namespace;
    }
}

pub(crate) type ModuleAliasMap = BTreeMap<(String, String, String), BTreeSet<String>>;

pub(crate) fn build_module_aliases(inv: &Inventory) -> ModuleAliasMap {
    let mut map: ModuleAliasMap = BTreeMap::new();
    for import in &inv.imports {
        if let Some(alias) = &import.alias {
            let dest = if import.raw.starts_with("crate::")
                || import.raw.starts_with("self::")
                || import.raw.starts_with("super::")
            {
                resolve_path(&import.from, &import.raw)
            } else {
                import.raw.clone()
            };
            map.entry((import.target.clone(), import.from.clone(), alias.clone()))
                .or_default()
                .insert(dest);
        }
    }
    map
}

pub(crate) fn resolve_type_or_call(
    target: &str,
    module: &str,
    raw: &str,
    aliases: &ModuleAliasMap,
) -> String {
    if raw.starts_with("crate::") || raw.starts_with("self::") || raw.starts_with("super::") {
        return resolve_path(module, raw);
    }
    if let Some((head, tail)) = raw.split_once("::") {
        if let Some(dests) =
            aliases.get(&(target.to_string(), module.to_string(), head.to_string()))
            && dests.len() == 1
            && let Some(dest) = dests.iter().next()
        {
            return format!("{dest}::{tail}");
        }
    } else if let Some(dests) =
        aliases.get(&(target.to_string(), module.to_string(), raw.to_string()))
        && dests.len() == 1
        && let Some(dest) = dests.iter().next()
    {
        return dest.clone();
    }
    raw.to_string()
}

pub(crate) fn is_exempt_similarity_pair(left: &str, right: &str, config: &Config) -> bool {
    config
        .review
        .independent_similarity_pairs
        .iter()
        .any(|pair| (pair[0] == left && pair[1] == right) || (pair[1] == left && pair[0] == right))
}

pub(crate) fn normalized(f: &Function) -> Vec<String> {
    let bindings = normalized_bindings(f);
    let mut out = vec!["openBrace".to_string()];
    for statement in own_statements(f) {
        token_sequence(statement.to_token_stream(), &bindings, &mut out);
    }
    out.push("close".to_string());
    out
}

pub(crate) fn own_statements(f: &Function) -> Vec<&syn::Stmt> {
    f.body
        .stmts
        .iter()
        .filter(|statement| {
            if matches!(statement, syn::Stmt::Item(syn::Item::Fn(_))) {
                return false;
            }
            let mut closures = ClosurePresence(false);
            closures.visit_stmt(statement);
            !closures.0
        })
        .collect()
}

/// The statements that count towards a function's size, at every depth of its blocks. A function
/// whose work sits in one loop is as large as one that lists the same steps at the top.
pub(crate) fn nested_statements(f: &Function) -> Vec<&syn::Stmt> {
    let mut nested = NestedStatements(Vec::new());
    for statement in own_statements(f) {
        nested.visit_stmt(statement);
    }
    nested.0
}

struct NestedStatements<'a>(Vec<&'a syn::Stmt>);
impl<'ast> Visit<'ast> for NestedStatements<'ast> {
    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        if !matches!(node, syn::Stmt::Item(syn::Item::Fn(_))) {
            self.0.push(node);
            syn::visit::visit_stmt(self, node);
        }
    }
    fn visit_item(&mut self, _: &'ast syn::Item) {}
}

struct ClosurePresence(bool);
impl<'ast> Visit<'ast> for ClosurePresence {
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {
        self.0 = true;
    }
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
}

/// Names parameters and locals by position. The `$` keeps them apart from names in the source.
pub(crate) fn normalized_bindings(f: &Function) -> BTreeMap<String, String> {
    let mut bindings: BTreeMap<String, String> = f
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), format!("$param{i}")))
        .collect();
    let mut locals = LocalBindings::default();
    locals.visit_block(&f.body);
    for (position, name) in locals.names.iter().enumerate() {
        bindings
            .entry(name.clone())
            .or_insert_with(|| format!("$local{position}"));
    }
    bindings
}

#[derive(Default)]
struct LocalBindings {
    names: Vec<String>,
}
impl<'ast> Visit<'ast> for LocalBindings {
    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        self.names.push(node.ident.to_string());
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
}

/// Numbers parameters and locals by their first use in this stretch, so that an extra variable
/// elsewhere in the function does not change it.
pub(crate) fn renumbered(tokens: &[String]) -> Vec<String> {
    let mut seen: Vec<&String> = Vec::new();
    let mut out = Vec::with_capacity(tokens.len());
    for token in tokens {
        if !token.starts_with("$param") && !token.starts_with("$local") {
            out.push(token.clone());
            continue;
        }
        let known = seen.iter().position(|name| *name == token);
        let number = known.unwrap_or_else(|| {
            seen.push(token);
            seen.len() - 1
        });
        out.push(format!("${number}"));
    }
    out
}

pub(crate) fn token_sequence(
    stream: TokenStream,
    bindings: &BTreeMap<String, String>,
    out: &mut Vec<String>,
) {
    for token in stream {
        match token {
            TokenTree::Ident(i) => out.push(
                bindings
                    .get(&i.to_string())
                    .cloned()
                    .unwrap_or_else(|| i.to_string()),
            ),
            TokenTree::Group(g) => {
                out.push(format!("open{:?}", g.delimiter()));
                token_sequence(g.stream(), bindings, out);
                out.push("close".into());
            }
            _ => out.push(token.to_string()),
        }
    }
}
