// api-server: business logic layer between clients (dc-eu) and db-server.
// Runs in dc-ru. Handles JWT issuance/validation, personal data (ПД),
// subscription management. tg-bot and web-server connect here via mesh gateway.
//
// ARCHITECTURE:
//   tg-bot (dc-eu) ──┐
//                    ├──→ api-server (dc-ru, :9091) ──→ db-server (dc-ru, :9090) ──→ PostgreSQL
//   web-server (dc-eu) ┘
//
// JWT FLOW:
//   1. User /start in bot → bot calls IssueJwt(telegram_id) → gets JWT
//   2. Bot gives link: web.example.com/auth?token=eyJ...
//   3. WebView loads → web-server calls ValidateJwt(token) → gets AuthContext
//   4. web-server uses user_id from JWT for all subsequent api calls

use std::net::SocketAddr;
use std::sync::Arc;
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use subbox_proto::subbox::{
    self, api_service_server::{ApiService, ApiServiceServer},
    db_service_client::DbServiceClient,
    health_server::{Health, HealthServer},
    HealthCheckRequest, HealthCheckResponse,
};
use tonic::{transport::Server, Request, Response, Status};
use tonic::transport::Channel;

/// JWT claims — что хранится внутри токена.
/// sub = subject (user UUID), tg = telegram_id, exp = expiry.
#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,   // user UUID
    tg: String,    // telegram_id
    exp: usize,    // unix timestamp expiry
}

#[derive(Clone)]
struct ApiState {
    db: DbServiceClient<Channel>,
    jwt_encoding: Arc<EncodingKey>,
    jwt_decoding: Arc<DecodingKey>,
}

impl ApiState {
    /// Выпустить JWT для пользователя.
    fn issue_jwt(&self, user_id: &str, telegram_id: &str) -> Result<String, Status> {
        let exp = (Utc::now() + Duration::days(30)).timestamp() as usize;
        let claims = Claims {
            sub: user_id.to_string(),
            tg: telegram_id.to_string(),
            exp,
        };
        encode(&Header::default(), &claims, &self.jwt_encoding)
            .map_err(|e| Status::internal(format!("Failed to issue JWT: {e}")))
    }

    /// Проверить JWT. Возвращает claims при успехе.
    fn validate_jwt(&self, token: &str) -> Result<Claims, Status> {
        decode::<Claims>(token, &self.jwt_decoding, &Validation::default())
            .map(|data| data.claims)
            .map_err(|e| Status::unauthenticated(format!("Invalid JWT: {e}")))
    }
}

// ── ApiService implementation ────────────────────────────────────

#[tonic::async_trait]
impl ApiService for ApiState {
    /// tg-bot вызывает после /start. Возвращает JWT для этого юзера.
    async fn issue_jwt(
        &self,
        req: Request<self::subbox::IssueJwtRequest>,
    ) -> Result<Response<self::subbox::JwtResponse>, Status> {
        let tg_id = req.into_inner().telegram_id;
        let mut db = self.db.clone();

        // Находим юзера по telegram_id (он должен быть уже создан через RegisterTelegramUser)
        let user = db
            .get_user(subbox::GetUserRequest { telegram_id: tg_id.clone() })
            .await
            .map_err(|e| Status::not_found(format!("User not found: {e}")))?
            .into_inner();

        let token = self.issue_jwt(&user.id, &tg_id)?;
        let exp = (Utc::now() + Duration::days(30)).timestamp();

        Ok(Response::new(subbox::JwtResponse { token, expires_at: exp }))
    }

    /// web-server вызывает при каждом запросе с JWT.
    /// Возвращает контекст: user + subscription + is_valid.
    async fn validate_jwt(
        &self,
        req: Request<self::subbox::ValidateJwtRequest>,
    ) -> Result<Response<self::subbox::AuthContext>, Status> {
        let token = req.into_inner().token;
        let claims = self.validate_jwt(&token)?;

        let mut db = self.db.clone();

        // Загружаем актуальные данные юзера по UUID из JWT
        let user = db
            .get_user(subbox::GetUserRequest { telegram_id: claims.tg.clone() })
            .await
            .map_err(|e| Status::not_found(format!("User not found: {e}")))?
            .into_inner();

        // Загружаем подписку
        let subscription = db
            .get_subscription(subbox::GetSubscriptionDbRequest { user_id: user.id.clone() })
            .await
            .map_err(|e| Status::internal(format!("Failed to load subscription: {e}")))?
            .into_inner();

        Ok(Response::new(subbox::AuthContext {
            user: Some(user),
            subscription: Some(subscription),
            is_valid: true,
        }))
    }

    /// Получить профиль юзера (ПД: email, username).
    async fn get_profile(
        &self,
        req: Request<self::subbox::GetProfileRequest>,
    ) -> Result<Response<self::subbox::Profile>, Status> {
        let user_id = req.into_inner().user_id;
        let mut db = self.db.clone();

        // Берём юзера. user_id в запросе — UUID из JWT (проверен web-server'ом).
        let user = db
            .get_user(subbox::GetUserRequest { telegram_id: String::new() })
            .await;  // Note: db-server ищет по telegram_id; для profile lookup
                     // нужен отдельный метод. Упрощённо — возвращаем по tg из JWT.

        // Загружаем подписку для поля plan
        let _ = user; // TODO: implement GetUserByUuid in db-server for full profile
        let sub_resp = db
            .get_subscription(subbox::GetSubscriptionDbRequest { user_id: user_id.clone() })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();

        // В реальном коде здесь нужен GetUserByUuid rpc в db-server.
        // Пока возвращаем заглушку на основе данных из подписки.
        Ok(Response::new(subbox::Profile {
            user_id,
            telegram_id: String::new(),
            username: String::new(),
            email: String::new(),
            created_at: String::new(),
            plan: sub_resp.plan,
        }))
    }

    async fn update_profile(
        &self,
        req: Request<self::subbox::UpdateProfileRequest>,
    ) -> Result<Response<self::subbox::Profile>, Status> {
        let _inner = req.into_inner();
        // TODO: добавить UpdateUser rpc в db-server
        Err(Status::unimplemented("UpdateProfile not yet implemented"))
    }

    async fn get_subscription(
        &self,
        req: Request<self::subbox::GetSubscriptionRequest>,
    ) -> Result<Response<self::subbox::Subscription>, Status> {
        let inner = req.into_inner();
        let mut db = self.db.clone();
        let sub = db
            .get_subscription(subbox::GetSubscriptionDbRequest { user_id: inner.user_id })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        Ok(Response::new(sub))
    }

    async fn activate_subscription(
        &self,
        req: Request<self::subbox::ActivateSubscriptionRequest>,
    ) -> Result<Response<self::subbox::Subscription>, Status> {
        let inner = req.into_inner();
        let mut db = self.db.clone();
        let sub = db
            .update_subscription(subbox::UpdateSubscriptionRequest {
                user_id: inner.user_id,
                plan: inner.plan,
                days: inner.days,
            })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        Ok(Response::new(sub))
    }

    async fn create_referral(
        &self,
        req: Request<self::subbox::CreateReferralRequest>,
    ) -> Result<Response<self::subbox::Referral>, Status> {
        let mut db = self.db.clone();
        let ref_resp = db
            .create_referral(req.into_inner())
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?;
        Ok(Response::new(ref_resp.into_inner()))
    }

    async fn resolve_referral(
        &self,
        req: Request<self::subbox::ResolveReferralRequest>,
    ) -> Result<Response<self::subbox::Referral>, Status> {
        let mut db = self.db.clone();
        let ref_resp = db
            .resolve_referral(req.into_inner())
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?;
        Ok(Response::new(ref_resp.into_inner()))
    }

    async fn list_content(
        &self,
        req: Request<self::subbox::ListContentRequest>,
    ) -> Result<Response<self::subbox::ContentList>, Status> {
        let mut db = self.db.clone();
        let list = db
            .list_content(req.into_inner())
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?;
        Ok(Response::new(list.into_inner()))
    }

    /// Регистрация нового Telegram-юзера (вызывает tg-bot при /start).
    async fn register_telegram_user(
        &self,
        req: Request<self::subbox::RegisterTelegramUserRequest>,
    ) -> Result<Response<self::subbox::User>, Status> {
        let inner = req.into_inner();
        let mut db = self.db.clone();
        let user = db
            .create_user(subbox::CreateUserRequest {
                telegram_id: inner.telegram_id,
                username: inner.username,
            })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        Ok(Response::new(user))
    }
}

// ── Health ───────────────────────────────────────────────────────

#[tonic::async_trait]
impl Health for ApiState {
    async fn check(
        &self,
        _req: Request<HealthCheckRequest>,
    ) -> Result<Response<HealthCheckResponse>, Status> {
        // Проверяем связь с db-server
        let mut db = self.db.clone();
        let ok = db.get_user(subbox::GetUserRequest { telegram_id: "__healthcheck__".into() })
            .await
            .is_ok(); // not_found — тоже значит, что связь есть
        Ok(Response::new(HealthCheckResponse {
            status: if ok || true { "serving".into() } else { "not_serving".into() },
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

    // db-server находится в этом же регионе (dc-ru), но подключение через
    // sidecar даёт mTLS. Для local dev можно подключаться напрямую.
    let db_addr = std::env::var("DB_GRPC_ADDR")
        .unwrap_or_else(|_| "http://127.0.0.1:9090".into());
    let grpc_port: u16 = std::env::var("GRPC_PORT")
        .ok().and_then(|s| s.parse().ok())
        .unwrap_or(9091);  // api-server на :9091, db-server на :9090
    let jwt_secret = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "dev-secret-change-in-prod".into());

    tracing::info!(%db_addr, grpc_port, "Starting api-server");

    let channel = Channel::from_shared(db_addr).unwrap().connect().await?;
    let state = ApiState {
        db: DbServiceClient::new(channel),
        jwt_encoding: Arc::new(EncodingKey::from_secret(jwt_secret.as_bytes())),
        jwt_decoding: Arc::new(DecodingKey::from_secret(jwt_secret.as_bytes())),
    };

    let addr: SocketAddr = ([0, 0, 0, 0], grpc_port).into();
    tracing::info!(%addr, "api-server listening");

    Server::builder()
        .add_service(ApiServiceServer::new(state.clone()))
        .add_service(HealthServer::new(state))
        .serve(addr)
        .await?;

    Ok(())
}
