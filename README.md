<p align="center">
  <img src="resources/Ferry.png" width="88" alt="Ferry 应用图标">
</p>

<h1 align="center">Ferry</h1>

<p align="center">
  为开发者和运维工程师打造的 macOS 原生 SFTP 客户端<br>
  双栏浏览文件，在同一个窗口里管理多台服务器和传输任务。
</p>

<p align="center">
  <a href="https://github.com/Baimuyua/ferry/releases/latest"><strong>下载 Apple Silicon 版</strong></a> ·
  <a href="docs/guide.md">使用指南</a> ·
  <a href="docs/Ferry-GPUI.md">技术设计</a> ·
  <a href="https://github.com/Baimuyua/ferry/actions/workflows/release.yml">构建记录</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/Ferry-Dark.png">
  <img src="docs/Ferry-UI.png" alt="Ferry 的多服务器标签、本地和远程文件列表，以及底部传输队列，界面使用示例数据">
</picture>

## 下载安装

1. 在 [GitHub Releases](https://github.com/Baimuyua/ferry/releases/latest) 的 **Assets** 中下载 `Ferry-v版本号-macOS-arm64.zip` 和 `SHA256SUMS`，放入同一个目录。
2. 在该目录打开终端，运行 `shasum -a 256 -c SHA256SUMS`。确认压缩包显示 `OK` 后解压。
3. 将 **Ferry.app** 拖到「应用程序」并打开。升级前请先退出旧版本。

> 当前安装包适用于搭载 Apple 芯片的 Mac。应用使用 ad hoc 签名，尚无 Developer ID 签名和 Apple 公证。macOS 可能会阻止首次启动，也可以[从源码运行](#从源码运行)。

## 第一次传输

1. **连接服务器**　按 <kbd>⌘</kbd> + <kbd>N</kbd> 填写主机和用户名，或从侧栏导入 `~/.ssh/config`。如果平时能免密登录，可以留空私钥路径和密码，让 Ferry 尝试 SSH Agent 和默认密钥。
2. **确认身份**　首次连接时，通过可信渠道核对主机指纹。根据提示解锁密钥或完成交互验证。Ferry 独立保存主机指纹，指纹变化时会停止连接。
3. **选目录和文件**　点击两侧路径栏的「选择目录」。本地打开系统文件夹窗口，远程可逐级浏览。勾选文件或文件夹，也可以先搜索，再用表头复选框全选匹配项。
4. **核对后传输**　点击「上传」「下载」或把勾选项拖到另一栏。核对目标路径和覆盖项后确认，在底部队列查看速度、暂停或重试。

[连接设置](docs/Ferry-Connect.png) · [交互验证](docs/Ferry-Auth.png) · [远程目录选择](docs/Ferry-Directory.png) · [SSH 配置兼容范围](docs/Ferry-GPUI.md#ssh-认证)

## 通过堡垒机传文件

如果登录后要在菜单里选机器，先在终端用 SSH 别名登录并选好资产，保持窗口打开。在 Ferry 的「新建连接」或「连接设置」中切换到「堡垒机」，填入同一别名并点击「复用会话」。该模式需要系统 OpenSSH 已启用连接复用，且堡垒机允许在该会话中使用 SFTP。

[堡垒机配置示例和故障排查](docs/guide.md#堡垒机模式) · [连接界面](docs/Ferry-Bastion.png)

## 多服务器工作流

| 任务 | 操作 |
| --- | --- |
| 将同一个部署包发往多台机器 | 打开多个连接标签，各自选好目标目录。在本地栏勾选部署包，点击「批量分发」，选定目标后按服务器查看结果。 |
| 在两台服务器间复制 | 在远程栏选择文件，以另一个已连接的会话为目标。文件内容经本机内存中转。 |
| 单向同步目录 | 先预览差异，再新增或覆盖文件。同步比较整个目录，包含隐藏文件，保留目标端独有的文件。 |
| 中断后恢复 | 重启后未完成任务保持暂停。重新连接相关服务器，点击继续以复用临时文件。 |
| 修改远程配置 | 双击不超过 2 MiB 的 UTF-8 文本文件进行编辑。保存前会检查远端内容是否已变更。 |

使用 <kbd>⌘</kbd> + <kbd>K</kbd> 搜索命令和连接，<kbd>⌘</kbd> + <kbd>R</kbd> 刷新。详见[多选、收藏和队列操作](docs/guide.md#日常操作)及[续传和冲突处理](docs/Ferry-GPUI.md#数据和冲突处理)。

## 本地数据

连接、收藏、任务和主机指纹存放在 `~/Library/Application Support/Ferry/ferry.db`。私钥保留在原位置。勾选记住凭据且连接成功后，登录密码或指定私钥的口令才会写入系统钥匙串。交互式验证的回答不会保存。详见 [SSH 登录指南](docs/guide.md#ssh-登录)。

## 从源码运行

Ferry 使用 Rust 与 GPUI Kit 构建。请准备 Apple Silicon Mac、Xcode Command Line Tools 和 Rust。自动构建使用 Rust 1.100.1。

```sh
git clone https://github.com/Baimuyua/ferry.git
cd ferry
cargo run --locked
```

构建可双击运行的应用，或生成与自动发布相同格式的 ZIP 和校验文件。

```sh
./scripts/package-macos.sh
open dist/Ferry.app

# 生成发布包，需安装 jq
./scripts/release-macos.sh
```

[工作区模块和测试命令](docs/Ferry-GPUI.md#验收) · [打包脚本](scripts/package-macos.sh) · [图标生成脚本](scripts/build-icon.sh) · [Lucide 图标许可](LICENSE-LUCIDE)

## 发布新版本

[发布工作流](.github/workflows/release.yml) 在推送 `vX.Y.Z` 标签时自动执行。普通提交不会发布版本。仅需试打包时，可在 [Actions](https://github.com/Baimuyua/ferry/actions/workflows/release.yml) 中点 **Run workflow**，下载该次运行的构建产物。

1. 更新根目录 `Cargo.toml` 中的工作区版本，同步 `resources/Info.plist` 中的 `CFBundleShortVersionString` 并递增 `CFBundleVersion`。运行 `cargo check --workspace` 更新 `Cargo.lock`。
2. 提交版本变更并推送到 `main`，然后在该提交上执行以下命令。标签从应用版本自动生成。

```sh
version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "ferry") | .version')
git tag -a "v$version" -m "Ferry $version"
git push origin "refs/tags/v$version"
```

工作流并行运行格式检查、Clippy、测试和 macOS 打包。标签与应用版本一致、签名和解压校验通过、所有检查成功后，GitHub Release 会附上 ZIP 和 `SHA256SUMS`。
