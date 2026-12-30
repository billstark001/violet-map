---
name: violet-designer
description: Build, edit and verify Minecraft architecture or terrain with this repository's Violet Designer CLI, Starlark generators and native brushes. Use for snapshot planning, precise camera placement, pixel-to-block queries, layered edits and construction plan export.
---

# Violet Designer

Work from the repository's `renderer/` directory. Run `cargo build --release --locked -p violet-designer` when the executable is missing or predates the source. Use `target/release/violet-designer` (`.exe` on Windows). The renderer workspace has its own toolchain and lockfile.

## Start a design session

- Use a snapshot directory with `scene.json`, `cells.bin` and, for rendering, `atlas.png`. For a Java save, first use [survey](../../../renderer/cli/survey.md) and [snapshot preparation](../../../renderer/designer/README.md). Keep outputs outside the save and snapshot. The cropped district test fixture lacks real render assets.
- Launch `violet-designer --scene SNAPSHOT --serve`. Add `--script FILE.star` to generate a design, `--project FILE.violet` to reopen one, and `--jar CLIENT.jar` when previewing materials absent from the snapshot. Reopening pins the script fingerprint. Use the same script for parameter changes.
- Keep one process open. Read the startup line and then send one JSON request per line, consuming each reply. In Node, [client.mjs](../../../renderer/designer/client.mjs) provides `serve([exe,...args])`, `ask(editor,cmd)` and `close()`. Inspect `ok`, `state`, `result` and errors. Prefer PNG paths to data URLs. The commands below assume a writable output directory.
- Use `list` for layers and `status` for session tools. Block coordinates are absolute integer `[x,y,z]`. East is +X, up +Y, south +Z. For continuous positions, add 0.5 per axis to aim at a cell center. Some district helper functions take X, Z, ground Y.

## Locate the work before editing

For a known layer, replace the sample layer name. For an unknown feature, start with a broad preview and a grid. Inspect the actual PNG at its native size.

```jsonl
{"op":"preview","view":{"focus":{"region":{"type":"layer","name":"hall.roof"},"direction":"northWest"}},"overlay":{"grid":80},"path":"roof.png"}
{"op":"camera","save":"review"}
{"op":"probe","frameId":1,"pixels":[[445,313]],"overlay":{"radius":24,"zoom":8},"path":"detail.png"}
```

Use the returned `result.frameId` and coordinates from your own image. Only the latest valid preview is queryable. A write in an open draft can invalidate it without changing the revision. Probe the **original** 960×720 frame even when looking at a crop or comparison. Integer indices address pixel centers. The optical axis is `[479.5,359.5]`.

- Match a number in the crop to `candidates[].id`. Re-probe that candidate's `pixel` with `save` to bind the actual face. Check `at`, `state`, `normal`, `distance`, `layer` and `stack`. Review `adjacentComposed` and protection before placing anything outside the face, particularly after a cutaway.
- Default `visible` intersects the rendered model. Use `opaque` behind glass, `all` for successive surfaces and `plane` for construction in air. For GPU-free planning, use `{"op":"probe","view":{},"mode":"voxel","pixels":[[479.5,359.5]]}`. This returns the first occupied cell and can select the empty part of a slab.
- In the same `probe`, use `blocks` for integer cells or `points` for exact world positions. Check `occluded` and the sampled `coverage`. A center can be obscured even if part of the block is visible. Reframe if the feature spans only a few pixels.
- `camera` computes a pose without rendering. Use `preview.view` for the same controls plus a new image. `"view":{}` keeps the current pose. Omitting `view` and `frame.camera` returns to the snapshot pose. Use `move.forward` for level travel and `move.dolly` along the sightline. Turn angles are degrees. See [camera](../../../renderer/designer/camera.md) and [spatial API](../../../renderer/designer/spatial.md).

## Make and verify a bounded edit

```jsonl
{"op":"probe","frameId":1,"pixels":[[453,331]],"save":"edge"}
{"op":"inspect","at":{"anchor":"edge"},"slice":{"axis":"z","radius":[3,2]}}
{"op":"preview","view":{"orthoHeight":4,"focus":{"from":{"anchor":"edge"},"direction":{"anchor":"edge","as":"direction"},"coverage":0.25}},"path":"face.png"}
```

An anchor freezes one block and a face basis. `{"anchor":"edge","local":[2,1,0]}` moves two cells to the right and one up when looking straight at the face. The third component moves outward. Use `offset` for world XYZ. Check positions with `inspect` or `brush.count` before applying a pattern. Select an existing named layer for `set` or let a writing brush create a dedicated layer.

- Use [Starlark](../../../renderer/designer/script.md) and [native brushes](../../../renderer/design/brushes.md) for repeated elements. Prefer parameter edits for generated components. Hand edits survive regeneration. Respect reserves, block entities and locks. Use masks, named selections and property preservation for targeted replacements.
- Use `begin` for a reversible draft. After each meaningful edit, inspect `diff` with a modest `limit` and compare the same pose. For a whole draft use `diff.revision` with the starting revision. The default comparison covers the latest composited change.
- Example review commands after an edit:

```jsonl
{"op":"diff","limit":10}
{"op":"preview","view":{"from":"review"},"compare":true,"overlay":{"diff":true},"path":"review.png"}
{"op":"preview","view":{"focus":{"region":{"type":"changes"},"direction":"southWest","coverage":0.5}},"path":"changes.png"}
```

Examine close-ups and a wider view. Check stair orientation, trim continuity, seams, clearance and unwanted overwrites. Use [validation](../../../renderer/cli/inspect.md) for support, route and corridor checks. Read the actual counts and reachability. A successful command can report a failed inspection.

Commit a verified draft or roll it back. A failed command leaves the previous valid draft intact. `save` writes a new project and `export` writes a new plan. Neither happens automatically on exit. Use [apply](../../../renderer/cli/apply.md) only when the task calls for a new save copy, then verify the readback. Report what was actually rendered and checked, including remaining uncertainty at occluded or tiny features.
