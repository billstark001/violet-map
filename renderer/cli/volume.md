# 从体素创建 Java 世界

`violet-volume` 面向已完成体素化的地形和建筑。输入由 `world.json` 和 `blocks.bin` 组成，无需模板存档、客户端 JAR 或 Java 运行时。输出使用 Java 版 26.4.1 的存档布局和 DataVersion 5141。已有地图上的增量修改可用 [violet-apply](apply.md)。

## 试运行

在 `renderer` 目录使用 PowerShell 7。示例在临时目录中搭建六格地板和一块木牌，跨越 X=0 和 Z=−512 两条区域边界。

```powershell
cargo build --release --locked -p violet-renderer --bin violet-volume
$exe = '.\target\release\violet-volume.exe'
$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))
$volume = New-Item -ItemType Directory -Path (Join-Path $work 'volume')
$save = Join-Path $work 'new world'
@'
{
  "origin": [-1, 16, -513],
  "size": [3, 3, 2],
  "format": "u8",
  "palette": ["air", "smooth_stone", "oak_sign[rotation=8]"],
  "spawn": [-1, 17, -513],
  "signs": [{"pos": [1, 1, 0], "text": ["北口", "North"]}],
  "padding": 0,
  "name": "北口"
}
'@ | Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $volume 'world.json')
[IO.File]::WriteAllBytes((Join-Path $volume 'blocks.bin'), [byte[]](
    1,1,1, 1,1,1,
    0,2,0, 0,0,0,
    0,0,0, 0,0,0
))
& $exe --volume $volume --dry-run
& $exe --volume $volume --audit --exclude-fluids
& $exe --volume $volume --out $save
& $exe --volume $volume --verify $save
```

用 `--dry-run` 检查输入。上例应报告 4 个区块、4 个区域文件和 1 块木牌。导出时将比较 393,216 个格子，其中 487 个非空，包含自动填充的地基。

## 坐标与二进制文件

- `origin` 是体素最小角的世界坐标，`size` 是格数，两者顺序均为 X、Y、Z。原点可为负数，无需对齐区块。每个水平轴最多 60,000 格，原点范围是 −29,900,000 至 29,899,999。体素必须全部落在 Y=−64 到 319 之间。
- `blocks.bin` 是从低到高按 Y 层排列的连续索引。每层按 Z 分行，每行 X 递增。局部坐标的索引为 `x + sizeX * (z + sizeZ * y)`。NumPy 可用 `blocks.shape == (sizeY, sizeZ, sizeX)` 和 `blocks.astype("<u2").tofile(path)`。默认 `format` 为 `"u16le"`，即小端无符号 16 位。最多 256 个条目时也可以用 `"u8"`。
- `palette` 从索引 0 开始，第一项必须是 `air` 或 `minecraft:air`。支持形如 `oak_log[axis=x]` 的原版方块状态。解析器依据 [blocks.tsv](../data/blocks.tsv) 检查注册名、属性名及布尔值并填入默认值。其他枚举和数值只检查格式，无法保证每种取值都能通过游戏的注册表校验。
- `spawn` 是玩家脚部的**绝对世界坐标**，下方的方块须排除空气、水和熔岩，脚部和头部须有两格空气。脚部允许高出输入顶层一格，最高为 Y=318。选址还需考虑碰撞形状、落沙和其他动态行为。
- `signs[].pos` 是木牌在数组中的**局部坐标**。上例的木牌位于世界坐标 `[0,17,-513]`。若向西扩展 32 格并保持建筑位置，原点 X 减 32，木牌的局部 X 加 32，出生点保持不变。每处必须已有对应的普通立式或墙面木牌，以及下方或背面的支撑。正面 `text` 接受一至四行纯文本，每行少于 256 个 UTF-8 字节。输出补齐空行、背面留空并封蜡。当前只为列出的普通木牌生成方块实体。

## 世界设置

下表均为 `world.json` 的可选字段。水平范围外采用只生成空气的超平坦主世界，边界处可能直接落入虚空。下界和末地保留原版噪声生成器。

| 字段 | 默认值 | 作用 |
| --- | --- | --- |
| `name` | `Violet` | 存档显示名，也可通过 `--name` 覆盖 |
| `yaw`、`pitch` | 180、0 | 出生视角，单位为度，俯仰限定在 −90 到 90 之间 |
| `foundation` | `stone` | 输入最低层以下的填充方块，Y=−64 单独铺基岩。指定 `void` 可同时关闭两者。输入已含 Y=−64 时保留输入 |
| `padding` | 2 | 四周预写的空区块圈数，允许 0 到 64 |
| `biome` | `plains` | 全图统一使用 [biomes.json](../data/biomes.json) 中的群系，可省略 `minecraft:` |
| `gameMode` | `creative` | 还可选 `survival`、`adventure`、`spectator` |
| `difficulty` | `peaceful` | 还可选 `easy`、`normal`、`hard` |
| `seed`、`time` | 0、5000 | 有符号 64 位种子与非负初始刻数 |
| `rules.allowCommands` | true | 允许命令 |
| `rules.advanceTime`、`rules.advanceWeather`、`rules.spawnMobs` | false | 分别控制时间、天气和生物生成 |
| `rules.randomTickSpeed` | 0 | 随机刻速率，必须非负 |

重生半径和玩家附近火焰传播半径均为 0。所有区块都标记为完整，保留 24 个区段。光照和高度图交给原版加载时计算。

## 悬空检查

`--audit` 可在配置出生点和木牌之前单独运行，只依赖 `origin`、`size`、`palette`、`format` 和索引文件。检查只覆盖输入数组，忽略自动填充的地基。与输入底层面相连的方块都算作有支撑。沿 X 轴合并连续区间，再与相邻行和上下层重叠的区间求并集，只计算六个面的邻接。空气、洞穴空气和虚空空气不参与连接。传入 `--exclude-fluids` 可额外忽略水和熔岩，含水方块本身仍参与连接。

输出为 JSON。`floating` 是悬空方块数，`components` 是连通分量数，`groups` 按方块数降序列出各分量。每项包含局部和世界坐标的闭区间包围盒、接触边界标记和方块统计。`nearestGroundedBelow` 给出到正下方已接地结构的最小间隔及两端坐标，没有候选时返回 `null`。该检查不删除或修补方块，也不模拟碰撞、重力或支撑规则。截取局部区域时应特别核对跨边界的桥梁和枝叶。

## 发布和回读

`--out` 只接受输入目录外尚不存在的路径，父目录必须已存在。工具先写到同级临时目录，检查生成的世界设置、区域扇区、区块状态、木牌坐标和文字，再通过渲染器分批读取所有方块和群系。回读包括边缘空区块和地基，沿用渲染器将三种空气视为同一状态的规则。验证通过后才将临时目录改为指定名称。

`--verify` 对指定输出重复上述检查，只读。若导出时使用了 `--name`，验证时也要传入相同名字。建议在第一次进游戏前运行，游戏保存会改变世界元数据和区块内容。导出时原始索引数组常驻内存，逐个区域文件写入，回读每批最多 48 MiB 的方块缓冲。悬空检查另行分配连续区间和分量统计所需的内存。
