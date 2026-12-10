// PgWeb's catalog and table-detail queries; PgWeb only. Values sent in the type each query casts to.

// `$1` of a catalog query
pub enum Argument {
    Text(&'static str),
    Texts(&'static [&'static str]),
    Flag(bool),
    Null,
}

// one public-schema list: `kind`, query, argument
pub struct Catalog {
    pub kind: &'static str,
    pub sql: &'static str,
    pub argument: Option<Argument>,
}

// `part`, query, and whether it takes schema and table as text (`$1`, `$2`) instead of `$1::text::regclass`
pub struct Detail {
    pub part: &'static str,
    pub sql: &'static str,
    pub is_by_name: bool,
}

// one query per list (some share one, told apart by argument)
pub const CATALOG_TABLES: &str = r#"SELECT n.nspname AS schema, c.relname AS name, $1::text AS type, pg_get_userbyid(c.relowner) AS owner, (SELECT count(*) FROM pg_attribute a WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped) AS columns,
(SELECT count(*) FROM pg_index i WHERE i.indrelid=c.oid) AS indexes,
(SELECT count(*) FROM pg_constraint con WHERE con.conrelid=c.oid) AS constraints,
(SELECT count(*) FROM pg_trigger t WHERE t.tgrelid=c.oid AND NOT t.tgisinternal) AS triggers,
(SELECT count(*) FROM pg_policy p WHERE p.polrelid=c.oid) AS policies,
CASE WHEN c.relkind IN ('r','p','m') THEN to_char((pg_total_relation_size(c.oid))/1048576.0, CASE WHEN (pg_total_relation_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' ELSE '—' END AS size,
c.reltuples::bigint AS estimated_rows
FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
WHERE n.nspname='public' AND c.relkind IN ('r','p') AND NOT c.relispartition
AND (c.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY c.relname"#;

pub const CATALOG_VIEWS: &str = r#"SELECT n.nspname AS schema, c.relname AS name, $1::text AS type, pg_get_userbyid(c.relowner) AS owner,
CASE WHEN c.relkind IN ('r','p','m') THEN to_char((pg_total_relation_size(c.oid))/1048576.0, CASE WHEN (pg_total_relation_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' ELSE '—' END AS size,
c.reltuples::bigint AS estimated_rows
FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
WHERE n.nspname='public' AND c.relkind IN ('v') AND NOT c.relispartition
AND (c.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY c.relname"#;

pub const CATALOG_MATERIALIZED_VIEWS: &str = r#"SELECT n.nspname AS schema, c.relname AS name, $1::text AS type, pg_get_userbyid(c.relowner) AS owner,
CASE WHEN c.relkind IN ('r','p','m') THEN to_char((pg_total_relation_size(c.oid))/1048576.0, CASE WHEN (pg_total_relation_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' ELSE '—' END AS size,
c.reltuples::bigint AS estimated_rows
FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
WHERE n.nspname='public' AND c.relkind IN ('m') AND NOT c.relispartition
AND (c.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY c.relname"#;

pub const CATALOG_COLUMNS: &str = r#"SELECT n.nspname AS schema, c.relname AS table_name, a.attnum AS position, a.attname AS name,
format_type(a.atttypid,a.atttypmod) AS type, NOT a.attnotnull AS nullable,
pg_get_expr(ad.adbin,ad.adrelid) AS default_value,
CASE a.attidentity WHEN 'a' THEN 'Identity always' WHEN 'd' THEN 'Identity by default'
ELSE CASE WHEN a.attgenerated<>'' THEN pg_get_expr(ad.adbin,ad.adrelid) END END AS generated
FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN pg_namespace n ON n.oid=c.relnamespace
LEFT JOIN pg_attrdef ad ON ad.adrelid=a.attrelid AND ad.adnum=a.attnum
WHERE n.nspname='public' AND c.relkind IN ('r','p') AND NOT c.relispartition
AND a.attnum>0 AND NOT a.attisdropped
AND (c.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY c.relname,a.attnum"#;

pub const CATALOG_INDEXES: &str = r#"SELECT n.nspname AS schema, i.relname AS name, t.relname AS table_name,
am.amname AS method, x.indisunique AS unique, x.indisprimary AS primary,
to_char((pg_relation_size(i.oid))/1048576.0, CASE WHEN (pg_relation_size(i.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS size, pg_get_indexdef(i.oid) AS definition
FROM pg_index x JOIN pg_class i ON i.oid=x.indexrelid JOIN pg_class t ON t.oid=x.indrelid
JOIN pg_namespace n ON n.oid=i.relnamespace JOIN pg_am am ON am.oid=i.relam
WHERE n.nspname='public' AND (i.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e') ORDER BY i.relname"#;

pub const CATALOG_CONSTRAINTS: &str = r#"SELECT n.nspname AS schema, c.relname AS table_name, con.conname AS name,
CASE con.contype WHEN 'p' THEN 'Primary key' WHEN 'f' THEN 'Foreign key'
WHEN 'u' THEN 'Unique' WHEN 'c' THEN 'Check' WHEN 'x' THEN 'Exclusion'
ELSE con.contype::text END AS type,
COALESCE((SELECT string_agg(a.attname, ', ' ORDER BY k.ord)
FROM unnest(con.conkey) WITH ORDINALITY k(attnum,ord)
JOIN pg_attribute a ON a.attrelid=con.conrelid AND a.attnum=k.attnum),'') AS columns,
CASE WHEN con.confrelid<>0 THEN con.confrelid::regclass::text END AS "references",
con.convalidated AS validated, pg_get_constraintdef(con.oid,true) AS definition
FROM pg_constraint con JOIN pg_class c ON c.oid=con.conrelid JOIN pg_namespace n ON n.oid=c.relnamespace
WHERE n.nspname='public' AND ($1::text IS NULL OR con.contype::text=$1)
AND (c.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY c.relname,con.conname"#;

pub const CATALOG_POLICIES: &str = r#"SELECT schemaname AS schema, tablename AS table_name, policyname AS name,
CASE WHEN permissive='PERMISSIVE' THEN 'Permissive' ELSE 'Restrictive' END AS mode,
cmd AS command, COALESCE(array_to_string(roles,', '),'') AS roles,
qual AS using_expression, with_check AS check_expression
FROM pg_policies p WHERE p.schemaname='public'
AND (format('%I.%I',p.schemaname,p.tablename)::regclass::oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY tablename,policyname"#;

pub const CATALOG_SEQUENCES: &str = r#"SELECT schemaname AS schema, sequencename AS name, sequenceowner AS owner, data_type,
start_value, min_value, max_value, increment_by, cycle
FROM pg_sequences WHERE schemaname='public' ORDER BY sequencename"#;

pub const CATALOG_FUNCTIONS: &str = r#"SELECT n.nspname AS schema, p.proname AS name, pg_get_userbyid(p.proowner) AS owner,
CASE p.prokind WHEN 'p' THEN 'Procedure' WHEN 'w' THEN 'Window function' ELSE 'Function' END AS type,
pg_get_function_identity_arguments(p.oid) AS arguments,
pg_get_function_result(p.oid) AS result, l.lanname AS language,
pg_get_functiondef(p.oid) AS definition
FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace JOIN pg_language l ON l.oid=p.prolang
WHERE n.nspname='public' AND p.prokind::text = ANY($1::text[])
AND (p.oid, 'pg_proc'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e')
ORDER BY p.proname, pg_get_function_identity_arguments(p.oid)"#;

pub const CATALOG_TRIGGERS: &str = r#"SELECT n.nspname AS schema, c.relname AS table_name, t.tgname AS name,
CASE t.tgenabled WHEN 'D' THEN 'Disabled' WHEN 'R' THEN 'Replica' WHEN 'A' THEN 'Always' ELSE 'Enabled' END AS enabled,
p.proname AS function, pg_get_triggerdef(t.oid) AS definition
FROM pg_trigger t JOIN pg_class c ON c.oid=t.tgrelid JOIN pg_namespace n ON n.oid=c.relnamespace
JOIN pg_proc p ON p.oid=t.tgfoid WHERE n.nspname='public' AND t.tgisinternal=$1
AND ($1 OR (t.oid, 'pg_trigger'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype='e'))
ORDER BY c.relname,t.tgname"#;

pub const CATALOG_EXTENSIONS: &str = r#"SELECT e.extname AS name, e.extversion AS version, n.nspname AS schema,
pg_get_userbyid(e.extowner) AS owner, obj_description(e.oid,'pg_extension') AS description
FROM pg_extension e JOIN pg_namespace n ON n.oid=e.extnamespace ORDER BY e.extname"#;

pub const CATALOG_EXTENSION_RELATIONS: &str = r#"SELECT e.extname AS extension, n.nspname AS schema, c.relname AS name,
CASE c.relkind WHEN 'r' THEN 'Table' WHEN 'p' THEN 'Partitioned table' WHEN 'v' THEN 'View'
WHEN 'm' THEN 'Materialized view' WHEN 'i' THEN 'Index' WHEN 'S' THEN 'Sequence' ELSE c.relkind::text END AS type
FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
JOIN pg_depend d ON d.objid=c.oid AND d.classid='pg_class'::regclass AND d.deptype='e'
JOIN pg_extension e ON e.oid=d.refobjid WHERE n.nspname='public' ORDER BY e.extname,c.relname"#;

pub const CATALOG_EXTENSION_ROUTINES: &str = r#"SELECT e.extname AS extension, n.nspname AS schema, p.proname AS name,
CASE p.prokind WHEN 'p' THEN 'Procedure' WHEN 'w' THEN 'Window function' ELSE 'Function' END AS type,
pg_get_function_identity_arguments(p.oid) AS arguments, l.lanname AS language
FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace JOIN pg_language l ON l.oid=p.prolang
JOIN pg_depend d ON d.objid=p.oid AND d.classid='pg_proc'::regclass AND d.deptype='e'
JOIN pg_extension e ON e.oid=d.refobjid WHERE n.nspname='public' ORDER BY e.extname,p.proname"#;

pub const CATALOG: [Catalog; 18] = [
    Catalog { kind: "tables", sql: CATALOG_TABLES, argument: Some(Argument::Text("Table")) },
    Catalog { kind: "views", sql: CATALOG_VIEWS, argument: Some(Argument::Text("View")) },
    Catalog { kind: "materialized_views", sql: CATALOG_MATERIALIZED_VIEWS, argument: Some(Argument::Text("Materialized view")) },
    Catalog { kind: "columns", sql: CATALOG_COLUMNS, argument: None },
    Catalog { kind: "indexes", sql: CATALOG_INDEXES, argument: None },
    Catalog { kind: "constraints", sql: CATALOG_CONSTRAINTS, argument: Some(Argument::Null) },
    Catalog { kind: "primary_keys", sql: CATALOG_CONSTRAINTS, argument: Some(Argument::Text("p")) },
    Catalog { kind: "foreign_keys", sql: CATALOG_CONSTRAINTS, argument: Some(Argument::Text("f")) },
    Catalog { kind: "unique_constraints", sql: CATALOG_CONSTRAINTS, argument: Some(Argument::Text("u")) },
    Catalog { kind: "policies", sql: CATALOG_POLICIES, argument: None },
    Catalog { kind: "sequences", sql: CATALOG_SEQUENCES, argument: None },
    Catalog { kind: "functions", sql: CATALOG_FUNCTIONS, argument: Some(Argument::Texts(&["f", "w"])) },
    Catalog { kind: "procedures", sql: CATALOG_FUNCTIONS, argument: Some(Argument::Texts(&["p"])) },
    Catalog { kind: "triggers", sql: CATALOG_TRIGGERS, argument: Some(Argument::Flag(false)) },
    Catalog { kind: "internal_triggers", sql: CATALOG_TRIGGERS, argument: Some(Argument::Flag(true)) },
    Catalog { kind: "extensions", sql: CATALOG_EXTENSIONS, argument: None },
    Catalog { kind: "extension_relations", sql: CATALOG_EXTENSION_RELATIONS, argument: None },
    Catalog { kind: "extension_routines", sql: CATALOG_EXTENSION_ROUTINES, argument: None },
];

// one query per detail part
pub const DETAIL_OVERVIEW: &str = r#"SELECT n.nspname AS schema, pg_get_userbyid(c.relowner) AS owner,
CASE c.relkind WHEN 'r' THEN 'Table' WHEN 'p' THEN 'Partitioned table'
WHEN 'v' THEN 'View' WHEN 'm' THEN 'Materialized view' WHEN 'f' THEN 'Foreign table'
ELSE c.relkind::text END AS kind,
c.reltuples::bigint AS estimated_rows,
to_char((pg_table_size(c.oid))/1048576.0, CASE WHEN (pg_table_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS table_size,
to_char((pg_indexes_size(c.oid))/1048576.0, CASE WHEN (pg_indexes_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS index_size,
to_char((pg_total_relation_size(c.oid))/1048576.0, CASE WHEN (pg_total_relation_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS total_size,
COALESCE(ts.spcname, 'pg_default') AS tablespace,
CASE c.relpersistence WHEN 'p' THEN 'Permanent' WHEN 'u' THEN 'Unlogged' WHEN 't' THEN 'Temporary' END AS persistence,
CASE WHEN c.relrowsecurity THEN CASE WHEN c.relforcerowsecurity THEN 'Forced' ELSE 'Enabled' END ELSE 'Disabled' END AS rls,
obj_description(c.oid, 'pg_class') AS comment
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
LEFT JOIN pg_tablespace ts ON ts.oid = c.reltablespace
WHERE c.oid = $1::text::regclass"#;

pub const DETAIL_INDEXES: &str = r#"SELECT idx.relname AS name, am.amname AS method,
(SELECT string_agg(pg_get_indexdef(i.indexrelid, n, true), ', ' ORDER BY n)
FROM generate_series(1, i.indnkeyatts) n) AS columns,
i.indisunique AS is_unique, i.indisprimary AS is_primary,
to_char((pg_relation_size(idx.oid))/1048576.0, CASE WHEN (pg_relation_size(idx.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS size,
pg_get_expr(i.indpred, i.indrelid) AS predicate,
pg_get_indexdef(i.indexrelid, 0, true) AS def
FROM pg_index i JOIN pg_class idx ON idx.oid = i.indexrelid
JOIN pg_am am ON am.oid = idx.relam
WHERE i.indrelid = $1::text::regclass ORDER BY idx.relname"#;

pub const DETAIL_CONSTRAINTS: &str = r#"SELECT con.conname AS name,
CASE con.contype WHEN 'p' THEN 'Primary key' WHEN 'f' THEN 'Foreign key' WHEN 'u' THEN 'Unique'
WHEN 'c' THEN 'Check' WHEN 'x' THEN 'Exclude' ELSE con.contype::text END AS kind,
(SELECT string_agg(a.attname, ', ' ORDER BY keys.ord)
FROM unnest(con.conkey) WITH ORDINALITY keys(attnum, ord)
JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = keys.attnum) AS columns,
CASE WHEN con.contype = 'f' THEN con.confrelid::regclass::text || ' (' ||
(SELECT string_agg(a.attname, ', ' ORDER BY keys.ord)
FROM unnest(con.confkey) WITH ORDINALITY keys(attnum, ord)
JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = keys.attnum) || ')' END AS reference,
con.condeferrable AS deferrable, con.convalidated AS validated,
pg_get_constraintdef(con.oid) AS def
FROM pg_constraint con WHERE con.conrelid = $1::text::regclass AND con.contype <> 'n'
ORDER BY con.contype, con.conname"#;

pub const DETAIL_STATISTICS: &str = r#"SELECT COALESCE(s.seq_scan, 0) AS seq_scan, COALESCE(s.idx_scan, 0) AS idx_scan,
COALESCE(s.n_live_tup, 0) AS live_rows, COALESCE(s.n_dead_tup, 0) AS dead_rows,
COALESCE(s.n_tup_ins, 0) AS inserts, COALESCE(s.n_tup_upd, 0) AS updates,
COALESCE(s.n_tup_del, 0) AS deletes, COALESCE(s.n_tup_hot_upd, 0) AS hot_updates,
s.last_vacuum::text, s.last_autovacuum::text, s.last_analyze::text, s.last_autoanalyze::text,
COALESCE(io.heap_blks_hit, 0) AS heap_hits, COALESCE(io.heap_blks_read, 0) AS heap_reads,
COALESCE(io.idx_blks_hit, 0) AS index_hits, COALESCE(io.idx_blks_read, 0) AS index_reads
FROM pg_stat_user_tables s
LEFT JOIN pg_statio_user_tables io ON io.relid = s.relid
WHERE s.relid = $1::text::regclass"#;

pub const DETAIL_DDL: &str = r#"WITH relation AS (
SELECT c.oid, c.relkind, n.nspname AS schema_name, c.relname
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = $1::text::regclass
), column_lines AS (
SELECT string_agg(format('%I %s%s%s', a.attname, format_type(a.atttypid, a.atttypmod),
CASE WHEN a.attidentity = 'a' THEN ' GENERATED ALWAYS AS IDENTITY'
WHEN a.attidentity = 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY'
WHEN a.attgenerated = 's' THEN format(' GENERATED ALWAYS AS (%s) STORED', pg_get_expr(ad.adbin, ad.adrelid))
WHEN ad.adbin IS NOT NULL THEN ' DEFAULT ' || pg_get_expr(ad.adbin, ad.adrelid) ELSE '' END,
CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END), E',
' ORDER BY a.attnum) AS lines
FROM relation r JOIN pg_attribute a ON a.attrelid = r.oid
LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
WHERE a.attnum > 0 AND NOT a.attisdropped
), constraint_lines AS (
SELECT string_agg(format('CONSTRAINT %I %s', con.conname, pg_get_constraintdef(con.oid, true)), E',
' ORDER BY con.conname) AS lines
FROM relation r JOIN pg_constraint con ON con.conrelid = r.oid WHERE con.contype <> 'n'
), statements AS (
SELECT 1 AS ord, 'Relation'::text AS kind, r.relname AS name,
CASE WHEN r.relkind = 'v' THEN format('CREATE VIEW %I.%I AS
%s;', r.schema_name, r.relname, pg_get_viewdef(r.oid, true))
WHEN r.relkind = 'm' THEN format('CREATE MATERIALIZED VIEW %I.%I AS
%s;', r.schema_name, r.relname, pg_get_viewdef(r.oid, true))
ELSE format('CREATE TABLE %I.%I (
%s%s
);', r.schema_name, r.relname, COALESCE(c.lines, ''),
CASE WHEN k.lines IS NULL THEN '' ELSE E',
' || k.lines END) END AS sql
FROM relation r CROSS JOIN column_lines c CROSS JOIN constraint_lines k
UNION ALL
SELECT 2, 'Index', idx.relname, pg_get_indexdef(i.indexrelid, 0, true) || ';'
FROM relation r JOIN pg_index i ON i.indrelid = r.oid JOIN pg_class idx ON idx.oid = i.indexrelid
WHERE NOT EXISTS (SELECT 1 FROM pg_constraint con WHERE con.conindid = i.indexrelid)
UNION ALL
SELECT 3, 'Trigger', t.tgname, pg_get_triggerdef(t.oid, true) || ';'
FROM relation r JOIN pg_trigger t ON t.tgrelid = r.oid WHERE NOT t.tgisinternal
) SELECT kind, name, sql FROM statements ORDER BY ord, name"#;

pub const DETAIL_TRIGGERS: &str = r#"SELECT t.tgname AS name,
CASE WHEN (t.tgtype & 64) <> 0 THEN 'Instead of' WHEN (t.tgtype & 2) <> 0 THEN 'Before' ELSE 'After' END AS timing,
concat_ws(', ', CASE WHEN (t.tgtype & 4) <> 0 THEN 'Insert' END,
CASE WHEN (t.tgtype & 16) <> 0 THEN 'Update' END,
CASE WHEN (t.tgtype & 8) <> 0 THEN 'Delete' END,
CASE WHEN (t.tgtype & 32) <> 0 THEN 'Truncate' END) AS events,
CASE WHEN (t.tgtype & 1) <> 0 THEN 'Row' ELSE 'Statement' END AS level,
p.proname AS function,
CASE t.tgenabled WHEN 'O' THEN 'Enabled' WHEN 'D' THEN 'Disabled' WHEN 'R' THEN 'Replica' WHEN 'A' THEN 'Always' END AS enabled,
pg_get_expr(t.tgqual, t.tgrelid) AS condition, pg_get_triggerdef(t.oid) AS def
FROM pg_trigger t JOIN pg_proc p ON p.oid = t.tgfoid
WHERE t.tgrelid = $1::text::regclass AND NOT t.tgisinternal ORDER BY t.tgname"#;

pub const DETAIL_POLICIES: &str = r#"SELECT policyname AS name, permissive AS mode, cmd AS kind, COALESCE(array_to_string(roles, ', '), '') AS roles, COALESCE(qual, '') AS using_expr, COALESCE(with_check, '') AS check_expr FROM pg_policies WHERE schemaname = $1::text AND tablename = $2::text ORDER BY policyname"#;

pub const DETAIL_PRIVILEGES: &str = r#"SELECT grantee, string_agg(privilege_type, ', ' ORDER BY privilege_type) AS privileges,
grantor, CASE WHEN bool_or(is_grantable = 'YES') THEN 'Yes' ELSE 'No' END AS grantable
FROM information_schema.role_table_grants
WHERE table_schema = $1::text AND table_name = $2::text
GROUP BY grantee, grantor ORDER BY grantee, grantor"#;

pub const DETAIL_PARTITIONS: &str = r#"SELECT n.nspname AS schema, c.relname AS name, pg_get_expr(c.relpartbound, c.oid, true) AS bound,
c.reltuples::bigint AS estimated_rows, to_char((pg_total_relation_size(c.oid))/1048576.0, CASE WHEN (pg_total_relation_size(c.oid)) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS size,
COALESCE(ts.spcname, 'pg_default') AS tablespace
FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid
JOIN pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_tablespace ts ON ts.oid = c.reltablespace
WHERE i.inhparent = $1::text::regclass ORDER BY n.nspname, c.relname"#;

pub const DETAIL_DEPENDENCIES: &str = r#"SELECT DISTINCT kind, name, relationship FROM (
SELECT 'View'::text AS kind, nv.nspname || '.' || v.relname AS name, 'References this table'::text AS relationship
FROM pg_depend d JOIN pg_rewrite rw ON rw.oid = d.objid JOIN pg_class v ON v.oid = rw.ev_class
JOIN pg_namespace nv ON nv.oid = v.relnamespace
WHERE d.refobjid = $1::text::regclass AND v.oid <> d.refobjid AND v.relkind IN ('v','m')
UNION ALL
SELECT 'Foreign key', con.conrelid::regclass::text || '.' || con.conname, 'References this table'
FROM pg_constraint con WHERE con.confrelid = $1::text::regclass
UNION ALL
SELECT 'Sequence', ns.nspname || '.' || seq.relname, 'Owned by this table'
FROM pg_depend d JOIN pg_class seq ON seq.oid = d.objid AND seq.relkind = 'S'
JOIN pg_namespace ns ON ns.oid = seq.relnamespace
WHERE d.refobjid = $1::text::regclass AND d.deptype IN ('a','i')
) deps ORDER BY kind, name"#;

pub const DETAIL: [Detail; 10] = [
    Detail { part: "overview", sql: DETAIL_OVERVIEW, is_by_name: false },
    Detail { part: "indexes", sql: DETAIL_INDEXES, is_by_name: false },
    Detail { part: "constraints", sql: DETAIL_CONSTRAINTS, is_by_name: false },
    Detail { part: "statistics", sql: DETAIL_STATISTICS, is_by_name: false },
    Detail { part: "ddl", sql: DETAIL_DDL, is_by_name: false },
    Detail { part: "triggers", sql: DETAIL_TRIGGERS, is_by_name: false },
    Detail { part: "policies", sql: DETAIL_POLICIES, is_by_name: true },
    Detail { part: "privileges", sql: DETAIL_PRIVILEGES, is_by_name: true },
    Detail { part: "partitions", sql: DETAIL_PARTITIONS, is_by_name: false },
    Detail { part: "dependencies", sql: DETAIL_DEPENDENCIES, is_by_name: false },
];

// The type a typed value is cast to: without its length, so the column's own assignment checks it (`($1::text)::character varying(5)` would cut silently).
// char(n) and bit(n) without length mean length 1: their unbounded kin. Unknown and record: text.
pub fn cast_type(oid: &str) -> String {
    use tokio_postgres::types::Type;
    let (bpchar, bpchar_array, bit, bit_array, unknown, record) = (Type::BPCHAR.oid(), Type::BPCHAR_ARRAY.oid(), Type::BIT.oid(), Type::BIT_ARRAY.oid(), Type::UNKNOWN.oid(), Type::RECORD.oid());
    format!("CASE {oid} WHEN {bpchar} THEN 'bpchar' WHEN {bpchar_array} THEN 'bpchar[]' WHEN {bit} THEN 'bit varying' WHEN {bit_array} THEN 'bit varying[]' WHEN {unknown} THEN 'text' WHEN {record} THEN 'text' ELSE format_type({oid}, NULL) END")
}
