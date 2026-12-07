use std::collections::BTreeSet;
use std::fmt::Display;
use std::fs;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::Value;
use soda_rs::git_engine::{GitRepository, GitRepositoryError};

use soda_rs::dpk::{
    decode_archive, encode_archive, DpkAction, DpkFileType, DpkManifest, DpkPayloads, DpkRecord,
};
use soda_rs::dpk_transform::read_diff_bundle;
use soda_rs::path_policy::{
    assert_concrete_repo_file_arg, classify_selector, normalize_selector, PathSelectorKind,
};

const CORPUS_BYTES: &[u8] = include_bytes!("../fixtures/phase22-corpus.json");
const TRANSFORM_SCRATCH_PATH: &str = "phase22-fuzz-replay-transform.tmp.json";
const CONTEXT: &str =
    "rust-2021;soda-rs-public-api;dpk/path_policy/dpk_transform/git_engine-reference;no-environment-input";

struct TransformScratch {
    path: PathBuf,
    owns: bool,
}

impl TransformScratch {
    fn new(bytes: &[u8]) -> Result<Self, String> {
        static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "soda-phase22-transform-{}-{}.tmp.json",
            std::process::id(),
            NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        let mut scratch = Self { path, owns: false };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&scratch.path)
            .map_err(|error| format!("transform scratch create failed: {error}"))?;
        scratch.owns = true;
        file.write_all(bytes)
            .map_err(|error| format!("transform scratch write failed: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("transform scratch sync failed: {error}"))?;
        Ok(scratch)
    }
}

impl Drop for TransformScratch {
    fn drop(&mut self) {
        if self.owns {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Deserialize)]
struct Corpus {
    schema_version: u32,
    seed: u64,
    seed_provenance: String,
    generated_case_count: usize,
    entries: Vec<CorpusEntry>,
}

#[derive(Debug, Deserialize)]
struct CorpusEntry {
    id: String,
    seed_provenance: String,
    kind: String,
    input: Value,
    expected_classification: String,
    oracle: String,
}

#[test]
fn phase22_replays_corpus_and_seeded_properties() {
    let corpus_hash = fnv1a_hex(CORPUS_BYTES);
    let corpus: Corpus = serde_json::from_slice(CORPUS_BYTES).unwrap_or_else(|error| {
        panic!(
            "phase22 corpus setup failure: corpus_hash={corpus_hash}; context={CONTEXT}; error={error}"
        )
    });
    if corpus.schema_version != 1 {
        panic!(
            "phase22 corpus setup failure: corpus_hash={corpus_hash}; context={CONTEXT}; \
             expected schema_version=1, got {}",
            corpus.schema_version
        );
    }

    if corpus.seed_provenance.is_empty() || corpus.generated_case_count == 0 {
        panic!(
            "phase22 corpus setup failure: corpus_hash={corpus_hash}; context={CONTEXT}; \
             seed provenance and generated_case_count must be non-empty"
        );
    }

    for (case_index, entry) in corpus.entries.iter().enumerate() {
        let input = render_value(&entry.input);
        let result = catch_unwind(AssertUnwindSafe(|| replay_corpus_entry(entry)));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(detail)) => panic!(
                "{}",
                failure_evidence(corpus.seed, case_index, &input, &corpus_hash, detail)
            ),
            Err(payload) => panic!(
                "{}",
                failure_evidence(
                    corpus.seed,
                    case_index,
                    &input,
                    &corpus_hash,
                    format!("parser panic: {}", panic_payload(payload))
                )
            ),
        }
    }

    let mut generator = SeededGenerator::new(corpus.seed);
    for case_index in 0..corpus.generated_case_count {
        let generated = generated_case(&mut generator, case_index);
        let input = generated.evidence_input();
        let result = catch_unwind(AssertUnwindSafe(|| {
            replay_generated_case(&generated, case_index)
        }));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(detail)) => panic!(
                "{}",
                failure_evidence(
                    corpus.seed,
                    corpus.entries.len() + case_index,
                    &input,
                    &corpus_hash,
                    detail
                )
            ),
            Err(payload) => panic!(
                "{}",
                failure_evidence(
                    corpus.seed,
                    corpus.entries.len() + case_index,
                    &input,
                    &corpus_hash,
                    format!("parser panic: {}", panic_payload(payload))
                )
            ),
        }
    }
}

#[test]
fn quality_replay_owns_scratch_file() {
    let scratch = std::env::current_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(TRANSFORM_SCRATCH_PATH);
    let previous = fs::read(&scratch).ok();
    let sentinel = b"preexisting sentinel";
    if previous.is_none() {
        fs::write(&scratch, sentinel).expect("preserve preexisting scratch sentinel");
    }

    let result = read_transform_bytes(br#"{"records":[]}"#).expect("transform scratch read result");
    assert!(result.is_ok(), "valid scratch input must decode");
    assert_eq!(
        fs::read(&scratch).expect("preserve scratch sentinel"),
        previous.as_deref().unwrap_or(sentinel)
    );
    match previous {
        Some(bytes) => fs::write(&scratch, bytes).expect("restore scratch sentinel"),
        None => fs::remove_file(&scratch).expect("remove scratch sentinel"),
    }
}

#[test]
fn quality_fuzz_paths_cover_declared_variants() {
    let mut variants = BTreeSet::new();
    for seed in 0..256_u64 {
        let mut generator = SeededGenerator::new(seed);
        for case_index in 0..1_000 {
            if let GeneratedCase::Path(value) = generated_case(&mut generator, case_index) {
                let variant = if value.starts_with("src/generated-") {
                    "forward-slash"
                } else if value.starts_with("src\\") {
                    "backslash"
                } else if value.contains("/...") {
                    "dotdot"
                } else if value.contains("/*.rs") {
                    "wildcard"
                } else if value.starts_with("../") {
                    "parent"
                } else if value.starts_with("C:\\") {
                    "drive"
                } else if value.starts_with("\\\\server\\") {
                    "unc"
                } else if value.contains("naïve") {
                    "unicode"
                } else {
                    "other"
                };
                variants.insert(variant);
            }
        }
    }
    assert_eq!(
        variants,
        BTreeSet::from([
            "forward-slash",
            "backslash",
            "dotdot",
            "wildcard",
            "parent",
            "drive",
            "unc",
            "unicode",
        ])
    );
}

#[test]
fn phase22_seeded_reference_cases_cover_invalid_forms() {
    let corpus: Corpus = serde_json::from_slice(CORPUS_BYTES).unwrap_or_else(|error| {
        panic!("phase22 corpus setup failure: context={CONTEXT}; error={error}")
    });
    let mut generator = SeededGenerator::new(corpus.seed);
    let mut invalid_names = Vec::new();
    for case_index in 0..corpus.generated_case_count {
        if let GeneratedCase::Reference { valid: false, name } =
            generated_case(&mut generator, case_index)
        {
            invalid_names.push(name);
        }
    }

    let missing_forms = [
        (
            "double-dot",
            invalid_names
                .iter()
                .any(|name| name.contains("generated..-")),
        ),
        (
            "at-brace",
            invalid_names.iter().any(|name| name.contains("@{")),
        ),
        (
            "trailing-dot",
            invalid_names.iter().any(|name| name.ends_with('.')),
        ),
        (
            "double-slash",
            invalid_names
                .iter()
                .any(|name| name.contains("refs/heads//generated-")),
        ),
    ]
    .into_iter()
    .filter_map(|(form, covered)| (!covered).then_some(form))
    .collect::<Vec<_>>();
    assert!(
        missing_forms.is_empty(),
        "seeded reference cases missed invalid forms: {missing_forms:?}"
    );
}

fn replay_corpus_entry(entry: &CorpusEntry) -> Result<(), String> {
    if entry.id.is_empty() || entry.seed_provenance.is_empty() || entry.oracle.is_empty() {
        return Err("corpus entry metadata is incomplete".to_owned());
    }
    match entry.kind.as_str() {
        "path" => replay_path_entry(&entry.input, &entry.expected_classification),
        "archive" => replay_archive_entry(&entry.input, &entry.expected_classification),
        "archive-bytes" => replay_archive_bytes_entry(&entry.input, &entry.expected_classification),
        "transform" => replay_transform_entry(&entry.input, &entry.expected_classification),
        "reference" => replay_reference_entry(&entry.input, &entry.expected_classification),
        other => Err(format!("unsupported corpus entry kind {other}")),
    }
}

fn replay_path_entry(input: &Value, expected: &str) -> Result<(), String> {
    let value = input
        .get("value")
        .and_then(Value::as_str)
        .ok_or_else(|| "path entry is missing string input.value".to_owned())?;
    let actual_selector = classify_selector(value);
    match expected {
        "path-rejected-selector" => {
            if actual_selector.is_none() {
                return Err(format!("expected selector rejection for {value:?}"));
            }
            assert_selector_rejection_stable(value, actual_selector)
        }
        "path-accepted-concrete" => {
            if actual_selector.is_some() {
                return Err(format!("expected concrete path, got selector {value:?}"));
            }
            assert_concrete_repo_file_arg("phase22", value)
                .map_err(|error| format!("concrete path was rejected: {error}"))?;
            assert_eq!(
                normalize_selector(&normalize_selector(value)),
                normalize_selector(value),
                "normalized concrete path must be idempotent"
            );
            Ok(())
        }
        other => Err(format!("unsupported path classification {other}")),
    }
}

fn replay_reference_entry(input: &Value, expected: &str) -> Result<(), String> {
    let operation = input
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| "reference entry is missing string input.operation".to_owned())?;
    let name = input
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "reference entry is missing string input.name".to_owned())?;
    let create_reference = match (operation, expected) {
        ("resolve", "reference-resolves-symbolic-main") => false,
        ("delete", "reference-deleted-preserves-main") => true,
        ("delete", "reference-rejected-invalid-name-preserves-main") => false,
        _ => {
            return Err(format!(
                "unsupported reference operation {operation} with classification {expected}"
            ));
        }
    };

    replay_reference_case(name, operation, expected, create_reference)
}

fn replay_reference_case(
    name: &str,
    operation: &str,
    expected: &str,
    create_reference: bool,
) -> Result<(), String> {
    with_reference_repository(name, create_reference, |repository, target| {
        match (operation, expected) {
            ("resolve", "reference-resolves-symbolic-main") => {
                let reference = repository
                    .resolve_reference(name)
                    .map_err(|error| format!("symbolic HEAD could not be resolved: {error}"))?;
                if reference.name != "HEAD"
                    || reference.target.is_some()
                    || reference.symbolic_target.as_deref() != Some("refs/heads/main")
                {
                    return Err(format!("symbolic HEAD changed: {reference:?}"));
                }
            }
            ("delete", "reference-deleted-preserves-main") => {
                repository
                    .delete_reference(name, Some(target))
                    .map_err(|error| format!("valid reference could not be deleted: {error}"))?;
                match repository.resolve_reference(name) {
                    Err(GitRepositoryError::Reference(details)) if details.code == "NotFound" => {}
                    Err(error) => {
                        return Err(format!(
                            "deleted reference returned the wrong error: {error}"
                        ));
                    }
                    Ok(reference) => {
                        return Err(format!(
                            "deleted reference still resolves: {}",
                            reference.name
                        ));
                    }
                }
            }
            ("delete", "reference-rejected-invalid-name-preserves-main") => {
                match repository.delete_reference(name, None) {
                    Err(GitRepositoryError::Reference(details))
                        if details.code == "InvalidReferenceName" => {}
                    Err(error) => {
                        return Err(format!(
                            "invalid reference returned the wrong error: {error}"
                        ));
                    }
                    Ok(()) => return Err("invalid reference deletion succeeded".to_owned()),
                }
            }
            _ => {
                return Err(format!(
                    "unsupported reference operation {operation} with classification {expected}"
                ));
            }
        }

        let main = repository
            .resolve_reference("refs/heads/main")
            .map_err(|error| format!("seeded main reference could not be resolved: {error}"))?;
        if main.name != "refs/heads/main"
            || main.target != Some(target)
            || main.symbolic_target.is_some()
        {
            return Err(format!("seeded main reference changed: {main:?}"));
        }
        Ok(())
    })
}

fn with_reference_repository(
    name: &str,
    create_reference: bool,
    replay: impl FnOnce(&GitRepository, git2::Oid) -> Result<(), String>,
) -> Result<(), String> {
    static NEXT_REFERENCE_FIXTURE: AtomicU64 = AtomicU64::new(0);

    let fixture = std::env::temp_dir().join(format!(
        "soda-phase23-reference-{}-{}",
        std::process::id(),
        NEXT_REFERENCE_FIXTURE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&fixture)
        .map_err(|error| format!("could not create reference fixture: {error}"))?;

    let result = (|| {
        let target = {
            let mut options = git2::RepositoryInitOptions::new();
            options.initial_head("main");
            let repository = git2::Repository::init_opts(&fixture, &options)
                .map_err(|error| format!("could not initialize reference fixture: {error}"))?;
            repository
                .set_head("refs/heads/main")
                .map_err(|error| format!("could not set fixture HEAD: {error}"))?;
            let tree_id = repository
                .treebuilder(None)
                .and_then(|builder| builder.write())
                .map_err(|error| format!("could not write fixture tree: {error}"))?;
            let tree = repository
                .find_tree(tree_id)
                .map_err(|error| format!("could not read fixture tree: {error}"))?;
            let time = git2::Time::new(1_700_000_000, 0);
            let signature =
                git2::Signature::new("Soda Phase 23", "soda-phase23@example.invalid", &time)
                    .map_err(|error| format!("could not create fixture signature: {error}"))?;
            let target = repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "phase 23 reference fixture",
                    &tree,
                    &[],
                )
                .map_err(|error| format!("could not create fixture commit: {error}"))?;
            drop(tree);
            if create_reference {
                repository
                    .reference(name, target, false, "phase 23 reference fixture")
                    .map_err(|error| format!("could not create fixture reference: {error}"))?;
            }
            target
        };

        let repository = GitRepository::discover(&fixture)
            .map_err(|error| format!("could not discover reference fixture: {error}"))?;
        replay(&repository, target)
    })();
    let cleanup =
        fs::remove_dir_all(&fixture).map_err(|error| format!("fixture cleanup failed: {error}"));

    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(cleanup_error)) => Err(cleanup_error),
        (Err(error), Err(cleanup_error)) => Err(format!("{error}; {cleanup_error}")),
    }
}

fn assert_selector_rejection_stable(
    value: &str,
    selector: Option<PathSelectorKind>,
) -> Result<(), String> {
    if assert_concrete_repo_file_arg("phase22", value).is_ok() {
        return Err(format!("selector unexpectedly accepted: {value:?}"));
    }
    let normalized = normalize_selector(value);
    if classify_selector(&normalized) != selector {
        return Err(format!(
            "selector classification changed after normalization: {value:?} -> {normalized:?}"
        ));
    }
    if assert_concrete_repo_file_arg("phase22", &normalized).is_ok() {
        return Err(format!(
            "normalized selector unexpectedly accepted: {normalized:?}"
        ));
    }
    if normalize_selector(&normalized) != normalized {
        return Err(format!(
            "selector normalization is not idempotent: {normalized:?}"
        ));
    }
    Ok(())
}

fn replay_archive_entry(input: &Value, expected: &str) -> Result<(), String> {
    let manifest = manifest_from_input(input)?;
    let encoded = encode_archive(&manifest);
    match expected {
        "archive-accepted-roundtrip" => {
            let bytes = encoded.map_err(|error| format!("valid archive rejected: {error}"))?;
            let decoded = decode_archive(&bytes)
                .map_err(|error| format!("archive did not decode: {error}"))?;
            if decoded.manifest != manifest {
                return Err("archive manifest changed during public round trip".to_owned());
            }
            Ok(())
        }
        "archive-rejected-validation" => {
            if encoded.is_ok() {
                return Err("invalid archive manifest unexpectedly encoded".to_owned());
            }
            Ok(())
        }
        other => Err(format!("unsupported archive classification {other}")),
    }
}

fn replay_archive_bytes_entry(input: &Value, expected: &str) -> Result<(), String> {
    let bytes = byte_array(input, "bytes")?;
    if expected != "archive-rejected-invalid-bytes" {
        return Err(format!(
            "unsupported archive byte classification {expected}"
        ));
    }
    if decode_archive(&bytes).is_ok() {
        return Err("invalid archive bytes unexpectedly decoded".to_owned());
    }
    Ok(())
}

fn replay_transform_entry(input: &Value, expected: &str) -> Result<(), String> {
    let bytes = transform_input_bytes(input)?;
    let result = read_transform_bytes(&bytes)?;
    match expected {
        "transform-accepted" => {
            let bundle = result.map_err(|error| format!("valid transform rejected: {error}"))?;
            let json = input
                .get("json")
                .ok_or_else(|| "accepted transform is missing input.json".to_owned())?;
            assert_transform_semantics(json, &bundle.records)
        }
        "transform-rejected" => {
            if result.is_ok() {
                return Err("invalid transform unexpectedly decoded".to_owned());
            }
            Ok(())
        }
        other => Err(format!("unsupported transform classification {other}")),
    }
}

fn manifest_from_input(input: &Value) -> Result<DpkManifest, String> {
    let action = match input.get("action").and_then(Value::as_str) {
        Some("add") => DpkAction::Add,
        Some("edit") => DpkAction::Edit,
        Some("delete") => DpkAction::Delete,
        Some(other) => return Err(format!("unsupported corpus action {other}")),
        None => return Err("archive input is missing action".to_owned()),
    };
    let file_type = match input.get("file_type").and_then(Value::as_str) {
        Some("text") => DpkFileType::Text,
        Some("binary") => DpkFileType::Binary,
        Some(other) => return Err(format!("unsupported corpus file_type {other}")),
        None => return Err("archive input is missing file_type".to_owned()),
    };
    let depot_path = input
        .get("depot_path")
        .and_then(Value::as_str)
        .ok_or_else(|| "archive input is missing depot_path".to_owned())?;
    let mapped_path = input
        .get("mapped_path")
        .and_then(Value::as_str)
        .ok_or_else(|| "archive input is missing mapped_path".to_owned())?;
    let base_rev = input
        .get("base_rev")
        .and_then(Value::as_u64)
        .ok_or_else(|| "archive input is missing numeric base_rev".to_owned())?;
    let base_rev =
        u32::try_from(base_rev).map_err(|_| "archive base_rev does not fit u32".to_owned())?;
    let record = DpkRecord::new(
        0,
        action,
        file_type,
        depot_path,
        base_rev,
        mapped_path,
        DpkPayloads::new(
            optional_byte_array(input, "orig")?,
            optional_byte_array(input, "changed")?,
            optional_byte_array(input, "diff")?,
        ),
    );
    let mut manifest = DpkManifest::new(
        "perforce:1666",
        "phase22",
        "phase22-client",
        1_759_000_000,
        vec!["phase22 corpus".to_owned()],
        vec![record],
    );
    if let Some(version) = input.get("version").and_then(Value::as_u64) {
        manifest.version =
            u8::try_from(version).map_err(|_| "archive version does not fit u8".to_owned())?;
    }
    Ok(manifest)
}

fn optional_byte_array(input: &Value, key: &str) -> Result<Option<Vec<u8>>, String> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => byte_array(input, key).map(Some),
    }
}

fn byte_array(input: &Value, key: &str) -> Result<Vec<u8>, String> {
    let values = input
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("input.{key} must be an array of bytes"))?;
    values
        .iter()
        .map(|value| {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("input.{key} contains a non-numeric byte"))?;
            u8::try_from(number).map_err(|_| format!("input.{key} contains byte {number}"))
        })
        .collect()
}

fn transform_input_bytes(input: &Value) -> Result<Vec<u8>, String> {
    if let Some(raw) = input.get("raw").and_then(Value::as_str) {
        return Ok(raw.as_bytes().to_vec());
    }
    let json = input
        .get("json")
        .ok_or_else(|| "transform input is missing json or raw".to_owned())?;
    serde_json::to_vec(json)
        .map_err(|error| format!("transform JSON serialization failed: {error}"))
}

fn read_transform_bytes(
    bytes: &[u8],
) -> Result<Result<soda_rs::dpk_transform::DiffBundle, String>, String> {
    let scratch = TransformScratch::new(bytes)?;
    let result = read_diff_bundle(&scratch.path).map_err(|error| error.to_string());
    Ok(result)
}

fn assert_transform_semantics(json: &Value, records: &[DpkRecord]) -> Result<(), String> {
    let expected_records = json
        .get("records")
        .and_then(Value::as_array)
        .ok_or_else(|| "transform JSON is missing records array".to_owned())?;
    if records.len() != expected_records.len() {
        return Err(format!(
            "transform record count changed: expected {}, got {}",
            expected_records.len(),
            records.len()
        ));
    }
    for (index, (expected, actual)) in expected_records.iter().zip(records).enumerate() {
        let action = expected
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("transform record {index} is missing action"))?;
        if actual.action.as_str() != action {
            return Err(format!(
                "transform record {index} action changed: expected {action}, got {}",
                actual.action.as_str()
            ));
        }
        let expected_path = expected
            .get("depotSpec")
            .or_else(|| expected.get("path"))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("transform record {index} is missing depotSpec/path"))?;
        let expected_path = if expected_path.starts_with("//depot/") {
            expected_path.to_owned()
        } else {
            format!("//depot/{}", expected_path.trim_start_matches('/'))
        };
        if actual.depot_path != expected_path {
            return Err(format!(
                "transform record {index} depot path changed: expected {expected_path}, got {}",
                actual.depot_path
            ));
        }
        if let Some(changed) = expected.get("changed") {
            let expected_bytes = transform_facet_bytes(changed)
                .ok_or_else(|| format!("transform record {index} changed facet is unsupported"))?;
            if actual.changed.as_deref() != Some(expected_bytes.as_slice()) {
                return Err(format!("transform record {index} changed bytes changed"));
            }
        }
    }
    Ok(())
}

fn transform_facet_bytes(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::String(value) => Some(value.as_bytes().to_vec()),
        Value::Array(values) => values
            .iter()
            .map(|value| value.as_u64().and_then(|number| u8::try_from(number).ok()))
            .collect(),
        _ => None,
    }
}

struct SeededGenerator {
    state: u64,
    invalid_reference_variant: usize,
}

impl SeededGenerator {
    fn new(seed: u64) -> Self {
        Self {
            state: seed,
            invalid_reference_variant: 0,
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.state = value;
        value
    }

    fn next_invalid_reference_variant(&mut self) -> usize {
        let variant = self.invalid_reference_variant;
        self.invalid_reference_variant = (self.invalid_reference_variant + 1) % 4;
        variant
    }
}

enum GeneratedCase {
    Path(String),
    Archive {
        valid: bool,
        depot_path: String,
        mapped_path: String,
    },
    Transform {
        valid: bool,
        input: Value,
    },
    Reference {
        valid: bool,
        name: String,
    },
}

impl GeneratedCase {
    fn evidence_input(&self) -> String {
        match self {
            Self::Path(value) => format!("path={}", render_string(value)),
            Self::Archive {
                valid,
                depot_path,
                mapped_path,
            } => format!(
                "archive(valid={valid},depot={},mapped={})",
                render_string(depot_path),
                render_string(mapped_path)
            ),
            Self::Transform { valid, input } => {
                format!("transform(valid={valid},input={})", render_value(input))
            }
            Self::Reference { valid, name } => {
                format!("reference(valid={valid},name={})", render_string(name))
            }
        }
    }
}

fn generated_case(generator: &mut SeededGenerator, case_index: usize) -> GeneratedCase {
    let draw = generator.next_u64();
    match draw % 4 {
        0 => {
            let component = match generator.next_u64() % 8 {
                0 => format!("src/generated-{case_index}.rs"),
                1 => format!("src\\generated-{case_index}.rs"),
                2 => format!("src/{case_index}/..."),
                3 => format!("src/{case_index}/*.rs"),
                4 => format!("../generated-{case_index}.txt"),
                5 => format!("C:\\generated\\{case_index}.txt"),
                6 => format!("\\\\server\\share\\generated-{case_index}.txt"),
                _ => format!("src/naïve-{case_index}.txt"),
            };
            GeneratedCase::Path(component)
        }
        1 => {
            let valid = case_index.is_multiple_of(4);
            if valid {
                GeneratedCase::Archive {
                    valid,
                    depot_path: format!("//depot/generated/{case_index}.txt"),
                    mapped_path: format!("generated/{case_index}.txt"),
                }
            } else if case_index.is_multiple_of(3) {
                GeneratedCase::Archive {
                    valid,
                    depot_path: format!("//depot/generated/{case_index}.txt\n"),
                    mapped_path: format!("generated/{case_index}.txt"),
                }
            } else if case_index % 3 == 1 {
                GeneratedCase::Archive {
                    valid,
                    depot_path: format!("//depot/naïve-{case_index}.txt"),
                    mapped_path: format!("generated/{case_index}.txt"),
                }
            } else {
                GeneratedCase::Archive {
                    valid,
                    depot_path: format!("//depot/generated/{case_index}.txt"),
                    mapped_path: format!("C:\\generated\\{case_index}.txt"),
                }
            }
        }
        2 => {
            let valid = case_index.is_multiple_of(6);
            if valid {
                GeneratedCase::Transform {
                    valid,
                    input: serde_json::json!({
                        "json": {
                            "records": [{
                                "action": "add",
                                "format": "binary",
                                "depotSpec": format!("generated/{case_index}.bin"),
                                "mappedSpec": format!("generated/{case_index}.bin"),
                                "changed": [case_index as u64, 255, 1]
                            }]
                        }
                    }),
                }
            } else if case_index.is_multiple_of(3) {
                GeneratedCase::Transform {
                    valid,
                    input: serde_json::json!({ "raw": "{\"records\": [}" }),
                }
            } else {
                GeneratedCase::Transform {
                    valid,
                    input: serde_json::json!({
                        "json": {
                            "records": [{
                                "action": "add",
                                "format": "text",
                                "depotSpec": format!("generated/{case_index}.txt"),
                                "mappedSpec": format!("generated/{case_index}.txt")
                            }]
                        }
                    }),
                }
            }
        }
        _ => {
            let valid = case_index.is_multiple_of(2);
            let name = if valid {
                format!("refs/heads/generated-{case_index}")
            } else {
                match generator.next_invalid_reference_variant() {
                    0 => format!("refs/heads/generated..-{case_index}"),
                    1 => format!("refs/heads/generated@{{{case_index}}}"),
                    2 => format!("refs/heads/generated-{case_index}."),
                    _ => format!("refs/heads//generated-{case_index}"),
                }
            };
            GeneratedCase::Reference { valid, name }
        }
    }
}

fn replay_generated_case(case: &GeneratedCase, case_index: usize) -> Result<(), String> {
    match case {
        GeneratedCase::Path(value) => {
            let selector = classify_selector(value);
            if selector.is_some() {
                assert_selector_rejection_stable(value, selector)
            } else {
                assert_concrete_repo_file_arg("phase22-generated", value)
                    .map_err(|error| format!("generated concrete path rejected: {error}"))?;
                let normalized = normalize_selector(value);
                if normalize_selector(&normalized) != normalized {
                    return Err(
                        "generated concrete path normalization is not idempotent".to_owned()
                    );
                }
                Ok(())
            }
        }
        GeneratedCase::Archive {
            valid,
            depot_path,
            mapped_path,
        } => {
            let action = DpkAction::Add;
            let record = DpkRecord::new(
                0,
                action,
                DpkFileType::Binary,
                depot_path,
                0,
                mapped_path,
                DpkPayloads::new(None, Some(vec![case_index as u8, 0, 255]), None),
            );
            let manifest = DpkManifest::new(
                "perforce:1666",
                "phase22",
                "phase22-client",
                1_759_000_000,
                Vec::new(),
                vec![record],
            );
            let encoded = encode_archive(&manifest);
            if *valid {
                let bytes = encoded
                    .map_err(|error| format!("generated valid archive rejected: {error}"))?;
                let decoded = decode_archive(&bytes)
                    .map_err(|error| format!("generated archive did not decode: {error}"))?;
                if decoded.manifest != manifest {
                    return Err("generated archive round trip changed its manifest".to_owned());
                }
            } else if encoded.is_ok() {
                return Err("generated invalid archive unexpectedly encoded".to_owned());
            }
            let malformed = generated_invalid_archive_bytes(case_index);
            if decode_archive(&malformed).is_ok() {
                return Err("generated invalid archive bytes unexpectedly decoded".to_owned());
            }
            Ok(())
        }
        GeneratedCase::Transform { valid, input } => {
            let bytes = transform_input_bytes(input)?;
            let result = read_transform_bytes(&bytes)?;
            if *valid {
                let bundle = result
                    .map_err(|error| format!("generated valid transform rejected: {error}"))?;
                let json = input
                    .get("json")
                    .ok_or_else(|| "generated valid transform missing json".to_owned())?;
                assert_transform_semantics(json, &bundle.records)
            } else if result.is_ok() {
                Err("generated invalid transform unexpectedly decoded".to_owned())
            } else {
                Ok(())
            }
        }
        GeneratedCase::Reference { valid, name } => {
            let expected = if *valid {
                "reference-deleted-preserves-main"
            } else {
                "reference-rejected-invalid-name-preserves-main"
            };
            replay_reference_case(name, "delete", expected, *valid)
        }
    }
}

fn generated_invalid_archive_bytes(case_index: usize) -> Vec<u8> {
    let mut bytes = vec![0x13, 0x37, 0x00, case_index as u8];
    for offset in 0..24 {
        bytes.push((case_index as u8).wrapping_mul(31).wrapping_add(offset));
    }
    bytes
}

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3_u64);
    }
    format!("{hash:016x}")
}

fn failure_evidence(
    seed: u64,
    case_index: usize,
    input: &str,
    corpus_hash: &str,
    detail: impl Display,
) -> String {
    format!(
        "phase22 property failure: seed={seed}; case_index={case_index}; \
         original_input={input}; corpus_hash={corpus_hash}; context={CONTEXT}; detail={detail}"
    )
}

fn render_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("{value:?}"))
}

fn render_value(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("{value:?}"))
}

fn panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_owned();
    }
    "non-string panic payload".to_owned()
}
