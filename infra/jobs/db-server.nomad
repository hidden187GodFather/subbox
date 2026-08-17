job "db-server" {
  datacenters = ["dc-ru"]
  type        = "service"

  # Размещать только на ноде с meta node.role=ru (рядом с PostgreSQL)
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
        static = 9090       # gRPC порт db-server
      }
    }

    # ── Consul Connect service ──────────────────────────────────
    # Регистрирует db-server в Consul mesh. web-server и tg-bot из dc-eu
    # будут подключаться через mesh gateway (upstreams block в их job спеках).
    service {
      name = "db-server"
      port = "grpc"
      provider = "consul"
      address_mode = "auto"

      check {
        type     = "grpc"
        port     = "grpc"
        interval = "10s"
        timeout  = "3s"
      }

      # Connect включает sidecar, который принимает mTLS трафик
      connect {
        sidecar_service {}
      }
    }

    task "db-server" {
      driver = "raw_exec"

      config {
        # Скомпилированный Rust-бинарник. В prod — выкладывать через
        # registry/artifact или Docker image.
        command = "/opt/subbox/bin/db-server"
      }

      env {
        DATABASE_URL = "postgres://subbox:subbox@127.0.0.1:5432/subbox"
        GRPC_PORT    = "9090"
        RUST_LOG     = "info"
      }

      resources {
        cpu    = 500
        memory = 256
      }
    }
  }
}
