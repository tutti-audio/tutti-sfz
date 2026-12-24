"""A reader for the YAML that `data/sfz/syntax.yml` uses, with the standard library only: block
mappings and sequences, plain, quoted and multi-line quoted scalars, one-line flow sequences and
comments. Anything else is refused."""

import re

KEY = re.compile(r"""([^"'\[\{][^:]*?|"[^"]*"):(?:\s+|$)(.*)""")
ESCAPES = {"n": "\n", "t": "\t", '"': '"', "\\": "\\", "/": "/"}


def open_quote(text):
    """The quote a line leaves open, or None."""
    quote, i, start = None, 0, True
    while i < len(text):
        c = text[i]
        if quote:
            if c == "\\" and quote == '"':
                i += 1
            elif c == quote:
                if quote == "'" and text[i + 1:i + 2] == "'":
                    i += 1
                else:
                    quote = None
        elif c in "\"'" and start:
            quote = c
        elif c == "#" and (i == 0 or text[i - 1] == " "):
            break
        start = c == "[" or c == "," or (c == " " and (start or text[:i].rstrip().endswith((":", "-", ",", "["))))
        i += 1
    return quote


def logical_lines(text):
    """(indent, content) of each line that states something, quoted scalars joined."""
    lines = iter(text.splitlines())
    for line in lines:
        body = line.strip()
        if not body or body.startswith("#") or body == "---":
            continue
        indent = len(line) - len(line.lstrip(" "))
        blank = False
        while open_quote(body):
            more = next(lines).strip()
            if not more:
                body, blank = body + "\n", True
                continue
            body += ("" if blank else " ") + more
            blank = False
        yield indent, body


def uncomment(text):
    return "" if text.startswith("#") else re.split(r"\s#", text, maxsplit=1)[0].rstrip()


def scalar(text):
    text = text.strip()
    if text.startswith('"') or text.startswith("'"):
        quote, i = text[0], 1
        out = []
        while True:
            c = text[i]
            if c == "\\" and quote == '"':
                i += 1
                out.append(ESCAPES[text[i]])
            elif c == quote:
                if quote == "'" and text[i + 1:i + 2] == "'":
                    out.append("'")
                    i += 1
                else:
                    break
            else:
                out.append(c)
            i += 1
        if uncomment(text[i + 1:].strip()):
            raise ValueError("text after a quoted scalar: %r" % text)
        return "".join(out)
    text = uncomment(text)
    if text.startswith("["):
        if not text.endswith("]"):
            raise ValueError("flow sequence over lines: %r" % text)
        return [scalar(item) for item in re.findall(r'"[^"]*"|[^,\s][^,]*', text[1:-1])]
    if text[:1] in ("{", "&", "*", "|", ">") and text != "*_mod":
        raise ValueError("unsupported YAML: %r" % text)
    if text in ("", "~", "null"):
        return None
    if text in ("true", "false"):
        return text == "true"
    if re.fullmatch(r"-?[0-9]+", text):
        return int(text)
    if re.fullmatch(r"-?[0-9]*\.[0-9]+|-?[0-9]+\.[0-9]*", text):
        return float(text)
    return text


def block(lines, at, indent):
    """The mapping or sequence whose entries stand at `indent`, and the line after it."""
    if lines[at][1] == "-" or lines[at][1].startswith("- "):
        out = []
        while at < len(lines) and lines[at][0] == indent and lines[at][1].startswith("-"):
            rest = lines[at][1][1:]
            inner = indent + 1 + len(rest) - len(rest.lstrip(" "))
            rest = rest.strip()
            if not rest:
                value, at = nested(lines, at + 1, indent)
            elif KEY.fullmatch(rest):
                lines[at] = (inner, rest)
                value, at = block(lines, at, inner)
            else:
                value, at = scalar(rest), at + 1
            out.append(value)
        return out, at
    out = {}
    while at < len(lines) and lines[at][0] == indent and not lines[at][1].startswith("- "):
        found = KEY.fullmatch(lines[at][1])
        if not found:
            raise ValueError("not a mapping entry: %r" % lines[at][1])
        key, rest = found.group(1).strip('"'), found.group(2).strip()
        if uncomment(rest):
            out[key], at = scalar(rest), at + 1
        else:
            out[key], at = nested(lines, at + 1, indent)
    return out, at


def nested(lines, at, indent):
    """The value of an entry that has none on its line."""
    if at < len(lines):
        below, body = lines[at]
        if below > indent:
            if KEY.fullmatch(body) or body == "-" or body.startswith("- "):
                return block(lines, at, below)
            return scalar(body), at + 1
        # A sequence may stand at its key's own indent.
        if below == indent and body.startswith("- "):
            return block(lines, at, indent)
    return None, at


def load(text):
    lines = list(logical_lines(text))
    value, at = block(lines, 0, lines[0][0])
    if at != len(lines):
        raise ValueError("unread from: %r" % lines[at][1])
    return value
