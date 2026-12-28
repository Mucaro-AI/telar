"""Steps that tell others about the night. A schedule names them as `hooks:<function>`."""

from jobs.util import article, read_pairs

CHANNELS = {"ops": "#ops-nightly", "buyers": "#purchasing"}
PAGER_URL = "https://pager.internal/v1/page"


def announce(channel, text):
    return f"to {CHANNELS[channel]}: {text}"


def page_someone(text):
    return post(PAGER_URL, {"text": text})


def post(url, body):
    import json
    import urllib.request

    return urllib.request.urlopen(url, json.dumps(body).encode())


def on_call(role):
    people = read_pairs("on_call.txt")
    return f"{people[role]} is on call as {article(role)}"


def old_on_call():
    return read_pairs("on_call.txt")["engineer"]
