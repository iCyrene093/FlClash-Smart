"""Generate Rust feature categories from the pinned iCyrene093/GoKernelSmart commit.

Only literal category data is accepted. Never compile or evaluate fetched Go text.
"""
import json
import re
import sys
from pathlib import Path


def generate(smart):
    source = (smart / "lightgbm/lightgbm.go").read_text(encoding="utf-8")
    targets = (smart / "target.go").read_text(encoding="utf-8")

    def section(name, text=source):
        return re.split(r"\n\t}\r?\n", text.split(name + " = ", 1)[1], 1)[0]

    def table(name, kind, values):
        if not values:
            raise ValueError(f"Empty upstream table: {name}")
        return f"#[rustfmt::skip]\npub const {name}: &[{kind}] = &[" + ",".join(values) + "];\n"

    data = "// Generated from iCyrene093/GoKernelSmart component/smart (GPL-3.0).\n"
    for name, var, pattern in [
        ("ASN", "asnCategories", r'\{("[^"\n]+"),\s*(\d+)\}'),
        ("GEO", "geoCategories", r'("[A-Z]+"):\s*(\d+)'),
    ]:
        pairs = re.findall(pattern, section(var))
        data += table(name, "(&str,u16)", [f"({json.dumps(json.loads(k),ensure_ascii=False)},{v})" for k, v in pairs])
    keywords = []
    for category, key in [(104,"dnsService"), (103,"apiService"), (101,"game"), (102,"communication"), (100,"streaming")]:
        values = re.findall(r'"([^"\n]+)"', section(key + "Keywords"))
        if not values:
            raise ValueError(key)
        keywords.extend(f"({json.dumps(value,ensure_ascii=False)},{category})" for value in values)
    data += table("DOMAINS", "(&str,u16)", keywords)
    ports = {}
    for key, category in [("dnsService",7),("apiService",6),("gameSpecific",1),("communication",2)]:
        for port in re.findall(r'(\d+):\s*true', section(key + "Ports")):
            ports.setdefault(port, category)
    for port, category in re.findall(r'(\d+):\s*(\d+)', section("wellKnownPorts")):
        ports.setdefault(port, category)
    data += table("PORTS", "(u16,u16)", [f"({k},{v})" for k,v in ports.items()])
    ranges = re.findall(r'\{(\d+),\s*(\d+),\s*(\d+)\}', section("gameCommRanges").split("}{",1)[-1] )
    data += table("RANGES", "(u16,u16,u16)", [f"({a},{b},{int(c)+2})" for a,b,c in ranges])
    shared = re.findall(r'"(\d+)":\s*true', targets.split("var SharedASNs = ")[1].split("\n}")[0])
    return data + table("SHARED_ASNS", "&str", [f'"{n}"' for n in shared])


if __name__ == "__main__":
    Path(sys.argv[2]).write_text(generate(Path(sys.argv[1])), encoding="utf-8")
