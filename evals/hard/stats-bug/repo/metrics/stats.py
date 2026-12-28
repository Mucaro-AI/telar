"""Summary statistics."""


def mean(xs):
    return sum(xs) / len(xs)


def median(xs):
    s = sorted(xs)
    return s[len(s) // 2]


def percentile(xs, p):
    """The p-th percentile (0-100) by linear interpolation between the closest
    ranks, as numpy's default: rank = p/100 * (n - 1) over the sorted values."""
    s = sorted(xs)
    rank = p / 100 * len(s)
    lo = int(rank)
    hi = min(lo + 1, len(s) - 1)
    lo = min(lo, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (rank - int(rank))


def stdev(xs):
    m = mean(xs)
    return (sum((x - m) ** 2 for x in xs) / (len(xs) - 1)) ** 0.5
