# Ferry 0.1.2 设计与验收

## 使用路径

窗口围绕“选源文件、核对目的地、跟踪结果”组织。远程目录和选中项按标签保存。本地栏与任务队列在所有会话间共享。侧栏、双栏和任务区均可拖动分隔线。下图由原生 GPUI 窗口离屏渲染，文件、服务器和进度均为预览样例。

![原生浅色预览](Ferry-UI.png)

[深色预览](Ferry-Dark.png) · [选择远程目录](Ferry-Directory.png) · [连接设置](Ferry-Connect.png) · [交互式认证](Ferry-Auth.png) · [未连接状态](Ferry-Start.png)

## 功能和组件

| 区域 | 实现 | 主要文件 |
| --- | --- | --- |
| 连接管理 | 按分组折叠，新增、编辑、移除连接，收藏本地和远程目录 | `shell.rs`、`connections.rs` |
| 会话 | GPUI Kit TabBar 和 Tab，切换、断线重连、关闭前检查未完成任务 | `shell.rs`、`events.rs` |
| 文件区 | 水平和垂直 ResizablePanel、虚拟列表 uniform_list、Checkbox 勾选、Input 路径与搜索、GPUI 拖放 | `browser.rs`、`browser/selection.rs`、`operations.rs` |
| 目录选择 | 本地调用 GPUI 系统目录窗口，远程使用当前 SFTP 会话读取并筛选目录 | `directory.rs`、`endpoint.rs` |
| 确认与编辑 | 按操作生成确认层，Checkbox 选择目标，Textarea 编辑文本 | `dialogs.rs`、`palette.rs` |
| 任务区 | 每个目标单独跟踪进度、速度、失败原因与重试。可筛选和清理已完成任务 | `transfers.rs` |
| 状态栏 | SSH 地址、会话数、总速率和最近一次 SFTP 路径请求耗时，每 12 秒重新测量 | `shell.rs`、`connections.rs` |

## Cargo Workspace

| 包 | 责任 |
| --- | --- |
| `ferry` | GPUI Kit 1.1 原生视图、输入事件、异步结果、主题和 tracing 初始化 |
| `ferry-core` | 服务器配置、SSH Config 解析、位置和元数据模型、任务状态机与并发调度 |
| `ferry-ssh` | russh SSH 传输、主机指纹确认、SSH Agent 和文件公钥认证、密码和交互式认证、direct-tcpip 跳板、russh-sftp 会话 |
| `ferry-transfer` | 本地与远程文件操作、递归传输计划、差异比较、分块读写和文本保存 |
| `ferry-store` | SQLite 事务、已信任主机指纹、macOS 钥匙串适配 |

GPUI 在 UI 线程维护视图，Tokio 后台任务处理 SSH、目录访问和文件传输。消息通道传回进度与结果。目录请求包含唯一标识，旧请求返回时不会覆盖新路径。普通构建不包含用于示例数据和交互检查的 preview 模块。

## 文件选择

左右栏各有「选择目录」。本地使用 `prompt_for_paths`，限制一次选择一个文件夹。远程弹窗从当前目录开始，只列子文件夹。单击文件夹可继续浏览，支持返回上级、点击路径层级和回到登录目录。选择「使用此目录」前，文件栏路径和选区保持原样。不同弹窗的请求 ID 独立，过期响应被丢弃。

两栏的行首和表头均有复选框。表头反映空选、部分选中和全选三种状态。全选覆盖当前筛选结果，筛选时取消被隐藏项的勾选。批量操作沿用传输预览和冲突检查。拖动已勾选行会携带同组项目，拖动未选行只传这一项。已选行共享同一个选择快照，避免为每一行复制整份名单。

## SSH 认证

- 侧栏、重连、命令面板和跳板统一调用 `crates/app/src/authentication.rs`。每一跳独立核对主机指纹。验证通过后，`crates/ssh/src/auth/` 按服务器提供的方法和本地配置协商身份，不发送空密码。需要额外因子时继续当前会话，全部验证通过后才打开 SFTP。
- 配置参考 [OpenSSH 的认证选项](https://man.openbsd.org/ssh_config#IdentitiesOnly)。旧版连接及默认路径导入的连接会在登录时读取 `~/.ssh/config`。从其他文件导入时保存相关选项。处理全局设置、Host 别名、星号、问号和排除模式。支持多个 `IdentityFile`、`IdentityFile none`、`IdentitiesOnly`、`IdentityAgent`（绝对路径、家目录、SSH_AUTH_SOCK 或 none）、`PreferredAuthentications`、`BatchMode` 和公钥、密码、交互认证的开关。连接表单的手动密钥优先。默认身份按标准文件名查找，不扫描任意文件。
- 公钥认证优先使用匹配的 Agent 身份。Agent 负责签名，Ferry 不导出 Agent 私钥，也不向服务器转发 Agent。Agent 不可用时仍可尝试本机文件。密钥文件应仅允许本人访问。加密私钥需要解锁，可留空跳过该密钥。填写了密钥路径时，表单中的口令只用于该文件。切换密钥路径会清空之前输入的凭据。
- 未主动输入密码时，优先公钥。没有已保存密码时，公钥之后按交互式认证、密码的顺序尝试。已记住的登录密码排在公钥之后、交互式认证之前。表单中直接填写了登录密码则优先尝试密码。若有 `PreferredAuthentications`，按其中允许的顺序执行。每类方法至多启动一次，交互认证允许 16 轮，每轮至多 32 项，单轮等待输入 180 秒。取消时结束对应连接，不自动改用其他方式。
- 交互应答按服务器指定的回显标志显示或遮罩，不用已保存的密码自动填充，也不在数据库、钥匙串或操作日志中保存。新密码或指定私钥的口令只有在用户勾选记住、实际验证成功且 SFTP 初始化成功后才写入钥匙串。旧版配置中的连接 ID 和钥匙串索引保持不变。
- 兼容范围为上列选项和 Unix Agent，未覆盖完整系统配置语法、系统级 ssh_config、Include、Match、命令扩展、GSSAPI、自动读取 OpenSSH 的 UseKeychain 凭据或直接调用硬件令牌。使用外部 Agent 时，应用必须能访问相应套接字。Ferry 独立保存主机信任信息。

## 数据和冲突处理

- 每次传输先预览。并发上限为 3，进行中的暂停请求仍占用并发名额。排队前检查同目标任务冲突。批量分发会分别展示目标端准备失败信息。
- 临时文件与目标位于同一目录，命名为 `.ferry-<任务 UUID>.part`。完成写入、刷新和大小检查后才改名。远程覆盖已有文件需要服务器支持 `posix-rename@openssh.com`。不支持时保留原文件并报告失败。
- 重启、暂停或失败后可复用同一任务。续传以临时文件大小为起点，核对源元数据和已写内容首尾各至多 32 KiB。没有逐字节验证整段历史数据。若源或目标变化导致重试失败，先移除任务再重新生成预览。离线移除任务可能遗留临时文件。
- 文本编辑限 2 MiB 以内的 UTF-8 普通文件。保存前重新读取并核对原始内容。传输和编辑会保留普通权限位，文件所有者、扩展属性、ACL 和特殊权限位不保证保留。
- 单向同步会递归比较当前整个目录，忽略搜索和选中状态。大小相等时读取双方文件内容，可能消耗较多带宽。跳过符号链接、特殊文件和 Ferry 临时文件。只新增和覆盖，不删除目标独有项。跨服务器复制经桌面端中转。
- 导入支持显式 Host、全局默认值、HostName、Port、User、多个 IdentityFile 和 ProxyJump。跳板引用需要与已保存连接名匹配。未实现完整的 OpenSSH 模式匹配、Include 展开或直接解析多段 ProxyJump 字符串。可在各连接中按名称逐级设置跳板。导入跳过 ProxyCommand，不执行 Match exec。
- 独立维护主机指纹。没有自动继承系统 known_hosts，也不会在指纹变化时自动替换。遇到轮换需先向管理员核实，本版未提供图形化重置信任入口。

## 验收

在仓库根目录执行以下命令。

```sh
cargo fmt --all -- --check
cargo test --workspace --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -A clippy::pedantic -D warnings
```

启用全部功能的测试套件在本机通过 34 项。原生凭据测试默认跳过，按下方命令单独执行，使用随机测试条目并在测试结束时删除。

```sh
cargo test --locked -p ferry-store native_credential_round_trip -- --ignored
```

| 验收层次 | 本次结果 |
| --- | --- |
| 目录选择 | 3 项通过，覆盖根目录与路径层级、含空格的中文目录，以及 GPUI 模拟的系统文件夹窗口选择和取消 |
| 共享模型 | 11 项通过，覆盖身份选项、Host 匹配、路径边界、八进制权限、配置导入、并发上限、去重、离线等待、暂停恢复、重试 |
| 存储 | 2 项 SQLite 测试通过，覆盖旧版配置和主机指纹。另有 1 项独立的 macOS 钥匙串写入、读回和删除测试通过 |
| SSH 认证 | 2 项单元测试和 10 项隔离集成测试通过。覆盖 Agent 实际签名、指定身份过滤、禁用 Agent、加密默认私钥、多身份配置、交互式认证、多轮 MFA、取消、批处理、凭据隔离与延迟读取 |
| 文件传输 | 5 项通过，覆盖同大小内容差异、空目录、续传、损坏和冲突保护、链接跳过及编辑冲突 |
| 本地 SSH 与 SFTP 集成 | 1 项流程通过。临时密钥、127.0.0.1 随机端口、russh 服务端与系统 OpenSSH sftp-server，覆盖主机指纹拒绝、密码、导入无 IdentityFile 的配置后通过默认密钥免密登录、经跳板的私钥认证、并发分发、暂停和恢复、编辑、权限、重命名、删除、跨会话复制、同步下载、混选文件与嵌套目录双向传输、未勾选项排除 |
| 原生界面 | 隐藏 GPUI 窗口完成明暗渲染和输入回放，检查标签切换、逐项勾选、全选和取消、筛选结果勾选、会话隔离、远程目录弹窗取消、主题、命令搜索、⌘N、暂停按钮、拖拽路由、认证弹窗按序提交、并发主机提示和 Esc 取消。拖拽使用离线样例，验证事件到达传输控制器 |
| 打包 | Apple Silicon Release 构建、本地签名校验和临时用户目录启动通过，SQLite 两张表初始化成功 |

真实网络测试尚需用户环境验证。两条会话使用同一台 Mac 的隔离服务，未对实际 GPU 集群、大文件跨网断线或不同厂商 SFTP 服务端作兼容性承诺。集成测试需本机可用的 ssh-agent、ssh-keygen、sftp-server 和回环端口。

### 重现原生预览

```sh
mkdir -p target/ferry-preview
FERRY_UI_CHECK=1 FERRY_PREVIEW_DIR="$PWD/target/ferry-preview" cargo run --locked --features preview
```

检查输出中的 `FERRY_UI_CHECK passed`。输入回放以 1320 × 824 逻辑像素的预览窗口为基准，使用内存数据库，隐藏窗口完成后退出。正常使用请执行 `cargo run --locked`。
