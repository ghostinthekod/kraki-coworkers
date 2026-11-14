//! Test cases, test sets and comments for the eval suite (the eval viewer's Tests page and
//! `cargo xtask eval --set`).
//!
//!   evaluation/eval-harness/tests/<id>.yaml         hand-written cases, one per file
//!   evaluation/eval-harness/tests/custom/<id>.yaml  cases made in the viewer (copies or new)
//!   evaluation/eval-harness/sets/<name>.yaml        a named list of case ids; `default` is what
//!                                                   `cargo xtask eval` runs without --set
//!   evaluation/eval-harness/comments.json           comments on cases, optionally about one run
//!
//! The viewer may only write tests/custom/, sets/ and comments.json, never a hand-written case.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn harness() -> PathBuf {
    crate::root().join("evaluation").join("eval-harness")
}

fn tests_dir() -> PathBuf {
    harness().join("tests")
}

fn custom_dir() -> PathBuf {
    tests_dir().join("custom")
}

fn sets_dir() -> PathBuf {
    harness().join("sets")
}

fn comments_file() -> PathBuf {
    harness().join("comments.json")
}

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

fn yaml_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "yaml" || x == "yml")).collect())
        .unwrap_or_default();
    files.sort();
    files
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

/// A named list of case ids.
#[derive(Clone, Debug)]
pub struct TestSet {
    pub name: String,
    pub description: String,
    pub cases: Vec<String>,
}

fn valid_set_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !name.starts_with('-')
}

pub fn load_set(name: &str) -> Result<TestSet> {
    if !valid_set_name(name) {
        bail!("a set name is lowercase letters, digits and dashes, e.g. billing-checks");
    }
    let path = sets_dir().join(format!("{name}.yaml"));
    let text = std::fs::read_to_string(&path).with_context(|| format!("no test set `{name}` (evaluation/eval-harness/sets/{name}.yaml)"))?;
    let v: Value = serde_json::to_value(serde_yaml::from_str::<serde_yaml::Value>(&text)?)?;
    Ok(TestSet {
        name: name.to_string(),
        description: v["description"].as_str().unwrap_or_default().to_string(),
        cases: v["cases"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
    })
}

pub fn list_sets() -> Vec<TestSet> {
    yaml_files(&sets_dir()).iter().filter_map(|p| p.file_stem()?.to_str().map(str::to_string)).filter_map(|n| load_set(&n).ok()).collect()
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

// ---- writes from the viewer ---------------------------------------------------------------------

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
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

/// Saves a set. Body: { name, description, cases: [ids] }. Every id must exist.
pub fn save_set(body: &[u8]) -> Result<Value> {
    let req: Value = serde_json::from_slice(body).context("not JSON")?;
    let name = req["name"].as_str().unwrap_or_default().trim().to_string();
    if !valid_set_name(&name) {
        bail!("a set name is lowercase letters, digits and dashes, e.g. billing-checks");
    }
    let cases: Vec<String> = req["cases"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if cases.is_empty() {
        bail!("tick at least one case");
    }
    let known: Vec<String> = load_tests()?.into_iter().map(|t| t.id).collect();
    let missing: Vec<&String> = cases.iter().filter(|c| !known.contains(c)).collect();
    if !missing.is_empty() {
        bail!("unknown cases: {}", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
    }
    let description: String = req["description"].as_str().unwrap_or_default().chars().take(200).collect();
    let doc = json!({ "name": name, "description": description, "cases": cases });
    let text = format!("# Test set, saved in the eval viewer on {}. Run it: cargo xtask eval --set {name}\n{}", crate::utc_now(), serde_yaml::to_string(&doc)?);
    write_atomic(&sets_dir().join(format!("{name}.yaml")), text.as_bytes())?;
    Ok(json!({ "saved": name, "cases": cases.len(), "command": format!("cargo xtask eval --set {name}") }))
}

// ---- comments ----------------------------------------------------------------------------------

pub fn comments() -> Value {
    std::fs::read(comments_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}))
}

/// Body: { case, text, run? } adds a comment; { case, delete: index } removes one.
pub fn change_comment(body: &[u8]) -> Result<Value> {
    let req: Value = serde_json::from_slice(body).context("not JSON")?;
    let case = req["case"].as_str().filter(|c| id_of(&format!("{c} x")).is_some()).context("which case?")?.to_string();
    let mut all = comments();
    let list = all.as_object_mut().context("comments.json is not an object")?.entry(case.clone()).or_insert_with(|| json!([]));
    let arr = list.as_array_mut().context("comments for a case must be a list")?;
    if let Some(i) = req["delete"].as_u64() {
        if (i as usize) < arr.len() {
            arr.remove(i as usize);
        }
    } else {
        let text: String = req["text"].as_str().unwrap_or_default().trim().chars().take(4000).collect();
        if text.is_empty() {
            bail!("the comment is empty");
        }
        arr.push(json!({ "at": crate::utc_now(), "text": text, "run": req["run"].as_str() }));
    }
    if arr.is_empty() {
        all.as_object_mut().unwrap().remove(&case);
    }
    write_atomic(&comments_file(), &serde_json::to_vec_pretty(&all)?)?;
    Ok(all)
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

pub fn sets_json() -> Value {
    Value::Array(list_sets().into_iter().map(|s| json!({ "name": s.name, "description": s.description, "cases": s.cases })).collect())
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
