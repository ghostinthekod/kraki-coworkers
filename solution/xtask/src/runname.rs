//! Run names and run metadata for `cargo xtask eval`.
//!
//! The name is what you scan in the viewer, the file name and the Langfuse session/experiment:
//!
//!   <kind>-<model>-<scope>-x<trials>-<git>[-dirty][-<label>]-<date>T<HHMM>-<rand>
//!   eval-qwen3_14b-full-x5-g5e0b617-2026-11-14T1530-a1b2
//!   eval-qwen3_14b-P5-D2-x3-g5e0b617-dirty-2026-11-14T1612-9f3c
//!
//! Everything else (exact filter, versions, model digest, classifier settings, who ran it) goes
//! into the run file as `runMeta`, not into the name.

use regex::Regex;

/// Test cases in promptfooconfig.yaml: (id, full description), e.g. ("B1", "B1 who owns api-gateway").
pub fn cases(config_yaml: &str) -> Vec<(String, String)> {
    // A YAML scalar: 'single quoted' ('' is a quote), "double quoted", or plain to the line's end.
    let re = Regex::new(r#"(?m)^\s*-\s*description:\s*(?:'((?:[^'\n]|'')*)'|"([^"\n]*)"|([^\n#]+))"#).unwrap();
    re.captures_iter(config_yaml)
        .filter_map(|c| {
            let text = c.get(1).map(|m| m.as_str().replace("''", "'")).or_else(|| c.get(2).or(c.get(3)).map(|m| m.as_str().trim().to_string()))?;
            let id = text.split_whitespace().next()?.to_string();
            (id.chars().next()?.is_ascii_uppercase() && id.chars().any(|ch| ch.is_ascii_digit())).then_some((id, text))
        })
        .collect()
}

/// The ids whose description matches promptfoo's `--filter-pattern` (a regex on the description).
pub fn matching(cases: &[(String, String)], filter: Option<&str>) -> anyhow::Result<Vec<String>> {
    let Some(f) = filter.filter(|f| !f.is_empty()) else {
        return Ok(cases.iter().map(|c| c.0.clone()).collect());
    };
    let re = Regex::new(f).map_err(|e| anyhow::anyhow!("--filter is not a valid regex: {e}"))?;
    Ok(cases.iter().filter(|c| re.is_match(&c.1)).map(|c| c.0.clone()).collect())
}

fn group(id: &str) -> &str {
    id.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// `full`; the case ids when there are up to 4 (`P5-D2`); whole groups (`A`, `A-P`); else `9of25`.
pub fn scope(selected: &[String], all: &[String]) -> String {
    if selected.is_empty() {
        return "none".into();
    }
    if selected.len() == all.len() {
        return "full".into();
    }
    if selected.len() <= 4 {
        return selected.join("-");
    }
    let mut groups: Vec<&str> = selected.iter().map(|s| group(s)).collect();
    groups.dedup();
    let whole = groups.iter().all(|g| all.iter().filter(|a| group(a) == *g).all(|a| selected.contains(a)));
    if whole && groups.len() <= 4 {
        groups.join("-")
    } else {
        format!("{}of{}", selected.len(), all.len())
    }
}

/// Lowercase letters, digits and single dashes; at most 32 characters.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(32).collect::<String>().trim_end_matches('-').to_string()
}

pub struct NameParts<'a> {
    pub kind: &'a str,
    pub model: &'a str,
    pub scope: &'a str,
    pub trials: u32,
    pub commit: Option<&'a str>,
    pub dirty: bool,
    pub label: Option<&'a str>,
    /// `2026-11-14T1530` (UTC).
    pub when: &'a str,
    pub rand: &'a str,
}

pub fn name(p: &NameParts) -> String {
    let mut parts = vec![p.kind.to_string(), p.model.replace([':', '/'], "_"), p.scope.to_string(), format!("x{}", p.trials)];
    parts.push(p.commit.map(|c| format!("g{c}")).unwrap_or_else(|| "nogit".into()));
    if p.dirty {
        parts.push("dirty".into());
    }
    if let Some(l) = p.label.map(slug).filter(|l| !l.is_empty()) {
        parts.push(l);
    }
    parts.push(p.when.to_string());
    parts.push(p.rand.to_string());
    parts.join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_with_quotes_are_read_whole() {
        let y = "  - description: 'T1 \"why not?\" after a refusal'\n  - description: 'T3 another person''s post'\n  - description: \"R01 policy: x\"\n";
        let c = cases(y);
        assert_eq!(c[0], ("T1".into(), "T1 \"why not?\" after a refusal".into()));
        assert_eq!(c[1].1, "T3 another person's post");
        assert_eq!(c[2].0, "R01");
        assert_eq!(matching(&c, Some("^T[1-4] ")).unwrap(), vec!["T1", "T3"]);
    }

    const YAML: &str = "tests:\n  - description: 'A1 who approves new SaaS tools'\n  - description: 'A2 expense'\n  - description: 'B1 who owns api-gateway'\n  - description: 'D2 why is ticket volume up'\n  - description: 'P1 confidential'\n  - description: 'P5 injected instructions in a wiki page'\n";

    #[test]
    fn cases_and_filters_follow_promptfoo() {
        let c = cases(YAML);
        assert_eq!(c.len(), 6);
        assert_eq!(c[2], ("B1".into(), "B1 who owns api-gateway".into()));
        assert_eq!(matching(&c, Some("^(P5|D2) ")).unwrap(), vec!["D2", "P5"]);
        assert_eq!(matching(&c, None).unwrap().len(), 6);
        assert!(matching(&c, Some("(")).is_err());
    }

    #[test]
    fn scope_is_full_ids_groups_or_a_count() {
        let all: Vec<String> = ["A1", "A2", "B1", "B2", "B3", "P1", "P2", "P3", "P4", "P5"].iter().map(|s| s.to_string()).collect();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(scope(&all, &all), "full");
        assert_eq!(scope(&s(&["P5", "B2"]), &all), "P5-B2");
        assert_eq!(scope(&s(&["P1", "P2", "P3", "P4", "P5"]), &all), "P");
        assert_eq!(scope(&s(&["A1", "A2", "P1", "P2", "P3", "P4", "P5"]), &all), "A-P");
        assert_eq!(scope(&s(&["A1", "B1", "B2", "P1", "P2"]), &all), "5of10");
        assert_eq!(scope(&[], &all), "none");
    }

    #[test]
    fn names_carry_scope_trials_commit_and_label() {
        let mut p = NameParts { kind: "eval", model: "qwen3:14b", scope: "full", trials: 5, commit: Some("5e0b617"), dirty: false, label: None, when: "2026-11-14T1530", rand: "a1b2" };
        assert_eq!(name(&p), "eval-qwen3_14b-full-x5-g5e0b617-2026-11-14T1530-a1b2");
        p.dirty = true;
        p.label = Some("Classifier 0.995!");
        assert_eq!(name(&p), "eval-qwen3_14b-full-x5-g5e0b617-dirty-classifier-0-995-2026-11-14T1530-a1b2");
        assert_eq!(slug("  --Hello, World--  "), "hello-world");
    }
}
