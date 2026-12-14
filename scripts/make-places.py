"""Writes crates/photocoop-core/data/places.bin: the names of places PhotoCoop knows without
asking anybody (see crates/photocoop-core/src/places.rs, which reads it).

    python -I scripts/make-places.py <Limiti01012026_g.zip> <cities500.zip>

- Italy: the boundaries of the municipalities, simplified version, by ISTAT (CC BY 4.0):
  https://www.istat.it/notizia/confini-delle-unita-amministrative-a-fini-statistici-al-1-gennaio-2018-2/
- The other countries: the towns of GeoNames with more than 500 people (CC BY 4.0):
  https://download.geonames.org/export/dump/

Both are changed here: the boundaries become a grid of cells about 100 m wide, the towns keep
only name, country, position and size. Only the Python standard library is needed.

The file, little endian, `str` being a length byte and UTF-8 text, `varint` LEB128:

    "PCPL" and the version, 1, as a byte
    Italy: u16 count of the provinces, a str each
           u16 count of the municipalities, sorted by ISTAT code: u8 province, str name
           f64 south, f64 west, f64 cell height, f64 cell width, in degrees
           u16 rows; for each, south to north, the u32 offset of its runs from the first one;
           then the u32 end of the last
           runs: varint of the cells it spans, varint of what is there: 0 for none, else the
           zigzag difference from the municipality before in the row, plus 1
    World: u16 count of the countries, two letters each
           u16 count of the squares of one degree with a town: i16 south, i16 west, u32 offset
           of its towns from the first one; then the u32 end of the last
           towns: u16 latitude and u16 longitude inside the square, in 1/65536 of a degree,
           u8 size (the base 2 logarithm of the population, times 8), u8 country, str name
"""

import math
import struct
import sys
import zipfile
from collections import defaultdict
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "crates/photocoop-core/data/places.bin"

# One cell: about 100 m both ways in the middle of Italy.
CELL_LAT = 1 / 1100
CELL_LON = 1 / 820
# Neighbourhoods, and places that are no more: people know the town they are in.
NOT_TOWNS = {"PPLX", "PPLQ", "PPLH", "PPLW", "PPLCH"}


def text(s):
    data = s.encode("utf-8")
    assert 0 < len(data) < 256, s
    return bytes([len(data)]) + data


def varint(n):
    out = bytearray()
    while n > 127:
        out.append(n & 127 | 128)
        n >>= 7
    out.append(n)
    return bytes(out)


def dbf(data):
    """The rows of a dBase table, as dictionaries."""
    count, header, width = struct.unpack("<IHH", data[4:12])
    fields, at = [], 32
    while data[at] != 13:
        fields.append((data[at : at + 11].split(b"\0")[0].decode("ascii"), data[at + 16]))
        at += 32
    for i in range(count):
        at = header + i * width + 1
        row = {}
        for name, length in fields:
            row[name] = data[at : at + length].decode("utf-8").strip()
            at += length
        yield row


def shapes(data):
    """The polygons of a shapefile: for each, its rings as lists of points."""
    at = 100
    while at < len(data):
        length = struct.unpack(">i", data[at + 4 : at + 8])[0] * 2
        kind, *_, parts, points = struct.unpack("<i4d2i", data[at + 8 : at + 52])
        assert kind == 5
        starts = [*struct.unpack(f"<{parts}i", data[at + 52 : at + 52 + 4 * parts]), points]
        flat = struct.unpack(f"<{2 * points}d", data[at + 52 + 4 * parts : at + 8 + length])
        pairs = list(zip(flat[::2], flat[1::2]))
        yield [pairs[a:b] for a, b in zip(starts, starts[1:])]
        at += 8 + length


def utm32_inverse(east, north):
    """Latitude and longitude, in degrees, of a point in UTM zone 32 North on WGS 84."""
    f = 1 / 298.257223563
    n = f / (2 - f)
    radius = 6378137 / (1 + n) * (1 + n**2 / 4 + n**4 / 64)
    beta = (n / 2 - 2 * n**2 / 3 + 37 * n**3 / 96, n**2 / 48 + n**3 / 15, 17 * n**3 / 480)
    delta = (2 * n - 2 * n**2 / 3 - 2 * n**3, 7 * n**2 / 3 - 8 * n**3 / 5, 56 * n**3 / 15)
    xi, eta = north / (0.9996 * radius), (east - 500000) / (0.9996 * radius)
    xi0 = xi - sum(b * math.sin(2 * j * xi) * math.cosh(2 * j * eta) for j, b in enumerate(beta, 1))
    eta0 = eta - sum(b * math.cos(2 * j * xi) * math.sinh(2 * j * eta) for j, b in enumerate(beta, 1))
    chi = math.asin(math.sin(xi0) / math.cosh(eta0))
    lat = chi + sum(d * math.sin(2 * j * chi) for j, d in enumerate(delta, 1))
    return math.degrees(lat), 9 + math.degrees(math.atan2(math.sinh(eta0), math.cos(xi0)))


def italy(path):
    files = zipfile.ZipFile(path)
    read = lambda end: files.read(next(n for n in files.namelist() if n.endswith(end)))
    towns = list(dbf(read("Com01012026_g_WGS84.dbf")))
    provinces = {p["COD_UTS"]: p["SIGLA"] for p in dbf(read("ProvCM01012026_g_WGS84.dbf"))}
    codes = sorted(set(provinces.values()))
    outlines = [
        (town, [[utm32_inverse(*p) for p in ring] for ring in rings])
        for town, rings in zip(towns, shapes(read("Com01012026_g_WGS84.shp")), strict=True)
    ]
    outlines.sort(key=lambda o: int(o[0]["PRO_COM"]))

    south = min(p[0] for _, rings in outlines for ring in rings for p in ring)
    north = max(p[0] for _, rings in outlines for ring in rings for p in ring)
    west = min(p[1] for _, rings in outlines for ring in rings for p in ring)
    rows = [[] for _ in range(math.ceil((north - south) / CELL_LAT) + 1)]
    for k, (_, rings) in enumerate(outlines):
        # Where the outline crosses the middle of each row: inside between one and the next.
        crossings = defaultdict(list)
        for ring in rings:
            for (lat1, lon1), (lat2, lon2) in zip(ring, ring[1:]):
                if lat1 > lat2:
                    lat1, lon1, lat2, lon2 = lat2, lon2, lat1, lon1
                first = math.ceil((lat1 - south) / CELL_LAT - 0.5)
                last = math.ceil((lat2 - south) / CELL_LAT - 0.5)
                for row in range(first, last):
                    lat = south + (row + 0.5) * CELL_LAT
                    crossings[row].append(lon1 + (lon2 - lon1) * (lat - lat1) / (lat2 - lat1))
        for row, lons in crossings.items():
            lons.sort()
            for a, b in zip(lons[::2], lons[1::2], strict=True):
                a = math.ceil((a - west) / CELL_LON - 0.5)
                b = math.ceil((b - west) / CELL_LON - 0.5)
                if b > a:
                    rows[row].append((a, b, k))

    runs, offsets = bytearray(), []
    for row in rows:
        offsets.append(len(runs))
        at, before, last = 0, 0, None
        merged = []
        for a, b, k in sorted(row):
            a = max(a, at)
            if b <= a:
                continue
            if a > at:
                merged.append((a - at, None))
            if merged and merged[-1][1] == k:
                merged[-1] = (merged[-1][0] + b - a, k)
            else:
                merged.append((b - a, k))
            at = b
        for cells, k in merged:
            runs += varint(cells)
            if k is None:
                runs += varint(0)
            else:
                step = k - before
                runs += varint((step * 2 if step >= 0 else -step * 2 - 1) + 1)
                before = k
    offsets.append(len(runs))

    out = bytearray(struct.pack("<H", len(codes)))
    for code in codes:
        out += text(code)
    out += struct.pack("<H", len(outlines))
    for town, _ in outlines:
        # Bilingual names keep the Italian one, which comes first: "Bolzano/Bozen".
        name = town["COMUNE"].split("/")[0]
        if town["COMUNE_A"]:
            name = name.removesuffix("-" + town["COMUNE_A"])
        out += bytes([codes.index(provinces[town["COD_UTS"]])]) + text(name)
    out += struct.pack("<4dH", south, west, CELL_LAT, CELL_LON, len(rows))
    out += struct.pack(f"<{len(offsets)}I", *offsets) + runs
    print(f"Italy: {len(outlines)} municipalities, {len(rows)} rows, {len(out)} bytes")
    return bytes(out)


def world(path):
    squares, countries, count = defaultdict(list), set(), 0
    with zipfile.ZipFile(path).open("cities500.txt") as lines:
        for line in lines:
            row = line.decode("utf-8").rstrip("\n").split("\t")
            name, lat, lon, kind, country = row[1], float(row[4]), float(row[5]), row[7], row[8]
            if country == "IT" or kind in NOT_TOWNS:
                continue
            size = min(255, round(8 * math.log2(max(1, int(row[14])))))
            squares[math.floor(lat), math.floor(lon)].append((lat, lon, size, country, name))
            countries.add(country)
            count += 1
    countries = sorted(countries)
    out = bytearray(struct.pack("<H", len(countries))) + "".join(countries).encode("ascii")
    out += struct.pack("<H", len(squares))
    towns = bytearray()
    for (south, west), inside in sorted(squares.items()):
        out += struct.pack("<hhI", south, west, len(towns))
        for lat, lon, size, country, name in sorted(inside):
            at = [min(65535, round((v - edge) * 65536)) for v, edge in ((lat, south), (lon, west))]
            towns += struct.pack("<HHBB", *at, size, countries.index(country)) + text(name)
    out += struct.pack("<I", len(towns)) + towns
    print(f"World: {count} towns, {len(countries)} countries, {len(squares)} squares, {len(out)} bytes")
    return bytes(out)


if __name__ == "__main__":
    data = b"PCPL\x01" + italy(sys.argv[1]) + world(sys.argv[2])
    OUT.parent.mkdir(exist_ok=True)
    OUT.write_bytes(data)
    print(f"{OUT}: {len(data)} bytes")
