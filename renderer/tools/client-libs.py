"""Fetch pinned Mojang client + Java libraries for the offline registry generators."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import subprocess

# From https://piston-meta.mojang.com/mc/game/version_manifest_v2.json
VERSIONS = {
    "26.1.2": "b3013c0ca7ee49df3f76426290d178dab9bfd01e",
    "26.4.1": "2e78ccd27d8b41f8450ba452a9d47689ee544578",
}


def fetch(path, url, sha1):
    if path.is_file() and hashlib.sha1(path.read_bytes()).hexdigest() == sha1:
        return
    data = subprocess.check_output([
        "curl", "--fail", "--silent", "--show-error", "--retry", "3", url
    ])
    if hashlib.sha1(data).hexdigest() != sha1:
        raise ValueError(f"Mojang manifest checksum mismatch for {url}")
    path.write_bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", choices=VERSIONS)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    version = args.version
    sha1 = VERSIONS[version]
    libs = args.output / f"libs{version}"
    libs.mkdir(parents=True, exist_ok=True)
    metadata = args.output / f"{version}.json"
    fetch(metadata, f"https://piston-meta.mojang.com/v1/packages/{sha1}/{version}.json", sha1)
    manifest = json.loads(metadata.read_text())
    client = manifest["downloads"]["client"]
    fetch(args.output / f"{version}.jar", client["url"], client["sha1"])

    def library(entry):
        if "natives-" in entry["name"] or entry["name"].count(":") != 2:
            return
        artifact = entry["downloads"]["artifact"]
        fetch(libs / Path(artifact["path"]).name, artifact["url"], artifact["sha1"])

    with ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(library, manifest["libraries"]))


if __name__ == "__main__":
    main()
