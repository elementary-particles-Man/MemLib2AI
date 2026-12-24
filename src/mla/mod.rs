pub mod config;
pub mod discovery;
pub mod http;
pub mod retrieval;
pub mod register;
pub mod large_ingest;

pub const MLA_API_VERSION: &str = "mla-mcp-api-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PermissionClass { Read, Register, OwnerAdmin }

#[derive(Clone)]
pub struct AuthContext { pub subject: String, pub permissions: Vec<PermissionClass>, pub allowed_scopes: Vec<String> }

impl AuthContext {
    pub fn has_permission(&self, p: PermissionClass) -> bool { self.permissions.contains(&p) }
    pub fn can_read(&self) -> bool { self.has_permission(PermissionClass::Read) }
    pub fn can_register(&self) -> bool { self.has_permission(PermissionClass::Register) }
    pub fn allows_scope(&self, scope: &str) -> bool { self.allowed_scopes.iter().any(|s| s == "*" || s == scope) }
}

#[derive(Debug)]
pub struct MlaError { pub code: String, pub message: String }

impl MlaError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
    pub fn forbidden(msg: impl Into<String>) -> Self { Self::new("FORBIDDEN", msg) }
    pub fn not_found(msg: impl Into<String>) -> Self { Self::new("NOT_FOUND", msg) }
    pub fn invalid(msg: impl Into<String>) -> Self { Self::new("INVALID_INPUT", msg) }
    pub fn internal(msg: impl Into<String>) -> Self { Self::new("INTERNAL_ERROR", msg) }
}

impl From<crate::source::SourceError> for MlaError {
    fn from(e: crate::source::SourceError) -> Self {
        match e {
            crate::source::SourceError::InvalidLogicalPath(_)
            | crate::source::SourceError::UnsupportedSourceType(_)
            | crate::source::SourceError::InvalidByteRange { .. }
            | crate::source::SourceError::RangeOutOfBounds { .. } => Self::invalid(e.to_string()),
            crate::source::SourceError::SourceNotFound(_) => Self::not_found(e.to_string()),
            crate::source::SourceError::SourceForgotten(_) => Self::forbidden(e.to_string()),
            _ => Self::internal(e.to_string()),
        }
    }
}

pub(crate) fn record_allowed(auth: &AuthContext, rec: &crate::source::SourceRecord) -> bool {
    if let Some(ref scope) = rec.scope_id {
        auth.allows_scope(scope)
    } else {
        auth.allows_scope(&rec.source_sha256)
    }
}

/// CR2-01 / CR2-03: Fail-closed authorization and unambiguous logical record resolution.
/// - Catalog read errors are propagated (never turned into allow).
/// - If multiple authorized logical memories share the same SHA and neither `memory_id`
///   nor `scope_id` disambiguates them, returns `INVALID_INPUT` (never silently picks first).
pub(crate) fn resolve_authorized_record(
    store: &crate::source::SourceStore,
    auth: &AuthContext,
    sha: &str,
    memory_id: Option<&str>,
    scope_id: Option<&str>,
) -> Result<Option<crate::source::SourceRecord>, MlaError> {
    if !auth.can_read() {
        return Err(MlaError::forbidden("read permission required"));
    }
    let all_matching = store.find_records_by_sha(sha)?;
    if all_matching.is_empty() {
        if !auth.allows_scope(sha) {
            return Err(MlaError::forbidden("scope not permitted"));
        }
        return Ok(None);
    }
    let scoped: Vec<crate::source::SourceRecord> = all_matching
        .into_iter()
        .filter(|r| {
            let mid_ok = memory_id.is_none_or(|m| r.memory_id.as_deref() == Some(m));
            let scope_ok = scope_id.is_none_or(|s| r.scope_id.as_deref() == Some(s));
            mid_ok && scope_ok
        })
        .collect();
    if scoped.is_empty() {
        return Err(MlaError::not_found("source not found"));
    }
    let authorized: Vec<crate::source::SourceRecord> = scoped
        .into_iter()
        .filter(|r| record_allowed(auth, r))
        .collect();
    if authorized.is_empty() {
        return Err(MlaError::forbidden("scope not permitted"));
    }
    if authorized.len() > 1 {
        return Err(MlaError::invalid(
            "ambiguous sha matches multiple logical memories; specify memory_id or scope_id",
        ));
    }
    let rec = authorized.into_iter().next().expect("exactly one authorized record");
    // ADD-02: Uniformly block forgotten logical memories (scoped AND unscoped) across all MCP tools.
    if store.is_record_forgotten(&rec) {
        let label = rec.memory_id.as_deref().unwrap_or(&rec.source_sha256);
        return Err(MlaError::forbidden(format!("source is forgotten: {label}")));
    }
    Ok(Some(rec))
}

pub(crate) fn extract_sha_arg<'a>(args: &'a serde_json::Value) -> Result<&'a str, MlaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let compat = args
        .get("source_sha256")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    match (sha, compat) {
        (Some(a), Some(b)) if a != b => Err(MlaError::invalid(
            "conflicting sha and source_sha256",
        )),
        (Some(a), _) => Ok(a),
        (None, Some(b)) => Ok(b),
        (None, None) => Err(MlaError::invalid("sha is required")),
    }
}

impl From<crate::resolution::ResolutionError> for MlaError {
    fn from(e: crate::resolution::ResolutionError) -> Self { Self::internal(e.to_string()) }
}

impl From<serde_json::Error> for MlaError {
    fn from(e: serde_json::Error) -> Self { Self::invalid(e.to_string()) }
}

impl std::fmt::Display for MlaError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{}: {}", self.code, self.message) } }
impl std::error::Error for MlaError {}
impl serde::Serialize for MlaError { fn serialize<S>(&self, s: S) -> Result<S::Ok, S::Error> where S: serde::Serializer { #[derive(serde::Serialize)] struct E<'a>{ code: &'a str, message: &'a str } E{ code: &self.code, message: &self.message }.serialize(s) } }

pub fn tool_definitions() -> Vec<serde_json::Value> { let mut v = discovery::tool_definitions(); v.extend(retrieval::tool_definitions()); v.extend(register::tool_definitions()); v.extend(large_ingest::tool_definitions()); v }

pub fn dispatch_tool(store: &crate::source::SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    match name {
        "mla_capabilities" | "mla_status" | "mla_list_sources" | "mla_find_sources" | "mla_inspect" => discovery::dispatch(store, auth, name, args),
        "mla_search" | "mla_children" | "mla_read" | "mla_read_many" | "mla_verify" => retrieval::dispatch(store, auth, name, args),
        "mla_register" => register::dispatch(store, auth, name, args),
        "mla_register_begin" | "mla_register_chunk" | "mla_register_status" | "mla_register_commit" | "mla_register_abort" => large_ingest::dispatch(store, auth, name, args),
        _ => Err(MlaError{ code: "unknown_tool".into(), message: format!("tool {} not found", name) }),
    }
}
