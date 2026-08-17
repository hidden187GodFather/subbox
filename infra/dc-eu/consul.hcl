# Consul config — Регион EU (dc-eu)
# Эта нода — Consul server для EU-региона.
# WAN-соединение с dc-ru устанавливается после старта: consul join -wan <IP_RU>

datacenter  = "dc-eu"
data_dir    = "/opt/consul/data"       # prod; для dev — /tmp/consul-data
bind_addr   = "0.0.0.0"                 # prod: слушать на всех интерфейсах
client_addr = "0.0.0.0"

# Server mode (single-node; для HA — bootstrap_expect = 3+)
server           = true
bootstrap_expect = 1

# UI
ui_config { enabled = true }

# Consul Connect — mesh gateway для cross-region mTLS
connect { enabled = true }

# ACL выключен для простоты; в prod включить
acl { enabled = false }

# Gossip encryption (prod: сгенерировать consul keygen)
# encrypt = "PUT_GENERATED_KEY_HERE="

ports {
  grpc     = 8502
  grpc_tls = -1
  http     = 8500
  dns      = 8600
  serf_lan = 8301
  serf_wan = 8302     # WAN gossip — для связи с dc-ru
  server   = 8300
}
