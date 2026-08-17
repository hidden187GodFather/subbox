# Nomad config — Регион EU (dc-eu)
# Server+client на одной ноде. Для prod разделить.

datacenter = "dc-eu"
data_dir   = "/opt/nomad/data"
bind_addr  = "0.0.0.0"

# CRITICAL: без advertise Nomad отказывается стартовать на localhost bind.
# В prod — реальные IP ноды.
advertise {
  http = "0.0.0.0"
  rpc  = "0.0.0.0"
  serf = "0.0.0.0"
}

server {
  enabled          = true
  bootstrap_expect = 1
}

client {
  enabled = true
  meta {
    "node.role" = "eu"    # ← constraint в job спеках фильтрует по этому значению
  }
}

# raw_exec — для запуска Rust-бинарников напрямую (без Docker)
plugin "raw_exec" {
  config { enabled = true }
}

# Docker — для PostgreSQL контейнера
plugin "docker" {
  config { allow_privileged = false }
}

# Интеграция с Consul — service discovery + Connect mesh
consul {
  address      = "127.0.0.1:8500"
  grpc_address = "127.0.0.1:8502"
}

log_level = "INFO"
limits { http_max_conns = 100  rpc_max_conns = 100 }
