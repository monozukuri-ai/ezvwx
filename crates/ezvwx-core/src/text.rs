//! Text, saved display lines and document font slots in the VWX 2022 layout.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Zero-based slot in the document font list (type 74).
    pub font_index: u16,
    pub style_bits: u16,
    /// Saved document colour index, before any class or display overrides.
    pub color_index: u16,
    /// Nominal size in model units.
    pub height: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextRun {
    /// Zero-based UTF-16 offset, inclusive. Ends at the next run or end of text.
    pub start: u16,
    pub style_index: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// Original text, including tabs and explicit line breaks. No reflow.
    pub text: String,
    /// Justification anchor (x, y) in the current coordinate frame.
    pub origin: [f64; 2],
    pub rotation_deg: f64,
    /// Nominal size of the first run in model units.
    pub height: f64,
    /// VWX justification: 1 left, 2 center, 3 right.
    pub horizontal_alignment: u8,
    /// VWX vertical alignment: top, top baseline, center, bottom baseline, bottom (1..=5).
    pub vertical_alignment: u8,
    /// Font and style of the first run.
    pub font_index: u16,
    pub style_bits: u16,
    /// Width of the saved local text box, when available.
    pub width: Option<f64>,
    /// Full local box height including all display lines, distinct from the type size.
    pub box_height: Option<f64>,
    /// UTF-16 offsets of saved display lines, starting with zero.
    pub line_starts: Vec<u16>,
    /// Display line starts inferred to be wraps, without inserting newlines.
    pub soft_wraps: Vec<u16>,
    pub styles: Vec<TextStyle>,
    pub runs: Vec<TextRun>,
    /// Saved advance per UTF-16 code unit in model units.
    pub advances: Vec<f64>,
}

impl Text {
    /// Includes a wrapped single paragraph or an explicit terminal break.
    /// A tab alone does not create another line.
    pub fn is_multiline(&self) -> bool {
        self.line_starts.len() > 1 || self.text.contains(is_break)
    }
}

const HEADER_END: usize = 0x106;
const STYLE_SIZE: usize = 38;
const RUN_SIZE: usize = 4;
const EXTRA_SIZE: usize = 10;

// Callers check the fixed-size portion of each layout before reading fields.
fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn real(bytes: &[u8], offset: usize) -> f64 {
    f64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn utf16le(bytes: &[u8]) -> Result<String, &'static str> {
    let units = bytes
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| "invalid UTF-16")
}

fn is_break(ch: char) -> bool {
    matches!(ch, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

// Called only after the full UTF-16 string has been validated.
fn is_unit_boundary(bytes: &[u8], pos: u16) -> bool {
    let i = 2 * usize::from(pos);
    i == bytes.len() || (i < bytes.len() && !(0xdc00..=0xdfff).contains(&word(bytes, i)))
}

fn read_lines(
    table: &[u8],
    encoded: &[u8],
    text: &str,
) -> Result<(Vec<u16>, Vec<u16>), &'static str> {
    let mut starts = Vec::with_capacity(table.len() / 2);
    for entry in table.chunks_exact(2) {
        let start = word(entry, 0);
        if !is_unit_boundary(encoded, start)
            || starts.last().map_or(start != 0, |prev| *prev >= start)
        {
            return Err("invalid text line start");
        }
        starts.push(start);
    }

    // Walk both sequences in order. A CRLF is one break. A final CR can
    // itself begin the last empty display line.
    let mut saved = starts[1..].iter().copied().peekable();
    let mut wraps = Vec::new();
    let mut at = 0u16;
    let mut previous = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_control() && ch != '\t' && !is_break(ch) {
            return Err("unsupported text control character");
        }
        let split_crlf = previous == Some('\r') && ch == '\n';
        let explicit = previous.is_some_and(is_break) && !split_crlf;
        if saved.peek() == Some(&at) {
            if split_crlf {
                return Err("text line starts inside CRLF");
            }
            saved.next();
            if !(explicit || is_break(ch) && chars.peek().is_none()) {
                wraps.push(at);
            }
        } else if explicit {
            return Err("missing line start after text break");
        }
        previous = Some(ch);
        // The total number of code units is a checked u16 header field.
        at += ch.len_utf16() as u16;
    }
    if saved.next().is_some() && !previous.is_some_and(is_break) {
        return Err("empty final line without text break");
    }
    Ok((starts, wraps))
}

fn read_style(entry: &[u8]) -> Result<TextStyle, &'static str> {
    // The final 22 bytes are shared. The leading size fields use four
    // bytes in the 2021 layout and sixteen in the later layout.
    let tail = &entry[entry.len() - 22..];
    let height = real(tail, 6);
    if !height.is_finite() || height <= 0.0 {
        return Err("invalid text style size");
    }
    Ok(TextStyle {
        font_index: word(tail, 0),
        style_bits: word(tail, 2),
        color_index: word(tail, 4),
        height,
    })
}

fn read_runs(
    table: &[u8],
    encoded: &[u8],
    style_count: usize,
) -> Result<Vec<TextRun>, &'static str> {
    let mut runs: Vec<TextRun> = Vec::with_capacity(table.len() / RUN_SIZE);
    for entry in table.chunks_exact(RUN_SIZE) {
        let start = word(entry, 0);
        let style_index = word(entry, 2);
        if 2 * usize::from(start) >= encoded.len()
            || !is_unit_boundary(encoded, start)
            || runs.last().map_or(start != 0, |prev| prev.start >= start)
        {
            return Err("invalid text run start");
        }
        if usize::from(style_index) >= style_count {
            return Err("invalid text run style index");
        }
        runs.push(TextRun { start, style_index });
    }
    Ok(runs)
}

pub(crate) fn decode_text(bytes: &[u8]) -> Result<Text, &'static str> {
    decode_with_style_size(bytes, STYLE_SIZE)
}

pub(crate) fn decode_2021(bytes: &[u8]) -> Result<Text, &'static str> {
    decode_with_style_size(bytes, 26)
}

fn decode_with_style_size(bytes: &[u8], style_size: usize) -> Result<Text, &'static str> {
    if bytes.len() < HEADER_END {
        return Err("truncated text record");
    }
    let extra_count = usize::from(word(bytes, 0xa4));
    let advance_count = word(bytes, 0xa6);
    let units = word(bytes, 0xf6);
    let line_count = usize::from(word(bytes, 0x100));
    let style_count = usize::from(word(bytes, 0x102));
    let run_count = usize::from(word(bytes, 0x104));
    // The original synthetic controls leave the copy at +0xa6 unset.
    // Their complete record length is still checked below.
    if units == 0 || (advance_count != 0 && advance_count != units) {
        return Err("inconsistent text character count");
    }
    if line_count == 0 || style_count == 0 || run_count == 0 {
        return Err("empty text line, style or run table");
    }

    // Every count is a u16. Even at their maxima the sum fits in 32 bits.
    // Require an exact length before reading fields or allocating any tables.
    // Taking the last 2*N bytes alone could silently discard a text prefix.
    let styles_at = HEADER_END + line_count * 2;
    let runs_at = styles_at + style_count * style_size;
    let extra_at = runs_at + run_count * RUN_SIZE;
    let advances_at = extra_at + extra_count * EXTRA_SIZE;
    let string_at = advances_at + usize::from(units) * 8;
    if bytes.len() != string_at + usize::from(units) * 2 {
        return Err("text record length does not match table counts");
    }

    let origin = [real(bytes, 0xb0), real(bytes, 0xa8)];
    if !origin.iter().all(|v| v.is_finite()) {
        return Err("invalid text origin");
    }
    let width = real(bytes, 0xe0) - real(bytes, 0xd0);
    if !width.is_finite() || width < 0.0 {
        return Err("invalid text box width");
    }
    let box_height = real(bytes, 0xc8) - real(bytes, 0xd8);
    if !box_height.is_finite() || box_height < 0.0 {
        return Err("invalid text box height");
    }
    let sin = real(bytes, 0xb8);
    let cos = real(bytes, 0xc0);
    let norm = sin.hypot(cos);
    if !norm.is_finite() || (norm - 1.0).abs() > 1e-6 {
        return Err("invalid text baseline direction");
    }
    let vertical_alignment = bytes[0xe8];
    let horizontal_alignment = bytes[0xe9];
    if !(1..=5).contains(&vertical_alignment) || !(1..=3).contains(&horizontal_alignment) {
        return Err("unsupported text justification");
    }

    let encoded = &bytes[string_at..];
    let text = utf16le(encoded)?;
    let (line_starts, soft_wraps) = read_lines(&bytes[HEADER_END..styles_at], encoded, &text)?;
    let styles = bytes[styles_at..runs_at]
        .chunks_exact(style_size)
        .map(read_style)
        .collect::<Result<Vec<_>, _>>()?;
    let runs = read_runs(&bytes[runs_at..extra_at], encoded, style_count)?;
    let first = styles[usize::from(runs[0].style_index)];
    let mut advances = Vec::with_capacity(usize::from(units));
    for slot in bytes[advances_at..string_at].chunks_exact(8) {
        let advance = real(slot, 0);
        if !advance.is_finite() || advance < 0.0 {
            return Err("invalid text advance");
        }
        advances.push(advance);
    }
    Ok(Text {
        text,
        origin,
        rotation_deg: sin.atan2(cos).to_degrees(),
        height: first.height,
        horizontal_alignment,
        vertical_alignment,
        font_index: first.font_index,
        style_bits: first.style_bits,
        width: (width > 0.0).then_some(width),
        box_height: (box_height > 0.0).then_some(box_height),
        line_starts,
        soft_wraps,
        styles,
        runs,
        advances,
    })
}

pub(crate) fn decode_fonts(bytes: &[u8]) -> Result<Vec<String>, &'static str> {
    let entries = bytes.get(0x52..).ok_or("truncated font list")?;
    let count = usize::from(word(bytes, 0x50));
    if entries.len() != count * 518 {
        return Err("font list length does not match slot count");
    }
    entries
        .chunks_exact(518)
        .map(|entry| {
            let field = &entry[4..514];
            let length = field
                .chunks_exact(2)
                .position(|p| p == [0, 0])
                .map_or(field.len(), |n| n * 2);
            utf16le(&field[..length])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_word(b: &mut [u8], offset: usize, v: u16) {
        b[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn fixture(
        text: &str,
        starts: &[u16],
        styles: &[(u16, u16, f64)],
        runs: &[(u16, u16)],
        extra: u16,
    ) -> Vec<u8> {
        let mut record = vec![0; 0x106];
        record[0x19] = 10;
        record[0xa8..0xb0].copy_from_slice(&220.0_f64.to_le_bytes());
        record[0xb0..0xb8].copy_from_slice(&100.0_f64.to_le_bytes());
        record[0xb8..0xc0].copy_from_slice(&(-1.0_f64).to_le_bytes());
        record[0xd0..0xd8].copy_from_slice(&(-12.0_f64).to_le_bytes());
        record[0xe0..0xe8].copy_from_slice(&12.0_f64.to_le_bytes());
        record[0xe8..0xea].copy_from_slice(&[5, 2]);
        let n = text.encode_utf16().count() as u16;
        put_word(&mut record, 0xa4, extra);
        put_word(&mut record, 0xa6, n);
        put_word(&mut record, 0xf6, n);
        put_word(&mut record, 0x100, starts.len() as u16);
        put_word(&mut record, 0x102, styles.len() as u16);
        put_word(&mut record, 0x104, runs.len() as u16);
        for start in starts {
            record.extend(start.to_le_bytes());
        }
        for &(font, bits, height) in styles {
            let mut style = [0; 38];
            put_word(&mut style, 16, font);
            put_word(&mut style, 18, bits);
            put_word(&mut style, 20, 257);
            style[22..30].copy_from_slice(&height.to_le_bytes());
            record.extend(style);
        }
        for &(start, index) in runs {
            record.extend(start.to_le_bytes());
            record.extend(index.to_le_bytes());
        }
        // These bytes are deliberately not valid floating-point advances.
        record.resize(record.len() + 10 * usize::from(extra), 0xff);
        for i in 0..n {
            record.extend((f64::from(i) + 0.5).to_le_bytes());
        }
        for u in text.encode_utf16() {
            record.extend(u.to_le_bytes());
        }
        record
    }

    fn single_line(text: &str) -> Vec<u8> {
        fixture(text, &[0], &[(2, 3, 4.75)], &[(0, 0)], 0)
    }

    #[test]
    fn japanese_text_keeps_anchor_alignment_and_supplementary_characters() {
        let input = "建具Ａ１𠮷";
        let record = single_line(input);
        let text = decode_text(&record).unwrap();
        assert_eq!(text.text, input);
        assert!(!text.is_multiline());
        assert_eq!(text.advances, [0.5, 1.5, 2.5, 3.5, 4.5, 5.5]);
        assert_eq!(text.width, Some(24.0));
        assert_eq!(text.origin, [100.0, 220.0]);
        assert_eq!(text.rotation_deg, -90.0);
        assert_eq!(text.height, 4.75);
        assert_eq!((text.horizontal_alignment, text.vertical_alignment), (2, 5));
        assert_eq!((text.font_index, text.style_bits), (2, 3));
    }

    #[test]
    fn detects_soft_wrapping_and_explicit_breaks_independently() {
        for (input, starts, wraps) in [
            ("AB", &[0, 1][..], &[1][..]),
            ("AB\rCD", &[0, 3], &[]),
            ("AB\nCD", &[0, 3], &[]),
            ("AB\r\nCD", &[0, 4], &[]),
            ("A\u{85}B\u{2028}C\u{2029}D", &[0, 2, 4, 6], &[]),
            ("𠮷AB\r\rC\tD", &[0, 2, 5, 6, 7], &[2, 7]),
            ("AB\r", &[0, 2], &[]),
            ("AB\r", &[0, 3], &[]),
            ("AB\r", &[0], &[]),
        ] {
            let b = fixture(input, starts, &[(1, 0, 9.5)], &[(0, 0)], 1);
            let t = decode_text(&b).unwrap();
            assert!(t.is_multiline());
            assert_eq!(t.text, input);
            assert_eq!(t.line_starts, starts);
            assert_eq!(t.soft_wraps, wraps);
        }
        let t = decode_text(&single_line("3.\t北")).unwrap();
        assert_eq!(t.text, "3.\t北");
        assert!(!t.is_multiline());
        assert!(t.soft_wraps.is_empty());
    }

    #[test]
    fn runs_can_reuse_styles_and_the_first_run_can_select_a_later_style() {
        let b = fixture(
            "北側\r𠮷野",
            &[0, 3],
            &[(4, 0, 3.5), (7, 5, 12.75)],
            &[(0, 1), (1, 0), (3, 1), (5, 0)],
            20,
        );
        let t = decode_text(&b).unwrap();
        assert_eq!(t.text, "北側\r𠮷野");
        assert_eq!((t.font_index, t.style_bits, t.height), (7, 5, 12.75));
        assert_eq!(t.styles.len(), 2);
        assert_eq!(t.styles[0].height, 3.5);
        assert_eq!(t.styles[0].color_index, 257);
        assert_eq!(t.runs.len(), 4);
        assert_eq!(
            t.runs[2],
            TextRun {
                start: 3,
                style_index: 1
            }
        );
        assert_eq!(t.advances, [0.5, 1.5, 2.5, 3.5, 4.5, 5.5]);
    }

    #[test]
    fn counts_must_cover_exactly_the_record_even_without_duplicate_length() {
        let mut record = single_line("建具Ａ１");
        for end in 0..record.len() {
            assert!(decode_text(&record[..end]).is_err());
        }
        for pos in [0xa4, 0xa6, 0xf6, 0x100, 0x102, 0x104] {
            let mut wrong = record.clone();
            put_word(&mut wrong, pos, u16::MAX);
            assert!(decode_text(&wrong).is_err());
        }
        for pos in [0xf6, 0x100, 0x102, 0x104] {
            let mut wrong = record.clone();
            put_word(&mut wrong, pos, 0);
            assert!(decode_text(&wrong).is_err());
        }
        put_word(&mut record, 0xa6, 0);
        assert_eq!(decode_text(&record).unwrap().text, "建具Ａ１");
        put_word(&mut record, 0xf6, 3);
        assert!(decode_text(&record).is_err());
        put_word(&mut record, 0xf6, 4);
        record.push(0);
        assert!(decode_text(&record).is_err());
    }

    #[test]
    fn line_and_run_offsets_must_be_ordered_utf16_boundaries() {
        let style = [(0, 0, 1.0)];
        for starts in [&[1][..], &[0, 0], &[0, 1], &[0, 3, 2], &[0, 4], &[0, 5]] {
            let b = fixture("𠮷AB", starts, &style, &[(0, 0)], 1);
            assert!(decode_text(&b).is_err());
        }
        for runs in [
            &[(1, 0)][..],
            &[(0, 0), (0, 0)],
            &[(0, 0), (1, 0)],
            &[(0, 0), (3, 0), (2, 0)],
            &[(0, 0), (4, 0)],
            &[(0, 0), (2, 1)],
        ] {
            let b = fixture("𠮷AB", &[0], &style, runs, 0);
            assert!(decode_text(&b).is_err());
        }
        let split = fixture("A\r\nB", &[0, 2, 3], &style, &[(0, 0)], 1);
        assert!(decode_text(&split).is_err());
        assert!(decode_text(&single_line("A\rB")).is_err());
    }

    #[test]
    fn largest_utf16_offset_does_not_wrap() {
        let input = "北".repeat(usize::from(u16::MAX));
        let b = fixture(
            &input,
            &[0, 65534],
            &[(2, 1, 7.0)],
            &[(0, 0), (65534, 0)],
            0,
        );
        let t = decode_text(&b).unwrap();
        assert_eq!(t.text, input);
        assert_eq!(t.soft_wraps, [65534]);
        assert_eq!(t.advances.len(), 65535);
    }

    #[test]
    fn keeps_the_saved_alignment_codes_when_no_box_is_available() {
        for vertical in 1..=5 {
            for horizontal in 1..=3 {
                let mut record = single_line("A");
                record[0xc8..0xe8].fill(0);
                record[0xe8..0xea].copy_from_slice(&[vertical, horizontal]);
                let t = decode_text(&record).unwrap();
                assert_eq!(t.width, None);
                assert_eq!(t.box_height, None);
                assert_eq!(t.vertical_alignment, vertical);
                assert_eq!(t.horizontal_alignment, horizontal);
            }
        }
    }

    #[test]
    fn malformed_text_does_not_read_into_other_fields_or_replace_bad_unicode() {
        assert!(decode_text(&single_line("")).is_err());
        for bottom in [1.0, f64::INFINITY, f64::NAN] {
            let mut record = single_line("A");
            record[0xd8..0xe0].copy_from_slice(&bottom.to_le_bytes());
            assert_eq!(decode_text(&record), Err("invalid text box height"));
        }
        assert!(decode_text(&single_line("A\0B")).is_err());
        let mut bad_surrogate = single_line("A");
        let last = bad_surrogate.len() - 2;
        put_word(&mut bad_surrogate, last, 0xd800);
        assert!(decode_text(&bad_surrogate).is_err());
        let mut invalid_direction = single_line("A");
        invalid_direction[0xb8..0xc0].fill(0);
        assert!(decode_text(&invalid_direction).is_err());
        for pos in [0xa8, 0xb0, 0xd0, 0xe0, 0x11e, 0x132] {
            let mut b = single_line("A");
            b[pos..pos + 8].copy_from_slice(&f64::NAN.to_le_bytes());
            assert!(decode_text(&b).is_err());
        }
        for pos in [0xe8, 0xe9] {
            let mut b = single_line("A");
            b[pos] = 0;
            assert!(decode_text(&b).is_err());
        }
        for pos in [0xe0, 0x11e, 0x132] {
            let mut b = single_line("A");
            b[pos..pos + 8].copy_from_slice(&(-24.0_f64).to_le_bytes());
            assert!(decode_text(&b).is_err());
        }
        let second_bad = fixture(
            "AB",
            &[0],
            &[(0, 0, 2.0), (0, 5, -2.0)],
            &[(0, 0), (1, 1)],
            0,
        );
        assert!(decode_text(&second_bad).is_err());
    }

    #[test]
    fn font_indices_are_slots_and_names_end_on_utf16_boundaries() {
        let mut table = vec![0; 0x52 + 518 * 2];
        table[0x50] = 2;
        for (i, name) in ["Arial", "ＭＳ ゴシック"].iter().enumerate() {
            let start = 0x52 + i * 518;
            table[start + 2] = 99;
            for (dst, unit) in table[start + 4..]
                .chunks_exact_mut(2)
                .zip(name.encode_utf16())
            {
                dst.copy_from_slice(&unit.to_le_bytes());
            }
        }
        assert_eq!(decode_fonts(&table).unwrap(), ["Arial", "ＭＳ ゴシック"]);
        table.pop();
        assert!(decode_fonts(&table).is_err());
    }
}
