//! Reads which lints a workspace denies and where a crate loses them.

use crate::model::{GuardrailFact, GuardrailLoss, Site};
use crate::source::Package;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Clippy lists of banned items, and the lint that enforces each.
const BANS: &[(&str, &str)] = &[
    ("disallowed-macros", "clippy::disallowed_macros"),
    ("disallowed-methods", "clippy::disallowed_methods"),
    ("disallowed-types", "clippy::disallowed_types"),
];

type Levels = BTreeMap<String, String>;

pub fn read_guardrails(root: &Path, packages: &[Package]) -> Vec<GuardrailFact> {
    let workspace = read_toml(&root.join("Cargo.toml"))
        .and_then(|manifest| Some(levels(manifest.get("workspace")?.get("lints")?)))
        .unwrap_or_default();
    let clippy = [root.join("clippy.toml"), root.join(".clippy.toml")];
    let clippy = clippy.iter().find_map(|path| read_toml(path));
    let selected = packages.iter().filter(|package| package.selected);
    selected
        .filter_map(|package| {
            let manifest_path = root.join(&package.manifest_path);
            let manifest = read_toml(&manifest_path)?;
            let lints = manifest.get("lints");
            let inherits = lints
                .and_then(|lints| lints.get("workspace"))
                .and_then(toml::Value::as_bool)
                == Some(true);
            let own = lints.map(levels).unwrap_or_default();
            let mut losses = Vec::new();
            if !inherits {
                let lost = denied(&workspace).filter(|lint| !own.contains_key(*lint));
                losses.extend(loss("lints-not-inherited", &package.manifest_path, lost));
            }
            let directory = manifest_path.parent()?;
            let nested = nested_config(root, directory);
            if let (Some(shared), Some(path)) = (&clippy, &nested) {
                losses.extend(lost_bans(root, shared, path));
            }
            let nested = nested.and_then(|path| read_toml(&path));
            let config = nested.as_ref().or(clippy.as_ref());
            let effective = if inherits { &workspace } else { &own };
            let mut guarded: BTreeSet<String> = denied(effective).cloned().collect();
            for (list, lint) in BANS {
                if config.is_some_and(|config| !banned(config, list).is_empty()) {
                    guarded.insert((*lint).to_string());
                }
            }
            Some(GuardrailFact {
                package: package.name.clone(),
                guarded,
                losses,
            })
        })
        .collect()
}

/// `None` also for an invalid file: Cargo and Clippy report those themselves.
fn read_toml(path: &Path) -> Option<toml::Value> {
    let content = std::fs::read_to_string(path).ok()?;
    toml::from_str(&content).ok()
}

/// Lint levels by name as attributes spell them, such as `clippy::exit`.
fn levels(lints: &toml::Value) -> Levels {
    let mut found = Levels::new();
    for (tool, table) in lints.as_table().into_iter().flatten() {
        for (name, value) in table.as_table().into_iter().flatten() {
            let level = value.get("level").unwrap_or(value);
            let name = name.replace('-', "_");
            let name = match tool.as_str() {
                "rust" => name,
                tool => format!("{tool}::{name}"),
            };
            found.insert(name, level.as_str().unwrap_or_default().to_string());
        }
    }
    found
}

fn denied(levels: &Levels) -> impl Iterator<Item = &String> {
    let denied = levels
        .iter()
        .filter(|(_, level)| matches!(level.as_str(), "deny" | "forbid"));
    denied.map(|(lint, _)| lint)
}

/// Clippy uses the closest configuration only; it does not merge them.
fn nested_config(root: &Path, package: &Path) -> Option<PathBuf> {
    package
        .ancestors()
        .take_while(|directory| directory.starts_with(root) && *directory != root)
        .flat_map(|directory| {
            [
                directory.join("clippy.toml"),
                directory.join(".clippy.toml"),
            ]
        })
        .find(|path| path.is_file())
}

/// Root bans the nested file neither repeats nor mentions in a comment.
fn lost_bans(root: &Path, shared: &toml::Value, path: &Path) -> Option<GuardrailLoss> {
    let content = std::fs::read_to_string(path).ok()?;
    let nested = toml::from_str(&content).ok()?;
    let lost: BTreeSet<String> = BANS
        .iter()
        .flat_map(|(list, _)| &banned(shared, list) - &banned(&nested, list))
        .filter(|item| !content.contains(item.as_str()))
        .collect();
    let path = crate::source_facts::normalize_rel_path(root, path);
    loss("clippy-config", &path, lost.iter())
}

fn banned(config: &toml::Value, list: &str) -> BTreeSet<String> {
    let items = config.get(list).and_then(toml::Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("path").unwrap_or(item).as_str())
        .map(str::to_string)
        .collect()
}

fn loss<'a>(
    shape: &'static str,
    path: &str,
    lost: impl Iterator<Item = &'a String>,
) -> Option<GuardrailLoss> {
    let lost: Vec<String> = lost.cloned().collect();
    (!lost.is_empty()).then(|| GuardrailLoss {
        shape,
        lost,
        site: Site {
            path: path.to_string(),
            line: 1,
            column: 1,
        },
    })
}
