//! MemLib2AI deterministic Rust reference core.
//!
//! The crate deliberately keeps the original byte source authoritative.  Parsing,
//! resolution views and compressed representations are derived generations and
//! never replace the source.

pub mod bits;
pub mod chunk_pool;
pub mod lang_tmpfs;
pub mod compression;
pub mod experiments;
pub mod media;
pub mod media_integration;
pub mod parser;
pub mod mla;
pub mod resolution;
pub mod search;
pub mod semantic_tagger;
pub mod source;
pub mod thp_dict_pack;

pub use bits::{BitBuffer, BitOrder, BitRange};
pub use compression::{CompressionConfig, CompressionError, CompressionStore};
pub use parser::{parse_source, MessageAnchor, ParsedSource, ParserError};
pub use resolution::{MemoryStore, ReadRequest, ReadResponse, Resolution, Status};
pub use source::{ByteRange, ForgetResult, SourceDocument, SourceIdentity, SourceStore};
pub use thp_dict_pack::{ThpDictPack, ThpDictPackError, ThpDictPackHeader, ThpDictPackRawInput};

pub const IMPLEMENTATION_VERSION: &str = "mla-memory-library-v1";
