pub mod config;
pub mod discovery;
pub mod http;
pub mod retrieval;
pub mod register;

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

pub(crate) fn check_source_access(
    store: &crate::source::SourceStore,
    auth: &AuthContext,
    sha: &str,
) -> Result<(), MlaError> {
    if !auth.can_read() {
        return Err(MlaError::forbidden("read permission required"));
    }
    if let Ok(Some(rec)) = store.find_record(sha) {
        if !record_allowed(auth, &rec) {
            return Err(MlaError::forbidden("scope not permitted"));
        }
        return Ok(());
    }
    if !auth.allows_scope(sha) {
        return Err(MlaError::forbidden("scope not permitted"));
    }
    Ok(())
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

pub fn tool_definitions() -> Vec<serde_json::Value> { let mut v = discovery::tool_definitions(); v.extend(retrieval::tool_definitions()); v.extend(register::tool_definitions()); v }

pub fn dispatch_tool(store: &crate::source::SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    match name {
        "mla_capabilities" | "mla_status" | "mla_list_sources" | "mla_find_sources" | "mla_inspect" => discovery::dispatch(store, auth, name, args),
        "mla_search" | "mla_children" | "mla_read" | "mla_read_many" | "mla_verify" => retrieval::dispatch(store, auth, name, args),
        "mla_register" => register::dispatch(store, auth, name, args),
        _ => Err(MlaError{ code: "unknown_tool".into(), message: format!("tool {} not found", name) }),
    }
}
