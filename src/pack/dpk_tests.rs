use super::*;
use crate::test_support::{Required, RequiredErr};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{cell::RefCell, rc::Rc};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn record(
    seqno: u32,
    action: DpkAction,
    file_type: DpkFileType,
    depot_path: &str,
    orig: Option<&[u8]>,
    changed: Option<&[u8]>,
) -> DpkRecord {
    let base_rev = if action == DpkAction::Add { 0 } else { 1 };
    DpkRecord::new(
        seqno,
        action,
        file_type,
        depot_path,
        base_rev,
        depot_path,
        orig.map(ToOwned::to_owned),
        changed.map(ToOwned::to_owned),
        None,
    )
}

fn temp_root(name: &str) -> PathBuf {
    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("soda-rs-dpk-{name}-{id}"))
}

fn raw_archive(manifest: &str) -> Vec<u8> {
    raw_archive_with_entries(manifest, &[])
}

fn raw_archive_with_entries(manifest: &str, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("_MANIFEST", SimpleFileOptions::default())
        .required("manifest entry should start");
    writer
        .write_all(manifest.as_bytes())
        .required("manifest entry should write");
    for (name, contents) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .required("facet entry should start");
        writer
            .write_all(contents)
            .required("facet entry should write");
    }
    writer
        .finish()
        .required("archive should finish")
        .into_inner()
}

struct NoWholeReader {
    inner: Cursor<Vec<u8>>,
}

impl Read for NoWholeReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buffer)
    }

    fn read_to_end(&mut self, _buffer: &mut Vec<u8>) -> io::Result<usize> {
        Err(io::Error::other(
            "whole-reader materialization is forbidden in this test",
        ))
    }
}

impl Seek for NoWholeReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

struct FailingReader;

impl Read for FailingReader {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("forced archive read failure"))
    }
}

impl Seek for FailingReader {
    fn seek(&mut self, _position: SeekFrom) -> io::Result<u64> {
        Err(io::Error::other("forced archive seek failure"))
    }
}

#[derive(Clone)]
struct ReadTrace(Rc<RefCell<Vec<Range<u64>>>>);

struct RecordingReader {
    inner: Cursor<Vec<u8>>,
    trace: ReadTrace,
}

impl Read for RecordingReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let start = self.inner.position();
        let read = self.inner.read(buffer)?;
        if read != 0 {
            self.trace.0.borrow_mut().push(start..start + read as u64);
        }
        Ok(read)
    }
}

impl Seek for RecordingReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

fn overlaps(reads: &[Range<u64>], target: Range<u64>) -> bool {
    reads
        .iter()
        .any(|read| read.start < target.end && target.start < read.end)
}

fn pseudo_random_bytes(length: usize, mut state: u32) -> Vec<u8> {
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

#[test]
fn manifest_round_trip_preserves_descriptions_and_exact_facets() {
    let mut manifest = DpkManifest::new(
        "perforce:1666",
        "marcus",
        "client",
        1_758_000_000,
        vec!["first line".to_owned(), "second line".to_owned()],
        vec![
            record(
                2,
                DpkAction::Delete,
                DpkFileType::Binary,
                "//depot/delete.bin",
                None,
                None,
            ),
            record(
                0,
                DpkAction::Edit,
                DpkFileType::Text,
                "//depot/edit.txt",
                Some(b"old\r\n"),
                Some(b"new\n"),
            ),
            record(
                1,
                DpkAction::Add,
                DpkFileType::Binary,
                "//depot/new.bin",
                None,
                Some(&[0, 255, 1]),
            ),
        ],
    );
    assert_eq!(manifest.version, 6);
    manifest
        .provenance
        .insert("BlockedOperations".to_owned(), "submit".to_owned());

    let bytes = encode_archive(&manifest).required("archive should encode");
    let decoded = decode_archive(&bytes).required("archive should decode");

    assert_eq!(decoded.manifest, {
        let mut expected = manifest.clone();
        expected.records.sort_by_key(|record| record.seqno);
        expected
    });
    let mut zip = ZipArchive::new(Cursor::new(bytes)).required("zip should open");
    let mut names = Vec::new();
    for index in 0..zip.len() {
        names.push(
            zip.by_index(index)
                .required("entry should open")
                .name()
                .to_owned(),
        );
    }
    assert_eq!(
        names,
        vec![
            "_MANIFEST",
            "00_edit.txt_v1",
            "00_edit.txt_v1_changed",
            "01_new.bin_v0_changed",
        ]
    );
}

#[test]
fn large_facets_use_deflate_and_small_facets_preserve_bytes() {
    let large = vec![b'x'; FACET_THRESHOLD + 1];
    let manifest = DpkManifest::new(
        "p:1",
        "u",
        "c",
        1,
        Vec::new(),
        vec![record(
            0,
            DpkAction::Add,
            DpkFileType::Text,
            "//depot/large.txt",
            None,
            Some(&large),
        )],
    );
    let bytes = encode_archive(&manifest).required("archive should encode");
    let mut zip = ZipArchive::new(Cursor::new(bytes.as_slice())).required("zip should open");
    let entry = zip
        .by_name("00_large.txt_v0_changed")
        .required("facet should exist");
    assert_eq!(entry.compression(), CompressionMethod::Deflated);
    let second_bytes = encode_archive(&manifest).required("archive should encode a second time");
    assert_eq!(bytes, second_bytes);
    let decoded = decode_archive(&second_bytes).required("archive should decode");
    assert_eq!(decoded.manifest.records[0].changed, Some(large));
}

#[test]
fn small_facets_use_store_and_preserve_binary_bytes() {
    let mut binary = [0u8; FACET_THRESHOLD];
    binary[1] = 0xff;
    binary[2] = 0x01;
    let manifest = DpkManifest::new(
        "p:1",
        "u",
        "c",
        1,
        Vec::new(),
        vec![record(
            0,
            DpkAction::Add,
            DpkFileType::Binary,
            "//depot/small.bin",
            None,
            Some(&binary),
        )],
    );
    let bytes = encode_archive(&manifest).required("archive should encode");
    let mut zip = ZipArchive::new(Cursor::new(bytes.as_slice())).required("zip should open");
    let mut entry = zip
        .by_name("00_small.bin_v0_changed")
        .required("facet should exist");
    assert_eq!(entry.compression(), CompressionMethod::Stored);
    let mut contents = Vec::new();
    entry
        .read_to_end(&mut contents)
        .required("facet should read");
    assert_eq!(contents, binary);

    let decoded =
        decode_archive(&encode_archive(&manifest).required("archive should encode a second time"))
            .required("archive should decode");
    assert_eq!(decoded.manifest.records[0].changed, Some(binary.to_vec()));
    assert_eq!(decoded.manifest.records[0].file_type, DpkFileType::Binary);
}

#[test]
fn wide_sequence_values_use_version7_and_preserve_numeric_ids() {
    let sequence_ids = [99, 100, 999, 1000, u32::MAX];
    let records = sequence_ids
        .iter()
        .map(|seqno| {
            record(
                *seqno,
                DpkAction::Add,
                DpkFileType::Binary,
                &format!("//depot/file-{seqno}.bin"),
                None,
                Some(&[0, 255, *seqno as u8]),
            )
        })
        .collect();
    let manifest = DpkManifest::new("p:1", "u", "c", 1, Vec::new(), records);
    assert_eq!(manifest.version, 7);

    let bytes = encode_archive(&manifest).required("wide archive should encode");
    let decoded = decode_archive(&bytes).required("wide archive should decode");
    assert_eq!(decoded.manifest.version, 7);
    assert_eq!(
        decoded
            .manifest
            .records
            .iter()
            .map(|record| record.seqno)
            .collect::<Vec<_>>(),
        sequence_ids
    );
    for seqno in sequence_ids {
        let expected_name = format!("{seqno:02}_file-{seqno}.bin_v0_changed");
        let mut zip = ZipArchive::new(Cursor::new(bytes.as_slice())).required("zip should open");
        assert!(
            zip.by_name(&expected_name).is_ok(),
            "missing {expected_name}"
        );
    }

    let diff = decode_archive_for_diff(&bytes).required("wide diff should decode");
    assert_eq!(diff.version, 7);
    assert_eq!(
        diff.records
            .iter()
            .map(|record| record.seqno)
            .collect::<Vec<_>>(),
        sequence_ids
    );
}

#[test]
fn version7_rejects_noncanonical_duplicate_and_overflow_sequences() {
    for sequence in ["1", "001", "0100", "4294967296", "+1", " 1", "1 "] {
        let manifest = format!(
            "VerSDPak:7\nPort:p:1\nUser:u\nClient:c\nDatime:1\n{sequence}:delete:binary:___://depot/file.bin:1://depot/file.bin\n"
        );
        assert!(
            decode_archive(&raw_archive(&manifest)).is_err(),
            "noncanonical sequence {sequence:?} should fail"
        );
    }

    let duplicate = raw_archive(
        "VerSDPak:7\nPort:p:1\nUser:u\nClient:c\nDatime:1\n99:delete:binary:___://depot/a.bin:1://depot/a.bin\n99:delete:binary:___://depot/b.bin:1://depot/b.bin\n",
    );
    assert!(matches!(
        decode_archive(&duplicate).required_err("duplicate sequence should fail"),
        DpkError::InvalidRecord { .. }
    ));

    let legacy_wide = raw_archive(
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n100:delete:binary:___://depot/file.bin:1://depot/file.bin\n",
    );
    assert!(matches!(
        decode_archive(&legacy_wide).required_err("legacy wide sequence should fail"),
        DpkError::InvalidRecord { .. }
    ));
}

#[test]
fn malformed_and_unsupported_manifests_fail_explicitly() {
    let unsupported = raw_archive(
        "VerSDPak:5\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/a:1://depot/a\n",
    );
    assert!(matches!(
        decode_archive(&unsupported).required_err("version five must fail"),
        DpkError::UnsupportedVersion(5)
    ));

    let integration =
        raw_archive("VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00+1:merge://depot/a:1:2\n");
    assert!(matches!(
        decode_archive(&integration).required_err("integration must fail"),
        DpkError::UnsupportedIntegration(_)
    ));

    let bad_ocd = raw_archive(
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:xx_: //depot/a:1://depot/a\n",
    );
    assert!(matches!(
        decode_archive(&bad_ocd).required_err("bad OCD must fail"),
        DpkError::InvalidRecord { .. }
    ));

    let non_ascii =
        raw_archive("VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\nDescription:café\n");
    assert!(matches!(
        decode_archive(&non_ascii).required_err("non-ASCII manifest must fail"),
        DpkError::InvalidManifest(reason) if reason == "manifest is not ASCII"
    ));
}

#[test]
fn malformed_facet_layouts_fail_before_decode() {
    let manifest =
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:oc_://depot/a.txt:1://client/a.txt\n";

    let missing_orig =
        raw_archive_with_entries(manifest, &[("00_a.txt_v1_changed", b"new\n".as_slice())]);
    assert!(matches!(
        decode_archive(&missing_orig).required_err("missing orig must fail"),
        DpkError::MissingFacet(name) if name == "00_a.txt_v1"
    ));

    let unexpected = raw_archive_with_entries(
        manifest,
        &[
            ("00_a.txt_v1", b"old\n".as_slice()),
            ("00_a.txt_v1_changed", b"new\n".as_slice()),
            ("00_a.txt_v1_diff", b"diff\n".as_slice()),
        ],
    );
    assert!(matches!(
        decode_archive(&unexpected).required_err("unexpected diff must fail"),
        DpkError::UnexpectedFacet(name) if name == "00_a.txt_v1_diff"
    ));
}

#[test]
fn cross_version_fixtures_decode_with_expected_facets() {
    let fixtures = [
        (
            1,
            "VerSDPak:1\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/a.txt:1\n",
            vec![
                ("00_a.txt_v1", b"old\n".as_slice()),
                ("00_a.txt_v1_changed", b"new\n".as_slice()),
            ],
            "oc_",
            "old\n",
            "new\n",
        ),
        (
            2,
            "VerSDPak:2\nUser:u\nClient:c\nDatime:1\n00:add:text://depot/a.txt:0://client/a.txt\n",
            vec![("00_a.txt_v0_changed", b"new\n".as_slice())],
            "_c_",
            "",
            "new\n",
        ),
        (
            3,
            "VerSDPak:3\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/a.txt:1://client/a.txt\n",
            vec![
                ("00_a.txt_v1", b"old\n".as_slice()),
                ("00_a.txt_v1_changed", b"new\n".as_slice()),
            ],
            "oc_",
            "old\n",
            "new\n",
        ),
        (
            6,
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:oc_://depot/a.txt:1://client/a.txt\n",
            vec![
                ("00_a.txt_v1", b"old\n".as_slice()),
                ("00_a.txt_v1_changed", b"new\n".as_slice()),
            ],
            "oc_",
            "old\n",
            "new\n",
        ),
    ];

    for (version, manifest, entries, ocd, orig, changed) in fixtures {
        let archive = raw_archive_with_entries(manifest, &entries);
        let decoded = decode_archive(&archive).required("fixture should decode");
        let record = &decoded.manifest.records[0];
        assert_eq!(decoded.manifest.version, version);
        assert_eq!(record.ocd, ocd);
        assert_eq!(
            record.orig.as_deref(),
            (!orig.is_empty()).then_some(orig.as_bytes())
        );
        assert_eq!(record.changed.as_deref(), Some(changed.as_bytes()));
    }
}

#[test]
fn file_backed_diff_read_retains_large_referenced_facet_only() {
    let root = temp_root("large-diff");
    fs::create_dir_all(&root).required("test root should be created");
    let path = root.join("large.dpk");
    const BUFFERED_READER_CHUNK: usize = 8 * 1024;
    let referenced: Vec<u8> = (0..(BUFFERED_READER_CHUNK + 1))
        .map(|index| ((index * 19 + 7) % 256) as u8)
        .collect();
    let unreferenced =
        b"unreferenced facet\n".repeat(BUFFERED_READER_CHUNK / "unreferenced facet\n".len() + 1);
    let manifest =
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:binary:_c_://depot/large.bin:0://client/large.bin\n";
    let bytes = raw_archive_with_entries(
        manifest,
        &[
            ("00_large.bin_v0", b"undeclared orig facet"),
            ("00_large.bin_v0_changed", &referenced),
            ("00_large.bin_v0_diff", b"undeclared diff facet"),
            ("unreferenced.bin", &unreferenced),
        ],
    );
    fs::write(&path, bytes).required("large archive should write");

    let decoded = read_archive_for_diff(&path).required("large archive should read");
    assert_eq!(decoded.records.len(), 1);
    assert_eq!(
        decoded.entries.get("00_large.bin_v0_changed"),
        Some(&referenced)
    );
    assert!(!decoded.entries.contains_key("00_large.bin_v0"));
    assert!(!decoded.entries.contains_key("00_large.bin_v0_diff"));
    assert!(decoded.entry_names.contains("unreferenced.bin"));
    assert!(!decoded.entries.contains_key("unreferenced.bin"));

    fs::remove_dir_all(root).required("test root should be removed");
}

#[test]
fn diff_decoder_uses_seekable_reader_without_materializing_whole_input() {
    let manifest =
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:text:_c_://depot/a.txt:0://client/a.txt\n";
    let archive =
        raw_archive_with_entries(manifest, &[(("00_a.txt_v0_changed"), b"new\n".as_slice())]);
    let path = PathBuf::from("reader-backed.dpk");
    let decoded = read_archive_for_diff_with_reader(
        &path,
        NoWholeReader {
            inner: Cursor::new(archive),
        },
    )
    .required("reader-backed archive should decode");
    assert_eq!(decoded.entries["00_a.txt_v0_changed"], b"new\n");
}

#[test]
fn file_backed_archive_reader_errors_remain_path_aware_reads() {
    let path = PathBuf::from("reader-failure.dpk");
    let error = read_archive_for_diff_with_reader(&path, FailingReader)
        .required_err("forced reader failure should fail");
    match error {
        DpkError::Read {
            path: error_path,
            source,
        } => {
            assert_eq!(error_path, path);
            assert_eq!(source.kind(), io::ErrorKind::Other);
        }
        other => panic!("reader failure changed classification: {other}"),
    }
}

#[test]
fn diff_decoder_does_not_read_undeclared_facet_bytes() {
    let manifest =
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:text:_c_://depot/a.txt:0://client/a.txt\n";
    let selected_name = "00_a.txt_v0_changed";
    let unselected_name = "00_a.txt_v0";
    let unselected_contents = b"undeclared facet\n".repeat(1024);
    let leading_padding = pseudo_random_bytes(128 * 1024, 0x1234_5678);
    let trailing_padding = pseudo_random_bytes(128 * 1024, 0x9abc_def0);
    let archive = raw_archive_with_entries(
        manifest,
        &[
            (selected_name, b"new\n".as_slice()),
            ("leading-padding.bin", leading_padding.as_slice()),
            (unselected_name, unselected_contents.as_slice()),
            ("trailing-padding.bin", trailing_padding.as_slice()),
        ],
    );
    let mut metadata =
        ZipArchive::new(Cursor::new(archive.clone())).required("metadata zip should open");
    let selected_range = {
        let selected = metadata
            .by_name(selected_name)
            .required("selected facet should exist");
        selected.data_start()..selected.data_start() + selected.compressed_size()
    };
    let unselected_range = {
        let unselected = metadata
            .by_name(unselected_name)
            .required("unselected facet should exist");
        unselected.data_start()..unselected.data_start() + unselected.compressed_size()
    };

    let trace = ReadTrace(Rc::new(RefCell::new(Vec::new())));
    let decoded = read_archive_for_diff_with_reader(
        Path::new("range-traced.dpk"),
        RecordingReader {
            inner: Cursor::new(archive),
            trace: trace.clone(),
        },
    )
    .required("range-traced archive should decode");
    assert_eq!(decoded.entries[selected_name], b"new\n");
    let reads = trace.0.borrow();
    assert!(overlaps(&reads, selected_range));
    assert!(
        !overlaps(&reads, unselected_range.clone()),
        "reads={reads:?}, unselected={unselected_range:?}"
    );
}

#[test]
fn decode_archive_reader_rejects_unexpected_entry_before_reading_payloads() {
    let manifest =
        "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:text:_c_://depot/a.txt:0://client/a.txt\n";
    let payload = pseudo_random_bytes(128 * 1024, 0x4444_5555);
    let trailing_padding = pseudo_random_bytes(128 * 1024, 0x9abc_def0);
    let archive = raw_archive_with_entries(
        manifest,
        &[
            ("00_a.txt_v0_changed", payload.as_slice()),
            ("unexpected.bin", b"rogue"),
            ("z-trailing-padding.bin", trailing_padding.as_slice()),
        ],
    );
    let mut metadata =
        ZipArchive::new(Cursor::new(archive.clone())).required("metadata zip should open");
    let payload_range = {
        let entry = metadata
            .by_name("00_a.txt_v0_changed")
            .required("payload entry should exist");
        entry.data_start()..entry.data_start() + entry.compressed_size()
    };

    let trace = ReadTrace(Rc::new(RefCell::new(Vec::new())));
    let err = decode_archive_reader(RecordingReader {
        inner: Cursor::new(archive),
        trace: trace.clone(),
    })
    .expect_err("unexpected entry must be rejected");
    assert!(matches!(err, DpkError::UnexpectedFacet(ref name) if name == "unexpected.bin"));
    let reads = trace.0.borrow();
    assert!(
        !overlaps(&reads, payload_range.clone()),
        "payload should not be read before central-directory validation: reads={reads:?}, payload={payload_range:?}"
    );
}

#[test]
fn streaming_verify_matches_exact_manifest_and_detects_payload_corruption() {
    let root = temp_root("stream-verify");
    fs::create_dir_all(&root).required("test root should be created");
    let path = root.join("sample.dpk");
    let payload = pseudo_random_bytes(STREAM_VERIFY_CHUNK_BYTES * 3 + 17, 0x7777_8888);
    let manifest = DpkManifest::new(
        "p:1",
        "u",
        "c",
        1,
        vec!["description".to_owned()],
        vec![record(
            0,
            DpkAction::Add,
            DpkFileType::Binary,
            "//depot/a.bin",
            None,
            Some(&payload),
        )],
    );
    write_archive(&path, &manifest).required("archive should write");
    assert!(
        verify_archive_matches_manifest(&path, &manifest).required("exact manifest should verify")
    );

    let mut mutated = manifest.clone();
    if let Some(changed) = mutated.records[0].changed.as_mut() {
        let last = changed.len() - 1;
        changed[last] ^= 0xff;
    }
    assert!(!verify_archive_matches_manifest(&path, &mutated)
        .required("mutated tail byte must fail streaming verification"));
    fs::remove_dir_all(&root).required("test root should be removed");
}

#[test]
fn archive_path_round_trip_uses_exact_temp_root() {
    let root = temp_root("path");
    fs::create_dir_all(&root).required("test root should be created");
    let path = root.join("sample.dpk");
    let manifest = DpkManifest::new(
        "p:1",
        "u",
        "c",
        1,
        vec!["description".to_owned()],
        vec![record(
            0,
            DpkAction::Add,
            DpkFileType::Text,
            "//depot/a.txt",
            None,
            Some(b"a"),
        )],
    );
    write_archive(&path, &manifest).required("archive should write");
    assert_eq!(
        read_archive(&path).required("archive should read").manifest,
        manifest
    );
    fs::remove_dir_all(&root).required("test root should be removed");
}

#[test]
fn decode_archive_rejects_oversized_decompressed_entry_and_archive() {
    let oversized_payload = vec![b'A'; 4096];
    let manifest = DpkManifest::new(
        "p:1",
        "u",
        "c",
        1,
        vec!["zip bomb guard".to_owned()],
        vec![record(
            0,
            DpkAction::Add,
            DpkFileType::Text,
            "//depot/big.txt",
            None,
            Some(&oversized_payload),
        )],
    );
    let encoded = encode_archive(&manifest).required("encode archive");

    // Tight per-entry cap must reject decompression without reading unbounded data.
    let small_entry_limits = ArchiveReadLimits {
        max_entries: 16,
        max_manifest_bytes: 64 * 1024,
        max_entry_bytes: 1024,
        max_total_bytes: 64 * 1024,
    };
    let err = decode_archive_reader_with_limits(Cursor::new(&encoded), small_entry_limits)
        .required_err("oversized entry must fail decompression cap");
    assert!(
        err.to_string().contains("exceeds maximum allowed size"),
        "unexpected entry-limit error: {err}"
    );

    // Tight cumulative cap must also reject archives whose combined facets exceed the budget.
    let small_total_limits = ArchiveReadLimits {
        max_entries: 16,
        max_manifest_bytes: 64 * 1024,
        max_entry_bytes: 8192,
        max_total_bytes: 2048,
    };
    let err = decode_archive_reader_with_limits(Cursor::new(&encoded), small_total_limits)
        .required_err("oversized total archive must fail cumulative cap");
    assert!(
        err.to_string().contains("exceeds maximum allowed"),
        "unexpected total-limit error: {err}"
    );

    // Diff decoder must enforce the same caps.
    let err = decode_archive_for_diff_reader_with_limits(
        Cursor::new(&encoded),
        None,
        small_entry_limits,
    )
    .required_err("diff decoder must reject oversized entry");
    assert!(
        err.to_string().contains("exceeds maximum allowed size"),
        "unexpected diff-decoder limit error: {err}"
    );
}
