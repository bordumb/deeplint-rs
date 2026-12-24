//! Extract each production function with the features `similar` compares:
//! what it calls, the types it handles, its name and summary, its literals.

use crate::source::module_directory;
use crate::source_facts::{doc_text, has_cfg_test, macro_exprs, out_of_line_mod_file};
use crate::source_test_facts::is_test_fn;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};

#[derive(Clone, Default)]
pub(crate) struct Features {
    pub calls: BTreeSet<String>,
    pub types: BTreeSet<String>,
    pub words: BTreeSet<String>,
    pub literals: BTreeSet<String>,
}

#[derive(Clone)]
pub(crate) struct FunctionFacts {
    pub path: String,
    pub line: usize,
    /// Name with its inline modules and `impl` type, such as `Args::parse`.
    pub name: String,
    pub ident: String,
    pub trait_name: Option<String>,
    /// `#[cfg]` attributes on the function and everything around it.
    pub cfg: String,
    pub signature: String,
    /// Body tokens; formatting and comments are already gone.
    pub body: String,
    pub size: usize,
    pub features: Features,
}

pub(crate) struct FileFunctions {
    pub functions: Vec<FunctionFacts>,
    /// Files declared by `#[cfg(test)] mod name;`.
    pub test_files: Vec<PathBuf>,
    /// Files declared by any other `mod name;`.
    pub modules: Vec<PathBuf>,
}

pub(crate) fn extract(root: &Path, path: &str, text: &str) -> Result<FileFunctions, syn::Error> {
    let ast = syn::parse_file(text)?;
    let full = root.join(path);
    let stem = full.file_stem().and_then(|stem| stem.to_str());
    let in_bin = path.rsplit('/').nth(1) == Some("bin");
    let is_root = in_bin || matches!(stem, Some("lib" | "main"));
    let mut extractor = Extractor {
        path,
        directory: module_directory(&full, is_root),
        file: full,
        owner: Vec::new(),
        cfg: Vec::new(),
        trait_name: None,
        functions: Vec::new(),
        test_files: Vec::new(),
        modules: Vec::new(),
    };
    if has_cfg_test(&ast.attrs) {
        extractor.test_files.push(extractor.file.clone());
    }
    extractor.visit_file(&ast);
    Ok(FileFunctions {
        functions: extractor.functions,
        test_files: extractor.test_files,
        modules: extractor.modules,
    })
}

struct Extractor<'a> {
    path: &'a str,
    file: PathBuf,
    directory: PathBuf,
    owner: Vec<String>,
    cfg: Vec<String>,
    trait_name: Option<String>,
    functions: Vec<FunctionFacts>,
    test_files: Vec<PathBuf>,
    modules: Vec<PathBuf>,
}

fn compact(node: &impl ToTokens) -> String {
    node.to_token_stream().to_string().replace(' ', "")
}

fn cfg_text(attrs: &[syn::Attribute]) -> String {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"))
        .map(compact)
        .collect()
}

impl Extractor<'_> {
    fn within(&mut self, owner: String, attrs: &[syn::Attribute], visit: impl FnOnce(&mut Self)) {
        self.owner.push(owner);
        self.cfg.push(cfg_text(attrs));
        visit(self);
        self.cfg.pop();
        self.owner.pop();
    }

    fn function(&mut self, attrs: &[syn::Attribute], sig: &syn::Signature, block: &syn::Block) {
        if is_test_fn(attrs) || has_cfg_test(attrs) {
            return;
        }
        let ident = sig.ident.to_string();
        let mut name = self.owner.clone();
        name.push(ident.clone());
        let body = block.to_token_stream();
        self.functions.push(FunctionFacts {
            path: self.path.to_string(),
            line: sig.ident.span().start().line,
            name: name.join("::"),
            trait_name: self.trait_name.clone(),
            cfg: format!("{}{}", self.cfg.concat(), cfg_text(attrs)),
            signature: readable_signature(sig),
            size: token_count(body.clone()),
            body: body.to_string(),
            features: features(attrs, sig, block, self.owner.last()),
            ident,
        });
    }
}

impl<'ast> Visit<'ast> for Extractor<'_> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let is_test = has_cfg_test(&item.attrs);
        if item.content.is_none() {
            let file = out_of_line_mod_file(&self.file, &self.directory, item);
            if is_test {
                self.test_files.push(file);
            } else {
                self.modules.push(file);
            }
        }
        if is_test {
            return;
        }
        self.within(item.ident.to_string(), &item.attrs, |this| {
            visit::visit_item_mod(this, item);
        });
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.function(&item.attrs, &item.sig, &item.block);
        self.within(item.sig.ident.to_string(), &item.attrs, |this| {
            visit::visit_item_fn(this, item);
        });
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if has_cfg_test(&item.attrs) {
            return;
        }
        let outer = self.trait_name.take();
        self.trait_name = item.trait_.as_ref().map(|(_, path, _)| compact(path));
        self.within(compact(&item.self_ty), &item.attrs, |this| {
            visit::visit_item_impl(this, item);
        });
        self.trait_name = outer;
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.function(&item.attrs, &item.sig, &item.block);
        self.within(item.sig.ident.to_string(), &item.attrs, |this| {
            visit::visit_impl_item_fn(this, item);
        });
    }
    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        let outer = self.trait_name.replace(item.ident.to_string());
        self.within(item.ident.to_string(), &item.attrs, |this| {
            visit::visit_item_trait(this, item);
        });
        self.trait_name = outer;
    }
    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.function(&item.attrs, &item.sig, block);
        }
        self.within(item.sig.ident.to_string(), &item.attrs, |this| {
            visit::visit_trait_item_fn(this, item);
        });
    }
}

fn readable_signature(sig: &syn::Signature) -> String {
    [
        (" :: ", "::"),
        ("& ", "&"),
        (" < ", "<"),
        (" >", ">"),
        (" (", "("),
        ("( ", "("),
        (" )", ")"),
        (" ,", ","),
        (" :", ":"),
        ("' ", "'"),
    ]
    .iter()
    .fold(sig.to_token_stream().to_string(), |text, (from, to)| {
        text.replace(from, to)
    })
}

fn token_count(stream: TokenStream) -> usize {
    stream
        .into_iter()
        .map(|token| match token {
            TokenTree::Group(group) => 1 + token_count(group.stream()),
            _ => 1,
        })
        .sum()
}

/// How much of two bodies is the same, from 0 to 1, ignoring order.
pub(crate) fn overlap(left: &str, right: &str) -> f64 {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for token in left.split_whitespace() {
        *counts.entry(token).or_default() += 1;
    }
    let mut shared = 0usize;
    for token in right.split_whitespace() {
        if let Some(count) = counts.get_mut(token).filter(|count| **count > 0) {
            *count -= 1;
            shared += 1;
        }
    }
    let longest = left
        .split_whitespace()
        .count()
        .max(right.split_whitespace().count());
    if longest == 0 {
        1.0
    } else {
        shared as f64 / longest as f64
    }
}

fn features(
    attrs: &[syn::Attribute],
    sig: &syn::Signature,
    block: &syn::Block,
    owner: Option<&String>,
) -> Features {
    let mut signature = SignatureTypes::default();
    for input in &sig.inputs {
        if let syn::FnArg::Typed(argument) = input {
            signature.visit_type(&argument.ty);
        }
    }
    signature.visit_return_type(&sig.output);
    signature.visit_generics(&sig.generics);
    let mut body = BodyFeatures::default();
    body.visit_block(block);
    // A long description drowns the name, so only its opening counts.
    let summary: String = doc_text(attrs).chars().take(240).collect();
    let name = sig.ident.to_string();
    let mut words = words(&format!("{name} {summary}"));
    // These names say nothing without the type they belong to.
    if let Some(owner) = owner
        && matches!(name.as_str(), "new" | "parse" | "from" | "build" | "fmt")
    {
        words.extend(self::words(owner));
    }
    Features {
        calls: body.calls,
        types: signature.0,
        words,
        literals: body.literals,
    }
}

const STOP_WORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "this",
    "that",
    "with",
    "from",
    "into",
    "given",
    "return",
    "returns",
    "will",
    "not",
    "are",
    "has",
    "have",
    "its",
    "any",
    "all",
    "can",
    "when",
    "which",
    "then",
    "such",
    "get",
    "new",
    "one",
    "been",
    "was",
    "there",
    "none",
    "some",
    "self",
    "otherwise",
];

/// Lowercased, lightly stemmed words from identifiers or prose.
fn words(text: &str) -> BTreeSet<String> {
    let mut split = String::new();
    let mut after_lower = false;
    for c in text.chars() {
        if c.is_uppercase() && after_lower {
            split.push(' ');
        }
        after_lower = c.is_lowercase();
        split.push(if c.is_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            ' '
        });
    }
    split
        .split_whitespace()
        .filter(|word| word.len() > 2 && !STOP_WORDS.contains(word))
        .map(stem)
        .collect()
}

fn stem(word: &str) -> String {
    let mut word = word;
    for (suffix, shortest) in [("ing", 4), ("es", 4), ("s", 3), ("e", 3)] {
        if let Some(rest) = word.strip_suffix(suffix)
            && rest.len() >= shortest
        {
            word = rest;
        }
    }
    word.to_string()
}

#[derive(Default)]
struct SignatureTypes(BTreeSet<String>);

impl<'ast> Visit<'ast> for SignatureTypes {
    fn visit_path_segment(&mut self, segment: &'ast syn::PathSegment) {
        let name = segment.ident.to_string();
        // Borrowed and owned spellings of one idea should meet.
        let shared = match name.as_str() {
            "String" | "OsString" | "OsStr" => "str",
            "PathBuf" | "Utf8PathBuf" | "Utf8Path" => "Path",
            "Vec" => "slice",
            "AsRef" | "Into" | "Self" | "std" | "io" | "path" | "Cow" | "anyhow" => "",
            other if other.ends_with("Result") => "Result",
            other if other.len() == 1 => "",
            other => other,
        };
        if !shared.is_empty() {
            self.0.insert(shared.to_string());
        }
        visit::visit_path_segment(self, segment);
    }
    fn visit_type_slice(&mut self, slice: &'ast syn::TypeSlice) {
        self.0.insert("slice".into());
        visit::visit_type_slice(self, slice);
    }
}

#[derive(Default)]
struct BodyFeatures {
    calls: BTreeSet<String>,
    literals: BTreeSet<String>,
}

impl BodyFeatures {
    /// Arguments that are not expressions still have useful literals.
    fn macro_literals(&mut self, stream: TokenStream) {
        for token in stream {
            match token {
                TokenTree::Group(group) => self.macro_literals(group.stream()),
                TokenTree::Literal(literal) => self.literal(&literal.to_string()),
                _ => {}
            }
        }
    }
    fn literal(&mut self, raw: &str) {
        let text = raw
            .trim_start_matches(['b', 'r', '#'])
            .trim_matches(['"', '\'', '#']);
        if !matches!(text, "" | "0" | "1" | " ") && text.len() <= 40 && !text.contains('{') {
            self.literals.insert(text.to_lowercase());
        }
    }
}

impl<'ast> Visit<'ast> for BodyFeatures {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.calls.insert(call.method.to_string());
        visit::visit_expr_method_call(self, call);
    }
    /// A path used as a value counts too: `map(str::to_lowercase)` is a call.
    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let segments: Vec<String> = node
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        if let [.., qualifier, last] = segments.as_slice() {
            self.calls.insert(last.clone());
            self.calls.insert(format!("{qualifier}::{last}"));
        }
    }
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func
            && let Some(name) = path.path.get_ident()
            && !["Ok", "Err", "Some"].iter().any(|wrapper| name == wrapper)
        {
            self.calls.insert(name.to_string());
        }
        visit::visit_expr_call(self, call);
    }
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        match macro_exprs(node) {
            // `format!("{}", slug(title))` calls `slug` like any other code.
            Some(arguments) => {
                for argument in &arguments {
                    self.visit_expr(argument);
                }
            }
            None => self.macro_literals(node.tokens.clone()),
        }
    }
    fn visit_lit(&mut self, literal: &'ast syn::Lit) {
        self.literal(&compact(literal));
    }
}
