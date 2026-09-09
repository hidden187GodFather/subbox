// tg-bot: Telegram-бот платформы Subbox (главный бот) + фабрика ботов-инстансов
// юзеров (osint-service style: юзер передаёт token своего бота главному —
// и получает бота с дублирующим функционалом).
// Runs in dc-eu. Connects to api-server (dc-ru) via Consul Connect mesh gateway.
// API_GRPC_ADDR defaults to 127.0.0.1:9091 (sidecar localhost).
//
// JWT FLOW: after /start, bot calls api-server.IssueJwt and embeds the token
// in the web link so web-server can authenticate the user.

mod bots;
mod handlers;
mod kyc;

use std::collections::HashMap;
use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::utils::command::BotCommands;
use subbox_proto::subbox::api_service_client::ApiServiceClient;
use tokio::sync::Mutex;
use tonic::transport::Channel;

use bots::BotFarm;

/// Контекст конкретного бота (главный или ребёнок). У каждого Dispatcher свой.
#[derive(Clone)]
pub struct BotContext {
    /// UUID bot_instances; пусто для главного бота.
    pub instance_id: String,
}

/// Общее состояние приложения: gRPC клиент + визарды + ферма ботов.
pub struct AppState {
    pub api: ApiServiceClient<Channel>,
    pub web_url: String,
    /// KYC-визарды: (instance_id, chat_id) -> сессия.
    pub kyc: Mutex<HashMap<(String, i64), kyc::KycSession>>,
    pub farm: BotFarm,
}

pub type SharedState = Arc<AppState>;

#[derive(BotCommands, Clone)]
#[command(rename_rule = "lowercase", description = "Subbox commands")]
enum Command {
    #[command(description = "Регистрация и приветствие")]
    Start,
    #[command(description = "Профиль и верификация (ФИО, паспорт, фото...)")]
    Profile,
    #[command(description = "Заполнить анкету верификации")]
    Fill,
    #[command(description = "Личный кабинет на сайте (JWT-ссылка)")]
    Web,
    #[command(description = "Реферальная ссылка")]
    Referral,
    #[command(description = "Доступный контент")]
    Content,
    #[command(description = "Тарифы подписки")]
    Subscribe,
    #[command(description = "Подключить своего бота: /mybot <token>")]
    MyBot(String),
    #[command(description = "Список моих ботов")]
    MyBots,
    #[command(description = "Отключить бота: /delbot <id>")]
    DelBot(String),
    #[command(description = "Отменить анкету")]
    Cancel,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let bot_token = std::env::var("BOT_TOKEN").expect("BOT_TOKEN is required");
    let api_addr = std::env::var("API_GRPC_ADDR")
        .unwrap_or_else(|_| "http://127.0.0.1:9091".into()); // api-server sidecar
    let web_url = std::env::var("WEB_URL")
        .unwrap_or_else(|_| "https://subbox.example.com".into());

    tracing::info!(%api_addr, "Connecting to api-server via mesh gateway");

    let channel = Channel::from_shared(api_addr)?.connect().await?;
    let api = ApiServiceClient::new(channel);

    let state: SharedState = Arc::new(AppState {
        api,
        web_url,
        kyc: Mutex::new(HashMap::new()),
        farm: BotFarm::new(),
    });
    // Токен главного бота нужен для скачивания файлов (getFile), присланных ему.
    *state.farm.main_bot_token.lock().await = bot_token.clone();

    // Поднимаем поллинг всех сохранённых ботов-инстансов (restart resilience).
    bots::resume_all(&state).await;

    // Главный бот.
    let bot = Bot::new(bot_token);
    tracing::info!("Main bot polling started");

    let handler = teloxide::dptree::entry()
        .branch(
            Update::filter_message()
                .filter_command::<Command>()
                .endpoint(handlers::handle_command),
        )
        .branch(
            Update::filter_message()
                .endpoint(handlers::handle_plain_message),
        );

    let mut dispatcher = Dispatcher::builder(bot, handler)
        .dependencies(teloxide::dptree::deps![state.clone(), BotContext { instance_id: String::new() }])
        .enable_ctrlc_handler()
        .build();

    dispatcher.dispatch().await;

    Ok(())
}
