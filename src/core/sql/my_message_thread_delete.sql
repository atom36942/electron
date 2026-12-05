-- DELETE /my/message-thread-delete: the conversation is gone for the caller; the other user keeps
-- theirs. A message the other user had already deleted is removed for good, the rest are only
-- hidden from the caller. Answers how many messages it was.
WITH removed AS (
    DELETE FROM message m
    WHERE ((m.created_by_id = :caller AND m.received_by_id = :user_id AND NOT m.is_creator_deleted) OR (m.created_by_id = :user_id AND m.received_by_id = :caller AND NOT m.is_receiver_deleted))
        AND ((m.created_by_id = :caller AND m.is_receiver_deleted) OR (m.received_by_id = :caller AND m.is_creator_deleted))
    RETURNING 1
), hidden AS (
    UPDATE message m SET is_creator_deleted = m.is_creator_deleted OR m.created_by_id = :caller, is_receiver_deleted = m.is_receiver_deleted OR m.received_by_id = :caller, updated_by_id = :caller
    WHERE ((m.created_by_id = :caller AND m.received_by_id = :user_id AND NOT m.is_creator_deleted) OR (m.created_by_id = :user_id AND m.received_by_id = :caller AND NOT m.is_receiver_deleted))
        AND NOT ((m.created_by_id = :caller AND m.is_receiver_deleted) OR (m.received_by_id = :caller AND m.is_creator_deleted))
    RETURNING 1
)
SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM hidden) AS deleted
WHERE (SELECT CASE WHEN :user_id = :caller THEN electron_refuse(400, '''user_id'' is another user, not the caller') ELSE true END)
