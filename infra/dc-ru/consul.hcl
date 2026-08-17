# Consul config — Регион RU (dc-ru)
# Эта нода — Consul server для RU-региона.
# Содержит db-server + PostgreSQL — данные не покидают регион.

datacenter  = "dc-ru"
data_dir    = "/opt/consul/data"
bind_addr   = "0.0.0.0"
client_addr = "0.0.0.0"

server           = true
bootstrap_expect = 1

ui_config { enabled = true }
connect  { enabled = true }
acl      { enabled = false }

ports {
  grpc     = 8502
  grpc_tls = -1
  http     = 8500
  dns      = 8600
  serf_lan = 8301
  serf_wan = 8302
  server   = 8300
}
