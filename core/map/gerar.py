#!/usr/bin/env python3
"""Gera world.txt e places.csv a partir do Natural Earth (domínio público).

Só é preciso rodar de novo para atualizar os dados; os arquivos gerados ficam no repositório.

  B=https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson
  for f in ne_110m_land ne_110m_admin_0_boundary_lines_land \\
           ne_50m_admin_0_countries ne_10m_populated_places; do
    curl -fLo /tmp/ne/$f.geojson $B/$f.geojson
  done
  ./gerar.py /tmp/ne
"""
import json
import os
import sys
import unicodedata
from collections import Counter

MIN_POP = 300_000          # fora do Brasil; capitais entram sempre
HERE = os.path.dirname(os.path.abspath(__file__))

# O Natural Earth usa português de Portugal; aqui, as formas brasileiras.
PT_BR = {
    # países
    "Vietname": "Vietnã", "Irão": "Irã", "Quénia": "Quênia", "Polónia": "Polônia", "Iémen": "Iêmen",
    "Madagáscar": "Madagascar", "Roménia": "Romênia", "Chéquia": "Tchéquia", "Bielorrússia": "Belarus",
    "República da Irlanda": "Irlanda", "Arménia": "Armênia", "Eslovénia": "Eslovênia",
    "Macedónia do Norte": "Macedônia do Norte", "Letónia": "Letônia", "Estónia": "Estônia",
    "Maurícia": "Maurício", "Nova Caledónia": "Nova Caledônia", "Mónaco": "Mônaco",
    "Ilhas Caimão": "Ilhas Cayman", "Turquemenistão": "Turcomenistão", "Sara Ocidental": "Saara Ocidental",
    "Essuatíni": "Essuatíni (Suazilândia)",
    # cidades
    "Amesterdão": "Amsterdã", "Banguecoque": "Bangkok", "Bagdade": "Bagdá",
    "Bombaim": "Mumbai", "Camberra": "Canberra", "Carcóvia": "Kharkiv", "Cidade Quezon": "Quezon City",
    "Cidade Davao": "Davao", "Copenhaga": "Copenhague", "Cáli": "Cali", "Córdova": "Córdoba",
    "Deli": "Délhi", "Duisburgo": "Duisburg", "Estugarda": "Stuttgart",
    "Helsínquia": "Helsinque", "Madrid": "Madri", "Meshed": "Mashhad",
    "Monterrei": "Monterrey", "Moscovo": "Moscou", "Nagoia": "Nagoya", "Nova Deli": "Nova Délhi",
    "Nova Iorque": "Nova York", "Nuremberga": "Nuremberg", "Novo Taipé": "Nova Taipé",
    "Nur-Sultã": "Astana", "Teerão": "Teerã", "Tunes": "Túnis",
    "Augsburgo": "Augsburg", "Jamena": "N'Djamena",
}
# Só para os EUA: o original "traduz" nomes que no Brasil ficam em espanhol.
PT_BR_USA = {"São José": "San José", "Santo António": "San Antonio"}
EXTRA_ALIASES = {
    "USA": ["EUA", "USA", "Estados Unidos da América"], "GBR": ["Inglaterra", "UK", "Escócia", "Gales"],
    "NLD": ["Holanda", "Netherlands"], "CZE": ["República Tcheca"], "ARE": ["EAU", "UAE"],
    "MMR": ["Birmânia"], "BLR": ["Bielorrússia"],
}
# Nome em inglês (coluna nome_en, usada com a interface em inglês) quando o do Natural Earth não serve.
EN = {"Madrid": "Madrid", "København": "Copenhagen", "Nürnberg": "Nuremberg"}
# Registros errados no original (homônimos com a população da cidade grande).
WRONG = {("BRA", "Natal", "Amazonas"), ("BRA", "Vila Velha", "Amapi"), ("BRA", "Crato", "Amazonas")}


def clean(text):
    """Tira caracteres invisíveis e espaços repetidos (há alguns no original)."""
    return " ".join("".join(c for c in text or "" if unicodedata.category(c) != "Cf").split())


def fold(text):
    """Sem acentos e em minúsculas, para comparar nomes."""
    return "".join(c for c in unicodedata.normalize("NFD", text) if unicodedata.category(c) != "Mn").lower()


def names(code, pt, *others):
    """Nome em pt-BR e os apelidos (inglês, pt-PT…) que também servem para a busca."""
    pt = clean(pt)
    name = (PT_BR_USA.get(pt) if code == "USA" else None) or PT_BR.get(pt, pt)
    aliases = []
    for a in (pt, *others):
        a = clean(a)
        if a and a != name and a not in aliases:
            aliases.append(a)
    return name, "|".join(aliases)


def features(src, name):
    with open(os.path.join(src, name + ".geojson"), encoding="utf-8") as f:
        return json.load(f)["features"]


def encode_line(tag, coords):
    """Uma linha por polígono/fronteira: tag e pares lon,lat em centésimos de grau."""
    pts = []
    for lon, lat, *_ in coords:
        p = f"{round(lon * 100)},{round(lat * 100)}"
        if not pts or pts[-1] != p:
            pts.append(p)
    return f"{tag} " + " ".join(pts)


def write_world(src):
    out = []
    for f in features(src, "ne_110m_land"):
        for ring in f["geometry"]["coordinates"][:1]:
            out.append(encode_line("L", ring))
        for ring in f["geometry"]["coordinates"][1:]:      # mares internos (Cáspio)
            out.append(encode_line("W", ring))
    for f in features(src, "ne_110m_admin_0_boundary_lines_land"):
        g = f["geometry"]
        for line in [g["coordinates"]] if g["type"] == "LineString" else g["coordinates"]:
            out.append(encode_line("B", line))
    with open(os.path.join(HERE, "world.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")


def write_places(src):
    rows, known = [], set()
    for f in features(src, "ne_50m_admin_0_countries"):
        p = f["properties"]
        code = p["ADM0_A3"]
        known.add(code)
        name, aliases = names(code, p["NAME_PT"] or p["NAME"], p["NAME_EN"], *EXTRA_ALIASES.get(code, []))
        en = clean(EN.get(p["NAME"], p["NAME"]))
        rows.append(("P", code, name, p["LABEL_Y"], p["LABEL_X"], p["POP_EST"], aliases, en))
    cities = {}
    for f in features(src, "ne_10m_populated_places"):
        p = f["properties"]
        code, state = p["ADM0_A3"], p["ADM1NAME"] or ""
        if code not in known or (code, p["NAME_PT"], state) in WRONG:
            continue
        if code != "BRA" and not p["ADM0CAP"] and p["POP_MAX"] < MIN_POP:
            continue
        lon, lat = f["geometry"]["coordinates"][:2]
        name, aliases = names(code, p["NAME_PT"] or p["NAME"], p["NAME"], p["NAME_EN"])
        en = clean(EN.get(p["NAME"], p["NAME"]))
        key = (code, name, state)
        if key not in cities or cities[key][2] < p["POP_MAX"]:      # o original repete algumas
            cities[key] = (lat, lon, p["POP_MAX"], aliases, en)
    repeated = Counter((code, name) for code, name, _ in cities)
    for (code, name, state), (lat, lon, pop, aliases, en) in cities.items():
        if repeated[code, name] > 1 and state:
            name, en = f"{name} ({state})", f"{en} ({state})"
        rows.append(("C", code, name, lat, lon, pop, aliases, en))
    rows.sort(key=lambda r: (r[0] != "P", -r[5], r[2]))
    with open(os.path.join(HERE, "places.csv"), "w", encoding="utf-8") as f:
        f.write("tipo;país;nome;lat;lon;população;apelidos;nome_en\n")
        for kind, code, name, lat, lon, pop, aliases, en in rows:
            assert ";" not in name + aliases + en
            if en == name or (fold(en) == fold(name) and not en.isascii()):    # Montreal, não Montréal
                en = ""
            f.write(f"{kind};{code};{name};{lat:.3f};{lon:.3f};{int(pop)};{aliases};{en}\n")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    write_world(sys.argv[1])
    write_places(sys.argv[1])
