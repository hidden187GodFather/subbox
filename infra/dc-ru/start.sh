#!/bin/bash
# Запуск Consul + Nomad в регионе dc-ru.

set -e
DIR="$(cd "$(dirname "$0")" && pwd)"

mkdir -p /tmp/consul-data /tmp/nomad-data

echo "Starting Consul (dc-ru)..."
consul agent -config-file="$DIR/consul.hcl" -data-dir=/tmp/consul-data &
CONSUL_PID=$!
sleep 3

for i in $(seq 1 10); do
    if consul members >/dev/null 2>&1; then
        echo "✅ Consul OK"
        break
    fi
    sleep 1
done

echo "Starting Nomad (dc-ru)..."
nomad agent -config="$DIR/nomad.hcl" -data-dir=/tmp/nomad-data &
NOMAD_PID=$!
sleep 4

for i in $(seq 1 10); do
    if nomad server members >/dev/null 2>&1; then
        echo "✅ Nomad OK"
        break
    fi
    sleep 1
done

echo ""
echo "═══════════════════════════════════════════════"
echo " dc-ru cluster is running"
echo "   Consul UI:  http://localhost:8500"
echo "   Nomad UI:   http://localhost:4646"
echo "   Consul PID: $CONSUL_PID"
echo "   Nomad PID:  $NOMAD_PID"
echo "═══════════════════════════════════════════════"
echo ""
echo "⚠ Чтобы связать с dc-eu: consul join -wan <IP_EU>"
echo ""
echo "Деплой: nomad job run $DIR/../jobs/db-server.nomad"
