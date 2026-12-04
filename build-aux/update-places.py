#!/usr/bin/env python3
"""Builds data/places.tsv.xz from GeoNames (https://www.geonames.org, CC BY 4.0).

Places with more than 500 people or that are capitals, with their names in
every language GeoNames has, and the names of their countries and first-level
regions.

Format, one record per line, tab-separated, in sections:
  #places   name, latitude, longitude, region key, population
  #regions  key ("US" or "US.AR"), name
  #names    place index (or region key), language, name; per place and
            language the preferred name comes first

Usage: build-aux/update-places.py [download directory]
"""

import io
import lzma
import re
import sys
import urllib.request
import zipfile
from pathlib import Path

BASE = "https://download.geonames.org/export/dump/"
SKIP_LANGS = {"abbr", "post", "iata", "icao", "faac", "wkdt", "unlc", "link", "fr_1793"}
LANG = re.compile(r"^[a-z]{2,3}(-[A-Za-z]{2,4})?$")


def fetch(cache: Path, name: str) -> Path:
    path = cache / name
    if not path.exists():
        print(f"downloading {name}", file=sys.stderr)
        urllib.request.urlretrieve(BASE + name, path)
    return path


def lines(path: Path, member: str | None = None):
    if member:
        with zipfile.ZipFile(path) as z, z.open(member) as f:
            for line in io.TextIOWrapper(f, encoding="utf-8"):
                yield line.rstrip("\n")
    else:
        with open(path, encoding="utf-8") as f:
            for line in f:
                yield line.rstrip("\n")


def main():
    cache = Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/geonames")
    cache.mkdir(parents=True, exist_ok=True)
    out = Path(__file__).resolve().parent.parent / "data" / "places.tsv.xz"

    places = []
    index = {}
    for f in (line.split("\t") for line in lines(fetch(cache, "cities500.zip"), "cities500.txt")):
        key = f"{f[8]}.{f[10]}"
        index[f[0]] = len(places)
        places.append((f[1], f"{float(f[4]):.4f}", f"{float(f[5]):.4f}", key, f[14] or "0"))

    regions = {}
    region_ids = {}
    for line in lines(fetch(cache, "countryInfo.txt")):
        if line.startswith("#") or not line:
            continue
        f = line.split("\t")
        regions[f[0]] = f[4]
        region_ids[f[16]] = f[0]
    for f in (line.split("\t") for line in lines(fetch(cache, "admin1CodesASCII.txt"))):
        regions[f[0]] = f[1]
        region_ids[f[3]] = f[0]
    used = {p[3] for p in places} | {p[3].split(".")[0] for p in places}
    regions = {k: v for k, v in regions.items() if k in used}

    names = {}
    for f in (line.split("\t") for line in lines(fetch(cache, "alternateNamesV2.zip"), "alternateNamesV2.txt")):
        if f[2] in SKIP_LANGS or not LANG.match(f[2]) or f[6] == "1" or f[7] == "1":
            continue
        if f[1] in index:
            owner, own_name = index[f[1]], places[index[f[1]]][0]
        elif f[1] in region_ids and region_ids[f[1]] in regions:
            owner = region_ids[f[1]]
            own_name = regions[owner]
        else:
            continue
        if f[3] == own_name:
            continue
        lang = f[2].split("-")[0]
        entry = names.setdefault((owner, lang), [])
        if f[3] in entry:
            continue
        if f[4] == "1":
            entry.insert(0, f[3])
        else:
            entry.append(f[3])

    text = io.StringIO()
    text.write("#places\n")
    for p in places:
        text.write("\t".join(p) + "\n")
    text.write("#regions\n")
    for key, name in sorted(regions.items()):
        text.write(f"{key}\t{name}\n")
    text.write("#names\n")
    for (owner, lang), entry in sorted(names.items(), key=lambda kv: (str(kv[0][0]), kv[0][1])):
        for name in entry:
            text.write(f"{owner}\t{lang}\t{name}\n")
    data = lzma.compress(text.getvalue().encode(), preset=9 | lzma.PRESET_EXTREME)
    out.write_bytes(data)
    print(f"{len(places)} places, {len(regions)} regions, {len(data)} bytes", file=sys.stderr)


if __name__ == "__main__":
    main()
