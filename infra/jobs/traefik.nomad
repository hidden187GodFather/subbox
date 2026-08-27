# Traefik v3 edge-прокси (dc-eu).
# Роуты берутся из Consul Catalog (теги traefik.* на сервисах).
# Перед запуском на ноде EU:
#   mkdir -p /opt/subbox/traefik
#   cp infra/traefik/traefik.yml /opt/subbox/traefik/traefik.yml
#   touch /opt/subbox/traefik/acme.json && chmod 600 /opt/subbox/traefik/acme.json

job "traefik" {
  datacenters = ["dc-eu"]
  type        = "service"

  constraint {
    attribute = "${meta.node.role}"
    value     = "eu"
  }

  group "edge" {
    count = 1

    restart {
      attempts = 5
      interval = "30m"
      delay    = "15s"
      mode     = "delay"
    }

    # host-сеть не нужна: bridge + static порты пробрасывают 80/443/8081
    network {
      mode = "bridge"
      port "http"  { static = 80 }
      port "https" { static = 443 }
      port "admin" { static = 8081 }
    }

    # Регистрируем сам Traefik в Consul (без Connect sidecar — это edge).
    service {
      name     = "traefik"
      port     = "http"
      provider = "consul"

      check {
        type     = "http"
        path     = "/ping"          # встроенный healthcheck Traefik
        port     = "http"
        interval = "10s"
        timeout  = "3s"
      }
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

      env {
        TRAEFIK_CONFIG_FILE = "/etc/traefik/traefik.yml"
      }

      resources {
        cpu    = 500
        memory = 256
      }
    }
  }
}
