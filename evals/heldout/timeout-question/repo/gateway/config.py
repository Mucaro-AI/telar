"""Reads how services are called.

config/services.json has `defaults`, `profiles` and `services`. The settings of a service are
the defaults, then its profile (which may extend another one), then its own entry. After that
come the changes of the environment: those under `*` for every service, then those under the
service's name. In an environment file a number can be written as "x1.5": that multiplies what
the layers before it gave.
"""

import json
import os

FOLDER = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "config")


def _read(name):
    with open(os.path.join(FOLDER, name), encoding="utf-8") as f:
        return json.load(f)


def _profile(profiles, name):
    profile = dict(profiles[name])
    parent = profile.pop("extends", None)
    return {**_profile(profiles, parent), **profile} if parent else profile


def _change(settings, changes):
    out = dict(settings)
    for key, value in changes.items():
        if isinstance(value, str) and value.startswith("x"):
            value = out[key] * float(value[1:])
        out[key] = value
    return out


def service_settings(name, environment):
    base = _read("services.json")
    services = base["services"]
    if name not in services:
        raise KeyError(f"no such service: {name}")
    own = dict(services[name])
    settings = dict(base["defaults"])
    profile = own.pop("profile", None)
    if profile:
        settings.update(_profile(base["profiles"], profile))
    settings.update(own)
    try:
        changes = _read(f"{environment}.json")
    except FileNotFoundError:
        changes = {}
    settings = _change(settings, changes.get("*", {}))
    return _change(settings, changes.get(name, {}))
