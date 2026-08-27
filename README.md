# Subbox

Микросервисный кластер Nomad+Consul для SaaS-подписок.
Мультирегиональный: EU + RU. Полностью на Rust.

**Документация:** [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — полная техдокументация
(архитектура, потоки данных, Traefik edge, runbook деплоя, безопасность).

**Edge:** Traefik v3 (Consul Catalog) — конфиг в `infra/traefik/traefik.yml`,
джоба в `infra/jobs/traefik.nomad`, роуты через теги сервиса web-server.

## Архитектура

```
    Регион EU (dc-eu)                      Регион RU (dc-ru)
    ┌───────────────────────┐              ┌───────────────────┐
    │ Consul + Nomad        │◄─WAN gossip─►│ Consul + Nomad    │
    │                       │  mesh GW     │                   │
    │ ┌────────┐ ┌────────┐ │              │ ┌───────────────┐ │
    │ │tg-bot  │ │web-srv │ │              │ │ api-server    │ │
    │ │teloxide│ │ axum   │ │              │ │ JWT, ПД,      │ │
    │ │        │ │ :8080  │ │   gRPC over  │ │ subscriptions  │ │
    │ └────┬───┘ └───┬────┘ │──── mesh ───►│ │ :9091         │ │
    │      │         │      │   gateway    │ └───────┬───────┘ │
    │      │         │      │              │         │ gRPC    │
    │      └─────────┘      │              │ ┌───────▼───────┐ │
    │      both clients     │              │ │ db-server     │ │
    │      → api-server     │              │ │ sqlx raw SQL  │ │
    │      (NOT db-server)  │              │ │ :9090         │ │
    │                       │              │ └───────┬───────┘ │
    │ node.role=eu          │              │         │        │
    └───────────────────────┘              │ ┌───────▼───────┐ │
                                           │ │ PostgreSQL    │ │
                                           │ │ :5432         │ │
                                           │ └───────────────┘ │
                                           │ node.role=ru      │
                                           └───────────────────┘
         ▲
         │ HTTPS
    ┌────┴───────────┐
    │ Android (Tauri)│
    │ Rust + WebView │
    └────────────────┘
```

JWT поток:
1. User /start в боте → tg-bot вызывает api-server.RegisterTelegramUser
2. User /web → tg-bot вызывает api-server.IssueJwt → получает JWT (30 дней)
3. Бот даёт ссылку: web.example.com/auth?token=eyJ...
4. WebView грузит ссылку → web-server /auth → api-server.ValidateJwt
5. При успехе — JWT сохраняется в HttpOnly cookie
6. /dashboard, /content — web-server использует JWT для запросов к api-server

## Компоненты

| Сервис | Крейт | Регион | Технологии |
|--------|-------|--------|------------|
| tg-bot | crates/tg-bot | dc-eu | teloxide 0.13, gRPC client → api-server |
| web-server | crates/web-server | dc-eu | axum 0.8, JWT auth, SSR для WebView |
| api-server | crates/api-server | dc-ru | tonic gRPC, jsonwebtoken, ПД, subscriptions |
| db-server | crates/db-server | dc-ru | tonic gRPC, sqlx, PostgreSQL raw SQL |
| postgres | (container) | dc-ru | postgres:16-alpine |
| proto | crates/proto | shared | tonic-build, prost |
| Android | android/ | client | Tauri 2 Mobile, WebView |

## Поток данных

1. Юзер открывает бота → /start → tg-bot → api-server.RegisterTelegramUser → db-server.CreateUser
2. Юзер запрашивает /web → tg-bot → api-server.IssueJwt → JWT токен (30 дней)
3. Бот даёт ссылку с JWT: web.example.com/auth?token=eyJ...
4. WebView грузит ссылку → web-server /auth → api-server.ValidateJwt → cookie
5. /dashboard → web-server с JWT → api-server.ValidateJwt → профиль + подписка
6. /subscribe → web-server → api-server.ActivateSubscription → db-server.UpdateSubscription
7. /content → web-server с JWT → api-server.ListContent → db-server (фильтр по tier)

## Быстрый деплой

### Принцип: один .nomad файл = один сервис. Constraint = регион.

```bash
# 1. Сборка бинарников (на dev-машине)
cargo build --release -p db-server -p api-server -p tg-bot -p web-server

# 2. Копирование на ноды
scp target/release/db-server  root@RU_NODE:/opt/subbox/bin/
scp target/release/api-server root@RU_NODE:/opt/subbox/bin/
scp target/release/tg-bot     root@EU_NODE:/opt/subbox/bin/
scp target/release/web-server root@EU_NODE:/opt/subbox/bin/

# 3. Деплой (в порядке зависимостей!)
nomad job run infra/jobs/postgres.nomad    # dc-ru — базовый слой
nomad job run infra/jobs/db-server.nomad   # dc-ru — data layer
nomad job run infra/jobs/api-server.nomad  # dc-ru — business logic
nomad job run infra/jobs/tg-bot.nomad      # dc-eu — clients
nomad job run infra/jobs/web-server.nomad  # dc-eu — clients
```

### Перенос сервиса в другой регион

Изменить две строки в .nomad файле:
```hcl
datacenters = ["dc-ru"]            # ← было dc-eu
constraint { attribute = "${meta.node.role}"  value = "ru" }  # ← было eu
```

Затем `nomad job run jobs/tg-bot.nomad`. Nomad остановит старый инстанс и запустит новый в нужном регионе.

## Сборка Android APK

```bash
# Установка Tauri 2 CLI
cargo install tauri-cli --version "^2"

# Инициализация Android-проекта (один раз)
cargo tauri android init

# Сборка APK
cargo tauri android build

# Результат: gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk
```

Требования:
- Android SDK (API 24+)
- Android NDK
- JDK 17+

Подробная инструкция: https://tauri.app/start/prerequisites/

## Локальная разработка

```bash
# Запуск локального PostgreSQL
docker run -d --name subbox-pg -p 5432:5432 \
  -e POSTGRES_USER=subbox -e POSTGRES_PASSWORD=subbox -e POSTGRES_DB=subbox \
  postgres:16-alpine

# Запуск db-server (терминал 1)
DATABASE_URL=postgres://subbox:subbox@127.0.0.1:5432/subbox cargo run -p db-server

# Запуск api-server (терминал 2)
DB_GRPC_ADDR=http://127.0.0.1:9090 JWT_SECRET=dev-secret cargo run -p api-server

# Запуск web-server (терминал 3)
API_GRPC_ADDR=http://127.0.0.1:9091 cargo run -p web-server

# Запуск tg-bot (терминал 4)
BOT_TOKEN=xxx API_GRPC_ADDR=http://127.0.0.1:9091 cargo run -p tg-bot
```

## Структура проекта

```
subbox/
├── Cargo.toml                # workspace root
├── proto/
│   └── subbox.proto          # gRPC контракт: ApiService + DbService + Health
├── crates/
│   ├── proto/                # кодогенерация tonic-build
│   ├── db-server/            # PostgreSQL raw SQL (dc-ru, :9090)
│   │   ├── migrations/       # SQL миграции (sqlx::migrate!)
│   │   └── src/
│   ├── api-server/           # business logic + JWT + ПД (dc-ru, :9091)
│   │   └── src/main.rs
│   ├── tg-bot/               # Telegram бот (dc-eu) → api-server
│   │   └── src/main.rs
│   └── web-server/           # HTTP SSR сервер (dc-eu) → api-server
│       ├── templates/        # HTML шаблоны
│       └── src/main.rs
├── infra/
│   ├── README.md             # Подробная инфра-документация
│   ├── dc-eu/                # EU регион: consul.hcl, nomad.hcl, start.sh
│   ├── dc-ru/                # RU регион: consul.hcl, nomad.hcl, start.sh
│   └── jobs/                 # Параметризованные Nomad job specs
│       ├── postgres.nomad    # PostgreSQL (dc-ru)
│       ├── db-server.nomad   # data layer (dc-ru, :9090)
│       ├── api-server.nomad  # business logic (dc-ru, :9091)
│       ├── tg-bot.nomad      # клиент (dc-eu) → api-server
│       └── web-server.nomad  # клиент (dc-eu) → api-server
└── android/                  # Tauri 2 Mobile приложение
    ├── Cargo.toml
    ├── tauri.conf.json
    └── src/
```
