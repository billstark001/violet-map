# 常驻预览中的方块画笔

在 `renderer/` 下运行下面的命令。示例场景内置了砖、玻璃和空气，无需游戏资源。

```sh
cargo run --release -p violet-renderer -- --synthetic
```

保持标准输入打开。第一行输出是初始场景及首帧，此后每行输入一个 JSON 对象，每条命令返回一行 JSON。使用 `--output` 时进程会在首帧后退出。

## 画窗框，挖开窗口，再检查效果

下面的坐标适用于示例楼。第一笔在外墙前加一层砖，第二笔从中挖出圆形开口。两笔只产生一帧预览，一次撤销可恢复整面墙。

```jsonl
{"mode":"palette"}
{"mode":"batch","edits":[{"mode":"fill","from":[26,11,61],"to":[36,21,61],"state":"test:brick"},{"mode":"sphere","center":[31,16,61],"radius":2,"state":"minecraft:air"}]}
{"mode":"undo"}
{"mode":"redo"}
{"mode":"view","camera":{"eye":[31,16,78],"target":[31,16,60],"fov":45}}
```

也可以单独发出任一笔画。下例在前一面墙的圆形开口中放一块玻璃，再用下标为 2 的玻璃沿窗台铺一排。

```jsonl
{"mode":"sphere","center":[31,16,61],"radius":0,"state":{"name":"test:glass","properties":{}}}
{"mode":"fill","from":[26,13,62],"to":[36,13,62],"state":2,"encode":false}
```

## 选材和坐标

- `palette` 返回当前场景的 `id`、`origin`、`size` 与 `states`。可传入完整名称筛选，例如 `{"mode":"palette","name":"minecraft:oak_stairs"}`。查询不渲染。
- `state` 接受当前场景的整数下标、完整方块名，或带字符串属性的对象。示例为 `{"name":"minecraft:oak_stairs","properties":{"facing":"east","half":"bottom"}}`。只在现有调色板中查找，名称与指定属性必须唯一匹配。若有多个匹配，补充属性或直接使用查询结果中的 `index`。切换场景后请重新查询。
- 坐标按 `[x,y,z]` 排列，均为世界绝对整数坐标。`fill` 包含两个端点，允许逆序。`sphere` 使用方块中心的欧氏距离，半径为非负整数，半径 0 只改一个格子。
- `batch.edits` 按顺序执行 `fill` 和 `sphere`，同一格以后写入的状态为准。渲染参数放在外层。笔画的包围盒须完全位于选区内，所有包围盒合计最多 1,048,576 格。任一坐标、状态或相机参数无效时，整批拒绝。

## 结果与限制

- 编辑返回的 `edit.changed` 是最终状态发生变化的方块数，`dirty` 是需要重新构建的区段数。`edit.undo` 和 `edit.redo` 为当前可用步数。`output` 是 PNG 数据 URL。传入 `"encode":false` 时仍会绘制并回读，返回 `"output":null`。每条命令均可单独设置相机与光照预览参数。
- 每个常驻场景独立记录历史。一次 `set`、单笔、整批或实际改变方块的预设 `patch`、`brush`、`column`、`full` 算一步。撤销后产生新变化会清空重做栈。无变化、只读查询和切换场景不会清空重做栈。
- 每次编辑最多涉及 1,048,576 个不同位置。每个场景最多保留 128 步及累计 1,048,576 个变化的格子，超限从最早的记录开始淘汰。没有可用步骤时返回 `error`。
- 使用真实存档时以 `--save DIR --jar CLIENT.jar --region REGION.json` 替换 `--synthetic`。默认保留存储的光照。需要随编辑重算光照时可在载入存档或快照时加 `--relight`。这里只更改方块状态，不模拟流体、红石、邻接联动或实体更新。GPU 绘制发生在修改之后，若绘制失败请先查询或重新预览当前状态。
- 所有编辑只存在于内存。卸载曾编辑过的非活动场景需要显式传入 `"discard":true`。卸载或退出后会丢失编辑及历史，命令不会写回存档。
