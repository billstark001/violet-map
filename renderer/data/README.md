# 方块注册表

`blocks.tsv` 由版本固定的 Minecraft Java 26.4.1 客户端生成。生成器仅导出方块状态与渲染属性，常规构建及运行无需 Java。不要在服务器导入用户 JAR 时执行生成器。

从仓库根目录使用 JDK 25 和独立临时目录重新生成，使用校验过的官方客户端和运行库。

```sh
root="$PWD"
out="$(mktemp -d)"
python3 renderer/tools/client-libs.py 26.4.1 "$out"
(cd "$out" && java -cp '26.4.1.jar:libs26.4.1/*' "$root/renderer/tools/BlockRegistry.java" "$root/renderer/data/blocks.tsv")
```

每行包含方块名、初始图层、流体遮挡和覆盖属性、光照表、默认状态。光照表首项适用于默认状态，后面仅记录影响结果的属性组合。每项依次存储发光值、光衰减、标志位、AO 亮度。标志位从低到高表示实心渲染、可透光、碰撞体为整方块、自发光渲染。导入材质层及着色由 `block-overrides.json` 按顺序调整。

## 静态方块部件

`assets/minecraft/violet_map/renderers.json` 的 `blocks` 表由 `StaticModels.java` 遍历原版注册表、模型层、变换矩阵、染料和纹理映射生成。此处固定使用 26.1.2，因为这版同时包含床和告示牌的客户端模型层。较新资源包提供普通几何时优先使用它，从而避免重叠。仅显式标注 `overlay` 的钟体和书本等部件会附加到普通模型上。

从仓库根目录运行以下命令。生成器只使用校验过的官方客户端，输出不含 JAR 或 PNG。

```sh
root="$PWD"
out="$(mktemp -d)"
python3 renderer/tools/client-libs.py 26.1.2 "$out"
(cd "$out" && java -cp '26.1.2.jar:libs26.1.2/*' "$root/renderer/tools/StaticModels.java" "$root/renderer/data/assets/minecraft")
pnpm exec oxfmt renderer/data/assets/minecraft
```

每项部件声明引用一份姿势几何与纹理。`when` 匹配方块状态，`rotation` 可指定水平朝向或 16 段旋转，`color` 以 RGB 表示固定染色。潮涌核心的 `frame` 包含有效框架材料与激活阈值，`minFrame` 和 `maxFrame` 选择部件。资源包可以按方块 ID 整组覆盖声明。

`models/violet_map/block_entity/*.json` 中的 `quads` 每行表示一个平行四边形。沿项目绕序，依次保存原点、下一顶点和上一顶点的 XYZUV，使用有符号 16.16 定点数。坐标单位为方块长度，UV 单位为整张纹理。对角顶点由两条边相加还原。运行时按调色板烘焙这些数据，不为每个方块创建实例。
