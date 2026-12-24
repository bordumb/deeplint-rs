use crate::model::{
    AllowAttrFact, AmbientStaticFact, CrateAllowFact, Declaration, Diagnostic, EnumFact,
    ExclusiveFeatureGuard, FeatureCfgFact, Function, GuardrailFact, Import, Module, PublicItemFact,
    Site, StructFact, TestHazardFact, TraitFact, UnsafeFact, ValidatorFact, WeakTestFact,
};
use crate::source_facts as facts;
use crate::source_test_helpers::TestHelperIndex;
use proc_macro2::Span;
use quote::ToTokens;
use rayon::prelude::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::Visit;

#[derive(Default)]
pub struct Inventory {
    pub modules: Vec<Module>,
    pub inactive_module_paths: BTreeSet<PathBuf>,
    pub symbols: BTreeSet<(String, String)>,
    pub imports: Vec<Import>,
    pub functions: Vec<Function>,
    pub declarations: Vec<Declaration>,
    pub structs: Vec<StructFact>,
    pub enums: Vec<EnumFact>,
    pub validators: Vec<ValidatorFact>,
    pub public_items: Vec<PublicItemFact>,
    pub traits: Vec<TraitFact>,
    pub unsafe_sites: Vec<UnsafeFact>,
    pub allow_attrs: Vec<AllowAttrFact>,
    pub crate_allows: Vec<CrateAllowFact>,
    pub guardrails: Vec<GuardrailFact>,
    pub feature_cfgs: Vec<FeatureCfgFact>,
    pub exclusive_feature_guards: Vec<ExclusiveFeatureGuard>,
    pub ambient_statics: Vec<AmbientStaticFact>,
    pub test_hazards: Vec<TestHazardFact>,
    pub weak_tests: Vec<WeakTestFact>,
    pub(crate) test_helpers: TestHelperIndex,
    pub diagnostics: Vec<Diagnostic>,
    pub macro_gaps: BTreeMap<(String, String), (Site, usize)>,
    pub cfg_wrapper_macros: BTreeMap<String, Vec<syn::Attribute>>,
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
    is_bin: bool,
    is_test: bool,
    is_non_prod: bool,
    selected: bool,
    features: Vec<String>,
}

/// The workspace's `Cargo.lock` as it was before Cargo ran. A scan must not change the project.
struct LockFile {
    path: PathBuf,
    content: Option<Vec<u8>>,
}

impl LockFile {
    fn remember(manifest: &Path) -> Result<Self, Diagnostic> {
        let located = std::process::Command::new("cargo")
            .args(["locate-project", "--workspace", "--message-format", "plain"])
            .arg("--manifest-path")
            .arg(manifest)
            .output()
            .map_err(|e| Diagnostic::new("cargo-metadata", e.to_string(), None))?;
        if !located.status.success() {
            let reason = String::from_utf8_lossy(&located.stderr).trim().to_string();
            return Err(Diagnostic::new("cargo-metadata", reason, None));
        }
        let root = PathBuf::from(String::from_utf8_lossy(&located.stdout).trim());
        let path = root.with_file_name("Cargo.lock");
        let content = read_if_present(&path)?;
        Ok(Self { path, content })
    }

    fn restore(self) -> Result<(), Diagnostic> {
        if read_if_present(&self.path)? == self.content {
            return Ok(());
        }
        let restored = match &self.content {
            Some(content) => std::fs::write(&self.path, content),
            None => std::fs::remove_file(&self.path),
        };
        restored.map_err(|e| lock_file_error(&self.path, &e))
    }
}

fn read_if_present(path: &Path) -> Result<Option<Vec<u8>>, Diagnostic> {
    match std::fs::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(lock_file_error(path, &e)),
    }
}

fn lock_file_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let message = format!("cannot keep {} as it was: {error}", path.display());
    Diagnostic::new("cargo-metadata", message, None)
}

pub fn cargo_inventory(
    manifest: &Path,
    features: &[String],
    default_features: bool,
    target: Option<&str>,
) -> Result<(PathBuf, Value), Diagnostic> {
    let metadata = |locked: bool| {
        let mut command = std::process::Command::new("cargo");
        command.args(["metadata", "--format-version", "1", "--manifest-path"]);
        command.arg(manifest);
        if locked {
            command.arg("--locked");
        }
        if !default_features {
            command.arg("--no-default-features");
        }
        if !features.is_empty() {
            command.arg("--features").arg(features.join(","));
        }
        if let Some(target) = target {
            command.arg("--filter-platform").arg(target);
        }
        command
            .output()
            .map_err(|e| Diagnostic::new("cargo-metadata", e.to_string(), None))
    };
    let mut result = metadata(true)?;
    if !result.status.success() {
        // The lock file may be missing or outdated. Cargo then writes one, so put it back after.
        let lock = LockFile::remember(manifest)?;
        result = metadata(false)?;
        lock.restore()?;
    }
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
    allowed_macros: &[String],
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
            allowed_macros,
            content,
            &mut inventory,
        );
    }
    flush_macro_gaps(&mut inventory);
    inventory
}

fn flush_macro_gaps(inventory: &mut Inventory) {
    for ((_, name), (loc, count)) in std::mem::take(&mut inventory.macro_gaps) {
        let detail = if count > 1 {
            format!(" ({count} occurrences)")
        } else {
            String::new()
        };
        inventory.diagnostics.push(Diagnostic::at(
            "macro-unavailable",
            format!(
                "module-level macro {name}!{detail} may define imports or declarations; source analysis is incomplete"
            ),
            loc,
        ));
    }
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
        discovery,
        package,
        name,
        active,
        &mut TargetSink {
            inventory,
            targets,
            visited,
        },
    );
}

struct TargetSink<'a> {
    inventory: &'a mut Inventory,
    targets: &'a mut Vec<ScanTarget>,
    visited: &'a mut BTreeSet<String>,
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

fn register_targets(
    discovery: &Discovery<'_>,
    package: &Value,
    name: &str,
    active: &[String],
    sink: &mut TargetSink<'_>,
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
        if !sink
            .visited
            .insert(format!("{}:{target_name}", path.display()))
        {
            continue;
        }
        let is_selected = selected(discovery.root, &path, discovery.selections);
        if is_selected {
            sink.inventory
                .target_kinds
                .extend(kinds.iter().map(|kind| (*kind).to_string()));
        }
        sink.targets.push(build_scan_target(
            path,
            name,
            target_name,
            &kinds,
            is_selected,
            active,
        ));
    }
}

fn build_scan_target(
    path: PathBuf,
    package_name: &str,
    target_name: String,
    kinds: &[&str],
    selected: bool,
    active: &[String],
) -> ScanTarget {
    ScanTarget {
        path,
        package_name: package_name.to_string(),
        key: format!("{package_name}:{}:{target_name}", kinds.join("+")),
        name: target_name,
        is_library: kinds.iter().any(|kind| {
            matches!(
                *kind,
                "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
            )
        }),
        is_bin: kinds.contains(&"bin"),
        is_test: kinds.contains(&"test"),
        is_non_prod: kinds
            .iter()
            .any(|kind| matches!(*kind, "test" | "example" | "bench")),
        selected,
        features: active.to_vec(),
    }
}

fn supported_target_kind(kind: &str) -> bool {
    matches!(
        kind,
        "lib"
            | "rlib"
            | "dylib"
            | "cdylib"
            | "staticlib"
            | "proc-macro"
            | "bin"
            | "test"
            | "example"
            | "bench"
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
    allowed_macros: &[String],
    content: std::io::Result<String>,
    inventory: &mut Inventory,
) {
    let mut local = Inventory::default();
    let cfg = FileScanConfig {
        root,
        package: &target.package_name,
        target: &target.key,
        is_library: target.is_library,
        is_bin: target.is_bin,
        is_test: target.is_test,
        is_non_prod: target.is_non_prod,
        module_is_public: true,
        module_is_doc_hidden: false,
        selected: target.selected,
        is_root: true,
        selections,
        features: &target.features,
        target_triple,
        allowed_macros,
    };
    scan_file(
        &cfg,
        &target.path,
        &target.name,
        Some(content),
        &mut local,
        &mut BTreeSet::new(),
    );
    let unresolved = std::mem::take(&mut local.test_helpers).unresolved();
    local.weak_tests.extend(unresolved);
    inventory.append_local(local);
}

impl Inventory {
    fn append_local(&mut self, mut local: Self) {
        self.modules.append(&mut local.modules);
        self.inactive_module_paths
            .append(&mut local.inactive_module_paths);
        self.symbols.append(&mut local.symbols);
        self.declarations.append(&mut local.declarations);
        self.imports.append(&mut local.imports);
        self.functions.append(&mut local.functions);
        self.structs.append(&mut local.structs);
        self.enums.append(&mut local.enums);
        self.validators.append(&mut local.validators);
        self.public_items.append(&mut local.public_items);
        self.traits.append(&mut local.traits);
        self.unsafe_sites.append(&mut local.unsafe_sites);
        self.allow_attrs.append(&mut local.allow_attrs);
        self.crate_allows.append(&mut local.crate_allows);
        self.feature_cfgs.append(&mut local.feature_cfgs);
        self.exclusive_feature_guards
            .append(&mut local.exclusive_feature_guards);
        self.ambient_statics.append(&mut local.ambient_statics);
        self.test_hazards.append(&mut local.test_hazards);
        self.weak_tests.append(&mut local.weak_tests);
        self.diagnostics.append(&mut local.diagnostics);
        merge_macro_gaps(&mut self.macro_gaps, local.macro_gaps);
    }
}

fn merge_macro_gaps(
    target: &mut BTreeMap<(String, String), (Site, usize)>,
    incoming: BTreeMap<(String, String), (Site, usize)>,
) {
    for (key, (loc, count)) in incoming {
        target
            .entry(key)
            .and_modify(|(existing, total)| {
                if (loc.line, loc.column) < (existing.line, existing.column) {
                    *existing = loc.clone();
                }
                *total += count;
            })
            .or_insert((loc, count));
    }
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

#[derive(Clone, Copy)]
struct FileScanConfig<'a> {
    root: &'a Path,
    package: &'a str,
    target: &'a str,
    is_library: bool,
    is_bin: bool,
    is_test: bool,
    is_non_prod: bool,
    module_is_public: bool,
    module_is_doc_hidden: bool,
    selected: bool,
    is_root: bool,
    selections: &'a [PathBuf],
    features: &'a [String],
    target_triple: &'a str,
    allowed_macros: &'a [String],
}

fn scan_file(
    cfg: &FileScanConfig<'_>,
    path: &Path,
    module: &str,
    preloaded: Option<std::io::Result<String>>,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    if !stack.insert(path.to_path_buf()) {
        return;
    }
    let rel_path = facts::normalize_rel_path(cfg.root, path);
    inv.modules.push(Module {
        name: module.to_string(),
        target: cfg.target.to_string(),
        path: path.to_path_buf(),
        site: Site {
            path: rel_path,
            line: 1,
            column: 1,
        },
        selected: cfg.selected,
    });
    let Some((content, ast)) = read_source_ast(cfg.root, path, preloaded, cfg.selected, inv) else {
        stack.remove(path);
        return;
    };
    if cfg.is_root && cfg.selected && !cfg.is_non_prod {
        let site = |attr: &syn::Attribute| facts::site(cfg.root, path, attr.span());
        inv.crate_allows
            .extend(facts::crate_allows(cfg.package, site, &ast.attrs));
    }
    let lines: Vec<&str> = content.lines().collect();
    let module_dir = module_directory(path, cfg.is_root);
    let scope = ScanScope {
        root: cfg.root,
        path,
        package: cfg.package,
        module_dir: &module_dir,
        module,
        target: cfg.target,
        is_library: cfg.is_library,
        is_bin: cfg.is_bin,
        is_test: cfg.is_test,
        is_non_prod: cfg.is_non_prod,
        module_is_public: cfg.module_is_public,
        module_is_doc_hidden: cfg.module_is_doc_hidden,
        selected: cfg.selected,
        selections: cfg.selections,
        features: cfg.features,
        target_triple: cfg.target_triple,
        allowed_macros: cfg.allowed_macros,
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
    is_bin: bool,
    is_test: bool,
    is_non_prod: bool,
    module_is_public: bool,
    module_is_doc_hidden: bool,
    selected: bool,
    selections: &'a [PathBuf],
    features: &'a [String],
    target_triple: &'a str,
    allowed_macros: &'a [String],
    lines: &'a [&'a str],
}

impl<'a> ScanScope<'a> {
    fn fact_ctx(&self) -> facts::FactContext<'a> {
        facts::FactContext {
            root: self.root,
            path: self.path,
            package: self.package,
            module: self.module,
            target: self.target,
            is_library: self.is_library,
            is_bin: self.is_bin,
            is_test: self.is_test,
            is_non_prod: self.is_non_prod,
            selected: self.selected,
            features: self.features,
            target_triple: self.target_triple,
            lines: self.lines,
        }
    }
}

fn active_source(
    scope: &ScanScope<'_>,
    attrs: &[syn::Attribute],
    span: Span,
    label: &str,
    inv: &mut Inventory,
) -> bool {
    match facts::cfg_active(attrs, scope.features, scope.target_triple, scope.is_test) {
        Ok(active) => active,
        Err(expr) => {
            if scope.selected {
                inv.diagnostics.push(Diagnostic::at(
                    "cfg-unavailable",
                    format!("cannot determine {expr} for this {label}"),
                    site(scope.root, scope.path, span),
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
    crate::source_test_facts::collect_weak_tests_in_module(
        &scope.fact_ctx(),
        items,
        &mut inv.test_helpers,
        &mut inv.weak_tests,
    );
    for (idx, item) in items.iter().enumerate() {
        let attrs = item_attrs(item);
        collect_item_cfg_facts(scope, item, attrs, inv);
        if !scope.is_test && facts::has_cfg_test(attrs) {
            record_inactive_mod_file(scope, item, inv);
            facts::collect_test_hazards_items(
                scope.root,
                scope.path,
                scope.module_dir,
                scope.module,
                &items[idx..=idx],
                scope.selected,
                &mut inv.test_hazards,
            );
            if let syn::Item::Mod(m) = item {
                crate::source_test_facts::collect_weak_tests_cfg_mod(
                    &scope.fact_ctx(),
                    scope.module_dir,
                    m,
                    &mut inv.test_helpers,
                    &mut inv.weak_tests,
                );
            }
            continue;
        }
        if !active_source(scope, attrs, item.span(), "item", inv) {
            record_inactive_mod_file(scope, item, inv);
            continue;
        }
        facts::collect_allow_attrs(&scope.fact_ctx(), attrs, &mut inv.allow_attrs);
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

fn record_inactive_mod_file(scope: &ScanScope<'_>, item: &syn::Item, inv: &mut Inventory) {
    if let syn::Item::Mod(m) = item
        && m.content.is_none()
    {
        let file = facts::out_of_line_mod_file(scope.path, scope.module_dir, m);
        inv.inactive_module_paths.insert(file);
    }
}

fn collect_item_cfg_facts(
    scope: &ScanScope<'_>,
    item: &syn::Item,
    attrs: &[syn::Attribute],
    inv: &mut Inventory,
) {
    let ctx = scope.fact_ctx();
    facts::collect_feature_cfgs(
        &ctx,
        attrs,
        facts::is_noop_macro_item(item),
        &mut inv.feature_cfgs,
    );
    if let syn::Item::Macro(mac) = item {
        facts::collect_exclusive_compile_error(&ctx, mac, &mut inv.exclusive_feature_guards);
    }
}

fn scan_active_item(
    scope: &ScanScope<'_>,
    item: &syn::Item,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    record_declaration(scope, item, inv);
    match item {
        syn::Item::Mod(module) => scan_module(scope, module, inv, stack),
        syn::Item::Use(import) => scan_use(scope, import, inv),
        syn::Item::Fn(function_item) => scan_free_fn(scope, function_item, inv),
        syn::Item::Impl(implementation) => scan_impl(scope, implementation, inv),
        syn::Item::Trait(trait_item) => scan_trait(scope, trait_item, inv),
        syn::Item::Struct(struct_item) => scan_struct(scope, struct_item, inv),
        syn::Item::Enum(item) => scan_enum(scope, item, inv),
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
        syn::Item::Macro(item) => scan_macro(scope, item, inv, stack),
        _ => {}
    }
}

fn record_declaration(scope: &ScanScope<'_>, item: &syn::Item, inv: &mut Inventory) {
    let item = match item {
        syn::Item::Impl(block) => {
            let mut header = block.clone();
            header.items.clear();
            let others = block.items.iter();
            let others = others.filter(|member| !matches!(member, syn::ImplItem::Fn(_)));
            header.items.extend(others.cloned());
            syn::Item::Impl(header)
        }
        syn::Item::Fn(_) | syn::Item::Mod(_) | syn::Item::Use(_) | syn::Item::Macro(_) => return,
        other => other.clone(),
    };
    inv.declarations.push(Declaration {
        item,
        path: facts::normalize_rel_path(scope.root, scope.path),
        module: scope.module.to_string(),
        target: scope.target.to_string(),
        is_test: scope.is_non_prod,
        selected: scope.selected,
    });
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
    facts::collect_ambient_static(&scope.fact_ctx(), item, &mut inv.ambient_statics);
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
            &scope.fact_ctx(),
            ident,
            kind,
            span,
            is_ffi,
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
            &scope.fact_ctx(),
            &ident,
            "fn",
            function_item.sig.span(),
            facts::is_ffi_item(&function_item.attrs, function_item.sig.abi.as_ref()),
            &mut inv.public_items,
        );
    }
    record_function(
        scope,
        &owner,
        FunctionSyntax {
            attrs: &function_item.attrs,
            sig: &function_item.sig,
            body: &function_item.block,
        },
        is_pub,
        scope.module_is_doc_hidden || facts::is_doc_hidden(&function_item.attrs),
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
    let child_public = scope.module_is_public && matches!(item.vis, syn::Visibility::Public(_));
    let child_doc_hidden = scope.module_is_doc_hidden || facts::is_doc_hidden(&item.attrs);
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
            module_is_public: child_public,
            module_is_doc_hidden: child_doc_hidden,
            ..*scope
        };
        scan_items_scoped(&child_scope, contents, inv, stack);
    } else {
        let file = facts::out_of_line_mod_file(scope.path, scope.module_dir, item);
        let cfg = FileScanConfig {
            root: scope.root,
            package: scope.package,
            target: scope.target,
            is_library: scope.is_library,
            is_bin: scope.is_bin,
            is_test: scope.is_test,
            is_non_prod: scope.is_non_prod,
            module_is_public: child_public,
            module_is_doc_hidden: child_doc_hidden,
            selected: selected(scope.root, &file, scope.selections),
            is_root: false,
            selections: scope.selections,
            features: scope.features,
            target_triple: scope.target_triple,
            allowed_macros: scope.allowed_macros,
        };
        scan_file(&cfg, &file, &child, None, inv, stack);
    }
}

fn scan_use(scope: &ScanScope<'_>, item: &syn::ItemUse, inv: &mut Inventory) {
    let mut paths = Vec::new();
    facts::use_paths(&item.tree, String::new(), &mut paths);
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

/// The syntax of one function, whichever kind of item declared it.
#[derive(Clone, Copy)]
struct FunctionSyntax<'a> {
    attrs: &'a [syn::Attribute],
    sig: &'a syn::Signature,
    body: &'a syn::Block,
}

fn record_function(
    scope: &ScanScope<'_>,
    owner: &str,
    syntax: FunctionSyntax<'_>,
    is_public: bool,
    is_doc_hidden: bool,
    inv: &mut Inventory,
) {
    let FunctionSyntax { sig, body, .. } = syntax;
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
    let ctx = scope.fact_ctx();
    facts::collect_block_ambient_statics(&ctx, body, &mut inv.ambient_statics);
    inv.functions
        .push(function(&ctx, owner, syntax, is_public, is_doc_hidden));
    collect_nested_functions(
        &ctx,
        &qualified,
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
            has_safety_comment: facts::has_safety_comment(scope.lines, loc.line, true),
            site: loc,
            is_test: scope.is_non_prod,
            selected: scope.selected,
        });
    }
    facts::collect_unsafe_blocks(&scope.fact_ctx(), qualified, body, &mut inv.unsafe_sites);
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
            has_safety_comment: facts::has_safety_comment(scope.lines, loc.line, true),
            site: loc,
            is_test: scope.is_non_prod,
            selected: scope.selected,
        });
    }
    facts::collect_trait_validator(scope.module, scope.selected, item, &mut inv.validators);
    let base_ty = facts::impl_base_ty(item);
    let impl_hidden = scope.module_is_doc_hidden || facts::is_doc_hidden(&item.attrs);
    let is_index_impl = item.trait_.as_ref().is_some_and(|(_, p, _)| {
        p.segments
            .last()
            .is_some_and(|s| s.ident == "Index" || s.ident == "IndexMut")
    });
    let mctx = ImplMethodCtx {
        owner: &owner,
        base_ty: &base_ty,
        is_inherent: item.trait_.is_none(),
        impl_hidden,
        is_index_impl,
        implements: item.trait_.as_ref().map(|(_, p, _)| facts::plain_path(p)),
        bounds: facts::trait_bounds(&item.generics),
    };
    for member in &item.items {
        if let syn::ImplItem::Fn(method) = member {
            scan_impl_method(scope, &mctx, method, inv);
        }
    }
}

struct ImplMethodCtx<'a> {
    owner: &'a str,
    base_ty: &'a str,
    is_inherent: bool,
    impl_hidden: bool,
    is_index_impl: bool,
    implements: Option<String>,
    bounds: Vec<(String, String)>,
}

fn scan_impl_method(
    scope: &ScanScope<'_>,
    mctx: &ImplMethodCtx<'_>,
    method: &syn::ImplItemFn,
    inv: &mut Inventory,
) {
    let ctx = scope.fact_ctx();
    facts::collect_feature_cfgs(&ctx, &method.attrs, false, &mut inv.feature_cfgs);
    if !active_source(scope, &method.attrs, method.span(), "method", inv) {
        return;
    }
    if mctx.is_inherent {
        facts::collect_method_validator(
            scope.module,
            mctx.base_ty,
            scope.selected,
            method,
            &mut inv.validators,
        );
    }
    facts::collect_allow_attrs(&ctx, &method.attrs, &mut inv.allow_attrs);
    let idx = inv.functions.len();
    record_function(
        scope,
        mctx.owner,
        FunctionSyntax {
            attrs: &method.attrs,
            sig: &method.sig,
            body: &method.block,
        },
        matches!(method.vis, syn::Visibility::Public(_)) && mctx.is_inherent,
        mctx.impl_hidden || facts::is_doc_hidden(&method.attrs),
        inv,
    );
    if let Some(pushed) = inv.functions.get_mut(idx) {
        pushed.is_index_impl = mctx.is_index_impl;
        pushed.is_trait_impl = !mctx.is_inherent;
        pushed.implements.clone_from(&mctx.implements);
        pushed.bounds.extend(mctx.bounds.iter().cloned());
    }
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
            has_safety_comment: facts::has_safety_comment(scope.lines, loc.line, true),
            site: loc,
            is_test: scope.is_non_prod,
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
        is_sealed: facts::is_sealed_trait(item),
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
            &scope.fact_ctx(),
            &method.attrs,
            false,
            &mut inv.feature_cfgs,
        );
        if !active_source(scope, &method.attrs, method.span(), "trait method", inv) {
            continue;
        }
        total_methods += 1;
        if let Some(body) = &method.default {
            record_function(
                scope,
                owner,
                FunctionSyntax {
                    attrs: &method.attrs,
                    sig: &method.sig,
                    body,
                },
                true,
                scope.module_is_doc_hidden || facts::is_doc_hidden(&method.attrs),
                inv,
            );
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
    let (status_field, bool_fields, option_fields) = collect_named_struct_fields(&item.fields);
    let pub_fields = facts::collect_pub_fields(scope.root, scope.path, &item.fields);
    inv.structs.push(StructFact {
        name,
        target: scope.target.to_string(),
        site: site(scope.root, scope.path, item.span()),
        is_public,
        is_externally_visible: is_public && scope.module_is_public,
        is_config_or_cli_dto: facts::is_config_or_builder_struct(&item.ident, &item.attrs),
        is_test: scope.is_non_prod,
        status_field,
        bool_fields,
        option_fields,
        pub_fields,
        module: scope.module.to_string(),
        selected: scope.selected,
    });
}

fn collect_named_struct_fields(fields: &syn::Fields) -> (Option<String>, Vec<String>, Vec<String>) {
    let mut status_field = None;
    let mut bool_fields = Vec::new();
    let mut option_fields = Vec::new();
    let syn::Fields::Named(named) = fields else {
        return (status_field, bool_fields, option_fields);
    };
    for field in &named.named {
        let Some(ident) = &field.ident else { continue };
        let name = ident.to_string();
        let ty = field.ty.to_token_stream().to_string();
        if matches!(name.as_str(), "status" | "state" | "phase") && ty == "String" {
            status_field = Some(name.clone());
        }
        if facts::is_bool_state_field_type(&field.ty) {
            bool_fields.push(name.clone());
        }
        if ty.starts_with("Option <") {
            option_fields.push(name);
        }
    }
    (status_field, bool_fields, option_fields)
}

fn scan_enum(scope: &ScanScope<'_>, item: &syn::ItemEnum, inv: &mut Inventory) {
    let ident = item.ident.to_string();
    register_named_item(scope, &item.vis, &ident, "enum", item.span(), inv);
    let mut variants = Vec::new();
    for variant in &item.variants {
        if active_source(scope, &variant.attrs, variant.span(), "enum variant", inv) {
            variants.push(variant.ident.to_string());
        } else if facts::cfg_active(
            &variant.attrs,
            scope.features,
            scope.target_triple,
            scope.is_test,
        )
        .is_err()
        {
            return;
        }
    }
    inv.enums.push(EnumFact {
        name: format!("{}::{ident}", scope.module),
        ident,
        module: scope.module.to_string(),
        target: scope.target.to_string(),
        package: scope.package.to_string(),
        site: site(scope.root, scope.path, item.span()),
        variants,
        is_public: matches!(item.vis, syn::Visibility::Public(_)),
        is_non_exhaustive: facts::has_non_exhaustive(&item.attrs),
        is_test: scope.is_non_prod,
        selected: scope.selected,
    });
}

fn scan_macro(
    scope: &ScanScope<'_>,
    item: &syn::ItemMacro,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    if let Some((name, attrs)) = facts::extract_cfg_wrapper_macro(item) {
        inv.cfg_wrapper_macros.insert(name, attrs);
        return;
    }
    let full_name = item
        .mac
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");
    let last = item.mac.path.segments.last().map(|s| s.ident.to_string());
    if matches!(last.as_deref(), Some("thread_local" | "lazy_static")) {
        inv.ambient_statics.push(AmbientStaticFact {
            owner: format!("{}::{}", scope.module, last.as_deref().unwrap_or("macro")),
            module: scope.module.to_string(),
            kind: format!("{}!", last.as_deref().unwrap_or("macro")),
            site: site(scope.root, scope.path, item.span()),
            is_library: scope.is_library,
            is_test: scope.is_non_prod,
            selected: scope.selected,
        });
        return;
    }
    if last.as_deref() == Some("cfg_if") {
        scan_cfg_if_macro(scope, item, inv, stack);
        return;
    }
    if let Some(attrs) = last
        .as_deref()
        .and_then(|name| inv.cfg_wrapper_macros.get(name).cloned())
    {
        scan_cfg_wrapper_macro(scope, item, &attrs, inv, stack);
        return;
    }
    if matches!(last.as_deref(), Some("compile_error"))
        || scope
            .allowed_macros
            .iter()
            .any(|allowed| allowed == &full_name || last.as_deref().is_some_and(|l| allowed == l))
    {
        return;
    }
    if scope.selected && !(item.ident.is_some() && item.mac.path.is_ident("macro_rules")) {
        record_macro_gap(scope, full_name, item.span(), inv);
    }
}

fn record_macro_gap(scope: &ScanScope<'_>, full_name: String, span: Span, inv: &mut Inventory) {
    let loc = site(scope.root, scope.path, span);
    let key = (loc.path.clone(), full_name);
    inv.macro_gaps
        .entry(key)
        .and_modify(|(existing, total)| {
            if (loc.line, loc.column) < (existing.line, existing.column) {
                *existing = loc.clone();
            }
            *total += 1;
        })
        .or_insert((loc, 1));
}

fn scan_cfg_if_macro(
    scope: &ScanScope<'_>,
    item: &syn::ItemMacro,
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    match facts::eval_cfg_if(
        &item.mac.tokens,
        scope.features,
        scope.target_triple,
        scope.is_test,
    ) {
        facts::CfgIfOutcome::Matched(items) => scan_items_scoped(scope, &items, inv, stack),
        facts::CfgIfOutcome::NoneMatched => {}
        facts::CfgIfOutcome::Unavailable(expr) => {
            if scope.selected {
                inv.diagnostics.push(Diagnostic::at(
                    "cfg-unavailable",
                    format!("cannot determine {expr} in cfg_if!"),
                    site(scope.root, scope.path, item.span()),
                ));
            }
        }
        facts::CfgIfOutcome::Unparsed => {
            if scope.selected {
                inv.diagnostics.push(Diagnostic::at(
                    "macro-unavailable",
                    "cfg_if! could not be parsed as item branches; source analysis is incomplete",
                    site(scope.root, scope.path, item.span()),
                ));
            }
        }
    }
}

fn scan_cfg_wrapper_macro(
    scope: &ScanScope<'_>,
    item: &syn::ItemMacro,
    attrs: &[syn::Attribute],
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    match facts::cfg_active(attrs, scope.features, scope.target_triple, scope.is_test) {
        Ok(true) => {
            if let Ok(parsed) = syn::parse2::<syn::File>(item.mac.tokens.clone()) {
                scan_items_scoped(scope, &parsed.items, inv, stack);
            }
        }
        Ok(false) => {}
        Err(expr) => {
            if scope.selected {
                inv.diagnostics.push(Diagnostic::at(
                    "cfg-unavailable",
                    format!("cannot determine {expr} for cfg wrapper macro"),
                    site(scope.root, scope.path, item.span()),
                ));
            }
        }
    }
}

pub(crate) fn module_directory(path: &Path, is_root: bool) -> PathBuf {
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

fn collect_nested_functions(
    ctx: &facts::FactContext<'_>,
    owner: &str,
    block: &syn::Block,
    output: &mut Vec<Function>,
    unsafe_sites: &mut Vec<UnsafeFact>,
) {
    let mut collector = NestedFunctions {
        ctx,
        owner: owner.to_string(),
        output,
        unsafe_sites,
    };
    collector.visit_block(block);
}

struct NestedFunctions<'a> {
    ctx: &'a facts::FactContext<'a>,
    owner: String,
    output: &'a mut Vec<Function>,
    unsafe_sites: &'a mut Vec<UnsafeFact>,
}

impl<'ast> Visit<'ast> for NestedFunctions<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let qualified = format!("{}::{}", self.owner, item.sig.ident);
        if let Some(unsafety) = item.sig.unsafety {
            let loc = site(self.ctx.root, self.ctx.path, unsafety.span);
            self.unsafe_sites.push(UnsafeFact {
                owner: qualified.clone(),
                module: self.ctx.module.to_string(),
                kind: "unsafe-fn",
                has_safety_comment: facts::has_safety_comment(self.ctx.lines, loc.line, true),
                site: loc,
                is_test: self.ctx.is_non_prod,
                selected: self.ctx.selected,
            });
        }
        facts::collect_unsafe_blocks(self.ctx, &qualified, &item.block, self.unsafe_sites);
        self.output.push(function(
            self.ctx,
            &self.owner,
            FunctionSyntax {
                attrs: &item.attrs,
                sig: &item.sig,
                body: &item.block,
            },
            false,
            false,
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
        facts::use_paths(&item.tree, String::new(), &mut paths);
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

fn function(
    ctx: &facts::FactContext<'_>,
    owner: &str,
    syntax: FunctionSyntax<'_>,
    is_public: bool,
    is_doc_hidden: bool,
) -> Function {
    let FunctionSyntax { attrs, sig, body } = syntax;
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
    let (param_types, return_type_paths) = signature_types(sig);
    Function {
        name: format!("{owner}::{}", sig.ident),
        module: ctx.module.to_string(),
        target: ctx.target.to_string(),
        site: site(ctx.root, ctx.path, sig.span()),
        end_line: body
            .stmts
            .last()
            .map_or(sig.span().end().line, |statement| {
                statement.span().end().line
            }),
        is_public,
        is_doc_hidden,
        is_index_impl: false,
        is_trait_impl: false,
        is_library: ctx.is_library,
        is_test: ctx.is_test || crate::source_test_facts::is_test_fn(attrs),
        is_async: sig.asyncness.is_some(),
        receiver_kind: facts::receiver_kind(sig),
        params,
        param_types,
        return_type_paths,
        inputs: named_inputs(sig),
        bounds: facts::trait_bounds(&sig.generics),
        implements: None,
        body: body.clone(),
        output: sig.output.clone(),
        doc: facts::doc_text(attrs),
        comments: facts::comments_between(
            ctx.lines,
            sig.span().start().line,
            body.span().end().line,
        ),
        selected: ctx.selected,
    }
}

fn named_inputs(sig: &syn::Signature) -> Vec<(String, syn::Type)> {
    let named = sig.inputs.iter().filter_map(|arg| match arg {
        syn::FnArg::Typed(pat) => match &*pat.pat {
            syn::Pat::Ident(name) => Some((name.ident.to_string(), (*pat.ty).clone())),
            _ => None,
        },
        syn::FnArg::Receiver(_) => None,
    });
    named.collect()
}

/// Type paths named by the parameters and by the return type.
fn signature_types(sig: &syn::Signature) -> (Vec<String>, Vec<String>) {
    let mut params = Vec::new();
    for arg in &sig.inputs {
        if let syn::FnArg::Typed(pat) = arg {
            params.extend(facts::extract_type_paths(&pat.ty));
        }
    }
    let output = match &sig.output {
        syn::ReturnType::Default => Vec::new(),
        syn::ReturnType::Type(_, ty) => facts::extract_type_paths(ty),
    };
    (params, output)
}

fn site(root: &Path, path: &Path, span: Span) -> Site {
    facts::site(root, path, span)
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
