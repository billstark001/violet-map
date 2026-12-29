# 方块注册表

`blocks.tsv` 由版本固定的 Minecraft Java 26.4.1 客户端生成。生成器仅导出方块状态与渲染属性，常规构建及运行无需 Java。不要在服务器导入用户 JAR 时执行生成器。

资源发布器直接读取 TSV。Rust [构建脚本](../core/build.rs)把名称之外各列完全相同的方块分组，并将光照规则编译为有序的条件表。生成文件位于 Cargo 构建目录。修改 TSV 后，运行 `cargo test -p violet-core compiled_registry_matches_every_source_record` 核对每个方块的标志、默认状态、规则顺序和光照值。

从仓库根目录使用 Node.js、curl、JDK 25 和独立临时目录重新生成，使用校验过的官方客户端和运行库。

```sh
root="$PWD"
out="$(mktemp -d)"
node renderer/tools/client-libs.mjs 26.4.1 "$out"
(cd "$out" && java -cp '26.4.1.jar:libs26.4.1/*' "$root/renderer/tools/BlockRegistry.java" "$root/renderer/data/blocks.tsv")
```

每行包含方块名、初始图层、流体遮挡和覆盖属性、光照表、默认状态、同类面剔除和着色。光照表首项适用于默认状态，后面仅记录影响结果的属性组合。每项依次存储发光值、光衰减、标志位、AO 亮度。标志位从低到高表示实心渲染、可透光、碰撞体为整方块、自发光渲染。`BlockColors` 和 `skipRendering` 提供着色类型、固定颜色及六面都可剔除的同类面规则。干树叶使用客户端默认色。只有剩余的材质层、流体贴图及局部面规则写入 `block-overrides.json`。原生渲染器与资源发布器共用表中数据。配置其他已支持版本时，发布器按该版本的方块名筛选共用规则。

第三列记录水面高度计算所用的 `isSolid()`。当 `blocks_fluid_flow` 标签与此值不同，斜线后另记流速计算所用的遮挡值。例如，蜘蛛网和竹笋的 `1/0` 表示计算水面高度时跳过该格，计算流向时仍可采样它下方的水。

## 环境与光照

沿用上面的临时目录，从客户端注册表生成全局属性，再从 JAR 中读取维度、群系及时间线。服务器和命令行导入用户指定的资源时只读取数据文件。以下命令从仓库根目录执行。

```sh
(cd "$out" && java -cp '26.4.1.jar:libs26.4.1/*' "$root/renderer/tools/EnvironmentDefaults.java" "$root/renderer/data/environment.json")
pnpm violet-map assets import-client "$out/26.4.1.jar" --dir "$out/imported"
cp "$out/imported/versions/26.4.1/"{biomes,dimensions}.json renderer/data/
pnpm exec oxfmt renderer/data/{environment,biomes,dimensions}.json
(cd "$out" && java -cp '26.4.1.jar:libs26.4.1/*' "$root/renderer/tools/LightingReference.java")
```

最后一步输出楼梯各顶点的坐标、亮度与两路光照，可对照 `core/src/mesher/light/tests.rs`。着色器采用 26.4.1 的 `lightmap.fsh` 曲线和 `sample_lightmap.glsl` 的打包坐标约定。默认亮度设为 50%，方块光系数固定为 1.4，不模拟火把闪烁和玩家效果。

## 静态方块部件

`assets/minecraft/violet_map/renderers.json` 的 `blocks` 表由 `StaticModels.java` 遍历原版注册表、模型层、变换矩阵、染料和纹理映射生成。此处固定使用 26.1.2，因为这版同时包含床和告示牌的客户端模型层。较新资源包提供普通几何时优先使用它，从而避免重叠。仅显式标注 `overlay` 的钟体和书本等部件会附加到普通模型上。

从仓库根目录运行以下命令。生成器只使用校验过的官方客户端，输出不含 JAR 或 PNG。

```sh
root="$PWD"
out="$(mktemp -d)"
node renderer/tools/client-libs.mjs 26.1.2 "$out"
(cd "$out" && java -cp '26.1.2.jar:libs26.1.2/*' "$root/renderer/tools/StaticModels.java" "$root/renderer/data/assets/minecraft")
pnpm exec oxfmt renderer/data/assets/minecraft
```

每项部件声明引用一份姿势几何与纹理。`when` 匹配方块状态，`rotation` 可指定水平朝向或 16 段旋转，`color` 以 RGB 表示固定染色。潮涌核心的 `frame` 包含有效框架材料与激活阈值，`minFrame` 和 `maxFrame` 选择部件。资源包可以按方块 ID 整组覆盖声明。

`models/violet_map/block_entity/*.json` 中的 `quads` 每行表示一个平行四边形。沿项目绕序，依次保存原点、下一顶点和上一顶点的 XYZUV，使用有符号 16.16 定点数。坐标单位为方块长度，UV 单位为整张纹理。对角顶点由两条边相加还原。运行时按调色板烘焙这些数据，不为每个方块创建实例。

## 检查未覆盖的模型

```sh
cargo run --release --locked --manifest-path renderer/Cargo.toml -p violet-core --bin violet-check-models -- /path/to/26.1.2.jar /path/to/26.4.1.jar
```

检查工具遍历每个方块的 variants、multipart 和模型继承链，检查是否有普通几何、流体或静态部件，并检查实际需要的部件模板与客户端贴图。空气、屏障、光源方块、结构空位及依赖方块实体记录的移动活塞归入预期的例外。按方块统计的覆盖率不能证明每种状态、姿势和 UV 都正确。
