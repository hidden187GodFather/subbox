-- Migration 002: KYC fields + user photos + bot instances.
-- KYC columns live on users (ПД, dc-ru only). Photos in a separate table
-- (bytea, fetched only by explicit GetUserPhoto).

ALTER TABLE users
    ADD COLUMN IF NOT EXISTS full_name      TEXT,
    ADD COLUMN IF NOT EXISTS birth_date     DATE,
    ADD COLUMN IF NOT EXISTS passport_data  TEXT,
    ADD COLUMN IF NOT EXISTS phone          TEXT,
    ADD COLUMN IF NOT EXISTS bot_instance_id UUID;

-- Фото (селфи/документ) как отдельная таблица: не тянем bytea в каждом SELECT users.
CREATE TABLE IF NOT EXISTS user_photos (
    user_id    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    mime       TEXT NOT NULL DEFAULT 'image/jpeg',
    size_bytes BIGINT NOT NULL,
    data       BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Боты-инстансы юзеров (osint-платформа: юзер передаёт token главного боту).
CREATE TABLE IF NOT EXISTS bot_instances (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    bot_token    TEXT NOT NULL,          -- sensitive; никогда не логируем
    bot_username TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'active',  -- active | deleted
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_instances_token
    ON bot_instances(bot_token) WHERE status = 'active';
CREATE INDEX IF NOT EXISTS idx_bot_instances_owner
    ON bot_instances(owner_user_id) WHERE status = 'active';
