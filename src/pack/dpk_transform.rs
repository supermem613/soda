use std::fmt;
use std::fs;
use std::io::BufReader;
use std::path::Path;

use serde_json::{Map, Value};

use crate::dpk::{DpkAction, DpkFileType, DpkPayloads, DpkRecord};

#[derive(Debug)]
pub enum DpkOpsError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for DpkOpsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

pub(crate) fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

#[derive(Debug)]
pub enum DpkTransformError {
    Read(String),
    Invalid(String),
}

impl fmt::Display for DpkTransformError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(message) | Self::Invalid(message) => formatter.write_str(message),
        }
    }
}

#[derive(Debug)]
pub struct DiffBundle {
    pub records: Vec<DpkRecord>,
    pub description: Option<String>,
}

pub fn read_diff_bundle(path: &Path) -> Result<DiffBundle, DpkTransformError> {
    let file = fs::File::open(path).map_err(|error| {
        DpkTransformError::Read(format!(
            "cannot open diff bundle {}: {error}",
            path.display()
        ))
    })?;
    let value: Value = serde_json::from_reader(BufReader::new(file)).map_err(|error| {
        let message = if error.is_io() {
            format!("cannot open diff bundle {}: {error}", path.display())
        } else {
            format!("cannot parse diff bundle {}: {error}", path.display())
        };
        if error.is_io() {
            DpkTransformError::Read(message)
        } else {
            DpkTransformError::Invalid(message)
        }
    })?;
    transform_diff_bundle(&value)
}

fn transform_diff_bundle(bundle: &Value) -> Result<DiffBundle, DpkTransformError> {
    let raw_records = extract_bundle_records(bundle);
    let mut records = Vec::new();

    for (record_index, raw_record) in raw_records.iter().enumerate() {
        let fields = to_field_map(raw_record);
        if fields.get("kind").and_then(Value::as_str) == Some("meta") {
            continue;
        }

        let Some(action) = normalize_action(fields.get("action")) else {
            continue;
        };
        let file_type = normalize_type(fields.get("type").or_else(|| fields.get("format")));
        let depot_path = normalize_depot_spec(
            fields
                .get("depotSpec")
                .or_else(|| fields.get("path"))
                .and_then(Value::as_str),
        );
        if depot_path.is_empty() {
            return Err(DpkTransformError::Invalid(format!(
                "diff record {record_index} is missing depotSpec or path"
            )));
        }
        let mapped_path = normalize_depot_spec(
            fields
                .get("mappedSpec")
                .or_else(|| fields.get("depotSpec"))
                .or_else(|| fields.get("path"))
                .and_then(Value::as_str),
        );
        if mapped_path.is_empty() {
            return Err(DpkTransformError::Invalid(format!(
                "diff record {record_index} is missing mappedSpec or path"
            )));
        }

        let base_rev = normalize_base_rev(fields.get("baseRev"), &action, record_index)?;
        let orig = read_facet_data(&fields, "orig", record_index)?;
        let changed = read_facet_data(&fields, "changed", record_index)?;
        let needs_orig = matches!(action, DpkAction::Edit)
            || matches!(action, DpkAction::Delete) && matches!(file_type, DpkFileType::Text);
        let needs_changed = !matches!(action, DpkAction::Delete);
        if needs_orig && orig.is_none() {
            return Err(DpkTransformError::Invalid(format!(
                "diff record {record_index} ({depot_path}) is missing required orig facet"
            )));
        }
        if needs_changed && changed.is_none() {
            return Err(DpkTransformError::Invalid(format!(
                "diff record {record_index} ({depot_path}) is missing required changed facet"
            )));
        }

        records.push(DpkRecord::new(
            0,
            action,
            file_type,
            depot_path.clone(),
            base_rev,
            mapped_path,
            DpkPayloads::new(orig, changed, None),
        ));
    }

    Ok(DiffBundle {
        records,
        description: describe_bundle(bundle),
    })
}

fn extract_bundle_records(bundle: &Value) -> Vec<Value> {
    if let Value::Array(records) = bundle {
        return records.clone();
    }
    let Value::Object(container) = bundle else {
        return Vec::new();
    };
    for key in [
        "records",
        "items",
        "results",
        "resultSet",
        "entries",
        "data",
    ] {
        if let Some(Value::Array(records)) = container.get(key) {
            return records.clone();
        }
    }
    container
        .get("record")
        .filter(|record| record.is_object() || record.is_array())
        .cloned()
        .into_iter()
        .collect()
}

fn to_field_map(record: &Value) -> Map<String, Value> {
    if let Value::Array(fields) = record {
        let mut mapped = Map::new();
        for field in fields {
            let Value::Object(field) = field else {
                continue;
            };
            let Some(tag) = field.get("tag").and_then(Value::as_str) else {
                continue;
            };
            if let Some(value) = field.get("value") {
                mapped.insert(tag.to_owned(), value.clone());
            }
        }
        return mapped;
    }
    match record {
        Value::Object(fields) => fields.clone(),
        _ => Map::new(),
    }
}

fn normalize_action(value: Option<&Value>) -> Option<DpkAction> {
    match value.and_then(Value::as_str) {
        Some("add") => Some(DpkAction::Add),
        Some("edit") => Some(DpkAction::Edit),
        Some("delete") => Some(DpkAction::Delete),
        _ => None,
    }
}

fn normalize_type(value: Option<&Value>) -> DpkFileType {
    if value.and_then(Value::as_str) == Some("binary") {
        DpkFileType::Binary
    } else {
        DpkFileType::Text
    }
}

fn normalize_depot_spec(value: Option<&str>) -> String {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return String::new();
    };
    if value.starts_with("//depot/") {
        value.to_owned()
    } else {
        format!("//depot/{}", value.trim_start_matches('/'))
    }
}

fn normalize_base_rev(
    value: Option<&Value>,
    action: &DpkAction,
    record_index: usize,
) -> Result<u32, DpkTransformError> {
    let base_rev = match value {
        Some(Value::Number(number)) => number.as_u64().and_then(|value| u32::try_from(value).ok()),
        Some(Value::String(value)) => value.parse::<u32>().ok(),
        None => None,
        _ => None,
    }
    .unwrap_or({
        if matches!(action, DpkAction::Add) {
            0
        } else {
            1
        }
    });

    if matches!(action, DpkAction::Add) && base_rev != 0 {
        return Err(DpkTransformError::Invalid(format!(
            "diff record {record_index} add action requires baseRev 0"
        )));
    }
    if !matches!(action, DpkAction::Add) && base_rev == 0 {
        return Err(DpkTransformError::Invalid(format!(
            "diff record {record_index} edit/delete action requires a positive baseRev"
        )));
    }
    Ok(base_rev)
}

fn read_facet_data(
    fields: &Map<String, Value>,
    facet: &str,
    record_index: usize,
) -> Result<Option<Vec<u8>>, DpkTransformError> {
    let candidates = [
        facet.to_owned(),
        format!("{facet}Data"),
        format!("{facet}Blob"),
        format!("{facet}Bytes"),
        format!("{facet}Content"),
        format!("{facet}Text"),
        format!("{facet}Value"),
        format!("{facet}Base64"),
    ];
    for key in candidates {
        if let Some(value) = fields.get(&key) {
            if let Some(data) = decode_facet_value(value, &key, record_index, facet)? {
                return Ok(Some(data));
            }
        }
    }
    for container_key in ["payload", "facets"] {
        if let Some(Value::Object(container)) = fields.get(container_key) {
            if let Some(value) = container.get(facet) {
                if let Some(data) = decode_facet_value(value, facet, record_index, facet)? {
                    return Ok(Some(data));
                }
            }
        }
    }
    Ok(None)
}

fn decode_facet_value(
    value: &Value,
    key: &str,
    record_index: usize,
    facet: &str,
) -> Result<Option<Vec<u8>>, DpkTransformError> {
    match value {
        Value::Null => Ok(None),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(Some(Vec::new()));
            }
            if let Some(payload) = trimmed.strip_prefix("data:") {
                let Some((_, payload)) = payload.split_once(',') else {
                    return Err(invalid_encoding(record_index, facet));
                };
                return decode_base64(payload, record_index, facet).map(Some);
            }
            if key.ends_with("Base64") || looks_like_base64(trimmed) {
                return decode_base64(trimmed, record_index, facet).map(Some);
            }
            Ok(Some(value.as_bytes().to_vec()))
        }
        Value::Array(values) => values
            .iter()
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or_else(|| invalid_encoding(record_index, facet))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Value::Object(container) => {
            let encoding = container.get("encoding").and_then(Value::as_str);
            if let Some(value) = container.get("base64") {
                return decode_string_value(value, true, record_index, facet);
            }
            for key in ["content", "data", "buffer", "value"] {
                if let Some(value) = container.get(key) {
                    let base64 = encoding == Some("base64");
                    return decode_string_value(value, base64, record_index, facet);
                }
            }
            Ok(None)
        }
        _ => Err(invalid_encoding(record_index, facet)),
    }
}

fn decode_string_value(
    value: &Value,
    base64: bool,
    record_index: usize,
    facet: &str,
) -> Result<Option<Vec<u8>>, DpkTransformError> {
    let Some(value) = value.as_str() else {
        return Err(invalid_encoding(record_index, facet));
    };
    if base64 {
        decode_base64(value, record_index, facet).map(Some)
    } else {
        Ok(Some(value.as_bytes().to_vec()))
    }
}

fn looks_like_base64(value: &str) -> bool {
    value.len().is_multiple_of(4)
        && value.len() >= 4
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
}

fn decode_base64(
    value: &str,
    record_index: usize,
    facet: &str,
) -> Result<Vec<u8>, DpkTransformError> {
    let value: Vec<u8> = value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if value.len() % 4 == 1 {
        return Err(invalid_encoding(record_index, facet));
    }
    let mut padded = value;
    while !padded.len().is_multiple_of(4) {
        padded.push(b'=');
    }
    let mut decoded = Vec::with_capacity(padded.len() / 4 * 3);
    for chunk in padded.chunks(4) {
        let Some(first) = base64_value(chunk[0]) else {
            return Err(invalid_encoding(record_index, facet));
        };
        let Some(second) = base64_value(chunk[1]) else {
            return Err(invalid_encoding(record_index, facet));
        };
        let third = if chunk[2] == b'=' {
            0
        } else {
            base64_value(chunk[2]).ok_or_else(|| invalid_encoding(record_index, facet))?
        };
        let fourth = if chunk[3] == b'=' {
            0
        } else {
            base64_value(chunk[3]).ok_or_else(|| invalid_encoding(record_index, facet))?
        };
        decoded.push((first << 2) | (second >> 4));
        if chunk[2] != b'=' {
            decoded.push((second << 4) | (third >> 2));
        }
        if chunk[3] != b'=' {
            decoded.push((third << 6) | fourth);
        }
    }
    Ok(decoded)
}

fn base64_value(value: u8) -> Option<u8> {
    match value {
        b'A'..=b'Z' => Some(value - b'A'),
        b'a'..=b'z' => Some(value - b'a' + 26),
        b'0'..=b'9' => Some(value - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn invalid_encoding(record_index: usize, facet: &str) -> DpkTransformError {
    DpkTransformError::Invalid(format!(
        "diff record {record_index} has invalid {facet} facet encoding"
    ))
}

fn describe_bundle(bundle: &Value) -> Option<String> {
    let Value::Object(container) = bundle else {
        return None;
    };
    container
        .get("description")
        .and_then(Value::as_str)
        .filter(|description| !description.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            container
                .get("meta")
                .and_then(Value::as_object)
                .and_then(|meta| meta.get("description"))
                .and_then(Value::as_str)
                .filter(|description| !description.is_empty())
                .map(ToOwned::to_owned)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_path(name: &str) -> std::path::PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "soda-rs-diff-bundle-{name}-{}-{id}.json",
            std::process::id()
        ))
    }

    #[test]
    fn large_file_backed_bundle_preserves_order_and_exact_facet_bytes() {
        // Cross the standard buffered-reader chunk boundary. These assertions
        // prove payload preservation, not a bounded-memory guarantee.
        const BUFFERED_READER_CHUNK: usize = 8 * 1024;
        let text =
            "large text facet\n".repeat(BUFFERED_READER_CHUNK / "large text facet\n".len() + 1);
        let binary: Vec<u8> = (0..(BUFFERED_READER_CHUNK + 1))
            .map(|index| ((index * 37 + 11) % 256) as u8)
            .collect();
        let binary_value = Value::Array(binary.iter().copied().map(Value::from).collect());
        let bundle = serde_json::json!({
            "records": [
                {
                    "action": "add",
                    "format": "binary",
                    "depotSpec": "src/large.bin",
                    "mappedSpec": "src/large.bin",
                    "changed": binary_value,
                },
                {
                    "action": "edit",
                    "format": "text",
                    "depotSpec": "src/large.txt",
                    "mappedSpec": "src/large.txt",
                    "baseRev": 7,
                    "orig": "before\n",
                    "changed": text,
                },
            ],
        });
        let path = temp_path("large");
        fs::write(
            &path,
            serde_json::to_vec(&bundle).required("large bundle should serialize"),
        )
        .required("large bundle should write");

        let decoded = read_diff_bundle(&path).required("large bundle should parse");
        assert_eq!(
            decoded
                .records
                .iter()
                .map(|record| record.depot_path.as_str())
                .collect::<Vec<_>>(),
            vec!["//depot/src/large.bin", "//depot/src/large.txt"]
        );
        assert_eq!(decoded.records[0].file_type, DpkFileType::Binary);
        assert_eq!(
            decoded.records[0].changed.as_deref(),
            Some(binary.as_slice())
        );
        assert_eq!(decoded.records[1].file_type, DpkFileType::Text);
        assert_eq!(decoded.records[1].changed.as_deref(), Some(text.as_bytes()));
        assert_eq!(
            decoded.records[1].orig.as_deref(),
            Some(b"before\n".as_slice())
        );

        fs::remove_file(path).required("large bundle should be removed");
    }

    #[test]
    fn malformed_large_json_reports_an_explicit_parse_error() {
        let payload = serde_json::json!({
            "records": [{
                "action": "add",
                "depotSpec": "src/large.txt",
                "changed": "x".repeat(8 * 1024 + 1),
            }],
        });
        let mut contents =
            serde_json::to_vec(&payload).required("malformed bundle should serialize");
        contents.pop();
        let path = temp_path("malformed");
        fs::write(&path, contents).required("malformed bundle should write");

        let error = read_diff_bundle(&path).required_err("malformed bundle must fail");
        match error {
            DpkTransformError::Invalid(message) => {
                assert!(message.starts_with("cannot parse diff bundle "));
            }
            DpkTransformError::Read(message) => {
                panic!("malformed JSON was reported as a read failure: {message}");
            }
        }

        fs::remove_file(path).required("malformed bundle should be removed");
    }
}
