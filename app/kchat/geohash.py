"""Geohash: o mínimo para a interface desenhar e escolher regiões no globo."""
from __future__ import annotations

from typing import Tuple

ALPHABET = "0123456789bcdefghjkmnpqrstuvwxyz"


def encode(lat: float, lon: float, precision: int) -> str:
    lat_r, lon_r = [-90.0, 90.0], [-180.0, 180.0]
    out, bits, is_lon = "", 0, True
    value = 0
    while len(out) < precision:
        rng, v = (lon_r, lon) if is_lon else (lat_r, lat)
        mid = (rng[0] + rng[1]) / 2
        upper = v >= mid
        rng[0 if upper else 1] = mid
        value = (value << 1) | upper
        is_lon = not is_lon
        bits += 1
        if bits == 5:
            out += ALPHABET[value]
            bits = value = 0
    return out


def bbox(geohash: str) -> Tuple[float, float, float, float]:
    """(lat mínima, lat máxima, lon mínima, lon máxima)."""
    lat_r, lon_r = [-90.0, 90.0], [-180.0, 180.0]
    is_lon = True
    for ch in geohash:
        value = ALPHABET.index(ch)
        for mask in (16, 8, 4, 2, 1):
            rng = lon_r if is_lon else lat_r
            rng[0 if value & mask else 1] = (rng[0] + rng[1]) / 2
            is_lon = not is_lon
    return lat_r[0], lat_r[1], lon_r[0], lon_r[1]
