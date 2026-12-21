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
                    "sha": {"type": "string", "description": "Canonical source SHA-256."},
                    "source_sha256": {"type": "string", "description": "Deprecated compatibility alias for sha."}
                }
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
            records.retain(|r| super::record_allowed(auth, r));
            records.sort_by(|a, b| a.source_sha256.cmp(&b.source_sha256));
            Ok(serde_json::json!({ "sources": records }))
        }
        "mla_find_sources" => {
            require(auth, PermissionClass::Read)?;
            let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| MlaError::invalid("query is required"))?;
            let mut records = store.list_records()?;
            let aliases = store.list_aliases()?;
            let alias_shas: std::collections::HashSet<&str> = aliases
                .iter()
                .filter(|a| a.relative_path.contains(query))
                .map(|a| a.source_sha256.as_str())
                .collect();
            records.retain(|r| {
                super::record_allowed(auth, r)
                    && (r.source_sha256.contains(query)
                        || r.relative_path.as_deref().unwrap_or("").contains(query)
                        || alias_shas.contains(r.source_sha256.as_str()))
            });
            records.sort_by(|a, b| a.source_sha256.cmp(&b.source_sha256));
            Ok(serde_json::json!({ "sources": records }))
        }
        "mla_inspect" => {
            require(auth, PermissionClass::Read)?;
            let sha = super::extract_sha_arg(&args)?;
            let mut records = store.list_records()?;
            records.retain(|r| r.source_sha256 == sha);
            if records.is_empty() {
                if !auth.allows_scope(sha) {
                    return Err(MlaError::forbidden("source outside allowed scope"));
                }
                return Err(MlaError::not_found("source not found"));
            }
            if !super::record_allowed(auth, &records[0]) {
                return Err(MlaError::forbidden("source outside allowed scope"));
            }
            let mut val = serde_json::to_value(&records[0])?;
            let aliases: Vec<String> = store
                .list_aliases()?
                .into_iter()
                .filter(|a| a.source_sha256 == sha)
                .map(|a| a.relative_path)
                .collect();
            if let Some(obj) = val.as_object_mut() {
                obj.insert("logical_path_kind".into(), serde_json::to_value(crate::source::classify_logical_path(records[0].relative_path.as_deref()))?);
                obj.insert("aliases".into(), serde_json::json!(aliases));
            }
            Ok(val)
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
