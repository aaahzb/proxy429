#!/usr/bin/env python3
import datetime
import pathlib
import sys


def clean(cell: str) -> str:
    s = cell.replace("\t", " ").replace("\r", " ").replace("\n", " ").strip()
    if s.startswith(("=", "+", "-", "@")):
        s = "'" + s
    return s


def main() -> int:
    if len(sys.argv) != 7:
        print("usage: log_decision.py <log.tsv> <phase> <decision> <why> <evidence> <result>", file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[1])
    if not root.exists():
        root.write_text("ts\tphase\tdecision\twhy\tevidence\tresult\n", encoding="utf-8")
    ts = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    row = "\t".join(clean(c) for c in [ts, sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6]]) + "\n"
    with root.open("a", encoding="utf-8", newline="\n") as f:
        f.write(row)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
