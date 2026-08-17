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
