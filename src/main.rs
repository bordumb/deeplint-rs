use clap::{Parser, Subcommand};
use config::{Config, RULES, RestrictedUsePolicy};
use deeplint_rs::source_guardrails::read_guardrails;
use deeplint_rs::{compare, config, model, rules, similar, skills, source};
use model::{Context, Diagnostic, StructureSnapshot};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "deeplint-rs",
    version,
    about = "Finds Rust code that works but will be hard to change, reuse or trust later",
    after_help = START
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

const START: &str = "\
Where to start:
  1. deeplint-rs check                     scan the workspace in this folder
  2. deeplint-rs skills triage-findings    decide which findings are worth fixing
  3. deeplint-rs skills configure-rules    make the project's own design rules part of the check
  4. deeplint-rs skills write-report       write a detailed report, only if the user wants one

Findings are questions, not orders. The guides are built in and work offline.
Exit status: 0 no errors, 1 a rule set to error was broken, 2 the scan was incomplete or the command failed.";

#[derive(Subcommand)]
enum Command {
    /// Scan a Cargo workspace and report findings
    Check {
        /// Files or folders to report on; the whole workspace by default
        #[arg(value_name = "PATH")]
        paths: Vec<PathBuf>,
        /// ndjson has the evidence behind each finding
        #[arg(long, default_value = "text", value_parser = ["text", "ndjson"])]
        format: String,
        /// Files to read at the same time
        #[arg(short = 'n', long, default_value_t = 1)]
        jobs: usize,
        /// Target triple to analyze; this computer's by default
        #[arg(long)]
        target: Option<String>,
        /// Cargo feature to turn on; repeat for more
        #[arg(long = "feature")]
        features: Vec<String>,
        /// Leave out the default Cargo features
        #[arg(long)]
        no_default_features: bool,
    },
    /// Describe one rule, or list all rules
    Explain {
        /// Rule name, such as silent-fallback
        rule: Option<String>,
    },
    /// Show what changed between two saved ndjson reports
    Compare {
        /// Report from before the change
        base: PathBuf,
        /// Report from after the change
        candidate: PathBuf,
        #[arg(long, default_value = "text", value_parser = ["text", "ndjson"])]
        format: String,
        /// A renamed function or module, as OLD=NEW; repeat for more
        #[arg(long = "move")]
        moves: Vec<String>,
    },
    /// Read the built-in guides, or list them
    Skills {
        /// Guide name, such as configure-rules or configure-rules/sans-io
        name: Option<String>,
    },
    /// List existing functions that a change may have rebuilt
    Similar {
        /// Branch, tag or commit the change started from
        #[arg(long)]
        base: String,
        #[arg(long, default_value = "text", value_parser = ["text", "ndjson"])]
        format: String,
        /// Most functions to report, strongest matches first
        #[arg(long, default_value_t = 40)]
        limit: usize,
    },
}

#[derive(Serialize)]
struct Summary<'a> {
    schema_version: u8,
    #[serde(rename = "type")]
    record_type: &'static str,
    status: &'static str,
    errors: usize,
    advisories: usize,
    diagnostics: usize,
    context: &'a Context,
    #[serde(skip_serializing_if = "Option::is_none")]
    structure: Option<&'a StructureSnapshot>,
}

fn main() {
    let cli = Cli::parse();
    let exit = match cli.command {
        Command::Explain { rule } => explain(rule.as_deref()),
        Command::Skills { name } => skills::run(name.as_deref()),
        Command::Compare {
            base,
            candidate,
            format,
            moves,
        } => compare::run(&base, &candidate, &format, &moves),
        Command::Similar {
            base,
            format,
            limit,
        } => similar::run(&base, &format, limit),
        Command::Check {
            paths,
            format,
            jobs,
            target,
            features,
            no_default_features,
        } => check(
            &paths,
            &format,
            jobs,
            target,
            &features,
            no_default_features,
        ),
    };
    std::process::exit(exit);
}

fn explain(rule: Option<&str>) -> i32 {
    let Some(rule) = rule else {
        println!("Read one with `deeplint-rs explain RULE`.\n");
        for spec in RULES {
            let severity = spec.default.as_str();
            println!("{} ({severity})\n    {}", spec.id, spec.positive);
        }
        return 0;
    };
    let Some(spec) = RULES.iter().find(|entry| entry.id == rule) else {
        eprintln!("unknown rule: {rule}. Run `deeplint-rs explain` to list the rules.");
        return 2;
    };
    println!(
        "{rule}\nDefault: {}\nScope: {}\nRationale: {}\nPositive: {}\nCounterexample: {}\nImprovement: {}\nLimit: {}",
        spec.default.as_str(),
        spec.scope,
        spec.rationale,
        spec.positive,
        spec.counterexample,
        spec.improvement,
        spec.limit
    );
    if let Some(page) = skills::page_for_rule(rule) {
        println!("Settings: deeplint-rs skills {page}");
    }
    0
}

fn check(
    paths: &[PathBuf],
    format: &str,
    jobs: usize,
    target: Option<String>,
    cli_features: &[String],
    no_default_features: bool,
) -> i32 {
    let mut diagnostics = Vec::new();
    let (cwd, manifest, root) = match prepare_workspace(paths) {
        Ok(ws) => ws,
        Err(d) => {
            diagnostics.push(d);
            return print_report(format, &[], &diagnostics, &empty_context(), None);
        }
    };
    let config = read_config(&root, &mut diagnostics);
    let (mut context, requested_target) = analysis_context(
        &config,
        target,
        cli_features,
        no_default_features,
        jobs,
        &mut diagnostics,
    );
    if requested_target && !valid_target(&context.target) {
        diagnostics.push(Diagnostic::new(
            "invalid-target",
            format!("unknown target triple {}", context.target),
            None,
        ));
        return print_report(format, &[], &diagnostics, &context, None);
    }
    let mut inventory = match scan_selected_workspace(
        &manifest,
        &cwd,
        paths,
        jobs,
        &context,
        &config,
        &mut diagnostics,
    ) {
        Ok(inventory) => inventory,
        Err(d) => {
            diagnostics.push(d);
            return print_report(format, &[], &diagnostics, &context, None);
        }
    };
    finalize_check(
        format,
        &cwd,
        paths,
        &config,
        &mut context,
        &mut inventory,
        &mut diagnostics,
    )
}

fn prepare_workspace(paths: &[PathBuf]) -> Result<(PathBuf, PathBuf, PathBuf), Diagnostic> {
    let cwd = std::env::current_dir()
        .map_err(|e| Diagnostic::new("working-directory", e.to_string(), None))?;
    let (manifest, root) = discover_workspace(&cwd, paths)?;
    Ok((cwd, manifest, root))
}

fn finalize_check(
    format: &str,
    cwd: &Path,
    paths: &[PathBuf],
    config: &Config,
    context: &mut Context,
    inventory: &mut source::Inventory,
    diagnostics: &mut Vec<Diagnostic>,
) -> i32 {
    complete_context(context, inventory);
    validate_selected_sources(cwd, paths, inventory, diagnostics);
    validate_policy_symbols(config, inventory, diagnostics);
    diagnostics.append(&mut inventory.diagnostics);
    let (findings, structure) = rules::evaluate_with_structure(inventory, config, context);
    print_report(format, &findings, diagnostics, context, Some(&structure))
}

fn read_config(root: &Path, diagnostics: &mut Vec<Diagnostic>) -> Config {
    match Config::load(root) {
        Ok(config) => config,
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            Config::default()
        }
    }
}

fn scan_selected_workspace(
    manifest: &Path,
    cwd: &Path,
    paths: &[PathBuf],
    jobs: usize,
    context: &Context,
    config: &Config,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<source::Inventory, Diagnostic> {
    let (root, metadata) = source::cargo_inventory(
        manifest,
        &context.features,
        context.default_features,
        Some(context.target.as_str()),
    )?;
    validate_workspace_paths(&root, cwd, paths, diagnostics);
    let selections: Vec<_> = paths
        .iter()
        .map(|path| absolute_selection(cwd, path))
        .collect();
    let mut inventory = source::scan(
        &root,
        &metadata,
        &selections,
        &context.features,
        jobs.max(1),
        &context.target,
        &config.review().allowed_macros,
    );
    inventory.guardrails = read_guardrails(&root, &inventory.packages);
    Ok(inventory)
}

fn discover_workspace(cwd: &Path, paths: &[PathBuf]) -> Result<(PathBuf, PathBuf), Diagnostic> {
    let manifest = find_manifest(cwd, paths)
        .ok_or_else(|| Diagnostic::new("no-manifest", "no Cargo.toml found", None))?;
    let (root, _) = source::cargo_inventory(&manifest, &[], true, None)?;
    Ok((manifest, root))
}

fn analysis_context(
    config: &Config,
    requested_target: Option<String>,
    cli_features: &[String],
    no_default_features: bool,
    jobs: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Context, bool) {
    if jobs == 0 {
        diagnostics.push(Diagnostic::new(
            "invalid-jobs",
            "--jobs must be a positive integer",
            None,
        ));
    }
    let features = if cli_features.is_empty() {
        config.analysis().features.clone()
    } else {
        cli_features.to_vec()
    };
    if features
        .iter()
        .any(|feature| !config::valid_feature(feature))
    {
        diagnostics.push(Diagnostic::new(
            "invalid-feature",
            "feature names must be nonempty Cargo names or package/feature pairs",
            None,
        ));
    }
    let chosen_target = requested_target.or(config.analysis().target.clone());
    let context = Context {
        target: chosen_target.clone().unwrap_or_else(host_target),
        features,
        default_features: config.analysis().default_features && !no_default_features,
        packages: vec![],
        target_kinds: vec![],
    };
    (context, chosen_target.is_some())
}

fn absolute_selection(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn validate_workspace_paths(
    root: &Path,
    cwd: &Path,
    paths: &[PathBuf],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    for path in paths {
        if absolute_selection(cwd, path)
            .canonicalize()
            .map_or(true, |selection| !selection.starts_with(&canonical_root))
        {
            diagnostics.push(Diagnostic::new(
                "invalid-path",
                format!(
                    "selection {} is missing or outside the workspace",
                    path.display()
                ),
                None,
            ));
        }
    }
}

fn complete_context(context: &mut Context, inventory: &source::Inventory) {
    context.packages = inventory
        .packages
        .iter()
        .filter(|package| package.selected)
        .map(|package| package.name.clone())
        .collect();
    context.packages.sort();
    context.target_kinds = inventory.target_kinds.iter().cloned().collect();
}

fn validate_selected_sources(
    cwd: &Path,
    paths: &[PathBuf],
    inventory: &source::Inventory,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !inventory.modules.iter().any(|module| module.selected) {
        diagnostics.push(Diagnostic::new(
            "empty-selection",
            "no Rust source belongs to the requested selection",
            None,
        ));
    }
    for path in paths {
        let absolute = absolute_selection(cwd, path);
        let owned = inventory
            .modules
            .iter()
            .any(|module| module.path == absolute)
            || inventory.inactive_module_paths.contains(&absolute);
        if absolute.extension().is_some_and(|ext| ext == "rs") && !owned {
            diagnostics.push(Diagnostic::new(
                "unassigned-source",
                format!(
                    "{} is not owned by a discovered Cargo target",
                    path.display()
                ),
                None,
            ));
        }
    }
}

fn validate_policy_symbols(
    config: &Config,
    inventory: &source::Inventory,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for module in config.sans_io_policies().iter().flat_map(|p| &p.modules) {
        if !inventory.modules.iter().any(|known| known.name == *module) {
            diagnostics.push(Diagnostic::new(
                "unknown-module",
                format!("sans-IO module {module} was not found, so nothing in it was checked"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    for policy in config.restricted_use_policies() {
        validate_restricted_use(policy, inventory, diagnostics);
    }
    for name in &config.review().compatibility_facades {
        validate_unique_symbol(name, "compatibility facade", inventory, diagnostics);
    }
    for policy in config.hot_path_policies() {
        validate_hot_path(policy, inventory, diagnostics);
    }
    let names = config
        .outcome_policies()
        .iter()
        .flat_map(|policy| policy.functions.iter())
        .chain(
            config
                .history_path_policies()
                .iter()
                .flat_map(|policy| policy.requests.iter().chain(policy.scanners.iter())),
        )
        .chain(
            config
                .call_path_policies()
                .iter()
                .flat_map(|policy| policy.from.iter().chain(policy.to.iter())),
        )
        .chain(
            config
                .effect_result_policies()
                .iter()
                .flat_map(|policy| policy.callees.iter()),
        )
        .chain(
            config
                .review()
                .independent_similarity_pairs
                .iter()
                .flat_map(|pair| pair.iter()),
        );
    for name in names {
        validate_unique_symbol(name, "configured function", inventory, diagnostics);
    }
}

/// A misspelled name would restrict nothing and look like a pass.
fn validate_restricted_use(
    policy: &RestrictedUsePolicy,
    inventory: &source::Inventory,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut report = |code, message| {
        let config = Some("deeplint.toml".into());
        diagnostics.push(Diagnostic::new(code, message, config));
    };
    let modules = || inventory.modules.iter().map(|module| module.name.as_str());
    let exceptions = policy.exceptions.iter().map(|exception| &exception.within);
    for module in policy
        .modules
        .iter()
        .chain(&policy.only_in)
        .chain(exceptions)
    {
        let symbols = &mut inventory.symbols.iter();
        let functions = &mut inventory.functions.iter();
        if !modules().any(|known| known == module)
            && !symbols.any(|(_, path)| path == module)
            && !functions.any(|f| &f.name == module)
        {
            report(
                "unknown-module",
                format!(
                    "module {module} of restricted use {:?} was not found",
                    policy.name
                ),
            );
        }
    }
    for entry in &policy.uses {
        let Some((head, _)) = entry.split_once("::") else {
            continue;
        };
        let last = entry.rsplit("::").next().unwrap_or(entry);
        let is_last = |path: &str| path.rsplit("::").next() == Some(last);
        let is_known = modules().any(is_last)
            || inventory.symbols.iter().any(|(_, path)| is_last(path))
            || inventory.functions.iter().any(|f| is_last(&f.name))
            || inventory
                .imports
                .iter()
                .any(|i| i.alias.as_deref() == Some(last))
            || inventory
                .traits
                .iter()
                .any(|t| t.required_methods.iter().any(|m| m == last));
        if modules().any(|known| known == head) && !is_known {
            report(
                "unknown-restricted-use",
                format!("{entry} of restricted use {:?} was not found", policy.name),
            );
        }
    }
}

fn validate_unique_symbol(
    name: &str,
    label: &str,
    inventory: &source::Inventory,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let count = inventory
        .functions
        .iter()
        .filter(|function| function.selected && function.name == name)
        .count();
    if count != 1 {
        diagnostics.push(Diagnostic::new(
            if count == 0 {
                "unknown-symbol"
            } else {
                "ambiguous-symbol"
            },
            format!("{label} {name} resolves to {count} functions"),
            Some("deeplint.toml".into()),
        ));
    }
}

fn validate_hot_path(
    policy: &config::HotPathPolicy,
    inventory: &source::Inventory,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for name in &policy.functions {
        let matching: Vec<_> = inventory
            .functions
            .iter()
            .filter(|function| &function.name == name)
            .collect();
        let [function] = matching.as_slice() else {
            diagnostics.push(Diagnostic::new(
                if matching.is_empty() {
                    "unknown-symbol"
                } else {
                    "ambiguous-symbol"
                },
                if matching.is_empty() {
                    format!("hot path {name} was not found")
                } else {
                    format!("hot path {name} resolves to {} functions", matching.len())
                },
                Some("deeplint.toml".into()),
            ));
            continue;
        };
        for collection in &policy.collections {
            if !function.params.contains(collection) {
                diagnostics.push(Diagnostic::new(
                    "unknown-parameter",
                    format!("{name} has no parameter {collection}"),
                    Some("deeplint.toml".into()),
                ));
            }
        }
    }
}

fn empty_context() -> Context {
    Context {
        target: host_target(),
        features: Vec::new(),
        default_features: true,
        packages: Vec::new(),
        target_kinds: Vec::new(),
    }
}

fn host_target() -> String {
    std::process::Command::new("rustc")
        .arg("-vV")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("host: ").map(str::to_string))
        })
        // Fallback for a missing or broken rustc: cfg checks then know only the arch.
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

fn valid_target(target: &str) -> bool {
    std::process::Command::new("rustc")
        .args(["--print", "target-list"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .is_some_and(|text| text.lines().any(|line| line == target))
}

fn find_manifest(cwd: &Path, paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths
        .first()
        .map(|p| {
            if p.is_absolute() {
                p.clone()
            } else {
                cwd.join(p)
            }
        })
        .unwrap_or_else(|| cwd.to_path_buf());
    let mut cursor = if first.is_file() {
        first.parent()?.to_path_buf()
    } else {
        first
    };
    loop {
        let manifest = cursor.join("Cargo.toml");
        if manifest.exists() {
            return Some(manifest);
        }
        if !cursor.pop() {
            return None;
        }
    }
}

enum ReportRecord<'a> {
    Finding(&'a model::Finding),
    Diagnostic(&'a Diagnostic),
}

fn ordered_records<'a>(
    findings: &'a [model::Finding],
    diagnostics: &'a [Diagnostic],
) -> Vec<ReportRecord<'a>> {
    let mut records: Vec<_> = findings
        .iter()
        .map(ReportRecord::Finding)
        .chain(diagnostics.iter().map(ReportRecord::Diagnostic))
        .collect();
    records.sort_by_cached_key(|record| match record {
        ReportRecord::Finding(finding) => (
            false,
            finding.path.clone(),
            finding.line,
            finding.column,
            finding.rule.to_string(),
            finding.message.clone(),
        ),
        ReportRecord::Diagnostic(diagnostic) => (
            diagnostic.path.is_none(),
            diagnostic.path.as_deref().unwrap_or("").to_string(),
            diagnostic.line.unwrap_or(usize::MAX),
            diagnostic.column.unwrap_or(usize::MAX),
            diagnostic.code.clone(),
            diagnostic.message.to_string(),
        ),
    });
    records
}

fn write_ndjson(records: &[ReportRecord<'_>], summary: &Summary<'_>) {
    for record in records {
        let json = match record {
            ReportRecord::Finding(finding) => serde_json::to_string(finding),
            ReportRecord::Diagnostic(diagnostic) => serde_json::to_string(diagnostic),
        };
        println!("{}", json.expect("report records are serializable"));
    }
    println!(
        "{}",
        serde_json::to_string(summary).expect("summary is serializable")
    );
}

fn write_text(
    records: &[ReportRecord<'_>],
    status: &str,
    errors: usize,
    advisories: usize,
    diagnostics: usize,
) {
    for record in records {
        match record {
            ReportRecord::Finding(finding) => println!(
                "{}:{}:{}: {} {}: {}",
                finding.path,
                finding.line,
                finding.column,
                finding.severity,
                finding.rule,
                finding.message
            ),
            ReportRecord::Diagnostic(diagnostic) => {
                println!("{}: {}", diagnostic.code, diagnostic.message);
            }
        }
    }
    println!("{status}: {errors} errors, {advisories} advisories, {diagnostics} diagnostics");
}

fn print_report(
    format: &str,
    findings: &[model::Finding],
    diagnostics: &[Diagnostic],
    context: &Context,
    structure: Option<&StructureSnapshot>,
) -> i32 {
    let errors = findings
        .iter()
        .filter(|finding| finding.severity == "error")
        .count();
    let advisories = findings.len() - errors;
    let status = if diagnostics.is_empty() {
        "complete"
    } else {
        "partial"
    };
    let records = ordered_records(findings, diagnostics);
    if format == "ndjson" {
        write_ndjson(
            &records,
            &Summary {
                schema_version: 1,
                record_type: "summary",
                status,
                errors,
                advisories,
                diagnostics: diagnostics.len(),
                context,
                structure,
            },
        );
    } else {
        write_text(&records, status, errors, advisories, diagnostics.len());
    }
    if !diagnostics.is_empty() {
        2
    } else if errors > 0 {
        1
    } else {
        0
    }
}
