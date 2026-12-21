use crate::model::{Diagnostic, Function, Import, Module, Site, StructFact};
use proc_macro2::Span;
use quote::ToTokens;
use rayon::prelude::*;
use serde_json::Value;
use std::collections::BTreeSet;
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
    pub diagnostics: Vec<Diagnostic>,
    pub packages: Vec<Package>,
    pub target_kinds: BTreeSet<String>,
}

#[derive(Clone)]
pub struct Package {
    pub name: String,
    pub dependencies: Vec<Dependency>,
    pub selected: bool,
}

#[derive(Clone)]
pub struct Dependency {
    pub name: String,
    pub rename: Option<String>,
    pub kind: String,
    pub optional: bool,
    pub target: Option<String>,
    pub site: Option<Site>,
}

struct ScanTarget {
    path: PathBuf,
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
    let mut inventory = Inventory::default();
    let members: BTreeSet<&str> = metadata
        .get("workspace_members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut visited = BTreeSet::new();
    let mut targets = Vec::new();
    for package in metadata
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = package.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !members.contains(id) {
            continue;
        }
        let Some(name) = package.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(manifest) = package.get("manifest_path").and_then(Value::as_str) else {
            continue;
        };
        let manifest_path = Path::new(manifest);
        let manifest_content = match std::fs::read_to_string(manifest_path) {
            Ok(content) => Some(content),
            Err(error) => {
                inventory.diagnostics.push(Diagnostic::new(
                    "manifest-read",
                    error.to_string(),
                    Some(
                        manifest_path
                            .strip_prefix(root)
                            .unwrap_or(manifest_path)
                            .to_string_lossy()
                            .to_string(),
                    ),
                ));
                None
            }
        };
        let resolved_features: Vec<String> = metadata
            .get("resolve")
            .and_then(|r| r.get("nodes"))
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
            .collect();
        let active_features = if resolved_features.is_empty() {
            features
        } else {
            &resolved_features
        };
        let dependencies = package
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|d| {
                Some(Dependency {
                    name: d.get("name")?.as_str()?.to_string(),
                    rename: d.get("rename").and_then(Value::as_str).map(str::to_string),
                    kind: d
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("normal")
                        .to_string(),
                    optional: d.get("optional").and_then(Value::as_bool).unwrap_or(false),
                    target: d.get("target").and_then(Value::as_str).map(str::to_string),
                    site: manifest_content.as_deref().and_then(|content| {
                        manifest_site(
                            root,
                            manifest_path,
                            content,
                            d.get("rename")
                                .and_then(Value::as_str)
                                .or_else(|| d.get("name").and_then(Value::as_str))?,
                        )
                    }),
                })
            })
            .collect();
        inventory.packages.push(Package {
            name: name.to_string(),
            dependencies,
            selected: selections.is_empty()
                || selections.iter().any(|selection| {
                    let package_dir = Path::new(manifest).parent().unwrap_or(root);
                    selection.starts_with(package_dir) || package_dir.starts_with(selection)
                }),
        });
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
            if !kinds.iter().any(|k| {
                matches!(
                    *k,
                    "lib" | "rlib" | "dylib" | "proc-macro" | "bin" | "test" | "example" | "bench"
                )
            }) {
                continue;
            }
            let target_name = target
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(name)
                .replace('-', "_");
            let path = PathBuf::from(src);
            let key = format!("{}:{target_name}", path.display());
            if !visited.insert(key) {
                continue;
            }
            let selected = selected(root, &path, selections);
            let is_library = kinds
                .iter()
                .any(|kind| matches!(*kind, "lib" | "rlib" | "dylib" | "proc-macro"));
            if selected {
                inventory
                    .target_kinds
                    .extend(kinds.iter().map(|kind| (*kind).to_string()));
            }
            targets.push(ScanTarget {
                path,
                name: target_name.clone(),
                key: format!("{id}:{}:{target_name}", kinds.join("+")),
                is_library,
                is_test: kinds.contains(&"test"),
                selected,
                features: active_features.to_vec(),
            });
        }
    }
    let read_one = |target: &ScanTarget| std::fs::read_to_string(&target.path);
    let reads: Vec<std::io::Result<String>> = if jobs <= 1 {
        targets.iter().map(read_one).collect()
    } else {
        match rayon::ThreadPoolBuilder::new().num_threads(jobs).build() {
            Ok(pool) => pool.install(|| targets.par_iter().map(read_one).collect()),
            Err(error) => {
                inventory
                    .diagnostics
                    .push(Diagnostic::new("worker-pool", error.to_string(), None));
                targets.iter().map(read_one).collect()
            }
        }
    };
    for (target, content) in targets.iter().zip(reads) {
        let mut local = Inventory::default();
        scan_file(
            root,
            &target.path,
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
        inventory.diagnostics.append(&mut local.diagnostics);
    }
    inventory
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

#[allow(clippy::too_many_arguments)]
fn scan_file(
    root: &Path,
    path: &Path,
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
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    inv.modules.push(Module {
        name: module.to_string(),
        target: target.to_string(),
        path: path.to_path_buf(),
        selected: selected_flag,
    });
    let content = match preloaded.unwrap_or_else(|| std::fs::read_to_string(path)) {
        Ok(c) => c,
        Err(e) => {
            if selected_flag {
                inv.diagnostics.push(Diagnostic::new(
                    "source-read",
                    e.to_string(),
                    Some(relative),
                ));
            }
            stack.remove(path);
            return;
        }
    };
    let ast = match syn::parse_file(&content) {
        Ok(a) => a,
        Err(e) => {
            if selected_flag {
                inv.diagnostics.push(Diagnostic::new(
                    "source-parse",
                    e.to_string(),
                    Some(relative),
                ));
            }
            stack.remove(path);
            return;
        }
    };
    let module_dir = module_directory(path, is_root);
    scan_items(
        root,
        path,
        &module_dir,
        module,
        target,
        is_library,
        is_test,
        selected_flag,
        selections,
        features,
        target_triple,
        &ast.items,
        inv,
        stack,
    );
    stack.remove(path);
}

#[allow(clippy::too_many_arguments)]
fn scan_items(
    root: &Path,
    path: &Path,
    module_dir: &Path,
    module: &str,
    target: &str,
    is_library: bool,
    is_test: bool,
    selected_flag: bool,
    selections: &[PathBuf],
    features: &[String],
    target_triple: &str,
    items: &[syn::Item],
    inv: &mut Inventory,
    stack: &mut BTreeSet<PathBuf>,
) {
    for item in items {
        match cfg_active(item_attrs(item), features, target_triple, is_test) {
            Some(true) => {}
            Some(false) => continue,
            None => {
                if selected_flag {
                    inv.diagnostics.push(Diagnostic::new(
                        "cfg-unavailable",
                        "cannot determine cfg for this item",
                        Some(site(root, path, item.span()).path),
                    ));
                }
                continue;
            }
        }
        match item {
            syn::Item::Mod(m) => {
                let child = format!("{module}::{}", m.ident);
                inv.symbols.insert((target.to_string(), child.clone()));
                if let Some((_, contents)) = &m.content {
                    inv.modules.push(Module {
                        name: child.clone(),
                        target: target.to_string(),
                        path: path.to_path_buf(),
                        selected: selected_flag,
                    });
                    scan_items(
                        root,
                        path,
                        &module_dir.join(m.ident.to_string()),
                        &child,
                        target,
                        is_library,
                        is_test,
                        selected_flag,
                        selections,
                        features,
                        target_triple,
                        contents,
                        inv,
                        stack,
                    );
                } else {
                    let file = module_file(path, module_dir, m);
                    let child_selected = selected(root, &file, selections);
                    scan_file(
                        root,
                        &file,
                        &child,
                        target,
                        is_library,
                        is_test,
                        child_selected,
                        selections,
                        features,
                        target_triple,
                        false,
                        None,
                        inv,
                        stack,
                    );
                }
            }
            syn::Item::Use(u) => {
                let mut paths = Vec::new();
                use_paths(&u.tree, String::new(), &mut paths);
                for (raw, alias) in paths {
                    inv.imports.push(Import {
                        from: module.to_string(),
                        target: target.to_string(),
                        raw,
                        alias,
                        public: matches!(u.vis, syn::Visibility::Public(_)),
                        module_level: true,
                        site: site(root, path, u.span()),
                        selected: selected_flag,
                    });
                }
            }
            syn::Item::Fn(f) => {
                inv.symbols
                    .insert((target.to_string(), format!("{module}::{}", f.sig.ident)));
                collect_block_imports(
                    root,
                    path,
                    module,
                    target,
                    selected_flag,
                    &f.block,
                    &mut inv.imports,
                );
                inv.functions.push(function(
                    root,
                    path,
                    module,
                    &f.sig,
                    &f.block,
                    matches!(f.vis, syn::Visibility::Public(_)),
                    is_library,
                    is_test,
                    selected_flag,
                ));
                collect_nested_functions(
                    root,
                    path,
                    &format!("{module}::{}", f.sig.ident),
                    is_library,
                    is_test,
                    selected_flag,
                    &f.block,
                    &mut inv.functions,
                );
            }
            syn::Item::Impl(implementation) => {
                let owner = implementation
                    .self_ty
                    .to_token_stream()
                    .to_string()
                    .replace(' ', "");
                for impl_item in &implementation.items {
                    if let syn::ImplItem::Fn(f) = impl_item {
                        match cfg_active(&f.attrs, features, target_triple, is_test) {
                            Some(true) => {}
                            Some(false) => continue,
                            None => {
                                if selected_flag {
                                    inv.diagnostics.push(Diagnostic::new(
                                        "cfg-unavailable",
                                        "cannot determine cfg for this method",
                                        Some(site(root, path, f.span()).path),
                                    ));
                                }
                                continue;
                            }
                        }
                        collect_block_imports(
                            root,
                            path,
                            module,
                            target,
                            selected_flag,
                            &f.block,
                            &mut inv.imports,
                        );
                        inv.functions.push(function(
                            root,
                            path,
                            &format!("{module}::{owner}"),
                            &f.sig,
                            &f.block,
                            matches!(f.vis, syn::Visibility::Public(_))
                                && implementation.trait_.is_none(),
                            is_library,
                            is_test,
                            selected_flag,
                        ));
                        collect_nested_functions(
                            root,
                            path,
                            &format!("{module}::{owner}::{}", f.sig.ident),
                            is_library,
                            is_test,
                            selected_flag,
                            &f.block,
                            &mut inv.functions,
                        );
                    }
                }
            }
            syn::Item::Trait(t) => {
                inv.symbols
                    .insert((target.to_string(), format!("{module}::{}", t.ident)));
                for trait_item in &t.items {
                    if let syn::TraitItem::Fn(f) = trait_item
                        && let Some(body) = &f.default
                    {
                        match cfg_active(&f.attrs, features, target_triple, is_test) {
                            Some(true) => {}
                            Some(false) => continue,
                            None => {
                                if selected_flag {
                                    inv.diagnostics.push(Diagnostic::new(
                                        "cfg-unavailable",
                                        "cannot determine cfg for this trait method",
                                        Some(site(root, path, f.span()).path),
                                    ));
                                }
                                continue;
                            }
                        }
                        collect_block_imports(
                            root,
                            path,
                            module,
                            target,
                            selected_flag,
                            body,
                            &mut inv.imports,
                        );
                        inv.functions.push(function(
                            root,
                            path,
                            &format!("{module}::{}", t.ident),
                            &f.sig,
                            body,
                            true,
                            is_library,
                            is_test,
                            selected_flag,
                        ));
                        collect_nested_functions(
                            root,
                            path,
                            &format!("{module}::{}::{}", t.ident, f.sig.ident),
                            is_library,
                            is_test,
                            selected_flag,
                            body,
                            &mut inv.functions,
                        );
                    }
                }
            }
            syn::Item::Struct(s) => {
                inv.symbols
                    .insert((target.to_string(), format!("{module}::{}", s.ident)));
                let mut status_field = None;
                let mut option_fields = Vec::new();
                if let syn::Fields::Named(fields) = &s.fields {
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
                inv.structs.push(StructFact {
                    name: format!("{module}::{}", s.ident),
                    site: site(root, path, s.span()),
                    status_field,
                    option_fields,
                    module: module.to_string(),
                    selected: selected_flag,
                });
            }
            syn::Item::Enum(e) => {
                inv.symbols
                    .insert((target.to_string(), format!("{module}::{}", e.ident)));
            }
            syn::Item::Const(c) => {
                inv.symbols
                    .insert((target.to_string(), format!("{module}::{}", c.ident)));
            }
            syn::Item::Type(t) => {
                inv.symbols
                    .insert((target.to_string(), format!("{module}::{}", t.ident)));
            }
            syn::Item::Macro(m) => {
                if selected_flag {
                    inv.diagnostics.push(Diagnostic::new("macro-unavailable", "module-level macro may define imports or declarations; source analysis is incomplete", Some(site(root, path, m.span()).path)));
                }
            }
            _ => {}
        }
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
    owner: &str,
    is_library: bool,
    is_test: bool,
    selected: bool,
    block: &syn::Block,
    output: &mut Vec<Function>,
) {
    let mut collector = NestedFunctions {
        root,
        path,
        owner: owner.to_string(),
        is_library,
        is_test,
        selected,
        output,
    };
    collector.visit_block(block);
}

struct NestedFunctions<'a> {
    root: &'a Path,
    path: &'a Path,
    owner: String,
    is_library: bool,
    is_test: bool,
    selected: bool,
    output: &'a mut Vec<Function>,
}

impl<'ast> Visit<'ast> for NestedFunctions<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.output.push(function(
            self.root,
            self.path,
            &self.owner,
            &item.sig,
            &item.block,
            false,
            self.is_library,
            self.is_test,
            self.selected,
        ));
        let child_owner = format!("{}::{}", self.owner, item.sig.ident);
        let previous = std::mem::replace(&mut self.owner, child_owner);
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
    Function {
        name: format!("{module}::{}", sig.ident),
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
        params,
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
        syn::Item::Macro(v) => &v.attrs,
        _ => &[],
    }
}
