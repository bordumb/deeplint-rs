use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("temporary project");
    let manifest = "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    write(dir.path(), "Cargo.toml", manifest);
    for (path, content) in files {
        write(dir.path(), path, content);
    }
    dir
}

fn write(root: &Path, path: &str, content: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().expect("parent")).expect("directory");
    fs::write(full, content).expect("file");
}

/// Exit status and output of the installed binary, run in `dir`.
fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run binary");
    let text = |bytes| String::from_utf8(bytes).expect("utf8 output");
    let code = output.status.code().expect("exit status");
    (code, text(output.stdout), text(output.stderr))
}

/// Every file under `skills/`, with its path from there.
fn skill_files() -> Vec<(String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skills");
    let mut files = Vec::new();
    let mut pending = vec![root.clone()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).expect("directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "md") {
                let name = path.strip_prefix(&root).expect("inside skills");
                let name = name.to_str().expect("utf8").replace('\\', "/");
                files.push((name, fs::read_to_string(&path).expect("file")));
            }
        }
    }
    files.sort();
    files
}

/// The name the CLI uses for a file.
fn page(file: &str) -> &str {
    file.strip_suffix("/SKILL.md")
        .or(file.strip_suffix(".md"))
        .expect("Markdown file")
}

fn toml_examples(content: &str) -> Vec<&str> {
    let blocks = content.split("```toml\n").skip(1);
    blocks
        .map(|rest| rest.split("```").next().expect("closed block"))
        .collect()
}

#[test]
fn every_skill_file_is_listed_and_readable_from_the_binary_alone() {
    let dir = TempDir::new().expect("empty directory");
    let (code, list, _) = run(dir.path(), &["skills"]);
    assert_eq!(code, 0);
    let files = skill_files();
    assert!(files.len() > 2);
    for (file, content) in &files {
        let mut parts = content.splitn(3, "---\n");
        let (header, body) = (parts.nth(1).expect(file), parts.next().expect(file));
        let description = header
            .lines()
            .find_map(|line| line.strip_prefix("description: "))
            .unwrap_or_else(|| panic!("{file} needs a description"));
        let name = page(file);
        assert!(list.contains(name) && list.contains(description), "{file}");
        let (code, shown, _) = run(dir.path(), &["skills", name]);
        assert_eq!(code, 0);
        assert!(shown.contains(body.trim()), "{file}");
        assert!(!shown.contains("description: "), "{file}");
    }
}

#[test]
fn a_skill_names_its_other_pages_as_commands() {
    let dir = TempDir::new().expect("empty directory");
    let (_, shown, _) = run(dir.path(), &["skills", "configure-rules"]);
    for (file, _) in skill_files() {
        if file.starts_with("configure-rules/") && !file.ends_with("SKILL.md") {
            assert!(shown.contains(&format!("deeplint-rs skills {}", page(&file))));
        }
    }
    let (code, with_extension, _) = run(dir.path(), &["skills", "configure-rules/sans-io.md"]);
    let (_, without, _) = run(dir.path(), &["skills", "configure-rules/sans-io"]);
    assert_eq!((code, with_extension), (0, without));
    let (code, _, error) = run(dir.path(), &["skills", "nope"]);
    assert_eq!(code, 2);
    assert!(error.contains("nope") && error.contains("triage-findings"));
}

#[test]
fn links_between_skill_files_work() {
    let files = skill_files();
    for (file, content) in &files {
        let folder = file.rsplit_once('/').expect("inside a skill").0;
        let targets = content.split("](").skip(1);
        for target in targets.filter_map(|rest| rest.split(')').next()) {
            if target.contains("://") {
                continue;
            }
            let path = format!("{folder}/{}", target.split('#').next().expect("path"));
            assert!(
                files.iter().any(|(name, _)| *name == path),
                "{file}: {target}"
            );
        }
    }
}

#[test]
fn every_settings_example_loads_and_every_setting_has_an_example() {
    let files = skill_files();
    let examples: Vec<(&str, &str)> = files
        .iter()
        .flat_map(|(file, content)| {
            toml_examples(content)
                .into_iter()
                .map(|e| (file.as_str(), e))
        })
        .collect();
    let dir = project(&[("src/lib.rs", "")]);
    for (file, example) in &examples {
        write(dir.path(), "deeplint.toml", example);
        let (_, output, _) = run(dir.path(), &["check", "--format", "ndjson"]);
        for line in output.lines() {
            let record: Value = serde_json::from_str(line).expect("JSON record");
            let code = record["code"].as_str().unwrap_or_default();
            let is_broken = code.starts_with("config") || code.starts_with("invalid");
            assert!(!is_broken, "{file}: {}\n{example}", record["message"]);
        }
    }
    // The parser names every table it accepts, so a new one cannot be missed.
    write(dir.path(), "deeplint.toml", "no_such_table = 1\n");
    let (_, output, errors) = run(dir.path(), &["check"]);
    let output = output + &errors;
    let tables = output
        .split("expected one of ")
        .nth(1)
        .expect("table names");
    let tables = tables.lines().next().expect("one line").split(", ");
    for table in tables.map(|name| name.trim_matches('`')) {
        let is_shown = |(_, example): &(&str, &str)| example.contains(&format!("[{table}]"));
        assert!(examples.iter().any(is_shown), "no example sets {table}");
    }
    assert!(output.contains("deeplint-rs skills configure-rules"));
}

#[test]
fn explain_lists_rules_and_points_to_their_setup() {
    let dir = TempDir::new().expect("empty directory");
    let (code, list, _) = run(dir.path(), &["explain"]);
    assert_eq!(code, 0);
    assert!(list.contains("restricted-use") && list.contains("silent-fallback"));
    for (file, content) in skill_files() {
        let rules = content
            .lines()
            .find_map(|line| line.strip_prefix("rules: "));
        for rule in rules
            .unwrap_or_default()
            .split(", ")
            .filter(|r| !r.is_empty())
        {
            let (code, shown, _) = run(dir.path(), &["explain", rule]);
            assert_eq!(code, 0, "{file} names {rule}");
            assert!(shown.contains(&format!("deeplint-rs skills {}", page(&file))));
        }
    }
    let (_, shown, _) = run(dir.path(), &["explain", "restricted-use"]);
    assert!(shown.contains("deeplint-rs skills configure-rules/restricted-uses"));
    let (code, _, error) = run(dir.path(), &["explain", "nope"]);
    assert_eq!(code, 2);
    assert!(error.contains("deeplint-rs explain"));
}

#[test]
fn help_describes_every_command_and_says_where_to_start() {
    let dir = TempDir::new().expect("empty directory");
    let (code, help, _) = run(dir.path(), &["--help"]);
    assert_eq!(code, 0);
    for command in ["check", "explain", "compare", "similar", "skills"] {
        let line = help
            .lines()
            .find(|line| line.trim_start().starts_with(command));
        let words = line.expect(command).split_whitespace().count();
        assert!(words > 3, "{command} has no description");
    }
    assert!(help.contains("deeplint-rs skills triage-findings"));
    assert!(help.contains("deeplint-rs skills configure-rules"));
}
