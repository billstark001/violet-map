# 用 Starlark 编写设计

`violet-designer` 在进程内运行 Starlark。脚本入口为 `def build():`。每次生成都在只读场景快照上构建一组暂存图层。未捕获异常、`fail(...)`、保护区冲突或超出预算都会使这次生成失败。发布、撤销和保存由调用方负责，脚本无法读写存档。

## 一面带门洞的墙

在快照内选择一块空地，将下例的坐标替换为目标位置。所有坐标按世界坐标 `(x, y, z)` 排列，盒子包含两个端点。偏移量为负时同样适用。

```starlark
load("@violet/ops.star", "solid", "pick", "gradient", "repeat")

def build():
    width = param("width", 7)
    if width < 5 or width > 12:
        fail("width must be in 5..12")

    layer("facade", "court/east")
    door = solid((2, 65, 0), (3, 67, 0))
    wall = solid((0, 65, 0), (width - 1, 69, 0), door)
    source = pick("facade", wall, {"blocks": AIR})
    gradient(source, ["stone_bricks", "bricks"], (0, 65, 0), (0, 69, 0))

    layer("arcade", "court/east")
    repeat("panels", source, (0, 65, 0), (width, 65, 0), 3, (width, 0, 0),
           mask={"blocks": AIR})
```

在 `renderer` 目录运行，两个输出路径都需要尚不存在。

```powershell
cargo run --release -p violet-designer -- --scene <快照目录> --script wall.star --params '{"width":8}' --out wall.json --save-project court.json
```

## 组织模块和参数

- `load("lib/wall.star", "wall")` 从当前文件所在目录导入公开符号。模块路径只支持相对路径和正斜杠，禁止 `..`、绝对路径、目录外的符号链接和循环依赖。内置 `@violet/ops.star` 不需要在磁盘部署。
- 模块初始化时只能做纯计算。宿主函数只在 `build()` 及其调用链中可用。编译后冻结所有模块，后续生成复用这些函数并创建独立运行堆。
- `param(key, default=None)` 从 JSON 参数对象中按键读取输入。校验失败可调用 `fail(...)`。建议先检查范围、可选材质和尺寸，再开始写入。
- 每次生成都检查实际读取的参数。传入的键若没有被 `param` 读取，生成失败并列出所有未读取的键。条件分支也遵守此规则，建议在分支前统一读取选项。可多次读取同一参数，也可以在导入的辅助函数中读取。
- 脚本指纹对入口文件和所有直接、传递依赖的相对路径及源码字节做 BLAKE3 摘要。移动整个项目不会改变指纹。编辑任何已加载模块后，需要重新加载程序。

## 增量组件

```starlark
def pier(height):
    layer("pier", "court")
    box((0, 65, 0), (0, 64 + height, 0), "bricks", only=AIR)

def build():
    component("entry.pier", pier, [param("height", 4)])
```

`component(name, function, args)` 执行命名组件，供常驻设计器在调整参数时复用其输出。给每个组件一个稳定、唯一的名称。组件函数需要是公开的模块级函数，按堆叠顺序创建独立图层。组件切换到新图层后，不能再回到之前的图层写入。脚本指纹、函数所属模块、导出名和参数都参与缓存键。组件读取的场景坐标由宿主跟踪，上游写入改变这些输入时，下游组件也要重新生成。

参数是位置参数列表或元组。组件收到 JSON 往返复制后的参数，嵌套元组会变成列表，字典键请使用字符串。组件只能通过图层写入输出，宿主忽略函数返回值。需要在组件外读取 `param`，声明 `protect`，执行 `brush` 或全局校验 `changed_positions`、`validate_site`、`inspect`。组件不能彼此嵌套，可在内部调用普通辅助函数和下表中的基础画笔。

## 基础画笔和读取

| API | 行为 |
| --- | --- |
| `layer(name, group="")` | 选择或创建图层，分组以 `/` 分层。首次写入前未选择图层时使用 `default`。 |
| `protect(label, a, b)` | 禁止后续写入盒子内的坐标。应在写入前声明。 |
| `put(x,y,z,material,only=None)` | 材质可含状态，如 `oak_log[axis=x]`。可按当前位置方块名列表筛选，命中并写入时返回 `True`。 |
| `box(a,b,material,only=None)` | 在 Rust 中遍历闭合盒子，筛选规则同 `put`。 |
| `at(x,y,z)`、`get(x,y,z)` | 读取本次生成中最新写入的方块名、状态字符串。状态尚未经过最终连接修正。 |
| `original(x,y,z)` | 读取基础场景的状态字符串。读取结果省略 `minecraft:` 前缀。 |
| `normalize_state(block)` | 补全注册表默认属性，去掉原版命名空间并按属性名排序。如 `normalize_state("minecraft:oak_log")` 返回 `"oak_log[axis=y]"`。 |
| `changed(x,y,z)`、`changed_positions()` | 比较连接修正前的暂存状态与原状态。忽略属性顺序和省略的默认值。后者返回按 XYZ 排序的坐标列表。 |
| `surface(x,z,start,ignore=None)` | 从 start 的 Y 高度向下寻找第一个未被忽略的方块，返回 Y。默认跳过 AIR 和 PLANTS，传入列表或元组可替换忽略范围。 |
| `footing(x,y,z,material="cobblestone",limit=16)` | 从指定位置向下填补空气、植物和水，直至遇到支撑面。超过允许深度时失败。 |
| `grade(x,y,z,material,headroom=3,foundation="cobblestone")` | 在下方补地基，清除净空范围内的植物、地表方块和水，再铺路面。 |
| `validate_site((x,z),radius,allowed,exceptions)` | 检查所有改动是否在圆形地块内、原方块是否在白名单内。例外列表形如 `[(a,b)]`，只放宽材质检查。 |

`AIR`、`PLANTS`、`GROUND` 和 `SOFT` 是冻结的方块名列表。`SOFT` 合并前三者及水。这些列表服务于地形筛选，不负责验证生存物理规则。

内置 `@violet/ops.star` 提供 `state("oak_log", axis="x")`、`door(x,y,z,facing,wood="spruce",hinge="left")` 和 `overlay(rows)`。`door` 放置门的上下半部。`overlay` 逐行写入 `[x,y,z,block]`，可从 `param` 接收外部生成的列表。每次写入都经过当前图层、状态校验和保护区检查。

## 检查合成结果

在 `build()` 中调用 `inspect(query)` 可以检查当前设计并根据报告继续修改。检查时只合成可见图层，按导出规则补全默认值和水平连接，不写文件。栅栏、墙、玻璃板和铁栏杆等使用同一套连接和支撑判定。选区外的面保留显式值或使用默认值。需要更新原场景中的邻居时，也应把这些位置写入图层。可为选区多留一格以观察边缘外侧。

```starlark
load("@violet/ops.star", "assert_clearance", "assert_supported", "assert_walkable")

def build():
    layer("deck")
    box((0, 64, 0), (8, 64, 2), "stone", only=AIR)
    route = [(0, 65, 1), (8, 65, 1)]
    report = inspect({"op": "batch", "queries": {
        "path": {"op": "walk", "points": route, "path": True},
        "deck": {"op": "corridor", "points": route, "width": 3, "height": 3,
                 "flatEnds": True, "errorsOnly": True},
    }})
    if not report["path"]["reachable"] or report["deck"]["failures"]:
        fail("inaccessible deck", report)
    assert_supported(strict=True)
```

| 查询 | 输入和结果 |
| --- | --- |
| `check` | 可选 `connected`、`limit` 和 `strict`。返回 `errors`、`warnings`、`issues` 及统计。`strict` 只影响命令行退出条件，脚本可自行判断警告。 |
| `walk` | `points` 为有序的脚部坐标。可选 `minY`、`maxY`、`radius` 和 `path`。设置 `maxStep`、`minClearance`、`allowJump` 或 `width` 可按楼梯朝向检查通行条件。检查 `reachable` 和各段 `segments`。 |
| `corridor` | `points` 为带状区域的轴线。可选 `width`、`height`、`tolerance`、`layers`、`flatEnds`、`errorsOnly`。检查 `failures` 和 `samples`。 |
| `structure` | 用 `from` 和 `to` 指定应当填实的范围。也可用 `bearingDepth` 检查水平梁两端，或用 `sealedFrom` 检查封闭空间。检查 `failures` 和 `issues`，详见[结构检查](../cli/inspect.md#检查结构连续性与封闭性)。 |
| `batch` | `queries` 为名称到查询的字典。只需合成一次，返回同名报告字典。 |

`inspect` 返回检查结果，输入无效才抛出错误。若希望检查失败时直接中止生成，可用 `assert_walkable(start,end,via=[],radius=0,min_y=None,max_y=None,path=False,max_step=None,min_clearance=None,allow_jump=None,width=None)`、`assert_clearance(points,width=1,height=2,tolerance=0.5,flat_ends=False)` 或 `assert_supported(connected=False,strict=False,limit=40)`。这些函数成功时也会返回报告。参见[带横梁的通道](examples/crossing.star)。把检查放在缓存组件外，避免复用过时结果。

要找一条无须跳跃、三格宽、净高至少三格的路线，可写 `assert_walkable(start, end, max_step=0.5, min_clearance=3, allow_jump=False, width=3)`。`max_step` 同时限制上行和下行，`allow_jump=False` 单独使用时仍允许向下走一整格。省略四项时沿用原先的高端估算。参见[楼梯和通行条件](../cli/inspect.md#楼梯和通行条件)。

常驻设计器在事务中可直接运行同一查询。`validate` 返回 `result`，不会发布修订。`ok` 表示命令执行成功，是否通行仍需读取 `result.reachable`。`inspect` 命令继续用于追溯单个坐标的图层。

```jsonl
{"op":"validate","query":{"op":"walk","points":[[0,65,1],[8,65,1]],"path":true}}
{"op":"inspect","at":[4,64,1]}
```

脚本不访问外部文件。导出后用 [violet-inspect verify](../cli/inspect.md) 比较原始快照、方案和回读快照。

## 组合原生笔刷

`brush(spec)` 传入与设计器命令相同的画笔字典，返回原生操作的统计对象或采样结果。脚本无需为每个体素重复跨语言调用。

```starlark
def build():
    layer("ramp", "court")
    area = {"type": "box", "from": [0, 65, 0], "to": [7, 66, 7]}
    report = brush({"op": "fill", "region": area, "pattern": "stone", "mask": {"blocks": AIR}})
    if report["written"] < 16:
        fail("insufficient space")
```

内置 [ops.star](src/script/ops.star) 提供布尔几何 `solid`、命名选区 `pick`、线性材质场 `gradient` 和带旋转的复制阵列 `repeat`。`pick` 保存选中的坐标，之后重涂材质不会改变该选区。更多示例见 [果园](examples/orchard.star)、[可组合生成器](examples/lib/cloner.star) 和 [街区](examples/district.star)。

## 运行预算

每个程序最多加载 64 个模块，嵌套深度最多 16 层，源码总计最多 2 MiB。所有模块初始化合计最多 800 万次 Starlark 计数，每个模块初始化堆上限为 8 MiB。每次生成另有 800 万次计数、96 MiB 运行堆和 128 层调用栈限制。原生画笔和转换为 JSON 的参数另消耗宿主预算。组件参数与画笔命令嵌套最多 64 层。计数与内存检查由解释器在运行检查点进行，不能用作操作系统级隔离。
