use crate::model::{
    AllowAttrFact, AmbientStaticFact, Comment, CrateAllowFact, ExclusiveFeatureGuard,
    FeatureCfgFact, PubField, PublicItemFact, Site, TestHazardFact, UnsafeFact, ValidatorFact,
};
use proc_macro2::Span;
use quote::ToTokens;
use std::collections::BTreeSet;
use std::path::Path;
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::visit::Visit;

#[derive(Clone, Copy)]
pub(crate) struct FactContext<'a> {
    pub root: &'a Path,
    pub path: &'a Path,
    pub package: &'a str,
    pub module: &'a str,
    pub target: &'a str,
    pub is_library: bool,
    pub is_bin: bool,
    pub is_test: bool,
    pub is_non_prod: bool,
    pub selected: bool,
    pub features: &'a [String],
    pub target_triple: &'a str,
    pub lines: &'a [&'a str],
}

pub(crate) fn normalize_rel_path(root: &Path, path: &Path) -> String {
    let mut normalized = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
        .strip_prefix(root)
        .unwrap_or(&normalized)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn site(root: &Path, path: &Path, span: Span) -> Site {
    let start = span.start();
    Site {
        path: normalize_rel_path(root, path),
        line: start.line,
        column: start.column + 1,
    }
}

pub(crate) fn has_safety_comment(lines: &[&str], line: usize, allow_doc_header: bool) -> bool {
    if line == 0 || lines.is_empty() {
        return false;
    }
    let idx = line.saturating_sub(1).min(lines.len() - 1);
    if line_has_safety_marker(lines[idx], allow_doc_header) {
        return true;
    }
    let mut cursor = idx;
    while cursor > 0 {
        cursor -= 1;
        let trimmed = lines[cursor].trim();
        if line_has_safety_marker(trimmed, allow_doc_header) {
            return true;
        }
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.ends_with("*/")
            || trimmed.starts_with("#[")
        {
            continue;
        }
        break;
    }
    false
}

fn line_has_safety_marker(line: &str, allow_doc_header: bool) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("safety:") || (allow_doc_header && lower.contains("# safety"))
}

pub(crate) fn doc_text(attrs: &[syn::Attribute]) -> String {
    let mut lines = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("doc")) {
        if let syn::Meta::NameValue(pair) = &attr.meta
            && let syn::Expr::Lit(literal) = &pair.value
            && let syn::Lit::Str(text) = &literal.lit
        {
            lines.push(text.value().trim().to_string());
        }
    }
    lines.join("\n")
}

/// Comments on the given one-based lines, one entry per line of comment text.
/// The range must start outside any string or comment.
pub(crate) fn comments_between(lines: &[&str], start: usize, end: usize) -> Vec<Comment> {
    let mut found = Vec::new();
    let mut state = Lexed::Code;
    let numbered = lines.iter().enumerate();
    for (index, line) in numbered.take(end).skip(start.saturating_sub(1)) {
        let mut text = String::new();
        let mut has_code = false;
        let mut rest = *line;
        while let Some(first) = rest.chars().next() {
            let (used, next) = state.step(rest);
            let used = used.max(first.len_utf8());
            if matches!(state, Lexed::Block(_)) || matches!(next, Lexed::Block(_)) {
                text.push_str(&rest[..used]);
            } else if state == Lexed::Code && rest.starts_with("//") {
                text.push_str(rest);
                break;
            } else {
                has_code |= !first.is_whitespace();
            }
            state = next;
            rest = &rest[used..];
        }
        if !text.trim().is_empty() {
            found.push(Comment {
                line: index + 1,
                text: text.trim().to_string(),
                standalone: !has_code,
            });
        }
    }
    found
}

/// Just enough of Rust's lexical grammar to tell comments from strings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lexed {
    Code,
    /// Inside `/* */`, which nests.
    Block(usize),
    Text,
    /// Inside a raw string closed by this many `#`.
    Raw(usize),
}

impl Lexed {
    /// Consume one lexical step of `rest`: bytes used and the state after them.
    fn step(self, rest: &str) -> (usize, Self) {
        match self {
            Self::Code if rest.starts_with("/*") => (2, Self::Block(1)),
            Self::Code if rest.starts_with('"') => (1, Self::Text),
            Self::Code if rest.starts_with('r') => raw_string(rest).unwrap_or((1, self)),
            Self::Code if rest.starts_with('\'') => (char_literal(rest), self),
            Self::Block(depth) if rest.starts_with("/*") => (2, Self::Block(depth + 1)),
            Self::Block(1) if rest.starts_with("*/") => (2, Self::Code),
            Self::Block(depth) if rest.starts_with("*/") => (2, Self::Block(depth - 1)),
            Self::Text if rest.starts_with('\\') => {
                let escaped = rest[1..].chars().next().map_or(0, char::len_utf8);
                (1 + escaped, self)
            }
            Self::Text if rest.starts_with('"') => (1, Self::Code),
            Self::Raw(hashes) if rest.starts_with('"') => {
                let closing = rest[1..].bytes().take_while(|b| *b == b'#').count();
                if closing >= hashes {
                    (1 + hashes, Self::Code)
                } else {
                    (1, self)
                }
            }
            _ => (1, self),
        }
    }
}

fn raw_string(rest: &str) -> Option<(usize, Lexed)> {
    let hashes = rest[1..].bytes().take_while(|b| *b == b'#').count();
    rest[1 + hashes..]
        .starts_with('"')
        .then_some((2 + hashes, Lexed::Raw(hashes)))
}

/// Length of `'"'` or `'\\''`; a lifetime is just its quote mark.
fn char_literal(rest: &str) -> usize {
    let mut chars = rest.char_indices().skip(1);
    let Some((_, first)) = chars.next() else {
        return 1;
    };
    if first == '\\' {
        chars.next();
        return chars.find(|(_, c)| *c == '\'').map_or(1, |(at, _)| at + 1);
    }
    match chars.next() {
        Some((at, '\'')) => at + 1,
        _ => 1,
    }
}

pub(crate) fn is_doc_hidden(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("doc")
            && attr
                .meta
                .to_token_stream()
                .to_string()
                .replace(' ', "")
                .contains("hidden")
    })
}

pub(crate) fn is_sealed_trait(item: &syn::ItemTrait) -> bool {
    item.supertraits.iter().any(|bound| {
        matches!(
            bound,
            syn::TypeParamBound::Trait(tb)
                if tb.path.segments.last().is_some_and(|s| s.ident == "Sealed")
        )
    })
}

pub(crate) fn extract_cfg_wrapper_macro(
    item: &syn::ItemMacro,
) -> Option<(String, Vec<syn::Attribute>)> {
    let ident = item.ident.as_ref()?;
    if !item.mac.path.is_ident("macro_rules") {
        return None;
    }
    let text = item.mac.tokens.to_string();
    if !text.contains(": item") && !text.contains(":item") {
        return None;
    }
    let (_, rhs) = text.split_once("=>")?;
    let cfg_start = rhs.find("# [cfg").or_else(|| rhs.find("#[cfg"))?;
    let mut depth = 0usize;
    let mut cfg_end = None;
    for (offset, ch) in rhs[cfg_start..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    cfg_end = Some(cfg_start + offset + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let attr_src = &rhs[cfg_start..cfg_end?];
    let wrapped = format!("{attr_src}\nstruct __DeeplintDummy;");
    let parsed = syn::parse_str::<syn::ItemStruct>(&wrapped).ok()?;
    (!parsed.attrs.is_empty()).then_some((ident.to_string(), parsed.attrs))
}

pub(crate) enum CfgIfOutcome {
    Matched(Vec<syn::Item>),
    NoneMatched,
    Unavailable(String),
    Unparsed,
}

pub(crate) fn eval_cfg_if(
    tokens: &proc_macro2::TokenStream,
    features: &[String],
    target_triple: &str,
    is_test: bool,
) -> CfgIfOutcome {
    let Ok(branches) = syn::parse2::<CfgIfBranches>(tokens.clone()) else {
        return CfgIfOutcome::Unparsed;
    };
    for branch in branches.0 {
        match branch.cfg {
            Some(attrs) => match cfg_active(&attrs, features, target_triple, is_test) {
                Ok(true) => return CfgIfOutcome::Matched(branch.items),
                Ok(false) => continue,
                Err(expr) => return CfgIfOutcome::Unavailable(expr),
            },
            None => return CfgIfOutcome::Matched(branch.items),
        }
    }
    CfgIfOutcome::NoneMatched
}

struct CfgIfBranch {
    cfg: Option<Vec<syn::Attribute>>,
    items: Vec<syn::Item>,
}

struct CfgIfBranches(Vec<CfgIfBranch>);

impl syn::parse::Parse for CfgIfBranches {
    fn parse(input: syn::parse::ParseStream<'_>) -> syn::Result<Self> {
        let mut branches = Vec::new();
        input.parse::<syn::Token![if]>()?;
        let attrs = input.call(syn::Attribute::parse_outer)?;
        let content;
        syn::braced!(content in input);
        let file: syn::File = content.parse()?;
        branches.push(CfgIfBranch {
            cfg: Some(attrs),
            items: file.items,
        });
        while input.peek(syn::Token![else]) {
            input.parse::<syn::Token![else]>()?;
            if input.peek(syn::Token![if]) {
                input.parse::<syn::Token![if]>()?;
                let attrs = input.call(syn::Attribute::parse_outer)?;
                let content;
                syn::braced!(content in input);
                let file: syn::File = content.parse()?;
                branches.push(CfgIfBranch {
                    cfg: Some(attrs),
                    items: file.items,
                });
            } else {
                let content;
                syn::braced!(content in input);
                let file: syn::File = content.parse()?;
                branches.push(CfgIfBranch {
                    cfg: None,
                    items: file.items,
                });
                break;
            }
        }
        Ok(Self(branches))
    }
}

pub(crate) fn is_noop_macro_item(item: &syn::Item) -> bool {
    let syn::Item::Macro(mac) = item else {
        return false;
    };
    if !(mac.ident.is_some() && mac.mac.path.is_ident("macro_rules")) {
        return false;
    }
    let tokens = mac.mac.tokens.to_string().replace(' ', "");
    tokens.contains("=>{}") || tokens.contains("=>{};")
}

pub(crate) fn receiver_kind(sig: &syn::Signature) -> Option<crate::model::ReceiverKind> {
    let syn::FnArg::Receiver(rec) = sig.inputs.first()? else {
        return None;
    };
    Some(if rec.reference.is_some() {
        if rec.mutability.is_some() {
            crate::model::ReceiverKind::RefMut
        } else {
            crate::model::ReceiverKind::Ref
        }
    } else {
        crate::model::ReceiverKind::Value
    })
}

pub(crate) fn cfg_active(
    attrs: &[syn::Attribute],
    features: &[String],
    target_triple: &str,
    is_test: bool,
) -> Result<bool, String> {
    let mut active = true;
    for attr in attrs {
        if attr.path().is_ident("cfg_attr") {
            if is_doc_only_cfg_attr(attr) {
                continue;
            }
            return Err(attr.meta.to_token_stream().to_string());
        }
        if !attr.path().is_ident("cfg") {
            continue;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return Err(attr.meta.to_token_stream().to_string());
        };
        let expression = syn::parse2::<syn::Meta>(list.tokens.clone())
            .map_err(|_| attr.meta.to_token_stream().to_string())?;
        match cfg_value(&expression, features, target_triple, is_test) {
            Some(val) => active &= val,
            None => return Err(attr.meta.to_token_stream().to_string()),
        }
    }
    Ok(active)
}

fn is_doc_only_cfg_attr(attr: &syn::Attribute) -> bool {
    let syn::Meta::List(list) = &attr.meta else {
        return false;
    };
    let Ok(nested) = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(list.tokens.clone())
    else {
        return false;
    };
    nested.len() >= 2
        && nested
            .iter()
            .skip(1)
            .all(|item| item.path().is_ident("doc") || item.path().is_ident("allow"))
}

fn cfg_value(
    meta: &syn::Meta,
    features: &[String],
    target_triple: &str,
    is_test: bool,
) -> Option<bool> {
    match meta {
        syn::Meta::Path(path) if path.is_ident("test") => Some(is_test),
        syn::Meta::Path(path) if path.is_ident("doctest") => Some(false),
        syn::Meta::Path(path) if path.is_ident("debug_assertions") => Some(true),
        syn::Meta::Path(path) if path.is_ident("unix") => target_os(target_triple).map(is_unix),
        syn::Meta::Path(path) if path.is_ident("windows") => {
            target_os(target_triple).map(|os| os == "windows")
        }
        syn::Meta::NameValue(value) => cfg_name_value(value, features, target_triple),
        syn::Meta::List(list) => cfg_list_value(list, features, target_triple, is_test),
        _ => None,
    }
}

fn cfg_name_value(
    value: &syn::MetaNameValue,
    features: &[String],
    target_triple: &str,
) -> Option<bool> {
    let syn::Expr::Lit(lit) = &value.value else {
        return None;
    };
    let syn::Lit::Str(name) = &lit.lit else {
        return None;
    };
    let expected = name.value();
    if value.path.is_ident("feature") {
        Some(
            features
                .iter()
                .any(|enabled| enabled == &expected || enabled.ends_with(&format!("/{expected}"))),
        )
    } else if value.path.is_ident("target_arch") {
        Some(target_triple.split('-').next() == Some(expected.as_str()))
    } else if value.path.is_ident("target_os") {
        target_os(target_triple).map(|os| os == expected)
    } else if value.path.is_ident("target_pointer_width") {
        target_pointer_width(target_triple).map(|w| w == expected)
    } else if value.path.is_ident("target_env") {
        target_env(target_triple).map(|e| e == expected)
    } else {
        None
    }
}

fn cfg_list_value(
    list: &syn::MetaList,
    features: &[String],
    target_triple: &str,
    is_test: bool,
) -> Option<bool> {
    let nested = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(list.tokens.clone())
        .ok()?;
    let values: Vec<Option<bool>> = nested
        .iter()
        .map(|item| cfg_value(item, features, target_triple, is_test))
        .collect();
    if list.path.is_ident("all") {
        if values.contains(&Some(false)) {
            Some(false)
        } else if values.iter().all(|v| *v == Some(true)) {
            Some(true)
        } else {
            None
        }
    } else if list.path.is_ident("any") {
        if values.contains(&Some(true)) {
            Some(true)
        } else if values.iter().all(|v| *v == Some(false)) {
            Some(false)
        } else {
            None
        }
    } else if list.path.is_ident("not") && values.len() == 1 {
        values[0].map(|v| !v)
    } else {
        None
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

fn target_pointer_width(triple: &str) -> Option<&str> {
    let arch = triple.split('-').next()?;
    match arch {
        "x86_64" | "aarch64" | "riscv64" | "powerpc64" | "powerpc64le" | "s390x" | "wasm64" => {
            Some("64")
        }
        "i686" | "i586" | "i386" | "arm" | "armv7" | "wasm32" | "riscv32" => Some("32"),
        _ => None,
    }
}

fn target_env(triple: &str) -> Option<&str> {
    if let Some(env) = triple.split('-').nth(3) {
        return Some(match env {
            "gnu" | "gnueabi" | "gnueabihf" => "gnu",
            "musl" | "musleabi" | "musleabihf" => "musl",
            "msvc" => "msvc",
            "sgx" => "sgx",
            _ => return None,
        });
    }
    match target_os(triple)? {
        "macos" | "ios" | "freebsd" | "netbsd" | "openbsd" | "wasi" | "unknown" => Some(""),
        _ => None,
    }
}

fn is_unix(os: &str) -> bool {
    matches!(
        os,
        "macos" | "linux" | "android" | "ios" | "freebsd" | "netbsd" | "openbsd"
    )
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

pub(crate) fn record_public_item(
    ctx: &FactContext<'_>,
    name: &str,
    kind: &'static str,
    span: Span,
    is_ffi: bool,
    out: &mut Vec<PublicItemFact>,
) {
    out.push(PublicItemFact {
        name: format!("{}::{name}", ctx.module),
        module: ctx.module.to_string(),
        target: ctx.target.to_string(),
        kind,
        site: site(ctx.root, ctx.path, span),
        is_library: ctx.is_library,
        is_bin: ctx.is_bin,
        is_test: ctx.is_test,
        is_ffi,
        selected: ctx.selected,
    });
}

pub(crate) fn collect_allow_attrs(
    ctx: &FactContext<'_>,
    attrs: &[syn::Attribute],
    out: &mut Vec<AllowAttrFact>,
) {
    for attr in attrs {
        if attr.path().is_ident("allow") {
            out.push(AllowAttrFact {
                module: ctx.module.to_string(),
                site: site(ctx.root, ctx.path, attr.span()),
                is_test: ctx.is_non_prod,
                selected: ctx.selected,
            });
        }
    }
}

/// Lints that `#![allow(..)]` switches off for a whole crate without a reason.
pub(crate) fn crate_allows(
    package: &str,
    site: impl Fn(&syn::Attribute) -> Site,
    attrs: &[syn::Attribute],
) -> Vec<CrateAllowFact> {
    let allows = attrs.iter().filter(|attr| attr.path().is_ident("allow"));
    allows
        .filter_map(|attr| {
            let mut lints = Vec::new();
            let mut has_reason = false;
            let parsed = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("reason") {
                    has_reason = true;
                    return meta.value()?.parse::<syn::LitStr>().map(|_| ());
                }
                lints.push(plain_path(&meta.path));
                Ok(())
            });
            (parsed.is_ok() && !has_reason).then(|| CrateAllowFact {
                package: package.to_string(),
                lints,
                site: site(attr),
            })
        })
        .collect()
}

pub(crate) fn collect_feature_cfgs(
    ctx: &FactContext<'_>,
    attrs: &[syn::Attribute],
    is_noop_macro: bool,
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
        let loc = site(ctx.root, ctx.path, attr.span());
        walk_feature_cfg(&expr, false, ctx, is_noop_macro, &loc, out);
    }
}

fn walk_feature_cfg(
    meta: &syn::Meta,
    negated: bool,
    ctx: &FactContext<'_>,
    is_noop_macro: bool,
    loc: &Site,
    out: &mut Vec<FeatureCfgFact>,
) {
    match meta {
        syn::Meta::NameValue(nv) if nv.path.is_ident("feature") => {
            if let syn::Expr::Lit(lit) = &nv.value
                && let syn::Lit::Str(name) = &lit.lit
            {
                out.push(FeatureCfgFact {
                    package: ctx.package.to_string(),
                    module: ctx.module.to_string(),
                    feature: name.value(),
                    negated,
                    is_non_prod: ctx.is_non_prod,
                    is_noop_macro,
                    site: loc.clone(),
                    selected: ctx.selected,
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
                walk_feature_cfg(item, next_negated, ctx, is_noop_macro, loc, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_exclusive_compile_error(
    ctx: &FactContext<'_>,
    item: &syn::ItemMacro,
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
            module: ctx.module.to_string(),
            features: positive_features.into_iter().collect(),
            is_non_prod: ctx.is_non_prod,
            site: site(ctx.root, ctx.path, item.span()),
            selected: ctx.selected,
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

pub(crate) fn collect_unsafe_blocks(
    ctx: &FactContext<'_>,
    owner: &str,
    block: &syn::Block,
    out: &mut Vec<UnsafeFact>,
) {
    let mut visitor = UnsafeBlockCollector { ctx, owner, out };
    visitor.visit_block(block);
}

struct UnsafeBlockCollector<'a> {
    ctx: &'a FactContext<'a>,
    owner: &'a str,
    out: &'a mut Vec<UnsafeFact>,
}

impl<'ast> Visit<'ast> for UnsafeBlockCollector<'_> {
    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        if cfg_active(
            &node.attrs,
            self.ctx.features,
            self.ctx.target_triple,
            self.ctx.is_test,
        ) == Ok(false)
        {
            return;
        }
        syn::visit::visit_arm(self, node);
    }

    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        let attrs = match node {
            syn::Stmt::Local(l) => l.attrs.as_slice(),
            syn::Stmt::Expr(e, _) => expr_attrs(e),
            _ => &[],
        };
        if cfg_active(
            attrs,
            self.ctx.features,
            self.ctx.target_triple,
            self.ctx.is_test,
        ) == Ok(false)
        {
            return;
        }
        syn::visit::visit_stmt(self, node);
    }

    fn visit_expr_unsafe(&mut self, node: &'ast syn::ExprUnsafe) {
        if cfg_active(
            &node.attrs,
            self.ctx.features,
            self.ctx.target_triple,
            self.ctx.is_test,
        ) == Ok(false)
        {
            return;
        }
        let loc = site(self.ctx.root, self.ctx.path, node.unsafe_token.span);
        self.out.push(UnsafeFact {
            owner: self.owner.to_string(),
            module: self.ctx.module.to_string(),
            kind: "unsafe-block",
            has_safety_comment: has_safety_comment(self.ctx.lines, loc.line, false),
            site: loc,
            is_test: self.ctx.is_non_prod,
            selected: self.ctx.selected,
        });
        syn::visit::visit_expr_unsafe(self, node);
    }

    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
}

fn expr_attrs(expr: &syn::Expr) -> &[syn::Attribute] {
    match expr {
        syn::Expr::Unsafe(e) => &e.attrs,
        syn::Expr::Block(e) => &e.attrs,
        syn::Expr::If(e) => &e.attrs,
        syn::Expr::Match(e) => &e.attrs,
        syn::Expr::Call(e) => &e.attrs,
        syn::Expr::MethodCall(e) => &e.attrs,
        _ => &[],
    }
}

pub(crate) fn is_mutable_static_type(ty: &syn::Type) -> Option<String> {
    let paths = extract_type_paths(ty);
    for p in paths {
        let last = p.rsplit("::").next().unwrap_or(&p);
        if matches!(last, "Mutex" | "RwLock" | "RefCell" | "Cell") || last.starts_with("Atomic") {
            return Some(last.to_string());
        }
    }
    None
}

fn is_unit_lock_type(ty: &syn::Type) -> bool {
    let compact = ty.to_token_stream().to_string().replace(' ', "");
    compact.contains("Mutex<()>") || compact.contains("RwLock<()>")
}

pub(crate) fn collect_ambient_static(
    ctx: &FactContext<'_>,
    item: &syn::ItemStatic,
    out: &mut Vec<AmbientStaticFact>,
) {
    let kind = if matches!(item.mutability, syn::StaticMutability::Mut(_)) {
        Some("static mut".to_string())
    } else {
        is_mutable_static_type(&item.ty).map(|ty| format!("static {ty}"))
    };
    if let Some(kind) = kind {
        out.push(AmbientStaticFact {
            owner: format!("{}::{}", ctx.module, item.ident),
            module: ctx.module.to_string(),
            kind,
            site: site(ctx.root, ctx.path, item.span()),
            is_library: ctx.is_library,
            is_test: ctx.is_non_prod,
            selected: ctx.selected,
        });
    }
}

pub(crate) fn collect_block_ambient_statics(
    ctx: &FactContext<'_>,
    block: &syn::Block,
    out: &mut Vec<AmbientStaticFact>,
) {
    let mut visitor = BlockStaticCollector { ctx, out };
    visitor.visit_block(block);
}

struct BlockStaticCollector<'a> {
    ctx: &'a FactContext<'a>,
    out: &'a mut Vec<AmbientStaticFact>,
}

impl<'ast> Visit<'ast> for BlockStaticCollector<'_> {
    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        collect_ambient_static(self.ctx, node, self.out);
    }
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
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
                    || (is_mutable_static_type(&st.ty).is_some() && !is_unit_lock_type(&st.ty));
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

pub(crate) fn out_of_line_mod_file(
    path: &Path,
    base: &Path,
    item: &syn::ItemMod,
) -> std::path::PathBuf {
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
            || (is_mutable_static_type(&node.ty).is_some() && !is_unit_lock_type(&node.ty))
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
    // Cargo has already rejected invalid manifests by the time this runs.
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
    // Cargo has already rejected a missing or invalid root manifest.
    let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) else {
        return BTreeSet::new();
    };
    // As above, an invalid manifest stops the run earlier.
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

pub(crate) fn is_bool_state_field_type(ty: &syn::Type) -> bool {
    let syn::Type::Path(tp) = ty else {
        return false;
    };
    tp.qself.is_none()
        && tp.path.segments.last().is_some_and(|seg| {
            matches!(seg.arguments, syn::PathArguments::None)
                && (seg.ident == "bool" || seg.ident == "AtomicBool")
        })
}

pub(crate) fn is_config_or_builder_struct(ident: &syn::Ident, attrs: &[syn::Attribute]) -> bool {
    let name = ident.to_string();
    let dto_suffix = [
        "Config", "Options", "Opts", "Settings", "Builder", "Flags", "Args", "Cli", "Params",
        "Context", "Ctx", "Scope",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix));
    dto_suffix || attrs.iter().any(has_dto_derive)
}

fn has_dto_derive(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("derive") {
        return false;
    }
    let syn::Meta::List(list) = &attr.meta else {
        return false;
    };
    let Ok(paths) = syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated
        .parse2(list.tokens.clone())
    else {
        return false;
    };
    paths.iter().any(|path| {
        path.segments.last().is_some_and(|seg| {
            matches!(
                seg.ident.to_string().as_str(),
                "Parser" | "Args" | "Subcommand" | "Deserialize"
            )
        })
    })
}

pub(crate) fn has_non_exhaustive(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("non_exhaustive"))
}

pub(crate) fn use_paths(
    tree: &syn::UseTree,
    prefix: String,
    output: &mut Vec<(String, Option<String>)>,
) {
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

/// `std::fs::read` for `::std::fs::read::<u8>`.
pub(crate) fn plain_path(path: &syn::Path) -> String {
    let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    names.join("::")
}

/// `("S", "ReadStorage")` for `<S: ReadStorage>` or `where S: ReadStorage`.
pub(crate) fn trait_bounds(generics: &syn::Generics) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for parameter in generics.type_params() {
        let name = parameter.ident.to_string();
        let traits = traits_in(&parameter.bounds);
        found.extend(traits.into_iter().map(|path| (name.clone(), path)));
    }
    let predicates = generics.where_clause.iter().flat_map(|w| &w.predicates);
    for predicate in predicates {
        if let syn::WherePredicate::Type(bound) = predicate
            && let syn::Type::Path(ty) = &bound.bounded_ty
        {
            let name = plain_path(&ty.path);
            let traits = traits_in(&bound.bounds);
            found.extend(traits.into_iter().map(|path| (name.clone(), path)));
        }
    }
    found
}

pub(crate) fn traits_in<'a>(
    bounds: impl IntoIterator<Item = &'a syn::TypeParamBound>,
) -> Vec<String> {
    let traits = bounds.into_iter().filter_map(|bound| match bound {
        syn::TypeParamBound::Trait(bound) => Some(plain_path(&bound.path)),
        _ => None,
    });
    traits.collect()
}

pub(crate) fn macro_exprs(mac: &syn::Macro) -> Option<Vec<syn::Expr>> {
    use syn::parse::Parser;
    let parsed = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated
        .parse2(mac.tokens.clone())
        .ok()?;
    Some(parsed.into_iter().collect())
}
