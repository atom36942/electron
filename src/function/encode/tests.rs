use super::*;

fn written(shape: Shape, raw: &[u8]) -> String {
    styled(Style::Page, shape, raw)
}

fn styled(style: Style, shape: Shape, raw: &[u8]) -> String {
    let mut out = Vec::new();
    one(&mut out, style, shape, raw);
    String::from_utf8(out).unwrap()
}

// count, weight, sign, scale, digit groups
fn numeric_raw(weight: i16, sign: u16, scale: u16, groups: &[u16]) -> Vec<u8> {
    let mut raw = Vec::new();
    for field in [groups.len() as u16, weight as u16, sign, scale].iter().chain(groups) {
        raw.extend_from_slice(&field.to_be_bytes());
    }
    raw
}

// room for the rest of an answer once, from its first row, never past the most bytes
#[test]
fn an_answer_is_made_room_for_once() {
    let mut out = b"{\"rows\":[".to_vec();
    let first_at = out.len();
    out.extend_from_slice(&[b'x'; 99]);
    Writer::reserve_rest(&mut out, first_at, 1000, usize::MAX);
    assert!(out.capacity() - out.len() >= 100 * 1000 && out.capacity() - out.len() < 100 * 1000 * 2);
    let mut capped = out[..first_at + 99].to_vec();
    Writer::reserve_rest(&mut capped, first_at, 1000, 500);
    assert!(capped.capacity() < first_at + 99 + 1000);
}

#[test]
fn whole_numbers_beyond_the_browser_limit_are_text() {
    assert_eq!(written(Shape::Int8, &0i64.to_be_bytes()), "0");
    assert_eq!(written(Shape::Int8, &(-42i64).to_be_bytes()), "-42");
    assert_eq!(written(Shape::Int8, &INT_SAFE_MAX.to_be_bytes()), "9007199254740991");
    assert_eq!(written(Shape::Int8, &(INT_SAFE_MAX + 1).to_be_bytes()), "\"9007199254740992\"");
    assert_eq!(written(Shape::Int8, &i64::MIN.to_be_bytes()), "\"-9223372036854775808\"");
    assert_eq!(written(Shape::Int2, &(-7i16).to_be_bytes()), "-7");
}

#[test]
fn numeric_is_exact_text() {
    assert_eq!(written(Shape::Numeric, &numeric_raw(0, 0, 0, &[])), "\"0\"");
    assert_eq!(written(Shape::Numeric, &numeric_raw(0, 0, 2, &[1, 5000])), "\"1.50\"");
    assert_eq!(written(Shape::Numeric, &numeric_raw(1, NUMERIC_NEGATIVE, 3, &[12, 3456, 7890])), "\"-123456.789\"");
    assert_eq!(written(Shape::Numeric, &numeric_raw(-1, 0, 4, &[25])), "\"0.0025\"");
    assert_eq!(written(Shape::Numeric, &numeric_raw(-2, 0, 6, &[25])), "\"0.000000\"");
    assert_eq!(written(Shape::Numeric, &numeric_raw(2, 0, 0, &[7])), "\"700000000\"");
    assert_eq!(written(Shape::Numeric, &numeric_raw(0, NUMERIC_NAN, 0, &[])), "\"NaN\"");
}

#[test]
fn dates_and_times_are_iso() {
    assert_eq!(written(Shape::Date, &0i32.to_be_bytes()), "\"2000-01-01\"");
    assert_eq!(written(Shape::Date, &(-1i32).to_be_bytes()), "\"1999-12-31\"");
    assert_eq!(written(Shape::Date, &9_832i32.to_be_bytes()), "\"2026-12-02\"");
    assert_eq!(written(Shape::Date, &i32::MAX.to_be_bytes()), "\"infinity\"");
    let micros: i64 = 9_832 * MICROS_PER_DAY + (10 * 3600 + 5 * 60 + 9) * 1_000_000;
    assert_eq!(written(Shape::Timestamp, &micros.to_be_bytes()), "\"2026-12-02T10:05:09\"");
    assert_eq!(written(Shape::Timestamptz, &(micros + 120).to_be_bytes()), "\"2026-12-02T10:05:09.000120+00:00\"");
    assert_eq!(written(Shape::Timestamp, &(-1i64).to_be_bytes()), "\"1999-12-31T23:59:59.999999\"");
    assert_eq!(written(Shape::Time, &3_661_000_000i64.to_be_bytes()), "\"01:01:01\"");
    // before year 1: the BC year, marked after the whole value
    let ides: i32 = -746_117; // '0044-03-15 BC'::date - '2000-01-01'::date
    assert_eq!(written(Shape::Date, &ides.to_be_bytes()), "\"0044-03-15 BC\"");
    assert_eq!(written(Shape::Timestamptz, &(i64::from(ides) * MICROS_PER_DAY + 3_600_000_000).to_be_bytes()), "\"0044-03-15T01:00:00+00:00 BC\"");
}

#[test]
fn text_is_escaped() {
    assert_eq!(written(Shape::Text, "plain é".as_bytes()), "\"plain é\"");
    assert_eq!(written(Shape::Text, b"a\"b\\c\nd\te\x01"), "\"a\\\"b\\\\c\\nd\\te\\u0001\"");
    assert_eq!(written(Shape::Jsonb, b"\x01{\"a\": 1}"), "\"{\\\"a\\\": 1}\"");
    assert_eq!(written(Shape::Bytea, &[0x0a, 0xff]), "\"\\\\x0aff\"");
    assert_eq!(written(Shape::Uuid, &[0x12; 16]), "\"12121212-1212-1212-1212-121212121212\"");
}

#[test]
fn other_values() {
    assert_eq!(written(Shape::Bool, &[1]), "true");
    assert_eq!(written(Shape::Float8, &1.5f64.to_be_bytes()), "1.5");
    assert_eq!(written(Shape::Float8, &f64::NAN.to_be_bytes()), "null");
    assert_eq!(written(Shape::Float4, &0.1f32.to_be_bytes()), "0.1");
}

#[test]
fn arrays_are_nested_lists() {
    // one dimension of int4: 1, NULL, 3
    let mut raw = Vec::new();
    for number in [1i32, 1, 23, 3, 1] {
        raw.extend_from_slice(&number.to_be_bytes());
    }
    raw.extend_from_slice(&4i32.to_be_bytes());
    raw.extend_from_slice(&1i32.to_be_bytes());
    raw.extend_from_slice(&(-1i32).to_be_bytes());
    raw.extend_from_slice(&4i32.to_be_bytes());
    raw.extend_from_slice(&3i32.to_be_bytes());
    let mut out = Vec::new();
    array(&mut out, Style::Page, Shape::Int4, &raw);
    assert_eq!(out, b"[1,null,3]");
    let mut out = Vec::new();
    array(&mut out, Style::Page, Shape::Int4, &[0u8; 12]);
    assert_eq!(out, b"[]");
}

// Api output equals Postgres's own JSON for the value.
#[test]
fn an_answer_holds_numbers_as_numbers_and_json_as_it_is() {
    assert_eq!(styled(Style::Api, Shape::Int8, &i64::MIN.to_be_bytes()), "-9223372036854775808");
    assert_eq!(styled(Style::Api, Shape::Numeric, &numeric_raw(1, NUMERIC_NEGATIVE, 3, &[12, 3456, 7890])), "-123456.789");
    assert_eq!(styled(Style::Api, Shape::Numeric, &numeric_raw(0, 0, 2, &[1, 5000])), "1.50");
    assert_eq!(styled(Style::Api, Shape::Numeric, &numeric_raw(0, NUMERIC_NAN, 0, &[])), "\"NaN\"");
    assert_eq!(styled(Style::Api, Shape::Float8, &f64::NAN.to_be_bytes()), "\"NaN\"");
    assert_eq!(styled(Style::Api, Shape::Float8, &f64::NEG_INFINITY.to_be_bytes()), "\"-Infinity\"");
    assert_eq!(styled(Style::Api, Shape::Float8, &f64::MAX.to_be_bytes()), "1.7976931348623157e308");
    assert_eq!(styled(Style::Api, Shape::Float8, &1e20f64.to_be_bytes()), "1e20");
    assert_eq!(styled(Style::Api, Shape::Float8, &5e-324f64.to_be_bytes()), "5e-324");
    assert_eq!(styled(Style::Api, Shape::Float8, &123456.789f64.to_be_bytes()), "123456.789");
    assert_eq!(styled(Style::Api, Shape::Float8, &(-0.0f64).to_be_bytes()), "-0");
    assert_eq!(styled(Style::Api, Shape::Jsonb, b"\x01{\"a\": 1}"), "{\"a\": 1}");
    assert_eq!(styled(Style::Api, Shape::Json, b"[1, 2]"), "[1, 2]");
    let micros: i64 = 9_832 * MICROS_PER_DAY + (10 * 3600 + 5 * 60 + 9) * 1_000_000;
    assert_eq!(styled(Style::Api, Shape::Timestamptz, &(micros + 500_000).to_be_bytes()), "\"2026-12-02T10:05:09.5+00:00\"");
    assert_eq!(styled(Style::Api, Shape::Timestamptz, &(micros + 120).to_be_bytes()), "\"2026-12-02T10:05:09.00012+00:00\"");
    assert_eq!(styled(Style::Api, Shape::Timestamptz, &micros.to_be_bytes()), "\"2026-12-02T10:05:09+00:00\"");
}
