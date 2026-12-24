use crate::config::Config;
use crate::model::{Context, Finding, Function};
use crate::rules_common::{
    emit, emit_weighted, is_example, is_exempt_similarity_pair, nested_statements, normalized,
};
use crate::source::Inventory;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn evaluate_slop(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    weak_test_assertions(inv, config, context, out);
    micro_helper_duplications(inv, config, context, out);
}

fn weak_test_assertions(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut reported = BTreeSet::new();
    for w in inv.weak_tests.iter().filter(|w| w.selected) {
        if !reported.insert((&w.owner, w.kind, &w.detail)) {
            continue;
        }
        emit(
            out,
            config,
            context,
            "weak-test-assertion",
            &w.site,
            weak_test_message(&w.owner, w.kind, &w.detail),
            json!({
                "owner": w.owner,
                "kind": w.kind,
                "detail": w.detail,
                "line": w.site.line,
            }),
        );
    }
}

fn weak_test_message(owner: &str, kind: &str, detail: &str) -> String {
    match kind {
        "no-assertion" => format!(
            "{owner} executes without an assertion or verifying helper ({detail}). Assert the expected output or state transition explicitly; return Result or add #[should_panic] if smoke execution is the contract."
        ),
        _ => format!(
            "{owner} contains a tautological check ({detail}). Compare against an independent expected value; retain only when testing trait reflexivity directly."
        ),
    }
}

type MicroCandidate<'a> = (&'a Function, usize, usize);
type MicroMatch<'a> = (&'a Function, &'a Function, usize, usize);

fn micro_helper_duplications(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut buckets: BTreeMap<Vec<String>, Vec<MicroCandidate<'_>>> = BTreeMap::new();
    for f in inv
        .functions
        .iter()
        .filter(|f| is_micro_helper_candidate(f))
    {
        let stmts = nested_statements(f).len();
        if !(3..=7).contains(&stmts) {
            continue;
        }
        let tokens = normalized(f);
        let token_len = tokens.len();
        if token_len >= 24 {
            buckets
                .entry(tokens)
                .or_default()
                .push((f, stmts, token_len));
        }
    }
    let matches = collect_micro_matches(buckets, config);
    emit_micro_matches(matches, config, context, out);
}

fn is_micro_helper_candidate(f: &Function) -> bool {
    f.selected
        && !f.is_test
        && !is_example(&f.site.path)
        && !f.is_trait_impl
        && f.receiver_kind.is_none()
        && f.name
            .rsplit_once("::")
            .is_some_and(|(owner, _)| owner == f.module)
}

fn collect_micro_matches<'a>(
    buckets: BTreeMap<Vec<String>, Vec<MicroCandidate<'a>>>,
    config: &Config,
) -> Vec<MicroMatch<'a>> {
    let mut pairs = Vec::new();
    for (_, mut group) in buckets {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| {
            (&a.0.name, &a.0.site.path, a.0.site.line).cmp(&(
                &b.0.name,
                &b.0.site.path,
                b.0.site.line,
            ))
        });
        append_bucket_pairs(&group, config, &mut pairs);
    }
    pairs.sort_by(|a, b| {
        (&a.0.name, &a.1.name, &a.0.site.path, a.0.site.line).cmp(&(
            &b.0.name,
            &b.1.name,
            &b.0.site.path,
            b.0.site.line,
        ))
    });
    pairs
}

fn append_bucket_pairs<'a>(
    group: &[MicroCandidate<'a>],
    config: &Config,
    pairs: &mut Vec<MicroMatch<'a>>,
) {
    for (idx, (left, stmts, token_len)) in group.iter().enumerate() {
        for (right, _, _) in &group[(idx + 1)..] {
            if left.module != right.module
                && !is_exempt_similarity_pair(&left.name, &right.name, config)
            {
                pairs.push((*left, *right, *stmts, *token_len));
            }
        }
    }
}

fn emit_micro_matches(
    matches: Vec<MicroMatch<'_>>,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (left, right, stmts, token_len) in matches {
        let left_key = format!("{}:{}:{}", left.site.path, left.site.line, left.name);
        let right_key = format!("{}:{}:{}", right.site.path, right.site.line, right.name);
        if counts.get(&left_key).copied().unwrap_or(0) >= 3
            || counts.get(&right_key).copied().unwrap_or(0) >= 3
        {
            continue;
        }
        *counts.entry(left_key).or_default() += 1;
        *counts.entry(right_key).or_default() += 1;
        let loc = if (&left.site.path, left.site.line) > (&right.site.path, right.site.line) {
            &left.site
        } else {
            &right.site
        };
        emit_weighted(
            out,
            config,
            context,
            "micro-helper-duplication",
            loc,
            format!(
                "{} and {} are identical {stmts}-statement helpers across separate modules. Extract a shared helper in a common leaf module if they enforce one rule; keep separate if the modules represent independent domain boundaries.",
                left.name, right.name
            ),
            token_len,
            json!({
                "left": {
                    "name": left.name,
                    "path": left.site.path,
                    "start_line": left.site.line,
                    "end_line": left.end_line,
                },
                "right": {
                    "name": right.name,
                    "path": right.site.path,
                    "start_line": right.site.line,
                    "end_line": right.end_line,
                },
                "statement_count": stmts,
                "token_count": token_len,
            }),
        );
    }
}
