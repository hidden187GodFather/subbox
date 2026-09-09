// Smoke-тест новых RPC subbox: RegisterTelegramUser -> IssueJwt ->
// UpdateProfile (KYC) -> GetProfile -> SetUserPhoto -> GetUserPhoto ->
// CreateBotInstance -> ListMyBots -> ListActiveBotInstances ->
// DeleteBotInstance. Запуск: cargo run --bin subbox_smoke [api_addr]
use subbox_proto::subbox::api_service_client::ApiServiceClient;
use subbox_proto::subbox::*;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::args().nth(1).unwrap_or_else(|| "http://127.0.0.1:9091".into());
    let mut api = ApiServiceClient::connect(addr.clone()).await?;
    println!("== connected to {addr}");

    // 1. Регистрация
    let tg_id = format!("smoke_{}", std::process::id());
    let user = api.register_telegram_user(RegisterTelegramUserRequest {
        telegram_id: tg_id.clone(),
        username: "smoke_tester".into(),
        bot_instance_id: String::new(),
    }).await?.into_inner();
    println!("1. register ok: id={}", user.id);

    // 2. JWT (теперь с user_id)
    let jwt = api.issue_jwt(IssueJwtRequest { telegram_id: tg_id.clone() }).await?.into_inner();
    println!("2. jwt ok: user_id={} exp={} token_len={}", jwt.user_id, jwt.expires_at, jwt.token.len());
    assert_eq!(jwt.user_id, user.id, "user_id в JWT должен совпадать");

    // 3. ValidateJwt
    let ctx = api.validate_jwt(ValidateJwtRequest { token: jwt.token.clone() }).await?.into_inner();
    println!("3. validate ok: is_valid={} plan={}", ctx.is_valid, ctx.subscription.as_ref().map(|s| s.plan.clone()).unwrap_or_default());

    // 4. UpdateProfile — полный KYC
    let prof = api.update_profile(UpdateProfileRequest {
        user_id: user.id.clone(),
        username: String::new(),
        email: "smoke@tester.dev".into(),
        full_name: "Иван Тест Тестович".into(),
        birth_date: "1990-01-01".into(),
        passport_data: "4509 123456 выдан УФМС".into(),
        phone: "+79991234567".into(),
    }).await?.into_inner();
    println!("4. update_profile ok: fio={} bd={} phone={}", prof.full_name, prof.birth_date, prof.phone);

    // 5. GetProfile — сверяем персист
    let prof2 = api.get_profile(GetProfileRequest { user_id: user.id.clone() }).await?.into_inner();
    assert_eq!(prof2.full_name, "Иван Тест Тестович");
    assert_eq!(prof2.passport_data, "4509 123456 выдан УФМС");
    println!("5. get_profile ok: персист KYC подтверждён");

    // 5b. Негативный тест: кривая дата
    let bad = api.update_profile(UpdateProfileRequest {
        user_id: user.id.clone(),
        username: String::new(),
        email: String::new(),
        full_name: String::new(),
        birth_date: "01.01.1990".into(), // неверный формат
        passport_data: String::new(),
        phone: String::new(),
    }).await;
    assert!(bad.is_err(), "кривая дата должна отклоняться");
    println!("5b. negative ok: кривая birth_date отклонена");

    // 6. Фото
    let fake_jpeg = vec![0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46];
    let meta = api.set_user_photo(SetUserPhotoRequest {
        user_id: user.id.clone(),
        mime: "image/jpeg".into(),
        data: fake_jpeg.clone(),
    }).await?.into_inner();
    println!("6. set_photo ok: size={}", meta.size_bytes);
    let photo = api.get_user_photo(GetUserPhotoRequest { user_id: user.id.clone() }).await?.into_inner();
    assert_eq!(photo.data, fake_jpeg);
    println!("6b. get_photo ok: байты совпали");

    // 7. Bot instance
    let bot = api.create_bot_instance(CreateBotInstanceRequest {
        owner_user_id: user.id.clone(),
        bot_token: "123456789:AASmokeTestTokenAAbbCCddEEffGGhhIIjjKK".into(),
        bot_username: "smoke_child_bot".into(),
    }).await?.into_inner();
    println!("7. create_bot ok: id={} username={}", bot.id, bot.bot_username);

    // 7b. Дубликат токена должен дать already_exists
    let dup = api.create_bot_instance(CreateBotInstanceRequest {
        owner_user_id: user.id.clone(),
        bot_token: "123456789:AASmokeTestTokenAAbbCCddEEffGGhhIIjjKK".into(),
        bot_username: "smoke_child_bot".into(),
    }).await;
    assert!(matches!(dup, Err(ref e) if e.code() == tonic::Code::AlreadyExists), "дубликат токена -> AlreadyExists");
    println!("7b. duplicate token ok: AlreadyExists");

    // 8. ListMyBots
    let my = api.list_my_bots(ListMyBotsRequest { owner_user_id: user.id.clone() }).await?.into_inner();
    println!("8. list_my_bots ok: {} шт, токенов в выдаче нет: {}", my.items.len(), !format!("{my:?}").contains("AASmoke"));

    // 9. ListActiveBotInstances (internal, с токенами)
    let active = api.list_active_bot_instances(ListActiveBotInstancesRequest {}).await?.into_inner();
    println!("9. list_active ok: {} активных", active.items.len());

    // 10. Delete
    let del = api.delete_bot_instance(DeleteBotInstanceRequest {
        owner_user_id: user.id.clone(),
        bot_instance_id: bot.id.clone(),
    }).await?.into_inner();
    println!("10. delete_bot ok: status={}", del.status);

    // 10b. Повторное удаление -> not_found
    let del2 = api.delete_bot_instance(DeleteBotInstanceRequest {
        owner_user_id: user.id.clone(),
        bot_instance_id: bot.id.clone(),
    }).await;
    assert!(matches!(del2, Err(ref e) if e.code() == tonic::Code::NotFound));
    println!("10b. re-delete ok: NotFound");

    // 11. Чужой владелец не может удалить
    let other = api.register_telegram_user(RegisterTelegramUserRequest {
        telegram_id: format!("smoke_other_{}", std::process::id()),
        username: "other".into(),
        bot_instance_id: String::new(),
    }).await?.into_inner();
    let bot2 = api.create_bot_instance(CreateBotInstanceRequest {
        owner_user_id: user.id.clone(),
        bot_token: "987654321:AASecondSmokeTokenXXyyZZwwVVuuTTssRRqq".into(),
        bot_username: "smoke_child2".into(),
    }).await?.into_inner();
    let steal = api.delete_bot_instance(DeleteBotInstanceRequest {
        owner_user_id: other.id.clone(),
        bot_instance_id: bot2.id.clone(),
    }).await;
    assert!(matches!(steal, Err(ref e) if e.code() == tonic::Code::NotFound), "чужой владелец -> NotFound");
    println!("11. ownership ok: чужой не удалил");

    println!("\nALL SMOKE TESTS PASSED");
    Ok(())
}
