use crate::model::{
    AllowAttrFact, AmbientStaticFact, ExclusiveFeatureGuard, FeatureCfgFact, PubField,
    PublicItemFact, Site, TestHazardFact, UnsafeFact, ValidatorFact,
};
use proc_macro2::Span;
use quote::ToTokens;
use std::collections::BTreeSet;
use std::path::Path;
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::visit::Visit;

pub(crate) fn site(root: &Path, path: &Path, span: Span) -> Site {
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

pub(crate) fn has_safety_comment(lines: &[&str], line: usize) -> bool {
    if line == 0 || lines.is_empty() {
        return false;
    }
    let idx = line.saturating_sub(1).min(lines.len() - 1);
    if lines[idx].contains("SAFETY:") {
        return true;
    }
    let start = idx.saturating_sub(4);
    for cursor in (start..idx).rev() {
        let trimmed = lines[cursor].trim();
        if trimmed.contains("SAFETY:") {
            return true;
        }
        if !trimmed.is_empty()
            && !trimmed.starts_with("//")
            && !trimmed.starts_with("/*")
            && !trimmed.starts_with('*')
            && !trimmed.starts_with("#[")
        {
            break;
        }
    }
    false
}

pub(crate) fn extract_type_paths(ty: &syn::Type) -> Vec<String> {
    let mut visitor = TypePathCollector::default();
    visitor.visit_type(ty);
    visitor.paths
}

#[derive(Default)]
struct TypePathCollector {
    paths: Vec<String>,
}

impl<'ast> Visit<'ast> for TypePathCollector {
    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        let path = node
            .path
            .segments
            .iter()
            .map(|seg| seg.ident.to_string())
            .collect::<Vec<_>>()
            .join("::");
        if !path.is_empty() {
            self.paths.push(path);
        }
        syn::visit::visit_type_path(self, node);
    }
}

pub(crate) fn collect_pub_fields(root: &Path, path: &Path, fields: &syn::Fields) -> Vec<PubField> {
    let mut out = Vec::new();
    match fields {
        syn::Fields::Named(named) => {
            for field in &named.named {
                if matches!(field.vis, syn::Visibility::Public(_))
                    && let Some(ident) = &field.ident
                {
                    out.push(PubField {
                        name: ident.to_string(),
                        type_paths: extract_type_paths(&field.ty),
                        site: site(root, path, field.span()),
                    });
                }
            }
        }
        syn::Fields::Unnamed(unnamed) => {
            for (index, field) in unnamed.unnamed.iter().enumerate() {
                if matches!(field.vis, syn::Visibility::Public(_)) {
                    out.push(PubField {
                        name: index.to_string(),
                        type_paths: extract_type_paths(&field.ty),
                        site: site(root, path, field.span()),
                    });
                }
            }
        }
        syn::Fields::Unit => {}
    }
    out
}

pub(crate) fn impl_base_ty(item: &syn::ItemImpl) -> String {
    let raw_ty = item.self_ty.to_token_stream().to_string().replace(' ', "");
    raw_ty.split('<').next().unwrap_or(&raw_ty).to_string()
}

pub(crate) fn collect_trait_validator(
    module: &str,
    selected: bool,
    item: &syn::ItemImpl,
    out: &mut Vec<ValidatorFact>,
) {
    let Some((_, trait_path, _)) = &item.trait_ else {
        return;
    };
    if trait_path
        .segments
        .last()
        .is_some_and(|seg| seg.ident == "TryFrom" || seg.ident == "FromStr")
    {
        let base_ty = impl_base_ty(item);
        out.push(ValidatorFact {
            struct_name: format!("{module}::{base_ty}"),
            module: module.to_string(),
            method_name: trait_path
                .segments
                .last()
                .map_or_else(|| "try_from".to_string(), |s| s.ident.to_string()),
            selected,
        });
    }
}

pub(crate) fn collect_method_validator(
    module: &str,
    base_ty: &str,
    selected: bool,
    method: &syn::ImplItemFn,
    out: &mut Vec<ValidatorFact>,
) {
    let ident = method.sig.ident.to_string();
    let has_receiver = method
        .sig
        .inputs
        .iter()
        .any(|arg| matches!(arg, syn::FnArg::Receiver(_)));
    if matches!(ident.as_str(), "validate" | "check_invariants")
        || (!has_receiver && returns_fallible_self(&method.sig.output, base_ty))
    {
        out.push(ValidatorFact {
            struct_name: format!("{module}::{base_ty}"),
            module: module.to_string(),
            method_name: ident,
            selected,
        });
    }
}

fn returns_fallible_self(output: &syn::ReturnType, struct_ident: &str) -> bool {
    let syn::ReturnType::Type(_, ty) = output else {
        return false;
    };
    let syn::Type::Path(path) = &**ty else {
        return false;
    };
    let Some(last) = path.path.segments.last() else {
        return false;
    };
    if last.ident != "Result" && last.ident != "Option" {
        return false;
    }
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return false;
    };
    let Some(syn::GenericArgument::Type(first)) = args.args.first() else {
        return false;
    };
    let rendered = first.to_token_stream().to_string().replace(' ', "");
    let head = rendered.split('<').next().unwrap_or(&rendered);
    head == "Self" || head == struct_ident
}

pub(crate) fn is_ffi_item(attrs: &[syn::Attribute], abi: Option<&syn::Abi>) -> bool {
    if abi.is_some() {
        return true;
    }
    attrs.iter().any(|attr| {
        attr.path().is_ident("no_mangle")
            || attr.path().is_ident("export_name")
            || attr
                .meta
                .to_token_stream()
                .to_string()
                .contains("no_mangle")
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_public_item(
    root: &Path,
    path: &Path,
    module: &str,
    target: &str,
    name: &str,
    kind: &'static str,
    span: Span,
    is_library: bool,
    is_test: bool,
    is_ffi: bool,
    selected: bool,
    out: &mut Vec<PublicItemFact>,
) {
    out.push(PublicItemFact {
        name: format!("{module}::{name}"),
        module: module.to_string(),
        target: target.to_string(),
        kind,
        site: site(root, path, span),
        is_library,
        is_test,
        is_ffi,
        selected,
    });
}

pub(crate) fn collect_allow_attrs(
    root: &Path,
    path: &Path,
    module: &str,
    attrs: &[syn::Attribute],
    is_test: bool,
    selected: bool,
    out: &mut Vec<AllowAttrFact>,
) {
    for attr in attrs {
        if attr.path().is_ident("allow") {
            out.push(AllowAttrFact {
                module: module.to_string(),
                site: site(root, path, attr.span()),
                is_test,
                selected,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_feature_cfgs(
    root: &Path,
    path: &Path,
    package: &str,
    module: &str,
    attrs: &[syn::Attribute],
    selected: bool,
    out: &mut Vec<FeatureCfgFact>,
) {
    for attr in attrs {
        if !attr.path().is_ident("cfg") {
            continue;
        }
        let syn::Meta::List(list) = &attr.meta else {
            continue;
        };
        let Ok(expr) = syn::parse2::<syn::Meta>(list.tokens.clone()) else {
            continue;
        };
        let loc = site(root, path, attr.span());
        walk_feature_cfg(&expr, false, package, module, &loc, selected, out);
    }
}

fn walk_feature_cfg(
    meta: &syn::Meta,
    negated: bool,
    package: &str,
    module: &str,
    loc: &Site,
    selected: bool,
    out: &mut Vec<FeatureCfgFact>,
) {
    match meta {
        syn::Meta::NameValue(nv) if nv.path.is_ident("feature") => {
            if let syn::Expr::Lit(lit) = &nv.value
                && let syn::Lit::Str(name) = &lit.lit
            {
                out.push(FeatureCfgFact {
                    package: package.to_string(),
                    module: module.to_string(),
                    feature: name.value(),
                    negated,
                    site: loc.clone(),
                    selected,
                });
            }
        }
        syn::Meta::List(list) => {
            let Ok(nested) =
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                    .parse2(list.tokens.clone())
            else {
                return;
            };
            let next_negated = if list.path.is_ident("not") {
                !negated
            } else {
                negated
            };
            for item in &nested {
                walk_feature_cfg(item, next_negated, package, module, loc, selected, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_exclusive_compile_error(
    root: &Path,
    path: &Path,
    module: &str,
    item: &syn::ItemMacro,
    selected: bool,
    out: &mut Vec<ExclusiveFeatureGuard>,
) {
    if item
        .mac
        .path
        .segments
        .last()
        .is_none_or(|seg| seg.ident != "compile_error")
    {
        return;
    }
    let mut positive_features = BTreeSet::new();
    for attr in &item.attrs {
        if !attr.path().is_ident("cfg") {
            continue;
        }
        let syn::Meta::List(list) = &attr.meta else {
            continue;
        };
        let Ok(expr) = syn::parse2::<syn::Meta>(list.tokens.clone()) else {
            continue;
        };
        collect_all_positive_features(&expr, &mut positive_features);
    }
    if positive_features.len() >= 2 {
        out.push(ExclusiveFeatureGuard {
            module: module.to_string(),
            features: positive_features.into_iter().collect(),
            site: site(root, path, item.span()),
            selected,
        });
    }
}

fn collect_all_positive_features(meta: &syn::Meta, out: &mut BTreeSet<String>) {
    let syn::Meta::List(list) = meta else {
        return;
    };
    if !list.path.is_ident("all") {
        return;
    }
    let Ok(nested) = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(list.tokens.clone())
    else {
        return;
    };
    for item in &nested {
        if let syn::Meta::NameValue(nv) = item
            && nv.path.is_ident("feature")
            && let syn::Expr::Lit(lit) = &nv.value
            && let syn::Lit::Str(name) = &lit.lit
        {
            out.insert(name.value());
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_unsafe_blocks(
    root: &Path,
    path: &Path,
    lines: &[&str],
    module: &str,
    owner: &str,
    is_test: bool,
    selected: bool,
    block: &syn::Block,
    out: &mut Vec<UnsafeFact>,
) {
    let mut visitor = UnsafeBlockCollector {
        root,
        path,
        lines,
        module,
        owner,
        is_test,
        selected,
        out,
    };
    visitor.visit_block(block);
}

struct UnsafeBlockCollector<'a> {
    root: &'a Path,
    path: &'a Path,
    lines: &'a [&'a str],
    module: &'a str,
    owner: &'a str,
    is_test: bool,
    selected: bool,
    out: &'a mut Vec<UnsafeFact>,
}

impl<'ast> Visit<'ast> for UnsafeBlockCollector<'_> {
    fn visit_expr_unsafe(&mut self, node: &'ast syn::ExprUnsafe) {
        let loc = site(self.root, self.path, node.unsafe_token.span);
        self.out.push(UnsafeFact {
            owner: self.owner.to_string(),
            module: self.module.to_string(),
            kind: "unsafe-block",
            has_safety_comment: has_safety_comment(self.lines, loc.line),
            site: loc,
            is_test: self.is_test,
            selected: self.selected,
        });
        syn::visit::visit_expr_unsafe(self, node);
    }

    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
}

pub(crate) fn is_mutable_static_type(ty: &syn::Type) -> Option<String> {
    let paths = extract_type_paths(ty);
    for p in paths {
        let last = p.rsplit("::").next().unwrap_or(&p);
        if matches!(
            last,
            "OnceLock" | "LazyLock" | "Mutex" | "RwLock" | "RefCell"
        ) || last.starts_with("Atomic")
        {
            return Some(last.to_string());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_ambient_static(
    root: &Path,
    path: &Path,
    module: &str,
    item: &syn::ItemStatic,
    is_library: bool,
    is_test: bool,
    selected: bool,
    out: &mut Vec<AmbientStaticFact>,
) {
    let kind = if matches!(item.mutability, syn::StaticMutability::Mut(_)) {
        Some("static mut".to_string())
    } else {
        is_mutable_static_type(&item.ty).map(|ty| format!("static {ty}"))
    };
    if let Some(kind) = kind {
        out.push(AmbientStaticFact {
            owner: format!("{module}::{}", item.ident),
            module: module.to_string(),
            kind,
            site: site(root, path, item.span()),
            is_library,
            is_test,
            selected,
        });
    }
}

pub(crate) fn has_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return false;
        };
        syn::parse2::<syn::Meta>(list.tokens.clone()).is_ok_and(|meta| meta_requires_test(&meta))
    })
}

fn meta_requires_test(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(p) => p.is_ident("test"),
        syn::Meta::List(list) if list.path.is_ident("all") => {
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
                .is_ok_and(|nested| nested.iter().any(meta_requires_test))
        }
        _ => false,
    }
}

pub(crate) fn collect_test_hazards_items(
    root: &Path,
    path: &Path,
    module_dir: &Path,
    module: &str,
    items: &[syn::Item],
    selected: bool,
    out: &mut Vec<TestHazardFact>,
) {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                let child = format!("{module}::{}", m.ident);
                if let Some((_, content)) = &m.content {
                    let child_dir = module_dir.join(m.ident.to_string());
                    collect_test_hazards_items(
                        root, path, &child_dir, &child, content, selected, out,
                    );
                } else {
                    let file = out_of_line_mod_file(path, module_dir, m);
                    if let Ok(text) = std::fs::read_to_string(&file)
                        && let Ok(ast) = syn::parse_file(&text)
                    {
                        let child_dir = file
                            .parent()
                            .unwrap_or(module_dir)
                            .join(m.ident.to_string());
                        collect_test_hazards_items(
                            root, &file, &child_dir, &child, &ast.items, selected, out,
                        );
                    }
                }
            }
            syn::Item::Fn(func) => {
                let owner = format!("{module}::{}", func.sig.ident);
                check_ignore_attr(root, path, module, &owner, &func.attrs, selected, out);
                collect_test_hazards_block(root, path, module, &owner, &func.block, selected, out);
            }
            syn::Item::Static(st) => {
                let is_mut = matches!(st.mutability, syn::StaticMutability::Mut(_))
                    || is_mutable_static_type(&st.ty).is_some();
                if is_mut {
                    out.push(TestHazardFact {
                        owner: format!("{module}::{}", st.ident),
                        module: module.to_string(),
                        hazard_kind: "shared-mutable-static",
                        detail: format!("static {}", st.ident),
                        site: site(root, path, st.span()),
                        selected,
                    });
                }
            }
            _ => {}
        }
    }
}

fn out_of_line_mod_file(path: &Path, base: &Path, item: &syn::ItemMod) -> std::path::PathBuf {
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

fn check_ignore_attr(
    root: &Path,
    path: &Path,
    module: &str,
    owner: &str,
    attrs: &[syn::Attribute],
    selected: bool,
    out: &mut Vec<TestHazardFact>,
) {
    for attr in attrs {
        if attr.path().is_ident("ignore") && matches!(attr.meta, syn::Meta::Path(_)) {
            out.push(TestHazardFact {
                owner: owner.to_string(),
                module: module.to_string(),
                hazard_kind: "unexplained-ignore",
                detail: "#[ignore] without reason".to_string(),
                site: site(root, path, attr.span()),
                selected,
            });
        }
    }
}

pub(crate) fn collect_test_hazards_block(
    root: &Path,
    path: &Path,
    module: &str,
    owner: &str,
    block: &syn::Block,
    selected: bool,
    out: &mut Vec<TestHazardFact>,
) {
    let mut visitor = TestBlockHazardCollector {
        root,
        path,
        module,
        owner,
        selected,
        out,
    };
    visitor.visit_block(block);
}

struct TestBlockHazardCollector<'a> {
    root: &'a Path,
    path: &'a Path,
    module: &'a str,
    owner: &'a str,
    selected: bool,
    out: &'a mut Vec<TestHazardFact>,
}

impl<'ast> Visit<'ast> for TestBlockHazardCollector<'_> {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func {
            let rendered = p.path.to_token_stream().to_string().replace(' ', "");
            if rendered == "std::env::set_var"
                || rendered == "env::set_var"
                || rendered == "std::env::remove_var"
                || rendered == "env::remove_var"
            {
                self.out.push(TestHazardFact {
                    owner: self.owner.to_string(),
                    module: self.module.to_string(),
                    hazard_kind: "env-mutation",
                    detail: rendered,
                    site: site(self.root, self.path, node.span()),
                    selected: self.selected,
                });
            } else if rendered == "std::env::set_current_dir" || rendered == "env::set_current_dir"
            {
                self.out.push(TestHazardFact {
                    owner: self.owner.to_string(),
                    module: self.module.to_string(),
                    hazard_kind: "cwd-mutation",
                    detail: rendered,
                    site: site(self.root, self.path, node.span()),
                    selected: self.selected,
                });
            }
        }
        syn::visit::visit_expr_call(self, node);
    }

    fn visit_expr_lit(&mut self, node: &'ast syn::ExprLit) {
        if let syn::Lit::Str(s) = &node.lit {
            let val = s.value();
            if val == "/tmp" || val.starts_with("/tmp/") {
                self.out.push(TestHazardFact {
                    owner: self.owner.to_string(),
                    module: self.module.to_string(),
                    hazard_kind: "hardcoded-tmp-path",
                    detail: val,
                    site: site(self.root, self.path, node.span()),
                    selected: self.selected,
                });
            }
        }
        syn::visit::visit_expr_lit(self, node);
    }

    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        if matches!(node.mutability, syn::StaticMutability::Mut(_))
            || is_mutable_static_type(&node.ty).is_some()
        {
            self.out.push(TestHazardFact {
                owner: self.owner.to_string(),
                module: self.module.to_string(),
                hazard_kind: "shared-mutable-static",
                detail: format!("static {}", node.ident),
                site: site(self.root, self.path, node.span()),
                selected: self.selected,
            });
        }
        syn::visit::visit_item_static(self, node);
    }
}

pub(crate) fn workspace_inherited_deps(content: Option<&str>) -> BTreeSet<String> {
    let mut inherited = BTreeSet::new();
    let Some(text) = content else {
        return inherited;
    };
    let Ok(doc) = toml::from_str::<toml::Value>(text) else {
        return inherited;
    };
    collect_dep_sections(&doc, &mut inherited);
    if let Some(targets) = doc.get("target").and_then(toml::Value::as_table) {
        for target_cfg in targets.values() {
            collect_dep_sections(target_cfg, &mut inherited);
        }
    }
    inherited
}

fn collect_dep_sections(table_host: &toml::Value, out: &mut BTreeSet<String>) {
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(table) = table_host.get(section).and_then(toml::Value::as_table) {
            collect_workspace_true(table, out);
        }
    }
}

fn collect_workspace_true(table: &toml::map::Map<String, toml::Value>, out: &mut BTreeSet<String>) {
    for (key, value) in table {
        if let Some(dep) = value.as_table()
            && dep.get("workspace").and_then(toml::Value::as_bool) == Some(true)
        {
            let pkg = dep
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(key);
            out.insert(pkg.to_string());
        }
    }
}

pub(crate) fn workspace_root_dependencies(root: &Path) -> BTreeSet<String> {
    let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) else {
        return BTreeSet::new();
    };
    let Ok(doc) = toml::from_str::<toml::Value>(&text) else {
        return BTreeSet::new();
    };
    let Some(table) = doc
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(toml::Value::as_table)
    else {
        return BTreeSet::new();
    };
    let mut deps = BTreeSet::new();
    for (key, value) in table {
        let pkg = value
            .as_table()
            .and_then(|t| t.get("package"))
            .and_then(toml::Value::as_str)
            .unwrap_or(key);
        deps.insert(pkg.to_string());
    }
    deps
}
