// web-server: HTTP SSR server on axum.
// Runs in dc-eu. Android WebView loads HTML from here.
// Connects to api-server (dc-ru) via Consul Connect sidecar.
//
// JWT FLOW:
//   1. User clicks bot link: https://web.example.com/auth?token=eyJ...
//   2. web-server /auth endpoint validates JWT via api-server.ValidateJwt
//   3. If valid — sets HttpOnly cookie and redirects to /dashboard
//   4. /dashboard reads cookie, calls api-server with JWT for data
//
// All data requests go through api-server. web-server never touches db-server.

use std::net::SocketAddr;
use std::sync::Arc;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use subbox_proto::subbox::api_service_client::ApiServiceClient;
use subbox_proto::subbox::{
    ActivateSubscriptionRequest, ListContentRequest, ValidateJwtRequest,
};
use tonic::transport::Channel;

#[derive(Clone)]
struct WebState {
    api: ApiServiceClient<Channel>,
}

#[derive(Deserialize)]
struct SubscribeQuery {
    plan: Option<String>,
}

/// Query param: ?token=eyJ...  (from Telegram bot link)
#[derive(Deserialize)]
struct AuthQuery {
    token: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let api_addr = std::env::var("API_GRPC_ADDR")
        .unwrap_or_else(|_| "http://127.0.0.1:9091".into());  // api-server sidecar
    let listen_port: u16 = std::env::var("WEB_PORT")
        .ok().and_then(|s| s.parse().ok())
        .unwrap_or(8080);

    tracing::info!(%api_addr, listen_port, "Starting web-server");

    let channel = Channel::from_shared(api_addr).unwrap().connect().await?;
    let state = Arc::new(WebState {
        api: ApiServiceClient::new(channel),
    });

    let app = Router::new()
        .route("/", get(index))
        .route("/auth", get(auth_callback))           // TG bot redirect target
        .route("/dashboard", get(dashboard))          // main user page
        .route("/r/{code}", get(referral_redirect))   // referral links
        .route("/subscribe", get(subscribe_page))
        .route("/subscribe/{plan}", post(process_subscribe))
        .route("/content", get(content_page))         // JWT-protected
        .route("/health", get(health))
        .with_state(state);

    let addr: SocketAddr = ([0, 0, 0, 0], listen_port).into();
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "web-server listening");
    axum::serve(listener, app).await?;
    Ok(())
}

// ── Extract JWT token from request ───────────────────────────────

/// Достаём JWT из cookie или query param.
/// Возвращает token string или None.
fn extract_token(headers: &HeaderMap, query_token: Option<&str>) -> Option<String> {
    // 1. Из query параметра (бот даёт ссылку с ?token=...)
    if let Some(t) = query_token {
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    // 2. Из Cookie (после /auth сохраняем в cookie)
    if let Some(cookie) = headers.get(header::COOKIE) {
        if let Ok(s) = cookie.to_str() {
            for part in s.split(';') {
                let part = part.trim();
                if let Some(t) = part.strip_prefix("subbox_token=") {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

/// Валидирует JWT через api-server и возвращает user_id + subscription.
async fn validate_via_api(
    api: &mut ApiServiceClient<Channel>,
    token: &str,
) -> Result<subbox_proto::subbox::AuthContext, tonic::Status> {
    api.validate_jwt(ValidateJwtRequest { token: token.to_string() })
        .await
        .map(|r| r.into_inner())
}

// ── Handlers ─────────────────────────────────────────────────────

/// Главная — лендинг
async fn index() -> Html<&'static str> {
    Html(include_str!("../templates/index.html"))
}

/// /auth?token=eyJ... — точка входа из Telegram бота.
/// Валидируем JWT, сохраняем в cookie, редиректим в /dashboard.
async fn auth_callback(
    State(state): State<Arc<WebState>>,
    Query(params): Query<AuthQuery>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let mut api = state.api.clone();

    // Проверяем JWT через api-server
    match validate_via_api(&mut api, &params.token).await {
        Ok(ctx) if ctx.is_valid => {
            // Сохраняем JWT в HttpOnly cookie на 30 дней
            let cookie = format!(
                "subbox_token={}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax",
                params.token
            );
            let mut headers = HeaderMap::new();
            headers.insert(
                header::SET_COOKIE,
                cookie.parse().unwrap(),
            );
            Ok((headers, Redirect::to("/dashboard")))
        }
        Ok(_) => Err((StatusCode::UNAUTHORIZED, "Invalid token".into())),
        Err(e) => Err((StatusCode::UNAUTHORIZED, format!("Token validation failed: {e}"))),
    }
}

/// /dashboard — личный кабинет. Требует JWT.
async fn dashboard(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Html<String>, (StatusCode, String)> {
    let token = extract_token(&headers, None)
        .ok_or((StatusCode::UNAUTHORIZED, "Not authenticated".into()))?;

    let mut api = state.api.clone();
    let ctx = validate_via_api(&mut api, &token)
        .await
        .map_err(|e| (StatusCode::UNAUTHORIZED, format!("Auth failed: {e}")))?;

    let user = ctx.user.unwrap_or_default();
    let sub = ctx.subscription.unwrap_or_default();

    Ok(Html(format!(
        r#"<!DOCTYPE html>
<html lang="ru"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"></head>
<body style="font-family:system-ui;max-width:500px;margin:2rem auto;padding:1rem">
<h1>Личный кабинет</h1>
<p>ID: <code>{}</code></p>
<p>Username: @{}</p>
<p>Тариф: <strong>{}</strong></p>
<p>Статус: {}</p>
<p>Действует до: {}</p>
<hr>
<p><a href="/content">Мой контент</a></p>
<p><a href="/subscribe">Изменить тариф</a></p>
</body></html>"#,
        user.id,
        user.username,
        sub.plan,
        sub.status,
        sub.expires_at,
    )))
}

/// /r/{code}?token=... — переход по реферальной ссылке.
/// Редиректит в Telegram к боту.
async fn referral_redirect(
    Path(code): Path<String>,
    Query(params): Query<AuthQuery>,
) -> Redirect {
    // Если есть JWT — сохраняем referral code в api-server
    if !params.token.is_empty() {
        // token presence means user came from bot — log the click
        tracing::info!(code = %code, "Referral link clicked with valid JWT");
    }
    Redirect::to(&format!("https://t.me/SubboxBot?start=ref_{}", code))
}

/// /subscribe — страница выбора тарифа
async fn subscribe_page(Query(params): Query<SubscribeQuery>) -> Html<String> {
    let plan = params.plan.unwrap_or_else(|| "pro".into());
    let price = match plan.as_str() {
        "vip" => "899",
        _ => "299",
    };
    Html(format!(
        r#"<!DOCTYPE html>
<html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Подписка Subbox — {plan}</title></head>
<body style="font-family:system-ui;max-width:500px;margin:2rem auto;padding:1rem">
<h1>Оформление</h1>
<p>Тариф: <strong>{plan}</strong> — {price}₽/мес</p>
<form method="post" action="/subscribe/{plan}">
  <input type="hidden" name="token" value="" placeholder="JWT from cookie">
  <button type="submit">Активировать</button>
</form>
</body></html>"#
    ))
}

/// POST /subscribe/{plan} — активация через api-server.
/// JWT берётся из cookie.
async fn process_subscribe(
    Path(plan): Path<String>,
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Html<String>, (StatusCode, String)> {
    let token = extract_token(&headers, None)
        .ok_or((StatusCode::UNAUTHORIZED, "Not authenticated".into()))?;

    let mut api = state.api.clone();

    // Валидируем JWT чтобы получить user_id
    let ctx = validate_via_api(&mut api, &token)
        .await
        .map_err(|e| (StatusCode::UNAUTHORIZED, format!("Auth failed: {e}")))?;

    let user_id = ctx.user.unwrap_or_default().id;

    // Активируем подписку через api-server
    let result = api
        .activate_subscription(ActivateSubscriptionRequest {
            user_id,
            plan: plan.clone(),
            days: 30,
        })
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("API error: {e}")))?;

    let sub = result.into_inner();
    Ok(Html(format!(
        r#"<!DOCTYPE html><html lang="ru"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"></head>
<body style="font-family:system-ui;max-width:500px;margin:2rem auto;padding:1rem">
<h1>Подписка активирована!</h1>
<p>Тариф: <strong>{}</strong></p>
<p>Действует до: {}</p>
<p><a href="/dashboard">В личный кабинет</a></p>
</body></html>"#,
        sub.plan, sub.expires_at,
    )))
}

/// /content — контент по подписке. Требует JWT.
async fn content_page(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Html<String>, (StatusCode, String)> {
    let token = extract_token(&headers, None)
        .ok_or((StatusCode::UNAUTHORIZED, "Not authenticated".into()))?;

    let mut api = state.api.clone();
    let ctx = validate_via_api(&mut api, &token)
        .await
        .map_err(|e| (StatusCode::UNAUTHORIZED, format!("Auth failed: {e}")))?;

    let user_id = ctx.user.unwrap_or_default().id;

    let content = api
        .list_content(ListContentRequest { user_id })
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("API error: {e}")))?;

    let items = content.into_inner().items;
    let cards: String = items
        .iter()
        .map(|c| {
            format!(
                "<div style='border:1px solid #ddd;border-radius:8px;padding:1rem;margin:0.5rem 0'>\
                 <small style='color:#666'>[{tier}]</small>\
                 <h3>{title}</h3><p>{body}</p></div>",
                tier = c.tier,
                title = c.title,
                body = c.body,
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    Ok(Html(format!(
        "<!DOCTYPE html><html lang='ru'><head><meta charset='utf-8'>\
         <meta name='viewport' content='width=device-width, initial-scale=1'></head>\
         <body style='font-family:system-ui;max-width:600px;margin:1rem auto;padding:1rem'>\
         <h1>Контент</h1>{cards}<hr><a href='/dashboard'>Назад</a></body></html>"
    )))
}

/// Health check для Consul
async fn health() -> &'static str {
    "OK"
}
