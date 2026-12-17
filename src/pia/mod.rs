pub mod config;
pub mod discovery;
pub mod http;
pub mod retrieval;
pub mod register;

pub const PIA_API_VERSION: &str = "cosm-pia-mcp-api-v1";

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
pub struct PiaError { pub code: String, pub message: String }

impl PiaError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
    pub fn forbidden(msg: impl Into<String>) -> Self { Self::new("FORBIDDEN", msg) }
    pub fn not_found(msg: impl Into<String>) -> Self { Self::new("NOT_FOUND", msg) }
    pub fn invalid(msg: impl Into<String>) -> Self { Self::new("INVALID_INPUT", msg) }
    pub fn internal(msg: impl Into<String>) -> Self { Self::new("INTERNAL_ERROR", msg) }
}

impl From<crate::source::SourceError> for PiaError {
    fn from(e: crate::source::SourceError) -> Self { Self::internal(e.to_string()) }
}

impl From<crate::resolution::ResolutionError> for PiaError {
    fn from(e: crate::resolution::ResolutionError) -> Self { Self::internal(e.to_string()) }
}

impl From<serde_json::Error> for PiaError {
    fn from(e: serde_json::Error) -> Self { Self::invalid(e.to_string()) }
}

impl std::fmt::Display for PiaError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{}: {}", self.code, self.message) } }
impl std::error::Error for PiaError {}
impl serde::Serialize for PiaError { fn serialize<S>(&self, s: S) -> Result<S::Ok, S::Error> where S: serde::Serializer { #[derive(serde::Serialize)] struct E<'a>{ code: &'a str, message: &'a str } E{ code: &self.code, message: &self.message }.serialize(s) } }

pub fn tool_definitions() -> Vec<serde_json::Value> { let mut v = discovery::tool_definitions(); v.extend(retrieval::tool_definitions()); v.extend(register::tool_definitions()); v }

pub fn dispatch_tool(store: &crate::source::SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    match name {
        "pia_capabilities" | "pia_status" | "pia_list_sources" | "pia_find_sources" | "pia_inspect" => discovery::dispatch(store, auth, name, args),
        "pia_search" | "pia_children" | "pia_read" | "pia_read_many" | "pia_verify" | "pig_children" | "pig_read" => retrieval::dispatch(store, auth, name, args),
        "pia_register" => register::dispatch(store, auth, name, args),
        _ => Err(PiaError{ code: "unknown_tool".into(), message: format!("tool {} not found", name) }),
    }
}
