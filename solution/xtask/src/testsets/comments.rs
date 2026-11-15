//! Comments on cases, optionally about one run (comments.json).

use super::{comments_file, id_of, write_atomic};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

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
