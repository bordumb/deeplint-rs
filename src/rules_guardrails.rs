//! Reports crates that switch off a check the workspace relies on.

use crate::config::Config;
use crate::model::{Context, Finding, GuardrailLoss};
use crate::rules_common::emit;
use crate::source::Inventory;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn evaluate_guardrails(
    inv: &Inventory,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let mut reported = BTreeSet::new();
    for fact in &inv.guardrails {
        for loss in &fact.losses {
            // Several packages may share one nested configuration.
            if reported.insert((&loss.site.path, loss.shape)) {
                report(&fact.package, loss, config, context, out);
            }
        }
        let mut by_file: BTreeMap<&str, GuardrailLoss> = BTreeMap::new();
        let allows = inv.crate_allows.iter();
        for allow in allows.filter(|allow| allow.package == fact.package) {
            let guarded = &fact.guarded;
            let is_lost = |lint: &&String| {
                guarded.contains(*lint) || (*lint == "warnings" && !guarded.is_empty())
            };
            let lost = allow.lints.iter().filter(is_lost).cloned();
            let known = by_file
                .entry(&allow.site.path)
                .or_insert_with(|| GuardrailLoss {
                    shape: "crate-allow",
                    lost: Vec::new(),
                    site: allow.site.clone(),
                });
            known.lost.extend(lost);
        }
        for mut loss in by_file.into_values().filter(|loss| !loss.lost.is_empty()) {
            loss.lost.sort();
            loss.lost.dedup();
            report(&fact.package, &loss, config, context, out);
        }
    }
}

fn report(
    package: &str,
    loss: &GuardrailLoss,
    config: &Config,
    context: &Context,
    out: &mut Vec<Finding>,
) {
    let lost = loss.lost.join(", ");
    let path = &loss.site.path;
    let message = match loss.shape {
        "crate-allow" => format!(
            "{path} switches off {lost} for the whole crate and gives no reason. Allow it on the items that need it, or add reason = \"...\"."
        ),
        "clippy-config" => format!(
            "{path} replaces the root Clippy configuration and leaves out {lost}. Repeat what should still be banned here, and name the rest in a comment that says why."
        ),
        _ => format!(
            "{package} does not inherit the workspace lints, so {lost} is not enforced in it. Add workspace = true under [lints]."
        ),
    };
    let evidence = json!({"package": package, "shape": loss.shape, "lost": loss.lost});
    let rule = "disabled-guardrail";
    emit(out, config, context, rule, &loss.site, message, evidence);
}
