"""Audit vanilla blockstate coverage and the skins of all required static parts."""

import argparse
from functools import cache
import json
from pathlib import Path
from zipfile import ZipFile

DATA = Path(__file__).resolve().parents[1] / "data"
ASSETS = DATA / "assets" / "minecraft"
REGISTRY = json.loads((ASSETS / "violet_map/renderers.json").read_text())["blocks"]
FLUIDS = {name for name, row in json.loads((DATA / "block-overrides.json").read_text()).items() if "fluid" in row}
WET = {"minecraft:" + row.split("\t")[0] for row in (DATA / "blocks.tsv").read_text().splitlines()[1:]
       if row.split("\t")[4] == "1"}
# Intentional invisible terrain, plus moving geometry that needs block entity NBT.
INVISIBLE = {"air", "cave_air", "void_air", "light", "barrier", "structure_void", "moving_piston"}


def variants(state):
    groups = list(state.get("variants", {}).values())
    groups.extend(row["apply"] for row in state.get("multipart", []))
    for group in groups:
        for entry in group if isinstance(group, list) else [group]:
            yield entry["model"]


def audit(client):
    problems = []
    with ZipFile(client) as jar:
        files = set(jar.namelist())
        prefix = "assets/minecraft/blockstates/"
        states = sorted(name for name in files if name.startswith(prefix) and name.endswith(".json"))

        @cache
        def geometry(model):
            path = "assets/minecraft/models/" + model.removeprefix("minecraft:") + ".json"
            if path not in files:
                return False
            data = json.loads(jar.read(path))
            if "elements" in data:
                return bool(data["elements"])
            return "parent" in data and geometry(data["parent"])

        for path in states:
            block = path[len(prefix):-5]
            name = "minecraft:" + block
            ordinary = any(geometry(model) for model in variants(json.loads(jar.read(path))))
            parts = REGISTRY.get(name, [])
            if not ordinary and not parts and name not in FLUIDS and block not in INVISIBLE and name not in WET:
                problems.append(f"{name} has no ordinary geometry, static parts or fluid")
            for part in parts:
                if ordinary and not part.get("overlay"):
                    continue
                sprite = part["texture"].removeprefix("minecraft:")
                if f"assets/minecraft/textures/{sprite}.png" not in files:
                    problems.append(f"{name} missing sprite {sprite}")
                template = ASSETS / "models" / (part["model"].removeprefix("minecraft:") + ".json")
                if not template.exists() or not json.loads(template.read_text()).get("quads"):
                    problems.append(f"{name} missing template {template.name}")
        if not states:
            problems.append("no blockstates in client")
        print(client.name, len(states), "blockstates,", len(problems), "issues")
        for issue in sorted(set(problems)):
            print(issue)
        return len(problems)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("clients", nargs="+", type=Path)
    raise SystemExit(int(sum(map(audit, parser.parse_args().clients)) != 0))
