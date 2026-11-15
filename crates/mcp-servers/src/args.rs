//! Tool definitions and their arguments.

use coworker_core::mcp::{ToolDef, ToolResult};
use serde_json::{Value, json};

/// A tool definition with a JSON-schema object of string/integer properties.
pub fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> ToolDef {
    ToolDef {
        name: name.into(),
        description: description.into(),
        input_schema: json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false }),
    }
}

/// A required string argument, or an invalid-call result.
pub fn arg_str(args: &Value, key: &str) -> Result<String, ToolResult> {
    match args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => Ok(v.to_string()),
        None => Err(ToolResult::invalid(format!("`{key}` is required and must be a non-empty string"))),
    }
}

pub fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// A numeric id, given as a number or as a string ("#612" works too).
pub fn id_arg(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim_start_matches('#').parse().ok())))
}
