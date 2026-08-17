// tg-bot: Telegram bot for audience acquisition and subscription distribution.
// Runs in dc-eu. Connects to api-server (dc-ru) via Consul Connect mesh gateway.
// API_GRPC_ADDR defaults to 127.0.0.1:9091 (sidecar localhost).
//
// JWT FLOW: after /start, bot calls api-server.IssueJwt and embeds the token
// in the web link so web-server can authenticate the user.

use teloxide::prelude::*;
use teloxide::utils::command::BotCommands;
use subbox_proto::subbox::api_service_client::ApiServiceClient;
use subbox_proto::subbox::{
    CreateReferralRequest, GetSubscriptionRequest,
    IssueJwtRequest, ListContentRequest, RegisterTelegramUserRequest,
    ValidateJwtRequest,
};
use tonic::transport::Channel;

/// Bot state: gRPC client to api-server.
#[derive(Clone)]
struct BotState {
    api: ApiServiceClient<Channel>,
    web_url: String,
}

#[derive(BotCommands, Clone)]
#[command(rename_rule = "lowercase", description = "Subbox commands")]
enum Command {
    #[command(description = "Start and register")]
    Start,
    #[command(description = "Get referral link with JWT auth")]
    Referral,
    #[command(description = "Available content")]
    Content,
    #[command(description = "Choose subscription plan")]
    Subscribe,
    #[command(description = "Get personal web link with JWT")]
    Web,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let bot_token = std::env::var("BOT_TOKEN").expect("BOT_TOKEN is required");
    let api_addr = std::env::var("API_GRPC_ADDR")
        .unwrap_or_else(|_| "http://127.0.0.1:9091".into());  // api-server sidecar
    let web_url = std::env::var("WEB_URL")
        .unwrap_or_else(|_| "https://subbox.example.com".into());

    tracing::info!(%api_addr, "Connecting to api-server via mesh gateway");

    let channel = Channel::from_shared(api_addr).unwrap().connect().await?;
    let api = ApiServiceClient::new(channel);
    let state = BotState { api, web_url };

    let bot = Bot::new(bot_token);

    Command::repl(bot, move |bot, msg, cmd| {
        let state = state.clone();
        async move { handle_command(bot, msg, cmd, state).await }
    })
    .await;

    Ok(())
}

async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    state: BotState,
) -> ResponseResult<()> {
    let user = msg.from.as_ref().unwrap();
    let tg_id = user.id.to_string();
    let username = user.username.clone().unwrap_or_default();

    match cmd {
        Command::Start => {
            let mut api = state.api.clone();
            // Регистрируем юзера через api-server
            let created = api
                .register_telegram_user(RegisterTelegramUserRequest {
                    telegram_id: tg_id.clone(),
                    username: username.clone(),
                })
                .await;

            let text = match created {
                Ok(resp) => format!(
                    "Привет, @{}!\n\n\
                     Ты зарегистрирован в Subbox.\n\
                     ID: {}\n\n\
                     /web — личный кабинет (с JWT-авторизацией)\n\
                     /subscribe — оформить подписку\n\
                     /referral — реферальная ссылка\n\
                     /content — доступный контент",
                    username,
                    resp.into_inner().id
                ),
                Err(e) => format!("Ошибка регистрации: {e}"),
            };
            bot.send_message(msg.chat.id, text).await?;
        }

        // /web — выдаёт ссылку на web-frontend с встроенным JWT.
        // Пользователь кликает и попадает в личный кабинет без логина/пароля.
        Command::Web => {
            let mut api = state.api.clone();
            // Выпускаем JWT для этого юзера
            let jwt_resp = api.issue_jwt(IssueJwtRequest { telegram_id: tg_id }).await;
            match jwt_resp {
                Ok(jwt) => {
                    let token = jwt.into_inner().token;
                    let link = format!("{}/auth?token={}", state.web_url, token);
                    bot.send_message(
                        msg.chat.id,
                        format!("🔒 Личный кабинет:\n{link}\n\nСсылка действительна 30 дней."),
                    ).await?;
                }
                Err(e) => {
                    bot.send_message(msg.chat.id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Referral => {
            let mut api = state.api.clone();
            // Сначала получаем JWT (реферальная ссылка должна содержать токен)
            let jwt_resp = api.issue_jwt(IssueJwtRequest { telegram_id: tg_id.clone() }).await;
            match jwt_resp {
                Ok(jwt) => {
                    let token = jwt.into_inner().token;
                    // Выпускаем реферальный код
                    // Нужен user_id — получаем через JWT validation (через api)
                    let auth = api
                        .validate_jwt(subbox_proto::subbox::ValidateJwtRequest { token: token.clone() })
                        .await;
                    match auth {
                        Ok(ctx) => {
                            let user_id = ctx.into_inner().user.unwrap_or_default().id;
                            let ref_resp = api
                                .create_referral(CreateReferralRequest { referrer_id: user_id })
                                .await;
                            match ref_resp {
                                Ok(r) => {
                                    let code = r.into_inner().code;
                                    // Ссылка содержит и referral code и JWT
                                    let link = format!("{}/r/{}?token={}", state.web_url, code, token);
                                    bot.send_message(
                                        msg.chat.id,
                                        format!("🔗 Реферальная ссылка:\n{link}\n\nДелись ей — получай бонусы!"),
                                    ).await?;
                                }
                                Err(e) => {
                                    bot.send_message(msg.chat.id, format!("Ошибка: {e}")).await?;
                                }
                            }
                        }
                        Err(e) => {
                            bot.send_message(msg.chat.id, format!("Ошибка авторизации: {e}")).await?;
                        }
                    }
                }
                Err(e) => {
                    bot.send_message(msg.chat.id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Content => {
            let mut api = state.api.clone();
            // Получаем JWT, затем запрашиваем контент
            let jwt_resp = api.issue_jwt(IssueJwtRequest { telegram_id: tg_id }).await;
            match jwt_resp {
                Ok(jwt) => {
                    let token = jwt.into_inner().token;
                    let auth = api
                        .validate_jwt(subbox_proto::subbox::ValidateJwtRequest { token })
                        .await;
                    match auth {
                        Ok(ctx) => {
                            let user_id = ctx.into_inner().user.unwrap_or_default().id;
                            let content = api.list_content(ListContentRequest { user_id }).await;
                            match content {
                                Ok(c) => {
                                    let items = c.into_inner().items;
                                    if items.is_empty() {
                                        bot.send_message(msg.chat.id, "Пока нет доступного контента.").await?;
                                    } else {
                                        let text: String = items
                                            .iter()
                                            .map(|c| format!("[{}] {}\n{}\n", c.tier, c.title, c.body))
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        bot.send_message(msg.chat.id, text).await?;
                                    }
                                }
                                Err(e) => { bot.send_message(msg.chat.id, format!("Ошибка: {e}")).await?; }
                            }
                        }
                        Err(e) => { bot.send_message(msg.chat.id, format!("Ошибка: {e}")).await?; }
                    }
                }
                Err(e) => {
                    bot.send_message(msg.chat.id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Subscribe => {
            use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};
            let keyboard = InlineKeyboardMarkup::new(vec![
                vec![InlineKeyboardButton::url(
                    "Pro — 299/mes",
                    reqwest::Url::parse(&format!("{}/subscribe?plan=pro", state.web_url)).unwrap(),
                )],
                vec![InlineKeyboardButton::url(
                    "VIP — 899/mes",
                    reqwest::Url::parse(&format!("{}/subscribe?plan=vip", state.web_url)).unwrap(),
                )],
            ]);
            bot.send_message(msg.chat.id, "Выбери тариф:")
                .reply_markup(keyboard)
                .await?;
        }
    }

    Ok(())
}
