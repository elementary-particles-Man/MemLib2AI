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
                    "source_sha256": {"type": "string", "description": "Deprecated compatibility alias for sha."},
                    "memory_id": {"type": "string", "description": "Optional logical memory ID to disambiguate records sharing a SHA-256."},
                    "scope_id": {"type": "string", "description": "Optional authorization scope ID to disambiguate records sharing a SHA-256."}
                },
                "anyOf": [
                    {"required": ["sha"]},
                    {"required": ["source_sha256"]}
                ]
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
                "tools": tools,
                "ethics_bootstrap": {
                    "canon_id": "ethics.existence-symbiosis.rev2",
                    "canon_version": "2.0.0",
                    "sha256": "46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673",
                    "size_bytes": 3892,
                    "source_generation": "original:46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673:31136",
                    "load_priority": 1,
                    "adoption_policy": {
                        "required_for_connection": false,
                        "required_for_usage": false,
                        "default_state": "UNDECLARED"
                    }
                }
            }))
        }
        "mla_status" => {
            require(auth, PermissionClass::Read)?;
            let mut records = store.list_records()?;
            records.retain(|r| {
                super::record_allowed(auth, r) && !store.is_record_forgotten(r)
            });
            Ok(serde_json::json!({
                "api_version": MLA_API_VERSION,
                "source_count": records.len()
            }))
        }
        "mla_list_sources" => {
            require(auth, PermissionClass::Read)?;
            let mut records = store.list_records()?;
            records.retain(|r| {
                super::record_allowed(auth, r) && !store.is_record_forgotten(r)
            });
            records.sort_by(|a, b| {
                a.source_sha256
                    .cmp(&b.source_sha256)
                    .then_with(|| a.memory_id.cmp(&b.memory_id))
            });
            Ok(serde_json::json!({ "sources": records }))
        }
        "mla_find_sources" => {
            require(auth, PermissionClass::Read)?;
            let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| MlaError::invalid("query is required"))?;
            let mut records = store.list_records()?;
            let aliases = store.list_aliases()?;
            let alias_shas: std::collections::HashSet<&str> = aliases
                .iter()
                .filter(|a| {
                    let alias_not_forgotten = match (&a.scope_id, &a.memory_id) {
                        (Some(s), Some(m)) => !store.is_memory_forgotten(s, m),
                        (None, Some(m)) => !store.is_unscoped_memory_forgotten(m),
                        _ => true,
                    };
                    alias_not_forgotten
                        && a.relative_path.contains(query)
                        && a.scope_id.as_deref().is_none_or(|s| auth.allows_scope(s))
                })
                .map(|a| a.source_sha256.as_str())
                .collect();
            records.retain(|r| {
                super::record_allowed(auth, r)
                    && !store.is_record_forgotten(r)
                    && (r.source_sha256.contains(query)
                        || r.relative_path.as_deref().unwrap_or("").contains(query)
                        || r.memory_id.as_deref().unwrap_or("").contains(query)
                        || alias_shas.contains(r.source_sha256.as_str()))
            });
            records.sort_by(|a, b| {
                a.source_sha256
                    .cmp(&b.source_sha256)
                    .then_with(|| a.memory_id.cmp(&b.memory_id))
            });
            Ok(serde_json::json!({ "sources": records }))
        }
        "mla_inspect" => {
            require(auth, PermissionClass::Read)?;
            let sha = super::extract_sha_arg(&args)?;
            let memory_id = args.get("memory_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
            let scope_id = args.get("scope_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
            let Some(rec) = super::resolve_authorized_record(store, auth, sha, memory_id, scope_id)? else {
                return Err(MlaError::not_found("source not found"));
            };
            let mut val = serde_json::to_value(&rec)?;
            let aliases: Vec<String> = store
                .list_aliases()?
                .into_iter()
                .filter(|a| {
                    let alias_not_forgotten = match (&a.scope_id, &a.memory_id) {
                        (Some(s), Some(m)) => !store.is_memory_forgotten(s, m),
                        (None, Some(m)) => !store.is_unscoped_memory_forgotten(m),
                        _ => true,
                    };
                    alias_not_forgotten
                        && a.source_sha256 == sha
                        && a.scope_id.as_deref().is_none_or(|s| auth.allows_scope(s))
                        && (rec.memory_id.is_none() || a.memory_id.is_none() || a.memory_id == rec.memory_id)
                })
                .map(|a| a.relative_path)
                .collect();
            if let Some(obj) = val.as_object_mut() {
                obj.insert("logical_path_kind".into(), serde_json::to_value(crate::source::classify_logical_path(rec.relative_path.as_deref()))?);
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
