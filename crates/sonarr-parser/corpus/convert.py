#!/usr/bin/env python3
"""Converts upstream Sonarr parser test fixtures into JSON test tables.

Usage: convert.py <sonarr checkout>/src/NzbDrone.Core.Test/ParserTests <out dir>

Each fixture `Name.cs` becomes `name.json`: {"source": ..., "methods":
{method: [case, ...]}}. A case is {"args": [...], "named": {...}} in the
order upstream wrote it. C# values map to JSON: strings stay strings
(escapes resolved), numbers stay numbers (`1.5m` -> 1.5), `true`/`false`,
`null`, arrays (`new[] { 1, 2 }`, `new int[0]`) become lists, and anything
else (enum members such as `Quality.SDTV`) becomes {"ref": "Quality.SDTV"}.
Upstream's test cases are GPLv3, Copyright Team Sonarr.
"""
import json
import pathlib
import re
import sys


class Reader:
    def __init__(self, text, at):
        self.text, self.at = text, at

    def peek(self):
        self.skip()
        return self.text[self.at] if self.at < len(self.text) else ""

    def skip(self):
        while self.at < len(self.text):
            if self.text[self.at].isspace():
                self.at += 1
            elif self.text.startswith("//", self.at):
                self.at = self.text.index("\n", self.at)
            elif self.text.startswith("/*", self.at):
                self.at = self.text.index("*/", self.at) + 2
            else:
                break

    def expect(self, token):
        self.skip()
        if not self.text.startswith(token, self.at):
            raise ValueError(f"expected {token!r} at {self.text[self.at:self.at + 40]!r}")
        self.at += len(token)

    def string(self):
        verbatim = self.text[self.at] == "@"
        if verbatim:
            self.at += 1
        self.at += 1  # opening quote
        out = []
        while True:
            c = self.text[self.at]
            if verbatim:
                if c == '"':
                    if self.text[self.at + 1] == '"':
                        out.append('"')
                        self.at += 2
                        continue
                    self.at += 1
                    return "".join(out)
                out.append(c)
                self.at += 1
                continue
            if c == '"':
                self.at += 1
                return "".join(out)
            if c == "\\":
                e = self.text[self.at + 1]
                simple = {"n": "\n", "t": "\t", "r": "\r", "0": "\0", '"': '"', "\\": "\\", "'": "'"}
                if e in simple:
                    out.append(simple[e])
                    self.at += 2
                elif e == "u":
                    out.append(chr(int(self.text[self.at + 2:self.at + 6], 16)))
                    self.at += 6
                elif e == "x":
                    m = re.match(r"[0-9a-fA-F]{1,4}", self.text[self.at + 2:])
                    out.append(chr(int(m.group(0), 16)))
                    self.at += 2 + len(m.group(0))
                else:
                    raise ValueError(f"escape \\{e}")
                continue
            out.append(c)
            self.at += 1

    def value(self):
        c = self.peek()
        if c == '"' or (c == "@" and self.text[self.at + 1] == '"'):
            value = self.string()
            # "a" + "b"
            while self.peek() == "+":
                self.at += 1
                self.peek()
                value += self.string()
            # Test helpers such as .AsOsAgnostic(): the tests handle both
            # path separators, so the call is dropped.
            while re.match(r"\.\w+\(\)", self.text[self.at:]):
                self.at += re.match(r"\.\w+\(\)", self.text[self.at:]).end()
            return value
        if self.text.startswith("new", self.at):
            m = re.match(r"new\s*[A-Za-z_.]*\s*\[\s*(\d*)\s*\]", self.text[self.at:])
            if not m:
                raise ValueError(f"array at {self.text[self.at:self.at + 40]!r}")
            self.at += len(m.group(0))
            if self.peek() != "{":
                return []
            self.expect("{")
            items = []
            while self.peek() != "}":
                items.append(self.value())
                if self.peek() == ",":
                    self.at += 1
            self.expect("}")
            return items
        m = re.match(r"-?\d+(\.\d+)?[mMdDfFL]?", self.text[self.at:])
        if m:
            self.at += len(m.group(0))
            number = m.group(0).rstrip("mMdDfFL")
            return float(number) if "." in number else int(number)
        m = re.match(r"[A-Za-z_][A-Za-z0-9_.]*", self.text[self.at:])
        if m:
            self.at += len(m.group(0))
            word = m.group(0)
            return {"true": True, "false": False, "null": None}.get(word, {"ref": word})
        raise ValueError(f"value at {self.text[self.at:self.at + 40]!r}")

    def arguments(self):
        args, named = [], {}
        self.expect("(")
        while self.peek() != ")":
            m = re.match(r"([A-Za-z_]\w*)\s*=(?!=)", self.text[self.at:])
            if m:
                self.at += len(m.group(0))
                named[m.group(1)] = self.value()
            else:
                args.append(self.value())
            if self.peek() == ",":
                self.at += 1
        self.expect(")")
        return args, named


def blank_comments(text):
    """Replaces // and /* */ comments with spaces, leaving string literals
    (regular, verbatim and char) alone; offsets stay the same."""
    out = list(text)
    i = 0
    while i < len(text):
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = len(text) if end == -1 else end
            out[i:end] = " " * (end - i)
            i = end
        elif text.startswith("/*", i):
            end = text.find("*/", i) + 2
            out[i:end] = [c if c == "\n" else " " for c in text[i:end]]
            i = end
        elif text.startswith('@"', i):
            i += 2
            while i < len(text):
                if text[i] == '"' and text[i + 1:i + 2] == '"':
                    i += 2
                elif text[i] == '"':
                    i += 1
                    break
                else:
                    i += 1
        elif text[i] in "\"'":
            quote = text[i]
            i += 1
            while i < len(text) and text[i] != quote:
                i += 2 if text[i] == "\\" else 1
            i += 1
        else:
            i += 1
    return "".join(out)


def convert(path):
    text = blank_comments(path.read_text(encoding="utf-8-sig"))
    methods, pending = {}, []
    at = 0
    pattern = re.compile(r"\[TestCase(?=\s*\()|public\s+(?:static\s+)?\w+\s+(\w+)\s*\(")
    while True:
        m = pattern.search(text, at)
        if not m:
            break
        if m.group(0).startswith("[TestCase"):
            reader = Reader(text, m.end())
            args, named = reader.arguments()
            pending.append({"args": args, "named": named})
            at = reader.at
        else:
            if pending:
                methods.setdefault(m.group(1), []).extend(pending)
                pending = []
            at = m.end()
    # TestCaseSource lists: `static object[] Name = { new object[] { ... }, ... };`
    sources = {}
    for m in re.finditer(r"static\s+object\[\]\s+(\w+)\s*=\s*(?:new\s*object\[\]\s*)?\{", text):
        reader = Reader(text, m.end())
        rows = []
        while reader.peek() != "}":
            reader.expect("new")
            reader.skip()
            reader.at = text.index("{", reader.at) + 1
            row = []
            while reader.peek() != "}":
                row.append(reader.value())
                if reader.peek() == ",":
                    reader.at += 1
            reader.expect("}")
            rows.append(row)
            if reader.peek() == ",":
                reader.at += 1
        sources[m.group(1)] = rows
    data = {"source": f"NzbDrone.Core.Test/ParserTests/{path.name}", "methods": methods}
    if sources:
        data["sources"] = sources
    return data


def main():
    source, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
    names = sys.argv[3:] or [p.stem for p in sorted(source.glob("*.cs"))]
    for name in names:
        data = convert(source / f"{name}.cs")
        snake = re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()
        target = out / f"{snake}.json"
        target.write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        count = sum(len(cases) for cases in data["methods"].values())
        print(f"{name}: {count} cases in {len(data['methods'])} methods -> {target.name}")


if __name__ == "__main__":
    main()
