use super::{AuthContext, PermissionClass, MlaError, MLA_API_VERSION};
use crate::source::SourceStore;

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "name": "mla_capabilities",
            "description": "MLA API version and available operations.",
            "inputSchema": {"type": "object"}
        }),
        serde_json::json!({
            "name": "mla_status",
            "description": "Return MLA service status.",
            "inputSchema": {"type": "object"}
        }),
        serde_json::json!({
            "name": "mla_list_sources",
            "description": "List indexed source records.",
            "inputSchema": {"type": "object"}
        }),
        serde_json::json!({
            "name": "mla_find_sources",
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
            "name": "mla_inspect",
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
) -> Result<serde_json::Value, MlaError> {
    match name {
        "mla_capabilities" => {
            let tools: Vec<String> = super::tool_definitions()
                .into_iter()
                .filter_map(|t| t.get("name").and_then(|v| v.as_str()).map(String::from))
                .collect();
            Ok(serde_json::json!({
                "api_version": MLA_API_VERSION,
                "tools": tools
            }))
        }
        "mla_status" => {
            require(auth, PermissionClass::Read)?;
            let records = store.list_records()?;
            Ok(serde_json::json!({
                "api_version": MLA_API_VERSION,
                "source_count": records.len()
            }))
        }
        "mla_list_sources" => {
            require(auth, PermissionClass::Read)?;
            let mut records = store.list_records()?;
            records.retain(|r| auth.allows_scope(&r.source_sha256));
            records.sort_by(|a, b| a.source_sha256.cmp(&b.source_sha256));
            Ok(serde_json::json!({ "sources": records }))
        }
        "mla_find_sources" => {
            require(auth, PermissionClass::Read)?;
            let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| MlaError::invalid("query is required"))?;
            let mut records = store.list_records()?;
            records.retain(|r| {
                auth.allows_scope(&r.source_sha256) &&
                    (r.source_sha256.contains(query) ||
                        r.relative_path.as_deref().unwrap_or("").contains(query))
            });
            records.sort_by(|a, b| a.source_sha256.cmp(&b.source_sha256));
            Ok(serde_json::json!({ "sources": records }))
        }
        "mla_inspect" => {
            require(auth, PermissionClass::Read)?;
            let sha = args.get("source_sha256").and_then(|v| v.as_str()).ok_or_else(|| MlaError::invalid("source_sha256 is required"))?;
            if !auth.allows_scope(sha) {
                return Err(MlaError::forbidden("source outside allowed scope"));
            }
            let mut records = store.list_records()?;
            records.retain(|r| r.source_sha256 == sha);
            if records.is_empty() {
                return Err(MlaError::not_found("source not found"));
            }
            Ok(serde_json::to_value(&records[0])?)
        }
        _ => Err(MlaError::invalid(format!("unknown tool: {}", name))),
    }
}

fn require(auth: &AuthContext, cls: PermissionClass) -> Result<(), MlaError> {
    if auth.has_permission(cls) {
        Ok(())
    } else {
        Err(MlaError::forbidden("insufficient permission"))
    }
}
