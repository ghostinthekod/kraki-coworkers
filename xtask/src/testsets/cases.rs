//! Test cases: one YAML file each; hand-written ones are read-only, the viewer writes tests/custom/.

use super::{custom_dir, harness, tests_dir, write_atomic, yaml_files};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// One test case as the viewer sees it.
#[derive(Clone, Debug)]
pub struct TestCase {
    pub id: String,
    pub description: String,
    /// Path relative to the eval harness, e.g. `tests/custom/B3a.yaml`.
    pub file: String,
    pub custom: bool,
    /// The case as promptfoo reads it (YAML turned into JSON).
    pub test: Value,
}

/// `B3 who owns billing` -> `B3`. An id starts with a capital letter and has a digit.
pub fn id_of(description: &str) -> Option<String> {
    let id = description.split_whitespace().next()?;
    let ok = id.len() <= 16
        && id.chars().next()?.is_ascii_uppercase()
        && id.chars().any(|c| c.is_ascii_digit())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| id.to_string())
}

/// Every case, hand-written first, then the viewer's.
pub fn load_tests() -> Result<Vec<TestCase>> {
    let mut out = Vec::new();
    for (dir, custom) in [(tests_dir(), false), (custom_dir(), true)] {
        for path in yaml_files(&dir) {
            let text = std::fs::read_to_string(&path)?;
            let parsed: serde_yaml::Value = serde_yaml::from_str(&text).with_context(|| format!("{} is not valid YAML", path.display()))?;
            let items = match serde_json::to_value(parsed)? {
                Value::Array(a) => a,
                other => vec![other],
            };
            let rel = path.strip_prefix(harness()).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            for test in items {
                let description = test["description"].as_str().unwrap_or_default().to_string();
                let Some(id) = id_of(&description) else { bail!("{rel}: a case's description must start with its id, e.g. 'B3 who owns billing'") };
                out.push(TestCase { id, description, file: rel.clone(), custom, test });
            }
        }
    }
    Ok(out)
}

/// A short hash of the cases' files, so runs on the same set with edited cases can be told apart.
pub fn fingerprint(tests: &[TestCase], ids: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut files: Vec<&TestCase> = tests.iter().filter(|t| ids.contains(&t.id)).collect();
    files.sort_by(|a, b| a.id.cmp(&b.id));
    for t in files {
        h.update(t.id.as_bytes());
        h.update(serde_json::to_vec(&t.test).unwrap_or_default());
    }
    h.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// promptfoo's `--filter-pattern` (a regex on the description) for exactly these ids.
pub fn filter_for(ids: &[String]) -> String {
    format!("^(?:{})(?:\\s|$)", ids.iter().map(|i| regex::escape(i)).collect::<Vec<_>>().join("|"))
}

/// Saves a case from the viewer into tests/custom/. Body: { test, replace?, from? }.
/// Never overwrites a hand-written case; replaces a custom one only with `replace: true`.
pub fn save_test(body: &[u8]) -> Result<Value> {
    let req: Value = serde_json::from_slice(body).context("not JSON")?;
    let test = req["test"].clone();
    let problems = check_test(&test);
    if !problems.is_empty() {
        bail!("{}", problems.join("; "));
    }
    let description = test["description"].as_str().unwrap_or_default();
    let id = id_of(description).context("the description must start with an id")?;
    let all = load_tests()?;
    if let Some(existing) = all.iter().find(|t| t.id == id) {
        if !existing.custom {
            bail!("{id} is a hand-written case; give your copy its own id, e.g. {id}a");
        }
        if req["replace"].as_bool() != Some(true) {
            bail!("{id} already exists; pick another id");
        }
    }
    let from = req["from"].as_str().map(|f| format!(" (copy of {f})")).unwrap_or_default();
    let yaml = serde_yaml::to_string(&vec![test.clone()])?;
    let text = format!("# Made in the eval viewer on {}{from}.\n{yaml}", crate::utc_now());
    write_atomic(&custom_dir().join(format!("{id}.yaml")), text.as_bytes())?;
    Ok(json!({ "saved": id, "file": format!("tests/custom/{id}.yaml") }))
}

/// What a case needs before it is saved (the checks the form can't enforce).
pub fn check_test(test: &Value) -> Vec<String> {
    let mut why = Vec::new();
    let description = test["description"].as_str().unwrap_or_default();
    if id_of(description).is_none() {
        why.push("the description must start with an id: a capital letter, then letters or digits with at least one digit (e.g. B3a)".to_string());
    }
    if description.split_whitespace().count() < 2 {
        why.push("add a few words after the id".to_string());
    }
    let vars = &test["vars"];
    for k in ["task", "coworker"] {
        if vars[k].as_str().is_none_or(|s| s.trim().is_empty()) {
            why.push(format!("vars.{k} is required"));
        }
    }
    match test["assert"].as_array() {
        Some(a) if !a.is_empty() => {
            if a.iter().any(|x| x["type"].as_str().is_none_or(|t| t.is_empty())) {
                why.push("every check needs a type".to_string());
            }
        }
        _ => why.push("add at least one check (assert)".to_string()),
    }
    why
}

/// Deletes a case made in the viewer. Hand-written cases can't be deleted here.
pub fn delete_test(body: &[u8]) -> Result<Value> {
    let req: Value = serde_json::from_slice(body).context("not JSON")?;
    let id = req["id"].as_str().context("id missing")?;
    let t = load_tests()?.into_iter().find(|t| t.id == id).with_context(|| format!("no case {id}"))?;
    if !t.custom {
        bail!("{id} is hand-written; edit its file in evaluation/eval-harness/tests/ instead");
    }
    std::fs::remove_file(harness().join(&t.file))?;
    Ok(json!({ "deleted": id }))
}

/// GET /api/tests: every case with its file and whether the viewer made it.
pub fn tests_json() -> Result<Value> {
    Ok(Value::Array(
        load_tests()?
            .into_iter()
            .map(|t| json!({ "id": t.id, "description": t.description, "file": t.file, "custom": t.custom, "test": t.test }))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_filters() {
        assert_eq!(id_of("B3a who owns billing").as_deref(), Some("B3a"));
        assert_eq!(id_of("T4 a second person").as_deref(), Some("T4"));
        assert_eq!(id_of("who owns billing"), None);
        assert_eq!(id_of("B who owns"), None);
        let f = regex::Regex::new(&filter_for(&["B3".into(), "B3a".into()])).unwrap();
        assert!(f.is_match("B3 who owns billing") && f.is_match("B3a who owns billing, in a DM"));
        assert!(!f.is_match("B30 something") && !f.is_match("AB3 x"));
    }

    #[test]
    fn a_case_needs_an_id_a_question_a_coworker_and_a_check() {
        let ok = json!({ "description": "B3a who owns billing, in a DM", "vars": { "task": "Who owns billing?", "coworker": "eng-api-gateway" }, "assert": [{ "type": "icontains", "value": "team-eng-billing" }] });
        assert!(check_test(&ok).is_empty());
        let bad = json!({ "description": "who owns billing", "vars": { "task": "" }, "assert": [] });
        assert_eq!(check_test(&bad).len(), 4);
    }
}
