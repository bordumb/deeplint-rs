//! Keeps configured modules free of IO: what they use directly, what they
//! reach through helpers, and async code.

use crate::call_resolution::{Call, Program, Scope};
use crate::config::{Config, SansIoPolicy};
use crate::io_operations::{self as io, path_kind};
use crate::model::{Context, Finding, Function, PathUse, Site, UseKind};
use crate::rules_common::{emit, prefix};
use crate::source::Inventory;
use crate::source_path_uses::item_uses;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const RULE: &str = "sans-io-boundary";

pub(crate) fn evaluate_sans_io(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    if config.sans_io_policies.is_empty() {
        return;
    }
    let mut program = Program::new(inv);
    for policy in &config.sans_io_policies {
        let mut check = Check {
            policy,
            config,
            context,
            used: BTreeSet::new(),
            named: BTreeMap::new(),
            out,
        };
        check.items(&program, inv);
        for index in 0..inv.functions.len() {
            check.function(&mut program, index);
        }
        check.unused_imports(&program, inv);
        check.named_uses();
    }
}

/// The kind of everything that only the policy calls IO.
const NAMED: &str = "forbidden by the policy";

/// One thing a function or item does that a sans-IO core should not.
#[derive(Clone)]
struct Operation {
    path: String,
    kind: &'static str,
    site: Site,
    /// It runs when the code runs, unlike a type that is only named.
    runs: bool,
}

struct Check<'a> {
    policy: &'a SansIoPolicy,
    config: &'a Config,
    context: &'a Context,
    /// Module and operation pairs that already have a finding.
    used: BTreeSet<(String, String)>,
    /// Uses of what the policy forbids by name, by module and entry.
    named: BTreeMap<(String, String), Vec<(String, Operation)>>,
    out: &'a mut Vec<Finding>,
}

impl Check<'_> {
    fn covers(&self, module: &str) -> bool {
        let modules = &self.policy.modules;
        modules.iter().any(|core| prefix(core, module, "::"))
    }

    fn allows(&self, path: &str) -> bool {
        let allowed = &self.policy.allowed;
        allowed.iter().any(|entry| prefix(entry, path, "::"))
    }

    fn items(&mut self, program: &Program<'_>, inv: &Inventory) {
        let mut by_owner: BTreeMap<(&str, String), Vec<Operation>> = BTreeMap::new();
        for found in inv.declarations.iter().filter(|found| found.selected) {
            if !self.covers(&found.module) || found.is_test {
                continue;
            }
            for (owner, used) in item_uses(&found.path, &found.item) {
                let scope = Scope {
                    target: &found.target,
                    module: &found.module,
                    owner: &owner,
                };
                let candidates = program.candidates(&scope, &used);
                let operation = self.operation(&used, &candidates, program);
                by_owner
                    .entry((&found.module, owner))
                    .or_default()
                    .extend(operation);
            }
        }
        for ((module, owner), operations) in by_owner {
            self.direct(module, &format!("{module}::{owner}"), operations);
        }
    }

    fn function(&mut self, program: &mut Program<'_>, index: usize) {
        let f = program.functions[index];
        if !f.selected || f.is_test || !self.covers(&f.module) || self.allows(&f.name) {
            return;
        }
        if f.is_async {
            let operation = Operation {
                path: "async fn".to_string(),
                kind: "async",
                site: f.site.clone(),
                runs: true,
            };
            self.direct(&f.module, &f.name, vec![operation]);
        }
        let operations = self.operations(program, index);
        self.direct(&f.module, &f.name, operations);
        // One finding per method, however many types implement its trait.
        let mut reported = BTreeSet::new();
        for call in program.calls(index) {
            let name = &program.functions[call.callee].name;
            let key = call.through.as_ref().unwrap_or(name).clone();
            if self.is_followed(program, &call)
                && !reported.contains(&key)
                && self.hidden(program, f, call)
            {
                reported.insert(key);
            }
        }
    }

    /// Helpers inside the core are checked themselves, so tracing stops there.
    fn is_followed(&self, program: &Program<'_>, call: &Call) -> bool {
        let f = program.functions[call.callee];
        let is_allowed = call.through.as_ref().is_some_and(|path| self.allows(path));
        !f.is_test && !is_allowed && !self.covers(&f.module) && !self.allows(&f.name)
    }

    fn operations(&self, program: &mut Program<'_>, index: usize) -> Vec<Operation> {
        let uses = program.uses(index);
        uses.iter()
            .filter_map(|found| self.operation(&found.used, &found.candidates, program))
            .collect()
    }

    fn operation(
        &self,
        used: &PathUse,
        candidates: &BTreeSet<String>,
        program: &Program<'_>,
    ) -> Option<Operation> {
        let (path, kind) = match used.kind {
            UseKind::Async if self.policy.allow_async => return None,
            UseKind::Async => (used.path.clone(), "async"),
            UseKind::Method => {
                let handle = candidates
                    .iter()
                    .find_map(|ty| Some((format!("{ty}::{}", used.path), self.kind(ty)?)));
                handle.or_else(|| method_by_name(used, candidates, program))?
            }
            UseKind::Macro => {
                let name = used.path.rsplit("::").next()?;
                let named = candidates.iter().find(|path| self.is_named(path));
                match (named, io::macro_kind(name)) {
                    (Some(path), _) => (format!("{path}!"), NAMED),
                    (None, kind) => (format!("{name}!"), kind?),
                }
            }
            UseKind::Call | UseKind::Value | UseKind::Type => candidates
                .iter()
                .find_map(|path| Some((path.clone(), self.kind(path)?)))?,
        };
        (!self.allows(&path)).then(|| Operation {
            path,
            kind,
            site: used.site.clone(),
            runs: used.kind != UseKind::Type,
        })
    }

    fn kind(&self, path: &str) -> Option<&'static str> {
        path_kind(path).or_else(|| self.is_named(path).then_some(NAMED))
    }

    fn is_named(&self, path: &str) -> bool {
        let forbidden = &self.policy.forbidden;
        forbidden.iter().any(|entry| prefix(entry, path, "::"))
    }

    fn direct(&mut self, module: &str, owner: &str, operations: Vec<Operation>) {
        let mut reported = BTreeSet::new();
        for operation in &operations {
            // `TcpStream::connect` already says everything `TcpStream` would.
            let is_implied = operations.iter().any(|other| {
                other.path != operation.path && prefix(&operation.path, &other.path, "::")
            });
            let skipped = operation.kind == "async" && self.policy.allow_async;
            if is_implied || skipped || !reported.insert(&operation.path) {
                continue;
            }
            self.used
                .insert((module.to_string(), operation.path.clone()));
            if operation.kind == NAMED {
                self.name(module, owner, operation);
                continue;
            }
            let shape = if operation.kind == "async" {
                "async"
            } else {
                "direct"
            };
            let message = format!(
                "{owner} uses {} ({}) inside a sans-IO module. {}",
                operation.path,
                operation.kind,
                advice(operation.kind)
            );
            self.report(shape, owner, operation, &[], &operation.site, message);
        }
    }

    fn name(&mut self, module: &str, owner: &str, operation: &Operation) {
        let mut entries = self.policy.forbidden.iter();
        if let Some(entry) = entries.find(|entry| prefix(entry, &operation.path, "::")) {
            self.named
                .entry((module.to_string(), entry.clone()))
                .or_default()
                .push((owner.to_string(), operation.clone()));
        }
    }

    /// A module built on a forbidden crate is one problem, not one per use.
    fn named_uses(&mut self) {
        for ((module, entry), mut uses) in std::mem::take(&mut self.named) {
            uses.sort_by_key(|(_, used)| (used.site.path.clone(), used.site.line));
            let Some((owner, first)) = uses.first() else {
                continue;
            };
            let message = format!(
                "{module} uses {entry} in {} places, first {} in {owner}. {}",
                uses.len(),
                first.path,
                advice(NAMED)
            );
            let sites: Vec<_> = uses
                .iter()
                .map(|(owner, used)| json!({"owner":owner,"operation":used.path,"path":used.site.path,"line":used.site.line}))
                .collect();
            let evidence = json!({
                "policy": self.policy.name,
                "owner": module,
                "shape": "direct",
                "io_kind": NAMED,
                "operation": entry,
                "uses": sites,
            });
            let site = first.site.clone();
            emit(
                self.out,
                self.config,
                self.context,
                RULE,
                &site,
                message,
                evidence,
            );
        }
    }

    /// Report the shortest way from `f` through a call to IO, if there is one.
    fn hidden(&mut self, program: &mut Program<'_>, f: &Function, start: Call) -> bool {
        let mut seen = BTreeSet::from([start.callee]);
        let mut queue = VecDeque::from([vec![start]]);
        while let Some(path) = queue.pop_front() {
            let Some(current) = path.last().map(|call| call.callee) else {
                continue;
            };
            let operations = self.operations(program, current);
            let found = operations
                .into_iter()
                .find(|operation| operation.runs && operation.kind != "async");
            if let Some(operation) = found {
                self.report_path(program, f, &path, &operation);
                return true;
            }
            for next in program.calls(current) {
                if self.is_followed(program, &next) && seen.insert(next.callee) {
                    let mut longer = path.clone();
                    longer.push(next);
                    queue.push_back(longer);
                }
            }
        }
        false
    }

    fn report_path(
        &mut self,
        program: &Program<'_>,
        f: &Function,
        path: &[Call],
        operation: &Operation,
    ) {
        let steps: Vec<(String, Site)> = path
            .iter()
            .map(|call| {
                (
                    program.functions[call.callee].name.clone(),
                    call.site.clone(),
                )
            })
            .collect();
        let route: Vec<&str> = steps.iter().map(|(name, _)| name.as_str()).collect();
        let traits: Vec<&str> = path.iter().filter_map(|c| c.through.as_deref()).collect();
        let (shape, note, advice) = match traits.first() {
            None => ("hidden", String::new(), advice(operation.kind)),
            Some(method) => (
                "trait",
                format!(", one implementation of {method}"),
                "Ask for the data and return, or take it as input, so the core never waits on IO; list the trait under allowed if injecting it is the design.",
            ),
        };
        let message = format!(
            "{} reaches {} ({}) through {}{note}. {advice}",
            f.name,
            operation.path,
            operation.kind,
            route.join(" -> "),
        );
        self.report(shape, &f.name, operation, &steps, &path[0].site, message);
    }

    /// An import that no checked function or item explains still brings IO in.
    fn unused_imports(&mut self, program: &Program<'_>, inv: &Inventory) {
        for import in inv.imports.iter().filter(|import| import.selected) {
            if !self.covers(&import.from) || program.is_test_target(&import.target) {
                continue;
            }
            for path in program.imported(import) {
                let Some(kind) = self.kind(&path).filter(|_| !self.allows(&path)) else {
                    continue;
                };
                let base = path.trim_end_matches("::*");
                let explained = self
                    .used
                    .iter()
                    .any(|(module, used)| *module == import.from && prefix(base, used, "::"));
                if explained {
                    continue;
                }
                let operation = Operation {
                    path: path.clone(),
                    kind,
                    site: import.site.clone(),
                    runs: false,
                };
                if kind == NAMED {
                    self.name(&import.from, &import.from, &operation);
                    continue;
                }
                let message = format!(
                    "{} imports {path} ({kind}) into a sans-IO module. {}",
                    import.from,
                    advice(kind)
                );
                let site = &import.site;
                self.report("import", &import.from, &operation, &[], site, message);
            }
        }
    }

    fn report(
        &mut self,
        shape: &str,
        owner: &str,
        operation: &Operation,
        steps: &[(String, Site)],
        site: &Site,
        message: String,
    ) {
        let mut call_path = vec![owner];
        call_path.extend(steps.iter().map(|(name, _)| name.as_str()));
        call_path.push(&operation.path);
        let sites = steps.iter().map(|(_, site)| site);
        let call_sites: Vec<_> = sites
            .chain([&operation.site])
            .map(|site| json!({"path":site.path,"line":site.line,"column":site.column}))
            .collect();
        let evidence = json!({
            "policy": self.policy.name,
            "owner": owner,
            "shape": shape,
            "io_kind": operation.kind,
            "operation": operation.path,
            "call_path": call_path,
            "call_sites": call_sites,
        });
        emit(
            self.out,
            self.config,
            self.context,
            RULE,
            site,
            message,
            evidence,
        );
    }
}

/// `path.exists()` when the receiver is a path or, failing any type, when no
/// workspace type has such a method.
fn method_by_name(
    used: &PathUse,
    types: &BTreeSet<String>,
    program: &Program<'_>,
) -> Option<(String, &'static str)> {
    let (kind, path) = io::method_kind(&used.path).filter(|_| !used.has_arguments)?;
    let is_likely = types.is_empty() && !program.defines_method(&used.path);
    let is_known = types.iter().any(|ty| io::is_plain_receiver(ty));
    (is_likely || is_known).then(|| (path.to_string(), kind))
}

fn advice(kind: &str) -> &'static str {
    match kind {
        io::CLOCK => "Take the current time as an argument.",
        io::RANDOMNESS => "Take the value or a seeded generator as an argument.",
        io::ENVIRONMENT => "Read it at startup and pass the value in.",
        io::CONSOLE => "Return the text or event and let the caller print it.",
        "async" => {
            "Let the caller wait, and pass the result in; set allow_async if this module may be async."
        }
        _ => {
            "Take the data as input and return the effect for the caller to perform; list it under allowed if this module owns it."
        }
    }
}
