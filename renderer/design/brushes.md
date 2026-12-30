# 原生画笔

Starlark 的 `brush(command)` 与 [violet-designer](../designer/README.md) 的 JSONL 命令共用这些 Rust 实现。使用绝对世界坐标 `[x,y,z]`，长方体包含两个端点，方向不限。选区、取样偏移和写入都必须留在快照内。方块名可省略 `minecraft:`，属性用 `spruce_stairs[facing=north,half=top]`。

## 例子

下面的 Starlark 脚本适用于以 `[0,0,0]` 为原点的 48 × 32 × 48 空场景。先铺一条有斑驳材质的步道，再沿步道复制灯柱。调节 `spacing` 后由脚本重新生成。

```starlark
def build():
    road = {"type": "box", "from": [4, 0, 8], "to": [43, 0, 12]}
    layer("paving", "garden/path")
    brush({
        "op": "fill", "region": road,
        "pattern": {
            "type": "weighted", "seed": 7,
            "states": ["stone_bricks", "mossy_stone_bricks"], "weights": [5, 1],
        },
    })
    layer("lights", "garden/path")
    brush({"op": "line", "from": [4, 1, 8], "to": [4, 3, 8], "pattern": "oak_fence"})
    put(4, 4, 8, "lantern")
    brush({"op": "copy", "region": {"type": "layer", "name": "lights"}})
    step = param("spacing", 6)
    if type(step) != "int" or step < 2 or step > 39:
        fail("spacing must be an integer from 2 to 39")
    brush({
        "op": "clone", "to": [4 + step, 1, 8],
        "step": [step, 0, 0], "count": 39 // step,
    })
```

在 `--serve` 下逐行发送以下请求，可在临时事务中查看同一区域的材质并撤销试刷。只读命令无需指定图层。写操作的 `layer` 必填，已有图层可省略 `group`，新图层会自动创建。

```jsonl
{"op":"begin"}
{"op":"brush","command":{"op":"select","name":"pavers","region":{"type":"group","name":"garden/path"},"mask":{"blocks":["*stone_bricks"]}}}
{"op":"brush","layer":"trim","group":"garden/path","command":{"op":"replace","region":"pavers","mask":{"field":{"type":"noise","scale":5,"seed":42},"range":[0.55,1]},"pattern":"bricks"}}
{"op":"brush","command":{"op":"count","region":"pavers"}}
{"op":"rollback"}
```

`result.brush` 是 Starlark 收到的返回对象。写入报告的 `written` 按不同坐标计数，包含与原值相同的覆盖。`changed` 比较合成前输入与画笔写入的状态文本。CLI 的 `result.changed` 则统计整个文档合成后的变化。区分两者可发现默认属性的展开、上层遮挡等情形。

## 选区和绘制

在设计器 JSONL 会话中，`camera` 与 `preview` 可对同一套选区取景。用 `probe` 或 `inspect` 保存锚点后，可将画笔中的世界位置写成 `{"anchor":"edge","local":[2,1,0]}`，按选中面右移两格、上移一格。参见[定位与量距](../designer/spatial.md#锚点切片与量距)。Starlark 脚本仍接收绝对坐标。

`region` 可以是命名选区字符串，也可以是含 `type` 的对象。长方体可直接在命令顶层写 `from` 和 `to` 代替 `region`。任一形状都可直接当作绘制命令，例如 `{"op":"sphere","center":[8,8,8],"radius":4,"pattern":"glass"}`。组合时把 `op` 换成 `type`，放进 `region` 内，材质与掩码只写在外层命令上。

| `type` | 字段与行为 |
| --- | --- |
| `box`、`points` | 前者用 `from` 和 `to`，后者用 `points` 坐标列表，重复点只保留一次 |
| `sphere`、`ellipsoid` | `center` 加 `radius` 或 `radii:[rx,ry,rz]`，半径为零的轴只占一格 |
| `cylinder`、`cone`、`pyramid` | 底面中心 `center`、底面半径或半边长 `radius`、沿 +Y 的 `height` |
| `polygon` | `vertices:[[x,z],…]` 与 `y:[lo,hi]`，奇偶填充，包含边缘 |
| `line`、`path`、`spline`、`bezier` | 直线用 `from`、`to`，其余用 `points`。依次为折线、Catmull–Rom 样条、四控制点三次贝塞尔曲线。可用整数 `radius` 沿路径扫球，默认 0 |
| `extrude` | 将 `region` 沿 `path` 的各点相对首点的偏移平移并取并集，截面不旋转。`curve` 可选 `straight`（默认）、`spline`、`bezier` |
| `flood` | `from` 到 `to` 的范围内，从 `seed` 按六邻接扩展，匹配补全默认属性后相同的方块状态 |
| `union`、`intersect`、`difference` | `regions` 中至少一个选区，依次求并、交或从首项逐个扣除 |
| `shift`、`dilate`、`erode`、`shell` | 均需要 `region`。平移用 `offset`，六邻接膨胀或腐蚀用 `radius`，取外壳用 `thickness` |
| `layer`、`group`、`tag` | 按 `name` 取可见图层写过的坐标，包含显式清空，组和标签可覆盖子组。读材质时仍读取当前位置的合成结果 |

- `count` 统计符合条件的格数 `selected`、包围盒 `bounds` 和按方块 ID 合并的 `materials`。`select` 再以 `name` 保存当前坐标集合，之后不会随图层自动变化。
- `fill` 和 `replace` 用 `pattern` 绘制。`replace` 强制提供 `mask`。`walls` 只画水平方向的外墙，`hollow` 只清掉内部，二者的 `thickness` 默认 1。
- `clear` 写入空气。若要撤销某一格覆盖并露出下层，可用 CLI 的 `set`，把 `state` 设为 `null`。
- 掩码在选区运算之后、写入之前求值。同一条画笔内部不会读到自己刚写入的方块。

## 掩码、材质和场

一个 `mask` 对象中的条件同时成立才匹配。`all`、`any` 接收掩码列表，`not` 接收单个掩码。`offset` 将该子树的检测位置偏移，写入位置不变。下例仅替换暴露在空气中的朝北楼梯并保留朝向和上下半部。

```json
{
  "op": "replace",
  "from": [1, 1, 1],
  "to": [10, 10, 10],
  "mask": {
    "blocks": ["*_stairs"],
    "properties": { "facing": "north" },
    "surface": true,
    "protected": false
  },
  "pattern": "spruce_stairs",
  "preserve_properties": true
}
```

- `blocks` 是候选名称列表，支持 `*` 通配。含 `[` 时按整条原始状态文本匹配。`properties` 逐项匹配补全默认值后的属性字符串，支持 `*`，不依赖属性顺序。
- `surface` 指非空气且六邻域有空气。`original:true` 让本层的方块与表面判断读取原始快照。`selection` 检验是否属于命名选区，`protected` 检验保护区或方块实体。`field` 与闭区间 `range:[min,max]` 配合使用。
- `pattern` 可填固定方块，或指定 `type` 与有序 `states`。`weighted` 需要逐项正整数 `weights`，可设 `seed`。`checker` 按边长 `size` 的方块轮换材质。`field` 需要同名字段 `field`，按等宽值域依次分配材质。加权和噪声按绝对坐标取值，拆成多次刷也保持一致。
- `preserve_properties:true` 在绘制时继承源方块和目标方块同名的属性，显式写出的目标属性优先。跨方块族转换前应确认枚举取值兼容。

场返回 0 到 1。`linear` 沿 `from` 到 `to` 从 0 升到 1。`radial` 从 `center` 到 `radius` 从 1 降到 0。`noise` 为平滑三维值噪声，整数 `scale` 大于 0，随机种子 `seed` 默认为 0。`invert` 反转子场 `field`，`multiply` 与 `max` 组合两个子场 `a`、`b`。`{"op":"sample","field":{"type":"noise","scale":4},"points":[[0,1,0],[1,1,0]]}` 返回与坐标顺序一致的 `values`。

## 剪贴板、变换和克隆

- `copy` 和 `cut` 读取 `region` 的方块状态并保存到 `clipboard`，默认名 `default`。`pivot` 默认为筛选后包围盒的最小角。`cut` 还会清空源格。`paste` 把剪贴板的锚点放到 `to`。
- `move` 将 `region` 移动 `offset`。`transform` 围绕原有 `pivot` 变换。二者都会先取源快照再清理源格，支持重叠移动。
- `stack` 复制 `region`，用 `step` 和 `count` 指定步幅与份数，第一份位于 `pivot + step`。`clone` 从剪贴板复制，第一份位于 `to`。同一坐标重叠时最后一个实例生效。
- 读取源选区时可用 `source_mask`。`paste`、`clone`、`stack` 可用 `mask` 限制目标。`skip_air:true` 可跳过空气。
- 将 `mirror` 设为 `x` 或 `z` 先翻转相应轴，再按 `rotate` 绕 Y 轴旋转。`stack` 和 `clone` 还可用 `turn` 为后续每份累加角度。所有角度都是 90° 的整数倍，+90° 将北转到东。方向键、轴向、轨道弯道、楼梯左右、门铰链等属性一起变换。

`clone` 也可用 `distribution` 代替 `step` 和 `count`。`grid` 接受三维 `size` 和 `spacing`。`radial` 从正北顺时针在半径 `radius` 的圆上摆放 `count` 份。`points` 枚举相对 `to` 的 `offsets`。`path` 以相对 `to` 的 `offsets` 作为路径控制点，按体素路径步数 `spacing` 取样，可选 `curve` 与 `align:true`。对齐把朝北视为前向，吸附到水平四方向。下面的例子沿直角转弯放置当前剪贴板。

```json
{
  "op": "clone",
  "to": [4, 1, 8],
  "distribution": {
    "type": "path",
    "offsets": [
      [0, 0, 0],
      [24, 0, 0],
      [24, 0, 12]
    ],
    "spacing": 6,
    "align": true
  }
}
```

## 地形与限制

`smooth`、`flatten`、`naturalize`、`overlay` 使用 `from` 和 `to` 限定的长方体，对每个 XZ 列读取最高的非空气方块，跳过全空气列。水、树叶和屋顶也参与高度计算。`mask` 逐个筛选最终写入。

- `smooth` 对 3 × 3 邻域求均值并取整，`passes` 可为 1 至 32。`flatten` 把地面移到指定的 `y`。二者默认保留原顶面材质。
- `naturalize` 把顶面换为草方块，下方 `depth` 格内的非空气换为泥土，默认深度 3。
- 以上三种操作可用 `pattern` 指定顶面材质，用 `foundation` 指定下方填充方块，默认 `dirt`。`overlay` 在原顶面上方铺一层 `pattern`，需在选取范围内留一格净空。

命名选区和剪贴板仅在同一次脚本执行或同一 CLI 会话中有效。CLI 事务回滚会一并还原它们，项目历史只保存图层和参数等文档数据。克隆结果是普通图层写入，参数联动由脚本重跑完成。画笔依赖当前场景和会话工具，应在缓存组件之外调用。

单个选区、扫描包围盒和一次展开分别限制为 1,048,576 格。克隆最多 65,536 份，形态学半径最大 256。复杂组合还会消耗宿主总预算。无效字段、越界、写入保护区、复制快照中的方块实体等会报错。CLI 会保留上一次成功操作的结果，可继续编辑或显式 `rollback`。画笔不复制方块实体 NBT，也不执行游戏刻更新或全面验证生存放置条件。
