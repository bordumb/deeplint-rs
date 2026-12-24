//! Keeps configured operations inside the modules that own them.

use crate::call_resolution::{Doors, Program, ResolvedUse, Scope};
use crate::config::{Config, RestrictedUsePolicy};
use crate::model::{Context, Finding, PathUse, Site, UseKind};
use crate::rules_common::{emit, prefix};
use crate::source::Inventory;
use crate::source_path_uses::item_uses;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const RULE: &str = "restricted-use";

pub(crate) fn evaluate_restricted_uses(
    program: &mut Program<'_>,
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let modules: BTreeSet<&str> = inv
        .functions
        .iter()
        .map(|f| f.module.as_str())
        .chain(inv.declarations.iter().map(|found| found.module.as_str()))
        .collect();
    for policy in &config.restricted_use_policies {
        let entries = policy
            .uses
            .iter()
            .map(|written| Entry::new(written, program, &modules))
            .collect();
        let mut check = Check {
            policy,
            entries,
            found: BTreeMap::new(),
        };
        check.functions(program);
        check.items(program, inv);
        check.imports(program, inv);
        check.report(config, context, out);
    }
}

/// One restricted operation: a path, or `.method` on any type.
struct Entry<'a> {
    written: &'a str,
    /// The path itself and what it stands for when it is a re-export.
    paths: BTreeSet<String>,
    /// Modules that define the operation may use it.
    homes: BTreeSet<String>,
}

impl<'a> Entry<'a> {
    fn new(written: &'a str, program: &Program<'_>, modules: &BTreeSet<&str>) -> Self {
        let mut paths = BTreeSet::new();
        if !written.starts_with('.') {
            paths = program.canonical(written);
            paths.insert(written.to_string());
        }
        let homes = paths.iter().filter_map(|path| home(path, modules));
        let homes = homes.collect();
        Self {
            written,
            paths,
            homes,
        }
    }

    fn covers(&self, name: &Name) -> bool {
        let path = name.path.as_str();
        match self.written.strip_prefix('.') {
            Some(method) => path.rsplit("::").next() == Some(method) && path.contains("::"),
            // Calling a method on a value does not name the type's module.
            None if name.is_method => self.paths.contains(path),
            None => self.paths.iter().any(|entry| prefix(entry, path, "::")),
        }
    }

    /// The operation's own module, or code inside a restricted module.
    fn is_home(&self, module: &str) -> bool {
        self.homes.contains(module) || self.paths.iter().any(|path| prefix(path, module, "::"))
    }
}

/// The innermost module that contains `path`.
fn home(path: &str, modules: &BTreeSet<&str>) -> Option<String> {
    let mut current = path;
    while let Some((parent, _)) = current.rsplit_once("::") {
        if modules.contains(parent) {
            return Some(parent.to_string());
        }
        current = parent;
    }
    None
}

/// What a use may stand for.
struct Name {
    path: String,
    /// Found from the type of a value instead of being written.
    is_method: bool,
}

impl Name {
    fn written(path: String) -> Self {
        let is_method = false;
        Self { path, is_method }
    }

    fn method(path: String) -> Self {
        let is_method = true;
        Self { path, is_method }
    }
}

struct Use {
    operation: String,
    site: Site,
}

struct Check<'a> {
    policy: &'a RestrictedUsePolicy,
    entries: Vec<Entry<'a>>,
    /// Uses by owner and entry. Each owner has one module.
    found: BTreeMap<(String, usize), (String, Vec<Use>)>,
}

impl Check<'_> {
    fn is_checked(&self, module: &str, owner: &str) -> bool {
        let policy = self.policy;
        let covers = |path: &str| prefix(path, module, "::") || prefix(path, owner, "::");
        let within = |paths: &[String]| paths.iter().any(|path| covers(path));
        let mut exceptions = policy.exceptions.iter();
        let excepted = exceptions.any(|exception| covers(&exception.within));
        (policy.modules.is_empty() || within(&policy.modules))
            && !within(&policy.only_in)
            && !excepted
    }

    fn functions(&mut self, program: &mut Program<'_>) {
        for index in 0..program.functions.len() {
            let f = program.functions[index];
            if !f.selected || f.is_test || !self.is_checked(&f.module, &f.name) {
                continue;
            }
            for used in program.uses(index).iter() {
                let names = names(program, used);
                let doors = || program.doors(&f.module, &f.target, &used.used.path);
                self.record(&f.module, &f.name, &names, doors, &used.used.site);
            }
        }
    }

    fn items(&mut self, program: &Program<'_>, inv: &Inventory) {
        for found in inv.declarations.iter().filter(|found| found.selected) {
            if found.is_test {
                continue;
            }
            for (owner, used) in item_uses(&found.path, &found.item) {
                let name = format!("{}::{owner}", found.module);
                if !self.is_checked(&found.module, &name) {
                    continue;
                }
                let scope = Scope {
                    target: &found.target,
                    module: &found.module,
                    owner: &owner,
                };
                let names = written_names(&used, program.candidates(&scope, &used));
                let doors = || program.doors(&found.module, &found.target, &used.path);
                self.record(&found.module, &name, &names, doors, &used.site);
            }
        }
    }

    /// An import only counts where no use explains it. A re-export is left out,
    /// because calls that go through it are resolved.
    fn imports(&mut self, program: &Program<'_>, inv: &Inventory) {
        let used: BTreeSet<(String, usize)> = self
            .found
            .iter()
            .map(|((_, entry), (module, _))| (module.clone(), *entry))
            .collect();
        for import in inv.imports.iter().filter(|i| i.selected && !i.public) {
            let module = import.from.as_str();
            if program.is_test_target(&import.target) || !self.is_checked(module, module) {
                continue;
            }
            for name in program.imported(import).into_iter().map(Name::written) {
                let doors = || program.doors(module, &import.target, &import.raw);
                if let Some(entry) = self.entry(module, &name)
                    && !used.contains(&(module.to_string(), entry))
                    && !self.is_approved(&name, &doors())
                {
                    self.add(module, module, entry, name.path, &import.site);
                }
            }
        }
    }

    /// A facade outside the policy, or one of the owners, decides what it
    /// passes on. The item's own parents only give it a shorter path.
    fn is_approved(&self, name: &Name, doors: &Doors) -> bool {
        let mut doors = doors.get(&name.path).into_iter().flatten();
        doors.any(|door| !self.is_checked(door, door) && !prefix(door, &name.path, "::"))
    }

    fn entry(&self, module: &str, name: &Name) -> Option<usize> {
        let mut entries = self.entries.iter();
        entries.position(|entry| entry.covers(name) && !entry.is_home(module))
    }

    fn record(
        &mut self,
        module: &str,
        owner: &str,
        names: &[Name],
        doors: impl Fn() -> Doors,
        site: &Site,
    ) {
        let covering = names
            .iter()
            .find_map(|name| Some((self.entry(module, name)?, name)));
        if let Some((entry, name)) = covering
            && (name.is_method || !self.is_approved(name, &doors()))
        {
            self.add(module, owner, entry, name.path.clone(), site);
        }
    }

    fn add(&mut self, module: &str, owner: &str, entry: usize, operation: String, site: &Site) {
        let key = (owner.to_string(), entry);
        let (_, uses) = self
            .found
            .entry(key)
            .or_insert_with(|| (module.to_string(), Vec::new()));
        let is_known = uses
            .iter()
            .any(|known| (known.site.line, known.site.column) == (site.line, site.column));
        if !is_known {
            uses.push(Use {
                operation,
                site: site.clone(),
            });
        }
    }

    fn report(self, config: &Config, context: &Context, out: &mut Vec<Finding>) {
        let policy = self.policy;
        for ((owner, entry), (_, mut uses)) in self.found {
            uses.sort_by_key(|used| (used.site.line, used.site.column));
            let restricted = self.entries[entry].written;
            let times = match uses.len() {
                1 => String::new(),
                count => format!(" ({count} places)"),
            };
            let allowed = if policy.only_in.is_empty() {
                format!("{restricted} is not allowed here")
            } else {
                format!("only {} may use {restricted}", policy.only_in.join(", "))
            };
            let message = format!(
                "{owner} uses {}{times}, but {allowed}. Reason: {}",
                uses[0].operation, policy.reason
            );
            let sites: Vec<_> = uses
                .iter()
                .map(|used| json!({"operation":used.operation,"path":used.site.path,"line":used.site.line,"column":used.site.column}))
                .collect();
            let evidence = json!({
                "policy": policy.name,
                "owner": owner,
                "restricted": restricted,
                "only_in": policy.only_in,
                "reason": policy.reason,
                "uses": sites,
            });
            let site = &uses[0].site;
            emit(out, config, context, RULE, site, message, evidence);
        }
    }
}

/// Everything a use inside a function may stand for: the paths, `Type::method`
/// for a method, and the functions or trait methods it runs.
fn names(program: &Program<'_>, used: &ResolvedUse) -> Vec<Name> {
    let mut names = written_names(&used.used, used.candidates.clone());
    names.extend(program.callee_names(used).into_iter().map(Name::method));
    names
}

fn written_names(used: &PathUse, candidates: BTreeSet<String>) -> Vec<Name> {
    if used.kind != UseKind::Method {
        return candidates.into_iter().map(Name::written).collect();
    }
    let method = &used.path;
    let types = candidates.into_iter();
    let mut names: Vec<Name> = types
        .map(|ty| Name::method(format!("{ty}::{method}")))
        .collect();
    if names.is_empty() {
        names.push(Name::method(format!("_::{method}")));
    }
    names
}
