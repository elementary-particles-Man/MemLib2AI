use super::{AuthContext, PermissionClass, PiaError, PIA_API_VERSION};
use crate::source::{SourceRecord, SourceStore};

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "name": "pia_capabilities",
            "description": "PIA API version and available operations.",
            "inputSchema": {"type": "object"}
        }),
        serde_json::json!({
            "name": "pia_status",
            "description": "Return PIA service status.",
            "inputSchema": {"type": "object"}
        }),
        serde_json::json!({
            "name": "pia_list_sources",
            "description": "List indexed source records.",
            "inputSchema": {"type": "object"}
        }),
        serde_json::json!({
            "name": "pia_find_sources",
            "description": "Find sources by relative path or sha256.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"}
                },
                "required": ["query"]
            }
        }),
        serde_json::json!({
            "name": "pia_inspect",
            "description": "Inspect a source record by sha256.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_sha256": {"type": "string"}
                },
                "required": ["source_sha256"]
            }
        }),
    ]
}

pub fn dispatch(
    store: &SourceStore,
    auth: &AuthContext,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, PiaError> {
    match name {
        "pia_capabilities" => Ok(serde_json::json!({
            "api_version": PIA_API_VERSION,
            "tools": ["pia_capabilities", "pia_status", "pia_list_sources", "pia_find_sources", "pia_inspect"]
        })),
        "pia_status" => {
            require(auth, PermissionClass::Read)?;
            let records = store.list_records()?;
            Ok(serde_json::json!({
                "api_version": PIA_API_VERSION,
                "source_count": records.len()
            }))
        }
        "pia_list_sources" => {
            require(auth, PermissionClass::Read)?;
            let mut records = store.list_records()?;
            records.sort_by(|a, b| a.source_sha256.cmp(&b.source_sha256));
            Ok(serde_json::to_value(records)?)
        }
        "pia_find_sources" => {
            require(auth, PermissionClass::Read)?;
            let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("query is required"))?;
            let mut records = store.list_records()?;
            records.retain(|r| {
                r.source_sha256.contains(query) ||
                    r.relative_path.as_deref().unwrap_or("").contains(query)
            });
            records.sort_by(|a, b| a.source_sha256.cmp(&b.source_sha256));
            Ok(serde_json::to_value(records)?)
        }
        "pia_inspect" => {
            require(auth, PermissionClass::Read)?;
            let sha = args.get("source_sha256").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("source_sha256 is required"))?;
            let mut records = store.list_records()?;
            records.retain(|r| r.source_sha256 == sha);
            if records.is_empty() {
                return Err(PiaError::not_found("source not found"));
            }
            Ok(serde_json::to_value(&records[0])?)
        }
        _ => Err(PiaError::invalid(format!("unknown tool: {}", name))),
    }
}

fn require(auth: &AuthContext, cls: PermissionClass) -> Result<(), PiaError> {
    if auth.has_permission(cls) {
        Ok(())
    } else {
        Err(PiaError::forbidden("insufficient permission"))
    }
}
