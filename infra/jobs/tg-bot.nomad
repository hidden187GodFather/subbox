job "tg-bot" {
  # ПАРАМЕТРИЗОВАНО: поменять "dc-eu" → "dc-ru" чтобы перенести бот в другой регион.
  datacenters = ["dc-eu"]
  type        = "service"

  constraint {
    attribute = "${meta.node.role}"
    value     = "eu"
  }

  group "bot" {
    count = 1
    restart {
      attempts = 5
      interval = "30m"
      delay    = "15s"
      mode     = "delay"
    }

    network {
      mode = "bridge"
    }

    # ── Consul Connect: клиентская сторона mesh ─────────────────
    # Sidecar поднимает localhost:9091, трафик уходит через mesh gateway
    # в dc-ru к api-server (НЕ db-server — бот не трогает БД напрямую).
    service {
      name = "tg-bot"
      port = "grpc"
      provider = "consul"

      connect {
        sidecar_service {
          upstreams {
            destination_name = "api-server"
            local_bind_port  = 9091   # bot -> 127.0.0.1:9091 -> mesh -> api-server (dc-ru)
          }
        }
      }
    }

    task "tg-bot" {
      driver = "raw_exec"

      config {
        command = "/opt/subbox/bin/tg-bot"
      }

      env {
        BOT_TOKEN    = "PUT_YOUR_BOT_TOKEN"   # prod: Vault / Secure Variable
        API_GRPC_ADDR = "http://127.0.0.1:9091"  # api-server sidecar (НЕ db-server!)
        WEB_URL      = "https://subbox.example.com"
        RUST_LOG     = "info"
      }

      resources {
        cpu    = 500
        memory = 256
      }
    }
  }
}
