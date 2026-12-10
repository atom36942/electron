-- POST /my/message-send: a message from the caller to another user, answered. Never to oneself, and both are there and not
-- deactivated: decided once, in this order, before the row is written; then the row's own rules (the body's length). A
-- project's check_sql is last, on the row written (a condition naming no row would run before the write): refused, it is undone.
WITH sent AS (
    INSERT INTO message AS m (created_by_id, receiver_id, body)
    SELECT :caller, :receiver_id, :body
    WHERE (SELECT CASE
        WHEN :receiver_id = :caller THEN electron_refuse(400, '''receiver_id'' is another user, not the caller')
        WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = :caller AND deactivated_at IS NULL) THEN electron_refuse(403, 'account deactivated')
        WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = :receiver_id AND deactivated_at IS NULL) THEN electron_refuse(404, 'user not found')
        ELSE true END)
    RETURNING m.id, m.created_at, m.created_by_id, m.receiver_id, m.body, m.read_at
)
SELECT * FROM sent WHERE CASE WHEN sent.id IS NULL THEN true ELSE /* check_sql */ END
