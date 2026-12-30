-- users
CREATE TABLE IF NOT EXISTS users (id BIGINT PRIMARY KEY, name varchar(20) DEFAULT 'it''s');
SELECT u.id, COUNT(*) AS total FROM users u
LEFT JOIN orders o ON o.user_id = u.id WHERE u.age >= 18 AND name LIKE :name /* c */;
