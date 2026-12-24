//! Lists the paths, macros and calls that a piece of syntax names, unresolved.

use crate::model::{PathUse, Receiver, Site, UseKind};
use crate::source_facts::{has_cfg_test, macro_exprs, plain_path};
use proc_macro2::Span;
use quote::ToTokens;
use std::collections::HashMap;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// Uses in a function body. Nested functions are functions of their own.
pub(crate) fn body_uses(path: &str, body: &syn::Block) -> Vec<PathUse> {
    let mut collector = Collector::new(path, "");
    collector.visit_block(body);
    collector.uses.into_iter().map(|(_, found)| found).collect()
}

/// Uses in everything an item declares except function bodies, with the owner
/// of each relative to the module: `Conn` or `Link::send`.
pub(crate) fn item_uses(path: &str, item: &syn::Item) -> Vec<(String, PathUse)> {
    let (owner, attrs) = match item {
        syn::Item::Struct(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Enum(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Union(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Type(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Const(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Static(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Trait(item) => (item.ident.to_string(), &item.attrs),
        syn::Item::Impl(item) => (crate::source_facts::impl_base_ty(item), &item.attrs),
        _ => return Vec::new(),
    };
    if has_cfg_test(attrs) {
        return Vec::new();
    }
    let mut collector = Collector::new(path, &owner);
    collector.visit_item(item);
    collector.uses
}

struct Collector<'a> {
    path: &'a str,
    owner: String,
    /// What each local variable was last set to, if syntax tells.
    locals: HashMap<String, Option<Receiver>>,
    uses: Vec<(String, PathUse)>,
}

impl<'a> Collector<'a> {
    fn new(path: &'a str, owner: &str) -> Self {
        Self {
            path,
            owner: owner.to_string(),
            locals: HashMap::new(),
            uses: Vec::new(),
        }
    }

    fn push(&mut self, kind: UseKind, path: String, span: Span) {
        let site = Site {
            path: self.path.to_string(),
            line: span.start().line,
            column: span.start().column + 1,
        };
        let used = PathUse {
            kind,
            path,
            receiver: None,
            has_arguments: false,
            site,
        };
        self.uses.push((self.owner.clone(), used));
    }

    fn receiver(&self, expr: &syn::Expr) -> Option<Receiver> {
        match expr {
            syn::Expr::Path(node) => {
                let name = node.path.get_ident()?.to_string();
                if name == "self" {
                    return Some(Receiver::SelfValue);
                }
                let parameter = Some(Receiver::Parameter(name.clone()));
                self.locals.get(&name).cloned().unwrap_or(parameter)
            }
            syn::Expr::Field(node) => {
                let base = Box::new(self.receiver(&node.base)?);
                let field = node.member.to_token_stream().to_string();
                Some(Receiver::Field(base, field))
            }
            syn::Expr::MethodCall(node) => {
                let base = self.receiver(&node.receiver)?;
                let method = node.method.to_string();
                if SAME_VALUE.contains(&method.as_str()) {
                    return Some(base);
                }
                Some(Receiver::Returned(Box::new(base), method))
            }
            syn::Expr::Call(node) => match &*node.func {
                syn::Expr::Path(function) => Some(Receiver::Called(plain_path(&function.path))),
                _ => None,
            },
            syn::Expr::Struct(node) => Some(Receiver::Called(plain_path(&node.path))),
            syn::Expr::Try(node) => self.receiver(&node.expr),
            syn::Expr::Await(node) => self.receiver(&node.base),
            syn::Expr::Reference(node) => self.receiver(&node.expr),
            syn::Expr::Paren(node) => self.receiver(&node.expr),
            syn::Expr::Unary(node) => self.receiver(&node.expr),
            _ => None,
        }
    }

    fn bind(&mut self, pattern: &syn::Pat, value: &syn::Expr) {
        if let Some(name) = bound_name(pattern) {
            let receiver = self.receiver(value);
            self.locals.insert(name, receiver);
        }
    }

    fn push_expr_path(&mut self, kind: UseKind, node: &syn::ExprPath) {
        self.push(kind, plain_path(&node.path), node.span());
        if let Some(qualified) = &node.qself {
            self.visit_type(&qualified.ty);
        }
        self.visit_arguments(&node.path);
    }

    fn visit_arguments(&mut self, path: &syn::Path) {
        for segment in &path.segments {
            self.visit_path_arguments(&segment.arguments);
        }
    }
}

/// Methods that hand on the value they are called on, perhaps unwrapped.
const SAME_VALUE: &[&str] = &[
    "as_mut",
    "as_ref",
    "borrow",
    "borrow_mut",
    "clone",
    "expect",
    "lock",
    "map_err",
    "ok",
    "ok_or",
    "ok_or_else",
    "to_owned",
    "unwrap",
];

/// `conn` in `conn`, `mut conn: Conn`, `Ok(conn)` or `Some(conn)`.
fn bound_name(pattern: &syn::Pat) -> Option<String> {
    match pattern {
        syn::Pat::Ident(name) => Some(name.ident.to_string()),
        syn::Pat::Type(typed) => bound_name(&typed.pat),
        syn::Pat::Reference(inner) => bound_name(&inner.pat),
        syn::Pat::TupleStruct(tuple) if tuple.elems.len() == 1 => bound_name(&tuple.elems[0]),
        _ => None,
    }
}

impl<'ast> Visit<'ast> for Collector<'_> {
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        // A method with a body is scanned as a function.
        if node.default.is_some() || has_cfg_test(&node.attrs) {
            return;
        }
        let method = format!("{}::{}", self.owner, node.sig.ident);
        let owner = std::mem::replace(&mut self.owner, method);
        if let Some(asyncness) = node.sig.asyncness {
            self.push(UseKind::Async, "async fn".to_string(), asyncness.span);
        }
        self.visit_signature(&node.sig);
        self.owner = owner;
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        self.push(UseKind::Type, plain_path(node), node.span());
        self.visit_arguments(node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        self.push_expr_path(UseKind::Value, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        match &*node.func {
            syn::Expr::Path(function) => self.push_expr_path(UseKind::Call, function),
            other => self.visit_expr(other),
        }
        for argument in &node.args {
            self.visit_expr(argument);
        }
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let on_self = matches!(&*node.receiver, syn::Expr::Path(p) if p.path.is_ident("self"));
        if on_self {
            let method = format!("Self::{}", node.method);
            self.push(UseKind::Call, method, node.method.span());
        } else {
            let method = node.method.to_string();
            let receiver = self.receiver(&node.receiver);
            self.push(UseKind::Method, method, node.method.span());
            if let Some((_, used)) = self.uses.last_mut() {
                used.receiver = receiver;
                used.has_arguments = !node.args.is_empty();
            }
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        visit::visit_local(self, node);
        if let Some(init) = &node.init {
            self.bind(&node.pat, &init.expr);
        }
    }

    fn visit_expr_let(&mut self, node: &'ast syn::ExprLet) {
        visit::visit_expr_let(self, node);
        self.bind(&node.pat, &node.expr);
    }

    fn visit_expr_async(&mut self, node: &'ast syn::ExprAsync) {
        let span = node.async_token.span;
        self.push(UseKind::Async, "async block".to_string(), span);
        visit::visit_expr_async(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        self.push(UseKind::Macro, plain_path(&node.path), node.path.span());
        if let Some(arguments) = macro_exprs(node) {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        } else if let Ok(statements) = node.parse_body_with(syn::Block::parse_within) {
            for statement in &statements {
                self.visit_stmt(statement);
            }
        }
    }
}
