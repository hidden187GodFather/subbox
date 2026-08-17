job "api-server" {
  datacenters = ["dc-ru"]       # api-server в RU рядом с db-server
  type        = "service"

  constraint {
    attribute = "${meta.node.role}"
    value     = "ru"
  }

  group "svc" {
    count = 1
    restart {
      attempts = 5
      interval = "30m"
      delay    = "15s"
      mode     = "delay"
    }

    network {
      mode = "bridge"
      port "grpc" {
        static = 9091       # api-server на :9091 (db-server на :9090)
      }
    }

    # Регистрируем в Consul mesh — tg-bot и web-server (dc-eu)
    # подключаются через mesh gateway к этому сервису.
    service {
      name = "api-server"
      port = "grpc"
      provider = "consul"
      address_mode = "auto"

      check {
        type     = "grpc"
        port     = "grpc"
        interval = "10s"
        timeout  = "3s"
      }

      # Sidecar для входящего mesh трафика от dc-eu клиентов
      connect {
        sidecar_service {
          # upstream к db-server (этот же регион, но через sidecar для mTLS)
          upstreams {
            destination_name = "db-server"
            local_bind_port  = 9090   # api-server -> 127.0.0.1:9090 -> db-server
          }
        }
      }
    }

    task "api-server" {
      driver = "raw_exec"

      config {
        command = "/opt/subbox/bin/api-server"
      }

      env {
        # db-server через sidecar (local_bind_port 9090 в upstreams)
        DB_GRPC_ADDR = "http://127.0.0.1:9090"
        GRPC_PORT    = "9091"
        JWT_SECRET   = "CHANGE_ME_IN_PROD_VAULT"   # prod: Vault / Secure Variable
        RUST_LOG     = "info"
      }

      resources {
        cpu    = 500
        memory = 256
      }
    }
  }
}
