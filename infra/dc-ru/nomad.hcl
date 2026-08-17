# Nomad config — Регион RU (dc-ru)
# Содержит db-server и PostgreSQL.

datacenter = "dc-ru"
data_dir   = "/opt/nomad/data"
bind_addr  = "0.0.0.0"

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
    "node.role" = "ru"    # ← db-server будет прилинкован к нодам с этой meta
  }
}

plugin "raw_exec" {
  config { enabled = true }
}

plugin "docker" {
  config { allow_privileged = false }
}

consul {
  address      = "127.0.0.1:8500"
  grpc_address = "127.0.0.1:8502"
}

log_level = "INFO"
limits { http_max_conns = 100  rpc_max_conns = 100 }
