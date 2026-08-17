-- Миграция 001: начальная схема subbox.
-- PostgreSQL. Все UUID генерируем на стороне приложения (sqlx).

CREATE TABLE IF NOT EXISTS users (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    telegram_id  TEXT NOT NULL UNIQUE,
    username     TEXT,
    email        TEXT,                     -- optional, user-provided (ПД)
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS subscriptions (
    user_id     UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    plan        TEXT NOT NULL DEFAULT 'free',  -- free | pro | vip
    status      TEXT NOT NULL DEFAULT 'active',-- active | expired | pending
    expires_at  TIMESTAMPTZ,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS referrals (
    code             TEXT PRIMARY KEY,
    referrer_id      UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    resolved_user_id UUID REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE IF NOT EXISTS content (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    tier       TEXT NOT NULL DEFAULT 'free',  -- free | pro | vip
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Индексы для часто используемых запросов
CREATE INDEX idx_subscriptions_status ON subscriptions(status);
CREATE INDEX idx_content_tier ON content(tier);
CREATE INDEX idx_referrals_referrer ON referrals(referrer_id);
