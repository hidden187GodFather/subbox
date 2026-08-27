job "web-server" {
  # ПАРАМЕТРИЗОВАНО: datacenters + constraint определяют регион деплоя.
  datacenters = ["dc-eu"]
  type        = "service"

  constraint {
    attribute = "${meta.node.role}"
    value     = "eu"
  }

  group "web" {
    count = 1
    restart {
      attempts = 5
      interval = "30m"
      delay    = "15s"
      mode     = "delay"
    }

    network {
      mode = "bridge"
      port "http" {
        static = 8080    # WebView грузит http://host:8080/
      }
    }

    service {
      name = "web-server"
      port = "http"
      provider = "consul"
      address_mode = "auto"

      # ── Traefik Consul Catalog: роуты создаются из этих тегов ──
      tags = [
        "traefik.enable=true",
        "traefik.http.routers.subbox-web.rule=Host(`subbox.example.com`)",
        "traefik.http.routers.subbox-web.entrypoints=websecure",
        "traefik.http.routers.subbox-web.tls.certresolver=le",
        "traefik.http.services.subbox-web.loadbalancer.server.port=8080",
      ]

      check {
        type     = "http"
        path     = "/health"
        interval = "10s"
        timeout  = "3s"
      }

      connect {
        sidecar_service {
          upstreams {
            destination_name = "api-server"
            local_bind_port  = 9091   # web -> 127.0.0.1:9091 -> mesh -> api-server (dc-ru)
          }
        }
      }
    }

    task "web-server" {
      driver = "raw_exec"

      config {
        command = "/opt/subbox/bin/web-server"
      }

      env {
        API_GRPC_ADDR = "http://127.0.0.1:9091"   # api-server sidecar (НЕ db-server!)
        WEB_PORT      = "8080"
        RUST_LOG      = "info"
      }

      resources {
        cpu    = 500
        memory = 256
      }
    }
  }
}
