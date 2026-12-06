-- POST /my/message-send: a message from the caller to another user, answered. Never to oneself,
-- and both are there and not deactivated: decided once, in this order, before the row is written.
INSERT INTO message AS m (created_by_id, received_by_id, description)
SELECT :caller, :user_id, :description
WHERE (SELECT CASE
    WHEN :user_id = :caller THEN electron_refuse(400, '''user_id'' is another user, not the caller')
    WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = :caller AND deactivated_at IS NULL) THEN electron_refuse(403, 'account deactivated')
    WHEN NOT EXISTS (SELECT 1 FROM users WHERE id = :user_id AND deactivated_at IS NULL) THEN electron_refuse(404, 'user not found')
    ELSE true END)
RETURNING m.id, m.created_at, m.created_by_id, m.received_by_id, m.description, m.read_at
