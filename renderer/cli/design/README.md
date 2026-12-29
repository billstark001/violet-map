# 从勘察到新存档

在 `renderer` 目录使用 PowerShell 7。Rust 可执行文件负责[勘察](../survey.md)、[设计](../../designer/README.md)、渲染和[写入独立副本](../apply.md)。独立寻路和验证使用 Python 3.10+ 标准库。源存档保持只读，全部中间文件都放在存档外。请使用与存档版本配套的客户端 JAR。

## 城南车站示例

[wupa.star](../../designer/examples/wupa.star) 是针对原始 Wupa 存档这一处地形的设计，坐标固定。换地块时先勘察和划出保护范围，再编写自己的设计。不要在别的世界直接复用坐标。[旧版 Python 脚本](wupa.py) 保留作迁移回归和性能对照。

```powershell
cargo build --locked --release -p violet-renderer -p violet-designer --bins
$render = '.\target\release\violet-renderer.exe'
$region = 'cli/design/wupa.json'
$work = 'results/chengnan'
New-Item -ItemType Directory -Path $work -ErrorAction Stop | Out-Null

# $save 指向关闭的原始存档，$clientJar 指向 26.3 客户端
& .\target\release\violet-survey.exe --save $save --min '-108,48,183' --max '292,160,583' --surface --ignore foliage --find 'rail,*_rail,*_door,*_sign' --json "$work/survey.json" --png "$work/survey.png"
& $render --save $save --jar $clientJar --region $region --prepare "$work/original"
$plan = "$work/plan.json"
& .\target\release\violet-designer.exe --scene "$work/original" --script designer/examples/wupa.star --out $plan --bundle --save-project "$work/lantern.violet"
if ($LASTEXITCODE) { throw '生成方案失败' }
python -B cli/design/check.py "$work/original" --plan $plan --strict --connected
if ($LASTEXITCODE) { throw '检查提示需要处理' }
python -B cli/design/walk.py "$work/original" --plan $plan --point 126,63,359 --point 184,71,349 --point 192,75,349 --point 184,69,416 --min-y 60 --max-y 95 --path
if ($LASTEXITCODE) { throw '指定路径未接通' }
& $render --save $save --jar $clientJar --region $region --plan $plan --relight --output "$work/proposal.png"
```

`--plan` 以绝对坐标覆盖私有选区，在收集模型前生效。常驻进程也可在 `load` 的 `region` 旁传入 `"plan":"results/chengnan/plan.json"`。用另一个场景 ID 加载新提案，保留原案对照。快照自身仍含原存档光照，重出预览时使用 `--relight`。

| 输出 | 用途 |
| --- | --- |
| `plan.json` | 去重后的目标方块与完整状态，预览和存档共用 |
| `plan.reverse.json` | 同一批位置修改前的状态。仅恢复方块，不恢复玩家、光照缓存或后来的游戏变化 |
| `plan.report.json` | 范围、区块数、分区以及放置和移除的方块数 |
| `plan.steps.csv` | 按分区、Y、Z、X 排序，列出每格的原状态与目标状态。数量按格计算，施工需考虑脚手架、门的上下半部、含水台阶及材料合成 |

[Starlark 脚本](../../designer/script.md) 以世界绝对坐标操作。先用 `protect` 保护既有建筑，再以 `box`、`grade`、`footing` 和 `put` 组合出新的画笔。范围两个端点都包含，`only` 可以限制可替换方块。为栅栏和玻璃板留出至少一格邻域。写入最后状态后，导出会按周边方块近似连接新放的栅栏和玻璃板。旧相邻格如需同步连接也应显式放入方案。

## 复核并导出

```powershell
$newSave = Join-Path (Split-Path $save) 'wupa - Chengnan Lantern Quarter'
$opts = @('--save', $save, '--plan', $plan, '--out', $newSave, '--name', '城南·灯港街区 | Wupa', '--view', '233,145,517,137,25')
& .\target\release\violet-apply.exe @opts --dry-run
if ($LASTEXITCODE) { throw '存档预演失败' }
& .\target\release\violet-apply.exe @opts
if ($LASTEXITCODE) { throw '生成副本失败' }
& $render --save $newSave --jar $clientJar --region $region --prepare "$work/exported"
python -B cli/design/verify.py "$work/original" "$work/exported" --plan $plan
& $render --scene "$work/exported" --relight --output "$work/exported.png"
python -B -m unittest discover -s cli/design
```

- `check.py` 检查改动格及直接邻格的支撑、成对门、竖梯、栅栏、植物和直接出水口。`--connected` 额外检查新结构是否通过面连接到保留的方块，忽略树叶、作物等装饰。`--strict` 将警告也视作失败。此检查不会模拟完整游戏刻、楼梯自动转角、红石和复杂流体。
- `walk.py` 以玩家脚部坐标为检查点，沿四个方向寻路。默认允许手开普通门和一格跳跃，半砖支持半格高度，楼梯采用高端高度。可用 `--radius` 放宽端点。不会游泳、爬梯、跨沟或模拟实体碰撞。
- `verify.py` 逐格比对两次快照和方案，检查是否有漏写、额外改动及方块实体位置变化。调色板顺序和光照缓存不参与比较，不验证完整实体 NBT。
- 示例保护了十字形车站、两条轨道和北侧樱花宅。续建区保留原门窗、楼梯与方块实体，改动部分木构、围栏和脚手架。钟面和水轮为静态装饰。建议先完成场地与基础，再建屋架、门窗和灯具，最后注水与栽种。

## 断面与净空

当两端能绕行时，单看寻路成功会漏掉中途变窄或被梁挡住的路段。可在同一份快照或叠加方案上按脚面标高检查整条带状区域。

```powershell
python -B cli/design/corridor.py "$work/original" --plan $plan --point 126,63,359 --point 184,71,349 --width 5 --height 3 --tolerance 0.5 --layers
```

沿每段水平投影计算里程 station 和横向偏移 offset。按格心距线段小于半宽取样，端部为半圆，正交路推荐奇数宽度。每段单独计数，转角和立交可重复检查同一列。目标标高沿段线性插值，选取最近的露出支承面，用 walk.py 的碰撞近似计算净高。报告给出绝对坐标、支承和遮挡方块。ceiling 为空表示扫描至选区顶部，净高只给出已知下限。--layers 保留同一列的其他层面，--errors-only 只显示失败记录。grade 表示缺少符合标高容差的支承面，obstruction 表示上方有障碍，outside 表示所需空间超出选区。通过、未通过、输入错误的退出码分别为 0、1、2。该检查不模拟上台阶时的头部轨迹或判定路线连通性，应配合 walk.py 使用。

两种检查也能直接读取 [violet-volume](../volume.md) 的施工目录。传入含 `world.json` 和 `blocks.bin` 的目录即可，u8 与 u16le 均按需读取。若两种格式同时存在，优先加载快照。`--plan` 只在内存中覆盖方块。陡坡直道上的相邻坡段可加 `--flat-ends`，让每段止于端点的横断面，避免圆形端部将前一段的标高要求施加到下一段。转弯处保留默认圆端可覆盖弯外侧。
