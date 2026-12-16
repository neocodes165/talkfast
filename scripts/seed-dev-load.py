#!/usr/bin/env python3
# Fills the local dev server (scripts/dev-server.sh) with load-test data for
# scripts/measure-app.sh: ROOMS group conversations for the first test user and one
# conversation "Lasttest" with MESSAGES messages from both test users. Runs again
# without duplicating rooms; messages are only added up to the target count.
# Reads the TALKFAST_IT_* variables from target/dev-server.env.
import base64
import json
import os
import sys
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

ROOMS = int(os.environ.get("ROOMS", "200"))
MESSAGES = int(os.environ.get("MESSAGES", "5000"))
LOAD_ROOM = "Lasttest"
WORKERS = 8

URL = os.environ["TALKFAST_IT_URL"]
ALICE = (os.environ["TALKFAST_IT_USER"], os.environ["TALKFAST_IT_PASSWORD"])
BOB = (os.environ["TALKFAST_IT_USER2"], os.environ["TALKFAST_IT_PASSWORD2"])

# Deterministic mix of short, medium and long texts with emoji and line breaks.
WORDS = ("Termin Bericht Abstimmung Freigabe Entwurf Rückfrage Anlage Version Planung "
         "Ergebnis Hinweis Zusammenfassung Protokoll Status").split()


def text(n):
    length = (3, 8, 15, 40, 90)[n % 5]
    words = [WORDS[(n * 7 + i * 3) % len(WORDS)] for i in range(length)]
    body = " ".join(words)
    if n % 11 == 0:
        body += " 👍🎉"
    if n % 17 == 0:
        body = body.replace(" Version ", "\nVersion ")
    return f"#{n} {body}"


def ocs(method, path, user, data=None):
    body = urllib.parse.urlencode(data).encode() if data else None
    request = urllib.request.Request(URL + path + ("&" if "?" in path else "?") + "format=json",
                                     data=body, method=method)
    token = base64.b64encode(f"{user[0]}:{user[1]}".encode()).decode()
    request.add_header("Authorization", f"Basic {token}")
    request.add_header("OCS-APIRequest", "true")
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)["ocs"]["data"]


def rooms(user):
    return ocs("GET", "/ocs/v2.php/apps/spreed/api/v4/room", user)


def create_room(name, with_bob):
    room = ocs("POST", "/ocs/v2.php/apps/spreed/api/v4/room", ALICE,
               {"roomType": 2, "roomName": name})
    if with_bob:
        ocs("POST", f"/ocs/v2.php/apps/spreed/api/v4/room/{room['token']}/participants", ALICE,
            {"newParticipant": BOB[0], "source": "users"})
    return room["token"]


def main():
    existing = {r["displayName"]: r["token"] for r in rooms(ALICE)}
    names = [f"Lastraum {i:03d}" for i in range(1, ROOMS + 1)]
    missing = [n for n in names if n not in existing]
    with ThreadPoolExecutor(WORKERS) as pool:
        list(pool.map(lambda n: create_room(n, int(n[-3:]) % 4 == 0), missing))
    print(f"rooms_created={len(missing)}")

    token = existing.get(LOAD_ROOM) or create_room(LOAD_ROOM, True)
    present = 0
    last = None
    # Counts the messages already there, newest first, 200 per page.
    while True:
        query = "lookIntoFuture=0&limit=200" + (f"&lastKnownMessageId={last}" if last else "")
        request_path = f"/ocs/v2.php/apps/spreed/api/v1/chat/{token}?{query}"
        try:
            page = ocs("GET", request_path, ALICE)
        except urllib.error.HTTPError as error:
            if error.code == 304:
                break
            raise
        comments = [m for m in page if m["messageType"] == "comment"]
        present += len(comments)
        if not page:
            break
        last = min(m["id"] for m in page)
    todo = range(present, MESSAGES)

    def post(n):
        ocs("POST", f"/ocs/v2.php/apps/spreed/api/v1/chat/{token}", (ALICE, BOB)[n % 2],
            {"message": text(n)})

    with ThreadPoolExecutor(WORKERS) as pool:
        list(pool.map(post, todo))
    print(f"load_room={token} messages_added={len(todo)}")


if __name__ == "__main__":
    sys.exit(main())
