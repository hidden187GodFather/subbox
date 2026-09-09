// Обработчики команд. Один и тот же набор для главного бота и детей;
// контекст бота (instance_id) отличает их. Фабрика (mybot/mybots/delbot)
// доступна только в главном боте (instance_id пуст).

#![allow(clippy::result_large_err)] // tonic::Status большой, но это стандарт gRPC

use teloxide::prelude::*;
use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};
use crate::{bots, kyc, BotContext, Command, SharedState};

/// Достать user_id через IssueJwt (теперь возвращает UUID без доп. RPC).
async fn user_id_by_tg(state: &SharedState, tg_id: &str) -> Result<String, tonic::Status> {
    let resp = state
        .api
        .clone()
        .issue_jwt(subbox_proto::subbox::IssueJwtRequest { telegram_id: tg_id.to_string() })
        .await?;
    Ok(resp.into_inner().user_id)
}

pub async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    state: SharedState,
    ctx: BotContext,
) -> ResponseResult<()> {
    // В каналах/группах from может отсутствовать — не паникуем, а выходим.
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    let chat_id = msg.chat.id;
    let tg_id = user.id.to_string();
    let username = user.username.clone().unwrap_or_default();
    let is_main = ctx.instance_id.is_empty();

    match cmd {
        Command::Start => {
            let mut api = state.api.clone();
            let created = api
                .register_telegram_user(subbox_proto::subbox::RegisterTelegramUserRequest {
                    telegram_id: tg_id.clone(),
                    username: username.clone(),
                    bot_instance_id: ctx.instance_id.clone(),
                })
                .await;
            let extra = if is_main {
                "\n/mybot <token> — подключить своего бота\n/mybots — мои боты"
            } else {
                "\nЭтот бот подключён через Subbox."
            };
            let text = match created {
                Ok(resp) => format!(
                    "Привет, @{}!\n\nТы зарегистрирован в Subbox.\nID: {}\n\n/profile — профиль и верификация\n/fill — анкета (ФИО, паспорт, фото...)\n/web — личный кабинет\n/subscribe — оформить подписку\n/referral — реферальная ссылка\n/content — доступный контент{extra}",
                    username,
                    resp.into_inner().id
                ),
                Err(e) => format!("Ошибка регистрации: {e}"),
            };
            bot.send_message(chat_id, text).await?;
        }

        Command::Profile => {
            match user_id_by_tg(&state, &tg_id).await {
                Ok(uid) => kyc::show_profile(&bot, chat_id, &state, &uid).await,
                Err(e) => {
                    bot.send_message(chat_id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Fill => {
            kyc::start_kyc(&bot, chat_id, &state, &tg_id, &ctx.instance_id).await;
        }

        Command::Cancel => {
            if kyc::cancel_kyc(&state, &ctx.instance_id, chat_id.0).await {
                bot.send_message(chat_id, "Анкета отменена. Данные не сохранены.").await?;
            }
        }

        // /web — выдаёт ссылку на web-frontend с встроенным JWT.
        Command::Web => {
            let mut api = state.api.clone();
            let jwt_resp = api
                .issue_jwt(subbox_proto::subbox::IssueJwtRequest { telegram_id: tg_id })
                .await;
            match jwt_resp {
                Ok(jwt) => {
                    let inner = jwt.into_inner();
                    let link = format!("{}/auth?token={}", state.web_url, inner.token);
                    bot.send_message(
                        chat_id,
                        format!("🔒 Личный кабинет:\n{link}\n\nСсылка действительна 30 дней."),
                    ).await?;
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Referral => {
            let mut api = state.api.clone();
            let jwt_resp = api
                .issue_jwt(subbox_proto::subbox::IssueJwtRequest { telegram_id: tg_id.clone() })
                .await;
            match jwt_resp {
                Ok(jwt) => {
                    let inner = jwt.into_inner();
                    let ref_resp = api
                        .create_referral(subbox_proto::subbox::CreateReferralRequest {
                            referrer_id: inner.user_id.clone(),
                        })
                        .await;
                    match ref_resp {
                        Ok(r) => {
                            let code = r.into_inner().code;
                            // Ссылка содержит и referral code, и JWT.
                            let link = format!("{}/r/{}?token={}", state.web_url, code, inner.token);
                            bot.send_message(
                                chat_id,
                                format!("🔗 Реферальная ссылка:\n{link}\n\nДелись ей — получай бонусы!"),
                            ).await?;
                        }
                        Err(e) => {
                            bot.send_message(chat_id, format!("Ошибка: {e}")).await?;
                        }
                    }
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Content => {
            let mut api = state.api.clone();
            let jwt_resp = api
                .issue_jwt(subbox_proto::subbox::IssueJwtRequest { telegram_id: tg_id.clone() })
                .await;
            match jwt_resp {
                Ok(jwt) => {
                    let user_id = jwt.into_inner().user_id;
                    let content = api
                        .list_content(subbox_proto::subbox::ListContentRequest { user_id })
                        .await;
                    match content {
                        Ok(c) => {
                            let items = c.into_inner().items;
                            if items.is_empty() {
                                bot.send_message(chat_id, "Пока нет доступного контента.").await?;
                            } else {
                                let text: String = items
                                    .iter()
                                    .map(|c| format!("[{}] {}\n{}\n", c.tier, c.title, c.body))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                bot.send_message(chat_id, text).await?;
                            }
                        }
                        Err(e) => {
                            bot.send_message(chat_id, format!("Ошибка: {e}")).await?;
                        }
                    }
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("Сначала /start. Ошибка: {e}")).await?;
                }
            }
        }

        Command::Subscribe => {
            let keyboard = InlineKeyboardMarkup::new(vec![
                vec![InlineKeyboardButton::url(
                    "Pro — 299 ₽/мес",
                    reqwest::Url::parse(&format!("{}/subscribe?plan=pro", state.web_url)).unwrap(),
                )],
                vec![InlineKeyboardButton::url(
                    "VIP — 899 ₽/мес",
                    reqwest::Url::parse(&format!("{}/subscribe?plan=vip", state.web_url)).unwrap(),
                )],
            ]);
            bot.send_message(chat_id, "Выбери тариф:")
                .reply_markup(keyboard)
                .await?;
        }

        // ── Фабрика ботов: только главный бот ─────────────────────

        Command::MyBot(token) if is_main => {
            let token = token.trim().to_string();
            if token.is_empty() {
                bot.send_message(chat_id, "Использование: /mybot <bot_token>\n\nТокен выдаёт @BotFather.").await?;
                return Ok(());
            }
            // 1) Валидируем токен через Telegram getMe.
            match bots::validate_token_via_getme(&token).await {
                Ok(bot_username) => {
                    // 2) user_id владельца.
                    let Ok(owner) = user_id_by_tg(&state, &tg_id).await else {
                        bot.send_message(chat_id, "Сначала /start.").await?;
                        return Ok(());
                    };
                    // 3) Регистрируем инстанс (лимит проверяет api-server).
                    let mut api = state.api.clone();
                    let created = api
                        .create_bot_instance(subbox_proto::subbox::CreateBotInstanceRequest {
                            owner_user_id: owner,
                            bot_token: token.clone(),
                            bot_username: bot_username.clone(),
                        })
                        .await;
                    match created {
                        Ok(inst) => {
                            let inst = inst.into_inner();
                            // 4) Поднимаем поллинг (детачим, чтобы не тянуть
                            //    рекурсивный Send-вывод диспетчера в хендлер).
                            let st = state.clone();
                            let inst_id = inst.id.clone();
                            tokio::spawn(async move {
                                st.farm.spawn(&st, &inst_id, &token).await;
                            });
                            bot.send_message(
                                chat_id,
                                format!(
                                    "✅ Бот @{bot_username} подключён!\n\nID: {}\nТеперь у него тот же функционал: /start /profile /fill /web /referral /content /subscribe.\n/mybots — список, /delbot <id> — отключить.",
                                    inst.id
                                ),
                            ).await?;
                        }
                        Err(e) => {
                            bot.send_message(chat_id, format!("Не удалось подключить: {e}")).await?;
                        }
                    }
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("Токен не прошел проверку: {e}")).await?;
                }
            }
        }

        Command::MyBots if is_main => {
            let Ok(owner) = user_id_by_tg(&state, &tg_id).await else {
                bot.send_message(chat_id, "Сначала /start.").await?;
                return Ok(());
            };
            let mut api = state.api.clone();
            match api
                .list_my_bots(subbox_proto::subbox::ListMyBotsRequest { owner_user_id: owner })
                .await
            {
                Ok(list) => {
                    let items = list.into_inner().items;
                    if items.is_empty() {
                        bot.send_message(chat_id, "Пока нет подключённых ботов. /mybot <token>").await?;
                    } else {
                        let mut text = String::from("🤖 Твои боты:\n\n");
                        for b in items {
                            let running = if state.farm.is_running(&b.id).await { "🟢 работает" } else { "🔴 остановлен" };
                            text.push_str(&format!("@{} — {} — {} ({})\n", b.bot_username, &b.id[..8], running, b.status));
                        }
                        text.push_str("\n/delbot <id> — отключить бота");
                        bot.send_message(chat_id, text).await?;
                    }
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("Ошибка: {e}")).await?;
                }
            }
        }

        Command::DelBot(id) if is_main => {
            let id = id.trim().to_string();
            let Ok(owner) = user_id_by_tg(&state, &tg_id).await else {
                bot.send_message(chat_id, "Сначала /start.").await?;
                return Ok(());
            };
            let mut api = state.api.clone();
            match api
                .delete_bot_instance(subbox_proto::subbox::DeleteBotInstanceRequest {
                    owner_user_id: owner,
                    bot_instance_id: id.clone(),
                })
                .await
            {
                Ok(summary) => {
                    state.farm.stop(&summary.into_inner().id).await;
                    bot.send_message(chat_id, "Бот отключён и удалён.").await?;
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("Ошибка: {e}")).await?;
                }
            }
        }

        // Ребёнку фабрика недоступна.
        Command::MyBot(_) | Command::MyBots | Command::DelBot(_) => {
            bot.send_message(chat_id, "Управление ботами доступно в главном боте Subbox.").await?;
        }
    }

    Ok(())
}

/// Не-командные сообщения: KYC-визард или подсказка.
pub async fn handle_plain_message(
    bot: Bot,
    msg: Message,
    state: SharedState,
    ctx: BotContext,
) -> ResponseResult<()> {
    // В каналах from может отсутствовать.
    let Some(_user) = msg.from.as_ref() else {
        return Ok(());
    };
    if kyc::handle_kyc_message(&bot, &msg, &state, &ctx.instance_id).await {
        return Ok(());
    }
    bot.send_message(msg.chat.id, "Не понял команду. /start — меню.").await?;
    Ok(())
}
