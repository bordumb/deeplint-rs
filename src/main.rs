use clap::{Parser, Subcommand};
use config::{Config, RULES};
use deeplint_rs::{compare, config, model, rules, source};
use model::{Context, Diagnostic};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "deeplint-rs",
    version,
    about = "Rust architecture and maintainability findings"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Check {
        #[arg(value_name = "PATH")]
        paths: Vec<PathBuf>,
        #[arg(long, default_value = "text", value_parser = ["text", "ndjson"])]
        format: String,
        #[arg(short = 'n', long, default_value_t = 1)]
        jobs: usize,
        #[arg(long)]
        target: Option<String>,
        #[arg(long = "feature")]
        features: Vec<String>,
        #[arg(long)]
        no_default_features: bool,
    },
    Explain {
        rule: String,
    },
    Compare {
        base: PathBuf,
        candidate: PathBuf,
        #[arg(long, default_value = "text", value_parser = ["text", "ndjson"])]
        format: String,
        #[arg(long = "move")]
        moves: Vec<String>,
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
}

fn main() {
    let cli = Cli::parse();
    let exit = match cli.command {
        Command::Explain { rule } => explain(&rule),
        Command::Compare {
            base,
            candidate,
            format,
            moves,
        } => compare::run(&base, &candidate, &format, &moves),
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

fn explain(rule: &str) -> i32 {
    if let Some(spec) = RULES.iter().find(|entry| entry.id == rule) {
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
        0
    } else {
        eprintln!("unknown rule: {rule}");
        2
    }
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
    let cwd = match std::env::current_dir() {
        Ok(p) => p,
        Err(e) => {
            diagnostics.push(Diagnostic::new("working-directory", e.to_string(), None));
            return print_report(format, &[], &diagnostics, &empty_context());
        }
    };
    let manifest = match find_manifest(&cwd, paths) {
        Some(p) => p,
        None => {
            diagnostics.push(Diagnostic::new("no-manifest", "no Cargo.toml found", None));
            return print_report(format, &[], &diagnostics, &empty_context());
        }
    };
    let (root, _) = match source::cargo_inventory(&manifest, &[], true, None) {
        Ok(data) => data,
        Err(d) => {
            diagnostics.push(d);
            return print_report(format, &[], &diagnostics, &empty_context());
        }
    };
    let config = match Config::load(&root) {
        Ok(c) => c,
        Err(d) => {
            diagnostics.push(d);
            Config::default()
        }
    };
    if jobs == 0 {
        diagnostics.push(Diagnostic::new(
            "invalid-jobs",
            "--jobs must be a positive integer",
            None,
        ));
    }
    let features = if cli_features.is_empty() {
        config.analysis.features.clone()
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
    let default_features = config.analysis.default_features && !no_default_features;
    let requested_target = target.or(config.analysis.target.clone());
    let target = requested_target.clone().unwrap_or_else(host_target);
    let mut context = Context {
        target,
        features: features.clone(),
        default_features,
        packages: vec![],
        target_kinds: vec![],
    };
    if requested_target.is_some() && !valid_target(&context.target) {
        diagnostics.push(Diagnostic::new(
            "invalid-target",
            format!("unknown target triple {}", context.target),
            None,
        ));
        return print_report(format, &[], &diagnostics, &context);
    }
    let (root, metadata) = match source::cargo_inventory(
        &manifest,
        &features,
        default_features,
        Some(context.target.as_str()),
    ) {
        Ok(data) => data,
        Err(d) => {
            diagnostics.push(d);
            return print_report(format, &[], &diagnostics, &context);
        }
    };
    let root_canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
    for path in paths {
        let absolute = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        };
        if absolute
            .canonicalize()
            .map_or(true, |p| !p.starts_with(&root_canonical))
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
    let mut inventory = source::scan(
        &root,
        &metadata,
        &paths
            .iter()
            .map(|p| {
                if p.is_absolute() {
                    p.clone()
                } else {
                    cwd.join(p)
                }
            })
            .collect::<Vec<_>>(),
        &features,
        jobs.max(1),
        &context.target,
    );
    context.packages = inventory
        .packages
        .iter()
        .filter(|p| p.selected)
        .map(|p| p.name.clone())
        .collect();
    context.packages.sort();
    context.target_kinds = inventory.target_kinds.iter().cloned().collect();
    if !inventory.modules.iter().any(|module| module.selected) {
        diagnostics.push(Diagnostic::new(
            "empty-selection",
            "no Rust source belongs to the requested selection",
            None,
        ));
    }
    for path in paths {
        let absolute = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        };
        if absolute.extension().is_some_and(|ext| ext == "rs")
            && !inventory
                .modules
                .iter()
                .any(|module| module.path == absolute)
        {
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
    for name in &config.review.compatibility_facades {
        let count = inventory
            .functions
            .iter()
            .filter(|f| f.selected && &f.name == name)
            .count();
        if count != 1 {
            diagnostics.push(Diagnostic::new(
                if count == 0 {
                    "unknown-symbol"
                } else {
                    "ambiguous-symbol"
                },
                format!("compatibility facade {name} resolves to {count} functions"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    for policy in &config.hot_path_policies {
        for name in &policy.functions {
            let matching: Vec<_> = inventory
                .functions
                .iter()
                .filter(|f| &f.name == name)
                .collect();
            match matching.as_slice() {
                [function] => {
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
                [] => diagnostics.push(Diagnostic::new(
                    "unknown-symbol",
                    format!("hot path {name} was not found"),
                    Some("deeplint.toml".into()),
                )),
                _ => diagnostics.push(Diagnostic::new(
                    "ambiguous-symbol",
                    format!("hot path {name} resolves to {} functions", matching.len()),
                    Some("deeplint.toml".into()),
                )),
            }
        }
    }
    for name in config
        .outcome_policies
        .iter()
        .flat_map(|policy| policy.functions.iter())
        .chain(
            config
                .history_path_policies
                .iter()
                .flat_map(|policy| policy.requests.iter().chain(policy.scanners.iter())),
        )
        .chain(
            config
                .review
                .independent_similarity_pairs
                .iter()
                .flat_map(|pair| pair.iter()),
        )
    {
        let count = inventory
            .functions
            .iter()
            .filter(|f| f.selected && &f.name == name)
            .count();
        if count != 1 {
            diagnostics.push(Diagnostic::new(
                if count == 0 {
                    "unknown-symbol"
                } else {
                    "ambiguous-symbol"
                },
                format!("configured function {name} resolves to {count} functions"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    diagnostics.append(&mut inventory.diagnostics);
    let findings = rules::evaluate(&inventory, &config, &context);
    print_report(format, &findings, &diagnostics, &context)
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

fn print_report(
    format: &str,
    findings: &[model::Finding],
    diagnostics: &[Diagnostic],
    context: &Context,
) -> i32 {
    let errors = findings.iter().filter(|f| f.severity == "error").count();
    let advisories = findings.len() - errors;
    let status = if diagnostics.is_empty() {
        "complete"
    } else {
        "partial"
    };
    enum Record<'a> {
        Finding(&'a model::Finding),
        Diagnostic(&'a Diagnostic),
    }
    let mut records: Vec<Record<'_>> = findings
        .iter()
        .map(Record::Finding)
        .chain(diagnostics.iter().map(Record::Diagnostic))
        .collect();
    records.sort_by_cached_key(|record| match record {
        Record::Finding(f) => (
            false,
            f.path.clone(),
            f.line,
            f.column,
            f.rule.to_string(),
            f.message.clone(),
        ),
        Record::Diagnostic(d) => (
            d.path.is_none(),
            d.path.as_deref().unwrap_or("").to_string(),
            d.line.unwrap_or(usize::MAX),
            d.column.unwrap_or(usize::MAX),
            d.code.clone(),
            d.message.to_string(),
        ),
    });
    if format == "ndjson" {
        for record in &records {
            let json = match record {
                Record::Finding(finding) => serde_json::to_string(finding),
                Record::Diagnostic(diagnostic) => serde_json::to_string(diagnostic),
            };
            println!("{}", json.expect("report records are serializable"));
        }
        println!(
            "{}",
            serde_json::to_string(&Summary {
                schema_version: 1,
                record_type: "summary",
                status,
                errors,
                advisories,
                diagnostics: diagnostics.len(),
                context
            })
            .unwrap_or_default()
        );
    } else {
        for record in &records {
            match record {
                Record::Finding(finding) => println!(
                    "{}:{}:{}: {} {}: {}",
                    finding.path,
                    finding.line,
                    finding.column,
                    finding.severity,
                    finding.rule,
                    finding.message
                ),
                Record::Diagnostic(diagnostic) => {
                    println!("{}: {}", diagnostic.code, diagnostic.message)
                }
            }
        }
        println!(
            "{status}: {errors} errors, {advisories} advisories, {} diagnostics",
            diagnostics.len()
        );
    }
    if !diagnostics.is_empty() {
        2
    } else if errors > 0 {
        1
    } else {
        0
    }
}
