# 灯港街区与果园示例

[灯港街区](wupa.star) 使用城南车站一带的绝对坐标。脚本以 `(92, 383)` 为中心，限制设计半径为 200 格，保护樱木宅、栈桥、两条铁路线和车站。两处未完工的建筑允许局部替换原有结构，其余位置只允许替换指定的自然方块。

## 试改一处屋顶

在 `renderer/` 下运行。输入是用 [wupa.json](../../cli/design/wupa.json) 选区准备好的原始快照，生成和修改设计都不需要运行 Python。输出文件需使用新路径。

```powershell
cargo build --locked --release -p violet-designer
.\target\release\violet-designer.exe --scene results/wupa/original --script designer/examples/wupa.star --out results/wupa/district.json --bundle --serve
```

`--bundle` 会在方案旁创建 `district.reverse.json`、`district.report.json` 和 `district.steps.csv`。逆向方案可将这些坐标的方块恢复到原始快照状态。施工表按可见图层的堆叠顺序分阶段，在每个阶段内从低到高列出最终方块及原状态。材料计数按方块位置统计，因此一扇两格高的门会计入两格。

在常驻进程中逐行输入以下命令。先临时隐藏整个会馆，再恢复显示，将主屋顶换成红砖。回滚会同时撤销这次事务中的参数和可见性修改。

```jsonl
{"op":"begin"}
{"op":"flags","group":"district/civic/hall","visible":false}
{"op":"flags","group":"district/civic/hall","visible":true}
{"op":"params","values":{"hall_roof":"brick"}}
{"op":"inspect","at":[194,85,342]}
{"op":"rollback"}
```

默认方案中，会馆分组覆盖 1,411 处改动。红砖方案只改动 181 格，示例检查的位置应显示朝南的红砖楼梯。

若想保留修改，把最后一行换成 `{"op":"commit","title":"会馆红砖屋面"}`，再用 `{"op":"export","path":"results/wupa/red-roof.json"}` 导出当前方案。用 `{"op":"params","values":{"hall_roof":null}}` 单独恢复默认屋面。

| 参数            | 默认值                      | 影响范围                                                    |
| --------------- | --------------------------- | ----------------------------------------------------------- |
| `hall_roof`     | `waxed_oxidized_cut_copper` | 会馆主屋顶，保留前廊及灯亭的独立配色                        |
| `clock_roof`    | `waxed_oxidized_cut_copper` | 钟楼四坡屋面                                                |
| `lodge_roof`    | `brick`                     | 旅舍三段相交的双坡屋面                                      |
| `shop_floors`   | `2`                         | 装订铺层数，允许 1 或 2                                     |
| `market_colour` | `mixed`                     | 市集摊篷，默认逐摊配色，也可指定一种原版染料色名，如 `blue` |
| `tree_height`   | `6`                         | 街道樱树的基础树干高度，允许 5 到 8 的整数，交错加高一格    |

三种屋面的材料名取自 [TILES](lib/architecture.star)，包括 `deepslate_tile`、`waxed_oxidized_cut_copper`、`brick`、`dark_oak`、`spruce`、`cherry` 和 `polished_blackstone_brick`。

## 复用生成器

- [建筑](lib/architecture.star) 提供屋架、门窗、摊位和带楼梯的木构商铺。[道路](lib/streets.star) 根据道路轴线和阶梯位置处理坡度。[景观](lib/landscape.star) 提供路灯、花坛、果树和灌溉农田。
- [果园](orchard.star) 演示了 [批量放置与效果器](lib/cloner.star) 的组合。`grid` 形成九个锚点，`radial_height` 按到中心的距离设置各棵树的高度（中心 9 格、边上 7 格、四角 5 格，可用 `peak` 调整中心高度），`clone` 逐个调用 `tree`。每个效果器收到位置、独立的参数字典和从 0 开始的序号，返回新位置和参数，返回 `(None, options)` 可跳过该位置。
- 建筑锚点按 `(x, z, 地面高度)` 排列。单方块操作、保护区域与 CLI 查询使用 `(x, y, z)`。
- 灯港脚本将生成器拆为 19 个可缓存的构件、51 个图层和 20 个含父组在内的分组。构件按参数和读取的上游地块决定能否复用。调整 `hall_roof` 只改变 `hall.roof` 的材料，隐藏 `district/civic/hall` 则同时隐藏楼身、屋面、灯亭和细部。隐藏只改变显示与导出时的合成结果。

## 验证

果园测试在内存中建立空场景。灯港回归测试另外需要本地的 `original/` 快照与 [Python 基线](../../cli/design/wupa.py) 生成的 `plan.json`，因此默认跳过。测试逐格比对默认方案的 29,790 处方块及属性，对六项参数分别比较缓存与全量重建，再验证事务回滚和分组锁定。

```powershell
$env:VIOLET_WUPA_DIR = (Resolve-Path results/wupa).Path
cargo test --locked --release -p violet-designer --test wupa -- --include-ignored
```
