-- Columns of the table a result set comes from, for editing one row (D-076).
-- $1 = table OID (text). Plain and partitioned tables only. One row per column, all
-- text: schema, table_name, attnum, name, type (with its modifier), base_type (without
-- it: values are cast to it, so the column checks the modifier as on any assignment),
-- read_only (identity ALWAYS; generated columns come with PostgreSQL 12), pk (part of the primary key).
SELECT n.nspname::text AS schema,
    c.relname::text AS table_name,
    a.attnum::text AS attnum,
    a.attname::text AS name,
    pg_catalog.format_type(a.atttypid, a.atttypmod) AS type,
    pg_catalog.format_type(a.atttypid, NULL) AS base_type,
    (a.attidentity = 'a')::text AS read_only,
    (a.attnum = ANY (
        SELECT unnest(i.indkey::int2[])
        FROM pg_catalog.pg_index i
        WHERE i.indrelid = c.oid AND i.indisprimary
    ))::text AS pk
FROM pg_catalog.pg_class c
JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
WHERE c.oid = $1::text::oid
    AND c.relkind IN ('r', 'p')
    AND a.attnum > 0
    AND NOT a.attisdropped
ORDER BY a.attnum
