use soda_rs::dpk::decode_archive_for_diff;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

#[test]
fn diff_reader_preserves_legacy_versions_and_decimal_sequences() {
    for version in 1..=6 {
        for sequence in ["1", "001", "100"] {
            let fields = if version == 6 {
                "delete:binary:___://depot/file.bin:1://client/file.bin"
            } else {
                "delete:binary://depot/file.bin:1://client/file.bin"
            };
            let manifest = format!(
                "VerSDPak:{version}\nPort:p:1\nUser:u\nClient:c\nDatime:1\n{sequence}:{fields}\n"
            );
            let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
            writer
                .start_file("_MANIFEST", SimpleFileOptions::default())
                .expect("start manifest");
            writer
                .write_all(manifest.as_bytes())
                .expect("write manifest");
            let bytes = writer.finish().expect("finish archive").into_inner();
            let decoded = decode_archive_for_diff(&bytes).expect("legacy diff should decode");
            assert_eq!(decoded.version, version);
            assert_eq!(decoded.records.len(), 1);
            assert_eq!(decoded.records[0].seqno, sequence.parse::<u32>().unwrap());
            assert_eq!(decoded.records[0].depot_path, "//depot/file.bin");
        }
    }
}
