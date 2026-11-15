//! Test sets: named lists of case ids; `default` is what `cargo xtask eval` runs.

use super::{load_tests, sets_dir, write_atomic, yaml_files};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// A named list of case ids.
#[derive(Clone, Debug)]
pub struct TestSet {
    pub name: String,
    pub description: String,
    pub cases: Vec<String>,
}

pub(super) fn valid_set_name(name: &str) -> bool {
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

pub fn sets_json() -> Value {
    Value::Array(list_sets().into_iter().map(|s| json!({ "name": s.name, "description": s.description, "cases": s.cases })).collect())
}
