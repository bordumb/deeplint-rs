use crate::config::Config;
use crate::model::{Context, Finding, Function, Severity, Site};
use crate::source::Inventory;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(crate) struct Edge {
    pub(crate) from: String,
    pub(crate) to: String,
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
    });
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
                scopes
                    .globs
                    .entry(import.from.clone())
                    .or_default()
                    .insert(absolute_import(&import.from, namespace));
            } else if let Some(alias) = &import.alias {
                scopes
                    .named
                    .entry((import.from.clone(), alias.clone()))
                    .or_default()
                    .insert(absolute_import(&import.from, &import.raw));
            }
        }
        scopes
    }
}

fn absolute_import(from: &str, raw: &str) -> String {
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
    let parts: Vec<&str> = module.split("::").collect();
    let path = if let Some(rest) = raw.strip_prefix("crate::") {
        format!("{}::{rest}", parts.first()?)
    } else if raw.starts_with("self::") || raw.starts_with("super::") {
        absolute_import(module, raw)
    } else if raw.starts_with(&format!("{}::", parts.first()?)) {
        raw.to_string()
    } else {
        format!("{module}::{raw}")
    };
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
