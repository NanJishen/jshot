# JShot 新手上手指南（Windows）

这份文档写给第一次接触 Rust / 命令行的新手：从零开始，在项目目录里打开终端，运行 JShot，并构建出 `jshot.exe`。照着一步一步做即可。

> JShot 目前**只支持 Windows 11 x64**，在 macOS / Linux 上无法构建运行。

---

## 一、先搞清楚三个概念

| 名词 | 是什么 |
| --- | --- |
| **终端** | 一个黑色（或蓝色）窗口，用来输入命令。本文用 Windows 自带的 **PowerShell**。 |
| **项目目录** | 含有 `Cargo.toml` 文件的那个文件夹（也就是本文件所在的文件夹）。**所有命令都必须在这个目录里执行。** |
| **cargo** | Rust 的构建工具，负责下载依赖、编译、运行。装好 Rust 后就自带。 |

---

## 二、一次性准备环境（只需做一次）

### 1. 安装 Visual Studio 生成工具（C++ 编译环境）

JShot 需要 C++ 链接器和 Windows SDK，否则编译会失败。

1. 打开 <https://visualstudio.microsoft.com/zh-hans/visual-cpp-build-tools/>，下载 **Build Tools for Visual Studio**。
2. 运行安装程序，勾选 **“使用 C++ 的桌面开发”（Desktop development with C++）**。
3. 右侧确认已勾选 **MSVC 生成工具** 和 **Windows 11 SDK**（默认就会勾上）。
4. 点击安装，等待完成（体积较大，需要一些时间）。

### 2. 安装 Rust

1. 打开 <https://rustup.rs/>，下载 `rustup-init.exe` 并运行。
2. 出现选项时直接输入 `1` 回车（默认安装，使用 MSVC 工具链）。
3. 安装完成后，**关闭所有终端窗口再重新打开**（否则找不到 `cargo` 命令）。

### 3. 检查是否装好

打开一个新的 PowerShell，输入：

```powershell
rustc --version
cargo --version
```

两条都能显示版本号就成功了。如果提示“不是内部或外部命令”，说明没有重启终端，或安装没成功。

项目用到较新的 Rust 特性，建议保证是最新稳定版，执行一次：

```powershell
rustup update stable
```

---

## 三、在项目目录里打开终端

先在资源管理器里找到项目文件夹（里面能看到 `Cargo.toml`、`src`、`README.md` 等）。下面任选一种方式：

**方式 A（最推荐）：地址栏输入 powershell**

1. 在资源管理器里**进入项目文件夹**。
2. 点一下顶部的**地址栏**（显示路径的那一条）。
3. 输入 `powershell`，按回车。
4. 弹出的终端已经自动位于项目目录。

**方式 B：右键菜单**

在项目文件夹的空白处**右键 → “在终端中打开”**（Windows 11 自带）。

**方式 C：用 VS Code**

用 VS Code 打开项目文件夹，按 ``Ctrl + ` ``（反引号键，Esc 下面那个）打开内置终端，它默认就在项目目录。

### 确认位置是否正确

在终端里输入：

```powershell
dir
```

如果列表里能看到 `Cargo.toml`，说明位置正确。看不到的话，用 `cd` 进入正确的文件夹，例如：

```powershell
cd D:\projects\JShot-1.1.0
```

> 路径里有空格时要加引号：`cd "D:\my projects\JShot-1.1.0"`

---

## 四、开始运行（开发调试）

在项目目录的终端里执行：

```powershell
cargo run -- --capture
```

- **第一次会比较慢**（几分钟）：要联网下载依赖并编译，请耐心等待，之后会快很多。
- 编译成功后程序会启动并立刻进入截图状态：拖动鼠标框选区域，涂画标注，复制即可。
- 程序会常驻在**右下角通知区域（托盘）**。以后按 **Ctrl+Alt+A** 再次截图。
- 想退出：在托盘里右键 JShot 图标 → **Quit**。

`--` 后面的 `--capture` 是传给 JShot 本身的参数，意思是“启动后立即截图”。注意 `--` 和前面的 `run` 之间要有空格，不要漏掉。

只想编译、不想运行时：

```powershell
cargo build
```

---

## 五、构建出 exe（正式发布版）

### 方式 1：直接编译（最简单）

```powershell
cargo build --locked --release
```

完成后，exe 在：

```
target\release\jshot.exe
```

在终端里直接运行它：

```powershell
.\target\release\jshot.exe --capture
```

也可以在资源管理器里双击 `jshot.exe`（双击时不带 `--capture`，程序会常驻托盘，按 Ctrl+Alt+A 截图）。

> `--release` 表示优化编译（体积小、速度快），耗时比普通编译长一些，这是正常的。
> `--locked` 表示严格按照 `Cargo.lock` 里记录的依赖版本构建，保证结果可重复。

### 方式 2：打成便携版文件夹和 ZIP（适合分享给别人）

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/Package.ps1
```

这条命令会自动完成编译、整理文件、压缩、校验。完成后得到：

```
dist\JShot\jshot.exe                    ← 便携版程序文件夹
dist\JShot-1.1.0-windows-x64.zip        ← 压缩包，可以直接发给别人
dist\JShot-1.1.0-windows-x64.zip.sha256 ← 校验文件
```

打包完成后，双击项目根目录里的 **`Start JShot.cmd`**，就会启动 `dist\JShot\jshot.exe` 并进入截图状态。

---

## 六、常用命令速查

| 想做什么 | 命令 |
| --- | --- |
| 编译并运行（调试） | `cargo run -- --capture` |
| 只编译（调试版） | `cargo build` |
| 编译出正式版 exe | `cargo build --locked --release` |
| 打包便携版 + ZIP | `powershell -NoProfile -ExecutionPolicy Bypass -File tools/Package.ps1` |
| 检查代码格式 | `cargo fmt --check` |
| 静态检查 | `cargo clippy --all-targets -- -D warnings` |
| 运行单元测试 | `cargo test --locked` |
| 清理编译产物（重新来过） | `cargo clean` |
| 重新生成图标 | `powershell -NoProfile -ExecutionPolicy Bypass -File tools/New-Icon.ps1` |

---

## 七、常见问题

**1. 提示 `cargo` 不是内部或外部命令**
安装 Rust 之后必须**关闭并重新打开终端**。仍然不行就重启电脑，或重新运行 rustup 安装程序。

**2. 报错 `linker link.exe not found` 或找不到 `rc.exe` / Windows SDK**
说明第二步里的 Visual Studio 生成工具没装好。重新运行 Visual Studio Installer，确认勾选了 **“使用 C++ 的桌面开发”** 和 **Windows 11 SDK**。

**3. 下载依赖特别慢或失败**
第一次构建需要联网从 crates.io 下载依赖。如果网络不好，可以配置国内镜像：在 `%USERPROFILE%\.cargo\` 目录下新建（或编辑）`config.toml`，写入：

```toml
[source.crates-io]
replace-with = "rsproxy-sparse"

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"
```

保存后重新执行构建命令即可。

**4. 报错“拒绝访问”或无法覆盖 `jshot.exe`**
JShot 还在后台运行（常驻托盘）。右下角通知区域（可能在 ^ 折叠里）右键 JShot 图标 → **Quit**，然后重新构建。

**5. 启动时提示快捷键已被占用**
Ctrl+Alt+A 被别的软件占用了。关闭占用它的软件，或在 JShot 托盘菜单的 **Input schema** 里修改快捷键。

**6. 运行 `Package.ps1` 提示脚本被禁止运行**
务必使用上文给出的完整命令（带 `-ExecutionPolicy Bypass`），它只对当前这一次运行生效，不会改动你电脑的系统设置。

**7. `Start JShot.cmd` 提示 Build the portable app first**
说明还没有打过包。先执行第五节“方式 2”的 `tools/Package.ps1`，再双击它。

**8. Windows 弹出 SmartScreen 提示“未知发布者”**
自己编译出来的 exe 没有代码签名，Windows 会警告。点“更多信息 → 仍要运行”即可（确认是你自己编译的）。

---

## 八、项目里有什么（简单了解）

```
JShot-1.1.0/
├─ Cargo.toml        项目配置（名称 jshot、版本、依赖）
├─ Cargo.lock        依赖版本锁定文件（不要手动改）
├─ src/              程序源代码（Rust）
├─ assets/           图标和资源（jshot.svg / jshot.ico / jshot.png / jshot.rc / jshot.manifest）
├─ tools/            打包、测试、生成图标的脚本
├─ Start JShot.cmd   打包后双击启动
├─ README.md         中文使用说明（README.en.md 为英文版）
├─ DESIGN.md         设计与行为说明
└─ newdever.md       本文件：新手上手指南
```

一句话总结最短路径：**装好 Visual Studio 生成工具 + Rust → 在项目文件夹地址栏输入 `powershell` → 执行 `cargo build --locked --release` → 在 `target\release\jshot.exe` 拿到程序。**
