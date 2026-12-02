#!/usr/bin/env bash
# Sends one push to the push gateway the way the homeserver does, and says what the answer
# means. AI/FCM-SETUP.md, step 7.
#
#   ./test-push.sh GATEWAY_URL PUSHKEY [ROOM_ID EVENT_ID]
#
#   GATEWAY_URL  https://matrix.example.org/_matrix/push/v1/notify (through the reverse proxy)
#                or http://127.0.0.1:5000/_matrix/push/v1/notify (Sygnal directly, on the server)
#   PUSHKEY      the phone's Firebase token (the pushers table, see the guide), or any made-up
#                text for a dry run that only checks that Sygnal can talk to Firebase
#   ROOM_ID EVENT_ID   optional: one of your real messages, which the phone then shows
#
# Environment: APP_ID (default com.klpq.kolpak), USER_ID (your Matrix id; the app's pusher
# sends it with every push so the phone knows which account it is for).
#
# Needs only bash and curl. Nothing secret goes into the push: like the app's pusher it is
# "event_id_only", so Firebase sees ids, never names or messages.
set -euo pipefail

usage="usage: $0 GATEWAY_URL PUSHKEY [ROOM_ID EVENT_ID]"
gateway=${1:?$usage}
pushkey=${2:?$usage}
room_id=${3:-'!kolpak-test:example.org'}
event_id=${4:-'$kolpak-test-event'}
app_id=${APP_ID:-com.klpq.kolpak}
user_id=${USER_ID:-}

for value in "$pushkey" "$room_id" "$event_id" "$app_id" "$user_id"; do
  case $value in
    *'"'* | *'\'*)
      echo "values must not contain quotes or backslashes" >&2
      exit 2
      ;;
  esac
done

default_payload=''
if [ -n "$user_id" ]; then
  default_payload=",\"default_payload\":{\"user_id\":\"$user_id\"}"
fi
printf -v body '{"notification":{"event_id":"%s","room_id":"%s","prio":"high","counts":{"unread":1},"devices":[{"app_id":"%s","pushkey":"%s","pushkey_ts":0,"data":{"format":"event_id_only"%s}}]}}' \
  "$event_id" "$room_id" "$app_id" "$pushkey" "$default_payload"

response=$(mktemp)
trap 'rm -f "$response"' EXIT
if ! status=$(curl -sS -m 90 -o "$response" -w '%{http_code}' \
  -H 'Content-Type: application/json' --data-binary "$body" "$gateway"); then
  echo "No answer from $gateway: is Sygnal running, and does the reverse proxy reach it?"
  exit 1
fi

echo "HTTP $status: $(head -c 300 "$response")"
case $status in
  200)
    if grep -q '"rejected": *\[\]' "$response"; then
      echo "Firebase accepted the push. With a real pushkey the phone gets it now."
    else
      echo "Sygnal answered, but rejected the pushkey. Either the app id is not in sygnal.yaml"
      echo "(the Sygnal log says \"Got notification for unknown app ID\"), or Firebase does not"
      echo "know the token (the app was uninstalled, its data cleared, or the token renewed: the"
      echo "homeserver then drops that pusher). In the second case, for a made-up pushkey, this"
      echo "proves that Sygnal reached Firebase with working credentials."
    fi
    ;;
  502)
    echo "Sygnal could not deliver it; the Sygnal log says why (docker compose logs sygnal):"
    echo " - INVALID_ARGUMENT / \"not a valid FCM registration token\": expected for a made-up"
    echo "   pushkey, and proof that Sygnal reached Firebase with working credentials."
    echo " - 403 (\"Sender ID mismatch\"): the token belongs to another Firebase project (the app"
    echo "   was built with another google-services.json), or the service account may not send."
    echo " - 401: Firebase refused the service account."
    ;;
  500)
    echo "Sygnal failed before reaching Firebase; usually the service account file or the"
    echo "project id (Sygnal log: \"Exception whilst dispatching notification\")."
    ;;
  400)
    echo "Sygnal refused the request as malformed."
    ;;
  404 | 405)
    echo "That is not Sygnal answering: the reverse proxy does not pass this path to it, or"
    echo "the URL is wrong (it must end in /_matrix/push/v1/notify)."
    ;;
  *)
    echo "Unexpected answer; look at the reverse proxy's and Sygnal's logs."
    ;;
esac
