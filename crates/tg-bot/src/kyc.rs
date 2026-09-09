// KYC-визард: пошаговый сбор ФИО, даты рождения, паспортных данных,
// телефона, email и фото. Всё уходит в api-server (UpdateProfile /
// SetUserPhoto), который кладёт в PostgreSQL (dc-ru).
//
// Сессия живёт в HashMap<(instance_id, chat_id), KycSession>.

use teloxide::prelude::*;
use teloxide::types::Message;
use crate::SharedState;
use subbox_proto::subbox::{GetProfileRequest, GetUserPhotoRequest, SetUserPhotoRequest, UpdateProfileRequest};

/// Шаги визарда.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    FullName,
    BirthDate,
    Passport,
    Phone,
    Email,
    Photo,
}

/// Анкета, собираемая визардом.
#[derive(Default, Clone)]
pub struct KycSession {
    pub user_id: String,
    pub step: Option<Step>,
    pub full_name: String,
    pub birth_date: String,
    pub passport: String,
    pub phone: String,
    pub email: String,
}

/// Начать визард: user_id берём из IssueJwt (он теперь возвращает UUID).
pub async fn start_kyc(bot: &Bot, chat_id: ChatId, state: &SharedState, tg_id: &str, instance_id: &str) {
    let mut api = state.api.clone();
    let jwt = api
        .issue_jwt(subbox_proto::subbox::IssueJwtRequest { telegram_id: tg_id.to_string() })
        .await;
    let user_id = match jwt {
        Ok(r) => r.into_inner().user_id,
        Err(e) => {
            let _ = bot.send_message(chat_id, format!("Сначала /start. Ошибка: {e}")).await;
            return;
        }
    };
    state.kyc.lock().await.insert(
        (instance_id.to_string(), chat_id.0),
        KycSession { user_id, step: Some(Step::FullName), ..Default::default() },
    );
    let _ = bot
        .send_message(chat_id, "Начинаем верификацию.\n\nШаг 1 из 6: введи ФИО (полностью):\n\n/cancel — прервать")
        .await;
}

/// Показать, что уже заполнено.
pub async fn show_profile(bot: &Bot, chat_id: ChatId, state: &SharedState, user_id: &str) {
    let mut api = state.api.clone();
    let resp = api.get_profile(GetProfileRequest { user_id: user_id.to_string() }).await;
    let text = match resp {
        Ok(p) => {
            let p = p.into_inner();
            let dash = "—";
            let photo = if api.get_user_photo(GetUserPhotoRequest { user_id: p.user_id.clone() }).await.is_ok() {
                "загружено"
            } else {
                "нет"
            };
            format!(
                "🪪 Профиль\n\nФИО: {}\nДата рождения: {}\nПаспорт: {}\nТелефон: {}\nEmail: {}\nФото: {}\nТариф: {}",
                if p.full_name.is_empty() { dash } else { &p.full_name },
                if p.birth_date.is_empty() { dash } else { &p.birth_date },
                if p.passport_data.is_empty() { dash } else { &p.passport_data },
                if p.phone.is_empty() { dash } else { &p.phone },
                if p.email.is_empty() { dash } else { &p.email },
                photo,
                p.plan,
            )
        }
        Err(e) => format!("Не удалось загрузить профиль: {e}"),
    };
    let _ = bot.send_message(chat_id, text).await;
}

/// Сохранить всю анкету одним UpdateProfile.
async fn save_profile(state: &SharedState, s: &KycSession) -> Result<(), tonic::Status> {
    state
        .api
        .clone()
        .update_profile(UpdateProfileRequest {
            user_id: s.user_id.clone(),
            username: String::new(),
            email: s.email.clone(),
            full_name: s.full_name.clone(),
            birth_date: s.birth_date.clone(),
            passport_data: s.passport.clone(),
            phone: s.phone.clone(),
        })
        .await
        .map(|_| ())
}

/// Загрузить фото в api-server.
async fn save_photo(state: &SharedState, user_id: &str, bytes: Vec<u8>) -> Result<(), tonic::Status> {
    state
        .api
        .clone()
        .set_user_photo(SetUserPhotoRequest {
            user_id: user_id.to_string(),
            mime: "image/jpeg".into(),
            data: bytes,
        })
        .await
        .map(|_| ())
}

/// Обработать не-командное сообщение внутри визарда.
/// Возвращает true, если сообщение съедено визардом.
pub async fn handle_kyc_message(
    bot: &Bot,
    msg: &Message,
    state: &SharedState,
    instance_id: &str,
) -> bool {
    let chat_id = msg.chat.id;
    let key = (instance_id.to_string(), chat_id.0);
    let text = msg.text().unwrap_or_default().trim().to_string();

    let mut sessions = state.kyc.lock().await;
    let Some(session) = sessions.get_mut(&key) else {
        return false;
    };
    let Some(step) = session.step else {
        return false;
    };

    match step {
        Step::FullName => {
            if text.len() < 4 {
                let _ = bot.send_message(chat_id, "Слишком короткое ФИО. Попробуй ещё раз:").await;
                return true;
            }
            session.full_name = text;
            session.step = Some(Step::BirthDate);
            let _ = bot.send_message(chat_id, "Шаг 2 из 6: дата рождения в формате ДД.ММ.ГГГГ:").await;
        }
        Step::BirthDate => {
            let iso = chrono::NaiveDate::parse_from_str(&text, "%d.%m.%Y")
                .ok()
                .filter(|d| *d <= chrono::Utc::now().date_naive())
                .map(|d| d.format("%Y-%m-%d").to_string());
            match iso {
                Some(iso) => {
                    session.birth_date = iso;
                    session.step = Some(Step::Passport);
                    let _ = bot.send_message(
                        chat_id,
                        "Шаг 3 из 6: паспортные данные (серия, номер, кем выдан — как удобно):\n\n⚠️ Хранятся в защищённом контуре (dc-ru).",
                    ).await;
                }
                None => {
                    let _ = bot.send_message(chat_id, "Не понял дату. Формат: ДД.ММ.ГГГГ (например 01.01.1990):").await;
                }
            }
        }
        Step::Passport => {
            if text.len() < 6 {
                let _ = bot.send_message(chat_id, "Кажется, слишком коротко. Введи подробнее:").await;
                return true;
            }
            session.passport = text;
            session.step = Some(Step::Phone);
            let _ = bot.send_message(chat_id, "Шаг 4 из 6: телефон в формате +79991234567:").await;
        }
        Step::Phone => {
            let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
            if !text.starts_with('+') || !(10..=15).contains(&digits.len()) {
                let _ = bot.send_message(chat_id, "Телефон должен быть в формате +79991234567. Попробуй ещё:").await;
                return true;
            }
            session.phone = text;
            session.step = Some(Step::Email);
            let _ = bot.send_message(chat_id, "Шаг 5 из 6: email:").await;
        }
        Step::Email => {
            let ok = text.contains('@') && text.split('@').nth(1).is_some_and(|d| d.contains('.'));
            if !ok {
                let _ = bot.send_message(chat_id, "Не похоже на email. Формат: name@example.com").await;
                return true;
            }
            session.email = text;
            session.step = Some(Step::Photo);
            let _ = bot.send_message(chat_id, "Шаг 6 из 6: отправь фото документа или селфи (до 4 МБ).").await;
        }
        Step::Photo => {
            let Some(photo) = msg.photo() else {
                let _ = bot.send_message(chat_id, "Нужно фото. Отправь изображение или /cancel").await;
                return true;
            };
            let Some(file_id) = photo.last().map(|p| p.file.id.clone()) else {
                return true;
            };
            let user_id = session.user_id.clone();
            let snapshot = session.clone();
            // Файл качает токен ТОГО бота, которому его прислали.
            let token = if instance_id.is_empty() {
                state.farm.main_bot_token.lock().await.clone()
            } else {
                state.farm.token_of(instance_id).await.unwrap_or_default()
            };
            match crate::bots::download_tg_file(&token, &file_id).await {
                Ok(bytes) => {
                    // Сначала анкета, потом фото.
                    let prof = save_profile(state, &snapshot).await;
                    let photo = save_photo(state, &user_id, bytes).await;
                    match (prof, photo) {
                        (Ok(()), Ok(())) => {
                            sessions.remove(&key);
                            drop(sessions);
                            let _ = bot
                                .send_message(chat_id, "✅ Верификация завершена! Спасибо.\n\n/profile — посмотреть данные.")
                                .await;
                        }
                        (Err(e), _) | (_, Err(e)) => {
                            let _ = bot
                                .send_message(chat_id, format!("Save failed: {e}. Отправь фото ещё раз или /cancel"))
                                .await;
                        }
                    }
                }
                Err(e) => {
                    let _ = bot.send_message(chat_id, format!("File download failed: {e}")).await;
                }
            }
        }
    }
    true
}

/// Отменить визард для чата.
pub async fn cancel_kyc(state: &SharedState, instance_id: &str, chat_id: i64) -> bool {
    state.kyc.lock().await.remove(&(instance_id.to_string(), chat_id)).is_some()
}
