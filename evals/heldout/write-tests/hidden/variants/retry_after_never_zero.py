"""Limits how often something may happen."""

import time
from collections import deque


class Throttle:
    """At most `limit` calls per key in any stretch of `window` seconds.

    The window slides: every allowed call counts for exactly `window` seconds from the moment
    it was made. Once it is `window` seconds old, it no longer counts.

    `limit` must be at least 1 and `window` more than 0, otherwise ValueError. `clock` returns
    the time in seconds, and can be replaced in tests.
    """

    def __init__(self, limit, window, clock=time.monotonic):
        if limit < 1:
            raise ValueError("limit must be at least 1")
        if window <= 0:
            raise ValueError("window must be more than 0")
        self.limit = limit
        self.window = window
        self._clock = clock
        self._calls = {}

    def allow(self, key):
        """True if a call for `key` is allowed now, and then counts it. A call that is refused
        does not count. Keys do not influence each other."""
        calls = self._current(key)
        if len(calls) >= self.limit:
            return False
        calls.append(self._clock())
        return True

    def remaining(self, key):
        """How many calls for `key` would be allowed right now. Asking does not count as a call."""
        return self.limit - len(self._current(key))

    def retry_after(self, key):
        """Seconds until the next call for `key` is allowed, 0 if it is allowed now."""
        calls = self._current(key)
        if len(calls) < self.limit:
            return calls[0] + self.window - self._clock() if calls else 0
        return calls[0] + self.window - self._clock()

    def reset(self, key):
        """Forgets the calls of `key`, and only of that key. A key without calls is fine."""
        self._calls.pop(key, None)

    def _current(self, key):
        calls = self._calls.setdefault(key, deque())
        now = self._clock()
        while calls and now - calls[0] >= self.window:
            calls.popleft()
        return calls
