from users.store import get_usr


def name_of(uid):
    return get_usr(uid) or "unknown"
