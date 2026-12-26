"""Reproducible Lantern Quarter comparison. Run from renderer, after a release build."""
import argparse
import base64
import contextlib
import copy
import hashlib
import io
import json
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
from time import perf_counter, sleep

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "cli" / "design"))
import wupa

CAMERA = dict(eye=[165, 86, 374], target=[191, 83, 349], fov=58)
FRAME = dict(camera=CAMERA, ambient=0.33, skyDarken=1.0, encode=False)
DESIGN = "target/release/violet-designer"
RENDER = "target/release/violet-renderer"


def ms(start):
    return (perf_counter() - start) * 1000


def read(p):
    line = p.stdout.readline()
    if not line:
        raise RuntimeError(f"server closed with {p.wait()}")
    data = json.loads(line)
    if "error" in data:
        raise RuntimeError(data["error"])
    return data


def ask(p, **command):
    p.stdin.write((json.dumps(command, separators=(",", ":")) + "\n").encode())
    p.stdin.flush()
    return read(p)


@contextlib.contextmanager
def serve(command):
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
        try:
            yield p, read(p)
        finally:
            p.stdin.close()
            p.wait(timeout=30)
            if p.returncode:
                raise RuntimeError(f"{command[0]} exited {p.returncode}")


def plan(path):
    return {(x, y, z): block for x, y, z, block in json.loads(path.read_bytes())["changes"]}


def python_generator(scene):
    # Fairer than spawning Python every time. Cache the original Site and run the
    # unchanged validation and finish stages, omitting the four files for hot edits.
    template = wupa.Site(scene)
    hip = wupa.hip

    def fresh(_):
        obj = copy.copy(template)
        obj.changes, obj.owner, obj.reserves = {}, {}, []

        def finish(_):
            obj.finish()
            return dict(changed=len(obj.changes), columns=0, phases={}, bounds=[], removed={})
        obj.export = finish
        return obj

    wupa.Site = fresh

    def generate(brick):
        def roof(x, z, y, r, d, tile=wupa.BLACK, edge="polished_blackstone_brick"):
            if brick and (x, z, y) == (194, 350, 84):
                tile = wupa.RED
            hip(x, z, y, r, d, tile, edge)
        wupa.hip = roof
        with contextlib.redirect_stdout(io.StringIO()):
            wupa.build(scene, None)
        return wupa.site.changes
    return template, generate


def digest(png):
    return hashlib.sha256(png).hexdigest()


def png_bytes(data):
    return base64.b64decode(data["output"].split(",", 1)[1])


def save_image(path, png):
    with path.open("xb") as out:
        out.write(png)
    return digest(png)


def cold(args, common, reference, work):
    rows = []
    for i in range(args.cold):
        paths = [work / f"py{i}.json", work / f"star{i}.json"]
        commands = [
            [sys.executable, "-B", "cli/design/wupa.py", args.site / "original", paths[0]],
            [*common, "--out", paths[1], "--bundle"],
        ]
        row = {}
        for side in (i % 2, 1 - i % 2):
            start = perf_counter()
            data = subprocess.check_output(commands[side])
            row[["python", "starlark"][side]] = ms(start)
            if side:
                meta = json.loads(data)
                row.update(snapshot=meta["snapshotMs"], compile=meta["compileMs"],
                           eval=meta["init"]["evalMs"], compose=meta["init"]["composeMs"])
        for path in paths:
            assert plan(path) == reference
            assert path.with_suffix(".steps.csv").stat().st_size > 0
        assert plan(paths[0].with_suffix(".reverse.json")) == plan(paths[1].with_suffix(".reverse.json"))
        rows.append(row)
    return rows


def show(title, rows):
    if rows:
        print(title, {key: round(statistics.median(r[key] for r in rows), 3) for key in rows[0]}, flush=True)


def frame_samples(old, new, palette, template, reference, target, count, idle=0):
    # Run each resident alone, back-to-back. No Python generation or file I/O
    # between frames. The designer alternates historical projections.
    positions = [p for p in reference.keys() | target.keys() if reference.get(p) != target.get(p)]
    writes = [[[*p, palette[plan.get(p) or template.original(*p)]] for p in positions]
              for plan in (target, reference)]
    rows = [{} for _ in range(count)]
    for command, label in ((old, "old"), (new, "new")):
        with serve(command) as (server, _):
            if label == "new":
                ask(server, op="preview", frame=FRAME)
                ask(server, op="params", values={"hall_roof": "brick"})
                ask(server, op="undo")
            for i in range(count + 6):
                if idle and i >= 6:
                    sleep(idle / 1000)
                if label == "old":
                    data = ask(server, mode="set", changes=writes[i % 2], **FRAME)
                    elapsed = data["times"]["total"]
                else:
                    ask(server, op="undo" if i % 2 else "redo")
                    data = ask(server, op="preview", frame=FRAME)["result"]
                    elapsed = data["totalMs"]
                    assert data["mode"] == "incremental" and data["changed"] == len(positions)
                assert data["dirty"] == 4
                if i >= 6:
                    row = rows[i - 6]
                    row[label] = elapsed
                    for field in ("mesh", "install", "submit", "readback"):
                        row[f"{label}_{field}"] = data["times"][field]
    show(f"frames (idle {idle}ms)", rows)
    return rows


def palette_check(command, images, work):
    # Mix an already-resident roof material with a missing state in another
    # tile. Compare on-demand registration and a fresh preloaded process.
    plan_path = work / "palette.json"
    result = {}
    for preload in (False, True):
        with serve(command + (["--palette", plan_path] if preload else [])) as (editor, _):
            frame = dict(FRAME, encode=True)
            original = digest(png_bytes(ask(editor, op="preview", frame=frame)["result"]))
            if not preload:
                assert original == images["default"]
            start = perf_counter()
            ask(editor, op="begin")
            ask(editor, op="params", values={"hall_roof": "brick"})
            ask(editor, op="layer", name="test", group="trial")
            ask(editor, op="set", layer="test", at=[194, 100, 350], state="acacia_button")
            shot = ask(editor, op="preview", frame=frame)["result"]
            elapsed = ms(start)
            mode = "preloaded" if preload else "registration"
            assert shot["mode"] == "incremental" and shot["dirty"] < shot["sections"]
            assert shot["registered"] == (0 if preload else 1)
            result[mode] = dict(ms=shot["totalMs"], wallMs=elapsed, dirty=shot["dirty"],
                                registered=shot["registered"], atlasChanged=shot["atlasChanged"],
                                materialMs=shot["materialMs"], hash=digest(png_bytes(shot)))
            if not preload:
                ask(editor, op="export", path=str(plan_path), layer="test")
            start = perf_counter()
            ask(editor, op="rollback")
            restored = ask(editor, op="preview", frame=frame)["result"]
            result[mode]["rollbackWallMs"] = ms(start)
            assert digest(png_bytes(restored)) == original
            result[mode]["rollbackMs"] = restored["totalMs"]
    assert result["registration"]["hash"] == result["preloaded"]["hash"]
    return result


def measure(args, common, template, generate, reference, target, work):
    before = args.site / "built"
    doc = json.loads((before / "scene.json").read_bytes())
    palette = {wupa.state(b["name"].removeprefix("minecraft:"), **b.get("properties", {})): i
               for i, b in enumerate(doc["palette"])}
    old = [RENDER, "--scene", before, "--relight", "--gpu", args.gpu,
           "--camera", json.dumps(CAMERA), "--ambient", "0.33"]
    new = [*common, "--jar", args.jar, "--serve", "--gpu", args.gpu]
    prev = reference
    images = {}
    samples = [{} for _ in range(args.runs)]
    for side, command in enumerate((old, new)):
        with serve(command) as (server, info):
            if side == 0:
                stats = info["stats"]
                images["pythonDefault"] = digest(png_bytes(info["first"]))
            else:
                init = info
                first = ask(server, op="preview", frame=dict(FRAME, encode=True))["result"]
                assert first["adapter"] == stats["gpu"]
                images["default"] = save_image(args.out / "copper.png", png_bytes(first))
                first.pop("output")
                print(first["adapter"], "default PNG equal", images["default"] == images["pythonDefault"], flush=True)
            for i in range(args.runs + 2):
                brick = i % 2 == 0
                row = samples[i - 2] if i >= 2 else {}
                # Two untimed changes cover exact PNG equality in both directions.
                frame = dict(FRAME, encode=i < 2)
                start = perf_counter()
                if side == 0:
                    cur = generate(brick)
                    row["pythonGenerate"] = ms(start)
                    delta = [[*p, palette[cur.get(p) or template.original(*p)]] for p in prev.keys() | cur.keys()
                             if prev.get(p) != cur.get(p)]
                    row["pythonReady"] = ms(start)
                    result = ask(server, mode="set", changes=delta, **frame)
                    row["pythonTotal"] = ms(start)
                    row["pythonFrame"] = result["times"]["total"]
                    row["pythonDirty"] = result["dirty"]
                    assert len(delta) == 181 and cur == (target if brick else reference)
                    prev = cur
                    if i < 2:
                        images[f"python{i}"] = digest(png_bytes(result))
                else:
                    change = ask(server, op="params", values={"hall_roof": "brick" if brick else None})
                    row["starReady"] = ms(start)
                    result = ask(server, op="preview", frame=frame)["result"]
                    row["starTotal"] = ms(start)
                    row["starFrame"] = result["totalMs"]
                    row["starEval"] = change["result"]["evalMs"]
                    row["starCompose"] = change["result"]["composeMs"]
                    row["starDirty"] = result["dirty"]
                    assert result["mode"] == "incremental" and result["changed"] == 181
                    assert change["result"]["componentHits"] == 18
                    if i < 2:
                        images[f"star{i}"] = digest(png_bytes(result))
                        if brick:
                            save_image(args.out / "brick.png", png_bytes(result))
                            out = work / "brick.json"
                            ask(server, op="export", path=str(out))
                            assert plan(out) == target
                row["pythonSubmit" if side == 0 else "starSubmit"] = result["times"]["submit"]
    with serve(new + ["--params", '{"hall_roof":"brick"}']) as (fresh, _):
        images["freshBrick"] = digest(png_bytes(ask(fresh, op="preview", frame=dict(FRAME, encode=True))["result"]))
    show("hot", samples)
    print("PNG", images)
    frames = frame_samples(old, new, palette, template, reference, target, max(40, 2 * args.runs))
    idle = (frame_samples(old, new, palette, template, reference, target, 10, args.idle_ms)
            if args.idle_ms else [])
    check = palette_check(new, images, work)
    return dict(stats=stats, first=first, samples=samples, images=images, init=init, frames=frames, palette=check,
                idleMs=args.idle_ms, idle=idle)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", type=Path, default=Path("results/wupa"))
    parser.add_argument("--jar", type=Path, required=True)
    parser.add_argument("--gpu", default="nvidia")
    parser.add_argument("--out", type=Path, required=True, help="new directory outside the snapshots")
    parser.add_argument("--runs", type=int, default=16)
    parser.add_argument("--cold", type=int, default=7)
    parser.add_argument("--idle-ms", type=int, default=0, help="also run 10 pairs with a controlled pause")
    args = parser.parse_args()
    if args.runs < 1 or args.cold < 0 or args.idle_ms < 0:
        parser.error("invalid sample count")
    if any((args.site / d).resolve() in args.out.resolve().parents for d in ("original", "built")):
        parser.error("output inside a snapshot")
    args.out.mkdir(parents=True, exist_ok=False)
    scene = args.site / "original"
    common = [DESIGN, "--scene", scene, "--script", "designer/examples/wupa.star"]
    reference = plan(args.site / "plan.json")
    template, generate = python_generator(scene)
    target = generate(True)
    assert len(reference) == 29790 and generate(False) == reference
    with tempfile.TemporaryDirectory(dir=args.out) as tmp:
        data = dict(python=platform.python_version(), cold=cold(args, common, reference, Path(tmp)))
        show("cold", data["cold"])
        data.update(measure(args, common, template, generate, reference, target, Path(tmp)))
    (args.out / "samples.json").write_text(json.dumps(data, indent=2), encoding="utf-8")
    h = data["images"]
    assert h["star0"] == h["python0"] == h["freshBrick"]
    assert h["star1"] == h["python1"] == h["default"] == h["pythonDefault"]
    assert h["default"] != h["freshBrick"]


if __name__ == "__main__":
    main()
