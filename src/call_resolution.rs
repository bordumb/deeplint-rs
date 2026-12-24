//! Resolves names, method calls and re-exports to workspace functions or to
//! absolute paths in other crates, as far as syntax allows.

use crate::io_operations as io;
use crate::model::{Function, Import, PathUse, Receiver, Site, UseKind};
use crate::rules_common::{absolute_import, normalized_bindings, resolve_path};
use crate::source::Inventory;
use crate::source_facts::{plain_path, traits_in};
use crate::source_path_uses::body_uses;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

/// Where a path was written, which decides what it means.
pub(crate) struct Scope<'a> {
    pub(crate) target: &'a str,
    pub(crate) module: &'a str,
    /// The type or trait that `Self` stands for.
    pub(crate) owner: &'a str,
}

pub(crate) struct ResolvedUse {
    pub(crate) used: PathUse,
    /// Every absolute path the name may stand for. For a method, the types it
    /// may be called on.
    pub(crate) candidates: BTreeSet<String>,
    callees: Vec<Callee>,
}

pub(crate) type Doors = BTreeMap<String, BTreeSet<String>>;

/// A function a call may run, and the trait method that led to it, if any.
type Callee = (usize, Option<String>);

#[derive(Clone)]
pub(crate) struct Call {
    pub(crate) callee: usize,
    pub(crate) through: Option<String>,
    pub(crate) site: Site,
}

struct Fields<'a> {
    scope: Scope<'a>,
    types: BTreeMap<String, &'a syn::Type>,
}

/// Types that a value is usually wrapped in; methods reach what is inside.
const WRAPPERS: &[&str] = &[
    "Arc",
    "Box",
    "Cow",
    "MutexGuard",
    "Option",
    "Pin",
    "Rc",
    "Ref",
    "RefCell",
    "RefMut",
    "Result",
    "Mutex",
    "RwLock",
];

/// How far a receiver such as `self.a.b().c` is followed.
const MAX_DEPTH: usize = 8;

pub(crate) struct Program<'a> {
    pub(crate) functions: Vec<&'a Function>,
    /// Keys leave out generics: `Service::new` for `Service<D>::new`.
    by_name: HashMap<String, Vec<usize>>,
    methods: BTreeSet<&'a str>,
    imports: HashMap<&'a str, Vec<&'a Import>>,
    symbols: BTreeSet<&'a str>,
    /// Fields by absolute type path.
    fields: HashMap<String, Fields<'a>>,
    /// Workspace traits, with their supertraits as absolute paths.
    traits: BTreeMap<String, BTreeSet<String>>,
    /// What `Deref` turns a type into.
    derefs: BTreeMap<String, BTreeSet<String>>,
    /// Implementations by absolute trait method.
    implementations: BTreeMap<String, Vec<usize>>,
    /// Targets whose functions are all tests.
    test_targets: BTreeSet<&'a str>,
    uses: HashMap<usize, Rc<Vec<ResolvedUse>>>,
}

impl<'a> Program<'a> {
    pub(crate) fn new(inv: &'a Inventory) -> Self {
        let functions: Vec<&Function> = inv.functions.iter().collect();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, f) in functions.iter().enumerate() {
            let name = without_generics(&f.name);
            by_name.entry(name).or_default().push(index);
        }
        let mut imports: HashMap<&str, Vec<&Import>> = HashMap::new();
        for import in &inv.imports {
            imports.entry(&import.from).or_default().push(import);
        }
        let defined = functions
            .iter()
            .filter(|f| f.receiver_kind.is_some())
            .filter_map(|f| f.name.rsplit("::").next());
        let required = inv.traits.iter().flat_map(|t| &t.required_methods);
        let mut test_targets: BTreeSet<&str> = functions
            .iter()
            .filter(|f| f.is_test)
            .map(|f| f.target.as_str())
            .collect();
        for f in functions.iter().filter(|f| !f.is_test) {
            test_targets.remove(f.target.as_str());
        }
        let mut program = Self {
            by_name,
            methods: defined.chain(required.map(String::as_str)).collect(),
            imports,
            symbols: inv.symbols.iter().map(|(_, path)| path.as_str()).collect(),
            fields: HashMap::new(),
            traits: BTreeMap::new(),
            derefs: BTreeMap::new(),
            implementations: BTreeMap::new(),
            test_targets,
            uses: HashMap::new(),
            functions,
        };
        program.link_distant_impls();
        program.link_types(inv);
        program
    }

    fn link_types(&mut self, inv: &'a Inventory) {
        for found in &inv.declarations {
            let scope = Scope {
                target: &found.target,
                module: &found.module,
                owner: "",
            };
            match &found.item {
                syn::Item::Struct(item) => self.link_fields(scope, item),
                syn::Item::Trait(item) => self.link_supertraits(&scope, item),
                syn::Item::Impl(item) => self.link_deref(&scope, item),
                _ => {}
            }
        }
        for (index, f) in self.functions.iter().enumerate() {
            let Some(written) = &f.implements else {
                continue;
            };
            let method = f.name.rsplit("::").next().unwrap_or_default();
            let mut traits = self.resolved(&f.module, &f.target, written);
            traits.retain(|path| self.traits.contains_key(path));
            for path in traits {
                let key = format!("{path}::{method}");
                self.implementations.entry(key).or_default().push(index);
            }
        }
    }

    fn link_fields(&mut self, scope: Scope<'a>, item: &'a syn::ItemStruct) {
        let fields = item.fields.iter().enumerate();
        let types = fields.map(|(position, field)| {
            let name = field.ident.as_ref().map(ToString::to_string);
            (name.unwrap_or_else(|| position.to_string()), &field.ty)
        });
        let types = types.collect();
        let name = format!("{}::{}", scope.module, item.ident);
        self.fields.insert(name, Fields { scope, types });
    }

    fn link_supertraits(&mut self, scope: &Scope<'_>, item: &syn::ItemTrait) {
        let parents = traits_in(&item.supertraits);
        let parents = parents
            .iter()
            .flat_map(|path| self.resolved(scope.module, scope.target, path))
            .collect();
        let name = format!("{}::{}", scope.module, item.ident);
        self.traits.insert(name, parents);
    }

    fn link_deref(&mut self, scope: &Scope<'_>, item: &syn::ItemImpl) {
        if let Some(target) = deref_target(item) {
            let targets = self.type_names(target, scope, &[]);
            for ty in self.type_names(&item.self_ty, scope, &[]) {
                self.derefs.insert(ty, targets.clone());
            }
        }
    }

    /// `impl Peer` may sit in another module than `struct Peer`. Callers use
    /// the type's own path, so make its methods known under that as well.
    fn link_distant_impls(&mut self) {
        let mut links = Vec::new();
        for (index, f) in self.functions.iter().enumerate() {
            let name = without_generics(&f.name);
            let Some((owner, method)) = name.rsplit_once("::") else {
                continue;
            };
            for home in self.type_homes(f, owner) {
                links.push((format!("{home}::{method}"), index));
            }
        }
        for (name, index) in links {
            self.by_name.entry(name).or_default().push(index);
        }
    }

    /// Other absolute paths of the type that `owner` names in `f`'s module.
    fn type_homes(&self, f: &Function, owner: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let written = owner
            .strip_prefix(f.module.as_str())
            .and_then(|rest| rest.strip_prefix("::"));
        if let Some(written) = written.filter(|_| !self.symbols.contains(owner)) {
            found = self.resolved(&f.module, &f.target, written);
            found.retain(|path| path != written && path != owner);
        }
        found
    }

    pub(crate) fn defines_method(&self, name: &str) -> bool {
        self.methods.contains(name)
    }

    pub(crate) fn is_test_target(&self, target: &str) -> bool {
        self.test_targets.contains(target)
    }

    /// Everything a function names, in its signature and then its body.
    pub(crate) fn uses(&mut self, index: usize) -> Rc<Vec<ResolvedUse>> {
        if let Some(known) = self.uses.get(&index) {
            return Rc::clone(known);
        }
        let f = self.functions[index];
        let signature = f.param_types.iter().chain(&f.return_type_paths);
        let signature = signature.map(|path| PathUse {
            kind: UseKind::Type,
            path: path.clone(),
            receiver: None,
            has_arguments: false,
            site: f.site.clone(),
        });
        let locals = normalized_bindings(f);
        let resolved: Vec<ResolvedUse> = signature
            .chain(body_uses(&f.site.path, &f.body))
            .filter(|used| used.kind != UseKind::Value || !locals.contains_key(&used.path))
            .map(|used| self.resolve_use(f, used))
            .collect();
        let resolved = Rc::new(resolved);
        self.uses.insert(index, Rc::clone(&resolved));
        resolved
    }

    fn resolve_use(&self, f: &Function, used: PathUse) -> ResolvedUse {
        let candidates = match (used.kind, &used.receiver) {
            (UseKind::Method, Some(receiver)) => self.types(f, receiver, MAX_DEPTH),
            _ => self.names(f, &used.path, used.kind),
        };
        let callees = match used.kind {
            UseKind::Method => candidates
                .iter()
                .flat_map(|ty| self.methods(ty, &used.path, &f.target))
                .collect(),
            UseKind::Call if used.path.starts_with("Self::") => {
                let owners = self.owners(f);
                let method = used.path.trim_start_matches("Self::");
                let found = owners.iter();
                found
                    .flat_map(|owner| self.methods(owner, method, &f.target))
                    .collect()
            }
            UseKind::Call | UseKind::Value => candidates
                .iter()
                .filter_map(|path| Some((self.function(path, &f.target)?, None)))
                .collect(),
            UseKind::Type | UseKind::Macro | UseKind::Async => Vec::new(),
        };
        ResolvedUse {
            used,
            candidates,
            callees,
        }
    }

    /// What a path written inside `f` may stand for.
    fn names(&self, f: &Function, path: &str, kind: UseKind) -> BTreeSet<String> {
        let name = without_generics(&f.name);
        let nested = format!("{name}::{path}");
        if self.by_name.contains_key(&nested) {
            return BTreeSet::from([nested]);
        }
        let owners = self.owners(f);
        if let Some(member) = path.strip_prefix("Self::") {
            let members = owners.iter().map(|owner| format!("{owner}::{member}"));
            return members.collect();
        }
        if matches!(kind, UseKind::Method | UseKind::Async) {
            return BTreeSet::new();
        }
        self.resolved(&f.module, &f.target, path)
    }

    /// Absolute paths of the type or trait that `f` belongs to.
    fn owners(&self, f: &Function) -> BTreeSet<String> {
        let name = without_generics(&f.name);
        let owner = name.rsplit_once("::").map_or("", |(owner, _)| owner);
        let mut owners = self.type_homes(f, owner);
        owners.insert(owner.to_string());
        owners
    }

    /// The types or traits a receiver may have.
    fn types(&self, f: &Function, receiver: &Receiver, depth: usize) -> BTreeSet<String> {
        let Some(depth) = depth.checked_sub(1) else {
            return BTreeSet::new();
        };
        match receiver {
            Receiver::SelfValue => self.owners(f),
            Receiver::Parameter(name) => {
                let input = f.inputs.iter().find(|(input, _)| input == name);
                input.map_or_else(BTreeSet::new, |(_, ty)| self.types_in(f, ty))
            }
            Receiver::Field(base, field) => {
                let mut found = BTreeSet::new();
                for owner in self.types(f, base, depth) {
                    if let Some(known) = self.fields.get(&owner)
                        && let Some(ty) = known.types.get(field)
                    {
                        found.extend(self.type_names(ty, &known.scope, &f.bounds));
                    }
                }
                found
            }
            Receiver::Returned(base, method) => self
                .types(f, base, depth)
                .iter()
                .flat_map(|ty| self.methods(ty, method, &f.target))
                .flat_map(|(callee, _)| self.returned(callee))
                .collect(),
            Receiver::Called(path) => {
                let mut found = BTreeSet::new();
                for path in self.names(f, path, UseKind::Call) {
                    if let Some(callee) = self.function(&path, &f.target) {
                        found.extend(self.returned(callee));
                        continue;
                    }
                    // `TcpStream::connect()` most likely makes a `TcpStream`;
                    // what `std::fs::read()` makes is not known here.
                    if is_type_name(&path) {
                        found.insert(path);
                    } else if let Some((parent, _)) = path.rsplit_once("::")
                        && is_type_name(parent)
                    {
                        found.insert(parent.to_string());
                    }
                }
                found
            }
        }
    }

    fn returned(&self, index: usize) -> BTreeSet<String> {
        let f = self.functions[index];
        match &f.output {
            syn::ReturnType::Default => BTreeSet::new(),
            syn::ReturnType::Type(_, ty) => self.types_in(f, ty),
        }
    }

    fn types_in(&self, f: &Function, ty: &syn::Type) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for owner in self.owners(f) {
            let scope = Scope {
                target: &f.target,
                module: &f.module,
                owner: &owner,
            };
            found.extend(self.type_names(ty, &scope, &f.bounds));
        }
        found
    }

    /// Absolute paths of the types, or bounding traits, behind a written type.
    fn type_names(
        &self,
        ty: &syn::Type,
        scope: &Scope<'_>,
        bounds: &[(String, String)],
    ) -> BTreeSet<String> {
        let all = |paths: Vec<String>| {
            let paths = paths.iter();
            let resolved = paths.flat_map(|path| self.resolved(scope.module, scope.target, path));
            resolved.collect::<BTreeSet<String>>()
        };
        let path = match ty {
            syn::Type::Reference(inner) => return self.type_names(&inner.elem, scope, bounds),
            syn::Type::Paren(inner) => return self.type_names(&inner.elem, scope, bounds),
            syn::Type::TraitObject(object) => return all(traits_in(&object.bounds)),
            syn::Type::ImplTrait(object) => return all(traits_in(&object.bounds)),
            syn::Type::Path(path) => &path.path,
            _ => return BTreeSet::new(),
        };
        let name = plain_path(path);
        if name == "Self" {
            return BTreeSet::from([scope.owner.to_string()]);
        }
        if let Some(last) = path.segments.last()
            && WRAPPERS.iter().any(|wrapper| last.ident == wrapper)
            && let syn::PathArguments::AngleBracketed(arguments) = &last.arguments
        {
            let inner = arguments.args.iter().find_map(|argument| match argument {
                syn::GenericArgument::Type(ty) => Some(ty),
                _ => None,
            });
            if let Some(inner) = inner {
                return self.type_names(inner, scope, bounds);
            }
        }
        let bounded = bounds.iter().filter(|(parameter, _)| *parameter == name);
        let traits: Vec<String> = bounded.map(|(_, path)| path.clone()).collect();
        if traits.is_empty() {
            all(vec![name])
        } else {
            all(traits)
        }
    }

    /// The functions that calling `method` on a type or trait may run. Traits
    /// from other crates are left out: almost anything implements `Iterator`.
    fn methods(&self, ty: &str, method: &str, target: &str) -> Vec<Callee> {
        let mut found = Vec::new();
        let mut pending = vec![ty.to_string()];
        let mut seen = BTreeSet::new();
        while let Some(ty) = pending.pop() {
            if !seen.insert(ty.clone()) {
                continue;
            }
            let name = format!("{ty}::{method}");
            let parents = self.traits.get(&ty);
            let through = parents.map(|_| name.clone());
            let own = self.function(&name, target);
            found.extend(own.map(|index| (index, through.clone())));
            let implementations = self.implementations.get(&name).into_iter().flatten();
            found.extend(implementations.map(|index| (*index, through.clone())));
            pending.extend(parents.into_iter().flatten().cloned());
            if own.is_none() {
                pending.extend(self.derefs.get(&ty).into_iter().flatten().cloned());
            }
        }
        found
    }

    /// Workspace functions this one calls or passes on, in source order.
    pub(crate) fn calls(&mut self, index: usize) -> Vec<Call> {
        let uses = self.uses(index);
        let calls = uses.iter().flat_map(|resolved| {
            resolved.callees.iter().map(|(callee, through)| Call {
                callee: *callee,
                through: through.clone(),
                site: resolved.used.site.clone(),
            })
        });
        calls.filter(|call| call.callee != index).collect()
    }

    /// A library and a binary may both contain the same module, so prefer the
    /// caller's own copy. Two different functions of one name stay unresolved.
    fn function(&self, name: &str, target: &str) -> Option<usize> {
        let found = self.by_name.get(name)?;
        let own: Vec<usize> = found
            .iter()
            .copied()
            .filter(|index| self.functions[*index].target == target)
            .collect();
        match (own.as_slice(), found.as_slice()) {
            ([only], _) | ([], [only]) => Some(*only),
            _ => None,
        }
    }

    pub(crate) fn candidates(&self, scope: &Scope<'_>, used: &PathUse) -> BTreeSet<String> {
        if matches!(used.kind, UseKind::Method | UseKind::Async) {
            return BTreeSet::new();
        }
        match used.path.strip_prefix("Self::") {
            Some(member) => BTreeSet::from([format!("{}::{member}", scope.owner)]),
            None => self.resolved(scope.module, scope.target, &used.path),
        }
    }

    fn resolved(&self, module: &str, target: &str, raw: &str) -> BTreeSet<String> {
        let mut search = Search::default();
        self.resolve(module, target, raw, &mut search);
        search.found
    }

    /// What an absolute path stands for once re-exports are followed.
    pub(crate) fn canonical(&self, path: &str) -> BTreeSet<String> {
        let mut search = Search::default();
        self.follow(path, &mut search);
        search.found
    }

    /// Modules whose re-exports lead from a written path to each path it may
    /// stand for.
    pub(crate) fn doors(&self, module: &str, target: &str, raw: &str) -> Doors {
        let mut search = Search::default();
        self.resolve(module, target, raw, &mut search);
        search.doors
    }

    /// The workspace functions and trait methods a use may run.
    pub(crate) fn callee_names(&self, used: &ResolvedUse) -> Vec<String> {
        let names = used.callees.iter().flat_map(|(callee, through)| {
            let name = without_generics(&self.functions[*callee].name);
            [Some(name), through.clone()]
        });
        names.flatten().collect()
    }

    pub(crate) fn imported(&self, import: &Import) -> BTreeSet<String> {
        let mut search = Search::default();
        self.resolve_import(import, "", &mut search);
        search.found
    }

    /// Resolve a path as written in `module`.
    fn resolve(&self, module: &str, target: &str, raw: &str, search: &mut Search) {
        if !search.enter(module, raw) {
            return;
        }
        let (head, tail) = split_head(raw);
        if matches!(head, "crate" | "self" | "super") {
            return self.follow(&resolve_path(module, raw), search);
        }
        let imports = self.imports.get(module).into_iter().flatten();
        let mut is_imported = false;
        for import in imports.filter(|i| i.target == target && i.alias.as_deref() == Some(head)) {
            is_imported = true;
            self.resolve_import(import, tail, search);
        }
        if is_imported {
            return;
        }
        let local = format!("{module}::{raw}");
        let name = format!("{module}::{head}");
        if self.symbols.contains(name.as_str()) || self.by_name.contains_key(&local) {
            return self.follow(&local, search);
        }
        self.through_globs(module, raw, search);
        self.follow(raw, search);
    }

    fn resolve_import(&self, import: &Import, tail: &str, search: &mut Search) {
        let path = format!("{}{tail}", import.raw);
        // `use tokio;` names the crate itself.
        if import.alias.as_deref() == Some(split_head(&import.raw).0) {
            self.follow(&path, search);
        } else {
            self.resolve(&import.from, &import.target, &path, search);
        }
    }

    /// Names that `use base::*` in `module` may bring in.
    fn through_globs(&self, module: &str, raw: &str, search: &mut Search) {
        let (head, _) = split_head(raw);
        for import in self.imports.get(module).into_iter().flatten() {
            let Some(base) = import.raw.strip_suffix("::*") else {
                continue;
            };
            for base in self.glob_bases(module, &import.target, base) {
                let is_known = self.symbols.contains(base.as_str())
                    || self.imports.contains_key(base.as_str());
                if is_known {
                    self.follow(&format!("{base}::{raw}"), search);
                } else if io::item_kind(&format!("{base}::{head}")).is_some() {
                    search.finish(&format!("{base}::{raw}"));
                }
            }
        }
    }

    /// The module behind `use base::*`. Other globs are not searched for it,
    /// which would let two modules that import each other loop.
    fn glob_bases(&self, module: &str, target: &str, base: &str) -> BTreeSet<String> {
        let (head, tail) = split_head(base);
        if matches!(head, "crate" | "self" | "super") {
            return BTreeSet::from([absolute_import(module, base)]);
        }
        let imports = self.imports.get(module).into_iter().flatten();
        let named: BTreeSet<String> = imports
            .filter(|i| i.target == target && i.alias.as_deref() == Some(head))
            .map(|i| format!("{}{tail}", resolve_path(module, &i.raw)))
            .collect();
        if !named.is_empty() {
            return named;
        }
        let local = format!("{module}::{head}");
        let is_local = self.symbols.contains(local.as_str());
        BTreeSet::from([if is_local {
            format!("{local}{tail}")
        } else {
            base.to_string()
        }])
    }

    /// Replace re-exported names in an absolute path by what they stand for.
    fn follow(&self, path: &str, search: &mut Search) {
        if !search.enter("", path) {
            return;
        }
        if self.by_name.contains_key(path) {
            return search.finish(path);
        }
        for (at, _) in path.match_indices("::") {
            let (namespace, rest) = (&path[..at], &path[at + 2..]);
            let (name, tail) = split_head(rest);
            let Some(imports) = self.imports.get(namespace) else {
                continue;
            };
            search.trail.push(namespace.to_string());
            let mut is_reexport = false;
            for import in imports.iter().filter(|i| i.alias.as_deref() == Some(name)) {
                is_reexport = true;
                self.resolve_import(import, tail, search);
            }
            if !is_reexport && !self.symbols.contains(&path[..at + 2 + name.len()]) {
                self.through_globs(namespace, rest, search);
            }
            search.trail.pop();
            if is_reexport {
                return;
            }
        }
        search.finish(path);
    }
}

/// One path resolution. Each step is taken once, so modules that import each
/// other end it instead of multiplying it.
#[derive(Default)]
struct Search {
    found: BTreeSet<String>,
    doors: Doors,
    /// Modules whose re-exports are being followed right now.
    trail: Vec<String>,
    seen: BTreeSet<(String, String)>,
}

impl Search {
    const MAX_STEPS: usize = 256;

    fn finish(&mut self, path: &str) {
        let doors = self.doors.entry(path.to_string()).or_default();
        doors.extend(self.trail.iter().cloned());
        self.found.insert(path.to_string());
    }

    fn enter(&mut self, module: &str, path: &str) -> bool {
        self.seen.len() < Self::MAX_STEPS
            && self.seen.insert((module.to_string(), path.to_string()))
    }
}

/// `Store` in `impl Deref for Config { type Target = Store; … }`.
fn deref_target(item: &syn::ItemImpl) -> Option<&syn::Type> {
    let (_, path, _) = item.trait_.as_ref()?;
    path.segments.last().filter(|last| last.ident == "Deref")?;
    item.items.iter().find_map(|member| match member {
        syn::ImplItem::Type(target) if target.ident == "Target" => Some(&target.ty),
        _ => None,
    })
}

fn is_type_name(path: &str) -> bool {
    let last = path.rsplit("::").next().unwrap_or(path);
    last.starts_with(|first: char| first.is_ascii_uppercase())
}

fn without_generics(name: &str) -> String {
    let mut depth = 0_usize;
    let mut plain = String::new();
    let mut previous = ' ';
    for character in name.chars() {
        match character {
            '<' => depth += 1,
            // The arrow in `Fn() -> T` closes nothing.
            '>' if previous != '-' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(character),
            _ => {}
        }
        previous = character;
    }
    plain
}

/// `("fs", "::read")` for `fs::read`.
fn split_head(path: &str) -> (&str, &str) {
    path.split_at(path.find("::").unwrap_or(path.len()))
}
