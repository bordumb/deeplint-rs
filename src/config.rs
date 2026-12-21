use crate::model::{Diagnostic, Severity};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub struct RuleSpec {
    pub id: &'static str,
    pub default: Severity,
    pub scope: &'static str,
    pub rationale: &'static str,
    pub positive: &'static str,
    pub counterexample: &'static str,
    pub improvement: &'static str,
    pub limit: &'static str,
}

macro_rules! rule {
    ($id:literal, $default:expr, $scope:literal, $why:literal, $yes:literal, $no:literal, $change:literal, $limit:literal) => {
        RuleSpec {
            id: $id,
            default: $default,
            scope: $scope,
            rationale: $why,
            positive: $yes,
            counterexample: $no,
            improvement: $change,
            limit: $limit,
        }
    };
}

pub const RULES: &[RuleSpec] = &[
    rule!(
        "forbidden-crate-dependency",
        Severity::Error,
        "Cargo manifest dependencies",
        "A package boundary can be crossed before source imports are reviewed.",
        "A selected core package directly declares a forbidden adapter crate.",
        "A similarly named package is not an exact match.",
        "Move the dependency to its owning adapter crate.",
        "A declaration does not prove the dependency is exercised."
    ),
    rule!(
        "forbidden-module-use",
        Severity::Error,
        "resolved Rust use items",
        "A source import can cross an architectural module boundary.",
        "A domain module uses an item from a prohibited adapter module.",
        "An unresolved or similarly named module does not match.",
        "Move the use behind the intended boundary.",
        "Only resolved source imports are checked."
    ),
    rule!(
        "module-use-cycle",
        Severity::Advisory,
        "selected internal modules",
        "Mutual source imports can blur responsibility even when Rust compiles.",
        "Two modules import named items from each other.",
        "A glob or unselected edge cannot establish a cycle.",
        "Extract a shared owner for the exchanged behavior.",
        "This is declared coupling, not a runtime call cycle."
    ),
    rule!(
        "long-function",
        Severity::Advisory,
        "Rust functions and methods",
        "A long span can hide separable caller-facing steps.",
        "A function spans at least 60 physical lines.",
        "A 59-line function remains below the threshold.",
        "Name and extract a cohesive step when it clarifies callers.",
        "Length alone does not prove poor design."
    ),
    rule!(
        "deep-nesting",
        Severity::Advisory,
        "Rust function bodies",
        "Deep control flow makes a decision path harder to review.",
        "A function reaches depth four in decisions or loops.",
        "Three levels or transparent expressions do not qualify.",
        "Name a decision or return early when it clarifies the invariant.",
        "Some nested checks are best audited together."
    ),
    rule!(
        "stringly-lifecycle",
        Severity::Advisory,
        "structs with lifecycle fields",
        "Text status and optional fields can permit invalid combinations.",
        "A status String and two Option fields are paired with two status literals.",
        "An ordinary name String with optional metadata is excluded.",
        "Parse into an enum carrying variant-specific data.",
        "A validated wire or storage DTO may intentionally use this shape."
    ),
    rule!(
        "error-string-erasure",
        Severity::Advisory,
        "public library results",
        "Converting an error to text can erase causes and partial outcomes.",
        "A public Result<_, String> function propagates an error converted with to_string.",
        "A CLI presentation function prints an error.",
        "Return a structured error or result carrying the partial outcome.",
        "Text is appropriate at presentation boundaries."
    ),
    rule!(
        "pass-through-wrapper",
        Severity::Advisory,
        "public free and inherent functions",
        "A forwarding layer may add no behavior for callers.",
        "A public wrapper directly returns a call with exactly forwarded parameters.",
        "A wrapper validates or transforms an argument.",
        "Use the target directly or give the wrapper a real contract.",
        "Compatibility facades may intentionally remain."
    ),
    rule!(
        "hot-path-collection-scan",
        Severity::Advisory,
        "configured hot paths",
        "Scanning history can make one request grow with prior work.",
        "A named authorization function iterates its history parameter.",
        "A keyed lookup does not iterate the collection.",
        "Measure growth and consider a reconciled index if needed.",
        "A source scan is not a measured latency or complexity bound."
    ),
    rule!(
        "function-similarity",
        Severity::Advisory,
        "selected production functions",
        "An agent can independently rebuild logic it did not know existed.",
        "Two substantial bodies retain the same structure after local renaming.",
        "A shared match shape with different operations is not enough.",
        "Compare callers and tests, then choose one owner when behavior is shared.",
        "Independent replay and distinct boundary contracts can justify duplication."
    ),
    rule!(
        "committed-outcome-erasure",
        Severity::Advisory,
        "configured transport outcome branches",
        "A post-commit publication failure must not hide a structured receipt from callers.",
        "A named export error branch returns only an error.",
        "A structured result includes the receipt in the failure variant.",
        "Return the receipt and publication status as data across the transport.",
        "The policy asserts post-commit meaning; syntax does not prove commit order."
    ),
    rule!(
        "request-history-scan-path",
        Severity::Advisory,
        "configured request-to-scanner call paths",
        "A request that reaches a full-history scanner may grow with accumulated records.",
        "A named request reaches a named full-history scanner through resolved calls.",
        "A keyed lookup without a path to the scanner does not qualify.",
        "Measure decoded records at increasing history sizes before changing the path.",
        "The policy asserts scanner meaning; the tool does not measure latency."
    ),
];

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub analysis: Analysis,
    #[serde(default)]
    pub rules: BTreeMap<String, String>,
    #[serde(default)]
    pub review: Review,
    #[serde(default)]
    pub crate_policies: Vec<CratePolicy>,
    #[serde(default)]
    pub module_policies: Vec<ModulePolicy>,
    #[serde(default)]
    pub hot_path_policies: Vec<HotPathPolicy>,
    #[serde(default)]
    pub outcome_policies: Vec<OutcomePolicy>,
    #[serde(default)]
    pub history_path_policies: Vec<HistoryPathPolicy>,
    #[serde(default)]
    pub per_file_ignores: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Analysis {
    pub target: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default = "yes")]
    pub default_features: bool,
}

impl Default for Analysis {
    fn default() -> Self {
        Self {
            target: None,
            features: Vec::new(),
            default_features: true,
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    #[serde(default)]
    pub compatibility_facades: Vec<String>,
    #[serde(default)]
    pub independent_similarity_pairs: Vec<[String; 2]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CratePolicy {
    pub name: String,
    pub packages: Vec<String>,
    pub forbidden: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModulePolicy {
    pub name: String,
    pub modules: Vec<String>,
    pub forbidden: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotPathPolicy {
    pub name: String,
    pub functions: Vec<String>,
    pub collections: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomePolicy {
    pub name: String,
    pub functions: Vec<String>,
    pub outcome_fields: Vec<String>,
    pub receipt_fields: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryPathPolicy {
    pub name: String,
    pub requests: Vec<String>,
    pub scanners: Vec<String>,
}

impl Config {
    pub fn load(root: &Path) -> Result<Self, Diagnostic> {
        let path = root.join("deeplint.toml");
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(Diagnostic::new(
                    "config-read",
                    error.to_string(),
                    Some("deeplint.toml".into()),
                ));
            }
        };
        let config: Self = toml::from_str(&content).map_err(|error| {
            Diagnostic::new(
                "config-parse",
                error.to_string(),
                Some("deeplint.toml".into()),
            )
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), Diagnostic> {
        validate_features(&self.analysis.features)?;
        validate_rules(&self.rules)?;
        validate_policies(self)?;
        validate_review(&self.review)?;
        validate_ignores(&self.per_file_ignores)
    }

    pub fn severity(&self, rule: &str) -> Severity {
        self.rules
            .get(rule)
            .and_then(|v| Severity::parse(v))
            .unwrap_or_else(|| {
                RULES
                    .iter()
                    .find(|entry| entry.id == rule)
                    .map_or(Severity::Advisory, |entry| entry.default)
            })
    }

    pub fn ignored(&self, rule: &str, path: &str) -> bool {
        self.per_file_ignores
            .iter()
            .any(|(pattern, rules)| rules.iter().any(|r| r == rule) && glob_match(pattern, path))
    }
}

pub fn valid_feature(feature: &str) -> bool {
    !feature.is_empty()
        && feature.split('/').count() <= 2
        && feature.split('/').all(|part| {
            !part.is_empty()
                && part.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '+')
                })
        })
}

fn glob_match(pattern: &str, path: &str) -> bool {
    if let Some((before, after)) = pattern.split_once('*') {
        path.starts_with(before) && path.ends_with(after)
    } else {
        pattern == path
    }
}

fn validate_features(features: &[String]) -> Result<(), Diagnostic> {
    let mut seen = BTreeSet::new();
    for feature in features {
        if !valid_feature(feature) || !seen.insert(feature) {
            return Err(Diagnostic::new(
                "invalid-feature",
                format!("analysis.features contains invalid or duplicate feature {feature:?}"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_rules(rules: &BTreeMap<String, String>) -> Result<(), Diagnostic> {
    for (name, value) in rules {
        if !RULES.iter().any(|rule| rule.id == name) {
            return Err(Diagnostic::new(
                "unknown-rule",
                format!("rules.{name}: unknown rule"),
                Some("deeplint.toml".into()),
            ));
        }
        if Severity::parse(value).is_none() {
            return Err(Diagnostic::new(
                "invalid-severity",
                format!("rules.{name} = {value:?}; allowed: error, advisory, off"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_policy(
    name: &str,
    first: &[String],
    second: &[String],
    seen: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    if name.trim().is_empty()
        || first.is_empty()
        || second.is_empty()
        || first
            .iter()
            .chain(second)
            .any(|part| part.trim().is_empty())
        || !seen.insert(name.to_string())
    {
        return Err(Diagnostic::new(
            "invalid-policy",
            format!("policy {name:?} needs a unique nonempty name and nonempty lists"),
            Some("deeplint.toml".into()),
        ));
    }
    Ok(())
}

fn validate_policies(config: &Config) -> Result<(), Diagnostic> {
    let mut names = BTreeSet::new();
    for policy in &config.crate_policies {
        validate_policy(
            &policy.name,
            &policy.packages,
            &policy.forbidden,
            &mut names,
        )?;
    }
    for policy in &config.module_policies {
        validate_policy(&policy.name, &policy.modules, &policy.forbidden, &mut names)?;
    }
    for policy in &config.hot_path_policies {
        validate_policy(
            &policy.name,
            &policy.functions,
            &policy.collections,
            &mut names,
        )?;
    }
    for policy in &config.outcome_policies {
        validate_policy(
            &policy.name,
            &policy.functions,
            &policy.outcome_fields,
            &mut names,
        )?;
        if policy.receipt_fields.is_empty()
            || policy
                .receipt_fields
                .iter()
                .any(|field| field.trim().is_empty())
        {
            return Err(Diagnostic::new(
                "invalid-policy",
                format!("outcome policy {:?} needs receipt_fields", policy.name),
                Some("deeplint.toml".into()),
            ));
        }
    }
    for policy in &config.history_path_policies {
        validate_policy(&policy.name, &policy.requests, &policy.scanners, &mut names)?;
    }
    Ok(())
}

fn validate_review(review: &Review) -> Result<(), Diagnostic> {
    for pair in &review.independent_similarity_pairs {
        if pair[0].trim().is_empty() || pair[1].trim().is_empty() || pair[0] == pair[1] {
            return Err(Diagnostic::new(
                "invalid-similarity-pair",
                "similarity pair needs two distinct nonempty names",
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_ignores(ignores: &BTreeMap<String, Vec<String>>) -> Result<(), Diagnostic> {
    for (pattern, rules) in ignores {
        if pattern.starts_with('/')
            || pattern.contains("..")
            || rules
                .iter()
                .any(|name| !RULES.iter().any(|rule| rule.id == name))
        {
            return Err(Diagnostic::new(
                "invalid-ignore",
                format!("invalid per_file_ignores entry {pattern:?}"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}
