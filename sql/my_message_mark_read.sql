-- PUT /my/message-mark-read: every message of the other user to the caller that is not read yet is read now. Answers how
-- many were. Never the caller, then a project's check_sql, before anything is marked.
WITH marked AS (
    UPDATE message SET read_at = now()
    WHERE created_by_id = :user_id AND receiver_id = :caller AND read_at IS NULL AND NOT is_receiver_deleted
    RETURNING 1
)
SELECT count(*) AS marked FROM marked
WHERE (SELECT CASE WHEN :user_id = :caller THEN electron_refuse(400, '''user_id'' is another user, not the caller') ELSE /* check_sql */ END)
