# 从勘察到回读验证

在 `renderer/` 下使用 PowerShell 7。`violet-inspect` 在 CPU 上读取快照或[施工网格](volume.md)，无需显卡、客户端资源或脚本解释器。它和[设计器](../designer/README.md)共用 `violet-design` 的检查器。原存档保持只读，所有中间文件放在存档外。

## 检查已有方案

```powershell
cargo build --locked --release -p violet-renderer --bin violet-inspect
$inspect = '.\target\release\violet-inspect.exe'
$work = 'results/district'
$source = "$work/original"
$plan = "$work/plan.json"
& $inspect check $source --plan $plan --strict --connected
& $inspect walk $source --plan $plan --point '126,63,359' --point '184,71,349' --point '192,75,349' --point '184,69,416' --min-y 60 --max-y 95 --path
& $inspect walk $source --plan $plan --point '58,55,325' --point '58,41,309' --point '62,39,309' --max-step 0.5 --min-clearance 3 --no-jump --width 3 --path
& $inspect corridor $source --plan $plan --point '126,63,359' --point '184,71,349' --width 5 --height 3 --tolerance 0.5 --layers
```

每次调用向标准输出写一份 JSON 报告。退出码 `0` 表示通过，`1` 表示检查发现问题，`2` 表示输入或运行错误，错误详情写入标准错误。自动化流程应在每条命令后检查 `$LASTEXITCODE`。示例中的路线和断面用于说明调用方法，直线断面可能跨过路外的建筑。

- 输入目录含 `scene.json` 和 `cells.bin`，或 `world.json` 和 `blocks.bin`。两者同时存在时优先读取快照。目录也可写成 `--scene DIR` 或 `--volume DIR`。方块按页读取，施工网格支持 `u8` 与 `u16le`。
- `--plan` 在内存中按世界绝对坐标叠加 `{"changes":[[x,y,z,"stone"]]}`。每一行都检查选区、状态和方块实体保护，同一位置最后一次写入有效。快照应有 `blockEntities` 数组，无实体时用 `[]`。`check` 和 `verify` 必须提供方案，路线与断面可以直接检查原始输入。
- `check` 检查改动及受影响的邻格，包括支撑、门的上下半部、竖梯、栅栏、墙、玻璃板、植物和直接出水口。`--connected` 检查新结构能否沿方块面连接到保留的方块，忽略树叶、作物等装饰。`--strict` 将警告也计入失败条件。`--limit` 默认保留 40 条样本，0 保留全部，不影响总数。检查不模拟游戏刻、红石或复杂流体传播。
- `walk` 按顺序到达至少两个脚部坐标，X 和 Z 为整数，Y 支持整格和半格，可写 `--point=-1,64.5,3`。按四个方向寻路，默认允许开普通木门和一格跳跃。`--radius` 可在 0 到 4 格内放宽端点，`--path` 返回实际路径。报告区分请求和实际端点，并给出不可达路段。不会游泳、爬梯、跨沟或模拟实体碰撞。
- `corridor` 按整条折线检查带状区域。寻路可以绕行，这项检查能发现中途变窄、标高异常或梁下净空不足。

## 楼梯和通行条件

未设置下列参数时，`walk` 继续以楼梯高端计算整格高度，要求两格净空。设置任一项后，寻路会按移动方向分别检查离开的踏面、两格交界和进入的踏面。正向上楼时可连续抬脚半格，从背面遇到整格落差则受跳跃条件限制。倒楼梯上表面按平地处理。转角楼梯仅在整条边都是低踏面时采用半格高度。端点和 `path` 仍用每格的高端标高。

| 命令行 | 查询字段 | 约束 |
| --- | --- | --- |
| `--max-step` | `maxStep` | 每次升降的最大高度，范围 0 到 1，默认 1。取 0.5 可双向限制整格落差。 |
| `--no-jump` | `allowJump: false` | 禁止上跳超过半格，下行仍遵循 `maxStep`。默认允许跳跃。 |
| `--min-clearance` | `minClearance` | 每列最高踏面至上方遮挡的最小净高，默认 2，至少 2。顶置半砖下方的半格计入净高。跨格时另检查抬脚后的两格头部空间。 |
| `--width` | `width` | 正整数，默认 1。每一步在两端横向检查并排各列的标高、踏面和净空，遇到窄口可另选路线。偶数宽多出的一列在 X 或 Z 增大的一侧。 |

报告中的 `limits` 给出本次约束。无可用端点时检查 `points[].atRequest.blockedBy`，路径断开时检查 `segments[].nearestReachable` 及其 `surroundings` 各方向的 `blockedBy`。其中 `at` 为问题方块坐标，`offset` 为横向偏移，`rise` 记录有符号的升降。常见原因包括 `max_step`、`jump`、`clearance` 和 `width`。宽度按每步横断面检查，未模拟转弯扫过的体积。需要检查指定路线时可增加途经点，或另用 `corridor` 核对整段铺装。

在 Designer 中可直接发送同样的查询。

<!-- prettier-ignore -->
```jsonl
{"op":"validate","query":{"op":"walk","points":[[58,55,325],[58,41,309],[62,39,309]],"maxStep":0.5,"allowJump":false,"minClearance":3,"width":3,"path":true}}
```

## 断面和净空

每段按格心到水平投影的距离小于半宽取样，目标脚面标高沿段线性插值。分别记录里程 `station`、横向偏移 `offset`、最近的露出支承面和遮挡方块。转角和立交可能多次采样同一列。默认 `--width 1 --height 2 --tolerance 0.5`。正交道路宜用奇数宽度。圆形端部可覆盖弯道外侧，`--flat-ends` 在端点横断面截断，适合连续变坡。

`--layers` 保留同一列的其他层面，`--errors-only` 只保留失败样本。`grade` 表示找不到容差内的支承面，`obstruction` 表示上方有障碍，`outside` 表示所需空间超出选区。`ceiling` 为空表示扫描至选区顶部，净高只给出已知下限。检查复用寻路的碰撞近似，不模拟跳跃轨迹。

## 检查结构连续性与封闭性

`structure` 读取合成后的方块，可用于下方的 `batch`、Designer 的 `validate.query` 和 Starlark 的 `inspect`。坐标为含两端的整数方块范围。示例中各项检查彼此独立。

```json
{
  "backing": { "op": "structure", "from": [51, 54, 311], "to": [51, 60, 349] },
  "lintel": { "op": "structure", "from": [52, 60, 313], "to": [75, 60, 313], "bearingDepth": 6 },
  "closed": { "op": "structure", "from": [10, 50, 10], "to": [16, 56, 16], "sealedFrom": [13, 52, 13], "limit": 8 }
}
```

- 默认检查范围内每格能否同时提供上下支撑，列出 `discontinuity`。用薄片查衬墙、路基或墙背，一次只选应当填实的部分，避开设计好的窗洞与楼梯。
- `bearingDepth` 为正时，选区须为沿 X 或 Z 的单格粗水平梁。另查两端各向下指定格数的承托，缺失时报告 `missing_bearing`。
- `sealedFrom` 从指定的开放格沿六个面扩展，报告能抵达的边界格 `open_boundary`，在边界停止。范围要包含围护层。空气、流体、打开的门和部分装饰物视作可穿过，斜角相邻不连通。此模式与梁端检查互斥。门洞或通风口也会被报告。墙背孤立空槽应直接查衬层。

读取 `checked`、`failures`、`issues` 和 `omitted`。`limit` 默认 40，0 显示全部，不影响失败计数。选区加承托最多 1,048,576 格。方块级近似只描述指定的几何关系，无法模拟荷载、流体更新或复杂模型内部的通道。

## 批量检查

`batch` 共用输入、叠加层和分页缓存。`--queries` 接收以自选名称为键的 JSON 文件，`-` 表示标准输入。每个值都使用 [Starlark 检查](../designer/script.md#检查合成结果)的查询格式。任一检查失败时，仍会给出其他检查的报告。非法查询使整次调用报错。

```powershell
@'
{
  "supports": {"op":"check","connected":true,"strict":true},
  "access": {"op":"walk","points":[[126,63,359],[184,71,349]],"minY":60,"maxY":95,"path":true},
  "deck": {"op":"corridor","points":[[126,63,359],[130,63,359]],"height":3,"width":3,"tolerance":0.5,"flatEnds":true,"errorsOnly":true}
}
'@ | & $inspect batch $source --plan $plan --queries -
```

## 准备快照与导出副本

以下沿用[街区示例](../designer/examples/README.md)的选区、相机和脚本。换地块时先[勘察](survey.md)，修改坐标和保护区，使用匹配的客户端 JAR。`$save` 指向已关闭的存档，`$clientJar` 指向客户端。所有输出路径使用新名称。

```powershell
cargo build --locked --release -p violet-renderer -p violet-designer --bins
$render = '.\target\release\violet-renderer.exe'
$region = 'designer/examples/district.json'
New-Item -ItemType Directory -Path $work -ErrorAction Stop | Out-Null
& .\target\release\violet-survey.exe --save $save --min '-108,48,183' --max '292,160,583' --surface --ignore foliage --find 'rail,*_rail,*_door,*_sign' --json "$work/survey.json" --png "$work/survey.png"
& $render --save $save --jar $clientJar --region $region --prepare $source
if ($LASTEXITCODE) { throw '快照生成失败' }
& .\target\release\violet-designer.exe --scene $source --script designer/examples/district.star --out $plan --bundle --save-project "$work/design.violet"
if ($LASTEXITCODE) { throw '生成方案失败' }
& $inspect check $source --plan $plan --strict --connected
if ($LASTEXITCODE) { throw '请检查方案报告' }
& $render --save $save --jar $clientJar --region $region --plan $plan --relight --output "$work/proposal.png"
```

`--bundle` 另写出 `plan.reverse.json`、`plan.report.json` 和 `plan.steps.csv`。逆向方案仅恢复这些位置的方块。原状态含当前注册表无法回放的方块时，报告会列出 `unsupportedReverseStates`。施工表按可见图层分阶段，在每个阶段内按 Y、Z、X 排序。统计以方块位置为单位。预览时用 `--relight` 重算照明。

确认方案后用 [violet-apply](apply.md) 写入新目录。再次从磁盘准备相同选区，独立验证回读结果。

```powershell
$newSave = Join-Path (Split-Path $save) 'District export'
$opts = @('--save', $save, '--plan', $plan, '--out', $newSave, '--name', '街区副本', '--view', '233,145,517,137,25')
& .\target\release\violet-apply.exe @opts --dry-run
if ($LASTEXITCODE) { throw '存档预演失败' }
& .\target\release\violet-apply.exe @opts
if ($LASTEXITCODE) { throw '生成副本失败' }
& $render --save $newSave --jar $clientJar --region $region --prepare "$work/exported"
if ($LASTEXITCODE) { throw '回读失败' }
& $inspect verify $source "$work/exported" --plan $plan
if ($LASTEXITCODE) { throw '导出与方案不一致' }
& $render --scene "$work/exported" --relight --output "$work/exported.png"
```

`verify` 要求选区、尺寸和世界数据版本相同。逐格比对原始输入叠加方案后的预期状态与导出结果，报告差异数和前 8 例，另检查方块实体位置。调色板顺序、生物群系和光照字节不参与比较，不校验完整实体 NBT。
