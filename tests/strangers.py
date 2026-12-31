"""usage: strangers.py <record> - which servers of the tests were ended by somebody else"""
import re, sys
from collections import Counter

lines = open(sys.argv[1], encoding="utf-8", errors="replace").read().splitlines()
entries = [m.groups() for m in (re.match(r"(\S+) (\S+) (.*)", line) for line in lines) if m]
strangers = [e for e in entries if e[2].startswith("STRANGER")]
print(f"{len(strangers)} times a stored number belonged to a younger process:",
      dict(Counter(re.search(r"STRANGER: (\S+)", text)[1] for _, _, text in strangers)))
for time, test, text in strangers[:60]:
    print("   ", time, test, text[:260])
started = {}
for time, test, text in entries:
    if m := re.match(r"SERVER (\S+) (\d+) started", text):
        started[test, m[2]] = (time, m[1])
    if m := re.match(r"SERVER (\d+) at the end: alive false", text):
        begin, core = started[test, m[1]]
        print(f"{core} {m[1]}, the server of {test}, was gone at the end {time}, started {begin}. Who ended that number meanwhile:")
        for other in entries:
            if begin <= other[0] <= time and re.search(rf"\b{m[1]}\b", other[2]):
                print("       ", *(part[:230] for part in other))
print(len(started), "servers of tests,", sum("alive false" in e[2] for e in entries), "gone at their end")
