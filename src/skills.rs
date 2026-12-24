//! The guides under `skills/`, as built into the program by `build.rs`.

static FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/skills.rs"));

/// One guide. `configure-rules` is `configure-rules/SKILL.md`, and
/// `configure-rules/sans-io` is `configure-rules/sans-io.md`.
pub struct Page {
    pub name: &'static str,
    pub description: &'static str,
    rules: &'static str,
    body: &'static str,
}

pub fn pages() -> impl Iterator<Item = Page> {
    FILES.iter().map(|(file, content)| {
        let (header, body) = split_header(content);
        let field = |name: &str| {
            let mut lines = header.lines();
            lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
        };
        Page {
            name: page_name(file),
            description: field("description").unwrap_or("A file used by this skill."),
            rules: field("rules").unwrap_or(""),
            body,
        }
    })
}

/// The guide that says how to set up or settle a rule.
pub fn page_for_rule(rule: &str) -> Option<&'static str> {
    pages()
        .find(|page| page.rules.split(", ").any(|name| name == rule))
        .map(|page| page.name)
}

/// Print one guide, or list them all.
pub fn run(name: Option<&str>) -> i32 {
    let Some(name) = name else {
        println!("Read one with `deeplint-rs skills NAME`.\n\n{}", list(""));
        return 0;
    };
    let wanted = page_name(name.trim_end_matches('/'));
    let Some(page) = pages().find(|page| page.name == wanted) else {
        eprintln!("unknown skill: {name}. There are these:\n\n{}", list(""));
        return 2;
    };
    println!("{}", page.body.trim());
    let skill = wanted.split('/').next().unwrap_or(wanted);
    let others = list(&format!("{skill}/"));
    if wanted == skill && !others.is_empty() {
        println!("\n## Read the pages of this skill\n\n{others}");
    }
    0
}

/// Every guide whose name starts with `prefix`, as the command that prints it.
fn list(prefix: &str) -> String {
    let found = pages().filter(|page| page.name.starts_with(prefix));
    let entries: Vec<String> = found
        .map(|page| format!("deeplint-rs skills {}\n    {}", page.name, page.description))
        .collect();
    entries.join("\n")
}

fn page_name(file: &str) -> &str {
    file.strip_suffix("/SKILL.md")
        .or_else(|| file.strip_suffix(".md"))
        .unwrap_or(file)
}

/// The lines between the two `---` markers, and what follows them.
fn split_header(content: &'static str) -> (&'static str, &'static str) {
    content
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .unwrap_or(("", content))
}
