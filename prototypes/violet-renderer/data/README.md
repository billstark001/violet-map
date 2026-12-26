# 方块注册表

`blocks-26.1.tsv` 是从 [PrismarineJS/minecraft-data](https://github.com/PrismarineJS/minecraft-data/tree/master/data/pc/26.1) 的 `blocks.json` 提取的方块名、遮挡与透光属性、基础光照数值和默认状态。输入取自工作区使用的 `minecraft-data` 3.117.0。项目自己的 `block-overrides.json` 在运行时按声明顺序覆盖注册信息。图像和客户端资源由调用方提供。

常规构建直接内嵌此表。维护者在更新目标游戏版本时可运行以下命令，使用对应版本的数据文件，核对差异并更新 `src/resources.rs` 的引用。PowerShell 7.4+ 可直接重定向原生程序的 UTF-8 输出。

```powershell
cargo run --release --locked --example registry -- ../../packages/resources/node_modules/minecraft-data/minecraft-data/data/pc/26.1/blocks.json > data/blocks-26.1.tsv
```

## Upstream attribution

PrismarineJS/minecraft-data, Romain Beaumont and contributors. The bundled upstream README identifies the data as MIT and notes that some data was extracted from wiki.vg and minecraft.gamepedia.com.

### MIT License

Copyright (c) Romain Beaumont and minecraft-data contributors

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
