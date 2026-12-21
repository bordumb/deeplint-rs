use crate::config::Config;
use crate::model::{Context, Coupling, Finding, Function, Site, StructureSnapshot};
use crate::rules_common::{
    Edge, ImportScopes, emit, module_display, prefix, resolve_path, resolved_call, span_site,
    unique_functions,
};
use crate::source::Inventory;
use quote::ToTokens;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use syn::spanned::Spanned;
use syn::visit::Visit;

pub(crate) fn evaluate_extended(
    inv: &Inventory,
    edges: &[Edge],
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let aliases = build_module_aliases(inv);
    let imports = ImportScopes::new(inv);
    transitive_crate_deps(inv, config, context, out);
    module_coupling_hubs(inv, edges, config, context, out);
    boundary_type_leakage(inv, &aliases, config, context, out);
    ambient_global_state(inv, &aliases, &imports, config, context, out);
    invariant_bypass_pub_fields(inv, config, context, out);
    overbroad_pub_visibility(inv, config, context, out);
    wildcard_reexports(inv, config, context, out);
    non_additive_features(inv, config, context, out);
    workspace_dependency_drift(inv, config, context, out);
    opaque_library_errors(inv, &aliases, config, context, out);
    library_panic_surface(inv, config, context, out);
    discarded_effect_results(inv, &imports, config, context, out);
    unsafe_containment(inv, config, context, out);
    blocking_in_async(inv, &aliases, config, context, out);
    kitchen_sink_traits(inv, config, context, out);
    test_isolation_hazards(inv, config, context, out);
}

pub(crate) fn build_structure_snapshot(inv: &Inventory, edges: &[Edge]) -> StructureSnapshot {
    let mut snapshot = StructureSnapshot::default();
    for pkg in inv.packages.iter().filter(|p| p.selected) {
        for dep in &pkg.dependencies {
            snapshot
                .crate_dependencies
                .insert(format!("{}->{}({})", pkg.name, dep.name, dep.kind));
        }
    }
    let mut importers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut outgoing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        let to_disp = module_display(&edge.to);
        snapshot
            .module_edges
            .insert(format!("{}->{to_disp}", edge.from));
        importers
            .entry(edge.to.clone())
            .or_default()
            .insert(edge.from.clone());
        outgoing
            .entry(edge.from.clone())
            .or_default()
            .insert(edge.to.clone());
    }
    let all_mods: BTreeSet<String> = importers.keys().chain(outgoing.keys()).cloned().collect();
    for module in all_mods {
        snapshot.module_coupling.insert(
            module.clone(),
            Coupling {
                fan_in: importers.get(&module).map_or(0, BTreeSet::len),
                fan_out: outgoing.get(&module).map_or(0, BTreeSet::len),
            },
        );
    }
    snapshot.unsafe_sites = inv
        .unsafe_sites
        .iter()
        .filter(|u| u.selected && !u.is_test)
        .count();
    snapshot.allow_attributes = inv
        .allow_attrs
        .iter()
        .filter(|a| a.selected && !a.is_test)
        .count();
    for item in inv.public_items.iter().filter(|i| i.selected && !i.is_test) {
        *snapshot
            .module_pub_items
            .entry(format!("{}|{}", item.target, item.module))
            .or_default() += 1;
    }
    snapshot
}

type ModuleAliasMap = BTreeMap<(String, String, String), BTreeSet<String>>;

fn build_module_aliases(inv: &Inventory) -> ModuleAliasMap {
    let mut map: ModuleAliasMap = BTreeMap::new();
    for import in &inv.imports {
        if let Some(alias) = &import.alias {
            let dest = if import.raw.starts_with("crate::")
                || import.raw.starts_with("self::")
                || import.raw.starts_with("super::")
            {
                resolve_path(&import.from, &import.raw)
            } else {
                import.raw.clone()
            };
            map.entry((import.target.clone(), import.from.clone(), alias.clone()))
                .or_default()
                .insert(dest);
        }
    }
    map
}

fn resolve_type_or_call(target: &str, module: &str, raw: &str, aliases: &ModuleAliasMap) -> String {
    if raw.starts_with("crate::") || raw.starts_with("self::") || raw.starts_with("super::") {
        return resolve_path(module, raw);
    }
    if let Some((head, tail)) = raw.split_once("::") {
        if let Some(dests) =
            aliases.get(&(target.to_string(), module.to_string(), head.to_string()))
            && dests.len() == 1
            && let Some(dest) = dests.iter().next()
        {
            return format!("{dest}::{tail}");
        }
    } else if let Some(dests) =
        aliases.get(&(target.to_string(), module.to_string(), raw.to_string()))
        && dests.len() == 1
        && let Some(dest) = dests.iter().next()
    {
        return dest.clone();
    }
    raw.to_string()
}

fn transitive_crate_deps(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for pkg in inv.packages.iter().filter(|p| p.selected) {
        for policy in &config.transitive_crate_policies {
            if !policy.packages.contains(&pkg.name) {
                continue;
            }
            for forbidden in &policy.forbidden {
                let Some(chain) = shortest_crate_chain(inv, &pkg.id, &pkg.name, forbidden) else {
                    continue;
                };
                let first_hop = chain.get(1).map(String::as_str).unwrap_or(forbidden);
                let site = pkg
                    .dependencies
                    .iter()
                    .find(|d| d.name == first_hop)
                    .and_then(|d| d.site.clone())
                    .unwrap_or_else(|| Site {
                        path: pkg.manifest_path.clone(),
                        line: 1,
                        column: 1,
                    });
                let depth = chain.len().saturating_sub(1);
                emit(
                    out,
                    config,
                    context,
                    "forbidden-transitive-crate-dependency",
                    &site,
                    format!(
                        "{} reaches forbidden crate {} via {} under policy {}. Investigate decoupling the intermediate dependency or gating it behind an adapter feature; retain if the transitive crate is intentionally shared.",
                        pkg.name,
                        forbidden,
                        chain.join(" -> "),
                        policy.name
                    ),
                    json!({"policy":policy.name,"package":pkg.name,"dependency":forbidden,"chain":chain,"depth":depth,"direct":depth == 1}),
                );
            }
        }
    }
}

fn shortest_crate_chain(
    inv: &Inventory,
    root_id: &str,
    root_name: &str,
    forbidden: &str,
) -> Option<Vec<String>> {
    let mut queue = VecDeque::from([(root_id.to_string(), vec![root_name.to_string()])]);
    let mut seen = BTreeSet::from([root_id.to_string()]);
    while let Some((current_id, chain)) = queue.pop_front() {
        let is_root = chain.len() == 1;
        let mut neighbors: Vec<(String, String)> = inv
            .resolved_deps
            .get(&current_id)
            .into_iter()
            .flatten()
            .filter(|(_, kinds)| {
                is_root || kinds.is_empty() || kinds.iter().any(|k| k == "normal" || k == "build")
            })
            .filter_map(|(dep_id, _)| {
                let dep_name = inv.package_names.get(dep_id)?;
                Some((dep_name.clone(), dep_id.clone()))
            })
            .collect();
        neighbors.sort();
        for (dep_name, dep_id) in neighbors {
            let mut next_chain = chain.clone();
            next_chain.push(dep_name.clone());
            if dep_name == forbidden {
                return Some(next_chain);
            }
            if seen.insert(dep_id.clone()) {
                queue.push_back((dep_id, next_chain));
            }
        }
    }
    None
}

fn module_coupling_hubs(
    inv: &Inventory,
    edges: &[Edge],
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let min_in = config.review.module_hub_fan_in.unwrap_or(4);
    let min_out = config.review.module_hub_fan_out.unwrap_or(4);
    let (importers, imports) = coupling_maps(edges);
    let mut emitted = BTreeSet::new();
    for module in inv.modules.iter().filter(|m| m.selected) {
        let key = format!("{}|{}", module.target, module.name);
        if !emitted.insert(key.clone()) {
            continue;
        }
        let fan_in = importers.get(&key).map_or(0, BTreeSet::len);
        let fan_out = imports.get(&key).map_or(0, BTreeSet::len);
        if fan_in < min_in || fan_out < min_out {
            continue;
        }
        let site = &module.site;
        let importer_list: Vec<&str> = importers
            .get(&key)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        let import_list: Vec<&str> = imports
            .get(&key)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        emit(
            out,
            config,
            context,
            "module-coupling-hub",
            site,
            format!(
                "{} has fan-in {} and fan-out {}. Investigate splitting unrelated responsibilities so callers depend on narrower modules; retain if this module intentionally coordinates peers.",
                module.name, fan_in, fan_out
            ),
            json!({"owner":module.name,"target":module.target,"fan_in":fan_in,"fan_out":fan_out,"importers":importer_list,"imports":import_list}),
        );
    }
}

fn coupling_maps(
    edges: &[Edge],
) -> (
    BTreeMap<String, BTreeSet<String>>,
    BTreeMap<String, BTreeSet<String>>,
) {
    let mut importers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in edges {
        importers
            .entry(edge.to.clone())
            .or_default()
            .insert(module_display(&edge.from).to_string());
        imports
            .entry(edge.from.clone())
            .or_default()
            .insert(module_display(&edge.to).to_string());
    }
    (importers, imports)
}

fn boundary_type_leakage(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for policy in &config.type_boundary_policies {
        check_fn_type_leakage(inv, policy, aliases, config, context, out);
        check_struct_type_leakage(inv, policy, aliases, config, context, out);
    }
}

struct LeakCheck<'a> {
    policy: &'a crate::config::TypeBoundaryPolicy,
    target: &'a str,
    module: &'a str,
    aliases: &'a ModuleAliasMap,
    config: &'a Config,
    context: &'a Context,
}

fn check_fn_type_leakage(
    inv: &Inventory,
    policy: &crate::config::TypeBoundaryPolicy,
    aliases: &ModuleAliasMap,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for f in inv
        .functions
        .iter()
        .filter(|f| f.selected && f.is_public && !f.is_test)
    {
        if !policy.modules.iter().any(|m| prefix(m, &f.module, "::")) {
            continue;
        }
        let check = LeakCheck {
            policy,
            target: &f.target,
            module: &f.module,
            aliases,
            config,
            context,
        };
        check_leaked_types(&check, &f.name, &f.site, &f.param_types, "parameter", out);
        check_leaked_types(
            &check,
            &f.name,
            &f.site,
            &f.return_type_paths,
            "return",
            out,
        );
    }
}

fn check_struct_type_leakage(
    inv: &Inventory,
    policy: &crate::config::TypeBoundaryPolicy,
    aliases: &ModuleAliasMap,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for s in inv
        .structs
        .iter()
        .filter(|s| s.selected && s.is_public && !s.is_test)
    {
        if !policy.modules.iter().any(|m| prefix(m, &s.module, "::")) {
            continue;
        }
        let check = LeakCheck {
            policy,
            target: &s.target,
            module: &s.module,
            aliases,
            config,
            context,
        };
        for field in &s.pub_fields {
            let owner = format!("{}::{}", s.name, field.name);
            check_leaked_types(&check, &owner, &field.site, &field.type_paths, "field", out);
        }
    }
}

fn check_leaked_types(
    check: &LeakCheck<'_>,
    owner: &str,
    site: &Site,
    type_paths: &[String],
    position: &'static str,
    out: &mut Vec<Finding>,
) {
    let mut reported = BTreeSet::new();
    for raw in type_paths {
        let resolved = resolve_type_or_call(check.target, check.module, raw, check.aliases);
        if !check
            .policy
            .forbidden
            .iter()
            .any(|forb| prefix(forb, &resolved, "::"))
        {
            continue;
        }
        if !reported.insert(resolved.clone()) {
            continue;
        }
        emit(
            out,
            check.config,
            check.context,
            "boundary-type-leakage",
            site,
            format!(
                "{} exposes {} ({}) in a public {} under policy {}. Consider wrapping it in a domain-owned type; retain if callers are meant to depend on this external contract.",
                owner, raw, resolved, position, check.policy.name
            ),
            json!({"policy":check.policy.name,"owner":owner,"leaked_type":raw,"resolved_type":resolved,"position":position}),
        );
    }
}

fn ambient_global_state(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    imports: &ImportScopes,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    ambient_statics_rule(inv, config, context, out);
    ambient_calls_rule(inv, aliases, imports, config, context, out);
}

fn is_ambient_allowed(module: &str, config: &Config) -> bool {
    config
        .review
        .ambient_allowed_modules
        .iter()
        .any(|m| prefix(m, module, "::"))
}

fn ambient_statics_rule(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for st in inv.ambient_statics.iter().filter(|s| {
        s.selected && s.is_library && !s.is_test && !is_ambient_allowed(&s.module, config)
    }) {
        emit(
            out,
            config,
            context,
            "ambient-global-state",
            &st.site,
            format!(
                "{} declares ambient global state ({}). Investigate injecting state explicitly for testability; retain or add to ambient_allowed_modules if process-wide state is intentional.",
                st.owner, st.kind
            ),
            json!({"owner":st.owner,"module":st.module,"ambient_kind":st.kind}),
        );
    }
}

fn ambient_calls_rule(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    imports: &ImportScopes,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for f in inv.functions.iter().filter(|f| {
        f.selected && f.is_library && !f.is_test && !is_ambient_allowed(&f.module, config)
    }) {
        let mut calls = AmbientCallCollector::default();
        calls.visit_block(&f.body);
        let mut reported = BTreeSet::new();
        for (raw, span) in calls.calls {
            let mut resolved = resolve_type_or_call(&f.target, &f.module, &raw, aliases);
            if !is_ambient_call(&resolved)
                && let Some(via_glob) = imports.resolve_via_globs(&f.module, &raw)
            {
                resolved = via_glob;
            }
            if !is_ambient_call(&resolved) || !reported.insert(resolved.clone()) {
                continue;
            }
            let site = span_site(f, span);
            emit(
                out,
                config,
                context,
                "ambient-global-state",
                &site,
                format!(
                    "{} reads ambient process state via {}. Consider passing configuration or clock inputs explicitly; retain or allowlist this module if it owns bootstrap.",
                    f.name, resolved
                ),
                json!({"owner":f.name,"module":f.module,"ambient_kind":resolved,"call_line":site.line}),
            );
        }
    }
}

#[derive(Default)]
struct AmbientCallCollector {
    calls: Vec<(String, proc_macro2::Span)>,
}

impl<'ast> Visit<'ast> for AmbientCallCollector {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func {
            let rendered = p.path.to_token_stream().to_string().replace(' ', "");
            self.calls.push((rendered, node.span()));
        }
        syn::visit::visit_expr_call(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if matches!(
            node.method.to_string().as_str(),
            "spawn_blocking" | "unblock"
        ) {
            return;
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

fn is_ambient_call(resolved: &str) -> bool {
    matches!(
        resolved,
        "std::env::var"
            | "std::env::var_os"
            | "std::env::vars"
            | "std::env::vars_os"
            | "std::env::args"
            | "std::env::args_os"
            | "std::time::SystemTime::now"
    )
}

fn invariant_bypass_pub_fields(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut validators: BTreeMap<(&str, &str), BTreeSet<&str>> = BTreeMap::new();
    for v in inv.validators.iter().filter(|v| v.selected) {
        validators
            .entry((v.module.as_str(), v.struct_name.as_str()))
            .or_default()
            .insert(v.method_name.as_str());
    }
    for s in inv
        .structs
        .iter()
        .filter(|s| s.selected && s.is_externally_visible && !s.is_test && !s.pub_fields.is_empty())
    {
        let Some(methods) = validators.get(&(s.module.as_str(), s.name.as_str())) else {
            continue;
        };
        let pub_fields: Vec<&str> = s.pub_fields.iter().map(|f| f.name.as_str()).collect();
        let method_list: Vec<&str> = methods.iter().copied().collect();
        emit(
            out,
            config,
            context,
            "invariant-bypass-pub-fields",
            &s.site,
            format!(
                "{} exposes pub fields alongside fallible constructors/validators ({}). Can callers bypass validation via struct literals? Make fields private or pub(crate); retain if this is a wire DTO.",
                s.name,
                method_list.join(", ")
            ),
            json!({"owner":s.name,"pub_fields":pub_fields,"validators":method_list}),
        );
    }
}

fn overbroad_pub_visibility(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let lib_sites: BTreeSet<(&str, usize, &str)> = inv
        .public_items
        .iter()
        .filter(|i| i.is_library)
        .map(|i| (i.site.path.as_str(), i.site.line, i.kind))
        .collect();
    for item in inv
        .public_items
        .iter()
        .filter(|i| i.selected && !i.is_test && !i.is_ffi)
    {
        let is_internal_cfg = config
            .review
            .internal_modules
            .iter()
            .any(|m| prefix(m, &item.module, "::"));
        let reason = if item.is_bin && !item.is_library {
            if lib_sites.contains(&(item.site.path.as_str(), item.site.line, item.kind)) {
                continue;
            }
            "binary-target"
        } else if is_internal_cfg {
            "internal-module"
        } else {
            continue;
        };
        emit(
            out,
            config,
            context,
            "overbroad-pub-visibility",
            &item.site,
            format!(
                "{} is declared pub in a {}. Investigate narrowing visibility to pub(crate) or private; retain pub if the file is shared with a public library surface.",
                item.name,
                reason.replace('-', " ")
            ),
            json!({"owner":item.name,"kind":item.kind,"reason":reason}),
        );
    }
}

fn wildcard_reexports(inv: &Inventory, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    for import in inv.imports.iter().filter(|i| {
        i.selected
            && i.public
            && i.module_level
            && i.raw.ends_with("::*")
            && !i.target.contains(":test:")
    }) {
        if import.from == "prelude" || import.from.ends_with("::prelude") {
            continue;
        }
        emit(
            out,
            config,
            context,
            "wildcard-reexport",
            &import.site,
            format!(
                "{} re-exports {} with a wildcard. Consider listing re-exported symbols explicitly to keep the public contract clear; retain in a curated prelude module.",
                import.from, import.raw
            ),
            json!({"from_module":import.from,"target":import.target,"raw_path":import.raw}),
        );
    }
}

fn non_additive_features(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut seen_neg = BTreeSet::new();
    for fc in inv.feature_cfgs.iter().filter(|f| {
        f.selected && f.negated && !f.is_non_prod && !f.is_noop_macro && f.feature != "std"
    }) {
        if !seen_neg.insert((&fc.module, &fc.feature)) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "non-additive-feature",
            &fc.site,
            format!(
                "#[cfg(not(feature = {:?}))] makes feature selection non-additive. Investigate modeling backends additively so workspace feature unification stays sound; retain for binary-only switches.",
                fc.feature
            ),
            json!({"kind":"negated-feature","features":[fc.feature],"module":fc.module}),
        );
    }
    let mut seen_excl = BTreeSet::new();
    for eg in inv
        .exclusive_feature_guards
        .iter()
        .filter(|e| e.selected && !e.is_non_prod)
    {
        if !seen_excl.insert((&eg.module, &eg.features)) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "non-additive-feature",
            &eg.site,
            format!(
                "compile_error! forbids enabling features {} together, breaking Cargo additive feature unification. Consider additive opt-in types or runtime configuration; retain for binary-only mutually exclusive backends.",
                eg.features.join(" and ")
            ),
            json!({"kind":"mutually-exclusive-features","features":eg.features,"module":eg.module}),
        );
    }
}

fn workspace_dependency_drift(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    undeclared_feature_cfgs(inv, config, context, out);
    bypasses_workspace_deps(inv, config, context, out);
    cross_member_dep_drift(inv, config, context, out);
}

fn undeclared_feature_cfgs(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let declared: BTreeMap<&str, &BTreeSet<String>> = inv
        .packages
        .iter()
        .map(|p| (p.name.as_str(), &p.declared_features))
        .collect();
    let mut seen = BTreeSet::new();
    for fc in inv.feature_cfgs.iter().filter(|f| f.selected) {
        let Some(features) = declared.get(fc.package.as_str()) else {
            continue;
        };
        if features.contains(&fc.feature) || !seen.insert((&fc.package, &fc.module, &fc.feature)) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "workspace-dependency-drift",
            &fc.site,
            format!(
                "#[cfg(feature = {:?})] is not declared in {}'s Cargo.toml [features]. Declare the feature or remove the dead gate; retain only if injected by custom rustc cfg flags.",
                fc.feature, fc.package
            ),
            json!({"kind":"undeclared-feature","package":fc.package,"feature":fc.feature,"module":fc.module}),
        );
    }
}

fn bypasses_workspace_deps(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    if inv.workspace_dependencies.is_empty() {
        return;
    }
    for pkg in inv.packages.iter().filter(|p| p.selected) {
        for dep in &pkg.dependencies {
            let inherited = pkg.workspace_inherited_deps.contains(&dep.name)
                || dep
                    .rename
                    .as_deref()
                    .is_some_and(|r| pkg.workspace_inherited_deps.contains(r));
            if !inv.workspace_dependencies.contains(&dep.name) || inherited {
                continue;
            }
            let Some(site) = &dep.site else { continue };
            emit(
                out,
                config,
                context,
                "workspace-dependency-drift",
                site,
                format!(
                    "{} declares {} directly instead of inheriting from [workspace.dependencies]. Use `workspace = true` to keep versions aligned; retain if this crate intentionally pins a separate requirement.",
                    pkg.name, dep.name
                ),
                json!({"kind":"bypasses-workspace-dependencies","package":pkg.name,"dependency":dep.name,"req":dep.req}),
            );
        }
    }
}

fn cross_member_dep_drift(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    if inv.packages.len() < 2 {
        return;
    }
    let mut by_dep: BTreeMap<
        (&str, &str),
        Vec<(&crate::source::Package, &crate::source::Dependency)>,
    > = BTreeMap::new();
    for pkg in &inv.packages {
        for dep in &pkg.dependencies {
            by_dep
                .entry((dep.name.as_str(), dep.kind.as_str()))
                .or_default()
                .push((pkg, dep));
        }
    }
    for ((dep_name, _), entries) in by_dep {
        let distinct_pkgs: BTreeSet<&str> = entries.iter().map(|(p, _)| p.name.as_str()).collect();
        if distinct_pkgs.len() < 2 {
            continue;
        }
        emit_version_drift(dep_name, &entries, config, context, out);
        emit_default_features_drift(dep_name, &entries, config, context, out);
    }
}

fn emit_version_drift(
    dep_name: &str,
    entries: &[(&crate::source::Package, &crate::source::Dependency)],
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let reqs: BTreeSet<&str> = entries.iter().map(|(_, d)| d.req.as_str()).collect();
    if reqs.len() <= 1 {
        return;
    }
    let req_list: Vec<&str> = reqs.iter().copied().collect();
    for (pkg, dep) in entries.iter().filter(|(p, _)| p.selected) {
        let Some(site) = &dep.site else { continue };
        emit(
            out,
            config,
            context,
            "workspace-dependency-drift",
            site,
            format!(
                "{} declares {} {} while workspace members disagree ({}). Align via [workspace.dependencies]; retain if multiple major versions are intentionally coexisting.",
                pkg.name,
                dep_name,
                dep.req,
                req_list.join(", ")
            ),
            json!({"kind":"version-drift","package":pkg.name,"dependency":dep_name,"req":dep.req,"workspace_reqs":req_list}),
        );
    }
}

fn emit_default_features_drift(
    dep_name: &str,
    entries: &[(&crate::source::Package, &crate::source::Dependency)],
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let default_feats: BTreeSet<bool> = entries
        .iter()
        .map(|(_, d)| d.uses_default_features)
        .collect();
    if default_feats.len() <= 1 {
        return;
    }
    for (pkg, dep) in entries.iter().filter(|(p, _)| p.selected) {
        let Some(site) = &dep.site else { continue };
        emit(
            out,
            config,
            context,
            "workspace-dependency-drift",
            site,
            format!(
                "{} sets default-features={} for {} while another workspace member differs. Align feature settings across workspace members to avoid unintended feature unification; retain if intentional.",
                pkg.name, dep.uses_default_features, dep_name
            ),
            json!({"kind":"default-features-drift","package":pkg.name,"dependency":dep_name,"uses_default_features":dep.uses_default_features}),
        );
    }
}

fn opaque_library_errors(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for f in inv
        .functions
        .iter()
        .filter(|f| f.selected && f.is_public && f.is_library && !f.is_test && !f.is_doc_hidden)
    {
        if prefix("anyhow", &f.module, "::") {
            continue;
        }
        let Some(kind) = opaque_error_kind(f, aliases) else {
            continue;
        };
        emit(
            out,
            config,
            context,
            "opaque-library-error",
            &f.site,
            format!(
                "{} returns an opaque {} error in a public library signature. Investigate returning a concrete error enum so callers can match on failure variants; retain for application-internal helper crates.",
                f.name, kind
            ),
            json!({"owner":f.name,"signature_result":f.output.to_token_stream().to_string(),"opaque_kind":kind}),
        );
    }
}

fn opaque_error_kind(f: &Function, aliases: &ModuleAliasMap) -> Option<&'static str> {
    let syn::ReturnType::Type(_, ty) = &f.output else {
        return None;
    };
    for raw in &f.return_type_paths {
        let resolved = resolve_type_or_call(&f.target, &f.module, raw, aliases);
        if resolved == "anyhow::Result" || resolved == "anyhow::Error" {
            return Some("anyhow");
        }
    }
    if contains_boxed_dyn_error(ty) {
        return Some("boxed-dyn-error");
    }
    None
}

fn contains_boxed_dyn_error(ty: &syn::Type) -> bool {
    let mut visitor = BoxedDynErrorFinder(false);
    visitor.visit_type(ty);
    visitor.0
}

struct BoxedDynErrorFinder(bool);

impl<'ast> Visit<'ast> for BoxedDynErrorFinder {
    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if let Some(last) = node.path.segments.last()
            && last.ident == "Box"
            && let syn::PathArguments::AngleBracketed(args) = &last.arguments
            && let Some(syn::GenericArgument::Type(syn::Type::TraitObject(obj))) = args.args.first()
            && obj.bounds.iter().any(|b| {
                matches!(b, syn::TypeParamBound::Trait(tb) if tb.path.segments.last().is_some_and(|s| s.ident == "Error"))
            })
        {
            self.0 = true;
            return;
        }
        syn::visit::visit_type_path(self, node);
    }
}

fn library_panic_surface(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for f in inv
        .functions
        .iter()
        .filter(|f| f.selected && f.is_library && !f.is_test && !f.is_index_impl)
    {
        let mut visitor = PanicCollector::default();
        visitor.visit_block(&f.body);
        let Some((_, first_span)) = visitor.sites.first() else {
            continue;
        };
        let site = span_site(f, *first_span);
        let details: Vec<Value> = visitor
            .sites
            .iter()
            .map(|(kind, span)| {
                let loc = span_site(f, *span);
                json!({"kind":kind,"line":loc.line,"column":loc.column})
            })
            .collect();
        emit(
            out,
            config,
            context,
            "library-panic-surface",
            &site,
            format!(
                "{} has {} panic site(s) in library code. Investigate propagating Result or Option so callers can handle failure; retain expect() for locally proven infallible invariants.",
                f.name,
                visitor.sites.len()
            ),
            json!({"owner":f.name,"count":visitor.sites.len(),"sites":details}),
        );
    }
}

#[derive(Default)]
struct PanicCollector {
    sites: Vec<(&'static str, proc_macro2::Span)>,
}

impl<'ast> Visit<'ast> for PanicCollector {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == "unwrap" && node.args.is_empty() {
            self.sites.push(("unwrap", node.method.span()));
        } else if node.method == "expect" && node.args.len() == 1 {
            self.sites.push(("expect", node.method.span()));
        }
        syn::visit::visit_expr_method_call(self, node);
    }
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(last) = node.path.segments.last() {
            let kind = match last.ident.to_string().as_str() {
                "panic" => Some("panic!"),
                "todo" => Some("todo!"),
                "unimplemented" => Some("unimplemented!"),
                _ => None,
            };
            if let Some(kind) = kind {
                self.sites.push((kind, node.path.span()));
            }
        }
        syn::visit::visit_macro(self, node);
    }
}

fn discarded_effect_results(
    inv: &Inventory,
    imports: &ImportScopes,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    if config.effect_result_policies.is_empty() {
        return;
    }
    let functions = unique_functions(inv);
    for policy in &config.effect_result_policies {
        for f in inv.functions.iter().filter(|f| f.selected && !f.is_test) {
            check_discarded_in_fn(f, policy, &functions, imports, config, context, out);
        }
    }
}

fn check_discarded_in_fn(
    f: &Function,
    policy: &crate::config::EffectResultPolicy,
    functions: &BTreeMap<&str, &Function>,
    imports: &ImportScopes,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut collector = DiscardedResultCollector {
        function: f,
        functions,
        imports,
        callees: &policy.callees,
        hits: Vec::new(),
    };
    collector.visit_block(&f.body);
    let mut reported = BTreeSet::new();
    for (callee, discard_kind, span) in collector.hits {
        if !reported.insert((callee.clone(), discard_kind)) {
            continue;
        }
        let site = span_site(f, span);
        emit(
            out,
            config,
            context,
            "discarded-effect-result",
            &site,
            format!(
                "{} discards the result of configured effect callee {} via {} under policy {}. Propagate or handle the error explicitly; retain only for best-effort cleanup.",
                f.name, callee, discard_kind, policy.name
            ),
            json!({"policy":policy.name,"owner":f.name,"callee":callee,"discard_kind":discard_kind,"discard_line":site.line}),
        );
    }
}

struct DiscardedResultCollector<'a> {
    function: &'a Function,
    functions: &'a BTreeMap<&'a str, &'a Function>,
    imports: &'a ImportScopes,
    callees: &'a [String],
    hits: Vec<(String, &'static str, proc_macro2::Span)>,
}

impl DiscardedResultCollector<'_> {
    fn resolve_expr_callee(&self, expr: &syn::Expr) -> Option<String> {
        match expr {
            syn::Expr::Call(call) => {
                let syn::Expr::Path(p) = &*call.func else {
                    return None;
                };
                let raw = p.path.to_token_stream().to_string().replace(' ', "");
                let dest =
                    resolved_call(&self.function.module, &raw, self.functions, self.imports)?;
                self.callees.contains(&dest).then_some(dest)
            }
            syn::Expr::MethodCall(mc) if mc.method == "ok" && mc.args.is_empty() => {
                self.resolve_expr_callee(&mc.receiver)
            }
            syn::Expr::Await(aw) => self.resolve_expr_callee(&aw.base),
            _ => None,
        }
    }
}

impl<'ast> Visit<'ast> for DiscardedResultCollector<'_> {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        match node {
            syn::Stmt::Local(local) => {
                if matches!(local.pat, syn::Pat::Wild(_))
                    && let Some(init) = &local.init
                    && let Some(callee) = self.resolve_expr_callee(&init.expr)
                {
                    self.hits.push((callee, "let-underscore", local.span()));
                }
            }
            syn::Stmt::Expr(syn::Expr::MethodCall(mc), Some(_)) => {
                if mc.method == "ok"
                    && mc.args.is_empty()
                    && let Some(callee) = self.resolve_expr_callee(&mc.receiver)
                {
                    self.hits.push((callee, "dot-ok", mc.span()));
                }
            }
            _ => {}
        }
        syn::visit::visit_stmt(self, node);
    }
}

fn unsafe_containment(inv: &Inventory, config: &Config, context: &Context, out: &mut Vec<Finding>) {
    let enforce_modules = !config.review.unsafe_allowed_modules.is_empty();
    let mut reported = BTreeSet::new();
    for u in inv.unsafe_sites.iter().filter(|u| u.selected && !u.is_test) {
        let outside = enforce_modules
            && !config
                .review
                .unsafe_allowed_modules
                .iter()
                .any(|m| prefix(m, &u.module, "::"));
        if !outside && u.has_safety_comment {
            continue;
        }
        if !reported.insert((&u.owner, u.kind)) {
            continue;
        }
        let reason = match (outside, !u.has_safety_comment) {
            (true, true) => {
                "outside unsafe_allowed_modules and missing adjacent // SAFETY: comment"
            }
            (true, false) => "outside unsafe_allowed_modules",
            (false, true) => "missing adjacent // SAFETY: comment",
            (false, false) => continue,
        };
        emit(
            out,
            config,
            context,
            "unsafe-outside-allowed-modules",
            &u.site,
            format!(
                "{} uses {} ({}). Quarantine unsafe code into an allowed module and document the upheld safety invariant; retain if this module owns the low-level boundary.",
                u.owner, u.kind, reason
            ),
            json!({"owner":u.owner,"module":u.module,"kind":u.kind,"outside_allowed_modules":outside,"has_safety_comment":u.has_safety_comment}),
        );
    }
}

fn blocking_in_async(
    inv: &Inventory,
    aliases: &ModuleAliasMap,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    for f in inv.functions.iter().filter(|f| f.selected && !f.is_test) {
        let mut collector = BlockingCollector {
            in_async: f.is_async,
            calls: Vec::new(),
        };
        collector.visit_block(&f.body);
        let mut reported = BTreeSet::new();
        for (raw, span) in collector.calls {
            let resolved = resolve_type_or_call(&f.target, &f.module, &raw, aliases);
            if !is_blocking_call(&resolved) || !reported.insert(resolved.clone()) {
                continue;
            }
            let site = span_site(f, span);
            emit(
                out,
                config,
                context,
                "blocking-in-async",
                &site,
                format!(
                    "{} calls blocking API {} inside async code. Consider async I/O or offloading to spawn_blocking; retain if running on a dedicated blocking or single-threaded executor.",
                    f.name, resolved
                ),
                json!({"owner":f.name,"blocking_call":raw,"resolved_call":resolved,"call_line":site.line}),
            );
        }
    }
}

struct BlockingCollector {
    in_async: bool,
    calls: Vec<(String, proc_macro2::Span)>,
}

impl<'ast> Visit<'ast> for BlockingCollector {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_expr_async(&mut self, node: &'ast syn::ExprAsync) {
        let prev = self.in_async;
        self.in_async = true;
        syn::visit::visit_expr_async(self, node);
        self.in_async = prev;
    }
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func {
            let rendered = p.path.to_token_stream().to_string().replace(' ', "");
            let last = p
                .path
                .segments
                .last()
                .map(|s| s.ident.to_string())
                .unwrap_or_default();
            if matches!(last.as_str(), "spawn_blocking" | "unblock") {
                return;
            }
            if self.in_async {
                self.calls.push((rendered, node.span()));
            }
        }
        syn::visit::visit_expr_call(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if matches!(
            node.method.to_string().as_str(),
            "spawn_blocking" | "unblock"
        ) {
            return;
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

fn is_blocking_call(resolved: &str) -> bool {
    resolved.starts_with("std::fs::")
        || matches!(
            resolved,
            "std::thread::sleep"
                | "std::process::Command::new"
                | "std::net::TcpStream::connect"
                | "std::net::TcpListener::bind"
                | "std::net::UdpSocket::bind"
                | "std::sync::Mutex::lock"
                | "std::sync::RwLock::read"
                | "std::sync::RwLock::write"
        )
}

fn kitchen_sink_traits(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let threshold = config.review.kitchen_sink_trait_methods.unwrap_or(10);
    for t in inv.traits.iter().filter(|t| t.selected && !t.is_sealed) {
        if t.required_methods.len() < threshold {
            continue;
        }
        emit(
            out,
            config,
            context,
            "kitchen-sink-trait",
            &t.site,
            format!(
                "{} declares {} required methods (threshold {}). Consider splitting by caller-facing capability so implementations and test doubles stay focused; retain for cohesive visitor or protocol traits.",
                t.name,
                t.required_methods.len(),
                threshold
            ),
            json!({"owner":t.name,"required_methods":t.required_methods.len(),"total_methods":t.total_methods,"threshold":threshold,"method_names":t.required_methods}),
        );
    }
}

fn test_isolation_hazards(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut reported = BTreeSet::new();
    for h in inv.test_hazards.iter().filter(|h| h.selected) {
        if !reported.insert((&h.owner, h.hazard_kind, &h.detail)) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "test-isolation-hazard",
            &h.site,
            format!(
                "{} has a test isolation hazard ({}: {}). Prefer per-test tempdirs, injected config, and documented #[ignore = \"reason\"]; retain if the test is explicitly serialized.",
                h.owner, h.hazard_kind, h.detail
            ),
            json!({"owner":h.owner,"hazard_kind":h.hazard_kind,"detail":h.detail,"line":h.site.line}),
        );
    }
}
