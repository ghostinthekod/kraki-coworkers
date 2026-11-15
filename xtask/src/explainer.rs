//! `cargo xtask explainer`: builds `docs/explainer.html`, the clickable explainer of the design
//! (docs/explainer/PLAN.md), with LikeC4 in a `node:22` container.
//!
//! The parts, phases and walkthroughs are written by hand in `docs/explainer/src/*.c4`. This step
//! adds what the documents already say, so the explainer can't drift from them:
//!
//! * a part names its ADRs and tickets with a comment line `// refs: 0001 0006 P1-03`, which
//!   becomes links (and metadata) on that part, and an arrow from each ADR box to it;
//! * notes and descriptions cite with `{{adr 0001}}` and `{{ticket P1-03}}`, which become links;
//! * the ADR boxes and the decision views are generated from `docs/adr/*.md`.
//!
//! The build fails when an id doesn't exist, or when an ADR or a finished ticket appears nowhere.

use crate::{root, step};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::path::Path;
use std::process::Command;

/// Pinned: the spike was checked against this version (docs/research/design-explainer.md).
const LIKEC4: &str = "likec4@1.61.0";

/// The decision themes, in the order the map shows them.
const THEMES: &[(&str, &str, &[&str])] = &[
    ("access", "Access and identity", &["0001", "0002", "0006", "0010"]),
    ("chat", "Chat and the job queue", &["0003", "0009", "0011", "0012"]),
    ("config", "Config and setup", &["0004", "0007", "0015"]),
    ("quality", "Quality and safety", &["0005", "0008", "0013", "0014"]),
];

pub struct Adr {
    pub number: String,
    pub file: String,
    pub title: String,
    pub status: String,
    pub decided: Option<String>,
}

pub struct Ticket {
    pub id: String,
    pub file: String,
    pub title: String,
    pub status: String,
}

fn plain(s: &str) -> String {
    let link = regex::Regex::new(r"\[([^\]]+)\]\([^)]+\)").unwrap();
    link.replace_all(s, "$1").replace("**", "").replace('`', "").replace('\'', "’").trim().to_string()
}

pub fn adrs(dir: &Path) -> Result<Vec<Adr>> {
    let decided = regex::Regex::new(r"We decided[^.]*\.").unwrap();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if !name.ends_with(".md") || !name.chars().take(4).all(|c| c.is_ascii_digit()) {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        let title = text.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or(&name).to_string();
        let status = text.lines().find_map(|l| l.strip_prefix("status:")).unwrap_or("unknown").trim().to_string();
        out.push(Adr { number: name[..4].to_string(), file: name.clone(), title: plain(&title), status, decided: decided.find(&text).map(|m| plain(m.as_str())) });
    }
    out.sort_by(|a, b| a.number.cmp(&b.number));
    Ok(out)
}

/// The ticket index, `docs/tickets/README.md`: `| [P1-03](P1-03-mcp-gateway.md) | Title | deps | status |`.
pub fn tickets(index: &str) -> Vec<Ticket> {
    let row = regex::Regex::new(r"^\|\s*\[([A-Z0-9.\-]+)\]\(([^)]+)\)\s*\|\s*([^|]+?)\s*\|[^|]*\|\s*([^|]+?)\s*\|").unwrap();
    index
        .lines()
        .filter_map(|l| row.captures(l))
        .map(|c| Ticket { id: c[1].to_string(), file: c[2].to_string(), title: plain(&c[3]), status: c[4].trim().to_string() })
        .collect()
}

/// What the hand-written sources refer to, and the sources with refs and citations expanded.
pub struct Expanded {
    pub files: Vec<(String, String)>,
    /// element FQN -> ADR numbers it names
    pub shapes: BTreeMap<String, BTreeSet<String>>,
    pub adrs_used: BTreeSet<String>,
    pub tickets_used: BTreeSet<String>,
    pub unknown: Vec<String>,
}

fn link_line(indent: &str, id: &str, adrs: &BTreeMap<String, &Adr>, tickets: &BTreeMap<String, &Ticket>) -> Option<String> {
    if let Some(a) = adrs.get(id) {
        let short: String = a.title.chars().take(70).collect();
        return Some(format!("{indent}link ./adr/{} 'ADR {} · {}{}'", a.file, a.number, short, if a.title.chars().count() > 70 { "…" } else { "" }));
    }
    tickets.get(id).map(|t| format!("{indent}link ./tickets/{} '{} · {} ({})'", t.file, t.id, t.title, t.status))
}

/// An element declaration (`name = kind ...`), whose block the next `// refs:` line is inside.
static DECL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*[A-Za-z_][A-Za-z0-9_-]*\b").unwrap());
/// `{{adr 0007}}` or `{{ticket P3-02}}` in notes and descriptions.
static CITE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\{\{(adr|ticket)\s+([A-Z0-9.\-]+)\}\}").unwrap());

/// Expands `// refs:` lines and `{{adr …}}` / `{{ticket …}}` citations, and records which element
/// names which ADRs (for the "shapes" arrows).
pub fn expand(sources: &[(String, String)], adr_list: &[Adr], ticket_list: &[Ticket]) -> Expanded {
    let mut x = Expander {
        adrs: adr_list.iter().map(|a| (a.number.clone(), a)).collect(),
        tickets: ticket_list.iter().map(|t| (t.id.clone(), t)).collect(),
        out: Expanded { files: Vec::new(), shapes: BTreeMap::new(), adrs_used: BTreeSet::new(), tickets_used: BTreeSet::new(), unknown: Vec::new() },
    };
    for (name, text) in sources {
        let expanded = x.file(name, text);
        x.out.files.push((name.clone(), expanded));
    }
    x.out
}

struct Expander<'a> {
    adrs: BTreeMap<String, &'a Adr>,
    tickets: BTreeMap<String, &'a Ticket>,
    out: Expanded,
}

impl Expander<'_> {
    fn file(&mut self, name: &str, text: &str) -> String {
        // The declared names of the blocks we're in (None for anonymous blocks).
        let mut stack: Vec<Option<String>> = Vec::new();
        let mut lines = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some(ids) = trimmed.strip_prefix("// refs:") {
                let indent = &line[..line.len() - trimmed.len()];
                let fqn: Vec<String> = stack.iter().flatten().cloned().collect();
                lines.extend(self.refs(name, indent, ids, &fqn.join(".")));
                continue;
            }
            lines.push(self.citations(name, line));
            track_nesting(&mut stack, line);
        }
        lines.join("\n") + "\n"
    }

    /// One link line per id in a `// refs:` line; ADRs named inside an element shape it.
    fn refs(&mut self, name: &str, indent: &str, ids: &str, fqn: &str) -> Vec<String> {
        let mut lines = Vec::new();
        for id in ids.split_whitespace() {
            match link_line(indent, id, &self.adrs, &self.tickets) {
                Some(l) => lines.push(l),
                None => self.out.unknown.push(format!("{name}: refs {id}")),
            }
            if self.adrs.contains_key(id) {
                self.out.adrs_used.insert(id.to_string());
                if !fqn.is_empty() {
                    self.out.shapes.entry(fqn.to_string()).or_default().insert(id.to_string());
                }
            } else if self.tickets.contains_key(id) {
                self.out.tickets_used.insert(id.to_string());
            }
        }
        lines
    }

    /// The line with its citations as Markdown links.
    fn citations(&mut self, name: &str, line: &str) -> String {
        CITE.replace_all(line, |c: &regex::Captures| self.citation(name, &c[1], &c[2]).unwrap_or_else(|| c[0].to_string())).into_owned()
    }

    /// The link for one citation, or None (and noted as unknown) for an id that doesn't exist.
    fn citation(&mut self, name: &str, kind: &str, id: &str) -> Option<String> {
        let link = match kind {
            "adr" => self.adrs.get(id).map(|a| format!("[ADR {}](adr/{})", a.number, a.file)),
            _ => self.tickets.get(id).map(|t| format!("[{}](tickets/{})", t.id, t.file)),
        };
        match &link {
            Some(_) if kind == "adr" => self.out.adrs_used.insert(id.to_string()),
            Some(_) => self.out.tickets_used.insert(id.to_string()),
            None => {
                self.out.unknown.push(format!("{name}: {{{{{kind} {id}}}}}"));
                false
            }
        };
        link
    }
}

/// Element nesting, for the FQN of the next `// refs:` line: the first `{` on a declaration line
/// opens that element's block; any other `{` an anonymous one.
fn track_nesting(stack: &mut Vec<Option<String>>, line: &str) {
    let mut declared = DECL.captures(line).map(|c| c[1].to_string());
    for ch in line.chars() {
        match ch {
            '{' => stack.push(declared.take()),
            '}' => {
                stack.pop();
            }
            _ => {}
        }
    }
}

/// The generated ADR boxes, "shapes" arrows and decision views.
pub fn decisions(adr_list: &[Adr], shapes: &BTreeMap<String, BTreeSet<String>>) -> String {
    let mut s = String::from("// Generated by cargo xtask explainer from docs/adr/*.md. Don't edit.\n\nmodel {\n");
    s.push_str(&decision_boxes(adr_list));
    s.push_str(&shapes_arrows(shapes));
    s.push_str("}\n\nviews {\n");
    s.push_str(&decisions_map());
    for (id, label, numbers) in THEMES {
        s.push_str(&theme_view(id, label, numbers, shapes));
    }
    s.push_str("}\n");
    s
}

/// One box per ADR, in the Decisions area.
fn decision_boxes(adr_list: &[Adr]) -> String {
    let mut s = String::from("  decisions = area 'Decisions' {\n    description 'The architecture decision records (ADRs): what we decided and why.'\n");
    for a in adr_list {
        let decided = a.decided.clone().unwrap_or_else(|| a.title.clone());
        s.push_str(&format!(
            "    adr{n} = decision 'ADR {n}' {{\n      summary '{title}'\n      description '''\n        **{decided}**\n\n        Status: {status}. The full record: [ADR {n}](adr/{file}).\n      '''\n      link ./adr/{file} 'ADR {n}'\n    }}\n",
            n = a.number,
            title = a.title,
            decided = decided,
            status = a.status,
            file = a.file
        ));
    }
    s.push_str("  }\n\n");
    s
}

/// A dotted "shapes" arrow from each ADR to each part it shapes.
fn shapes_arrows(shapes: &BTreeMap<String, BTreeSet<String>>) -> String {
    let mut s = String::new();
    for (fqn, numbers) in shapes {
        for n in numbers {
            s.push_str(&format!("  decisions.adr{n} -> {fqn} 'shapes' {{\n    style {{\n      line dotted\n    }}\n  }}\n"));
        }
    }
    s
}

/// The map: every decision, grouped by theme, with how decisions change each other.
fn decisions_map() -> String {
    let mut s = String::from("  view decisions {\n    title '2 · Decisions / All decisions'\n    description 'Every architecture decision, grouped by theme. Arrows show where one decision changes another. Open a theme to see the parts each decision shapes.'\n");
    for (_, label, numbers) in THEMES {
        s.push_str(&format!("    group '{label}' {{\n"));
        for n in *numbers {
            s.push_str(&format!("      include decisions.adr{n}\n"));
        }
        s.push_str("    }\n");
    }
    s.push_str("    autoLayout LeftRight\n  }\n");
    s
}

/// One theme's decisions and the parts they shape.
fn theme_view(id: &str, label: &str, numbers: &[&str], shapes: &BTreeMap<String, BTreeSet<String>>) -> String {
    let mut s = format!("  view decisions_{id} {{\n    title '2 · Decisions / {label}'\n    description 'The {} decisions and the parts they shape.'\n", label.to_lowercase());
    for n in numbers {
        s.push_str(&format!("    include decisions.adr{n}\n"));
        for (fqn, used) in shapes {
            if used.contains(*n) {
                s.push_str(&format!("    include {fqn}\n"));
            }
        }
    }
    s.push_str("    autoLayout LeftRight\n  }\n");
    s
}

/// ADRs and finished tickets that appear nowhere in the explainer.
pub fn missing(adr_list: &[Adr], ticket_list: &[Ticket], used_adrs: &BTreeSet<String>, used_tickets: &BTreeSet<String>) -> Vec<String> {
    let mut out: Vec<String> = adr_list.iter().filter(|a| !used_adrs.contains(&a.number)).map(|a| format!("ADR {} ({})", a.number, a.title)).collect();
    out.extend(ticket_list.iter().filter(|t| t.status.starts_with("done") && !used_tickets.contains(&t.id)).map(|t| format!("ticket {} ({})", t.id, t.title)));
    out
}

pub fn run(check_only: bool) -> Result<bool> {
    let docs = root().join("docs");
    let adr_list = adrs(&docs.join("adr"))?;
    let ticket_list = tickets(&std::fs::read_to_string(docs.join("tickets").join("README.md"))?);
    let sources = read_sources(&docs.join("explainer").join("src"))?;
    step(&format!("Explainer: {} sources, {} ADRs, {} tickets", sources.len(), adr_list.len(), ticket_list.len()));
    let ex = expand(&sources, &adr_list, &ticket_list);
    check(&ex, &adr_list, &ticket_list)?;
    if check_only {
        return Ok(true);
    }
    let build = docs.join("explainer").join("build");
    write_build(&build, &ex, &adr_list)?;
    likec4_build(&docs)?;
    std::fs::copy(build.join("dist").join("index.html"), docs.join("explainer.html")).context("copying the built page")?;
    let size = std::fs::metadata(docs.join("explainer.html"))?.len();
    println!("\nBuilt docs/explainer.html ({:.1} MB). Open it from the repo so links to docs/adr and docs/tickets work.", size as f64 / 1_048_576.0);
    Ok(true)
}

/// The `.c4` sources, by file name.
fn read_sources(src: &Path) -> Result<Vec<(String, String)>> {
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(src).context("docs/explainer/src")? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "c4") {
            sources.push((path.file_name().unwrap_or_default().to_string_lossy().to_string(), std::fs::read_to_string(&path)?));
        }
    }
    sources.sort();
    Ok(sources)
}

/// Every cited id exists, and every ADR and finished ticket appears somewhere.
fn check(ex: &Expanded, adr_list: &[Adr], ticket_list: &[Ticket]) -> Result<()> {
    let mut problems = ex.unknown.clone();
    problems.extend(missing(adr_list, ticket_list, &ex.adrs_used, &ex.tickets_used).into_iter().map(|m| format!("not in the explainer: {m}")));
    if !problems.is_empty() {
        for p in &problems {
            println!("  ✗ {p}");
        }
        bail!("{} problem(s); fix the refs in docs/explainer/src", problems.len());
    }
    println!("  every id exists; all {} ADRs and every finished ticket appear", adr_list.len());
    Ok(())
}

/// The expanded sources and the generated decisions, in a fresh build folder.
fn write_build(build: &Path, ex: &Expanded, adr_list: &[Adr]) -> Result<()> {
    let _ = std::fs::remove_dir_all(build);
    std::fs::create_dir_all(build)?;
    for (name, text) in &ex.files {
        std::fs::write(build.join(name), text)?;
    }
    std::fs::write(build.join("decisions.generated.c4"), decisions(adr_list, &ex.shapes))?;
    Ok(())
}

/// LikeC4 validates the build folder and builds one HTML page, in a node container.
fn likec4_build(docs: &Path) -> Result<()> {
    step(&format!("Explainer: LikeC4 build ({LIKEC4}, node:22 container)"));
    let docs_host = docs.to_string_lossy().to_string();
    let status = Command::new("docker")
        .args(["run", "--rm", "-v", &format!("{docs_host}:/docs"), "-w", "/docs/explainer/build", "node:22", "sh", "-c"])
        .arg(format!(
            "npx --yes {LIKEC4} validate /docs/explainer/build && npx --yes {LIKEC4} build --no-use-dot --output-single-file --base ./ --title 'Foo coworker platform' -o /docs/explainer/build/dist /docs/explainer/build"
        ))
        .env("MSYS_NO_PATHCONV", "1")
        .status()
        .context("docker (is Docker running?)")?;
    if !status.success() {
        bail!("the LikeC4 build failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> (Vec<Adr>, Vec<Ticket>) {
        (
            vec![Adr { number: "0001".into(), file: "0001-x.md".into(), title: "Read as the asker".into(), status: "accepted".into(), decided: None }],
            tickets("| [P1-03](P1-03-mcp-gateway.md) | MCP gateway | P1-02 | done |\n| [P5-02](P5-02-s.md) | Scheduler | P4-01 | dropped |"),
        )
    }

    #[test]
    fn refs_become_links_and_shapes_arrows() {
        let (a, t) = fixtures();
        let src = "model {\n  platform = area 'P' {\n    gateway = service 'G' {\n      // refs: 0001 P1-03\n    }\n  }\n}\n";
        let ex = expand(&[("m.c4".into(), src.into())], &a, &t);
        assert!(ex.unknown.is_empty(), "{:?}", ex.unknown);
        assert!(ex.files[0].1.contains("      link ./adr/0001-x.md 'ADR 0001 · Read as the asker'"));
        assert!(ex.files[0].1.contains("link ./tickets/P1-03-mcp-gateway.md 'P1-03 · MCP gateway (done)'"));
        assert_eq!(ex.shapes["platform.gateway"], BTreeSet::from(["0001".to_string()]));
        assert!(missing(&a, &t, &ex.adrs_used, &ex.tickets_used).is_empty());
    }

    #[test]
    fn citations_become_links_and_unknown_ids_are_reported() {
        let (a, t) = fixtures();
        let src = "notes '''see {{adr 0001}} and {{ticket P1-03}}, not {{adr 0099}}'''\n// refs: P9-99\n";
        let ex = expand(&[("w.c4".into(), src.into())], &a, &t);
        assert!(ex.files[0].1.contains("[ADR 0001](adr/0001-x.md)") && ex.files[0].1.contains("[P1-03](tickets/P1-03-mcp-gateway.md)"));
        assert_eq!(ex.unknown.len(), 2);
    }

    #[test]
    fn unused_adrs_and_done_tickets_are_missing_but_dropped_ones_are_not() {
        let (a, t) = fixtures();
        let m = missing(&a, &t, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(m.len(), 2);
        assert!(m.iter().any(|x| x.contains("P1-03")) && !m.iter().any(|x| x.contains("P5-02")));
    }
}
