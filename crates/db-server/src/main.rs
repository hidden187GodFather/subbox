// db-server: gRPC-фронтенд к PostgreSQL (internal data layer).
// Только api-server вызывает его. Размещается в dc-ru рядом с PostgreSQL.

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

// ── DbService implementation ─────────────────────────────────────

#[tonic::async_trait]
impl DbService for AppState {
    async fn get_user(
        &self,
        req: Request<self::subbox::GetUserRequest>,
    ) -> Result<Response<subbox::User>, Status> {
        let tg_id = req.into_inner().telegram_id;
        let row = sqlx::query_as::<_, repo::UserRow>(
            "SELECT id, telegram_id, username, email, created_at FROM users WHERE telegram_id = $1",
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

    async fn create_user(
        &self,
        req: Request<subbox::CreateUserRequest>,
    ) -> Result<Response<subbox::User>, Status> {
        let inner = req.into_inner();
        let row = sqlx::query_as::<_, repo::UserRow>(
            "INSERT INTO users (telegram_id, username) VALUES ($1, $2)
             ON CONFLICT (telegram_id) DO UPDATE SET username = EXCLUDED.username
             RETURNING id, telegram_id, username, email, created_at",
        )
        .bind(&inner.telegram_id)
        .bind(&inner.username)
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

    async fn update_subscription(
        &self,
        req: Request<subbox::UpdateSubscriptionRequest>,
    ) -> Result<Response<subbox::Subscription>, Status> {
        let inner = req.into_inner();
        let user_id = uuid::Uuid::parse_str(&inner.user_id)
            .map_err(|e| Status::invalid_argument(format!("Invalid user_id: {e}")))?;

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
        let user_id = uuid::Uuid::parse_str(&inner.user_id)
            .map_err(|e| Status::invalid_argument(format!("Invalid user_id: {e}")))?;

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
        let referrer = uuid::Uuid::parse_str(&inner.referrer_id)
            .map_err(|e| Status::invalid_argument(format!("Invalid referrer_id: {e}")))?;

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
        let user_id = uuid::Uuid::parse_str(&inner.user_id)
            .map_err(|e| Status::invalid_argument(format!("Invalid user_id: {e}")))?;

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
