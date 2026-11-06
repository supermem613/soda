use soda_rs::dpk::{
    decode_archive, decode_archive_for_diff, encode_archive, DpkAction, DpkFileType, DpkManifest,
    DpkRecord,
};

#[test]
fn wide_sequence_roundtrip() {
    let expected: Vec<(u32, String, String, Vec<u8>)> = (0..101)
        .map(|seqno| {
            (
                seqno,
                format!("//depot/wide/file-{seqno:03}.bin"),
                format!("wide/file-{seqno:03}.bin"),
                vec![0, seqno as u8, b'D', b'P', b'K'],
            )
        })
        .collect();
    let records = expected
        .iter()
        .map(|(seqno, depot_path, mapped_path, payload)| {
            DpkRecord::new(
                *seqno,
                DpkAction::Add,
                DpkFileType::Binary,
                depot_path.clone(),
                0,
                mapped_path.clone(),
                None,
                Some(payload.clone()),
                None,
            )
        })
        .collect();
    let manifest = DpkManifest::new("port", "user", "client", 1, Vec::new(), records);

    let bytes = encode_archive(&manifest).expect("wide DPK archive should encode");
    let decoded = decode_archive(&bytes).expect("wide DPK archive should decode");

    assert_eq!(decoded.manifest.version, 7);
    assert_eq!(decoded.manifest.records.len(), expected.len());
    for (record, (seqno, depot_path, mapped_path, payload)) in
        decoded.manifest.records.iter().zip(&expected)
    {
        assert_eq!(record.seqno, *seqno);
        assert_eq!(record.depot_path, *depot_path);
        assert_eq!(record.mapped_path, *mapped_path);
        assert_eq!(record.changed.as_deref(), Some(payload.as_slice()));
    }

    let diff = decode_archive_for_diff(&bytes).expect("wide DPK diff archive should decode");
    assert_eq!(diff.version, 7);
    assert_eq!(diff.records.len(), expected.len());
    for (record, (seqno, depot_path, mapped_path, _)) in diff.records.iter().zip(&expected) {
        assert_eq!(record.seqno, *seqno);
        assert_eq!(record.action, "add");
        assert_eq!(record.file_type, "binary");
        assert_eq!(record.ocd, "_c_");
        assert_eq!(record.depot_path, *depot_path);
        assert_eq!(record.base_rev, 0);
        assert_eq!(record.mapped_path, *mapped_path);
    }
}
