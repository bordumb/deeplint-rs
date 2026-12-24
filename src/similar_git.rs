//! Read-only git adapter for `similar`: which Rust files changed, and their
//! text on both sides. It never checks anything out.

use crate::model::Diagnostic;
use rayon::prelude::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) struct SourceFile {
    /// Repository-relative path with forward slashes.
    pub path: String,
    /// Text in the working tree; `None` when the file is gone.
    pub current: Option<String>,
    /// Text at the merge base; `None` when the file did not exist.
    pub base: Option<String>,
    pub changed: bool,
}

pub(crate) struct Snapshot {
    pub root: PathBuf,
    pub merge_base: String,
    pub files: Vec<SourceFile>,
    pub diagnostics: Vec<Diagnostic>,
}

pub(crate) fn snapshot(cwd: &Path, base: &str) -> Result<Snapshot, Diagnostic> {
    let root = PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"])?.trim());
    if base.is_empty() || base.starts_with('-') {
        return Err(failure(format!("{base:?} is not a revision")));
    }
    let merge_base = git(&root, &["merge-base", base, "HEAD"])
        .map_err(|error| {
            failure(format!(
                "no merge base for {base:?} and HEAD: {}",
                error.message
            ))
        })?
        .trim()
        .to_string();
    let listing = list(&root, &merge_base)?;
    let read: Vec<Result<SourceFile, Diagnostic>> = listing
        .all
        .par_iter()
        .filter(|path| is_production_path(path))
        .map(|path| read_file(&root, &merge_base, &listing, path))
        .collect();
    let (mut files, mut diagnostics) = (Vec::new(), Vec::new());
    for result in read {
        match result {
            Ok(file) => files.push(file),
            Err(diagnostic) => diagnostics.push(diagnostic),
        }
    }
    Ok(Snapshot {
        root,
        merge_base,
        files,
        diagnostics,
    })
}

struct Listing {
    all: BTreeSet<String>,
    changed: BTreeSet<String>,
    at_base: BTreeSet<String>,
}

fn list(root: &Path, merge_base: &str) -> Result<Listing, Diagnostic> {
    let tracked = git(root, &["ls-files", "-z", "--", "*.rs"])?;
    let others = ["ls-files", "-z", "--others", "--exclude-standard"];
    let untracked = git(root, &[&others[..], &["--", "*.rs"]].concat())?;
    let differs = ["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff"];
    let compared = [&differs[..], &[merge_base, "--", "*.rs"]].concat();
    let compared = paths(&git(root, &compared)?);
    // Added files are the ones without a base side; asking git for them avoids
    // listing every file in the tree.
    let added = [&differs[..], &["--diff-filter=A", merge_base, "--", "*.rs"]].concat();
    let added = paths(&git(root, &added)?);
    let changed: BTreeSet<String> = compared.union(&paths(&untracked)).cloned().collect();
    Ok(Listing {
        all: paths(&tracked).union(&changed).cloned().collect(),
        at_base: compared.difference(&added).cloned().collect(),
        changed,
    })
}

fn read_file(
    root: &Path,
    merge_base: &str,
    listing: &Listing,
    path: &str,
) -> Result<SourceFile, Diagnostic> {
    let changed = listing.changed.contains(path);
    let base = if changed && listing.at_base.contains(path) {
        let shown = git(root, &["show", &format!("{merge_base}:{path}")]);
        Some(shown.map_err(|error| Diagnostic {
            path: Some(path.into()),
            ..error
        })?)
    } else {
        None
    };
    Ok(SourceFile {
        current: read_current(root, path)?,
        base,
        changed,
        path: path.to_string(),
    })
}

fn paths(listing: &str) -> BTreeSet<String> {
    listing
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Cargo's own directories for code outside the shipped crate. Below `src`,
/// the same names are ordinary modules.
fn is_production_path(path: &str) -> bool {
    !path
        .split('/')
        .take_while(|part| *part != "src")
        .any(|part| matches!(part, "tests" | "benches" | "examples" | "fuzz"))
}

fn read_current(root: &Path, path: &str) -> Result<Option<String>, Diagnostic> {
    let full = root.join(path);
    // A link repeats a file that is listed under its own name, and reading a
    // device or pipe could block.
    if full.symlink_metadata().is_ok_and(|found| !found.is_file()) {
        return Ok(None);
    }
    match std::fs::read_to_string(full) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Diagnostic::new(
            "source-read",
            error.to_string(),
            Some(path.to_string()),
        )),
    }
}

fn failure(message: String) -> Diagnostic {
    Diagnostic::new("git", message, None)
}

fn git(directory: &Path, args: &[&str]) -> Result<String, Diagnostic> {
    let done = Command::new("git")
        // Only read: no index refresh, background daemon or download.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["-c", "diff.autoRefreshIndex=false"])
        .args(["-c", "core.fsmonitor=false"])
        .current_dir(directory)
        .args(args)
        .output()
        .map_err(|error| failure(format!("cannot run git: {error}")))?;
    if !done.status.success() {
        return Err(failure(
            String::from_utf8_lossy(&done.stderr).trim().to_string(),
        ));
    }
    String::from_utf8(done.stdout).map_err(|error| failure(format!("git {}: {error}", args[0])))
}
