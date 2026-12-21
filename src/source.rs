use crate::model::{
    AllowAttrFact, AmbientStaticFact, Diagnostic, ExclusiveFeatureGuard, FeatureCfgFact, Function,
    Import, Module, PublicItemFact, Site, StructFact, TestHazardFact, TraitFact, UnsafeFact,
    ValidatorFact,
};
use crate::source_facts as facts;
use proc_macro2::Span;
use quote::ToTokens;
use rayon::prelude::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::visit::Visit;

#[derive(Default)]
pub struct Inventory {
    pub modules: Vec<Module>,
    pub symbols: BTreeSet<(String, String)>,
    pub imports: Vec<Import>,
    pub functions: Vec<Function>,
    pub structs: Vec<StructFact>,
    pub validators: Vec<ValidatorFact>,
    pub public_items: Vec<PublicItemFact>,
    pub traits: Vec<TraitFact>,
    pub unsafe_sites: Vec<UnsafeFact>,
    pub allow_attrs: Vec<AllowAttrFact>,
    pub feature_cfgs: Vec<FeatureCfgFact>,
    pub exclusive_feature_guards: Vec<ExclusiveFeatureGuard>,
    pub ambient_statics: Vec<AmbientStaticFact>,
    pub test_hazards: Vec<TestHazardFact>,
    pub diagnostics: Vec<Diagnostic>,
    pub packages: Vec<Package>,
    pub package_names: BTreeMap<String, String>,
    pub resolved_deps: BTreeMap<String, Vec<(String, Vec<String>)>>,
    pub workspace_dependencies: BTreeSet<String>,
    pub target_kinds: BTreeSet<String>,
}

#[derive(Clone)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub manifest_path: String,
    pub dependencies: Vec<Dependency>,
    pub declared_features: BTreeSet<String>,
    pub workspace_inherited_deps: BTreeSet<String>,
    pub selected: bool,
}

#[derive(Clone)]
pub struct Dependency {
    pub name: String,
    pub rename: Option<String>,
    pub kind: String,
    pub req: String,
    pub uses_default_features: bool,
    pub optional: bool,
    pub target: Option<String>,
    pub site: Option<Site>,
}

struct ScanTarget {
    path: PathBuf,
    package_name: String,
    name: String,
    key: String,
    is_library: bool,
    is_test: bool,
    selected: bool,
    features: Vec<String>,
}

pub fn cargo_inventory(
    manifest: &Path,
    features: &[String],
    default_features: bool,
    target: Option<&str>,
) -> Result<(PathBuf, Value), Diagnostic> {
    let mut command = std::process::Command::new("cargo");
    command.args(["metadata", "--format-version", "1", "--manifest-path"]);
    command.arg(manifest);
    if !default_features {
        command.arg("--no-default-features");
    }
    if !features.is_empty() {
        command.arg("--features").arg(features.join(","));
    }
    if let Some(target) = target {
        command.arg("--filter-platform").arg(target);
    }
    let result = command
        .output()
        .map_err(|e| Diagnostic::new("cargo-metadata", e.to_string(), None))?;
    if !result.status.success() {
        return Err(Diagnostic::new(
            "cargo-metadata",
            String::from_utf8_lossy(&result.stderr).trim().to_string(),
            None,
        ));
    }
    let data: Value = serde_json::from_slice(&result.stdout)
        .map_err(|e| Diagnostic::new("cargo-metadata", e.to_string(), None))?;
    let root = data
        .get("workspace_root")
        .and_then(Value::as_str)
        .ok_or_else(|| Diagnostic::new("cargo-metadata", "missing workspace_root", None))?;
    Ok((PathBuf::from(root), data))
}

pub fn scan(
    root: &Path,
    metadata: &Value,
    selections: &[PathBuf],
    features: &[String],
    jobs: usize,
    target_triple: &str,
) -> Inventory {
    let mut inventory = Inventory {
        workspace_dependencies: facts::workspace_root_dependencies(root),
        ..Inventory::default()
    };
    collect_resolved_graph(metadata, &mut inventory);
    let members = workspace_member_ids(metadata);
    let discovery = Discovery {
        root,
        metadata,
        selections,
        features,
    };
    let mut visited = BTreeSet::new();
    let mut targets = Vec::new();
    for package in metadata
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(id) = package.get("id").and_then(Value::as_str)
            && members.contains(id)
        {
            register_package(
                &discovery,
                package,
                id,
                &mut inventory,
                &mut targets,
                &mut visited,
            );
        }
    }
    let reads = read_target_roots(&targets, jobs, &mut inventory.diagnostics);
    for (target, content) in targets.iter().zip(reads) {
        collect_target(
            root,
            selections,
            target,
            target_triple,
            content,
            &mut inventory,
        );
    }
    inventory
}

fn workspace_member_ids(metadata: &Value) -> BTreeSet<&str> {
    metadata
        .get("workspace_members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

struct Discovery<'a> {
    root: &'a Path,
    metadata: &'a Value,
    selections: &'a [PathBuf],
    features: &'a [String],
}

fn register_package(
    discovery: &Discovery<'_>,
    package: &Value,
    id: &str,
    inventory: &mut Inventory,
    targets: &mut Vec<ScanTarget>,
    visited: &mut BTreeSet<String>,
) {
    let Some(name) = package.get("name").and_then(Value::as_str) else {
        return;
    };
    let Some(manifest) = package.get("manifest_path").and_then(Value::as_str) else {
        return;
    };
    let manifest_path = Path::new(manifest);
    let content = read_manifest(discovery.root, manifest_path, &mut inventory.diagnostics);
    let resolved = resolved_features(discovery.metadata, id);
    let active = if resolved.is_empty() {
        discovery.features
    } else {
        &resolved
    };
    let dependencies = dependency_facts(discovery.root, manifest_path, package, content.as_deref());
    let declared_features = declared_features(package, &dependencies);
    let workspace_inherited_deps = facts::workspace_inherited_deps(content.as_deref());
    let rel_manifest = manifest_path
        .strip_prefix(discovery.root)
        .unwrap_or(manifest_path)
        .to_string_lossy()
        .replace('\\', "/");
    inventory.packages.push(Package {
        id: id.to_string(),
        name: name.to_string(),
        manifest_path: rel_manifest,
        dependencies,
        declared_features,
        workspace_inherited_deps,
        selected: discovery.selections.is_empty()
            || discovery.selections.iter().any(|selection| {
                let directory = manifest_path.parent().unwrap_or(discovery.root);
                selection.starts_with(directory) || directory.starts_with(selection)
            }),
    });
    register_targets(
        discovery, package, name, active, inventory, targets, visited,
    );
}

fn read_manifest(root: &Path, path: &Path, diagnostics: &mut Vec<Diagnostic>) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(content) => Some(content),
        Err(error) => {
            diagnostics.push(Diagnostic::new(
                "manifest-read",
                error.to_string(),
                Some(
                    path.strip_prefix(root)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .to_string(),
                ),
            ));
            None
        }
    }
}

fn resolved_features(metadata: &Value, id: &str) -> Vec<String> {
    metadata
        .get("resolve")
        .and_then(|resolve| resolve.get("nodes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|node| node.get("id").and_then(Value::as_str) == Some(id))
        .and_then(|node| node.get("features"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

fn dependency_facts(
    root: &Path,
    manifest: &Path,
    package: &Value,
    content: Option<&str>,
) -> Vec<Dependency> {
    package
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|dependency| {
            let name = dependency.get("name")?.as_str()?;
            let rename = dependency.get("rename").and_then(Value::as_str);
            Some(Dependency {
                name: name.to_string(),
                rename: rename.map(str::to_string),
                kind: dependency
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("normal")
                    .to_string(),
                req: dependency
                    .get("req")
                    .and_then(Value::as_str)
                    .unwrap_or("*")
                    .to_string(),
                uses_default_features: dependency
                    .get("uses_default_features")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                optional: dependency
                    .get("optional")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                target: dependency
                    .get("target")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                site: content
                    .and_then(|text| manifest_site(root, manifest, text, rename.unwrap_or(name))),
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn register_targets(
    discovery: &Discovery<'_>,
    package: &Value,
    name: &str,
    active: &[String],
    inventory: &mut Inventory,
    targets: &mut Vec<ScanTarget>,
    visited: &mut BTreeSet<String>,
) {
    for target in package
        .get("targets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(src) = target.get("src_path").and_then(Value::as_str) else {
            continue;
        };
        let kinds: Vec<&str> = target
            .get("kind")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !kinds.iter().any(|kind| supported_target_kind(kind)) {
            continue;
        }
        let target_name = target
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(name)
            .replace('-', "_");
        let path = PathBuf::from(src);
        if !visited.insert(format!("{}:{target_name}", path.display())) {
            continue;
        }
        let selected = selected(discovery.root, &path, discovery.selections);
        if selected {
            inventory
                .target_kinds
                .extend(kinds.iter().map(|kind| (*kind).to_string()));
        }
        targets.push(ScanTarget {
            path,
            package_name: name.to_string(),
            name: target_name.clone(),
            key: format!("{name}:{}:{target_name}", kinds.join("+")),
            is_library: kinds
                .iter()
                .any(|kind| matches!(*kind, "lib" | "rlib" | "dylib" | "proc-macro")),
            is_test: kinds.contains(&"test"),
            selected,
            features: active.to_vec(),
        });
    }
}

fn supported_target_kind(kind: &str) -> bool {
    matches!(
        kind,
        "lib" | "rlib" | "dylib" | "proc-macro" | "bin" | "test" | "example" | "bench"
    )
}

fn read_target_roots(
    targets: &[ScanTarget],
    jobs: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<std::io::Result<String>> {
    let read_one = |target: &ScanTarget| std::fs::read_to_string(&target.path);
    if jobs <= 1 {
        return targets.iter().map(read_one).collect();
    }
    match rayon::ThreadPoolBuilder::new().num_threads(jobs).build() {
        Ok(pool) => pool.install(|| targets.par_iter().map(read_one).collect()),
        Err(error) => {
            diagnostics.push(Diagnostic::new("worker-pool", error.to_string(), None));
            targets.iter().map(read_one).collect()
        }
    }
}

fn collect_target(
    root: &Path,
    selections: &[PathBuf],
    target: &ScanTarget,
    target_triple: &str,
    content: std::io::Result<String>,
    inventory: &mut Inventory,
) {
    let mut local = Inventory::default();
    scan_file(
        root,
        &target.path,
        &target.package_name,
        &target.name,
        &target.key,
        target.is_library,
        target.is_test,
        target.selected,
        selections,
        &target.features,
        target_triple,
        true,
        Some(content),
        &mut local,
        &mut BTreeSet::new(),
    );
    inventory.modules.append(&mut local.modules);
    inventory.symbols.append(&mut local.symbols);
    inventory.imports.append(&mut local.imports);
    inventory.functions.append(&mut local.functions);
    inventory.structs.append(&mut local.structs);
    inventory.validators.append(&mut local.validators);
    inventory.public_items.append(&mut local.public_items);
    inventory.traits.append(&mut local.traits);
    inventory.unsafe_sites.append(&mut local.unsafe_sites);
    inventory.allow_attrs.append(&mut local.allow_attrs);
    inventory.feature_cfgs.append(&mut local.feature_cfgs);
    inventory
        .exclusive_feature_guards
        .append(&mut local.exclusive_feature_guards);
    inventory.ambient_statics.append(&mut local.ambient_statics);
    inventory.test_hazards.append(&mut local.test_hazards);
    inventory.diagnostics.append(&mut local.diagnostics);
}

fn selected(root: &Path, path: &Path, selections: &[PathBuf]) -> bool {
    selections.is_empty()
        || selections.iter().any(|s| {
            let absolute = if s.is_absolute() {
                s.clone()
            } else {
                root.join(s)
            };
            path.starts_with(&absolute)
                || absolute == path
                || (absolute.file_name().is_some_and(|n| n == "Cargo.toml")
                    && path.starts_with(absolute.parent().unwrap_or(root)))
        })
}

fn manifest_site(root: &Path, path: &Path, content: &str, alias: &str) -> Option<Site> {
    let line = content.lines().position(|line| {
        let trimmed = line.trim_start();
        trimmed
            .strip_prefix(alias)
            .is_some_and(|rest| rest.starts_with([' ', '=', '.']))
            || (trimmed.starts_with('[')
                && trimmed.contains("dependencies.")
                && trimmed.contains(alias))
    })? + 1;
    Some(Site {
        path: path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/"),
        line,
        column: 1,
    })
}

fn collect_resolved_graph(metadata: &Value, inventory: &mut Inventory) {
    for package in metadata
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(id), Some(name)) = (
            package.get("id").and_then(Value::as_str),
            package.get("name").and_then(Value::as_str),
        ) {
            inventory
                .package_names
                .insert(id.to_string(), name.to_string());
        }
    }
    for node in metadata
        .get("resolve")
        .and_then(|r| r.get("nodes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = node.get("id").and_then(Value::as_str) else {
            continue;
        };
        let mut deps = Vec::new();
        for dep in node
            .get("deps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(pkg) = dep.get("pkg").and_then(Value::as_str) else {
                continue;
            };
            let kinds: Vec<String> = dep
                .get("dep_kinds")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|dk| {
                    dk.get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("normal")
                        .to_string()
                })
                .collect();
            deps.push((pkg.to_string(), kinds));
        }
        inventory.resolved_deps.insert(id.to_string(), deps);
    }
}

fn declared_features(package: &Value, dependencies: &[Dependency]) -> BTreeSet<String> {
    let mut features = BTreeSet::new();
    if let Some(table) = package.get("features").and_then(Value::as_object) {
        features.extend(table.keys().cloned());
    }
    for dep in dependencies.iter().filter(|d| d.optional) {
        features.insert(dep.rename.clone().unwrap_or_else(|| dep.name.clone()));
    }
    features
}

#[allow(clippy::too_many_arguments)]
fn scan_file(
    root: &Path,
    path: &Path,
    package: &str,
    module: &str,
    target: &str,
    is_library: bool,
    is_test: bool,
    selected_flag: bool,
    selections: &[PathBuf],
    features: &[String],
    target_triple: &str,
    is_root: bool,
    preloaded: Option<std::io::Result<String>>,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    if !stack.insert(path.to_path_buf()) {
        return;
    }
    let rel_path = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    inv.modules.push(Module {
        name: module.to_string(),
        target: target.to_string(),
        path: path.to_path_buf(),
        site: Site {
            path: rel_path,
            line: 1,
            column: 1,
        },
        selected: selected_flag,
    });
    let Some((content, ast)) = read_source_ast(root, path, preloaded, selected_flag, inv) else {
        stack.remove(path);
        return;
    };
    let lines: Vec<&str> = content.lines().collect();
    let module_dir = module_directory(path, is_root);
    let scope = ScanScope {
        root,
        path,
        package,
        module_dir: &module_dir,
        module,
        target,
        is_library,
        is_test,
        selected: selected_flag,
        selections,
        features,
        target_triple,
        lines: &lines,
    };
    scan_items_scoped(&scope, &ast.items, inv, stack);
    stack.remove(path);
}

fn read_source_ast(
    root: &Path,
    path: &Path,
    preloaded: Option<std::io::Result<String>>,
    selected: bool,
    inventory: &mut Inventory,
) -> Option<(String, syn::File)> {
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let content = match preloaded.unwrap_or_else(|| std::fs::read_to_string(path)) {
        Ok(content) => content,
        Err(error) => {
            if selected {
                inventory.diagnostics.push(Diagnostic::new(
                    "source-read",
                    error.to_string(),
                    Some(relative),
                ));
            }
            return None;
        }
    };
    match syn::parse_file(&content) {
        Ok(ast) => Some((content, ast)),
        Err(error) => {
            if selected {
                inventory.diagnostics.push(Diagnostic::new(
                    "source-parse",
                    error.to_string(),
                    Some(relative),
                ));
            }
            None
        }
    }
}

#[derive(Clone, Copy)]
struct ScanScope<'a> {
    root: &'a Path,
    path: &'a Path,
    package: &'a str,
    module_dir: &'a Path,
    module: &'a str,
    target: &'a str,
    is_library: bool,
    is_test: bool,
    selected: bool,
    selections: &'a [PathBuf],
    features: &'a [String],
    target_triple: &'a str,
    lines: &'a [&'a str],
}

fn active_source(
    scope: &ScanScope<'_>,
    attrs: &[syn::Attribute],
    span: Span,
    label: &str,
    inv: &mut Inventory,
) -> bool {
    match cfg_active(attrs, scope.features, scope.target_triple, scope.is_test) {
        Some(active) => active,
        None => {
            if scope.selected {
                inv.diagnostics.push(Diagnostic::new(
                    "cfg-unavailable",
                    format!("cannot determine cfg for this {label}"),
                    Some(site(scope.root, scope.path, span).path),
                ));
            }
            false
        }
    }
}

fn scan_items_scoped(
    scope: &ScanScope<'_>,
    items: &[syn::Item],
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    for (idx, item) in items.iter().enumerate() {
        let attrs = item_attrs(item);
        collect_item_cfg_facts(scope, item, attrs, inv);
        if !scope.is_test && facts::has_cfg_test(attrs) {
            facts::collect_test_hazards_items(
                scope.root,
                scope.path,
                scope.module_dir,
                scope.module,
                &items[idx..=idx],
                scope.selected,
                &mut inv.test_hazards,
            );
            continue;
        }
        if !active_source(scope, attrs, item.span(), "item", inv) {
            continue;
        }
        facts::collect_allow_attrs(
            scope.root,
            scope.path,
            scope.module,
            attrs,
            scope.is_test,
            scope.selected,
            &mut inv.allow_attrs,
        );
        if scope.is_test {
            facts::collect_test_hazards_items(
                scope.root,
                scope.path,
                scope.module_dir,
                scope.module,
                &items[idx..=idx],
                scope.selected,
                &mut inv.test_hazards,
            );
        }
        scan_active_item(scope, item, inv, stack);
    }
}

fn collect_item_cfg_facts(
    scope: &ScanScope<'_>,
    item: &syn::Item,
    attrs: &[syn::Attribute],
    inv: &mut Inventory,
) {
    facts::collect_feature_cfgs(
        scope.root,
        scope.path,
        scope.package,
        scope.module,
        attrs,
        scope.selected,
        &mut inv.feature_cfgs,
    );
    if let syn::Item::Macro(mac) = item {
        facts::collect_exclusive_compile_error(
            scope.root,
            scope.path,
            scope.module,
            mac,
            scope.selected,
            &mut inv.exclusive_feature_guards,
        );
    }
}

fn scan_active_item(
    scope: &ScanScope<'_>,
    item: &syn::Item,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    match item {
        syn::Item::Mod(module) => scan_module(scope, module, inv, stack),
        syn::Item::Use(import) => scan_use(scope, import, inv),
        syn::Item::Fn(function_item) => scan_free_fn(scope, function_item, inv),
        syn::Item::Impl(implementation) => scan_impl(scope, implementation, inv),
        syn::Item::Trait(trait_item) => scan_trait(scope, trait_item, inv),
        syn::Item::Struct(struct_item) => scan_struct(scope, struct_item, inv),
        syn::Item::Enum(item) => {
            register_named_item(
                scope,
                &item.vis,
                &item.ident.to_string(),
                "enum",
                item.span(),
                inv,
            );
        }
        syn::Item::Const(item) => {
            register_named_item(
                scope,
                &item.vis,
                &item.ident.to_string(),
                "const",
                item.span(),
                inv,
            );
        }
        syn::Item::Type(item) => {
            register_named_item(
                scope,
                &item.vis,
                &item.ident.to_string(),
                "type",
                item.span(),
                inv,
            );
        }
        syn::Item::Static(item) => scan_static_item(scope, item, inv),
        syn::Item::Macro(item) => scan_macro(scope, item, inv),
        _ => {}
    }
}

fn register_named_item(
    scope: &ScanScope<'_>,
    vis: &syn::Visibility,
    ident: &str,
    kind: &'static str,
    span: Span,
    inv: &mut Inventory,
) {
    inv.symbols.insert((
        scope.target.to_string(),
        format!("{}::{ident}", scope.module),
    ));
    record_pub_if_public(scope, vis, ident, kind, span, false, inv);
}

fn scan_static_item(scope: &ScanScope<'_>, item: &syn::ItemStatic, inv: &mut Inventory) {
    let ident = item.ident.to_string();
    inv.symbols.insert((
        scope.target.to_string(),
        format!("{}::{ident}", scope.module),
    ));
    record_pub_if_public(
        scope,
        &item.vis,
        &ident,
        "static",
        item.span(),
        facts::is_ffi_item(&item.attrs, None),
        inv,
    );
    facts::collect_ambient_static(
        scope.root,
        scope.path,
        scope.module,
        item,
        scope.is_library,
        scope.is_test,
        scope.selected,
        &mut inv.ambient_statics,
    );
}

fn record_pub_if_public(
    scope: &ScanScope<'_>,
    vis: &syn::Visibility,
    ident: &str,
    kind: &'static str,
    span: Span,
    is_ffi: bool,
    inv: &mut Inventory,
) {
    if matches!(vis, syn::Visibility::Public(_)) {
        facts::record_public_item(
            scope.root,
            scope.path,
            scope.module,
            scope.target,
            ident,
            kind,
            span,
            scope.is_library,
            scope.is_test,
            is_ffi,
            scope.selected,
            &mut inv.public_items,
        );
    }
}

fn scan_free_fn(scope: &ScanScope<'_>, function_item: &syn::ItemFn, inv: &mut Inventory) {
    let owner = scope.module.to_string();
    let ident = function_item.sig.ident.to_string();
    inv.symbols
        .insert((scope.target.to_string(), format!("{owner}::{ident}")));
    let is_pub = matches!(function_item.vis, syn::Visibility::Public(_));
    if is_pub && ident != "main" {
        facts::record_public_item(
            scope.root,
            scope.path,
            scope.module,
            scope.target,
            &ident,
            "fn",
            function_item.sig.span(),
            scope.is_library,
            scope.is_test,
            facts::is_ffi_item(&function_item.attrs, function_item.sig.abi.as_ref()),
            scope.selected,
            &mut inv.public_items,
        );
    }
    record_function(
        scope,
        &owner,
        &function_item.sig,
        &function_item.block,
        is_pub,
        inv,
    );
}

fn scan_module(
    scope: &ScanScope<'_>,
    item: &syn::ItemMod,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    let child = format!("{}::{}", scope.module, item.ident);
    inv.symbols
        .insert((scope.target.to_string(), child.clone()));
    record_pub_if_public(
        scope,
        &item.vis,
        &item.ident.to_string(),
        "mod",
        item.span(),
        false,
        inv,
    );
    if let Some((_, contents)) = &item.content {
        inv.modules.push(Module {
            name: child.clone(),
            target: scope.target.to_string(),
            path: scope.path.to_path_buf(),
            site: site(scope.root, scope.path, item.span()),
            selected: scope.selected,
        });
        let child_dir = scope.module_dir.join(item.ident.to_string());
        let child_scope = ScanScope {
            module_dir: &child_dir,
            module: &child,
            ..*scope
        };
        scan_items_scoped(&child_scope, contents, inv, stack);
    } else {
        let file = module_file(scope.path, scope.module_dir, item);
        scan_file(
            scope.root,
            &file,
            scope.package,
            &child,
            scope.target,
            scope.is_library,
            scope.is_test,
            selected(scope.root, &file, scope.selections),
            scope.selections,
            scope.features,
            scope.target_triple,
            false,
            None,
            inv,
            stack,
        );
    }
}

fn scan_use(scope: &ScanScope<'_>, item: &syn::ItemUse, inv: &mut Inventory) {
    let mut paths = Vec::new();
    use_paths(&item.tree, String::new(), &mut paths);
    for (raw, alias) in paths {
        inv.imports.push(Import {
            from: scope.module.to_string(),
            target: scope.target.to_string(),
            raw,
            alias,
            public: matches!(item.vis, syn::Visibility::Public(_)),
            module_level: true,
            site: site(scope.root, scope.path, item.span()),
            selected: scope.selected,
        });
    }
}

fn record_function(
    scope: &ScanScope<'_>,
    owner: &str,
    sig: &syn::Signature,
    body: &syn::Block,
    is_public: bool,
    inv: &mut Inventory,
) {
    let qualified = format!("{owner}::{}", sig.ident);
    collect_block_imports(
        scope.root,
        scope.path,
        scope.module,
        scope.target,
        scope.selected,
        body,
        &mut inv.imports,
    );
    record_function_unsafe(scope, &qualified, sig, body, inv);
    inv.functions.push(function(
        scope.root,
        scope.path,
        scope.module,
        scope.target,
        owner,
        sig,
        body,
        is_public,
        scope.is_library,
        scope.is_test,
        scope.selected,
    ));
    collect_nested_functions(
        scope.root,
        scope.path,
        scope.lines,
        scope.module,
        scope.target,
        &qualified,
        scope.is_library,
        scope.is_test,
        scope.selected,
        body,
        &mut inv.functions,
        &mut inv.unsafe_sites,
    );
}

fn record_function_unsafe(
    scope: &ScanScope<'_>,
    qualified: &str,
    sig: &syn::Signature,
    body: &syn::Block,
    inv: &mut Inventory,
) {
    if let Some(unsafety) = sig.unsafety {
        let loc = site(scope.root, scope.path, unsafety.span);
        inv.unsafe_sites.push(UnsafeFact {
            owner: qualified.to_string(),
            module: scope.module.to_string(),
            kind: "unsafe-fn",
            has_safety_comment: facts::has_safety_comment(scope.lines, loc.line),
            site: loc,
            is_test: scope.is_test,
            selected: scope.selected,
        });
    }
    facts::collect_unsafe_blocks(
        scope.root,
        scope.path,
        scope.lines,
        scope.module,
        qualified,
        scope.is_test,
        scope.selected,
        body,
        &mut inv.unsafe_sites,
    );
}

fn scan_impl(scope: &ScanScope<'_>, item: &syn::ItemImpl, inv: &mut Inventory) {
    let owner = format!(
        "{}::{}",
        scope.module,
        item.self_ty.to_token_stream().to_string().replace(' ', "")
    );
    if let Some(unsafety) = item.unsafety {
        let loc = site(scope.root, scope.path, unsafety.span);
        inv.unsafe_sites.push(UnsafeFact {
            owner: owner.clone(),
            module: scope.module.to_string(),
            kind: "unsafe-impl",
            has_safety_comment: facts::has_safety_comment(scope.lines, loc.line),
            site: loc,
            is_test: scope.is_test,
            selected: scope.selected,
        });
    }
    facts::collect_trait_validator(scope.module, scope.selected, item, &mut inv.validators);
    let base_ty = facts::impl_base_ty(item);
    for member in &item.items {
        if let syn::ImplItem::Fn(method) = member {
            scan_impl_method(scope, &owner, &base_ty, item.trait_.is_none(), method, inv);
        }
    }
}

fn scan_impl_method(
    scope: &ScanScope<'_>,
    owner: &str,
    base_ty: &str,
    is_inherent: bool,
    method: &syn::ImplItemFn,
    inv: &mut Inventory,
) {
    facts::collect_feature_cfgs(
        scope.root,
        scope.path,
        scope.package,
        scope.module,
        &method.attrs,
        scope.selected,
        &mut inv.feature_cfgs,
    );
    if !active_source(scope, &method.attrs, method.span(), "method", inv) {
        return;
    }
    if is_inherent {
        facts::collect_method_validator(
            scope.module,
            base_ty,
            scope.selected,
            method,
            &mut inv.validators,
        );
    }
    facts::collect_allow_attrs(
        scope.root,
        scope.path,
        scope.module,
        &method.attrs,
        scope.is_test,
        scope.selected,
        &mut inv.allow_attrs,
    );
    record_function(
        scope,
        owner,
        &method.sig,
        &method.block,
        matches!(method.vis, syn::Visibility::Public(_)) && is_inherent,
        inv,
    );
}

fn scan_trait(scope: &ScanScope<'_>, item: &syn::ItemTrait, inv: &mut Inventory) {
    let owner = format!("{}::{}", scope.module, item.ident);
    inv.symbols
        .insert((scope.target.to_string(), owner.clone()));
    record_pub_if_public(
        scope,
        &item.vis,
        &item.ident.to_string(),
        "trait",
        item.span(),
        false,
        inv,
    );
    if let Some(unsafety) = item.unsafety {
        let loc = site(scope.root, scope.path, unsafety.span);
        inv.unsafe_sites.push(UnsafeFact {
            owner: owner.clone(),
            module: scope.module.to_string(),
            kind: "unsafe-trait",
            has_safety_comment: facts::has_safety_comment(scope.lines, loc.line),
            site: loc,
            is_test: scope.is_test,
            selected: scope.selected,
        });
    }
    let (required_methods, total_methods) = scan_trait_methods(scope, &owner, &item.items, inv);
    inv.traits.push(TraitFact {
        name: owner,
        module: scope.module.to_string(),
        site: site(scope.root, scope.path, item.span()),
        required_methods,
        total_methods,
        selected: scope.selected,
    });
}

fn scan_trait_methods(
    scope: &ScanScope<'_>,
    owner: &str,
    items: &[syn::TraitItem],
    inv: &mut Inventory,
) -> (Vec<String>, usize) {
    let mut required_methods = Vec::new();
    let mut total_methods = 0;
    for member in items {
        let syn::TraitItem::Fn(method) = member else {
            continue;
        };
        facts::collect_feature_cfgs(
            scope.root,
            scope.path,
            scope.package,
            scope.module,
            &method.attrs,
            scope.selected,
            &mut inv.feature_cfgs,
        );
        if !active_source(scope, &method.attrs, method.span(), "trait method", inv) {
            continue;
        }
        total_methods += 1;
        if let Some(body) = &method.default {
            record_function(scope, owner, &method.sig, body, true, inv);
        } else {
            required_methods.push(method.sig.ident.to_string());
        }
    }
    (required_methods, total_methods)
}

fn scan_struct(scope: &ScanScope<'_>, item: &syn::ItemStruct, inv: &mut Inventory) {
    let name = format!("{}::{}", scope.module, item.ident);
    inv.symbols.insert((scope.target.to_string(), name.clone()));
    let is_public = matches!(item.vis, syn::Visibility::Public(_));
    record_pub_if_public(
        scope,
        &item.vis,
        &item.ident.to_string(),
        "struct",
        item.span(),
        false,
        inv,
    );
    let mut status_field = None;
    let mut option_fields = Vec::new();
    if let syn::Fields::Named(fields) = &item.fields {
        for field in &fields.named {
            let Some(ident) = &field.ident else { continue };
            let name = ident.to_string();
            let ty = field.ty.to_token_stream().to_string();
            if matches!(name.as_str(), "status" | "state" | "phase") && ty == "String" {
                status_field = Some(name.clone());
            }
            if ty.starts_with("Option <") {
                option_fields.push(name);
            }
        }
    }
    let pub_fields = facts::collect_pub_fields(scope.root, scope.path, &item.fields);
    inv.structs.push(StructFact {
        name,
        target: scope.target.to_string(),
        site: site(scope.root, scope.path, item.span()),
        is_public,
        is_test: scope.is_test,
        status_field,
        option_fields,
        pub_fields,
        module: scope.module.to_string(),
        selected: scope.selected,
    });
}

fn scan_macro(scope: &ScanScope<'_>, item: &syn::ItemMacro, inv: &mut Inventory) {
    let last = item.mac.path.segments.last().map(|s| s.ident.to_string());
    if matches!(last.as_deref(), Some("thread_local" | "lazy_static")) {
        inv.ambient_statics.push(AmbientStaticFact {
            owner: format!("{}::{}", scope.module, last.as_deref().unwrap_or("macro")),
            module: scope.module.to_string(),
            kind: format!("{}!", last.as_deref().unwrap_or("macro")),
            site: site(scope.root, scope.path, item.span()),
            is_library: scope.is_library,
            is_test: scope.is_test,
            selected: scope.selected,
        });
        return;
    }
    if matches!(last.as_deref(), Some("compile_error")) {
        return;
    }
    if scope.selected && !(item.ident.is_some() && item.mac.path.is_ident("macro_rules")) {
        inv.diagnostics.push(Diagnostic::new(
            "macro-unavailable",
            "module-level macro may define imports or declarations; source analysis is incomplete",
            Some(site(scope.root, scope.path, item.span()).path),
        ));
    }
}

fn module_directory(path: &Path, is_root: bool) -> PathBuf {
    let parent = path.parent().unwrap_or(Path::new("."));
    if is_root {
        return parent.to_path_buf();
    }
    match path.file_stem().and_then(|s| s.to_str()) {
        Some("lib" | "main" | "mod") => parent.to_path_buf(),
        Some(stem) => parent.join(stem),
        None => parent.to_path_buf(),
    }
}

fn module_file(path: &Path, base: &Path, item: &syn::ItemMod) -> PathBuf {
    for attr in &item.attrs {
        if attr.path().is_ident("path")
            && let syn::Meta::NameValue(nv) = &attr.meta
            && let syn::Expr::Lit(lit) = &nv.value
            && let syn::Lit::Str(s) = &lit.lit
        {
            return path.parent().unwrap_or(base).join(s.value());
        }
    }
    let name = item.ident.to_string();
    let direct = base.join(format!("{name}.rs"));
    if direct.exists() {
        direct
    } else {
        base.join(name).join("mod.rs")
    }
}

fn use_paths(tree: &syn::UseTree, prefix: String, output: &mut Vec<(String, Option<String>)>) {
    match tree {
        syn::UseTree::Path(p) => use_paths(
            &p.tree,
            if prefix.is_empty() {
                p.ident.to_string()
            } else {
                format!("{prefix}::{}", p.ident)
            },
            output,
        ),
        syn::UseTree::Name(n) => {
            let name = n.ident.to_string();
            if name == "self" && !prefix.is_empty() {
                let alias = prefix.rsplit("::").next().map(str::to_string);
                output.push((prefix, alias));
            } else {
                output.push((
                    if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}::{name}")
                    },
                    Some(name),
                ));
            }
        }
        syn::UseTree::Rename(r) => output.push((
            if prefix.is_empty() {
                r.ident.to_string()
            } else {
                format!("{prefix}::{}", r.ident)
            },
            Some(r.rename.to_string()),
        )),
        syn::UseTree::Glob(_) => output.push((format!("{prefix}::*"), None)),
        syn::UseTree::Group(g) => {
            for t in &g.items {
                use_paths(t, prefix.clone(), output);
            }
        }
    }
}

fn collect_block_imports(
    root: &Path,
    path: &Path,
    module: &str,
    target: &str,
    selected: bool,
    block: &syn::Block,
    output: &mut Vec<Import>,
) {
    let mut collector = BlockImports {
        root,
        path,
        module,
        target,
        selected,
        output,
    };
    collector.visit_block(block);
}

#[allow(clippy::too_many_arguments)]
fn collect_nested_functions(
    root: &Path,
    path: &Path,
    lines: &[&str],
    module: &str,
    target: &str,
    owner: &str,
    is_library: bool,
    is_test: bool,
    selected: bool,
    block: &syn::Block,
    output: &mut Vec<Function>,
    unsafe_sites: &mut Vec<UnsafeFact>,
) {
    let mut collector = NestedFunctions {
        root,
        path,
        lines,
        module,
        target,
        owner: owner.to_string(),
        is_library,
        is_test,
        selected,
        output,
        unsafe_sites,
    };
    collector.visit_block(block);
}

struct NestedFunctions<'a> {
    root: &'a Path,
    path: &'a Path,
    lines: &'a [&'a str],
    module: &'a str,
    target: &'a str,
    owner: String,
    is_library: bool,
    is_test: bool,
    selected: bool,
    output: &'a mut Vec<Function>,
    unsafe_sites: &'a mut Vec<UnsafeFact>,
}

impl<'ast> Visit<'ast> for NestedFunctions<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let qualified = format!("{}::{}", self.owner, item.sig.ident);
        if let Some(unsafety) = item.sig.unsafety {
            let loc = site(self.root, self.path, unsafety.span);
            self.unsafe_sites.push(UnsafeFact {
                owner: qualified.clone(),
                module: self.module.to_string(),
                kind: "unsafe-fn",
                has_safety_comment: facts::has_safety_comment(self.lines, loc.line),
                site: loc,
                is_test: self.is_test,
                selected: self.selected,
            });
        }
        facts::collect_unsafe_blocks(
            self.root,
            self.path,
            self.lines,
            self.module,
            &qualified,
            self.is_test,
            self.selected,
            &item.block,
            self.unsafe_sites,
        );
        self.output.push(function(
            self.root,
            self.path,
            self.module,
            self.target,
            &self.owner,
            &item.sig,
            &item.block,
            false,
            self.is_library,
            self.is_test,
            self.selected,
        ));
        let previous = std::mem::replace(&mut self.owner, qualified);
        self.visit_block(&item.block);
        self.owner = previous;
    }
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
}

struct BlockImports<'a> {
    root: &'a Path,
    path: &'a Path,
    module: &'a str,
    target: &'a str,
    selected: bool,
    output: &'a mut Vec<Import>,
}

impl<'ast> Visit<'ast> for BlockImports<'_> {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut paths = Vec::new();
        use_paths(&item.tree, String::new(), &mut paths);
        for (raw, alias) in paths {
            self.output.push(Import {
                from: self.module.to_string(),
                target: self.target.to_string(),
                raw,
                alias,
                public: false,
                module_level: false,
                site: site(self.root, self.path, item.span()),
                selected: self.selected,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn function(
    root: &Path,
    path: &Path,
    module: &str,
    target: &str,
    owner: &str,
    sig: &syn::Signature,
    body: &syn::Block,
    is_public: bool,
    is_library: bool,
    is_test: bool,
    selected: bool,
) -> Function {
    let params = sig
        .inputs
        .iter()
        .filter_map(|arg| match arg {
            syn::FnArg::Typed(pat) => match &*pat.pat {
                syn::Pat::Ident(i) => Some(i.ident.to_string()),
                _ => None,
            },
            syn::FnArg::Receiver(_) => Some("self".to_string()),
        })
        .collect();
    let mut param_types = Vec::new();
    for arg in &sig.inputs {
        if let syn::FnArg::Typed(pat) = arg {
            param_types.extend(facts::extract_type_paths(&pat.ty));
        }
    }
    let return_type_paths = match &sig.output {
        syn::ReturnType::Default => Vec::new(),
        syn::ReturnType::Type(_, ty) => facts::extract_type_paths(ty),
    };
    Function {
        name: format!("{owner}::{}", sig.ident),
        module: module.to_string(),
        target: target.to_string(),
        site: site(root, path, sig.span()),
        end_line: body
            .stmts
            .last()
            .map_or(sig.span().end().line, |statement| {
                statement.span().end().line
            }),
        is_public,
        is_library,
        is_test,
        is_async: sig.asyncness.is_some(),
        params,
        param_types,
        return_type_paths,
        body: body.clone(),
        output: sig.output.clone(),
        selected,
    }
}

fn site(root: &Path, path: &Path, span: Span) -> Site {
    let start = span.start();
    Site {
        path: path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/"),
        line: start.line,
        column: start.column + 1,
    }
}

fn cfg_active(
    attrs: &[syn::Attribute],
    features: &[String],
    target_triple: &str,
    is_test: bool,
) -> Option<bool> {
    let mut active = true;
    for attr in attrs {
        if attr.path().is_ident("cfg_attr") {
            return None;
        }
        if !attr.path().is_ident("cfg") {
            continue;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return None;
        };
        let expression = syn::parse2::<syn::Meta>(list.tokens.clone()).ok()?;
        active &= cfg_value(&expression, features, target_triple, is_test)?;
    }
    Some(active)
}

fn cfg_value(
    meta: &syn::Meta,
    features: &[String],
    target_triple: &str,
    is_test: bool,
) -> Option<bool> {
    match meta {
        syn::Meta::Path(path) if path.is_ident("test") => Some(is_test),
        syn::Meta::Path(path) if path.is_ident("unix") => target_os(target_triple).map(is_unix),
        syn::Meta::Path(path) if path.is_ident("windows") => {
            target_os(target_triple).map(|os| os == "windows")
        }
        syn::Meta::NameValue(value) if value.path.is_ident("feature") => {
            let syn::Expr::Lit(lit) = &value.value else {
                return None;
            };
            let syn::Lit::Str(name) = &lit.lit else {
                return None;
            };
            Some(features.iter().any(|enabled| {
                enabled == &name.value() || enabled.ends_with(&format!("/{}", name.value()))
            }))
        }
        syn::Meta::NameValue(value)
            if value.path.is_ident("target_arch") || value.path.is_ident("target_os") =>
        {
            let syn::Expr::Lit(lit) = &value.value else {
                return None;
            };
            let syn::Lit::Str(name) = &lit.lit else {
                return None;
            };
            if value.path.is_ident("target_arch") {
                Some(target_triple.split('-').next() == Some(name.value().as_str()))
            } else {
                target_os(target_triple).map(|os| os == name.value())
            }
        }
        syn::Meta::List(list) => {
            let nested = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
                .ok()?;
            let values: Vec<bool> = nested
                .iter()
                .map(|item| cfg_value(item, features, target_triple, is_test))
                .collect::<Option<_>>()?;
            if list.path.is_ident("all") {
                Some(values.iter().all(|v| *v))
            } else if list.path.is_ident("any") {
                Some(values.iter().any(|v| *v))
            } else if list.path.is_ident("not") && values.len() == 1 {
                Some(!values[0])
            } else {
                None
            }
        }
        _ => None,
    }
}

fn target_os(triple: &str) -> Option<&str> {
    let part = triple.split('-').nth(2)?;
    Some(match part {
        "darwin" => "macos",
        "linux" => "linux",
        "windows" => "windows",
        "android" => "android",
        "ios" => "ios",
        "freebsd" => "freebsd",
        "netbsd" => "netbsd",
        "openbsd" => "openbsd",
        "wasi" | "wasip1" | "wasip2" => "wasi",
        "unknown" => "unknown",
        _ => return None,
    })
}

fn is_unix(os: &str) -> bool {
    matches!(
        os,
        "macos" | "linux" | "android" | "ios" | "freebsd" | "netbsd" | "openbsd"
    )
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Mod(v) => &v.attrs,
        syn::Item::Use(v) => &v.attrs,
        syn::Item::Fn(v) => &v.attrs,
        syn::Item::Impl(v) => &v.attrs,
        syn::Item::Trait(v) => &v.attrs,
        syn::Item::Struct(v) => &v.attrs,
        syn::Item::Enum(v) => &v.attrs,
        syn::Item::Const(v) => &v.attrs,
        syn::Item::Type(v) => &v.attrs,
        syn::Item::Static(v) => &v.attrs,
        syn::Item::Macro(v) => &v.attrs,
        _ => &[],
    }
}
