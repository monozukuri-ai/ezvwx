use ezvwx_core::{Error, IndexedFile, Profile};
use snap::raw::Encoder;

const SETTINGS_START: usize = 0x94;

fn envelope(settings_len: usize, body: &[u8]) -> Vec<u8> {
    let mut data = vec![0u8; SETTINGS_START + settings_len];
    data.extend_from_slice(body);
    let file_len = data.len() as u32;
    data[..4].copy_from_slice(&(settings_len as u32).to_be_bytes());
    data[8..12].copy_from_slice(&(SETTINGS_START as u32).to_be_bytes());
    data[0x0e..0x16].copy_from_slice(b"VW27.0.6");
    data[0x3a..0x45].copy_from_slice(b"VectorWorks");
    data[0x50..0x54].copy_from_slice(&679396u32.to_be_bytes());
    data[0x54..0x58].copy_from_slice(&file_len.to_be_bytes());
    data[SETTINGS_START..SETTINGS_START + 4].copy_from_slice(&(settings_len as u32).to_le_bytes());
    data
}

fn record(profile: Profile, size: usize, kind: u8) -> Vec<u8> {
    let mut bytes = vec![0; size];
    if profile == Profile::Raw32 {
        bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
        bytes[0x0d] = kind;
    } else {
        bytes[..8].copy_from_slice(&(size as u64).to_le_bytes());
        bytes[0x19] = kind;
    }
    bytes
}

fn blocks(pieces: &[&[u8]]) -> Vec<u8> {
    let mut body = vec![];
    for piece in pieces {
        let compressed = Encoder::new().compress_vec(piece).unwrap();
        body.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        body.extend(compressed);
    }
    body
}

#[test]
fn indexes_records_across_blocks_and_preserves_unknown_types() {
    let first = record(Profile::Snappy64, 91, 2);
    let second = record(Profile::Snappy64, 80, 250);
    let stream = [first.as_slice(), &second, &second].concat();
    // First cut within a record length, second cut inside the next record.
    let data = envelope(
        0x9e0,
        &blocks(&[&stream[..3], &stream[3..150], &stream[150..]]),
    );
    let file = IndexedFile::parse(&data).unwrap();
    let info = file.inspection();
    assert_eq!(info.profile, Profile::Snappy64);
    assert_eq!(info.version_text, "VW27.0.6");
    assert_eq!(info.build, 679396);
    assert_eq!(info.file_size, data.len());
    assert_eq!(info.body_offset, SETTINGS_START + 0x9e0);
    assert_eq!((info.chunk_count, info.max_expanded_block), (3, 147));
    assert_eq!(
        (info.record_count, info.stream_bytes, info.min_record_bytes),
        (3, 251, 80)
    );
    assert_eq!((info.type_counts[&250], info.first_offsets[&250]), (2, 91));
    assert_eq!(file.records()[2].offset, 171);
    assert_eq!(file.record_bytes(1), Some(second.as_slice()));
    assert_eq!(file.record_bytes(3), None);
}

#[test]
fn distinguishes_raw_type_columns_with_the_same_version_string() {
    for (profile, minimum) in [(Profile::Raw32, 42), (Profile::Raw64, 72)] {
        let body = [record(profile, minimum, 76), record(profile, 80, 0)].concat();
        let data = envelope(0x9c0, &body);
        let file = IndexedFile::parse(&data).unwrap();
        let info = file.inspection();
        assert_eq!(info.profile, profile);
        assert_eq!(info.record_count, 2);
        assert_eq!(info.chunk_count, 0);
        assert_eq!(info.first_offsets[&0], minimum);
    }
}

#[test]
fn ambiguous_raw_layout_returns_no_inventory() {
    let mut body = record(Profile::Raw64, 80, 10);
    body[0x0d] = 2;
    let data = envelope(0x9c0, &body);
    assert!(matches!(
        IndexedFile::parse(&data),
        Err(Error::Ambiguous { .. })
    ));
}

#[test]
fn reports_physical_and_stream_failures_in_the_correct_coordinates() {
    let mut stream = record(Profile::Snappy64, 80, 2);
    stream.extend_from_slice(&[1; 31]);
    let data = envelope(0x9e0, &blocks(&[&stream]));
    assert!(matches!(
        IndexedFile::parse(&data),
        Err(Error::Stream { offset: 80, .. })
    ));

    let mut body = blocks(&[&stream[..80]]);
    let next_block = SETTINGS_START + 0x9e0 + body.len();
    body.extend_from_slice(&[1, 0]);
    let data = envelope(0x9e0, &body);
    assert!(
        matches!(IndexedFile::parse(&data), Err(Error::File { offset, .. }) if offset == next_block)
    );
}

#[test]
fn checks_both_settings_lengths_and_the_file_size() {
    let mut data = envelope(4, &[0; 8]);
    data[SETTINGS_START] = 0;
    assert!(matches!(
        IndexedFile::parse(&data),
        Err(Error::File {
            offset: SETTINGS_START,
            ..
        })
    ));
    data.pop();
    assert!(matches!(
        IndexedFile::parse(&data),
        Err(Error::File { offset: 0x54, .. })
    ));
}

#[test]
fn checks_full_u64_record_length_in_a_decoded_stream() {
    let mut record = record(Profile::Snappy64, 80, 2);
    record[4] = 1;
    let data = envelope(0x9e0, &blocks(&[&record]));
    assert!(matches!(
        IndexedFile::parse(&data),
        Err(Error::Stream { offset: 0, .. })
    ));
}

#[test]
fn rejects_an_inconsistent_snappy_size_before_allocating_the_stream() {
    // One complete length prefix, followed by no bytes to supply the output.
    let data = envelope(0x9e0, &[3, 0, 0, 0, 0x80, 0x80, 1]);
    assert!(
        matches!(IndexedFile::parse(&data), Err(Error::File { offset, .. }) if offset == SETTINGS_START + 0x9e0 + 4)
    );
}
