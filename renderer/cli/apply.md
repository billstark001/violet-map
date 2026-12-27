# 在独立的 Java 存档里应用建筑方案

在 `renderer` 目录用 `cargo build --release --locked --bin violet-apply` 构建。工具只读源存档。请使用静止的源存档，以免复制期间 Minecraft 或同步工具同时改写区块。

## 方案

以下 JSON 将三个方块放到主世界的绝对坐标。每行依次为 X、Y、Z 和方块状态。支持省略 `minecraft:`。重复坐标采用最后一项。使用 `air` 清除方块。

```json
{
  "changes": [
    [92, 80, 383, "minecraft:polished_blackstone"],
    [92, 81, 383, "spruce_log[axis=x]"],
    [92, 82, 383, "lantern[hanging=false]"]
  ]
}
```

导出和渲染预览使用同一个方案解析器，按[内建方块注册表](../data/README.md)检查方块名、属性名、布尔值并补齐默认属性。非布尔属性仅检查语法，需要调用者提供对应版本支持的取值。Y 范围为 −64 至 319。操作直接写入最终方块状态，不模拟玩家放置时的邻居更新。楼梯转角、栅栏连接、半砖、水浸、双格门、支撑等都需要在方案中确定。工具不创建新容器或告示牌的 NBT，也不会替换现有方块实体。

## 验证与导出

在 PowerShell 7 中将 `$save` 和 `$newSave` 分别设为原存档及全新目标目录。目标的上一级必须已存在。两者不能嵌套。

```powershell
$exe = '.\target\release\violet-apply.exe'
$options = @('--save', $save, '--plan', 'edits.json', '--out', $newSave, '--name', '建筑方案')
& $exe @options --dry-run
if ($LASTEXITCODE) { throw '方案验证失败' }
& $exe @options --view 265,134,489,132,23
```

- `--dry-run` 在内存完成解析、区块修改和压缩，不创建目标。可省略 `--out`。
- `--name` 控制游戏内世界名，省略时采用目标目录名。
- `--view X,Y,Z,YAW,PITCH` 为可选参数，角度为度。仅当 `level.dat` 的 `singleplayer_uuid` 与 `players/data/<uuid>.dat` 中的 UUID 一致，且此玩家在主世界处于旁观模式时，才会调整副本的 `Pos` 与 `Rotation`。不修改玩家模式、出生点或背包。返回值 `view` 给出具体结果。
- JSON 结果里的 `changes` 为实际改变的格数，`materials` 统计这些位置的目标方块，包含空气。双格结构与双半砖按方块位置计数，不能直接作为物品清单。另有 `editedColumns`、`relightColumns` 和 `regions`，分别记录修改的区块列、待重算光照的区块列和更新的地形区域文件数。

## 存档兼容范围

- 支持现代 Java 主世界的 `dimensions/minecraft/overworld/region` 和 `region` 路径。仅读写已经生成的完整地形列。编辑及补光邻列支持 MCA 内置的 gzip、zlib 和未压缩记录，拒绝 LZ4、外置区块和超大记录。输出采用 zlib。不会迁移游戏版本。
- 兼容旧式 `Name/Properties`、26.3 的字符串列表以及使用空键包装默认方块或 `id/properties` 的混合调色板。保留区块内未编辑数据的 NBT 类型及区块外的实体和 POI 文件。未修改的区块记录保留原始压缩字节与时间戳。
- 编辑列删除过期 `Heightmaps`，由原版按实际方块状态重建。编辑列及相邻八列删除光照数组与 `isLightOn`，由游戏重算跨区块光照。这些列会移除未经重建的 WorldMirror 捕获回执。区块 `Status` 保持不变。
- 目标为独立副本，不继承 `session.lock`、`level.dat_old`、`backups`、`worldmirror_meta.json`、WorldMirror SQLite 数据库、Distant Horizons 远景缓存和相关 SQLite 辅助文件。其他玩家、物品、数据包等私人数据仍会复制，不建议直接公开分享整个存档。
- 复制前检查源树，不接受链接或重解析点。所有修改先在内存准备，其余文件复制到新建的同级暂存目录，最后写入 `level.dat` 并重命名发布。拒绝覆盖已有目标。
