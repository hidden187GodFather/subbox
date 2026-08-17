job "postgres" {
  datacenters = ["dc-ru"]          # БД только в RU-регионе
  type        = "service"

  # Привязка к ноде с meta node.role=ru
  constraint {
    attribute = "${meta.node.role}"
    value     = "ru"
  }

  group "db" {
    count  = 1
    # restart policy — delay = безопасный дефолт
    restart {
      attempts = 5
      interval = "30m"
      delay    = "15s"
      mode     = "delay"
    }

    # Статичный порт — db-server подключается на localhost:5432
    network {
      mode = "bridge"
      port "db" {
        static = 5432
      }
    }

    task "postgres" {
      driver = "docker"

      config {
        image = "postgres:16-alpine"
        ports = ["db"]

        # Persistent volume — данные БД переживают перезапуск контейнера
        volumes = [
          "/opt/subbox/pgdata:/var/lib/postgresql/data"
        ]
      }

      env {
        POSTGRES_USER     = "subbox"
        POSTGRES_PASSWORD = "subbox"     # prod: Vault / Secure Variables
        POSTGRES_DB       = "subbox"
      }

      resources {
        cpu    = 1000     # 1 vCPU
        memory = 1024     # 1 GB
      }
    }
  }
}
