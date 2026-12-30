use std::fmt;
use std::io;

/// Errors returned by parsing, indexing, index I/O and capacity modelling.
#[derive(Debug)]
pub enum IndexError {
    Io(io::Error),
    /// Stream was empty or did not begin with a `meta` record.
    MissingMeta,
    /// The `meta` record was present but did not match the 3.x schema.
    MalformedMeta(String),
    /// Unknown format major version: fail loud (version gate).
    UnsupportedFormatMajor {
        found: String,
        major: u64,
    },
    /// A complete line could not be parsed as JSON.
    MalformedJson {
        line: u64,
        message: String,
    },
    /// A complete line parsed as JSON but had no recognised record tag.
    UnknownRecord {
        line: u64,
        keys: String,
    },
    /// An expression record had an unknown tag or malformed shape.
    MalformedExpr {
        line: u64,
        message: String,
    },
    /// An expected field was absent or had the wrong type.
    MissingField {
        line: u64,
        record: &'static str,
        field: &'static str,
    },
    /// A name id could not be resolved through the name chain table.
    UnresolvedName {
        id: u64,
    },
    /// The index file is corrupt or was written by an incompatible version.
    BadIndex(String),
    /// Index-section size exceeded a format limit (u32 offset space).
    IndexTooLarge(String),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::Io(e) => write!(f, "I/O error: {e}"),
            IndexError::MissingMeta => write!(f, "missing meta header (first line must be {{\"meta\":...}})"),
            IndexError::MalformedMeta(m) => write!(f, "malformed meta header: {m}"),
            IndexError::UnsupportedFormatMajor { found, major } => write!(
                f,
                "unsupported export format major version {major} in \"{found}\" (this crate supports major 3, schema 3.1.0)"
            ),
            IndexError::MalformedJson { line, message } => {
                write!(f, "malformed JSON at line {line}: {message}")
            }
            IndexError::UnknownRecord { line, keys } => {
                write!(f, "unrecognised record at line {line} (top-level keys: {keys})")
            }
            IndexError::MalformedExpr { line, message } => {
                write!(f, "malformed expression record at line {line}: {message}")
            }
            IndexError::MissingField { line, record, field } => {
                write!(f, "line {line}: {record} record is missing field \"{field}\"")
            }
            IndexError::UnresolvedName { id } => write!(f, "unresolved name id {id}"),
            IndexError::BadIndex(m) => write!(f, "bad index: {m}"),
            IndexError::IndexTooLarge(m) => write!(f, "index format limit exceeded: {m}"),
        }
    }
}

impl std::error::Error for IndexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            IndexError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for IndexError {
    fn from(e: io::Error) -> Self {
        IndexError::Io(e)
    }
}
