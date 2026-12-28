"""Rolling windows over a series."""
from collections import deque


def rolling_mean(xs, size):
    win, out, total = deque(), [], 0.0
    for x in xs:
        win.append(x)
        total += x
        if len(win) > size:
            total -= win.popleft()
        out.append(total / len(win))
    return out


def spikes(xs, factor=3.0, size=5):
    """Indexes of values more than `factor` times the rolling mean before them."""
    means = rolling_mean(xs, size)
    return [i for i in range(1, len(xs)) if xs[i] > factor * means[i - 1]]
