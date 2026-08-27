# Subbox — Полная техническая документация

> Версия документа: 1.0 (август 2026). Соответствует коммиту c8094ac.
> Статус: MVP, все крейты собираются `cargo build --release`.

## 1. Обзор проекта

**Subbox** — мультирегиональный SaaS для продажи подписок на эксклюзивный контент.
Пользователи приходят через Telegram-бота, получают JWT и работают с личным
кабинетом (SSR web) в WebView Android-приложения (Tauri 2).

| Решение | Выбор | Причина |
|---|---|---|
| Язык | Rust (workspace, 6 крейтов) | Единый стек, низкое потребление памяти |
| Оркестрация | HashiCorp Nomad | Проще K8s для команды из 2 человек |
| Discovery + mesh | Consul + Consul Connect | WAN gossip между регионами, mTLS sidecar'ы |
| Edge / reverse proxy | Traefik v3 + Consul Catalog | Автообнаружение сервисов из Consul, ACME |
| БД | PostgreSQL 16 (alpine) | sqlx raw SQL, UUID PK |
| gRPC | tonic 0.12 + prost 0.13 | Контракт в одном .proto |
| Клиент | Tauri 2 Mobile (Android) | WebView поверх web-server SSR |
| Git | bare repo на GIT-Oberig | Командный git-сервер, git-shell юзеры |

### Регионы

- **dc-eu** (например, Hetzner Финляндия) — tg-bot, web-server, Traefik edge.
- **dc-ru** (например, Selectel RU) — api-server, db-server, PostgreSQL.
- Правило: персональные данные и БД не покидают dc-ru.

## 2. Архитектура

```
    Android (Tauri 2 WebView)
            │ HTTPS 443
            ▼
    ┌─ dc-eu (edge) ──────────────────────────────────────┐
    │  Traefik v3 (Consul Catalog, ACME)                  │
    │    subbox.example.com → web-server :8080            │
    │                                                      │
    │  tg-bot (teloxide)      web-server (axum, :8080)    │
    │        │ gRPC                │ gRPC                  │
    │        ▼                     ▼                       │
    │  Connect sidecar 127.0.0.1:9091 (upstream api-server)│
    │  mesh gateway ────────── WAN gossip + mTLS ──────────┼───┐
    └──────────────────────────────────────────────────────┘   │
                                                              │
    ┌─ dc-ru (data) ──────────────────────────────────────┐   │
    │  mesh gateway ◄──────────────────────────────────────┼───┘
    │  Connect sidecar → api-server :9091 (tonic gRPC)    │
    │                          │ gRPC (sidecar :9090)      │
    │  PostgreSQL :5432 ◄─ db-server :9090 (sqlx raw SQL) │
    └──────────────────────────────────────────────────────┘
```

### Терминология

- **ПД** — персональные данные (users.email, username). Только dc-ru.
- **Mesh gateway** — Consul Connect gateway для cross-region mTLS.
- **Tier** — уровень контента: free / pro / vip.
- **JWT** — HS256, срок 30 дней, claims: `sub` (user UUID), `tg` (telegram_id), `exp`.

## 3. Потоки данных

### 3.1 Онбординг

```
Юзер /start в боте
  → tg-bot → api-server.RegisterTelegramUser
  → db-server.CreateUser (upsert по telegram_id)
  → PostgreSQL INSERT ... ON CONFLICT DO UPDATE ... RETURNING
```

### 3.2 JWT-поток (вход в веб-кабинет)

```
Юзер /web в боте
  → tg-bot → api-server.IssueJwt(telegram_id)
  → api-server: GetUser → подпись HS256 (JWT_SECRET), exp = now + 30 дней
  → бот присылает ссылку https://subbox.example.com/auth?token=eyJ...
  → WebView → Traefik → web-server /auth
  → web-server → api-server.ValidateJwt → AuthContext {user, subscription, is_valid}
  → Set-Cookie: subbox_token=...; HttpOnly → redirect /dashboard
```

### 3.3 Рефералы

```
Юзер /referral
  → tg-bot → IssueJwt → ValidateJwt → CreateReferral(referrer_id)
  → db-server: INSERT referrals (code = случайные 8 символов)
  → ссылка {WEB_URL}/r/{code}?token=eyJ...

Новый юзер по ссылке /r/{code}
  → web-server → api-server.ResolveReferral(code)
  → db-server: UPDATE referrals SET resolved_user_id
  → redirect /dashboard
```

### 3.4 Подписки и контент

```
POST /subscribe/{plan}
  → web-server → api-server.ActivateSubscription(user_id, plan, days)
  → db-server.UpdateSubscription → PostgreSQL

GET /content (JWT из cookie)
  → web-server → api-server.ListContent(user_id)
  → db-server.ListContent — фильтр по tier подписки юзера
```

### 3.5 Traefik edge — маршруты

| Host | Backend (Consul Catalog) | Назначение |
|---|---|---|
| subbox.example.com | web-server :8080 | ЛК, SSR страницы |
| traefik.example.com | dashboard (BasicAuth) | Админка edge |

Внешний трафик — только через Traefik (80/443), ACME HTTP-01.
gRPC-эндпоинт api-server наружу не публикуется: мобильный клиент
ходит через web-server; прямой gRPC извне — опция на будущее (h2c).

## 4. Сервисы (крейты)

### 4.1 proto (crates/proto)

- Генерация tonic-build/prost из `proto/subbox.proto`.
- 3 сервиса: **ApiService** (11 RPC), **DbService** (7 RPC), **Health**.
- Сообщения: User, Subscription, Referral, Content, Profile, AuthContext, JwtResponse.
- Контракт — единственный источник истины, изменения назад-совместимые.
- Протокод: комментарии в .proto — только ASCII (кириллица ломает protoc).

### 4.2 api-server (crates/api-server)

- Бизнес-логика + JWT. dc-ru, gRPC :9091.
- env: `DB_GRPC_ADDR` (default http://127.0.0.1:9090), `GRPC_PORT`=9091, `JWT_SECRET`.
- IssueJwt: GetUser(telegram_id) → sign HS256.
- ValidateJwt: decode → GetUser → GetSubscription → AuthContext.
- GetProfile/UpdateProfile — заглушки (TODO: GetUserByUuid rpc в db-server).
- Инвариант: tg-bot и web-server ходят ТОЛЬКО сюда, никогда в db-server.

### 4.3 db-server (crates/db-server)

- Raw SQL слой. dc-ru, gRPC :9090.
- env: `DATABASE_URL`, `GRPC_PORT`=9090, `RUST_LOG`.
- sqlx::query_as по UserRow/SubRow/ReferralRow/ContentRow (repo.rs).
- Миграции: migrations/001_init.sql — users, subscriptions, referrals, content;
  индексы: subscriptions(status), content(tier), referrals(referrer_id).
- CreateUser — upsert по telegram_id.

### 4.4 tg-bot (crates/tg-bot)

- teloxide 0.13, long polling. dc-eu.
- env: `BOT_TOKEN` (обязателен), `API_GRPC_ADDR` (sidecar :9091), `WEB_URL`.
- Команды: /start (регистрация), /web (JWT-ссылка), /referral, /content, /subscribe.

### 4.5 web-server (crates/web-server)

- axum 0.8 SSR. dc-eu, HTTP :8080.
- env: `API_GRPC_ADDR` (sidecar :9091), `WEB_PORT`=8080.
- Маршруты: `/`, `/auth`, `/dashboard`, `/r/{code}`, `/subscribe`,
  `/subscribe/{plan}` POST, `/content`, `/health`.
- JWT: из `?token=` (разово) или cookie `subbox_token` (HttpOnly).

### 4.6 android/ (Tauri 2)

- WebView грузит https://subbox.example.com (окно 420×900).
- frontendDist = crates/web-server/templates, CSP задан в tauri.conf.json.
- Нативный код минимален; плагины (push, biometrics) — по мере надобности.

## 5. Инфраструктура

### 5.1 Nomad

- Принцип: один .nomad файл = один сервис; регион задают `datacenters` + constraint.
- `constraint { attribute = "${meta.node.role}" value = "eu"|"ru" }`.
- raw_exec для Rust-бинарников (/opt/subbox/bin/), docker для PostgreSQL.
- Ресурсы: postgres 1 CPU / 1 GB; сервисы 500 MHz / 256 MB.
- Restart: 5 попыток / 30m, delay 15s, mode=delay.

### 5.2 Consul

- dc-eu и dc-ru — по single-node серверу (bootstrap_expect=1).
- Связывание: `consul join -wan <IP_другого_региона>`.
- Connect включён; порты: HTTP 8500, gRPC 8502, DNS 8600, WAN 8302.
- Prod-чеклист: ACL, gossip encrypt, mTLS Nomad RPC, Vault для секретов.

### 5.3 Порты (сводка)

| Сервис | Порт | Протокол | Доступ |
|---|---|---|---|
| web-server | 8080 | HTTP | через Traefik |
| api-server | 9091 | gRPC | mesh only |
| db-server | 9090 | gRPC | mesh only |
| PostgreSQL | 5432 | TCP | localhost (dc-ru) |
| Consul HTTP/DNS | 8500 / 8600 | — | localhost админ |
| Nomad | 4646 | HTTP | localhost админ |
| Traefik | 80 / 443 | HTTP(S) | публичный |

## 6. Traefik v3 (edge, dc-eu)

### 6.1 Решение

Traefik v3 в режиме **Consul Catalog provider**: сам читает сервисы из Consul
(dc-eu) и заводит роутеры. Nomad-джоба регистрирует web-server в Consul —
Traefik подхватывает автоматически, без правок конфига при деплое.

### 6.2 Конфигурация (traefik/traefik.yml, статическая)

```yaml
global:
  checkNewVersion: false
  sendAnonymousUsage: false

entryPoints:
  web:
    address: ":80"
    http:
      redirections:
        entryPoint:
          to: websecure
          scheme: https
  websecure:
    address: ":443"
    http:
      tls:
        certResolver: le
  traefik-ep:
    address: ":8081"   # dashboard, только localhost/VPN

providers:
  consulCatalog:
    exposedByDefault: false
    prefix: "traefik"
    endpoint:
      address: "127.0.0.1:8500"

certificatesResolvers:
  le:
    acme:
      email: admin@example.com
      storage: /opt/subbox/traefik/acme.json
      httpChallenge:
        entryPoint: web

api:
  dashboard: true
  insecure: false

log:
  level: INFO
accessLog: {}
```

### 6.3 Метки сервиса (динамические, через Nomad)

В job-спеку web-server добавляются Consul-теги:

```hcl
service {
  name = "web-server"
  port = "http"
  provider = "consul"

  tags = [
    "traefik.enable=true",
    "traefik.http.routers.subbox-web.rule=Host(`subbox.example.com`)",
    "traefik.http.routers.subbox-web.entrypoints=websecure",
    "traefik.http.routers.subbox-web.tls.certresolver=le",
    "traefik.http.services.subbox-web.loadbalancer.server.port=8080",
  ]
}
```

### 6.4 Джоба Traefik (infra/jobs/traefik.nomad, кратко)

```hcl
job "traefik" {
  datacenters = ["dc-eu"]
  type        = "service"
  constraint { attribute = "${meta.node.role}" value = "eu" }

  group "edge" {
    count = 1
    network {
      mode = "bridge"
      port "http"  { static = 80 }
      port "https" { static = 443 }
      port "admin" { static = 8081 }
    }
    task "traefik" {
      driver = "docker"
      config {
        image = "traefik:v3.1"
        ports = ["http", "https", "admin"]
        volumes = [
          "/opt/subbox/traefik/traefik.yml:/etc/traefik/traefik.yml:ro",
          "/opt/subbox/traefik/acme.json:/acme.json",
        ]
      }
      env { TRAEFIK_CONFIG_FILE = "/etc/traefik/traefik.yml" }
      resources { cpu = 500  memory = 256 }
    }
  }
}
```

### 6.5 Порядок запуска edge

1. `mkdir -p /opt/subbox/traefik && touch acme.json && chmod 600 acme.json`
2. Положить traefik.yml (§6.2).
3. `nomad job run infra/jobs/traefik.nomad`
4. Проверка: `curl -I https://subbox.example.com/health` после деплоя web-server.

## 7. Деплой (runbook)

### 7.1 Сборка

```bash
cargo build --release -p proto -p db-server -p api-server -p tg-bot -p web-server
```

### 7.2 Раскладка бинарников

```bash
scp target/release/db-server  root@RU_NODE:/opt/subbox/bin/
scp target/release/api-server root@RU_NODE:/opt/subbox/bin/
scp target/release/tg-bot     root@EU_NODE:/opt/subbox/bin/
scp target/release/web-server root@EU_NODE:/opt/subbox/bin/
```

### 7.3 Запуск кластеров

```bash
# EU-нода
cd infra/dc-eu && ./start.sh
# RU-нода
cd infra/dc-ru && ./start.sh
# Связать регионы (на EU, IP_RU = публичный IP RU-ноды)
consul join -wan <IP_RU>
consul members -wan   # ждём оба сервера: eu.server, ru.server
```

### 7.4 Деплой джоб

```bash
# RU-нода
nomad job run infra/jobs/postgres.nomad
nomad job run infra/jobs/db-server.nomad
nomad job run infra/jobs/api-server.nomad
# EU-нода
nomad job run infra/jobs/web-server.nomad
nomad job run infra/jobs/tg-bot.nomad
nomad job run infra/jobs/traefik.nomad
```

### 7.5 Секреты (prod)

BOT_TOKEN, DATABASE_URL, JWT_SECRET — сейчас в job-спеках-заглушках.
В prod: Nomad Secure Variables или Vault; пароль PG — из Vault.

### 7.6 Перенос сервиса между регионами

В job-спеке поменять `datacenters` и `value = "eu" ↔ "ru"`, затем
`nomad job run <файл>` — Nomad сам перепланирует аллокацию.

## 8. Git

- Основной remote: `gitea-z` → ssh://ZingBolt@2.27.203.129:2122/opt/git/project.git
  (bare, ветка master; локальная main трекает gitea-z/master).
- Зеркало: GitHub hidden187GodFather/subbox (origin).
- Бэкап стартового коммита: ветка test-backup на сервере.
- Юзеры git-сервера: git-shell only (ZingBolt и др.), админ WarpBeast.
- Push: `git push` (push.default=upstream настроен в репо).

## 9. Безопасность — известные зазоры (MVP)

1. JWT_SECRET и пароль PG — dev-значения в job-спеках (менять на Vault/Secure Vars).
2. Consul ACL выключен, gossip не зашифрован — включить до prod.
3. Nomad без mTLS — включить до prod.
4. GetProfile/UpdateProfile не реализованы (заглушки в api-server).
5. Оплата не интегрирована: ActivateSubscription вызывается без платежа.
6. TLS между WebView и web-server Terminating на Traefik (HTTP внутрь) —
   приемлемо, пока внутренняя сеть доверенная; дальше — mTLS до web-server.

## 10. Команды для мониторинга и отладки

```bash
nomad job status                 # джобы региона
nomad alloc logs <alloc_id>      # логи аллокации
consul catalog services          # все сервисы (через WAN — обоих регионов)
dig @127.0.0.1 -p 8600 web-server.service.consul
consul connect mesh-gateways     # статус mesh
curl -s localhost:4646/v1/jobs   # Nomad API
grpcurl -plaintext 127.0.0.1:9091 subbox.v1.Health/Check   # с RU-ноды
```

## 11. Структура репозитория

```
subbox/
├── Cargo.toml              # workspace: 6 крейтов, единые версии зависимостей
├── proto/subbox.proto      # gRPC контракт (ApiService, DbService, Health)
├── crates/
│   ├── proto/              # кодогенерация tonic+prost
│   ├── db-server/          # sqlx raw SQL, :9090, migrations/
│   ├── api-server/         # бизнес-логика + JWT, :9091
│   ├── tg-bot/             # teloxide, long polling
│   └── web-server/         # axum SSR :8080, templates/
├── android/                # Tauri 2 Mobile (WebView)
├── infra/
│   ├── dc-eu/              # consul.hcl, nomad.hcl, start.sh
│   ├── dc-ru/              # consul.hcl, nomad.hcl, start.sh
│   └── jobs/               # *.nomad: postgres, db/api/tg/web (+ traefik — план)
└── docs/
    └── ARCHITECTURE.md     # этот файл
```
