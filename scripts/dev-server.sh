#!/usr/bin/env bash
# Local Nextcloud + Talk in Docker for development and the live API tests.
#   scripts/dev-server.sh up     start (first run installs Talk and creates test users)
#   scripts/dev-server.sh down   stop and remove the container and its data
# Connection data for the tests is written to target/dev-server.env (git-ignored).
set -euo pipefail

name="${TALKFAST_DEV_CONTAINER:-talkfast-nextcloud}"
image="${TALKFAST_DEV_IMAGE:-nextcloud:35}"
port="${TALKFAST_DEV_PORT:-18080}"
root="$(cd "$(dirname "$0")/.." && pwd)"
env_file="$root/target/dev-server.env"

occ() {
    docker exec -u www-data "$name" php occ "$@"
}

random_password() {
    head -c 24 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 24
}

up() {
    if docker container inspect "$name" >/dev/null 2>&1; then
        docker start "$name" >/dev/null
        echo "Container $name läuft bereits bzw. wurde gestartet: http://localhost:$port"
        return
    fi
    local admin_password alice_password bob_password
    admin_password="$(random_password)"
    alice_password="$(random_password)"
    bob_password="$(random_password)"

    docker run -d --name "$name" -p "127.0.0.1:$port:80" \
        -e SQLITE_DATABASE=nextcloud \
        -e NEXTCLOUD_ADMIN_USER=admin \
        -e NEXTCLOUD_ADMIN_PASSWORD="$admin_password" \
        -e NEXTCLOUD_TRUSTED_DOMAINS="localhost 127.0.0.1" \
        "$image" >/dev/null

    echo "Warte auf die Nextcloud-Installation ..."
    for _ in $(seq 120); do
        if occ status --output=json 2>/dev/null | grep -q '"installed":true'; then
            break
        fi
        sleep 2
    done
    occ status --output=json | grep -q '"installed":true' || { echo "Installation nicht abgeschlossen" >&2; exit 1; }

    occ app:install spreed >/dev/null || occ app:enable spreed >/dev/null
    docker exec -u www-data -e OC_PASS="$alice_password" "$name" php occ user:add --password-from-env --display-name="Alice Test" alice >/dev/null
    docker exec -u www-data -e OC_PASS="$bob_password" "$name" php occ user:add --password-from-env --display-name="Bob Test" bob >/dev/null

    mkdir -p "$(dirname "$env_file")"
    umask 077
    cat >"$env_file" <<EOF
TALKFAST_IT_URL=http://localhost:$port
TALKFAST_IT_ADMIN_PASSWORD=$admin_password
TALKFAST_IT_USER=alice
TALKFAST_IT_PASSWORD=$alice_password
TALKFAST_IT_USER2=bob
TALKFAST_IT_PASSWORD2=$bob_password
EOF
    echo "Bereit: http://localhost:$port (Zugangsdaten in $env_file)"
    occ app:list --output=json | grep -o '"spreed":"[^"]*"' || true
}

down() {
    docker rm -f "$name" >/dev/null 2>&1 || true
    rm -f "$env_file"
    echo "Container $name entfernt"
}

case "${1:-}" in
    up) up ;;
    down) down ;;
    *) echo "Aufruf: $0 up|down" >&2; exit 2 ;;
esac
