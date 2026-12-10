// Whose row it is (`access` `owner_column`): a bigint column of the table holding the caller's id, or a path through `parent`
// links (`assignment_id.course_id.teacher_id`: the row's assignment's course's teacher). Each step but the last is a parent
// column of the table reached so far, joined on that parent's key (its primary key: indexed); the last a bigint column of the
// table reached. Checked at start (`resolve`); one condition for reads, group, export and the keyed writes (an EXISTS per row).
// `parent_owner` (/my create, update, import-create): a sent parent column must name a parent row that is the caller's by a path.

use crate::constant::{OWNER_ANY, OWNER_PATH_MARK, OWNER_PATH_PARENT_MAX};
use crate::postgres::schema::Schema;

#[derive(Clone, Debug, PartialEq)]
struct Hop {
    table: String,
    key: String,
    // the column read there: the next parent column, or (last) the one holding the caller's id
    column: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Owner {
    // as written: what a caller's `owner=` names
    pub name: String,
    // the row's own column: the caller's id, or the first parent's key
    column: String,
    hop: Vec<Hop>,
}

impl Owner {
    // the row read as `alias` is the caller's, whose id is at `place` (a bigint)
    pub fn condition(&self, alias: &str, place: &str) -> String {
        if self.hop.is_empty() {
            return format!("{alias}.\"{}\" = {place}", self.column);
        }
        let (mut from, mut joined) = (Vec::new(), Vec::new());
        let (mut previous, mut column) = (alias.to_string(), self.column.as_str());
        for (position, hop) in self.hop.iter().enumerate() {
            // own aliases per row alias: an owner inside a relation's subquery never shadows the row's
            let name = format!("{alias}_p{}", position + 1);
            from.push(format!("\"{}\" {name}", hop.table));
            joined.push(format!("{name}.\"{}\" = {previous}.\"{column}\"", hop.key));
            (previous, column) = (name, hop.column.as_str());
        }
        format!("EXISTS (SELECT 1 FROM {} WHERE {} AND {previous}.\"{column}\" = {place})", from.join(", "), joined.join(" AND "))
    }
}

// `written` on `table`; the error says why after `owner column '<written>'`
pub fn resolve(schema: &Schema, table: &str, written: &str) -> Result<Owner, String> {
    if written == OWNER_ANY {
        return Err(format!("is the word a read sends for every owner (owner={OWNER_ANY}): rename the column"));
    }
    let steps: Vec<&str> = written.split(OWNER_PATH_MARK).collect();
    if steps.len() > OWNER_PATH_PARENT_MAX + 1 {
        return Err(format!("goes through {} parents: at most {OWNER_PATH_PARENT_MAX}", steps.len() - 1));
    }
    if steps.iter().any(|step| step.is_empty()) {
        return Err(format!("has an empty step: columns joined by '{OWNER_PATH_MARK}'"));
    }
    let (mut at, mut hop) = (table.to_string(), Vec::new());
    let Some((last, parents)) = steps.split_last() else { return Err("names no column".to_string()) };
    for step in parents {
        let found = schema.table.get(at.as_str()).and_then(|known| known.parent.iter().find(|parent| parent.column == *step));
        let Some(parent) = found else { return Err(format!("'{step}' is not a parent column of table '{at}' (a step before the last is one, as schema.json's parent writes it)")) };
        let key = schema.table.get(parent.table.as_str()).and_then(|other| other.primary_key.first()).cloned().unwrap_or_default();
        hop.push(Hop { table: parent.table.clone(), key, column: String::new() });
        at = parent.table.clone();
    }
    let is_bigint = schema.table.get(at.as_str()).is_some_and(|known| known.column.iter().any(|column| column.name == *last && column.datatype == crate::constant::USER_ID_DATATYPE));
    if !is_bigint {
        return Err(if hop.is_empty() { "is not a bigint column of the table".to_string() } else { format!("'{last}' is not a bigint column of table '{at}'") });
    }
    // each hop reads the next step there, the last hop the caller's column
    let mut columns = steps[1..].iter();
    for hop in &mut hop {
        hop.column = columns.next().map(|step| step.to_string()).unwrap_or_default();
    }
    Ok(Owner { name: written.to_string(), column: steps[0].to_string(), hop })
}

// `parent_owner` `{"course_id": "teacher_id"}`: a sent `course_id` names a row of its parent table that is the caller's by the path
#[derive(Clone, Debug, PartialEq)]
pub struct ParentOwner {
    pub column: String,
    pub table: String,
    key: String,
    owner: Owner,
}

impl ParentOwner {
    // the sent row read as `alias` names no parent (null) or one that is the caller's. A scalar subquery on the key: one probe
    // per sent row (an EXISTS here is planned as a hash of all the caller's parent rows: every one read for one sent)
    pub fn condition(&self, alias: &str, place: &str) -> String {
        let parent = format!("{alias}_q");
        format!("({alias}.\"{}\" IS NULL OR coalesce((SELECT true FROM \"{}\" {parent} WHERE {parent}.\"{}\" = {alias}.\"{}\" AND {}), false))", self.column, self.table, self.key, self.column, self.owner.condition(&parent, place))
    }
}

// `column` of `table` and the path from its parent table; the error says why after `parent_owner '<column>'`
pub fn resolve_parent(schema: &Schema, table: &str, column: &str, path: &str) -> Result<ParentOwner, String> {
    let Some(parent) = schema.table.get(table).and_then(|known| known.parent.iter().find(|parent| parent.column == column)) else {
        return Err(format!("is not a parent column of table '{table}'"));
    };
    let owner = resolve(schema, &parent.table, path).map_err(|why| format!("'{path}' on table '{}' {why}", parent.table))?;
    let key = schema.table.get(parent.table.as_str()).and_then(|other| other.primary_key.first()).cloned().unwrap_or_default();
    Ok(ParentOwner { column: column.to_string(), table: parent.table.clone(), key, owner })
}

// The owner tests' tables, shared with `access`'s: a school, course <- assignment <- submission <- grade <- mark (each a parent of
// the next), and a reservation with no parent
#[cfg(test)]
pub fn school() -> Schema {
    let table = |columns: &[(&str, &str)], parent: Option<(&str, &str)>| {
        let columns: Vec<String> = [("id", "bigint")].iter().chain(columns).map(|(name, datatype)| format!(r#"{{"name": "{name}", "datatype": "{datatype}"{}}}"#, if *name == "id" { r#", "is_not_null": true"# } else { "" })).collect();
        let (index, parent) = parent.map_or((String::new(), String::new()), |(column, table)| (format!(r#"{{"method": "btree", "on": "{column}"}}"#), format!(r#"{{"column": "{column}", "table": "{table}"}}"#)));
        format!(r#"{{"column": [{}], "primary_key": ["id"], "index": [{index}], "parent": [{parent}]}}"#, columns.join(", "))
    };
    let text = format!(
        r#"{{"table": {{"course": {}, "assignment": {}, "submission": {}, "grade": {}, "mark": {}, "reservation": {}}}}}"#,
        table(&[("teacher_id", "bigint"), ("created_by_id", "bigint"), ("title", "text")], None),
        table(&[("course_id", "bigint"), ("created_by_id", "bigint"), ("title", "text")], Some(("course_id", "course"))),
        table(&[("assignment_id", "bigint"), ("created_by_id", "bigint"), ("score", "integer")], Some(("assignment_id", "assignment"))),
        table(&[("submission_id", "bigint")], Some(("submission_id", "submission"))),
        table(&[("grade_id", "bigint")], Some(("grade_id", "grade"))),
        table(&[("created_by_id", "bigint"), ("room_id", "bigint"), ("note", "text")], None),
    );
    crate::postgres::schema::read(&text).expect("the schema is accepted")
}

#[cfg(test)]
mod tests {
    use super::*;

    // A path is one EXISTS joining each parent on its key; a plain column a comparison.
    #[test]
    fn an_owner_path_joins_each_parent_on_its_key() {
        let schema = school();
        assert_eq!(resolve(&schema, "submission", "created_by_id").unwrap().condition("t", "$1"), r#"t."created_by_id" = $1"#);
        let path = resolve(&schema, "submission", "assignment_id.course_id.teacher_id").unwrap();
        assert_eq!(path.condition("t", "$1"), r#"EXISTS (SELECT 1 FROM "assignment" t_p1, "course" t_p2 WHERE t_p1."id" = t."assignment_id" AND t_p2."id" = t_p1."course_id" AND t_p2."teacher_id" = $1)"#);
        assert!(resolve(&schema, "grade", "submission_id.assignment_id.course_id.teacher_id").is_ok());
        assert_eq!(resolve(&schema, "mark", "grade_id.submission_id.assignment_id.course_id.teacher_id").unwrap_err(), format!("goes through 4 parents: at most {OWNER_PATH_PARENT_MAX}"));
        assert_eq!(resolve(&schema, "submission", "assignment_id..teacher_id").unwrap_err(), "has an empty step: columns joined by '.'");
        assert_eq!(resolve(&schema, "submission", "created_by_id.teacher_id").unwrap_err(), "'created_by_id' is not a parent column of table 'submission' (a step before the last is one, as schema.json's parent writes it)");
        assert_eq!(resolve(&schema, "submission", "assignment_id.title").unwrap_err(), "'title' is not a bigint column of table 'assignment'");
        assert_eq!(resolve(&schema, "submission", "nothing").unwrap_err(), "is not a bigint column of the table");
        assert_eq!(resolve(&schema, "submission", "any").unwrap_err(), "is the word a read sends for every owner (owner=any): rename the column");
        // a sent parent names a row of the caller's, or none
        let parent = resolve_parent(&schema, "assignment", "course_id", "teacher_id").unwrap();
        assert_eq!(parent.condition("r", "$2::bigint"), r#"(r."course_id" IS NULL OR coalesce((SELECT true FROM "course" r_q WHERE r_q."id" = r."course_id" AND r_q."teacher_id" = $2::bigint), false))"#);
        assert_eq!(resolve_parent(&schema, "assignment", "id", "teacher_id").unwrap_err(), "is not a parent column of table 'assignment'");
        assert_eq!(resolve_parent(&schema, "submission", "assignment_id", "teacher_id").unwrap_err(), "'teacher_id' on table 'assignment' is not a bigint column of the table");
    }
}
