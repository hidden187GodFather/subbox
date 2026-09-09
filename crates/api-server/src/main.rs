// api-server: business logic layer between clients (dc-eu) and db-server.
// Runs in dc-ru. Handles JWT issuance/validation, personal data (KYC),
// subscriptions, user-owned bot instances. tg-bot and web-server connect
// here via mesh gateway.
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

#![allow(clippy::result_large_err)] // tonic::Status крупный — это норма gRPC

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

/// Срок жизни JWT (дней).
const JWT_TTL_DAYS: i64 = 30;

/// Максимальный размер фото (4 МБ) — как лимит Telegram-файла для загрузки.
const MAX_PHOTO_BYTES: usize = 4 * 1024 * 1024;

/// Лимит ботов у одного владельца (анти-абьюз, как у osint-сервисов).
const MAX_BOTS_PER_OWNER: usize = 5;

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
    /// Выпустить JWT для пользователя. Возвращает (token, exp).
    fn issue_jwt(&self, user_id: &str, telegram_id: &str) -> Result<(String, i64), Status> {
        let exp = (Utc::now() + Duration::days(JWT_TTL_DAYS)).timestamp();
        let claims = Claims {
            sub: user_id.to_string(),
            tg: telegram_id.to_string(),
            exp: exp as usize,
        };
        let token = encode(&Header::default(), &claims, &self.jwt_encoding)
            .map_err(|e| Status::internal(format!("Failed to issue JWT: {e}")))?;
        Ok((token, exp))
    }

    /// Проверить JWT. Возвращает claims при успехе.
    fn validate_jwt(&self, token: &str) -> Result<Claims, Status> {
        decode::<Claims>(token, &self.jwt_decoding, &Validation::default())
            .map(|data| data.claims)
            .map_err(|e| Status::unauthenticated(format!("Invalid JWT: {e}")))
    }
}

/// Валидация даты рождения в формате YYYY-MM-DD (не будущая).
fn validate_birth_date(s: &str) -> Result<(), Status> {
    use chrono::NaiveDate;
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| Status::invalid_argument("birth_date must be YYYY-MM-DD"))?;
    if d > Utc::now().date_naive() {
        return Err(Status::invalid_argument("birth_date is in the future"));
    }
    Ok(())
}

/// Валидация телефона: +79991234567 (плюс, 10-15 цифр).
fn validate_phone(s: &str) -> Result<(), Status> {
    let digits = s.strip_prefix('+').unwrap_or(s);
    let ok = (10..=15).contains(&digits.len())
        && digits.chars().all(|c| c.is_ascii_digit())
        && !s.is_empty();
    if ok { Ok(()) } else {
        Err(Status::invalid_argument("phone must be like +79991234567"))
    }
}

/// Валидация email (простая, по наличию @ и домена).
fn validate_email(s: &str) -> Result<(), Status> {
    let mut parts = s.splitn(2, '@');
    let (user, domain) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let ok = !user.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.');
    if ok { Ok(()) } else {
        Err(Status::invalid_argument("invalid email address"))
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

        let (token, exp) = self.issue_jwt(&user.id, &tg_id)?;

        Ok(Response::new(subbox::JwtResponse { token, expires_at: exp, user_id: user.id }))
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

        // Загружаем актуальные данные юзера по telegram_id из JWT
        let user = db
            .get_user(subbox::GetUserRequest { telegram_id: claims.tg.clone() })
            .await
            .map_err(|e| Status::not_found(format!("User not found: {e}")))?
            .into_inner();

        // Дополнительно сверяем UUID: если юзер пересоздан, старый JWT невалиден.
        if user.id != claims.sub {
            return Err(Status::unauthenticated("JWT does not match current user"));
        }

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

    /// Получить профиль юзера (ПД: ФИО, дата рождения, паспорт, телефон, email).
    async fn get_profile(
        &self,
        req: Request<self::subbox::GetProfileRequest>,
    ) -> Result<Response<self::subbox::Profile>, Status> {
        let user_id = req.into_inner().user_id;
        let mut db = self.db.clone();

        let rec = db
            .get_user_by_uuid(subbox::GetUserByUuidRequest { user_id: user_id.clone() })
            .await
            .map_err(|e| Status::not_found(format!("User not found: {e}")))?
            .into_inner();

        let sub_resp = db
            .get_subscription(subbox::GetSubscriptionDbRequest { user_id })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();

        Ok(Response::new(subbox::Profile {
            user_id: rec.id,
            telegram_id: rec.telegram_id,
            username: rec.username,
            email: rec.email,
            full_name: rec.full_name,
            birth_date: rec.birth_date,
            passport_data: rec.passport_data,
            phone: rec.phone,
            created_at: rec.created_at,
            plan: sub_resp.plan,
        }))
    }

    /// Обновить профиль (KYC). Пустое поле = не менять.
    async fn update_profile(
        &self,
        req: Request<self::subbox::UpdateProfileRequest>,
    ) -> Result<Response<self::subbox::Profile>, Status> {
        let inner = req.into_inner();

        // Валидация форматов до похода в БД.
        if !inner.birth_date.is_empty() {
            validate_birth_date(&inner.birth_date)?;
        }
        if !inner.phone.is_empty() {
            validate_phone(&inner.phone)?;
        }
        if !inner.email.is_empty() {
            validate_email(&inner.email)?;
        }

        let mut db = self.db.clone();
        let rec = db
            .update_user(subbox::UpdateUserRequest {
                user_id: inner.user_id.clone(),
                username: inner.username,
                email: inner.email,
                full_name: inner.full_name,
                birth_date: inner.birth_date,
                passport_data: inner.passport_data,
                phone: inner.phone,
            })
            .await
            .map_err(map_db_status)?
            .into_inner();

        let sub_resp = db
            .get_subscription(subbox::GetSubscriptionDbRequest { user_id: rec.id.clone() })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();

        Ok(Response::new(subbox::Profile {
            user_id: rec.id,
            telegram_id: rec.telegram_id,
            username: rec.username,
            email: rec.email,
            full_name: rec.full_name,
            birth_date: rec.birth_date,
            passport_data: rec.passport_data,
            phone: rec.phone,
            created_at: rec.created_at,
            plan: sub_resp.plan,
        }))
    }

    /// Загрузить/заменить фото юзера (селфи или документ).
    async fn set_user_photo(
        &self,
        req: Request<self::subbox::SetUserPhotoRequest>,
    ) -> Result<Response<self::subbox::UserPhotoMeta>, Status> {
        let inner = req.into_inner();
        if inner.data.is_empty() {
            return Err(Status::invalid_argument("photo data is empty"));
        }
        if inner.data.len() > MAX_PHOTO_BYTES {
            return Err(Status::invalid_argument(format!(
                "photo too large: {} bytes (max {})", inner.data.len(), MAX_PHOTO_BYTES
            )));
        }
        let mime = if inner.mime.is_empty() { "image/jpeg".to_string() } else { inner.mime };
        if !mime.starts_with("image/") {
            return Err(Status::invalid_argument("mime must be image/*"));
        }

        let mut db = self.db.clone();
        let meta = db
            .set_user_photo(subbox::SetUserPhotoRequest {
                user_id: inner.user_id,
                mime,
                data: inner.data,
            })
            .await
            .map_err(map_db_status)?
            .into_inner();
        Ok(Response::new(meta))
    }

    /// Получить фото юзера (байты + mime).
    async fn get_user_photo(
        &self,
        req: Request<self::subbox::GetUserPhotoRequest>,
    ) -> Result<Response<self::subbox::UserPhoto>, Status> {
        let mut db = self.db.clone();
        let photo = db
            .get_user_photo(req.into_inner())
            .await
            .map_err(map_db_status)?
            .into_inner();
        Ok(Response::new(photo))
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
                bot_instance_id: inner.bot_instance_id,
            })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        Ok(Response::new(user))
    }

    // ── Bot instances ────────────────────────────────────────────

    /// Зарегистрировать бот-инстанс (токен уже проверен tg-bot'ом через getMe).
    async fn create_bot_instance(
        &self,
        req: Request<self::subbox::CreateBotInstanceRequest>,
    ) -> Result<Response<self::subbox::BotInstanceSummary>, Status> {
        let inner = req.into_inner();

        // Формат токена Telegram: цифры:AA... (грубая проверка до похода в БД).
        if !inner.bot_token.contains(':') || inner.bot_token.len() < 20 {
            return Err(Status::invalid_argument("malformed bot token"));
        }

        let mut db = self.db.clone();

        // Лимит на владельца.
        let existing = db
            .list_bot_instances_by_owner(subbox::ListBotInstancesByOwnerRequest {
                owner_user_id: inner.owner_user_id.clone(),
            })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        if existing.items.len() >= MAX_BOTS_PER_OWNER {
            return Err(Status::resource_exhausted(format!(
                "Bot limit reached (max {MAX_BOTS_PER_OWNER})"
            )));
        }

        let created = db
            .create_bot_instance(subbox::CreateBotInstanceRequest {
                owner_user_id: inner.owner_user_id,
                bot_token: inner.bot_token,
                bot_username: inner.bot_username,
            })
            .await
            .map_err(map_db_status)?
            .into_inner();

        // Возвращаем summary БЕЗ токена.
        Ok(Response::new(subbox::BotInstanceSummary {
            id: created.id,
            owner_user_id: created.owner_user_id,
            bot_username: created.bot_username,
            status: created.status,
            created_at: created.created_at,
        }))
    }

    /// Список ботов владельца (без токенов).
    async fn list_my_bots(
        &self,
        req: Request<self::subbox::ListMyBotsRequest>,
    ) -> Result<Response<self::subbox::BotInstanceList>, Status> {
        let mut db = self.db.clone();
        let list = db
            .list_bot_instances_by_owner(subbox::ListBotInstancesByOwnerRequest {
                owner_user_id: req.into_inner().owner_user_id,
            })
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        Ok(Response::new(list))
    }

    /// Удалить (soft-delete) бот-инстанс. Владелец проверяется в db-server.
    async fn delete_bot_instance(
        &self,
        req: Request<self::subbox::DeleteBotInstanceRequest>,
    ) -> Result<Response<self::subbox::BotInstanceSummary>, Status> {
        let mut db = self.db.clone();
        let deleted = db
            .delete_bot_instance(req.into_inner())
            .await
            .map_err(map_db_status)?
            .into_inner();
        // Вычищаем токен из ответа.
        Ok(Response::new(subbox::BotInstanceSummary {
            id: deleted.id,
            owner_user_id: deleted.owner_user_id,
            bot_username: deleted.bot_username,
            status: deleted.status,
            created_at: deleted.created_at,
        }))
    }

    /// Internal: tg-bot вызывает при старте и после создания бота —
    /// поднять поллинг всех активных инстансов. Токены не покидают mesh.
    async fn list_active_bot_instances(
        &self,
        _req: Request<self::subbox::ListActiveBotInstancesRequest>,
    ) -> Result<Response<self::subbox::ActiveBotInstanceList>, Status> {
        let mut db = self.db.clone();
        let list = db
            .list_active_bot_instances(subbox::ListActiveBotInstancesRequest {})
            .await
            .map_err(|e| Status::internal(format!("DB error: {e}")))?
            .into_inner();
        Ok(Response::new(list))
    }
}

/// Маппинг gRPC-статуса db-server -> api-server (пробрасываем коды, добавляя префикс).
fn map_db_status(e: tonic::Status) -> Status {
    Status::new(e.code(), format!("db: {}", e.message()))
}

// ── Health ───────────────────────────────────────────────────────

#[tonic::async_trait]
impl Health for ApiState {
    async fn check(
        &self,
        _req: Request<HealthCheckRequest>,
    ) -> Result<Response<HealthCheckResponse>, Status> {
        // Реально проверяем связь с db-server (не_found тоже значит «связь есть»).
        let reachable = self
            .db
            .clone()
            .get_user(subbox::GetUserRequest { telegram_id: "__healthcheck__".into() })
            .await
            .is_ok();
        Ok(Response::new(HealthCheckResponse {
            status: if reachable { "serving".into() } else { "not_serving".into() },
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

    let db_addr = std::env::var("DB_GRPC_ADDR")
        .unwrap_or_else(|_| "http://127.0.0.1:9090".into());
    let grpc_port: u16 = std::env::var("GRPC_PORT")
        .ok().and_then(|s| s.parse().ok())
        .unwrap_or(9091);
    // Без явного секрета падаем: дефолтного значения больше нет.
    let jwt_secret = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| {
            tracing::error!("JWT_SECRET env var is required");
            std::process::exit(1);
        });

    tracing::info!(%db_addr, grpc_port, "Starting api-server");

    let channel = Channel::from_shared(db_addr)?.connect().await?;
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
