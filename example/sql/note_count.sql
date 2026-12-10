-- job note_count: the note count kept in one example_stat row, so a page reads it without counting. A job in SQL:
-- database work alone; :stat_name is the entry's value of that name.
INSERT INTO example_stat (name, value, updated_at)
SELECT :stat_name, count(*), now() FROM example_note
ON CONFLICT (name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
