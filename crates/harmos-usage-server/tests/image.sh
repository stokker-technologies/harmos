#!/usr/bin/env bash
# Harmos — SPDX-License-Identifier: Apache-2.0
# Run the Image the Way compose.yaml Does and Walk Through One Made-Up Installation: image.sh <image>
set -euo pipefail

image="$1"
password="made-up password"
volume="$(docker volume create)"
container="$(docker run --detach --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  --volume "$volume:/data" --env "HARMOS_USAGE_PAGE_PASSWORD=$password" \
  --publish 127.0.0.1:18080:8080 --publish 127.0.0.1:18081:8081 "$image")"
trap 'docker logs "$container"; docker rm --force "$container" >/dev/null; docker volume rm "$volume" >/dev/null' EXIT

answer() { # Expected Status, Then curl Arguments
  local expected="$1" status
  shift
  status="$(curl --silent --output /dev/null --write-out '%{http_code}' "$@")"
  if [[ "$status" != "$expected" ]]; then
    echo "Expected $expected, got $status: ${*: -1}"
    return 1
  fi
}

public="http://127.0.0.1:18080"
private="http://127.0.0.1:18081"
curl --fail --silent --show-error --retry 10 --retry-delay 1 --retry-all-errors "$public/healthz"
docker exec "$container" harmos-usage-server health

who='"schema":1,"app":"dokime","installation":"000102030405060708090a0b0c0d0e0f"'
days="\"days\":[{\"day\":\"$(date --utc +%F)\",\"version\":\"0.1.0\",\"active_time\":\"under_5m\",\"count\":1}]"
answer 204 --data "{$who,$days}" "$public/v1/reports"
answer 400 --data "{$who,\"path\":\"/home\",$days}" "$public/v1/reports"
answer 404 "$public/"
answer 401 "$private/"
answer 200 --user "owner:$password" "$private/"

# The Volume Keeps the Data Across a Restart, and the Server Stops When Asked.
docker restart --time 5 "$container" >/dev/null
curl --fail --silent --show-error --retry 10 --retry-delay 1 --retry-all-errors "$public/healthz"
grep --quiet "Every week" <<<"$(curl --fail --silent --user "owner:$password" "$private/")"
answer 204 --data "{$who}" "$public/v1/delete"
grep --quiet "No reports yet" <<<"$(curl --fail --silent --user "owner:$password" "$private/")"
