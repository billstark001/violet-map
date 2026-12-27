"""Compare resident violet-renderer builds with identical inputs and rotated request order."""

import argparse
from contextlib import ExitStack
import json
from math import ceil
import os
from pathlib import Path
from statistics import median
import subprocess
from time import perf_counter


def receive(process):
    line = process.stdout.readline()
    if not line:
        raise RuntimeError(f"{process.args[0]} exited with {process.wait()}")
    reply = json.loads(line)
    if "error" in reply:
        raise RuntimeError(reply["error"])
    return reply


def summarize(label, names, groups):
    for name, ms in zip(names, groups):
        ratio = median(x / y for x, y in zip(ms, groups[0]))
        p95 = sorted(ms)[ceil(len(ms) * .95) - 1]
        print(f"{label} {name}  P50 {median(ms):.3f} ms"
              f"  P95 {p95:.3f} ms  paired ratio {ratio:.3f}")


def measure(processes, mode, count, warmup):
    request = json.dumps({"mode": mode, "encode": False}) + "\n"
    samples = [[] for _ in processes]
    for i in range(-warmup, count):
        for j in range(len(processes)):
            k = (i + j) % len(processes)
            process = processes[k]
            process.stdin.write(request)
            process.stdin.flush()
            frame = receive(process)
            if frame["mode"] != mode or frame["output"] is not None:
                raise RuntimeError("unexpected frame")
            if i >= 0:
                samples[k].append(frame["times"])
    for metric in (["mesh", "total"] if mode == "full" else ["total"]):
        summarize(f"{mode}.{metric}", [p.args[0] for p in processes],
                  [[s[metric] for s in frames] for frames in samples])
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", action="append", required=True, help="repeat, baseline first")
    parser.add_argument("--warmup", type=int, default=6)
    parser.add_argument("--full", type=int, default=60)
    parser.add_argument("--view", type=int, default=100)
    parser.add_argument("--starts", type=int, default=0, help="extra fresh processes per build to time the first PNG")
    parser.add_argument("--out", type=Path, help="save stats and raw timings to a new JSON file")
    parser.add_argument("args", nargs=argparse.REMAINDER, help="-- followed by common renderer arguments")
    options = parser.parse_args()
    if (min(options.full, options.view) < 1 or min(options.warmup, options.starts) < 0
            or options.args[:1] != ["--"]):
        parser.error("provide positive sample counts and -- followed by the scene arguments")
    if {"--prepare", "--output", "--audit"}.intersection(options.args):
        parser.error("this benchmark needs the resident renderer protocol")
    if options.out and options.out.exists():
        parser.error("output file already exists")
    env = dict(os.environ)
    env.setdefault("RAYON_NUM_THREADS", "4")
    results = {"threads": env["RAYON_NUM_THREADS"], "builds": options.exe, "stats": [],
               "warmup": options.warmup}

    def launch(exe):
        return subprocess.Popen([exe, *options.args[1:]], stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, text=True, encoding="utf-8", env=env)

    if options.starts:
        # Include JSON parsing and PNG transfer. Leave OS and driver caches warm.
        starts = [[] for _ in options.exe]
        first = [[] for _ in options.exe]
        for i in range(options.starts):
            for j in range(len(starts)):
                k = (i + j) % len(starts)
                start = perf_counter()
                with launch(options.exe[k]) as proc:
                    reply = receive(proc)
                    starts[k].append((perf_counter() - start) * 1000)
                    if not reply["first"]["output"]:
                        raise RuntimeError("expected an encoded first frame")
                    first[k].append(reply["first"]["times"])
        results["starts"] = starts
        results["first"] = first
        summarize("first.png", options.exe, starts)
        summarize("first.render", options.exe, [[t["total"] for t in group] for group in first])

    with ExitStack() as stack:
        processes = []
        for exe in options.exe:
            proc = stack.enter_context(launch(exe))
            processes.append(proc)
            stats = receive(proc)["stats"]
            print(exe, stats["gpu"], stats["blocks"], "blocks,", stats["triangles"],
                  "triangles,", stats["sceneGpuBytes"], "GPU bytes")
            for field in ("gpu", "backend", "width", "height", "blocks", "sections"):
                if results["stats"] and stats[field] != results["stats"][0][field]:
                    raise RuntimeError(f"mismatched {field}")
            results["stats"].append(stats)
        for mode in ("full", "view"):
            results[mode] = measure(processes, mode, getattr(options, mode), options.warmup)
    if options.out:
        with options.out.open("x", encoding="utf-8") as f:
            json.dump(results, f)


if __name__ == "__main__":
    main()
