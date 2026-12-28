"""One function per route. `ctx` gives the environment and the signed-in user."""

from gateway.client import Client, ServiceDown


def _call(ctx, service, path, payload=None):
    return Client(service, ctx.environment).call(path, payload)


def account(ctx):
    profile = _call(ctx, "users", f"/users/{ctx.user}")
    balance = _call(ctx, "ledger", f"/accounts/{ctx.user}/balance")
    return {"name": profile["name"], "balance": balance["cents"]}


def transfer(ctx, to, cents):
    risk = _call(ctx, "fraud", "/score", {"from": ctx.user, "to": to, "cents": cents})
    if risk["score"] > 0.8:
        return {"status": "held"}
    entry = _call(ctx, "ledger", "/transfers", {"from": ctx.user, "to": to, "cents": cents})
    try:
        _call(ctx, "mail", "/send", {"to": ctx.user, "template": "transfer"})
    except ServiceDown:
        pass  # the transfer went through, a missing mail is no reason to report an error
    return {"status": "done", "entry": entry["id"]}


def search(ctx, text):
    return _call(ctx, "search", "/query", {"text": text, "user": ctx.user})


def statement(ctx, month):
    return _call(ctx, "documents", f"/statements/{ctx.user}/{month}")


def rates(ctx):
    return _call(ctx, "rates", "/latest")
