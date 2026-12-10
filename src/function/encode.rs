// Postgres binary values -> JSON bytes in one pass, no intermediate values; Postgres builds no JSON.
// `Style::Api` (routes): as `row_to_json` writes it: numbers as numbers, json/jsonb as is, times in UTC.
// `Style::Page` (PgWeb): integers beyond browser precision, and numeric, as text; json as its text.

use std::io::Write;

use tokio_postgres::types::{FromSql, Kind, Type};
use tokio_postgres::Row;

// 2^53 - 1: largest integer JSON.parse keeps exactly.
const INT_SAFE_MAX: i64 = 9_007_199_254_740_991;
const DAYS_FROM_1970_TO_2000: i64 = 10_957;
const SECONDS_PER_DAY: i64 = 86_400;
const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_DAY: i64 = SECONDS_PER_DAY * MICROS_PER_SECOND;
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

    // After the first row (from `first_at`): room for the rest at its size and an eighth more, at most `bytes_max`, so an answer
    // grows once, not by doubling.
    pub fn reserve_rest(out: &mut Vec<u8>, first_at: usize, rows_left: usize, bytes_max: usize) {
        let rest = (out.len() - first_at + 1).saturating_mul(rows_left);
        out.reserve(rest.saturating_add(rest / 8).min(bytes_max));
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

// A written row's answer (object and users writes): the columns named, returned raw by the statement and written here as a
// read's rows are. Raw columns take about a third of the bytes `to_jsonb` text does (100 rows of 20 columns: 14 KB, not
// 41 KB), and a far database's link carries each byte.
pub struct Answered {
    names: Vec<String>,
    keys: Vec<Vec<u8>>,
}

impl Answered {
    pub fn new(names: Vec<String>) -> Answered {
        let keys = Writer::keys(&names);
        Answered { names, keys }
    }

    // the select list of the row read as `alias`; none named: one null, so each row still comes back (answered `{}`)
    pub fn selected(&self, alias: &str) -> String {
        if self.names.is_empty() {
            return "NULL::boolean".to_string();
        }
        self.names.iter().map(|name| format!("{alias}.\"{name}\"")).collect::<Vec<_>>().join(", ")
    }

    // the first row as an object, or every row in a list; columns after the named ones (an update's place in the list) are
    // not written. None: a column of a type that cannot be written
    pub fn rows(&self, found: &[Row], is_list: bool) -> Option<Vec<u8>> {
        let Some(first) = found.first() else { return Some(Vec::new()) };
        let writer = Writer::new(first.columns(), Style::Api)?;
        let mut answer = Vec::new();
        if !is_list {
            writer.row_keyed(&mut answer, first, &self.keys);
            return Some(answer);
        }
        answer.push(b'[');
        for (position, row) in found.iter().enumerate() {
            if position > 0 {
                answer.push(b',');
            }
            let before = answer.len();
            writer.row_keyed(&mut answer, row, &self.keys);
            if position == 0 {
                Writer::reserve_rest(&mut answer, before, found.len() - 1, usize::MAX);
            }
        }
        answer.push(b']');
        Some(answer)
    }
}

fn one(out: &mut Vec<u8>, style: Style, shape: Shape, raw: &[u8]) {
    match shape {
        Shape::Bool => out.extend_from_slice(if raw[0] != 0 { b"true" } else { b"false" }),
        Shape::Int2 => whole(out, style, i16::from_be_bytes(fixed(raw)) as i64),
        Shape::Int4 => whole(out, style, i32::from_be_bytes(fixed(raw)) as i64),
        Shape::Int8 => whole(out, style, i64::from_be_bytes(fixed(raw))),
        Shape::Oid => whole(out, style, u32::from_be_bytes(fixed(raw)) as i64),
        Shape::Float4 => {
            let value = f32::from_be_bytes(fixed(raw));
            float(out, style, f64::from(value), |out| shortest(out, value, f64::from(value)));
        }
        Shape::Float8 => {
            let value = f64::from_be_bytes(fixed(raw));
            float(out, style, value, |out| shortest(out, value, value));
        }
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
                days => {
                    if date(out, days as i64 + DAYS_FROM_1970_TO_2000) {
                        out.extend_from_slice(BC);
                    }
                }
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
                    let is_bc = date(out, micros.div_euclid(MICROS_PER_DAY) + DAYS_FROM_1970_TO_2000);
                    out.push(b'T');
                    time(out, style, micros.rem_euclid(MICROS_PER_DAY));
                    if matches!(shape, Shape::Timestamptz) {
                        out.extend_from_slice(b"+00:00");
                    }
                    if is_bc {
                        out.extend_from_slice(BC);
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

// Shortest round-trip digits, written in place; exponent for very large/small (1e20), which every JSON reader takes.
fn shortest<T: std::fmt::Display + std::fmt::LowerExp>(out: &mut Vec<u8>, value: T, size: f64) {
    let _ = if size == 0.0 || (1e-5..1e16).contains(&size.abs()) { write!(out, "{value}") } else { write!(out, "{value:e}") };
}

// No NaN/infinity in JSON: Page null, Api names them as Postgres does.
fn float(out: &mut Vec<u8>, style: Style, value: f64, digits: impl FnOnce(&mut Vec<u8>)) {
    if value.is_finite() {
        digits(out);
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

// UTC "YYYY-MM-DD HH:MM:SS" from Unix seconds (now: never BC).
pub fn utc_text(seconds: i64) -> String {
    let mut out = Vec::new();
    date(&mut out, seconds.div_euclid(SECONDS_PER_DAY));
    out.push(b' ');
    time(&mut out, Style::Page, seconds.rem_euclid(SECONDS_PER_DAY) * MICROS_PER_SECOND);
    String::from_utf8(out).expect("digits and punctuation")
}

// Postgres writes a year before 1 as its BC number, the mark after the whole value (`0044-03-15T10:00:00+00:00 BC`)
const BC: &[u8] = b" BC";

// From days since 1970-01-01 (Howard Hinnant's civil algorithm). True: the year is BC, the caller ends the value with `BC`.
fn date(out: &mut Vec<u8>, days: i64) -> bool {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    // astronomical year 0 is 1 BC
    let (shown, is_bc) = if year <= 0 { (1 - year, true) } else { (year, false) };
    // years past 9999 are rare: only they take the slow path
    if shown <= 9999 {
        digits(out, shown, 4);
    } else {
        let _ = write!(out, "{shown}");
    }
    out.push(b'-');
    digits(out, month, 2);
    out.push(b'-');
    digits(out, day, 2);
    is_bc
}

// Fraction only when non-zero: Page all six digits, Api trailing zeros trimmed as Postgres writes.
fn time(out: &mut Vec<u8>, style: Style, micros: i64) {
    let (seconds, fraction) = (micros / MICROS_PER_SECOND, micros % MICROS_PER_SECOND);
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
mod tests;
