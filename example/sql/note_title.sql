-- PUT /note/{id}/title: a note's title, changed by the one who wrote it
UPDATE example_note SET title = :title
WHERE id = :id AND created_by_id = :caller
RETURNING id, title, source
