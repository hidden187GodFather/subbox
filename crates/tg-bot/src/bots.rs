// Фабрика ботов-инстансов (osint-service style).
// Юзер передаёт token своего бота главному боту (/mybot <token>) —
// мы валидируем его через Telegram getMe, регистрируем инстанс в БД
// и поднимаем поллинг: у ребёнка дублирующийся функционал
// (start/profile/fill/web/referral/content/subscribe), но без
// управления фермой (mybot/mybots/delbot — только у главного).

use std::collections::HashMap;
use std::sync::Arc;
use teloxide::prelude::*;
use tokio::sync::Mutex;
use tonic::transport::Channel;
use subbox_proto::subbox::api_service_client::ApiServiceClient;

use crate::{handlers, BotContext, SharedState};

/// Ответ Telegram getMe.
#[derive(serde::Deserialize)]
pub struct TgMe {
    pub ok: bool,
    pub result: Option<TgMeUser>,
}
#[derive(serde::Deserialize)]
pub struct TgMeUser {
    pub username: Option<String>,
    pub is_bot: Option<bool>,
}

/// Проверить токен через Telegram API (getMe). Возвращает username бота.
pub async fn validate_token_via_getme(token: &str) -> Result<String, String> {
    let client = reqwest::Client::new();
    let resp: TgMe = client
        .get(format!("https://api.telegram.org/bot{token}/getMe"))
        .send()
        .await
        .map_err(|e| format!("Telegram request failed: {e}"))?
        .json()
        .await
        .map_err(|e| format!("Telegram response parse failed: {e}"))?;
    if !resp.ok {
        return Err("Invalid bot token (getMe returned ok=false)".into());
    }
    let user = resp.result.ok_or("getMe returned no result")?;
    if user.is_bot == Some(false) {
        return Err("Token does not belong to a bot".into());
    }
    user.username.ok_or_else(|| "Bot has no username".into())
}

/// Скачать файл из Telegram (для KYC-фото). Токен того бота,
//  которому прислали файл — у ребёнка свой, у главного свой.
pub async fn download_tg_file(bot_token: &str, file_id: &str) -> Result<Vec<u8>, String> {
    #[derive(serde::Deserialize)]
    struct FileResp {
        ok: bool,
        result: Option<TgFile>,
    }
    #[derive(serde::Deserialize)]
    struct TgFile {
        file_path: String,
    }

    let client = reqwest::Client::new();
    let resp: FileResp = client
        .get(format!("https://api.telegram.org/bot{bot_token}/getFile?file_id={file_id}"))
        .send()
        .await
        .map_err(|e| format!("getFile failed: {e}"))?
        .json()
        .await
        .map_err(|e| format!("getFile parse failed: {e}"))?;
    if !resp.ok {
        return Err("getFile returned ok=false".into());
    }
    let path = resp.result.ok_or("no file path")?.file_path;
    let bytes = client
        .get(format!("https://api.telegram.org/file/bot{bot_token}/{path}"))
        .send()
        .await
        .map_err(|e| format!("file download failed: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("file read failed: {e}"))?;
    Ok(bytes.to_vec())
}

/// Запущенный бот-инстанс: хендл таска поллинга + токен (для getFile).
struct RunningBot {
    task: tokio::task::JoinHandle<()>,
    token: String,
}

/// Тип-стиратель: строит диспетчер ребёнка и возвращает future поллинга.
/// dptree внутри боксит хендлеры в dyn, так что тип дерева не тянет
/// за собой типы фьючерсов хендлеров — рекурсию Send ломает tokio::spawn
/// в точке вызова (хендлер не await-ит spawn, а детачит его).
fn build_child_dispatcher_fut(bot: Bot, state: SharedState, instance_id: String) -> impl std::future::Future<Output = ()> + Send {
    let instance_ctx = BotContext { instance_id };

    let handler = teloxide::dptree::entry()
        .branch(
            Update::filter_message()
                .filter_command::<crate::Command>()
                .endpoint(handlers::handle_command),
        )
        .branch(
            Update::filter_message()
                .endpoint(handlers::handle_plain_message),
        );

    let mut dispatcher = Dispatcher::builder(bot, handler)
        .dependencies(teloxide::dptree::deps![state, instance_ctx])
        .build();

    async move {
        dispatcher.dispatch().await;
    }
}

/// Ферма: живые боты-инстансы по UUID.
#[derive(Clone, Default)]
pub struct BotFarm {
    running: Arc<Mutex<HashMap<String, RunningBot>>>,
    /// Токен главного бота — для скачивания файлов, присланных ему.
    pub main_bot_token: Arc<Mutex<String>>,
}

impl BotFarm {
    pub fn new() -> Self {
        Self::default()
    }

    /// Поднять поллинг инстанса. Если уже запущен — ничего не делает.
    pub async fn spawn(&self, state: &SharedState, instance_id: &str, token: &str) {
        let mut running = self.running.lock().await;
        if running.contains_key(instance_id) {
            return;
        }
        let bot = Bot::new(token.to_string());
        let st = state.clone();
        let id = instance_id.to_string();

        let fut = build_child_dispatcher_fut(bot, st, id);
        let task = tokio::spawn(fut);

        running.insert(instance_id.to_string(), RunningBot { task, token: token.to_string() });
        tracing::info!(instance_id, "child bot polling started");
    }

    /// Токен запущенного инстанса (для getFile — файлы качает токеном
    /// того бота, которому их прислали).
    pub async fn token_of(&self, instance_id: &str) -> Option<String> {
        self.running.lock().await.get(instance_id).map(|b| b.token.clone())
    }

    /// Остановить инстанс (при удалении).
    pub async fn stop(&self, instance_id: &str) {
        let bot = self.running.lock().await.remove(instance_id);
        if let Some(b) = bot {
            b.task.abort();
            tracing::info!(instance_id, "child bot polling stopped");
        }
    }

    /// Запущен ли инстанс.
    pub async fn is_running(&self, instance_id: &str) -> bool {
        self.running.lock().await.contains_key(instance_id)
    }
}

/// Поднять все активные инстансы из БД (при старте процесса).
pub async fn resume_all(state: &SharedState) {
    let mut api: ApiServiceClient<Channel> = state.api.clone();
    match api.list_active_bot_instances(subbox_proto::subbox::ListActiveBotInstancesRequest {}).await {
        Ok(resp) => {
            let items = resp.into_inner().items;
            tracing::info!(count = items.len(), "resuming child bots");
            for b in items {
                state.farm.spawn(state, &b.id, &b.bot_token).await;
            }
        }
        Err(e) => {
            // Не фатально: главный бот работает, дети поднимутся после рестарта.
            tracing::error!(error = %e, "Failed to resume child bots");
        }
    }
}
