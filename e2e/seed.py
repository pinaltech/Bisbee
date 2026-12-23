#!/usr/bin/env python3
"""Fills the test server with people, rooms and messages, and can speak for these people.

    seed.py                         sets everything up (once)
    seed.py say USER ROOM TEXT      sends a message, ROOM being a name or a user
    seed.py typing USER ROOM        lets someone type for a few seconds
    seed.py react USER ROOM EMOJI   reacts to the newest message
    seed.py messages USER ROOM      prints what the server has, as JSON
    seed.py many USER ROOM COUNT    sends many messages

Only talks to http://localhost:8008 (or BISBEE_SERVER). Every password is `password`.
"""

import json
import math
import os
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib

SERVER = os.environ.get("BISBEE_SERVER", "http://localhost:8008")
NAMES = {
    "mira": "Mira Solano",
    "theo": "Theo Park",
    "juno": "Juno Okafor",
    "ines": "Inês Duarte",
    "sam": "Sam Whitlock",
    "priya": "Priya Raman",
}
count = 0


def call(method, path, body=None, token=None, raw=None, kind="application/json"):
    data = raw if raw is not None else (None if body is None else json.dumps(body).encode())
    request = urllib.request.Request(SERVER + path, data=data, method=method)
    request.add_header("Content-Type", kind)
    if token:
        request.add_header("Authorization", "Bearer " + token)
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def v3(path):
    return "/_matrix/client/v3" + path


def quote(text):
    return urllib.parse.quote(text, safe="")


def token(user):
    """Signs in as someone, after making the account if there is none."""
    try:
        return call("POST", v3("/register"), {
            "username": user, "password": "password", "auth": {"type": "m.login.dummy"},
            "initial_device_display_name": "Test script",
        })["access_token"]
    except urllib.error.HTTPError as error:
        if json.load(error).get("errcode") != "M_USER_IN_USE":
            raise
    return call("POST", v3("/login"), {
        "type": "m.login.password", "password": "password", "device_id": "SEED",
        "identifier": {"type": "m.id.user", "user": user},
        "initial_device_display_name": "Test script",
    })["access_token"]


def png(width, height, color):
    """A picture, with a function that gives the color at x and y, both from 0 to 1."""
    rows = b"".join(
        b"\0" + b"".join(
            bytes(min(255, max(0, int(part * 255))) for part in color(x / width, y / height))
            for x in range(width))
        for y in range(height))

    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(
            ">I", zlib.crc32(name + data))

    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def sunset(x, y):
    """A sun over a lake."""
    horizon = 0.62
    if y < horizon:
        t = y / horizon
        red, green, blue = 0.24 + 0.74 * t, 0.2 + 0.42 * t, 0.5 - 0.12 * t
        distance = math.hypot((x - 0.64) * 1.5, y - 0.5)
        glow = max(0, 1 - distance / 0.42) ** 2
        if distance < 0.075:
            return 1, 0.93, 0.74
        hill = horizon - 0.1 - 0.05 * math.sin(x * 7 + 1) - 0.025 * math.sin(x * 17)
        if y > hill:
            return 0.2 + 0.2 * glow, 0.14, 0.3
        return red + glow * 0.3, green + glow * 0.3, blue + glow * 0.1
    t = (y - horizon) / (1 - horizon)
    ripple = 0.5 + 0.5 * math.sin(y * 260 + math.sin(x * 22) * 2)
    shine = max(0, 1 - abs(x - 0.64) / (0.05 + 0.14 * t)) * ripple
    return 0.5 - 0.3 * t + shine * 0.5, 0.3 - 0.12 * t + shine * 0.4, 0.42 - 0.08 * t + shine * 0.2


def portrait(a, b):
    def color(x, y):
        t = (x + y) / 2
        base = [p + (q - p) * t for p, q in zip(a, b)]
        if math.hypot(x - 0.5, y - 0.4) < 0.18 or math.hypot((x - 0.5) * 0.9, y - 1.02) < 0.36:
            return [min(1, part + 0.32) for part in base]
        return base
    return color


def upload(owner, data, name, kind):
    path = "/_matrix/media/v3/upload?filename=" + quote(name)
    return call("POST", path, token=owner, raw=data, kind=kind)["content_uri"]


def send(owner, room, content, kind="m.room.message"):
    global count
    count += 1
    path = f"/rooms/{quote(room)}/send/{kind}/seed{time.time_ns()}{count}"
    return call("PUT", v3(path), content, owner)["event_id"]


def text(body, **more):
    return {"msgtype": "m.text", "body": body, **more}


def rich(body, html, **more):
    return text(body, format="org.matrix.custom.html", formatted_body=html, **more)


def reply(event):
    return {"m.relates_to": {"m.in_reply_to": {"event_id": event}}}


def react(owner, room, event, key):
    send(owner, room, {"m.relates_to": {
        "rel_type": "m.annotation", "event_id": event, "key": key}}, "m.reaction")


def find_room(owner, name):
    """The room with this name, or the conversation with this user."""
    for room in call("GET", v3("/joined_rooms"), token=owner)["joined_rooms"]:
        state = call("GET", v3(f"/rooms/{quote(room)}/state"), token=owner)
        names = [event["content"].get("name") for event in state if event["type"] == "m.room.name"]
        members = [event["state_key"] for event in state if event["type"] == "m.room.member"
                   and event["content"]["membership"] in ("join", "invite")]
        if name in names or (not names and len(members) == 2 and f"@{name}:localhost" in members):
            return room
    raise SystemExit(f"no room {name}")


def set_up():
    tokens = {user: token(user) for user in NAMES}
    colors = {
        "theo": ((0.2, 0.42, 0.62), (0.12, 0.2, 0.42)),
        "juno": ((0.86, 0.5, 0.36), (0.6, 0.2, 0.36)),
        "ines": ((0.3, 0.62, 0.5), (0.1, 0.34, 0.38)),
    }
    for user, name in NAMES.items():
        path = v3(f"/profile/@{user}:localhost")
        call("PUT", path + "/displayname", {"displayname": name}, tokens[user])
        if user in colors:
            uri = upload(tokens[user], png(128, 128, portrait(*colors[user])),
                         "me.png", "image/png")
            call("PUT", path + "/avatar_url", {"avatar_url": uri}, tokens[user])

    mira = tokens["mira"]

    def room(owner, people, join=True, **more):
        id = call("POST", v3("/createRoom"), {
            "invite": [f"@{person}:localhost" for person in people], **more}, tokens[owner],
        )["room_id"]
        for person in people if join else []:
            call("POST", v3(f"/rooms/{quote(id)}/join"), {}, tokens[person])
        return id

    def direct(owner, other, **more):
        id = room(owner, [other], is_direct=True, preset="trusted_private_chat", **more)
        for one, two in ((owner, other), (other, owner)):
            if one == other and more.get("join") is False:
                continue
            path = v3(f"/user/@{one}:localhost/account_data/m.direct")
            try:
                known = call("GET", path, token=tokens[one])
            except urllib.error.HTTPError:
                known = {}
            known.setdefault(f"@{two}:localhost", []).append(id)
            call("PUT", path, known, tokens[one])
        return id

    book = room("sam", ["mira", "priya"], name="Book Club",
                topic="This month: The Left Hand of Darkness", preset="private_chat")
    send(tokens["sam"], book, text("Chapter 9 by Thursday?"))
    send(tokens["priya"], book, text("I am already done, no spoilers though 🤐"))

    sam = direct("sam", "mira")
    send(tokens["sam"], sam, text("Did you find the tent poles?"))
    send(mira, sam, text("In the garage, behind the bikes. Obviously."))
    send(tokens["sam"], sam, text("Obviously 😅"))

    ines = direct("ines", "mira")
    send(tokens["ines"], ines, text("Morning! The new mixes are up."))
    send(tokens["ines"], ines, {
        "msgtype": "m.file", "body": "Lakeside – final mix notes.pdf",
        "filename": "Lakeside – final mix notes.pdf",
        "url": upload(tokens["ines"], b"%PDF-1.4\n% a test\n" + b"0" * 48000,
                      "notes.pdf", "application/pdf"),
        "info": {"mimetype": "application/pdf", "size": 48018}})
    send(tokens["ines"], ines, text("Let me know what you think about track 3"))

    trip = room("theo", ["mira", "juno", "ines"], name="Havasu Weekend",
                topic="Cabin from Friday to Sunday · bring swimsuits", preset="private_chat")
    say = lambda user, content: send(tokens[user], trip, content)
    say("theo", text("Okay, the cabin is booked! 🎉"))
    first = say("theo", rich(
        "Here's the plan:\n- **Friday**: drive up, sunset swim\n- **Saturday**: kayaks at 9\n"
        "- **Sunday**: pancakes, then home",
        "<p>Here’s the plan:</p><ul><li><strong>Friday</strong>: drive up, sunset swim</li>"
        "<li><strong>Saturday</strong>: kayaks at 9</li>"
        "<li><strong>Sunday</strong>: pancakes, then home</li></ul>"))
    for user, key in (("juno", "🎉"), ("ines", "🎉"), ("mira", "🎉"), ("ines", "🥞"), ("juno", "🥞")):
        react(tokens[user], trip, first, key)
    say("juno", text("Kayaks at 9 on a Saturday is a crime"))
    say("juno", text("but fine"))
    say("mira", text("I’ll make coffee. Strong coffee."))
    picture = png(960, 640, sunset)
    photo = say("ines", {
        "msgtype": "m.image", "body": "lake.png", "filename": "lake.png",
        "url": upload(tokens["ines"], picture, "lake.png", "image/png"),
        "info": {"mimetype": "image/png", "w": 960, "h": 640, "size": len(picture)}})
    react(tokens["theo"], trip, photo, "😍")
    react(tokens["mira"], trip, photo, "😍")
    say("ines", text("Last year from the dock. Look at that light!"))
    say("mira", text("Can’t wait. I’m bringing the good camera this time", **reply(photo)))
    say("theo", rich("The gate code changes daily, run `havasu --gate today` or see "
                     "https://example.org/gate",
                     "The gate code changes daily, run <code>havasu --gate today</code> or see "
                     "<a href='https://example.org/gate'>example.org/gate</a>"))
    say("juno", rich("Mira Solano: can you pick me up on the way?",
                     "<a href='https://matrix.to/#/@mira:localhost'>Mira Solano</a>: "
                     "can you pick me up on the way?",
                     **{"m.mentions": {"user_ids": ["@mira:localhost"]}}))

    room("priya", ["mira"], join=False, name="Synth Repair Cafe",
         topic="Bring a broken thing, leave with a slightly less broken thing")
    room("sam", [], name="Lake Conditions", topic="Wind, waves and water levels",
         preset="public_chat", room_alias_name="lake-conditions", visibility="public")
    print("Sign in as mira, with the password “password”.")


def main():
    if len(sys.argv) == 1:
        return set_up()
    action, user, name, *rest = sys.argv[1:]
    owner = token(user)
    room = find_room(owner, name)
    if action == "say":
        send(owner, room, text(rest[0]))
    elif action == "many":
        for index in range(int(rest[0])):
            send(owner, room, text(f"Message number {index + 1}"))
    elif action == "typing":
        call("PUT", v3(f"/rooms/{quote(room)}/typing/@{user}:localhost"),
             {"typing": True, "timeout": 8000}, owner)
    elif action in ("react", "messages"):
        path = v3(f"/rooms/{quote(room)}/messages?dir=b&limit=60")
        events = call("GET", path, token=owner)["chunk"]
        if action == "react":
            newest = next(event for event in events if event["type"] == "m.room.message")
            react(owner, room, newest["event_id"], rest[0])
        else:
            print(json.dumps([{"type": event["type"], "sender": event["sender"],
                               "content": event["content"]} for event in events],
                             ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
