//! Resolves calls from tests to assertion helpers in other test-only modules of one target.

use crate::model::WeakTestFact;
use crate::source_facts::{self as facts, FactContext};
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use syn::visit::Visit;

/// Bounds import resolution so that self-referential aliases cannot grow without limit.
const MAX_RESOLUTION_STEPS: usize = 256;

#[derive(Default)]
pub(crate) struct TestHelperIndex {
    modules: BTreeMap<String, ModuleImports>,
    /// Paths of modules and free helper functions.
    defined: BTreeSet<String>,
    helpers: Vec<Helper>,
    /// Names of asserting macros, with a trailing `!`. Macro names have no module path here.
    asserting_macros: BTreeSet<String>,
    pending: Vec<(WeakTestFact, CallRefs)>,
}

#[derive(Default)]
struct ModuleImports {
    aliases: BTreeMap<String, Vec<String>>,
    globs: Vec<String>,
}

struct Helper {
    /// Module or type path that contains the function.
    container: String,
    name: String,
    is_associated: bool,
    asserts: bool,
    calls: CallRefs,
    returns: BTreeSet<String>,
}

/// Resolved facts about the recorded helpers.
#[derive(Default)]
struct Signatures {
    /// Full paths of each helper, in the order of `TestHelperIndex::helpers`.
    names: Vec<Vec<String>>,
    types: BTreeSet<String>,
    returns: BTreeMap<String, BTreeSet<String>>,
}

/// Absolute but unresolved paths named in a body, and the methods and macros it calls.
#[derive(Default)]
pub(crate) struct CallRefs {
    paths: BTreeSet<String>,
    macros: BTreeSet<String>,
    methods: BTreeSet<String>,
}

impl TestHelperIndex {
    pub(crate) fn record_imports(&mut self, ctx: &FactContext<'_>, items: &[syn::Item]) {
        self.defined.insert(ctx.module.to_string());
        let entry = self.modules.entry(ctx.module.to_string()).or_default();
        for item in items {
            if let syn::Item::Use(import) = item
                && facts::cfg_active(&import.attrs, ctx.features, ctx.target_triple, ctx.is_test)
                    != Ok(false)
            {
                entry.add(ctx.module, &import.tree);
            }
        }
    }

    pub(crate) fn record_function(
        &mut self,
        ctx: &FactContext<'_>,
        func: &syn::ItemFn,
        asserts: bool,
    ) {
        self.defined
            .insert(format!("{}::{}", ctx.module, func.sig.ident));
        self.helpers.push(Helper {
            container: ctx.module.to_string(),
            name: func.sig.ident.to_string(),
            is_associated: false,
            asserts,
            calls: call_refs(ctx.module, None, &func.block),
            returns: return_paths(ctx.module, None, &func.sig.output),
        });
    }

    pub(crate) fn record_method(
        &mut self,
        ctx: &FactContext<'_>,
        self_ty: &syn::Type,
        method: &syn::ImplItemFn,
        asserts: bool,
    ) {
        let syn::Type::Path(ty) = self_ty else {
            return;
        };
        let Some(container) = absolute_path(ctx.module, None, &ty.path) else {
            return;
        };
        self.helpers.push(Helper {
            name: method.sig.ident.to_string(),
            is_associated: true,
            asserts,
            calls: call_refs(ctx.module, Some(&container), &method.block),
            returns: return_paths(ctx.module, Some(&container), &method.sig.output),
            container,
        });
    }

    pub(crate) fn record_asserting_macro(&mut self, name: String) {
        self.asserting_macros.insert(name);
    }

    /// Holds a `no-assertion` fact until every module of the target has been read.
    pub(crate) fn defer(&mut self, fact: WeakTestFact, calls: CallRefs) {
        self.pending.push((fact, calls));
    }

    /// Returns the deferred facts whose tests reach no asserting helper.
    pub(crate) fn unresolved(self) -> Vec<WeakTestFact> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let signatures = self.signatures();
        let asserting = self.asserting_functions(&signatures);
        let hollow: Vec<bool> = self
            .pending
            .iter()
            .map(|(_, calls)| {
                self.call_targets(calls, &signatures)
                    .is_disjoint(&asserting)
            })
            .collect();
        self.pending
            .into_iter()
            .zip(hollow)
            .filter_map(|((fact, _), hollow)| hollow.then_some(fact))
            .collect()
    }

    fn signatures(&self) -> Signatures {
        let mut signatures = Signatures::default();
        for helper in &self.helpers {
            let containers = if helper.is_associated {
                self.resolve(&helper.container)
            } else {
                BTreeSet::from([helper.container.clone()])
            };
            let names: Vec<String> = containers
                .iter()
                .map(|container| format!("{container}::{}", helper.name))
                .collect();
            for name in &names {
                signatures
                    .returns
                    .entry(name.clone())
                    .or_default()
                    .extend(helper.returns.iter().flat_map(|path| self.resolve(path)));
            }
            signatures.names.push(names);
            if helper.is_associated {
                signatures.types.extend(containers);
            }
        }
        signatures
    }

    /// Collects helpers that assert directly or through other helpers.
    fn asserting_functions(&self, signatures: &Signatures) -> BTreeSet<String> {
        let mut asserting = self.asserting_macros.clone();
        let mut undecided = Vec::new();
        for (helper, names) in self.helpers.iter().zip(&signatures.names) {
            if helper.asserts {
                asserting.extend(names.iter().cloned());
            } else {
                undecided.push((names, self.call_targets(&helper.calls, signatures)));
            }
        }
        loop {
            let before = undecided.len();
            undecided.retain(|(names, targets)| {
                let hollow = targets.is_disjoint(&asserting);
                if !hollow {
                    asserting.extend(names.iter().cloned());
                }
                hollow
            });
            if undecided.len() == before {
                return asserting;
            }
        }
    }

    /// Lists functions a body may call. A method counts only when the body names, or obtains
    /// from a helper, a type that could own it, so a shared method name alone proves nothing.
    fn call_targets(&self, calls: &CallRefs, signatures: &Signatures) -> BTreeSet<String> {
        let mut targets: BTreeSet<String> =
            calls.paths.iter().flat_map(|p| self.resolve(p)).collect();
        let mut owners = BTreeSet::new();
        for path in &targets {
            owners.extend(signatures.returns.get(path).into_iter().flatten().cloned());
            owners.insert(path.clone());
            if let Some((parent, _)) = path.rsplit_once("::") {
                owners.insert(parent.to_string());
            }
        }
        for owner in owners
            .iter()
            .filter(|owner| signatures.types.contains(*owner))
        {
            targets.extend(calls.methods.iter().map(|m| format!("{owner}::{m}")));
        }
        targets.extend(calls.macros.iter().cloned());
        targets
    }

    /// Follows aliases, re-exports and globs. The result includes every candidate path. A module
    /// or helper function defined at a path shadows whatever a glob would import there.
    fn resolve(&self, path: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![path.to_string()];
        while let Some(path) = queue.pop() {
            if seen.len() >= MAX_RESOLUTION_STEPS || seen.contains(&path) {
                continue;
            }
            for (split, _) in path.match_indices("::") {
                let Some(imports) = self.modules.get(&path[..split]) else {
                    continue;
                };
                let rest = &path[split + 2..];
                let (name, tail) = match rest.find("::") {
                    Some(end) => rest.split_at(end),
                    None => (rest, ""),
                };
                if self.defined.contains(&path[..split + 2 + name.len()]) {
                    continue;
                }
                for target in imports.aliases.get(name).into_iter().flatten() {
                    queue.push(format!("{target}{tail}"));
                }
                queue.extend(imports.globs.iter().map(|glob| format!("{glob}::{rest}")));
            }
            seen.insert(path);
        }
        seen
    }
}

impl ModuleImports {
    fn add(&mut self, module: &str, tree: &syn::UseTree) {
        let mut paths = Vec::new();
        facts::use_paths(tree, String::new(), &mut paths);
        for (raw, alias) in paths {
            match (raw.strip_suffix("::*"), alias) {
                (Some(glob), _) => self.globs.extend(absolute(module, glob)),
                (None, Some(alias)) => {
                    let target = absolute(module, &raw);
                    self.aliases.entry(alias).or_default().extend(target);
                }
                (None, None) => {}
            }
        }
    }
}

pub(crate) fn call_refs(module: &str, self_ty: Option<&str>, block: &syn::Block) -> CallRefs {
    let mut local_imports = LocalImports {
        module,
        imports: ModuleImports::default(),
    };
    let nested = used_nested_fns(block);
    local_imports.visit_block(block);
    for func in &nested {
        local_imports.visit_block(&func.block);
    }
    let mut collector = CallCollector {
        module,
        self_ty,
        local: local_imports.imports,
        refs: CallRefs::default(),
    };
    collector.refs.paths.extend(self_ty.map(str::to_string));
    collector.visit_block(block);
    for func in &nested {
        collector.visit_block(&func.block);
    }
    collector.refs
}

fn return_paths(module: &str, self_ty: Option<&str>, output: &syn::ReturnType) -> BTreeSet<String> {
    let mut collector = CallCollector {
        module,
        self_ty,
        local: ModuleImports::default(),
        refs: CallRefs::default(),
    };
    collector.visit_return_type(output);
    collector.refs.paths
}

struct LocalImports<'a> {
    module: &'a str,
    imports: ModuleImports,
}

impl<'ast> Visit<'ast> for LocalImports<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        self.imports.add(self.module, &node.tree);
    }
}

struct CallCollector<'a> {
    module: &'a str,
    self_ty: Option<&'a str>,
    local: ModuleImports,
    refs: CallRefs,
}

impl<'ast> Visit<'ast> for CallCollector<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_path(&mut self, node: &'ast syn::Path) {
        if node.leading_colon.is_none() {
            let raw = path_text(node);
            let (first, tail) = match raw.find("::") {
                Some(end) => raw.split_at(end),
                None => (raw.as_str(), ""),
            };
            for target in self.local.aliases.get(first).into_iter().flatten() {
                self.refs.paths.insert(format!("{target}{tail}"));
            }
            for glob in &self.local.globs {
                self.refs.paths.insert(format!("{glob}::{raw}"));
            }
        }
        self.refs
            .paths
            .extend(absolute_path(self.module, self.self_ty, node));
        syn::visit::visit_path(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        self.refs.methods.insert(node.method.to_string());
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(name) = node.path.segments.last() {
            self.refs.macros.insert(format!("{}!", name.ident));
        }
        for expr in facts::macro_exprs(node).into_iter().flatten() {
            Visit::visit_expr(self, &expr);
        }
    }
}

fn path_text(path: &syn::Path) -> String {
    let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    segments.join("::")
}

fn absolute_path(module: &str, self_ty: Option<&str>, path: &syn::Path) -> Option<String> {
    if path.leading_colon.is_some() {
        return None;
    }
    let raw = path_text(path);
    match (raw.strip_prefix("Self"), self_ty) {
        (Some(tail), Some(ty)) if tail.is_empty() || tail.starts_with("::") => {
            Some(format!("{ty}{tail}"))
        }
        _ => absolute(module, &raw),
    }
}

/// Anchors a source path at its module. `None` means that `super` leaves the crate.
fn absolute(module: &str, raw: &str) -> Option<String> {
    let mut base: Vec<&str> = module.split("::").collect();
    let mut segments = raw.split("::").peekable();
    if segments.next_if_eq(&"crate").is_some() {
        base.truncate(1);
    } else {
        let _ = segments.next_if_eq(&"self");
        while segments.next_if_eq(&"super").is_some() {
            base.pop();
        }
    }
    if base.is_empty() {
        return None;
    }
    base.extend(segments);
    Some(base.join("::"))
}

/// Finds functions declared inside a body that the body names, directly or through one another.
pub(crate) fn used_nested_fns(block: &syn::Block) -> Vec<&syn::ItemFn> {
    let mut waiting = Vec::new();
    let mut names = BTreeMap::new();
    split_nested_fns(block, &mut waiting, &mut names);
    let mut used = Vec::new();
    while let Some(at) = waiting
        .iter()
        .position(|func| names.contains_key(&func.sig.ident.to_string()))
    {
        let func = waiting.remove(at);
        split_nested_fns(&func.block, &mut waiting, &mut names);
        used.push(func);
    }
    used
}

fn split_nested_fns<'a>(
    block: &'a syn::Block,
    nested: &mut Vec<&'a syn::ItemFn>,
    names: &mut BTreeMap<String, usize>,
) {
    for stmt in &block.stmts {
        match stmt {
            syn::Stmt::Item(syn::Item::Fn(func)) => nested.push(func),
            _ => count_stream_idents(stmt.to_token_stream(), names),
        }
    }
}

pub(crate) fn count_stream_idents(stream: TokenStream, counts: &mut BTreeMap<String, usize>) {
    for token in stream {
        match token {
            TokenTree::Ident(ident) => {
                *counts.entry(ident.to_string()).or_default() += 1;
            }
            TokenTree::Group(group) => count_stream_idents(group.stream(), counts),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}
