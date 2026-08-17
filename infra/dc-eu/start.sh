#!/bin/bash
# Запуск Consul + Nomad в регионе dc-eu.
# Non-sudo для dev (/tmp data dirs), prod-режим — раскомментировать /opt paths.

set -e
DIR="$(cd "$(dirname "$0")" && pwd)"

mkdir -p /tmp/consul-data /tmp/nomad-data

# ── Consul ПЕРВЫМ — Nomad от него зависит ────────────────────────
echo "Starting Consul (dc-eu)..."
consul agent -config-file="$DIR/consul.hcl" -data-dir=/tmp/consul-data &
CONSUL_PID=$!
sleep 3

# Ждём пока Consul поднимется
for i in $(seq 1 10); do
    if consul members >/dev/null 2>&1; then
        echo "✅ Consul OK"
        break
    fi
    sleep 1
done

# ── Nomad ────────────────────────────────────────────────────────
echo "Starting Nomad (dc-eu)..."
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
echo " dc-eu cluster is running"
echo "   Consul UI:  http://localhost:8500"
echo "   Nomad UI:   http://localhost:4646"
echo "   Consul PID: $CONSUL_PID"
echo "   Nomad PID:  $NOMAD_PID"
echo "═══════════════════════════════════════════════"
echo ""
echo "⚠ Чтобы связать с dc-ru: consul join -wan <IP_RU>"
