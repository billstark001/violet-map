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
