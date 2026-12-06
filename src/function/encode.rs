// Postgres binary values -> JSON bytes in one pass, no intermediate values; Postgres builds no JSON.
// `Style::Api` (routes): as `row_to_json` writes it: numbers as numbers, json/jsonb as is, times in UTC.
// `Style::Page` (PgWeb): integers beyond browser precision, and numeric, as text; json as its text.

use std::io::Write;

use tokio_postgres::types::{FromSql, Kind, Type};
use tokio_postgres::Row;

// 2^53 - 1: largest integer JSON.parse keeps exactly.
const INT_SAFE_MAX: i64 = 9_007_199_254_740_991;
const DAYS_FROM_1970_TO_2000: i64 = 10_957;
const MICROS_PER_DAY: i64 = 86_400_000_000;
const NUMERIC_NEGATIVE: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_INFINITY: u16 = 0xD000;
const NUMERIC_NEGATIVE_INFINITY: u16 = 0xF000;

// None: NULL.
pub struct Raw<'a>(pub Option<&'a [u8]>);

impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Raw<'a>, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Raw(Some(raw)))
    }

    fn from_sql_null(_: &Type) -> Result<Raw<'a>, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Raw(None))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Api,
    Page,
}

#[derive(Clone, Copy)]
enum Shape {
    Bool,
    Int2,
    Int4,
    Int8,
    Oid,
    Float4,
    Float8,
    Numeric,
    Text,
    Char,
    Json,
    Jsonb,
    Uuid,
    Bytea,
    Date,
    Time,
    Timestamp,
    Timestamptz,
}

#[derive(Clone, Copy)]
enum Column {
    One(Shape),
    Array(Shape),
}

fn shape(type_: &Type) -> Option<Shape> {
    match type_.kind() {
        Kind::Enum(_) => return Some(Shape::Text),
        Kind::Domain(inner) => return shape(inner),
        Kind::Simple => {}
        _ => return None,
    }
    Some(match *type_ {
        Type::BOOL => Shape::Bool,
        Type::INT2 => Shape::Int2,
        Type::INT4 => Shape::Int4,
        Type::INT8 => Shape::Int8,
        Type::OID => Shape::Oid,
        Type::FLOAT4 => Shape::Float4,
        Type::FLOAT8 => Shape::Float8,
        Type::NUMERIC => Shape::Numeric,
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN | Type::XML => Shape::Text,
        Type::JSON => Shape::Json,
        Type::CHAR => Shape::Char,
        Type::JSONB => Shape::Jsonb,
        Type::UUID => Shape::Uuid,
        Type::BYTEA => Shape::Bytea,
        Type::DATE => Shape::Date,
        Type::TIME => Shape::Time,
        Type::TIMESTAMP => Shape::Timestamp,
        Type::TIMESTAMPTZ => Shape::Timestamptz,
        _ => return None,
    })
}

// Any other type is cast to text in SQL before it gets here.
pub fn is_known(type_: &Type) -> bool {
    column(type_).is_some()
}

fn column(type_: &Type) -> Option<Column> {
    match type_.kind() {
        Kind::Array(inner) => shape(inner).map(Column::Array),
        _ => shape(type_).map(Column::One),
    }
}

// Per-result column setup done once; rows written with no lookup.
pub struct Writer {
    columns: Vec<Column>,
    style: Style,
}

impl Writer {
    // None: a column type it cannot write.
    pub fn new(columns: &[tokio_postgres::Column], style: Style) -> Option<Writer> {
        columns.iter().map(|one| column(one.type_())).collect::<Option<Vec<Column>>>().map(|columns| Writer { columns, style })
    }

    pub fn cell(&self, out: &mut Vec<u8>, row: &Row, index: usize) {
        match (row.get::<_, Raw>(index).0, self.columns[index]) {
            (None, _) => out.extend_from_slice(b"null"),
            (Some(raw), Column::One(shape)) => one(out, self.style, shape, raw),
            (Some(raw), Column::Array(shape)) => array(out, self.style, shape, raw),
        }
    }

    pub fn row_array(&self, out: &mut Vec<u8>, row: &Row, count: usize) {
        out.push(b'[');
        for index in 0..count {
            if index > 0 {
                out.push(b',');
            }
            self.cell(out, row, index);
        }
        out.push(b']');
    }

    // `"name":` built once per result.
    pub fn keys(names: &[String]) -> Vec<Vec<u8>> {
        names
            .iter()
            .map(|name| {
                let mut key = Vec::with_capacity(name.len() + 3);
                string(&mut key, name.as_bytes());
                key.push(b':');
                key
            })
            .collect()
    }

    pub fn row_keyed(&self, out: &mut Vec<u8>, row: &Row, keys: &[Vec<u8>]) {
        out.push(b'{');
        for (index, key) in keys.iter().enumerate() {
            if index > 0 {
                out.push(b',');
            }
            out.extend_from_slice(key);
            self.cell(out, row, index);
        }
        out.push(b'}');
    }

    pub fn row_object(&self, out: &mut Vec<u8>, row: &Row, names: &[String]) {
        out.push(b'{');
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                out.push(b',');
            }
            string(out, name.as_bytes());
            out.push(b':');
            self.cell(out, row, index);
        }
        out.push(b'}');
    }
}

fn one(out: &mut Vec<u8>, style: Style, shape: Shape, raw: &[u8]) {
    match shape {
        Shape::Bool => out.extend_from_slice(if raw[0] != 0 { b"true" } else { b"false" }),
        Shape::Int2 => whole(out, style, i16::from_be_bytes(fixed(raw)) as i64),
        Shape::Int4 => whole(out, style, i32::from_be_bytes(fixed(raw)) as i64),
        Shape::Int8 => whole(out, style, i64::from_be_bytes(fixed(raw))),
        Shape::Oid => whole(out, style, u32::from_be_bytes(fixed(raw)) as i64),
        Shape::Float4 => float(out, style, f32::from_be_bytes(fixed(raw)) as f64, shortest(f32::from_be_bytes(fixed(raw)), f32::from_be_bytes(fixed(raw)) as f64)),
        Shape::Float8 => float(out, style, f64::from_be_bytes(fixed(raw)), shortest(f64::from_be_bytes(fixed(raw)), f64::from_be_bytes(fixed(raw)))),
        Shape::Numeric => numeric(out, style, raw),
        Shape::Text => string(out, raw),
        Shape::Char => string(out, &raw[..1]),
        // jsonb: a version byte then text; Api passes it as is, Page shows the text
        Shape::Json if style == Style::Api => out.extend_from_slice(raw),
        Shape::Jsonb if style == Style::Api => out.extend_from_slice(&raw[1..]),
        Shape::Json => string(out, raw),
        Shape::Jsonb => string(out, &raw[1..]),
        Shape::Uuid => uuid(out, raw),
        Shape::Bytea => {
            out.extend_from_slice(b"\"\\\\x");
            hex(out, raw);
            out.push(b'"');
        }
        Shape::Date => {
            out.push(b'"');
            match i32::from_be_bytes(fixed(raw)) {
                i32::MAX => out.extend_from_slice(b"infinity"),
                i32::MIN => out.extend_from_slice(b"-infinity"),
                days => date(out, days as i64 + DAYS_FROM_1970_TO_2000),
            }
            out.push(b'"');
        }
        Shape::Time => {
            out.push(b'"');
            time(out, style, i64::from_be_bytes(fixed(raw)));
            out.push(b'"');
        }
        Shape::Timestamp | Shape::Timestamptz => {
            out.push(b'"');
            match i64::from_be_bytes(fixed(raw)) {
                i64::MAX => out.extend_from_slice(b"infinity"),
                i64::MIN => out.extend_from_slice(b"-infinity"),
                micros => {
                    date(out, micros.div_euclid(MICROS_PER_DAY) + DAYS_FROM_1970_TO_2000);
                    out.push(b'T');
                    time(out, style, micros.rem_euclid(MICROS_PER_DAY));
                    if matches!(shape, Shape::Timestamptz) {
                        out.extend_from_slice(b"+00:00");
                    }
                }
            }
            out.push(b'"');
        }
    }
}

fn fixed<const N: usize>(raw: &[u8]) -> [u8; N] {
    raw[..N].try_into().expect("the server sends a fixed-size value at its size")
}

fn whole(out: &mut Vec<u8>, style: Style, value: i64) {
    let is_safe = style == Style::Api || (-INT_SAFE_MAX..=INT_SAFE_MAX).contains(&value);
    if !is_safe {
        out.push(b'"');
    }
    let mut digits = [0u8; 20];
    let mut position = digits.len();
    let mut rest = value.unsigned_abs();
    loop {
        position -= 1;
        digits[position] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if value < 0 {
        out.push(b'-');
    }
    out.extend_from_slice(&digits[position..]);
    if !is_safe {
        out.push(b'"');
    }
}

// Shortest round-trip digits; exponent for very large/small (1e20), which every JSON reader takes.
fn shortest<T: std::fmt::Display + std::fmt::LowerExp>(value: T, size: f64) -> String {
    if size == 0.0 || (1e-5..1e16).contains(&size.abs()) {
        value.to_string()
    } else {
        format!("{value:e}")
    }
}

// No NaN/infinity in JSON: Page null, Api names them as Postgres does.
fn float(out: &mut Vec<u8>, style: Style, value: f64, text: String) {
    if value.is_finite() {
        out.extend_from_slice(text.as_bytes());
    } else if style == Style::Page {
        out.extend_from_slice(b"null");
    } else {
        out.extend_from_slice(if value.is_nan() { b"\"NaN\"" as &[u8] } else if value > 0.0 { b"\"Infinity\"" } else { b"\"-Infinity\"" });
    }
}

// Exact decimal: Page quoted (browser would round), Api a number with every digit, non-numbers named.
// Wire: base-10000 digit groups with the first group's weight.
fn numeric(out: &mut Vec<u8>, style: Style, raw: &[u8]) {
    let field = |index: usize| u16::from_be_bytes([raw[index * 2], raw[index * 2 + 1]]);
    let (count, weight, sign, scale) = (field(0) as usize, field(1) as i16 as i64, field(2), field(3) as usize);
    let is_quoted = style == Style::Page || matches!(sign, NUMERIC_NAN | NUMERIC_INFINITY | NUMERIC_NEGATIVE_INFINITY);
    if is_quoted {
        out.push(b'"');
    }
    match sign {
        NUMERIC_NAN => out.extend_from_slice(b"NaN"),
        NUMERIC_INFINITY => out.extend_from_slice(b"Infinity"),
        NUMERIC_NEGATIVE_INFINITY => out.extend_from_slice(b"-Infinity"),
        _ => {
            if sign == NUMERIC_NEGATIVE {
                out.push(b'-');
            }
            let group = |position: i64| if position >= 0 && (position as usize) < count { field(4 + position as usize) } else { 0 };
            if weight < 0 {
                out.push(b'0');
            } else {
                let _ = write!(out, "{}", group(0));
                for position in 1..=weight {
                    let _ = write!(out, "{:04}", group(position));
                }
            }
            if scale > 0 {
                out.push(b'.');
                let start = out.len();
                let mut position = weight + 1;
                while out.len() - start < scale {
                    let _ = write!(out, "{:04}", group(position));
                    position += 1;
                }
                out.truncate(start + scale);
            }
        }
    }
    if is_quoted {
        out.push(b'"');
    }
}

// Runs needing no escape copied whole.
pub fn string(out: &mut Vec<u8>, text: &[u8]) {
    out.push(b'"');
    let mut rest = text;
    while let Some(index) = rest.iter().position(|byte| ESCAPED[usize::from(*byte)]) {
        out.extend_from_slice(&rest[..index]);
        match rest[index] {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            byte => {
                let _ = write!(out, "\\u{byte:04x}");
            }
        }
        rest = &rest[index + 1..];
    }
    out.extend_from_slice(rest);
    out.push(b'"');
}

// Quote, backslash, control characters.
const ESCAPED: [bool; 256] = {
    let mut escaped = [false; 256];
    let mut byte = 0;
    while byte < 0x20 {
        escaped[byte] = true;
        byte += 1;
    }
    escaped[b'"' as usize] = true;
    escaped[b'\\' as usize] = true;
    escaped
};

fn hex(out: &mut Vec<u8>, raw: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in raw {
        out.push(DIGITS[(byte >> 4) as usize]);
        out.push(DIGITS[(byte & 0x0f) as usize]);
    }
}

fn uuid(out: &mut Vec<u8>, raw: &[u8]) {
    out.push(b'"');
    for (index, part) in [&raw[0..4], &raw[4..6], &raw[6..8], &raw[8..10], &raw[10..16]].into_iter().enumerate() {
        if index > 0 {
            out.push(b'-');
        }
        hex(out, part);
    }
    out.push(b'"');
}

// UTC "YYYY-MM-DD HH:MM:SS" from Unix seconds.
pub fn utc_text(seconds: i64) -> String {
    let mut out = Vec::new();
    date(&mut out, seconds.div_euclid(86_400));
    out.push(b' ');
    time(&mut out, Style::Page, seconds.rem_euclid(86_400) * 1_000_000);
    String::from_utf8(out).expect("digits and punctuation")
}

// From days since 1970-01-01 (Howard Hinnant's civil algorithm).
fn date(out: &mut Vec<u8>, days: i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    // years outside 0..=9999 are rare: only they take the slow path
    if (0..=9999).contains(&year) {
        digits(out, year, 4);
    } else {
        let _ = write!(out, "{year:04}");
    }
    out.push(b'-');
    digits(out, month, 2);
    out.push(b'-');
    digits(out, day, 2);
}

// Fraction only when non-zero: Page all six digits, Api trailing zeros trimmed as Postgres writes.
fn time(out: &mut Vec<u8>, style: Style, micros: i64) {
    let (seconds, fraction) = (micros / 1_000_000, micros % 1_000_000);
    digits(out, seconds / 3600, 2);
    out.push(b':');
    digits(out, seconds / 60 % 60, 2);
    out.push(b':');
    digits(out, seconds % 60, 2);
    if fraction != 0 {
        out.push(b'.');
        digits(out, fraction, 6);
        while style == Style::Api && out.last() == Some(&b'0') {
            out.pop();
        }
    }
}

// Non-negative, zero-padded to `width`.
fn digits(out: &mut Vec<u8>, value: i64, width: usize) {
    let start = out.len();
    out.resize(start + width, b'0');
    let mut rest = value;
    for place in out[start..].iter_mut().rev() {
        *place = b'0' + (rest % 10) as u8;
        rest /= 10;
    }
}

// Nested JSON lists. Wire: dimension count, each size, then elements with length (-1 NULL).
fn array(out: &mut Vec<u8>, style: Style, shape: Shape, raw: &[u8]) {
    let number = |position: usize| i32::from_be_bytes(fixed(&raw[position..]));
    let dimensions = number(0) as usize;
    if dimensions == 0 {
        out.extend_from_slice(b"[]");
        return;
    }
    let sizes: Vec<usize> = (0..dimensions).map(|index| number(12 + index * 8) as usize).collect();
    let mut position = 12 + dimensions * 8;
    array_level(out, style, shape, raw, &sizes, &mut position);
}

fn array_level(out: &mut Vec<u8>, style: Style, shape: Shape, raw: &[u8], sizes: &[usize], position: &mut usize) {
    out.push(b'[');
    for index in 0..sizes[0] {
        if index > 0 {
            out.push(b',');
        }
        if sizes.len() > 1 {
            array_level(out, style, shape, raw, &sizes[1..], position);
            continue;
        }
        let length = i32::from_be_bytes(fixed(&raw[*position..]));
        *position += 4;
        if length < 0 {
            out.extend_from_slice(b"null");
        } else {
            one(out, style, shape, &raw[*position..*position + length as usize]);
            *position += length as usize;
        }
    }
    out.push(b']');
}

#[cfg(test)]
mod tests {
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

}
