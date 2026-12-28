"""Calls services over HTTP."""

import json
import time
import urllib.error
import urllib.request

from gateway.config import service_settings

# However patient a service is configured to be, one attempt never gets more than this.
MAX_ATTEMPT_S = 12.0


class ServiceDown(Exception):
    def __init__(self, service, attempts):
        super().__init__(f"{service} did not answer ({attempts} attempts)")
        self.service = service
        self.attempts = attempts


class Client:
    def __init__(self, service, environment, sleep=time.sleep, opener=urllib.request.urlopen):
        self.service = service
        self.settings = service_settings(service, environment)
        self._sleep = sleep
        self._open = opener

    def call(self, path, payload=None):
        s = self.settings
        limit = min(s["timeout_s"], MAX_ATTEMPT_S)
        pause = s["pause_s"]
        attempts = s["retries"] + 1
        for attempt in range(1, attempts + 1):
            try:
                return self._send(path, payload, limit)
            except (TimeoutError, urllib.error.URLError):
                if attempt == attempts:
                    raise ServiceDown(self.service, attempts) from None
            self._sleep(min(pause, s["max_pause_s"]))
            pause *= s["pause_factor"]

    def _send(self, path, payload, limit):
        body = None if payload is None else json.dumps(payload).encode()
        request = urllib.request.Request(self.settings["url"] + path, data=body, headers={"content-type": "application/json"})
        with self._open(request, timeout=limit) as response:
            return json.load(response)
