# Subbox — Multi-Region Nomad+Consul Infrastructure

Архитектура: два региона (dc-eu + dc-ru), связанные Consul WAN gossip.
Цель: быстрое развёртывание любого микросервиса в любом регионе одним nomad job run.

```
    dc-eu (например, Hetzner Finnland)        dc-ru (например, Selectel RU)
    ┌──────────────────────────┐              ┌────────────────────────┐
    │ Consul server "eu"       │◄─WAN gossip─►│ Consul server "ru"     │
    │ Nomad server+client      │  mesh GW     │ Nomad server+client    │
    │                          │              │                        │
    │ Jobs:                    │              │ Jobs:                  │
    │   tg-bot (teloxide)      │              │   db-server (tonic+PG) │
    │   web-server (axum)      │              │   postgres (container) │
    │                          │              │                        │
    │ node.role=eu             │              │ node.role=ru           │
    └──────────────────────────┘              └────────────────────────┘
```

## Быстрый старт

### 1. Подготовка нод

На каждой ноде (eu и ru) — скопировать `infra/` и поставить Nomad + Consul:

```bash
# Arch / Garuda
sudo pacman -S nomad consul

# Ubuntu / Debian — HashiCorp repo
# см. https://developer.hashicorp.com/nomad/install
```

### 2. Запуск кластеров

На ноде EU:
```bash
cd infra/dc-eu
./start.sh
```

На ноде RU:
```bash
cd infra/dc-ru
./start.sh
```

### 3. Связывание регионов (Consul WAN join)

После запуска обоих — соединить их через WAN gossip:

```bash
# Выполнять на ноде EU. IP_RU = публичный IP ноды RU.
consul join -wan <IP_RU>
```

Проверка:
```bash
consul members -wan
# Должно показать обоих серверов: eu.server и ru.server
```

### 4. Деплой микросервисов

Каждый сервис — отдельный .nomad файл. Параметризован через meta:

```bash
# На ноде RU — деплоим БД (только RU-регион)
nomad job run infra/jobs/db-server.nomad
nomad job run infra/jobs/postgres.nomad

# На ноде EU — деплоим бота и веб
nomad job run infra/jobs/tg-bot.nomad
nomad job run infra/jobs/web-server.nomad
```

### 5. Перенос сервиса в другой регион

Вся магия — в constraint block:
```hcl
constraint {
  attribute = "${meta.node.role}"
  value     = "eu"    # ← поменять на "ru" и nomad job run заново
}
```

Затем:
```bash
nomad job run infra/jobs/tg-bot.nomad   # подхватит новую constraint
```

Nomad сам остановит инстанс в EU и запустит в RU (если там есть подходящая нода).

## Consul Connect (mesh gateway для cross-region gRPC)

Между сервисами в разных регионах работает mesh gateway:

```
tg-bot (eu) → sidecar(localhost:9090) → mesh GW → ─── WAN ─── → mesh GW → db-server(ru)
```

Включается в job spec через `connect { sidecar_service {} }` с upstream:
```hcl
upstreams {
  local_bind_port = 9090
  destination_name = "db-server"
}
```

Сервисы НИЧЕГО не знают о регионах — они стучатся на 127.0.0.1:9090,
mesh gateway сам маршрутизирует трафик через WAN.

## Файлы

```
infra/
├── README.md          ← этот файл
├── dc-eu/
│   ├── consul.hcl     ← config для EU региона
│   ├── nomad.hcl      ← config для EU региона
│   └── start.sh
├── dc-ru/
│   ├── consul.hcl     ← config для RU региона
│   ├── Consul Agents — то же самое, другой datacenter name
│   ├── nomad.hcl
│   └── start.sh
└── jobs/
    ├── postgres.nomad       ← PostgreSQL контейнер (dc-ru only)
    ├── db-server.nomad      ← Rust gRPC сервер (dc-ru only)
    ├── tg-bot.nomad         ← Rust teloxide бот (dc-eu)
    └── web-server.nomad     ← Rust axum SSR (dc-eu)
```

## Безопасность (prod-чеклист)

Все 4 слоя выключены по умолчанию. Для prod включить:
1. ACL — `acl { enabled = true }` в обоих Consul
2. mTLS — сертификаты Nomad RPC/HTTP
3. Gossip encryption — `nomad operator gossip-keygen` + `server { encrypt }`
4. Vault — для BOT_TOKEN, DATABASE_URL (Secure Variables как минимум)

## Полезные команды

```bash
# Статус всех джоб в регионе
nomad job status

# Список сервисов в Consul (всех регионов через WAN)
consul catalog services

# DNS-запрос к Consul — проверка discovery
dig @127.0.0.1 -p 8600 db-server.service.consul

# Mesh gateway статус
consul connect mesh-gateways
```
