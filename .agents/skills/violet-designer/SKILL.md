---
name: violet-designer
description: Build, edit and verify Minecraft architecture or terrain with this repository's Violet Designer CLI, Starlark generators and native brushes. Use for snapshot planning, precise camera placement, pixel-to-block queries, layered edits and construction plan export.
---

# Violet Designer

Use a compatible Violet Designer executable. A GitHub Release binary, an installed copy or a local build can all work. Check that the chosen version supports the project format and commands you need. Adapt the example commands and paths to your setup.

## Start a design session

- Reuse a snapshot when the source revision, dimension, region and rendering assets match. It needs `scene.json`, `cells.bin` and, for rendering, `atlas.png`. If preparing one from a Java save, use [survey](../../../renderer/cli/survey.md) and [snapshot preparation](../../../renderer/designer/README.md) to capture the area needed for the edit and its checks. The cropped district test fixture lacks real render assets.
- Keep outputs outside the save, snapshot and build directories. Resolve the example PNG paths inside a scratch directory dedicated to this session. Reuse the same preview filenames across revisions unless you need a comparison. Keep final views and editable work separately.
- Launch `violet-designer --scene SNAPSHOT --serve`. Add `--script FILE.star` to generate a design, `--project FILE.violet` to reopen one, and `--jar CLIENT.jar` when previewing materials absent from the snapshot. Reopening pins the script fingerprint. Use the same script for parameter changes.
- Keep one process open. Read the startup line and then send one JSON request per line, consuming each reply. In Node, [client.mjs](../../../renderer/designer/client.mjs) provides `serve([exe,...args])`, `ask(editor,cmd)` and `close()`. Inspect `ok`, `state`, `result` and errors. Prefer PNG paths to data URLs.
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

## Establish dimensions and materials

- Pick fixed references first, such as the track pair, bridge deck, door sill or retained wall. Measure both ends and each change of section. For inclusive block indices the center is `(min + max + 1) / 2`. A span of even width straddles an integer plane. Keep the two middle cells for a centered double ridge, stair or doorway. Derive wall faces, bearings, eaves and roof pitches from this same plane.
- Use `inspect.measure` on the composed selection. Filter out unrelated ornament. Compare matching sections with `by` and `relativeTo`. Check `selected`, `intervals`, `gaps`, `offset` and `truncated`. A null reference means there is no matching sample. A good overall center can hide a local shift. Compare left and right overhangs at the gables, junctions and inner corners as well.

```jsonl
{"op":"inspect","measure":{"axis":"x","from":[55,55,319],"to":[72,55,337],"mask":{"blocks":["rail","*_rail"]},"by":"z","relativeTo":64}}
{"op":"inspect","measure":{"axis":"x","region":{"type":"layer","name":"hall.roof"},"by":"z","relativeTo":{"region":{"type":"layer","name":"hall.walls"}}}}
```

- Sample a finished neighboring bay for materials, spacing, fixtures and stair orientation. Put logs at posts, trusses and bearing beams, orient their axes along the span, and carry loads to a footing. Use planks for wall panels, floors and soffits. Use slabs or stairs for trim. Check exposed end grain and avoid cutting a column to add a window.
- Keep repeated supports consistent from footing to shaft. Choose one finish for each structural role and reserve accents for joints, brackets or trim. In Chengnan's underground station, use polished deepslate for the piers and blackstone for decorative details. After a material change, compare the count of the entire material family with the requested finish inside the affected area.
- Survey **feet heights** at both verges, thresholds, turns and road junctions. Keep landings flat and ease height changes with half steps or correctly facing stairs across the full walking width. Blend shoulders into terrain and support the pavement underneath. Check doors, drainage, leaves and lighting after grading.
- Slice through retaining walls, bridge ends and tunnel mouths. Mark intentional voids, utilities, water, vents and access routes. Finish the back of each wall against rock, the floor underside and the ceiling junction. Extend shallow fills until they meet sound terrain. Bridge deep caves on piers. Protect tracks, power, switches and headroom throughout.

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

## Acceptance checks

Adapt these examples to surveyed coordinates and saved poses. Use [validation](../../../renderer/cli/inspect.md) on the final composition.

```jsonl
{"op":"validate","query":{"op":"batch","queries":{"fixtures":{"op":"check","connected":true,"strict":true},"beam":{"op":"structure","from":[52,60,313],"to":[75,60,313],"bearingDepth":6},"backing":{"op":"structure","from":[51,54,311],"to":[51,60,349]},"aisle":{"op":"walk","points":[[53,55,311],[53,55,349]],"width":2,"maxStep":0.5,"allowJump":false,"minClearance":3,"path":true}}}}
{"op":"preview","compare":true,"views":[{"view":{"from":"review"},"path":"front.png"},{"view":{"from":"review","orbit":{"yaw":90}},"path":"side.png"}]}
```

1. Re-measure axes and sections after composing all layers. Run `structure` on solid strips behind walls, along foundations and under rails. Use `bearingDepth` on a straight horizontal beam with posts at both ends. For an enclosed room, include its shell in the box and use `sealedFrom` with an interior cell. It checks six-connected openings to the boundary. It cannot see an isolated cavity behind an intact wall.
2. Test continuous routes in both directions with intermediate waypoints. Check `walk.reachable`, actual feet positions and the returned path for detours. Use `corridor` for an exact strip, including junctions and flat ends. Check each lane of a wide stair. Review `failures`, `errors`, `warnings` and omitted issues even when the command succeeds.
3. Compare fixed views at pedestrian height from each approach, across the centerline, from above and below, and behind the facade with a cutaway. Use `preview.views` for up to 16 separate PNGs. Each starts from the initial camera. Probe the last frame or render a chosen view again. Recheck stair direction, eaves, shadowed seams, attachments and protected features. Repeat after corrections.

## Save and finish

Commit a verified draft or roll it back. A failed edit leaves the previous valid draft intact. `save` writes a new project and `export` writes a new plan. Neither happens automatically on exit. Export and retain a rollback bundle for the accepted design and inspect its reverse-state report.

Keep the exact snapshot, script and imported modules, matching resource packs and any custom inputs needed to reopen and regenerate the project. A `.violet` file records fingerprints but does not embed those dependencies. When archiving, preserve their relative paths and verify the project opens with the archived inputs before retiring any working copies.

Use [apply](../../../renderer/cli/apply.md) for a staged output. For an authorized incremental save update, work from current backups of the affected region files and required metadata. Keep the world closed, check the session lock and recheck live hashes before replacement. Reject stale inputs. Verify the staged result, replace only the authorized files, then read back changes and untouched chunks independently. Keep original backups. Report the exact scope, images, checks and any limits of static verification.

Close the session when finished. Rolling back a draft leaves exported files on disk. Remove only disposable previews, test exports and other scratch files created by this session once no one needs them. Preserve anything used by other tasks or needed for review, recovery or future edits.
