//! The lean4export `meta` header and version policy.

use crate::error::IndexError;
use crate::json::{self, Json};

/// Export format major version understood by this crate.
pub const SUPPORTED_FORMAT_MAJOR: u64 = 3;
/// Export format minor version whose schema is implemented here.
pub const SUPPORTED_FORMAT_MINOR: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub exporter_name: String,
    pub exporter_version: String,
    pub format_version: String,
    pub format_major: u64,
    pub format_minor: u64,
    pub format_patch: u64,
    pub lean_version: String,
    pub lean_githash: String,
    /// True when the format is the exact schema implemented here (3.1.x).
    pub schema_exact: bool,
}

impl Meta {
    pub fn parse(line: &str) -> Result<Meta, IndexError> {
        let line_trimmed = line.trim();
        let value = json::parse(line_trimmed.as_bytes())
            .map_err(|e| IndexError::MalformedMeta(format!("invalid JSON: {e}")))?;
        let meta = value
            .get("meta")
            .ok_or_else(|| IndexError::MalformedMeta("missing \"meta\" object".to_string()))?;
        let exporter = meta
            .get("exporter")
            .ok_or_else(|| IndexError::MalformedMeta("missing meta.exporter".to_string()))?;
        let exporter_name = str_field(exporter, "exporter.name")?;
        let exporter_version = str_field(exporter, "exporter.version")?;
        let format = meta
            .get("format")
            .ok_or_else(|| IndexError::MalformedMeta("missing meta.format".to_string()))?;
        let format_version = str_field(format, "format.version")?;
        let (major, minor, patch) = parse_version(&format_version)?;
        if major != SUPPORTED_FORMAT_MAJOR {
            return Err(IndexError::UnsupportedFormatMajor {
                found: format_version,
                major,
            });
        }
        let lean = meta
            .get("lean")
            .ok_or_else(|| IndexError::MalformedMeta("missing meta.lean".to_string()))?;
        let lean_version = str_field(lean, "lean.version")?;
        let lean_githash = str_field(lean, "lean.githash")?;
        Ok(Meta {
            exporter_name,
            exporter_version,
            format_version,
            format_major: major,
            format_minor: minor,
            format_patch: patch,
            lean_version,
            lean_githash,
            schema_exact: major == SUPPORTED_FORMAT_MAJOR && minor == SUPPORTED_FORMAT_MINOR,
        })
    }

    pub fn is_lean4export(&self) -> bool {
        self.exporter_name == "lean4export"
    }
}

fn str_field(obj: &Json<'_>, what: &str) -> Result<String, IndexError> {
    match obj {
        Json::Obj(_) => {}
        _ => {
            return Err(IndexError::MalformedMeta(format!(
                "{what} is not an object"
            )))
        }
    }
    // The field name is the last dotted component.
    let key = what.rsplit('.').next().unwrap_or(what);
    obj.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| IndexError::MalformedMeta(format!("{what} must be a string")))
}

pub fn parse_version(v: &str) -> Result<(u64, u64, u64), IndexError> {
    let mut parts = v.split('.');
    let parse = |s: Option<&str>, part: &str| -> Result<u64, IndexError> {
        let s = s.ok_or_else(|| {
            IndexError::MalformedMeta(format!("format version {v:?} lacks {part}"))
        })?;
        s.parse::<u64>().map_err(|_| {
            IndexError::MalformedMeta(format!("format version {v:?} has non-numeric {part}"))
        })
    };
    let major = parse(parts.next(), "major")?;
    let minor = parse(parts.next(), "minor")?;
    let patch = parts
        .next()
        .map(|p| {
            p.parse::<u64>().map_err(|_| {
                IndexError::MalformedMeta(format!("format version {v:?} has non-numeric patch"))
            })
        })
        .transpose()?
        .unwrap_or(0);
    if parts.next().is_some() {
        return Err(IndexError::MalformedMeta(format!(
            "format version {v:?} has extra components"
        )));
    }
    Ok((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    const META_LINE: &str = r#"{"meta":{"exporter":{"name":"lean4export","version":"3.1.0"},"format":{"version":"3.1.0"},"lean":{"githash":"5045d0056413266e57c625dcd7c365b10e377c52","version":"4.34.1"}}}"#;

    #[test]
    fn parses_golden_header() {
        let m = Meta::parse(META_LINE).unwrap();
        assert_eq!(m.exporter_name, "lean4export");
        assert_eq!(m.exporter_version, "3.1.0");
        assert_eq!(m.format_version, "3.1.0");
        assert_eq!((m.format_major, m.format_minor, m.format_patch), (3, 1, 0));
        assert_eq!(m.lean_version, "4.34.1");
        assert_eq!(m.lean_githash, "5045d0056413266e57c625dcd7c365b10e377c52");
        assert!(m.schema_exact);
    }

    #[test]
    fn fails_loud_on_unknown_major() {
        let line = META_LINE.replace(
            "\"version\":\"3.1.0\"},\"lean\"",
            "\"version\":\"4.0.0\"},\"lean\"",
        );
        let err = Meta::parse(&line).unwrap_err();
        match err {
            IndexError::UnsupportedFormatMajor { found, major } => {
                assert_eq!(major, 4);
                assert_eq!(found, "4.0.0");
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn accepts_minor_without_exact_flag() {
        let line = META_LINE.replace(
            "\"version\":\"3.1.0\"},\"lean\"",
            "\"version\":\"3.2.0\"},\"lean\"",
        );
        let m = Meta::parse(&line).unwrap();
        assert_eq!((m.format_major, m.format_minor), (3, 2));
        assert!(!m.schema_exact);
    }

    #[test]
    fn rejects_missing_fields() {
        let err = Meta::parse("{\"meta\":{\"format\":{\"version\":\"3.1.0\"}}}").unwrap_err();
        assert!(matches!(err, IndexError::MalformedMeta(_)));
    }
}
