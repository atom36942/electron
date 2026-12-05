-- PUT /note/{id}/title: a note's title, changed by the one who wrote it. What it refuses it says
-- in its own words, decided once before any row is changed: a note of another user answers like
-- one that is not there.
UPDATE example_note SET title = :title
WHERE id = :id AND created_by_id = :caller
  AND (SELECT CASE
      WHEN NOT EXISTS (SELECT 1 FROM example_note WHERE id = :id AND created_by_id = :caller) THEN electron_refuse(404, 'note not found')
      WHEN EXISTS (SELECT 1 FROM example_note WHERE id = :id AND title = :title) THEN electron_refuse(409, 'the note already has this title')
      ELSE true END)
RETURNING id, title, source
