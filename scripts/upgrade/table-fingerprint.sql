-- The fingerprint of the deployed schema's data.
--
-- It prints one SELECT per table in the public schema, each counting the
-- table's rows and taking the md5 of their text in a fixed order. The harness
-- saves these statements, runs them before it applies the remaining migrations
-- and again after them, and requires the two outputs to be equal: every row the
-- deployed Worker wrote must still be there, unchanged.
--
-- The column list is the one the table has now, so a new nullable column that a
-- later migration adds to a 0001-0007 table does not change its digest, which
-- ADR 0005 allows. _sqlx_migrations is left out, because sqlx writes to it on
-- purpose.

SELECT format(
  'SELECT %L AS table_name, count(*) AS row_count,'
  ' md5(coalesce(string_agg(row(%s)::text, chr(10) ORDER BY row(%s)::text), %L)) AS digest'
  ' FROM %I;',
  c.relname,
  cols.names, cols.names, '',
  c.relname)
FROM pg_class c
JOIN pg_namespace n ON n.oid = c.relnamespace
CROSS JOIN LATERAL (
  SELECT string_agg(quote_ident(a.attname), ', ' ORDER BY a.attnum) AS names
    FROM pg_attribute a
   WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
) cols
WHERE n.nspname = 'public' AND c.relkind = 'r' AND c.relname <> '_sqlx_migrations'
ORDER BY c.relname;
