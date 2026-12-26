"""Compare two violet-designer builds on one GPU. Use -B and run from renderer/.

Run both binaries in sequence, or use --before alone and pass that output
directory to a later --after run via --reference. No world access is needed.
All frames include PNG verification. throughReadbackMs excludes the renderer's
measured encoding and file write. wallMs spans all edits plus preview as seen
by the caller. endToReadbackMs subtracts encoding and file write from wallMs.
"""
import argparse
import contextlib
import json
import math
from pathlib import Path
import statistics
import tempfile
from time import perf_counter, sleep

from bench import CAMERA, FRAME, ask, digest, ms, serve


SCRIPT = Path(__file__).resolve().parent / "examples" / "wupa.star"
CAMERAS = [CAMERA, dict(eye=[176, 93, 382], target=[193, 84, 350], fov=47)]
# Three spans of the visible south roof slope. All are absent from the original
# scene and from the district's generated palette. The last has a facing.
MATERIALS = ["acacia_planks", "diamond_block", "blue_glazed_terracotta[facing=south]"]
# The hall already uses this texture, but exclusively in bottom-half stairs.
STATE_ONLY = "waxed_oxidized_cut_copper_stairs[facing=south,half=top]"


def span(index):
    x = 190 + 3 * index
    return [x, 86, 357], [x + 2, 86, 357]


def paint(index, state=None):
    a, b = span(index)
    return dict(op="brush", group="trial", layer="fascia",
                command={"op": "fill", "from": a, "to": b, "pattern": state or MATERIALS[index]})


def roof(brick):
    return dict(op="params", values={"hall_roof": "brick" if brick else None})


def summarize(rows):
    def stats(values):
        ordered = sorted(values)
        return dict(p50=statistics.median(ordered), p95=ordered[math.ceil(.95 * len(ordered)) - 1],
                    max=ordered[-1], over100=sum(v > 100 for v in ordered))

    result = {}
    for case in dict.fromkeys(row["case"] for row in rows):
        group = [row for row in rows if row["case"] == case]
        fields = ["throughReadbackMs", "totalMs", "actionMs", "wallMs", "endToReadbackMs", "materialMs",
                  "prepareMs", "relightMs", "launchToPngMs", "gapMs", "dirty", "registered"]
        values = {key: stats([r[key] for r in group]) for key in fields if all(key in r for r in group)}
        for field in ("submit", "readback", "mesh", "install", "png"):
            values[field] = stats([r["times"][field] for r in group])
        result[case] = dict(n=len(group), **values)
    return result


class Run:
    def __init__(self, args, side, scratch):
        self.args = args
        self.side = side
        self.command = [getattr(args, side).resolve(), "--scene", args.site / "original",
                        "--script", SCRIPT, "--jar", args.jar, "--gpu", args.gpu, "--serve"]
        self.scratch = scratch
        self.shot = scratch / "frame.png"
        self.rows = []
        self.launches = []

    @contextlib.contextmanager
    def server(self, preload=0):
        command = self.command.copy()
        if preload:
            plan = self.scratch / "palette.json"
            changes = [[*span(i)[0], MATERIALS[i]] for i in range(preload)]
            plan.write_text(json.dumps({"changes": changes}), encoding="utf-8")
            command += ["--palette", plan]
        self.start = perf_counter()
        with serve(command) as (editor, init):
            self.last = self.start
            self.editor = editor
            self.launches.append(dict(preload=preload, startupMs=ms(self.start), init=init))
            self.capture(f"preload{preload}.first" if preload else "first",
                         palette=preload, first=True)
            yield

    def capture(self, case, commands=(), *, camera=0, brick=False, palette=0, added=0,
                pause=0, first=False, full=False):
        # Turn the actual GPU readback into a PNG every time, including
        # the very first frame after the idle interval. Never draw a second
        # verification frame in its place.
        if pause:
            # File hashing and the previous sample's bookkeeping are also
            # time spent idle by the server. Don't pay for that time twice.
            sleep(max(0, pause / 1000 - (perf_counter() - self.last)))
        begin = perf_counter()
        gap = (begin - self.last) * 1000
        actions = []
        for command in commands:
            reply = ask(self.editor, **command)
            actions.append(dict(command=command, result=reply["result"], elapsedMs=reply["elapsedMs"]))
        action_ms = ms(begin)
        frame = dict(FRAME, camera=CAMERAS[camera], encode=True)
        response = ask(self.editor, op="preview", frame=frame, path=str(self.shot), full=full)
        self.last = perf_counter()
        data = response["result"]
        png = self.shot.read_bytes()
        sha = digest(png)
        target = self.args.out / "frames" / f"{sha}.png"
        if not target.exists():
            with target.open("xb") as dest:
                dest.write(png)
        # A preloaded atlas can differ in UV placement from a smaller atlas.
        # Images with the same key must be byte-identical across both builds,
        # preloaded vs appended palettes, remeshing, and transaction rollback.
        key = f"p{palette}-fascia{added}-{'brick' if brick else 'copper'}-camera{camera}"
        wall = (self.last - begin) * 1000
        row = dict(data, case=case, key=key, sha256=sha, image=f"frames/{sha}.png", actions=actions, pauseMs=pause,
                   actionMs=action_ms, gapMs=gap, wallMs=wall, endToReadbackMs=wall - data["times"]["png"],
                   throughReadbackMs=data["totalMs"] - data["times"]["png"],
                   state=response["state"], launch=len(self.launches) - 1)
        if first:
            row["launchToPngMs"] = (self.last - self.start) * 1000
        # Save the complete sample immediately. Consistency checks are deferred
        # so one wrong pixel cannot hide the rest of the performance evidence.
        self.log.write(json.dumps(row, separators=(",", ":")) + "\n")
        self.log.flush()
        self.rows.append(row)

    def resident(self):
        self.capture("roof.first", [roof(True)], brick=True)
        self.capture("roof.restore", [roof(False)])
        for i in range(self.args.runs):
            brick = i % 2 == 0
            self.capture("roof.warm", [roof(brick)], brick=brick)
        if brick:
            self.capture("roof.restore", [roof(False)])
        delays = [(310, self.args.idle_runs)]
        if not self.args.pairs:
            delays.append((1000, self.args.long_runs))
        for delay, runs in delays:
            print(f"{self.side}: {runs} views and edits after {delay} ms idle", flush=True)
            for i in range(runs):
                self.capture(f"view.idle{delay}", camera=(i + 1) % 2, pause=delay)
            if runs % 2:
                self.capture("view.restore")
            for i in range(runs):
                brick = i % 2 == 0
                self.capture(f"roof.idle{delay}", [roof(brick)], brick=brick, pause=delay)
            if runs % 2:
                self.capture("roof.restore", [roof(False)])
        if self.args.pairs:
            return
        print(f"{self.side}: {self.args.expired_runs} views after the default window expires", flush=True)
        for i in range(self.args.expired_runs):
            self.capture("view.idle3100", camera=(i + 1) % 2, pause=3100)
        if self.args.expired_runs % 2:
            self.capture("view.restore")
        for _ in range(self.args.material_runs):
            self.capture("stateOnly", [dict(op="begin"), paint(0, STATE_ONLY)], added="stairs")
            self.capture("stateOnly.full", added="stairs", full=True)
            self.capture("stateOnly.rollback", [dict(op="rollback")])
            for index in range(len(MATERIALS)):
                commands = [dict(op="begin"), roof(True)] if index == 0 else []
                self.capture(f"append{index + 1}", [*commands, paint(index)], brick=True,
                             palette=index + 1, added=index + 1)
            self.capture("rollback", [dict(op="rollback")])

    def preloaded(self, size):
        # A new process fully prepares the exact palette of this prefix. Show
        # the preceding state first to check the new texture really is visible.
        with self.server(size):
            previous = [paint(i) for i in range(size - 1)]
            self.capture(f"preload{size}.prior", [dict(op="begin"), roof(True), *previous],
                         palette=size, brick=True, added=size - 1)
            self.capture(f"preload{size}.edit", [paint(size - 1)], palette=size, brick=True, added=size)
            self.capture(f"preload{size}.full", palette=size, brick=True, added=size, full=True)
            self.capture(f"preload{size}.rollback", [dict(op="rollback")], palette=size)

    def run(self):
        print(f"{self.side}: {self.command[0]}", flush=True)
        with (self.args.out / f"{self.side}.jsonl").open("x", encoding="utf-8") as self.log:
            for _ in range(self.args.cold_runs - 1):
                with self.server():
                    pass
            with self.server():
                self.resident()
            for size in range(1, len(MATERIALS) + 1):
                self.preloaded(size)
        return self.result()

    def result(self):
        result = dict(executable=str(self.command[0]), launches=self.launches, samples=self.rows,
                      summary=summarize(self.rows))
        print(f"{self.side}: {len(self.rows)} frames on {self.rows[0]['adapter']}", flush=True)
        return result


def paired(args, scratch):
    # Alternate which process goes first to reduce thermal and background drift.
    tests = {side: Run(args, side, scratch) for side in ("before", "after")}
    with contextlib.ExitStack() as files:
        for side, run in tests.items():
            run.log = files.enter_context((args.out / f"{side}.jsonl").open("x", encoding="utf-8"))
        for i in range(args.pairs):
            for side in (reversed(tests) if i % 2 else tests):
                with tests[side].server():
                    tests[side].resident()
    return {side: run.result() for side, run in tests.items()}


def verify(runs, paired_only=False):
    images, failures, adapters = {}, [], set()
    for side, run in runs.items():
        for i, row in enumerate(run["samples"]):
            adapters.add(row["adapter"])
            label = f"{side}[{i}] {row['case']}"
            key, sha = row["key"], row["sha256"]
            if images.setdefault(key, sha) != sha:
                failures.append(f"{label}: {key} has {sha}, expected {images[key]}")
            if row["case"].startswith("roof.") and row["changed"] != 181:
                failures.append(f"{label}: expected 181 changed blocks")
            if row["case"].startswith("view.") and row["dirty"]:
                failures.append(f"{label}: camera change unexpectedly remeshed sections")
            if row["case"] in ("first", "rollback") and row["state"]["changes"] != 29790:
                failures.append(f"{label}: wrong original design")
            if side == "after":
                if row["case"] == "stateOnly" or row["case"].startswith("append"):
                    if row["mode"] != "incremental" or row["dirty"] >= row["sections"]:
                        failures.append(f"{label}: registration rebuilt the scene")
                    if row["registered"] != 1:
                        failures.append(f"{label}: expected one new state, got {row['registered']}")
                    if row["atlasChanged"] != row["case"].startswith("append"):
                        failures.append(f"{label}: unexpected atlas change flag")
                if row["case"].endswith(".edit") and row["registered"]:
                    failures.append(f"{label}: preloaded material registered twice")
                if row["case"] == "rollback" and (row["mode"] != "incremental"
                                                   or not row["atlasChanged"] or row["registered"]):
                    failures.append(f"{label}: rollback did not restore the resident atlas")
    if len(adapters) != 1:
        failures.append(f"adapter mismatch {adapters}")
    if len(runs) == 2:
        if {r["key"] for r in runs["before"]["samples"]} != {r["key"] for r in runs["after"]["samples"]}:
            failures.append("not all camera, palette and design combinations were compared")
    if images["p0-fascia0-brick-camera0"] == images["p0-fascia0-copper-camera0"]:
        failures.append("roof edit was invisible")
    if paired_only:
        return dict(ok=not failures, errors=failures, hashes=images)
    if images["p0-fasciastairs-copper-camera0"] == images["p0-fascia0-copper-camera0"]:
        failures.append("state-only edit was invisible")
    for size in range(1, len(MATERIALS) + 1):
        prior = images[f"p{size}-fascia{size - 1}-brick-camera0"]
        if prior == images[f"p{size}-fascia{size}-brick-camera0"]:
            failures.append(f"material {size} was invisible")
    return dict(ok=not failures, errors=failures, hashes=images)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path)
    parser.add_argument("--after", type=Path)
    parser.add_argument("--reference", type=Path, help="directory of an earlier --before run")
    parser.add_argument("--gpu", required=True)
    parser.add_argument("--site", type=Path, default=Path("results/wupa"))
    parser.add_argument("--jar", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--pairs", type=int, default=0,
                        help="alternating pairs of launches, warm roof changes and 310 ms idle tests only")
    parser.add_argument("--quick", action="store_true")
    for name in ("runs", "idle-runs", "long-runs", "expired-runs", "cold-runs", "material-runs"):
        parser.add_argument("--" + name, type=int)
    args = parser.parse_args()
    if args.pairs < 0 or (args.pairs and not (args.before and args.after)):
        parser.error("--pairs needs a positive count and both executables")
    if not args.before and not args.after:
        parser.error("supply --before and/or --after")
    if args.reference and args.before:
        parser.error("use --reference in place of --before")
    for key, normal, quick in [("runs", 20, 2), ("idle_runs", 12, 2), ("long_runs", 5, 1),
                               ("expired_runs", 3, 1), ("cold_runs", 3, 1), ("material_runs", 3, 1)]:
        if getattr(args, key) is None:
            setattr(args, key, quick if args.quick else normal)
        if getattr(args, key) < 1:
            parser.error(f"{key} must be positive")
    out = args.out.resolve()
    if any(out.is_relative_to((args.site / folder).resolve()) for folder in ("original", "built")):
        parser.error("output may not be inside either snapshot")
    if any((p / "level.dat").is_file() for p in out.parents):
        parser.error("output may not be inside a Minecraft world")
    out.mkdir(parents=True, exist_ok=False)
    (out / "frames").mkdir()
    runs = {}
    if args.reference:
        runs["before"] = json.loads((args.reference / "samples.json").read_bytes())["runs"]["before"]
    report = dict(options=vars(args), materials=MATERIALS, stateOnly=STATE_ONLY, cameras=CAMERAS, runs=runs)
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        if args.pairs:
            runs.update(paired(args, Path(scratch)))
        else:
            for side in ("before", "after"):
                if getattr(args, side):
                    runs[side] = Run(args, side, Path(scratch)).run()
    report["checks"] = verify(runs, bool(args.pairs))
    (out / "samples.json").write_text(json.dumps(report, indent=2, default=str), encoding="utf-8")
    for case in ("first", "roof.warm", "view.idle310", "roof.idle310", "view.idle1000",
                 "roof.idle1000", "view.idle3100", "stateOnly", "append1", "append2", "append3", "rollback"):
        if case not in next(iter(runs.values()))["summary"]:
            continue
        field = "throughReadbackMs" if case == "first" or case.startswith("view.") else "endToReadbackMs"
        print(case, field, "(P50 / P95)", end="")
        for side, run in runs.items():
            stat = run["summary"][case][field]
            suffix = f", max {stat['max']:.3f}, >100ms {stat['over100']}" if "idle" in case else ""
            print(f"  {side} {stat['p50']:.3f} / {stat['p95']:.3f}{suffix}", end="")
        print()
    if not report["checks"]["ok"]:
        raise SystemExit("\n".join(report["checks"]["errors"]))
    print(f"Verified {len(report['checks']['hashes'])} distinct states. Samples in {out}")


if __name__ == "__main__":
    main()
