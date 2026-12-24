//! Rank existing functions that may already do what a change adds.
//!
//! The output is a reading list, not findings: syntax cannot tell reuse from
//! coincidence, so nothing here affects the exit status except a gap.

use crate::model::Diagnostic;
use crate::similar_functions::{self, Features, FunctionFacts, overlap};
use crate::similar_git::{self, Snapshot};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::PathBuf;

/// Shorter bodies are accessors and one-line wrappers.
const MIN_TOKENS: usize = 12;
const PER_FUNCTION: usize = 3;
/// Below this, the prototype's matches were unrelated.
const FLOOR: f64 = 0.2;
/// A changed body keeping at least this share of its tokens is an edit.
const EDITED: f64 = 0.5;

struct Review<'a> {
    function: &'a FunctionFacts,
    status: &'static str,
    ranked: Vec<(f64, &'a FunctionFacts)>,
}

struct Outcome {
    merge_base: Option<String>,
    records: Vec<Value>,
    text: String,
    reviewed: usize,
    matched: usize,
    moved: usize,
    omitted: usize,
    diagnostics: Vec<Diagnostic>,
}

/// Print ranked candidates for each new or rewritten function since the merge
/// base of `base` and `HEAD`, including uncommitted and untracked files.
pub fn run(base: &str, format: &str, limit: usize) -> i32 {
    let snapshot = std::env::current_dir()
        .map_err(|error| Diagnostic::new("working-directory", error.to_string(), None))
        .and_then(|cwd| similar_git::snapshot(&cwd, base));
    let outcome = match snapshot {
        Ok(snapshot) => on_deep_stacks(|| analyse(snapshot, limit)),
        Err(diagnostic) => Err(diagnostic),
    };
    let outcome = outcome.unwrap_or_else(|diagnostic| Outcome {
        merge_base: None,
        records: Vec::new(),
        text: String::new(),
        reviewed: 0,
        matched: 0,
        moved: 0,
        omitted: 0,
        diagnostics: vec![diagnostic],
    });
    // A reader such as `head` may close the pipe early; that is not a failure.
    drop(print(&outcome, base, format));
    if outcome.diagnostics.is_empty() { 0 } else { 2 }
}

/// Parsing recurses once per nested expression, and a worker's usual 2 MiB is
/// not enough for long generated ones.
const STACK_BYTES: usize = 256 * 1024 * 1024;

fn on_deep_stacks<T: Send>(work: impl FnOnce() -> T + Send) -> Result<T, Diagnostic> {
    rayon::ThreadPoolBuilder::new()
        .stack_size(STACK_BYTES)
        .build()
        .map(|pool| pool.install(work))
        .map_err(|error| Diagnostic::new("threads", error.to_string(), None))
}

struct Sides {
    /// Every production function in the working tree.
    current: Vec<FunctionFacts>,
    /// Functions of changed files as they were at the merge base.
    before: Vec<FunctionFacts>,
    changed_paths: BTreeSet<String>,
}

fn read_sides(snapshot: &Snapshot, diagnostics: &mut Vec<Diagnostic>) -> Sides {
    let parsed: Vec<_> = snapshot
        .files
        .par_iter()
        .map(|file| {
            let parse = |text: &Option<String>, side: &str| {
                text.as_deref()
                    .map(|text| similar_functions::extract(&snapshot.root, &file.path, text))
                    .transpose()
                    .map_err(|error| {
                        Diagnostic::new(
                            "parse",
                            format!("{side}: {error}; its functions were not reviewed"),
                            Some(file.path.clone()),
                        )
                    })
            };
            let current = parse(&file.current, "working tree")?;
            let base = parse(&file.base, "merge base")?;
            Ok((file, current, base))
        })
        .collect();
    let mut sides = Sides {
        current: Vec::new(),
        before: Vec::new(),
        changed_paths: BTreeSet::new(),
    };
    let mut test_files: Vec<PathBuf> = Vec::new();
    let mut modules: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for result in parsed {
        let (file, current, base) = match result {
            Ok(parsed) => parsed,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                continue;
            }
        };
        if file.changed {
            sides.changed_paths.insert(file.path.clone());
        }
        if let Some(current) = current {
            test_files.extend(current.test_files);
            modules.insert(snapshot.root.join(&file.path), current.modules);
            sides.current.extend(current.functions);
        }
        if let Some(base) = base {
            sides.before.extend(base.functions);
        }
    }
    let test_files = with_children(test_files, &modules);
    sides
        .current
        .retain(|f| f.size >= MIN_TOKENS && !test_files.contains(&snapshot.root.join(&f.path)));
    sides
}

/// A module declared inside a test module is test code as well.
fn with_children(
    mut pending: Vec<PathBuf>,
    modules: &BTreeMap<PathBuf, Vec<PathBuf>>,
) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    while let Some(file) = pending.pop() {
        if let Some(children) = modules.get(&file) {
            pending.extend(children.iter().filter(|c| !found.contains(*c)).cloned());
        }
        found.insert(file);
    }
    found
}

type Identity<'a> = (&'a str, &'a str, Option<&'a str>, &'a str);

fn identity(f: &FunctionFacts) -> Identity<'_> {
    (&f.path, &f.name, f.trait_name.as_deref(), &f.cfg)
}

/// Functions this change introduced, each with its status, and how many only
/// moved. A copy whose original stays put is new, not moved.
fn introduced(sides: &Sides) -> (Vec<(&FunctionFacts, &'static str)>, usize) {
    let before: BTreeMap<Identity<'_>, &FunctionFacts> =
        sides.before.iter().map(|f| (identity(f), f)).collect();
    let now: BTreeSet<Identity<'_>> = sides.current.iter().map(identity).collect();
    let mut gone: Vec<&FunctionFacts> = sides
        .before
        .iter()
        .filter(|f| !now.contains(&identity(f)))
        .collect();
    let (mut found, mut moved) = (Vec::new(), 0);
    for f in &sides.current {
        if !sides.changed_paths.contains(&f.path) {
            continue;
        }
        if let Some(old) = before.get(&identity(f)) {
            if overlap(&old.body, &f.body) < EDITED {
                found.push((f, "rewritten"));
            }
        } else if let Some(index) = origin(f, &gone) {
            gone.swap_remove(index);
            moved += 1;
        } else {
            found.push((f, "new"));
        }
    }
    (found, moved)
}

/// Where a function came from, if it only moved: the same body under any name,
/// or the same name with a light edit.
fn origin(f: &FunctionFacts, gone: &[&FunctionFacts]) -> Option<usize> {
    gone.iter().position(|old| old.body == f.body).or_else(|| {
        gone.iter()
            .position(|old| old.ident == f.ident && overlap(&old.body, &f.body) >= EDITED)
    })
}

/// Names so common that a call to one says nothing about which type it is on.
const SHARED_NAMES: &[&str] = &[
    "new", "default", "from", "into", "parse", "from_str", "try_from", "fmt", "clone", "get",
    "set", "len", "is_empty", "iter", "next", "push", "insert", "remove", "contains", "find",
    "map", "join", "read", "write", "open", "build", "run",
];

fn calls(caller: &FunctionFacts, callee: &FunctionFacts) -> bool {
    let called = &caller.features.calls;
    if !SHARED_NAMES.contains(&callee.ident.as_str()) {
        return called.contains(&callee.ident);
    }
    let mut parts = callee.name.rsplit("::");
    match (parts.next(), parts.next()) {
        (Some(name), Some(owner)) => called.contains(&format!("{owner}::{name}")),
        _ => called.contains(&callee.ident),
    }
}

/// Pairs where reuse already happens or cannot: one calls the other, both
/// implement one trait, or they are `cfg` variants of a single function.
fn already_related(new: &FunctionFacts, old: &FunctionFacts) -> bool {
    calls(new, old)
        || calls(old, new)
        || (new.trait_name.is_some() && new.trait_name == old.trait_name)
        || (new.path == old.path && new.name == old.name)
}

/// Two functions added together in one file were written side by side, so the
/// author knows both. Across files the pair is worth reporting, but once.
fn repeats_change(
    new: &FunctionFacts,
    old: &FunctionFacts,
    added: &BTreeSet<Identity<'_>>,
) -> bool {
    added.contains(&identity(old)) && (new.path == old.path || identity(new) < identity(old))
}

fn analyse(mut snapshot: Snapshot, limit: usize) -> Outcome {
    let mut diagnostics = std::mem::take(&mut snapshot.diagnostics);
    let sides = read_sides(&snapshot, &mut diagnostics);
    let (introduced, moved) = introduced(&sides);
    let added: BTreeSet<Identity<'_>> = introduced
        .iter()
        .filter(|(_, status)| *status == "new")
        .map(|(f, _)| identity(f))
        .collect();
    let rarity = Rarity::new(&sides.current);
    let mut reviews: Vec<Review<'_>> = introduced
        .par_iter()
        .map(|(function, status)| Review {
            function,
            status,
            ranked: rank(function, &sides.current, &added, &rarity),
        })
        .filter(|review| !review.ranked.is_empty())
        .collect();
    reviews.sort_by(|a, b| {
        b.ranked[0]
            .0
            .total_cmp(&a.ranked[0].0)
            .then_with(|| identity(a.function).cmp(&identity(b.function)))
    });
    let matched = reviews.len();
    reviews.truncate(limit);
    let mut outcome = Outcome {
        merge_base: Some(snapshot.merge_base),
        records: Vec::new(),
        text: String::new(),
        reviewed: introduced.len(),
        matched,
        moved,
        omitted: matched - reviews.len(),
        diagnostics,
    };
    for review in &reviews {
        describe(review, &added, &mut outcome);
    }
    outcome
}

fn rank<'a>(
    function: &FunctionFacts,
    existing: &'a [FunctionFacts],
    added: &BTreeSet<Identity<'_>>,
    rarity: &Rarity,
) -> Vec<(f64, &'a FunctionFacts)> {
    let mut ranked: Vec<_> = existing
        .iter()
        .filter(|old| !already_related(function, old) && !repeats_change(function, old, added))
        .map(|old| (rarity.score(&function.features, &old.features), old))
        .filter(|(score, _)| *score >= FLOOR)
        .collect();
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| identity(a.1).cmp(&identity(b.1)))
    });
    ranked.truncate(PER_FUNCTION);
    ranked
}

/// How often each feature occurs: sharing `strip_prefix` says more than
/// sharing `iter`.
struct Rarity {
    total: f64,
    seen: [HashMap<String, usize>; 4],
}

fn groups(features: &Features) -> [&BTreeSet<String>; 4] {
    [
        &features.calls,
        &features.types,
        &features.words,
        &features.literals,
    ]
}

/// Calls, types, words, literals: fixed by the prototype on 24 rebuilt
/// functions, not tuned per repository.
const WEIGHTS: [f64; 4] = [0.35, 0.15, 0.35, 0.15];

impl Rarity {
    fn new(functions: &[FunctionFacts]) -> Self {
        let mut seen: [HashMap<String, usize>; 4] = Default::default();
        for function in functions {
            for (counts, group) in seen.iter_mut().zip(groups(&function.features)) {
                for feature in group {
                    *counts.entry(feature.clone()).or_default() += 1;
                }
            }
        }
        Self {
            total: functions.len() as f64,
            seen,
        }
    }

    fn weight(&self, group: usize, feature: &str) -> f64 {
        let seen = self.seen[group].get(feature).copied().unwrap_or(0) as f64;
        // Something every function shares still counts a little; otherwise exact
        // clones in a tiny repository would score zero.
        (((self.total + 1.0) / (seen + 1.0)).ln() + 0.05).powi(2)
    }

    fn score(&self, left: &Features, right: &Features) -> f64 {
        let pairs = groups(left).into_iter().zip(groups(right));
        pairs
            .enumerate()
            .map(|(group, (a, b))| WEIGHTS[group] * self.cosine(group, a, b))
            .sum()
    }

    fn cosine(&self, group: usize, a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
        let sum = |set: &mut dyn Iterator<Item = &String>| -> f64 {
            set.map(|feature| self.weight(group, feature)).sum()
        };
        let shared = sum(&mut a.intersection(b));
        if shared == 0.0 {
            return 0.0;
        }
        shared / (sum(&mut a.iter()).sqrt() * sum(&mut b.iter()).sqrt())
    }
}

fn describe(review: &Review<'_>, added: &BTreeSet<Identity<'_>>, outcome: &mut Outcome) {
    let new = review.function;
    outcome.text.push_str(&format!(
        "{}:{} {} ({})\n",
        new.path, new.line, new.name, review.status
    ));
    for (index, (_, old)) in review.ranked.iter().enumerate() {
        let rank = index + 1;
        let origin = if added.contains(&identity(old)) {
            "same-change"
        } else {
            "preexisting"
        };
        let shared: [Vec<&String>; 4] = {
            let mut pairs = groups(&new.features).into_iter().zip(groups(&old.features));
            std::array::from_fn(|_| {
                pairs
                    .next()
                    .map(|(a, b)| a.intersection(b).collect())
                    .unwrap_or_default()
            })
        };
        let [calls, types, words, literals] = &shared;
        outcome.records.push(json!({
            "schema_version": 1,
            "type": "candidate",
            "rank": rank,
            "function": {"name":new.name,"path":new.path,"line":new.line,"status":review.status},
            "candidate": {"name":old.name,"path":old.path,"line":old.line,"signature":old.signature,"origin":origin},
            "shared": {"calls":calls,"types":types,"words":words,"literals":literals},
        }));
        let note = if origin == "same-change" {
            " (also added by this change)"
        } else {
            ""
        };
        outcome.text.push_str(&format!(
            "  {rank}. {}:{} {}{note}\n     {}\n",
            old.path, old.line, old.name, old.signature
        ));
        for (label, group) in ["calls", "types", "words", "literals"].iter().zip(&shared) {
            if !group.is_empty() {
                let list: Vec<&str> = group.iter().take(6).map(|item| item.as_str()).collect();
                outcome
                    .text
                    .push_str(&format!("     shares {label}: {}\n", list.join(", ")));
            }
        }
    }
}

fn print(outcome: &Outcome, base: &str, format: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    let status = if outcome.diagnostics.is_empty() {
        "complete"
    } else {
        "partial"
    };
    if format == "ndjson" {
        for diagnostic in &outcome.diagnostics {
            writeln!(out, "{}", json!(diagnostic))?;
        }
        for record in &outcome.records {
            writeln!(out, "{record}")?;
        }
        writeln!(
            out,
            "{}",
            json!({
                "schema_version": 1,
                "type": "similar-summary",
                "status": status,
                "base": base,
                "merge_base": outcome.merge_base,
                "functions_reviewed": outcome.reviewed,
                "functions_with_candidates": outcome.matched,
                "functions_moved": outcome.moved,
                "functions_omitted": outcome.omitted,
                "diagnostics": outcome.diagnostics.len(),
            })
        )?;
        return Ok(());
    }
    for diagnostic in &outcome.diagnostics {
        let path = diagnostic.path.as_deref().unwrap_or("-");
        writeln!(out, "{path}: {}: {}", diagnostic.code, diagnostic.message)?;
    }
    write!(out, "{}", outcome.text)?;
    writeln!(
        out,
        "{status}: {} new or rewritten functions, {} with candidates, {} omitted, {} moved, {} diagnostics",
        outcome.reviewed,
        outcome.matched,
        outcome.omitted,
        outcome.moved,
        outcome.diagnostics.len()
    )?;
    if outcome.matched > 0 {
        writeln!(
            out,
            "Candidates are questions: does the existing function already do this job for the same reason? Shared syntax alone is not a match."
        )?;
    }
    Ok(())
}
