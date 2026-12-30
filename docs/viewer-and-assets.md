# Viewer, assets, and local worlds

[Back to README](../README.md)

## Assets and local worlds

Use Minecraft assets you are entitled to use. For a local Java release client, import into a **new** directory under an existing private parent. This reads the client version, vanilla assets, biome colors and dimension lighting without launching the game.

```sh
pnpm violet-map assets import-client /games/minecraft-26.4.1-client.jar --dir /private/client-26.4.1
```

Copy the three printed configuration sections into the [publisher configuration](../examples/resources/publisher.yaml) or your local server configuration. For this client they are equivalent to the following YAML.

```yaml
minecraft:
  version: '26.4.1'
data:
  dir: /private/client-26.4.1
assets:
  dirs: [/private/client-26.4.1/assets]
```

Keep the JAR and imported directory on the publishing machine. The public reader uses published objects. After upgrading the client, import into a fresh directory, update the configuration and run [world publication](world-storage.md#publish-all-generated-terrain) again. The importer reads the release ID from the JAR. Block metadata support is version-specific.

The current importer requires Java clients with visual environment attributes. Both 26.1.2 and 26.4.1 have been checked. A custom dimension needs its own entry in `dimensions.json`, including visual attributes and tracks. The web map samples the camera biome in three dimensions, blends nearby colors and uses separate underwater fog. Daylight updates only the lightmap and sky uniforms.

When upgrading from an RGB atlas, rebuild the workspace including WASM, re-import the client and republish the assets and any enabled Top Map layers. The new reader requires `atlas-manifest-v2` with RGBA sprite averages. The mesh cache uses a new key for data that includes camera biomes and water levels. Existing saves and terrain-only settings can stay in place.

For assets alone, the CLI can also download a release.

```bash
pnpm violet-map assets extract --version 1.21.4 --dir data/assets
```

The server default expects worlds under `data/worlds/<world-name>/`. Set `WORLDS_DIR` to use another directory. Region files can also be uploaded through Admin.

```text
<world>/
├── level.dat
├── region/r.<x>.<z>.mca
├── DIM-1/region/…
├── DIM1/region/…
└── dimensions/<namespace>/<path>/region/…
```

Additional packs are supplied with `ASSETS_DIRS=base,override`; later paths take precedence.

Block metadata from [the client registry](../renderer/data/README.md) and `block-overrides.json` distinguishes `occludes` (a solid model can block light and section visibility) from `cullSameBlock` (touching faces of the same block id may be removed despite texture alpha). Glass, connected glass panes and ice enable the latter; leaves keep their internal faces. Different stained-glass colors retain their shared border. Partial models must cover the actual shared boundary before they can remove another face. Replacing textures alone does not turn a porous block into a solid occluder.

## Viewer and asset tooling

The viewer saves its selected world, camera, scheduler, diagnostics and settings in local storage. In **Settings**, you can disable or clear the [IndexedDB caches for downloaded resources and generated meshes](loading-performance.md#returning-to-a-map) independently. Both are enabled by default. Disabling either preserves its saved entries.

The **Time of day** slider shows the day fraction and the nearest minute on a 24-hour clock. The cycle starts at noon. Both `0.00` and `1.00` show `12:00`, and `0.50` shows `00:00`.

### View distance and fog

For a longer view in **Perspective**, open **View**, turn on **Extend terrain with Top Map tiles**, raise **Horizon** and choose **Distant** under **Air fog**. The switch controls terrain loading. The fog mode controls how far you can see through the air. Both overhead cameras use the viewport and pause these flight controls.

All three radii start at the camera. One chunk spans 16 blocks.

| Control | Requested range in chunks | What the viewer loads |
| --- | --- | --- |
| **Full models** | 2–32 | Full block models for available chunks in all directions, including behind the camera. |
| **Online radius** | From the full-model radius to 160 | The [scheduler](loading-performance.md) selects chunks beyond full detail within this radius. The scheduling profile can reduce it down to the full-model radius. |
| **Horizon** | 2–256 | [Top Map surface tiles](world-storage.md#maintain-top-map-tiles) can extend the view beyond the effective online radius. Tiles can still fill gaps inside it when extension is off. |

A new desktop profile requests 8 chunks of full models and 20 online. In the Overworld with available tiles, it also enables a 96-chunk horizon and **Distant** fog. Other dimensions and worlds without tiles start with **Vanilla** fog and extension off. A new mobile profile starts at 4 full and 12 online, with **Vanilla** fog and extension off. Its initial horizon is 48 chunks if you enable it.

The browser's reported device memory sets a separate limit on the horizon. A lower limit leaves your requested value intact. If tiles are unavailable or the horizon falls inside the online radius, the planned extent ends at the effective online radius.

| Reported memory          | Resident tile limit | Maximum horizon in chunks |
| ------------------------ | ------------------- | ------------------------- |
| Up to 4 GiB              | 48                  | 80                        |
| Over 4 through 8 GiB     | 72                  | 96                        |
| Over 8 GiB or unreported | 96                  | 128                       |

#### Reading the sight limit

**Level sight limit** shows the shortest of the planned terrain extent and the distances where each enabled fog layer becomes opaque at camera height. For example, Nether fog that becomes opaque at 96 blocks limits sight to 6 chunks even with 20 chunks online. Open **Coverage and fog details** to see the effective radii and fog curve. **Visible tiles ready** counts loaded tiles against available tiles in view. The viewer lists regions without tiles and tiles over the device budget separately. Missing terrain and pending downloads can leave gaps inside the sight limit. The scheduler can skip optional chunks and tiles hidden by fog while preserving the full-model radius.

- **Vanilla** uses [local environment fog](world-storage.md#biome-coverage-and-camera-fog). Edge fog covers the final 10% of the planned extent, with a width of 4–64 blocks.
- **Distant** keeps the local fog color. Environment fog fades in from 35% to 150% of the planned extent and edge fog from 85% to 100%.
- **Custom** lets you switch each layer off or set **Start** and **Opaque** in blocks, at least one block apart. Environment fog uses straight-line distance. Edge fog uses the larger of horizontal distance and absolute height difference. The denser layer wins. With both layers off, terrain can end abruptly at the planned extent.

Underwater, the viewer temporarily uses water fog and the automatic edge fade. Your air settings return when you surface.

#### Saving and sharing settings

Choose **Device defaults** to change the desktop or mobile profile. **World & dimension** saves only the controls you edit for the selected world and dimension. A dot marks each override. A fog layer's switch and endpoints stay together. **Use defaults** clears overrides for this dimension in this world. **Reset defaults** restores the device profile while preserving individual overrides.

URL parameters take precedence over saved overrides and device defaults. Edits to controls marked **Session only** stay in the current world and dimension for this visit. For example, append one of these queries to the viewer URL.

```text
?world=village&dimension=minecraft:overworld&fullRadius=8&onlineRadius=20&distantTerrain=true&horizonRadius=96&fogMode=distant
?world=village&dimension=minecraft:the_nether&fogMode=custom&airFogEnabled=false&edgeFogEnabled=true&edgeFogNear=240&edgeFogFar=320
```

`fogMode` accepts `vanilla`, `distant` or `custom`. Use `airFogNear` and `airFogFar` for environment fog. Boolean parameters accept `true` and `false` or `1` and `0`.

Existing profiles and links keep their old distance settings, **Vanilla** fog and extension off. The viewer converts `viewDistance` to `fullRadius` and adds `lodDistance` to get `onlineRadius`. For example, `?viewDistance=4&lodDistance=8` gives radii of 4 and 12 chunks. New parameter names take precedence when a link includes both.

### Touch navigation

Use the selector at the top of the map to change cameras. Close the settings or diagnostics drawer to reveal the flight buttons.

| Camera | One finger | Two fingers | Buttons |
| --- | --- | --- | --- |
| Perspective | Drag to look around | Drag to pan. Spread to move forward along the sight line, pinch to move back. | Hold a direction on the left and use the right pair to climb or descend. You can steer while holding a button. |
| Top perspective and top orthographic | Drag the map | Pan and zoom around the midpoint of your fingers | The flight buttons hide in both top views. |

The mobile layout starts with both drawers closed. Tap the menu for settings or the XYZ readout for diagnostics. Touches on the canvas control the camera without requesting mouse lock. Changing the scene resolution keeps the controls and gesture distances at their original CSS size.

On devices with a coarse primary pointer and no hover, the viewer uses the [mobile distance defaults](#view-distance-and-fog), the low scheduling profile, a scene pixel ratio capped at 1, 30 FPS during activity and 15 FPS at rest. Use **Settings** to adjust the cap or choose **Restore mobile graphics defaults**. The reset preserves world and dimension overrides. Try 0.75× if motion is slow, or 60 FPS if the phone sustains it. A mouse-first desktop starts at native frame rate with an automatic pixel ratio cap of 1.5 (1 on devices reporting up to 4 GiB).

The two input profiles save graphics preferences separately. A link can override a preference for one visit, for example `?renderScale=0.75&frameRate=30&idleThrottle=true`. Available scene pixel ratio caps are `auto`, `0.75`, `1`, `1.25` and `1.5`. Frame rate accepts `native`, `30` and `60`.

### Keyboard and mouse

The web UI uses native Preact controls and CSS Modules. Shared loading, capabilities, settings and diagnostics are coordinated through signals. The canvas is mounted in a separate `#viewport` outside the UI's `#root`; changing panels, languages or settings does not recreate the renderer. URL settings override saved values for the current session without overwriting those saved values. Clip ranges are saved separately for each dimension. Failed world-list requests show a retry action, and keyboard shortcuts remain available in form controls while camera movement consumes its own browser shortcuts.

Click the map to give navigation keyboard focus. WASD or the arrow keys move the camera. Space/Shift moves up/down in flight. Holding R applies the selected fast-movement multiplier in every camera mode. For keyboards that miss one key in a chord, enable **Always move fast without holding R** in the View tab and use two direction keys. Ctrl acceleration remains available where delivered. Prefer R to avoid the browser's close-tab shortcut. Text editing and native panel navigation retain their shortcuts.

The viewer cancels delivered camera shortcuts in the capture phase. While Ctrl or Command is down in the viewport it also requests the browser's [leave confirmation](https://developer.mozilla.org/en-US/docs/Web/API/Window/beforeunload_event) in case the browser consumes W first. This can affect other attempts to leave while the modifier is held. Browser support and prior interaction determine whether a dialog appears. Releasing the modifier, moving focus into the panel, losing focus or disposing the viewer removes the guard.

In perspective mode, clicking the canvas requests [raw pointer movement](https://developer.mozilla.org/en-US/docs/Web/API/Element/requestPointerLock) and retries with standard pointer lock if raw input is unsupported. Near vertical, the camera slows horizontal rotation. A fast vertical sweep following a horizontal turn can lose its first two large samples. Pitch changes are bounded per frame to prevent a short burst from flipping the view. To troubleshoot, download a snapshot in Settings and check `flightInput` for the requested mode, input source, sample count, peak vertical delta, discarded samples and limited frames. A raw request alone does not establish driver support.

The View panel offers an optional **Fullscreen with keyboard lock** action when the browser supports it. It requests fullscreen and permission only after a click, captures the navigation key set and releases it on fullscreen exit or UI disposal. Escape is never captured. Permission failures are shown explicitly. Browsers and operating systems can reserve combinations such as Ctrl+W/Command+W without delivering them to ordinary webpages; keyboard lock is also subject to platform restrictions. R acceleration avoids relying on those modifiers. See the [Keyboard Lock specification](https://wicg.github.io/keyboard-lock/).

```bash
pnpm violet-map --help
```

| Command | Description |
| --- | --- |
| `assets list` | List available Minecraft releases. |
| `assets import-client <jar> --dir <new-dir>` | Import local vanilla assets and map data and print matching configuration. |
| `assets extract --version <id> --dir <dir>` | Download a Mojang client jar and extract blockstates/models/textures. |
| `assets extract-all --min-version <id> --dir <dir>` | Extract every selected release. |
| `assets generate-biomes --version <id> --output <file>` | Generate biome color data. |
| `assets generate-dimensions --version <id> --output <file>` | Generate standard dimension data. |
| `profile-mca <file.mca>` | Profile region parsing and meshing. |
| `bake-topmap <world>` | Bake top-map tiles and manifest under `.violet-map/top-map`. |
| `world publish … [--top-map]` | [Publish filtered terrain](world-storage.md) and optionally maintain surface tiles alongside it. |
| `world sync …` | Sync a local archive to local/S3/server storage with identity protection and shared remote authorization. |
| `users list/create/update/delete` | Manage users via API (default) or explicit database mode. |
| `auth login/whoami/logout` | Save, inspect, or revoke a server login. |
| `profile set/list/use/delete` | Manage named connections. |
| `config paths/show/set` | Inspect locations/settings or choose a credential backend. |
| `credentials set/list/delete/issue/revoke` | Manage local secret references and server-issued credentials. |

`bake-topmap` supports `--approach top|bottom` and `--light-mode stored-first|rebake`.

Add `--wall-colors` to each standalone bake to sample exposed walls and write [Top Map v7](resources.md#top-map-tiles). Without this flag, the command writes v6 for the selected dimension. The viewer accepts both versions. To compare v7 with surface-only coloring at the same camera position, add `wallColor=a` to the viewer URL query. The independent `wallLight=cardinal` diagnostic varies brightness by wall orientation.

### Resource-driven special renderers

Animated block and fluid textures use their resource-pack `.png.mcmeta` animation definitions. Resource packs can register special parts in `assets/<namespace>/violet_map/renderers.json`.

- `blocks` maps a block ID to static parts selected by its palette properties. The renderer bakes these into the block mesh without reading block entities. Normal block model geometry takes precedence, including beds and signs in newer packs. A part with `overlay: true` adds geometry to an existing model, such as the bell inside its support. See the [generated layer format and extraction steps](../renderer/data/README.md).
- `blockEntities` and `entities` register extra instances for maps that supply the corresponding records. Each entry references an ordinary Java model JSON under `models/`. Terrain-only exports omit those records.

```json
{
  "blocks": {
    "example:box": [
      {
        "model": "minecraft:violet_map/block_entity/chest",
        "texture": "example:entity/box",
        "when": "type=single",
        "rotation": "facing"
      }
    ]
  },
  "blockEntities": {
    "minecraft:example": {
      "model": "minecraft:violet_map/block_entity/example",
      "layer": "cutout",
      "rotationY": { "property": "facing", "values": { "north": 180, "south": 0 } }
    }
  },
  "entities": {
    "minecraft:example_mob": {
      "model": "minecraft:violet_map/entity/example_mob",
      "scale": [1, 1, 1],
      "useEntityYaw": true
    }
  }
}
```

The preset-dependent near radius limits extra entity instances. Static parts are terrain. The map shows closed containers, plain banners and pots, default player heads and blank signs. It omits block-entity text, custom skins, inventory contents, moving-piston payloads and other saved details. Full-detail conduits use nearby water and frame blocks to select a shell or cage with an open or closed eye. The eye has a fixed orientation and end portals use a static star texture.

## Limits

- Rendering targets modern (1.18+) `sections` / `block_states` chunk layouts.
- When a section stores a biome sample for every block, terrain export keeps the central sample of each 4×4×4 cell. Small biome boundaries can look different on the map.
- Biome tinting is sampled per block; radius blending is not implemented.
- Fluid surfaces approximate vanilla flow.

## Independent static hosting

Build web/admin separately and serve their `dist` directories. Each loads runtime-config.json containing only `apiBaseUrl`. Only a missing runtime file uses the explicit build API base; capabilities protocol 2 is required. Resource failures do not switch URLs. Credentials are scoped to the normalized API URL.

Build with `VITE_BASE_PATH=/map/` or `/console/` for static subpaths. Runtime config, workers and brand resources use the static base; API prefix is independent. Atlas, individual textures and colormaps support CORS Canvas reads and WebGPU uploads. Set the API CORS origins to the browser-visible frontend origins. See [deployment](deployment.md).

## Updating biome and dimension data

Biome edits through `PUT /api/data/biomes` must be an object keyed by biome ID (or `default`). Each definition needs finite numeric `temperature` and `downfall` values and an `effects.water_color`. Sky, fog, water fog, grass and foliage colors are optional overrides. All colors are RGB integers from `0` to `0xffffff`. Light factors, fog distances and `waterFogMultiplier` must be finite. The `grass_color_modifier` field accepts `none`, `dark_forest`, or `swamp`. Extra fields are retained, and climate values outside 0–1 remain accepted because colormap sampling clamps them. Invalid JSON or schema returns 400, and bodies above the configured upload limit return 413. Successful edits publish a complete JSON file atomically. Failed publication leaves the previous file usable.

When upgrading, re-import the client and republish resources. The server and viewer validate the complete `dimensions.json`, including custom dimensions. Each entry needs `hasSkyLight`, `cardinalLight` (`default` or `nether`), `sky`, `defaultBiome`, all [visual attributes](../packages/core/src/domain.ts) and a `tracks` array. Use an empty array for static lighting. Each track has a positive integer period and strictly increasing integer keyframe ticks from zero up to, but excluding, the period. Atlas schema 2 requires RGBA averages and alpha flags for every sprite. The viewer rebuilds cached meshes on first use after the move to cache key v22.
