// db-server: gRPC-фронтенд к PostgreSQL (internal data layer).
// Только api-server вызывает его. Размещается в dc-ru рядом с PostgreSQL.

#![allow(clippy::result_large_err)] // tonic::Status крупный — это норма gRPC

use std::net::SocketAddr;
use sqlx::postgres::PgPoolOptions;
use subbox_proto::subbox::{
    self,
    db_service_server::{DbService, DbServiceServer},
    health_server::{Health, HealthServer},
    HealthCheckRequest, HealthCheckResponse,
};
use tonic::{transport::Server, Request, Response, Status};

mod repo;

#[derive(Clone)]
struct AppState {
    pool: sqlx::PgPool,
}

/// UUID из строки запроса или invalid_argument.
fn parse_uuid(field: &str, s: &str) -> Result<uuid::Uuid, Status> {
    uuid::Uuid::parse_str(s)
        .map_err(|e| Status::invalid_argument(format!("Invalid {field}: {e}")))
}

/// UserRecordRow -> proto UserRecord.
fn rec_to_proto(r: repo::UserRecordRow) -> subbox::UserRecord {
    subbox::UserRecord {
        id: r.id.to_string(),
        telegram_id: r.telegram_id,
        username: r.username.unwrap_or_default(),
        email: r.email.unwrap_or_default(),
        full_name: r.full_name.unwrap_or_default(),
        birth_date: r
            .birth_date
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default(),
        passport_data: r.passport_data.unwrap_or_default(),
        phone: r.phone.unwrap_or_default(),
        created_at: r.created_at.to_rfc3339(),
        bot_instance_id: r.bot_instance_id.map(|u| u.to_string()).unwrap_or_default(),
    }
}

/// BotInstanceRow -> proto BotInstance (с токеном, internal-only).
fn bot_to_proto(r: repo::BotInstanceRow) -> subbox::BotInstance {
    subbox::BotInstance {
        id: r.id.to_string(),
        owner_user_id: r.owner_user_id.to_string(),
        bot_username: r.bot_username,
        status: r.status,
        created_at: r.created_at.to_rfc3339(),
        bot_token: r.bot_token,
    }
}

/// BotInstanceRow -> proto BotInstanceSummary (без токена, для юзеров).
fn bot_to_summary(r: repo::BotInstanceRow) -> subbox::BotInstanceSummary {
    subbox::BotInstanceSummary {
        id: r.id.to_string(),
        owner_user_id: r.owner_user_id.to_string(),
        bot_username: r.bot_username,
        status: r.status,
        created_at: r.created_at.to_rfc3339(),
    }
}

/// Вытащить запись пользователя по uuid или not_found.
async fn fetch_user_record(
    pool: &sqlx::PgPool,
    user_id: uuid::Uuid,
) -> Result<repo::UserRecordRow, Status> {
    sqlx::query_as::<_, repo::UserRecordRow>(
        "SELECT id, telegram_id, username, email, full_name, birth_date,
                passport_data, phone, bot_instance_id, created_at
         FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| Status::internal(format!("DB error: {e}")))?
    .ok_or_else(|| Status::not_found("User not found"))
}

// ── DbService implementation ─────────────────────────────────────

#[tonic::async_trait]
impl DbService for AppState {
    async fn get_user(
        &self,
        req: Request<subbox::GetUserRequest>,
    ) -> Result<Response<subbox::User>, Status> {
        let tg_id = req.into_inner().telegram_id;
        // Ограничиваем выдачу одной строкой: telegram_id уникален в схеме.
        let row = sqlx::query_as::<_, repo::UserRow>(
            "SELECT id, telegram_id, username, email, created_at
             FROM users WHERE telegram_id = $1 LIMIT 1",
        )
        .bind(&tg_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        match row {
            Some(u) => Ok(Response::new(subbox::User {
                id: u.id.to_string(),
                telegram_id: u.telegram_id,
                username: u.username.unwrap_or_default(),
                created_at: u.created_at.to_rfc3339(),
            })),
            None => Err(Status::not_found("User not found")),
        }
    }

    async fn get_user_by_uuid(
        &self,
        req: Request<subbox::GetUserByUuidRequest>,
    ) -> Result<Response<subbox::UserRecord>, Status> {
        let user_id = parse_uuid("user_id", &req.into_inner().user_id)?;
        let rec = fetch_user_record(&self.pool, user_id).await?;
        Ok(Response::new(rec_to_proto(rec)))
    }

    async fn create_user(
        &self,
        req: Request<subbox::CreateUserRequest>,
    ) -> Result<Response<subbox::User>, Status> {
        let inner = req.into_inner();
        let bot_instance_id = if inner.bot_instance_id.is_empty() {
            None
        } else {
            Some(parse_uuid("bot_instance_id", &inner.bot_instance_id)?)
        };

        let row = sqlx::query_as::<_, repo::UserRow>(
            "INSERT INTO users (telegram_id, username, bot_instance_id) VALUES ($1, $2, $3)
             ON CONFLICT (telegram_id) DO UPDATE SET username = EXCLUDED.username
             RETURNING id, telegram_id, username, email, created_at",
        )
        .bind(&inner.telegram_id)
        .bind(&inner.username)
        .bind(bot_instance_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        Ok(Response::new(subbox::User {
            id: row.id.to_string(),
            telegram_id: row.telegram_id,
            username: row.username.unwrap_or_default(),
            created_at: row.created_at.to_rfc3339(),
        }))
    }

    async fn update_user(
        &self,
        req: Request<subbox::UpdateUserRequest>,
    ) -> Result<Response<subbox::UserRecord>, Status> {
        let inner = req.into_inner();
        let user_id = parse_uuid("user_id", &inner.user_id)?;

        // Пустая строка = «не менять». NULLIF превращает пустую в NULL,
        // COALESCE оставляет старое значение.
        let row = sqlx::query_as::<_, repo::UserRecordRow>(
            "UPDATE users SET
                username      = COALESCE(NULLIF($2, ''), username),
                email         = COALESCE(NULLIF($3, ''), email),
                full_name     = COALESCE(NULLIF($4, ''), full_name),
                birth_date    = CASE WHEN $5::TEXT = '' THEN birth_date ELSE $5::DATE END,
                passport_data = COALESCE(NULLIF($6, ''), passport_data),
                phone         = COALESCE(NULLIF($7, ''), phone)
             WHERE id = $1
             RETURNING id, telegram_id, username, email, full_name, birth_date,
                       passport_data, phone, bot_instance_id, created_at",
        )
        .bind(user_id)
        .bind(&inner.username)
        .bind(&inner.email)
        .bind(&inner.full_name)
        .bind(&inner.birth_date)
        .bind(&inner.passport_data)
        .bind(&inner.phone)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?
        .ok_or_else(|| Status::not_found("User not found"))?;

        Ok(Response::new(rec_to_proto(row)))
    }

    async fn set_user_photo(
        &self,
        req: Request<subbox::SetUserPhotoRequest>,
    ) -> Result<Response<subbox::UserPhotoMeta>, Status> {
        let inner = req.into_inner();
        let user_id = parse_uuid("user_id", &inner.user_id)?;

        let row = sqlx::query_as::<_, repo::PhotoMetaRow>(
            "INSERT INTO user_photos (user_id, mime, size_bytes, data)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (user_id) DO UPDATE
               SET mime = EXCLUDED.mime,
                   size_bytes = EXCLUDED.size_bytes,
                   data = EXCLUDED.data,
                   created_at = now()
             RETURNING user_id, mime, size_bytes",
        )
        .bind(user_id)
        .bind(&inner.mime)
        .bind(inner.data.len() as i64)
        .bind(&inner.data)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        Ok(Response::new(subbox::UserPhotoMeta {
            user_id: row.user_id.to_string(),
            mime: row.mime,
            size_bytes: row.size_bytes,
        }))
    }

    async fn get_user_photo(
        &self,
        req: Request<subbox::GetUserPhotoRequest>,
    ) -> Result<Response<subbox::UserPhoto>, Status> {
        let user_id = parse_uuid("user_id", &req.into_inner().user_id)?;
        let row = sqlx::query_as::<_, repo::PhotoRow>(
            "SELECT user_id, mime, size_bytes, data FROM user_photos WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        match row {
            Some(p) => Ok(Response::new(subbox::UserPhoto {
                user_id: p.user_id.to_string(),
                mime: p.mime,
                size_bytes: p.size_bytes,
                data: p.data,
            })),
            None => Err(Status::not_found("Photo not found")),
        }
    }

    async fn update_subscription(
        &self,
        req: Request<subbox::UpdateSubscriptionRequest>,
    ) -> Result<Response<subbox::Subscription>, Status> {
        let inner = req.into_inner();
        let user_id = parse_uuid("user_id", &inner.user_id)?;

        let row = sqlx::query_as::<_, repo::SubRow>(
            "INSERT INTO subscriptions (user_id, plan, status, expires_at)
             VALUES ($1, $2, 'active', now() + make_interval(days => $3))
             ON CONFLICT (user_id) DO UPDATE
               SET plan = EXCLUDED.plan,
                   status = 'active',
                   expires_at = GREATEST(subscriptions.expires_at, now())
                              + make_interval(days => $3),
                   updated_at = now()
             RETURNING user_id, plan, status, expires_at",
        )
        .bind(user_id)
        .bind(&inner.plan)
        .bind(inner.days)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        Ok(Response::new(subbox::Subscription {
            user_id: row.user_id.to_string(),
            plan: row.plan,
            status: row.status,
            expires_at: row.expires_at.map(|d| d.to_rfc3339()).unwrap_or_default(),
        }))
    }

    async fn get_subscription(
        &self,
        req: Request<subbox::GetSubscriptionDbRequest>,
    ) -> Result<Response<subbox::Subscription>, Status> {
        let inner = req.into_inner();
        let user_id = parse_uuid("user_id", &inner.user_id)?;

        let row = sqlx::query_as::<_, repo::SubRow>(
            "SELECT user_id, plan, status, expires_at FROM subscriptions WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        match row {
            Some(s) => Ok(Response::new(subbox::Subscription {
                user_id: s.user_id.to_string(),
                plan: s.plan,
                status: s.status,
                expires_at: s.expires_at.map(|d| d.to_rfc3339()).unwrap_or_default(),
            })),
            // Без подписки считаем free/active — как и раньше.
            None => Ok(Response::new(subbox::Subscription {
                user_id: inner.user_id,
                plan: "free".into(),
                status: "active".into(),
                expires_at: String::new(),
            })),
        }
    }

    async fn create_referral(
        &self,
        req: Request<subbox::CreateReferralRequest>,
    ) -> Result<Response<subbox::Referral>, Status> {
        let inner = req.into_inner();
        let referrer = parse_uuid("referrer_id", &inner.referrer_id)?;

        let short_code = &uuid::Uuid::new_v4().to_string()[..8];

        let row = sqlx::query_as::<_, repo::ReferralRow>(
            "INSERT INTO referrals (code, referrer_id) VALUES ($1, $2)
             RETURNING code, referrer_id, created_at, resolved_user_id",
        )
        .bind(short_code)
        .bind(referrer)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        Ok(Response::new(subbox::Referral {
            code: row.code,
            referrer_id: row.referrer_id.to_string(),
            created_at: row.created_at.to_rfc3339(),
            resolved_user_id: row.resolved_user_id.map(|u| u.to_string()).unwrap_or_default(),
        }))
    }

    async fn resolve_referral(
        &self,
        req: Request<subbox::ResolveReferralRequest>,
    ) -> Result<Response<subbox::Referral>, Status> {
        let inner = req.into_inner();
        let row = sqlx::query_as::<_, repo::ReferralRow>(
            "SELECT code, referrer_id, created_at, resolved_user_id
             FROM referrals WHERE code = $1",
        )
        .bind(&inner.code)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match e {
            sqlx::Error::RowNotFound => Status::not_found("Referral code not found"),
            other => Status::internal(format!("DB error: {other}")),
        })?;

        Ok(Response::new(subbox::Referral {
            code: row.code,
            referrer_id: row.referrer_id.to_string(),
            created_at: row.created_at.to_rfc3339(),
            resolved_user_id: row.resolved_user_id.map(|u| u.to_string()).unwrap_or_default(),
        }))
    }

    async fn list_content(
        &self,
        req: Request<subbox::ListContentRequest>,
    ) -> Result<Response<subbox::ContentList>, Status> {
        let inner = req.into_inner();
        let user_id = parse_uuid("user_id", &inner.user_id)?;

        let rows = sqlx::query_as::<_, repo::ContentRow>(
            "SELECT c.id, c.title, c.body, c.created_at, c.tier
             FROM content c
             LEFT JOIN subscriptions s ON s.user_id = $1
             WHERE c.tier = 'free'
                OR (s.plan = 'pro' AND c.tier IN ('free','pro'))
                OR (s.plan = 'vip')
             ORDER BY c.created_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB query failed: {e}")))?;

        let items = rows
            .into_iter()
            .map(|r| subbox::Content {
                id: r.id.to_string(),
                title: r.title,
                body: r.body,
                created_at: r.created_at.to_rfc3339(),
                tier: r.tier,
            })
            .collect();

        Ok(Response::new(subbox::ContentList { items }))
    }

    // ── Bot instances ────────────────────────────────────────────

    async fn create_bot_instance(
        &self,
        req: Request<subbox::CreateBotInstanceRequest>,
    ) -> Result<Response<subbox::BotInstance>, Status> {
        let inner = req.into_inner();
        let owner = parse_uuid("owner_user_id", &inner.owner_user_id)?;

        // Partial unique index по токену прикрывает гонки дубликатов.
        let row = sqlx::query_as::<_, repo::BotInstanceRow>(
            "INSERT INTO bot_instances (owner_user_id, bot_token, bot_username)
             VALUES ($1, $2, $3)
             RETURNING id, owner_user_id, bot_token, bot_username, status, created_at",
        )
        .bind(owner)
        .bind(&inner.bot_token)
        .bind(&inner.bot_username)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match &e {
            // 23505 = unique_violation
            sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
                Status::already_exists("This bot token is already registered")
            }
            other => Status::internal(format!("DB error: {other}")),
        })?;

        Ok(Response::new(bot_to_proto(row)))
    }

    async fn list_bot_instances_by_owner(
        &self,
        req: Request<subbox::ListBotInstancesByOwnerRequest>,
    ) -> Result<Response<subbox::BotInstanceList>, Status> {
        let owner = parse_uuid("owner_user_id", &req.into_inner().owner_user_id)?;
        let rows = sqlx::query_as::<_, repo::BotInstanceRow>(
            "SELECT id, owner_user_id, bot_token, bot_username, status, created_at
             FROM bot_instances
             WHERE owner_user_id = $1 AND status = 'active'
             ORDER BY created_at DESC",
        )
        .bind(owner)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        let items = rows.into_iter().map(bot_to_summary).collect();
        Ok(Response::new(subbox::BotInstanceList { items }))
    }

    async fn list_active_bot_instances(
        &self,
        _req: Request<subbox::ListActiveBotInstancesRequest>,
    ) -> Result<Response<subbox::ActiveBotInstanceList>, Status> {
        let rows = sqlx::query_as::<_, repo::BotInstanceRow>(
            "SELECT id, owner_user_id, bot_token, bot_username, status, created_at
             FROM bot_instances WHERE status = 'active' ORDER BY created_at",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?;

        Ok(Response::new(subbox::ActiveBotInstanceList {
            items: rows.into_iter().map(bot_to_proto).collect(),
        }))
    }

    async fn delete_bot_instance(
        &self,
        req: Request<subbox::DeleteBotInstanceRequest>,
    ) -> Result<Response<subbox::BotInstance>, Status> {
        let inner = req.into_inner();
        let owner = parse_uuid("owner_user_id", &inner.owner_user_id)?;
        let bot_id = parse_uuid("bot_instance_id", &inner.bot_instance_id)?;

        // Мягкое удаление с проверкой владельца прямо в WHERE.
        let row = sqlx::query_as::<_, repo::BotInstanceRow>(
            "UPDATE bot_instances SET status = 'deleted'
             WHERE id = $1 AND owner_user_id = $2 AND status = 'active'
             RETURNING id, owner_user_id, bot_token, bot_username, status, created_at",
        )
        .bind(bot_id)
        .bind(owner)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Status::internal(format!("DB error: {e}")))?
        .ok_or_else(|| Status::not_found("Bot instance not found for this owner"))?;

        Ok(Response::new(bot_to_proto(row)))
    }
}

// ── Health implementation ────────────────────────────────────────

#[tonic::async_trait]
impl Health for AppState {
    async fn check(
        &self,
        _req: Request<HealthCheckRequest>,
    ) -> Result<Response<HealthCheckResponse>, Status> {
        let ok = sqlx::query("SELECT 1").execute(&self.pool).await.is_ok();
        Ok(Response::new(HealthCheckResponse {
            status: if ok { "serving".into() } else { "not_serving".into() },
        }))
    }
}

// ── main ─────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .json()
        .init();

    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://subbox:subbox@127.0.0.1:5432/subbox".into());
    let grpc_port: u16 = std::env::var("GRPC_PORT")
        .ok().and_then(|s| s.parse().ok())
        .unwrap_or(9090);

    tracing::info!(db_url = %db_url, grpc_port, "Starting db-server");

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&db_url)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    let state = AppState { pool };
    let addr: SocketAddr = ([0, 0, 0, 0], grpc_port).into();
    tracing::info!(%addr, "db-server listening");

    Server::builder()
        .add_service(DbServiceServer::new(state.clone()))
        .add_service(HealthServer::new(state))
        .serve(addr)
        .await?;

    Ok(())
}
