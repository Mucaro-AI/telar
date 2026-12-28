"""How the result of a step is printed."""

from jobs.util import human_size, plural, shorten

BAR = "#" * 20


def as_line(result):
    if isinstance(result, dict):
        return ", ".join(f"{k}={v}" for k, v in result.items())
    if isinstance(result, list):
        return plural(len(result), "item")
    return str(result)


def as_list(result):
    rows = result.items() if isinstance(result, dict) else enumerate(result, 1)
    return "".join(f"\n  {k}. {shorten(str(v), 40)}" for k, v in rows)


def as_bars(result):
    top = max(result.values(), default=0) or 1
    return "".join(f"\n  {k:<10} {BAR[: round(v / top * len(BAR))]}" for k, v in result.items())


def as_size(result):
    return human_size(result)


def as_xml(result):
    return "<result>" + "".join(f"<{k}>{xml_escape(v)}</{k}>" for k, v in result.items()) + "</result>"


def xml_escape(value):
    return str(value).replace("&", "&amp;").replace("<", "&lt;")


def as_table(result):
    width = max(map(len, result), default=0)
    return "".join(f"\n  {k:<{width}} | {v}" for k, v in result.items())


# Steps choose one by name.
FORMATS = {
    "line": as_line,
    "list": as_list,
    "bars": as_bars,
    "size": as_size,
}
