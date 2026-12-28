"""Puts one layer of settings on top of another."""


def overlay(base, changes):
    """`base` with `changes` on top: objects are merged key by key, lists are added to,
    everything else is replaced."""
    for key, value in changes.items():
        if isinstance(value, dict) and isinstance(base.get(key), dict):
            overlay(base[key], value)
        elif isinstance(value, list) and isinstance(base.get(key), list):
            base[key].extend(value)
        else:
            base[key] = value
    return base
