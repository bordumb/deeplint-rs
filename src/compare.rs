//! Compare two complete NDJSON reports without inspecting source checkouts.

use crate::model::{Context, Coupling, Diagnostic, StructureSnapshot};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Deserialize)]
struct Summary {
    schema_version: u8,
    status: String,
    diagnostics: usize,
    context: Context,
    #[serde(default)]
    structure: Option<StructureSnapshot>,
}

#[derive(Deserialize)]
struct Finding {
    schema_version: u8,
    rule: String,
    path: String,
    line: usize,
    column: usize,
    evidence: Value,
}

struct Report {
    context: Context,
    findings: Vec<Finding>,
    structure: Option<StructureSnapshot>,
}

fn read_report(path: &Path) -> Result<Report, String> {
    let content = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut summary = None;
    let mut findings = Vec::new();
    for (index, line) in content.lines().enumerate() {
        let value: Value = serde_json::from_str(line)
            .map_err(|e| format!("{}:{}: {e}", path.display(), index + 1))?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{}:{}: record has no type", path.display(), index + 1))?;
        if summary.is_some() {
            return Err(format!(
                "{}: summary must be the final record",
                path.display()
            ));
        }
        match kind {
            "finding" => {
                let finding: Finding = serde_json::from_value(value)
                    .map_err(|e| format!("{}:{}: {e}", path.display(), index + 1))?;
                if finding.schema_version != 1 {
                    return Err(format!("{}: unsupported schema version", path.display()));
                }
                findings.push(finding);
            }
            "diagnostic" => {
                return Err(format!("{}: report contains a diagnostic", path.display()));
            }
            "summary" => {
                let parsed: Summary = serde_json::from_value(value)
                    .map_err(|e| format!("{}:{}: {e}", path.display(), index + 1))?;
                if parsed.schema_version != 1
                    || parsed.status != "complete"
                    || parsed.diagnostics != 0
                {
                    return Err(format!(
                        "{}: comparison requires a complete schema 1 report without diagnostics",
                        path.display()
                    ));
                }
                summary = Some(parsed);
            }
            other => return Err(format!("{}: unknown record type {other}", path.display())),
        }
    }
    let summary = summary.ok_or_else(|| format!("{}: missing summary", path.display()))?;
    Ok(Report {
        context: summary.context,
        findings,
        structure: summary.structure,
    })
}

fn scope(path: &str) -> &'static str {
    if path.split('/').any(|part| part == "tests") {
        "test"
    } else {
        "production"
    }
}

const OWNER_QUALIFIERS: &[&str] = &[
    "policy",
    "scanner",
    "target_function",
    "collection",
    "outcome_fields",
    "callee",
    "discard_kind",
    "ambient_kind",
    "hazard_kind",
    "detail",
    "kind",
    "position",
    "resolved_type",
    "resolved_call",
    "target",
];

const FALLBACK_FIELDS: &[&str] = &[
    "policy",
    "from_module",
    "to_module",
    "raw_path",
    "package",
    "dependency",
    "feature",
    "features",
    "module",
    "collection",
    "rename",
    "kind",
];

fn join_evidence_fields(evidence: &Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|name| evidence.get(*name).map(|value| format!("{name}={value}")))
        .collect::<Vec<_>>()
        .join("|")
}

fn identity(finding: &Finding, moved: &BTreeMap<String, String>) -> String {
    let subject = if let Some(owner) = finding.evidence.get("owner").and_then(Value::as_str) {
        let canonical = moved.get(owner).map_or(owner, String::as_str);
        format!(
            "{canonical}|{}",
            join_evidence_fields(&finding.evidence, OWNER_QUALIFIERS)
        )
    } else if let (Some(left), Some(right)) = (
        finding
            .evidence
            .pointer("/left/name")
            .and_then(Value::as_str),
        finding
            .evidence
            .pointer("/right/name")
            .and_then(Value::as_str),
    ) {
        let mut pair = [left, right];
        pair.sort();
        pair.join("|")
    } else if let Some(members) = finding.evidence.get("members") {
        format!("members={members}")
    } else {
        format!(
            "{}|{}",
            finding.path,
            join_evidence_fields(&finding.evidence, FALLBACK_FIELDS)
        )
    };
    format!("{}|{}|{subject}", finding.rule, scope(&finding.path))
}

fn indexed<'a>(
    report: &'a Report,
    moved: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, &'a Finding>, String> {
    let mut found = BTreeMap::new();
    for finding in &report.findings {
        let key = identity(finding, moved);
        if found.insert(key.clone(), finding).is_some() {
            return Err(format!("duplicate finding identity {key}"));
        }
    }
    Ok(found)
}

fn measurements(finding: &Finding) -> Value {
    let mut evidence = finding.evidence.clone();
    if let Some(fields) = evidence.as_object_mut() {
        for key in [
            "context",
            "owner",
            "start_line",
            "end_line",
            "scan_line",
            "conversion_line",
            "call_line",
            "discard_line",
            "branch_line",
            "arm_line",
            "line",
        ] {
            fields.remove(key);
        }
    }
    evidence
}

/// Read two saved reports, validate their context and print a deterministic comparison.
pub fn run(base: &Path, candidate: &Path, format: &str, move_args: &[String]) -> i32 {
    match compare(base, candidate, move_args) {
        Ok(records) => {
            if format == "ndjson" {
                for record in records {
                    println!("{record}");
                }
            } else {
                for record in records {
                    print_text_record(&record);
                }
            }
            0
        }
        Err(reason) => report_input_error(format, reason),
    }
}

fn print_text_record(record: &Value) {
    match record["type"].as_str().unwrap_or("") {
        "comparison-count" => println!(
            "{} {}: {} -> {}",
            record["scope"].as_str().unwrap_or(""),
            record["rule"].as_str().unwrap_or(""),
            record["base"],
            record["candidate"]
        ),
        "comparison-size" => println!(
            "{} flagged function lines: max {} -> {}, cumulative {} -> {}",
            record["scope"].as_str().unwrap_or(""),
            record["base_max_flagged_function_lines"],
            record["candidate_max_flagged_function_lines"],
            record["base_cumulative_flagged_function_lines"],
            record["candidate_cumulative_flagged_function_lines"]
        ),
        "comparison-finding" => println!(
            "{} {} {}: {} -> {}{}",
            record["status"].as_str().unwrap_or(""),
            record["rule"].as_str().unwrap_or(""),
            record["identity"].as_str().unwrap_or(""),
            record["base_path"].as_str().unwrap_or("-"),
            record["candidate_path"].as_str().unwrap_or("-"),
            if record["measurement_changed"] == true {
                " (measurement changed)"
            } else {
                ""
            }
        ),
        "comparison-structure" => println!(
            "structure: deps +{} -{}, edges +{} -{}, unsafe {} -> {}, allow {} -> {}",
            record["added_crate_dependencies"]
                .as_array()
                .map_or(0, Vec::len),
            record["removed_crate_dependencies"]
                .as_array()
                .map_or(0, Vec::len),
            record["added_module_edges"].as_array().map_or(0, Vec::len),
            record["removed_module_edges"]
                .as_array()
                .map_or(0, Vec::len),
            record["base_unsafe_sites"],
            record["candidate_unsafe_sites"],
            record["base_allow_attributes"],
            record["candidate_allow_attributes"]
        ),
        "comparison-summary" => println!(
            "{} persistent, {} added, {} removed (test scope classified by path)",
            record["persistent"], record["added"], record["removed"]
        ),
        _ => println!("comparison: {}", record["type"]),
    }
}

fn report_input_error(format: &str, reason: String) -> i32 {
    let diagnostic = Diagnostic::new("comparison-input", reason, None);
    if format == "ndjson" {
        if let Ok(serialized) = serde_json::to_string(&diagnostic) {
            println!("{serialized}");
        }
    } else {
        eprintln!("comparison-input: {}", diagnostic.message);
    }
    2
}

fn compare(
    base_path: &Path,
    candidate_path: &Path,
    move_args: &[String],
) -> Result<Vec<Value>, String> {
    let base = read_report(base_path)?;
    let candidate = read_report(candidate_path)?;
    if base.context != candidate.context {
        return Err("analysis contexts differ; rerun with the same target, features, packages and target kinds".into());
    }
    let moved = validated_moves(&base, &candidate, move_args)?;
    let base_index = indexed(&base, &BTreeMap::new())?;
    let candidate_index = indexed(&candidate, &moved)?;
    let base_label = base_path.display().to_string();
    let candidate_label = candidate_path.display().to_string();
    let mut records = Vec::new();
    append_group_records(
        &base,
        &candidate,
        &base_label,
        &candidate_label,
        &mut records,
    )?;
    let (added, removed, persistent) = append_finding_records(
        &base_index,
        &candidate_index,
        &base_label,
        &candidate_label,
        &mut records,
    );
    if let (Some(base_struct), Some(cand_struct)) = (&base.structure, &candidate.structure) {
        records.push(structure_delta_record(
            &base_label,
            &candidate_label,
            base_struct,
            cand_struct,
        ));
    }
    records.push(json!({"schema_version":1,"type":"comparison-summary","base_report":base_label,"candidate_report":candidate_label,"status":"complete","added":added,"removed":removed,"persistent":persistent,"scope_classification":"path-component:tests"}));
    Ok(records)
}

fn append_finding_records(
    base_index: &BTreeMap<String, &Finding>,
    candidate_index: &BTreeMap<String, &Finding>,
    base_label: &str,
    candidate_label: &str,
    records: &mut Vec<Value>,
) -> (usize, usize, usize) {
    let identities: BTreeSet<_> = base_index
        .keys()
        .chain(candidate_index.keys())
        .cloned()
        .collect();
    let (mut added, mut removed, mut persistent) = (0, 0, 0);
    for key in identities {
        let left = base_index.get(&key).copied();
        let right = candidate_index.get(&key).copied();
        let status = match (left, right) {
            (Some(_), Some(_)) => {
                persistent += 1;
                "persistent"
            }
            (Some(_), None) => {
                removed += 1;
                "removed"
            }
            (None, Some(_)) => {
                added += 1;
                "added"
            }
            _ => continue,
        };
        let Some(finding) = right.or(left) else {
            continue;
        };
        records.push(json!({"schema_version":1,"type":"comparison-finding","base_report":base_label,"candidate_report":candidate_label,"identity":key,"rule":finding.rule,"scope":scope(&finding.path),"status":status,"base_path":left.map(|f| f.path.as_str()),"base_line":left.map(|f| f.line),"base_column":left.map(|f| f.column),"candidate_path":right.map(|f| f.path.as_str()),"candidate_line":right.map(|f| f.line),"candidate_column":right.map(|f| f.column),"measurement_changed":left.zip(right).is_some_and(|(a,b)| measurements(a) != measurements(b))}));
    }
    (added, removed, persistent)
}

fn structure_delta_record(
    base_label: &str,
    candidate_label: &str,
    base: &StructureSnapshot,
    candidate: &StructureSnapshot,
) -> Value {
    let added_deps: Vec<&str> = candidate
        .crate_dependencies
        .difference(&base.crate_dependencies)
        .map(String::as_str)
        .collect();
    let removed_deps: Vec<&str> = base
        .crate_dependencies
        .difference(&candidate.crate_dependencies)
        .map(String::as_str)
        .collect();
    let added_edges: Vec<&str> = candidate
        .module_edges
        .difference(&base.module_edges)
        .map(String::as_str)
        .collect();
    let removed_edges: Vec<&str> = base
        .module_edges
        .difference(&candidate.module_edges)
        .map(String::as_str)
        .collect();
    json!({
        "schema_version": 1,
        "type": "comparison-structure",
        "base_report": base_label,
        "candidate_report": candidate_label,
        "added_crate_dependencies": added_deps,
        "removed_crate_dependencies": removed_deps,
        "added_module_edges": added_edges,
        "removed_module_edges": removed_edges,
        "coupling_changes": coupling_changes(base, candidate),
        "base_unsafe_sites": base.unsafe_sites,
        "candidate_unsafe_sites": candidate.unsafe_sites,
        "base_allow_attributes": base.allow_attributes,
        "candidate_allow_attributes": candidate.allow_attributes,
        "pub_item_changes": pub_item_changes(base, candidate)
    })
}

fn coupling_changes(
    base: &StructureSnapshot,
    candidate: &StructureSnapshot,
) -> BTreeMap<String, Value> {
    let zero = Coupling::default();
    let mut changes = BTreeMap::new();
    for module in base
        .module_coupling
        .keys()
        .chain(candidate.module_coupling.keys())
    {
        let before = base.module_coupling.get(module).unwrap_or(&zero);
        let after = candidate.module_coupling.get(module).unwrap_or(&zero);
        if before != after {
            changes.insert(
                module.clone(),
                json!({"base_fan_in":before.fan_in,"candidate_fan_in":after.fan_in,"base_fan_out":before.fan_out,"candidate_fan_out":after.fan_out}),
            );
        }
    }
    changes
}

fn pub_item_changes(
    base: &StructureSnapshot,
    candidate: &StructureSnapshot,
) -> BTreeMap<String, Value> {
    let mut changes = BTreeMap::new();
    for module in base
        .module_pub_items
        .keys()
        .chain(candidate.module_pub_items.keys())
    {
        let before = base.module_pub_items.get(module).copied().unwrap_or(0);
        let after = candidate.module_pub_items.get(module).copied().unwrap_or(0);
        if before != after {
            changes.insert(module.clone(), json!({"base":before,"candidate":after}));
        }
    }
    changes
}

fn validated_moves(
    base: &Report,
    candidate: &Report,
    move_args: &[String],
) -> Result<BTreeMap<String, String>, String> {
    let mut moved = BTreeMap::new();
    let mut old_names = BTreeSet::new();
    for arg in move_args {
        let (old, new) = arg
            .split_once('=')
            .ok_or_else(|| format!("invalid --move {arg:?}; expected OLD=NEW"))?;
        if old.is_empty()
            || new.is_empty()
            || !old_names.insert(old.to_string())
            || moved.insert(new.to_string(), old.to_string()).is_some()
        {
            return Err(format!("invalid or ambiguous --move {arg:?}"));
        }
    }
    for (new, old) in &moved {
        let has_old = base
            .findings
            .iter()
            .any(|finding| finding.evidence.get("owner").and_then(Value::as_str) == Some(old));
        let has_new = candidate
            .findings
            .iter()
            .any(|finding| finding.evidence.get("owner").and_then(Value::as_str) == Some(new));
        if !has_old || !has_new {
            return Err(format!(
                "--move {old}={new} does not identify findings in both reports"
            ));
        }
    }
    Ok(moved)
}

fn rule_counts(report: &Report) -> BTreeMap<(String, String), usize> {
    let mut counts = BTreeMap::new();
    for finding in &report.findings {
        *counts
            .entry((scope(&finding.path).to_string(), finding.rule.clone()))
            .or_insert(0) += 1;
    }
    counts
}

fn append_group_records(
    base: &Report,
    candidate: &Report,
    base_label: &str,
    candidate_label: &str,
    records: &mut Vec<Value>,
) -> Result<(), String> {
    let before = rule_counts(base);
    let after = rule_counts(candidate);
    for scope_name in ["production", "test"] {
        let (base_max, base_total) = size_metrics(base, scope_name)?;
        let (candidate_max, candidate_total) = size_metrics(candidate, scope_name)?;
        records.push(json!({"schema_version":1,"type":"comparison-size","base_report":base_label,"candidate_report":candidate_label,"scope":scope_name,"base_max_flagged_function_lines":base_max,"candidate_max_flagged_function_lines":candidate_max,"base_cumulative_flagged_function_lines":base_total,"candidate_cumulative_flagged_function_lines":candidate_total}));
    }
    let groups: BTreeSet<_> = before.keys().chain(after.keys()).cloned().collect();
    for (scope, rule) in groups {
        records.push(json!({"schema_version":1,"type":"comparison-count","base_report":base_label,"candidate_report":candidate_label,"scope":scope,"rule":rule,"base":before.get(&(scope.clone(),rule.clone())).copied().unwrap_or(0),"candidate":after.get(&(scope,rule)).copied().unwrap_or(0)}));
    }
    Ok(())
}

fn size_metrics(report: &Report, scope_name: &str) -> Result<(u64, u64), String> {
    let mut maximum = 0;
    let mut total: u64 = 0;
    for finding in report
        .findings
        .iter()
        .filter(|finding| finding.rule == "long-function" && scope(&finding.path) == scope_name)
    {
        let lines = finding
            .evidence
            .get("line_count")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                format!(
                    "long-function finding at {}:{} has no line_count",
                    finding.path, finding.line
                )
            })?;
        maximum = maximum.max(lines);
        total = total
            .checked_add(lines)
            .ok_or("flagged line total overflow")?;
    }
    Ok((maximum, total))
}
