-- PUT /my/message-mark-read: every message of the other user to the caller that is not read yet
-- is read now. Answers how many were.
WITH marked AS (
    UPDATE message SET read_at = now(), updated_by_id = :caller
    WHERE created_by_id = :user_id AND received_by_id = :caller AND read_at IS NULL AND NOT is_receiver_deleted
    RETURNING 1
)
SELECT count(*) AS marked FROM marked
WHERE (SELECT CASE WHEN :user_id = :caller THEN electron_refuse(400, '''user_id'' is another user, not the caller') ELSE true END)
