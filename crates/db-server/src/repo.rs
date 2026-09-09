// Строковые обёртки для строк, возвращаемых sqlx::query_as.

use sqlx::FromRow;

#[derive(FromRow)]
pub struct UserRow {
    pub id: uuid::Uuid,
    pub telegram_id: String,
    pub username: Option<String>,
    pub email: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Полная строка users с KYC-полями (ПД). Только для внутреннего использования.
#[derive(FromRow)]
pub struct UserRecordRow {
    pub id: uuid::Uuid,
    pub telegram_id: String,
    pub username: Option<String>,
    pub email: Option<String>,
    pub full_name: Option<String>,
    pub birth_date: Option<chrono::NaiveDate>,
    pub passport_data: Option<String>,
    pub phone: Option<String>,
    pub bot_instance_id: Option<uuid::Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(FromRow)]
pub struct PhotoMetaRow {
    pub user_id: uuid::Uuid,
    pub mime: String,
    pub size_bytes: i64,
}

#[derive(FromRow)]
pub struct PhotoRow {
    pub user_id: uuid::Uuid,
    pub mime: String,
    pub size_bytes: i64,
    pub data: Vec<u8>,
}

#[derive(FromRow)]
pub struct SubRow {
    pub user_id: uuid::Uuid,
    pub plan: String,
    pub status: String,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(FromRow)]
pub struct ReferralRow {
    pub code: String,
    pub referrer_id: uuid::Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub resolved_user_id: Option<uuid::Uuid>,
}

#[derive(FromRow)]
pub struct ContentRow {
    pub id: uuid::Uuid,
    pub title: String,
    pub body: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub tier: String,
}

#[derive(FromRow)]
pub struct BotInstanceRow {
    pub id: uuid::Uuid,
    pub owner_user_id: uuid::Uuid,
    pub bot_token: String,
    pub bot_username: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}
