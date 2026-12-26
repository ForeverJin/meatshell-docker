# MeatShell 1.0.0 独立验收报告

**建议暂缓发布。** 基线回归全部通过，但两轮补充测试都复现了终端数据完整性问题。本机 Windows 工作树还存在容器入口换行符问题。下列优先级是审查建议。

## 建议发布前修复

### P1 · 中文跨读取乱码

在 Bash 终端异步执行 `printf '\344'; sleep .6; printf '\270\255'`。在休眠期间读一次，命令结束后再读一次。两次输出应合并为“中”，实际为“�”和“腑”，退出码为 0。仅分 SSH 包、最后一次读取的用例无法覆盖此问题。

src/automation/impls/terminal.rs:170–172、316–327 每次取走全部字节。src/ssh/impls/ssh.rs:1622 起的解码逻辑会对不完整的 UTF-8 尝试 GBK。建议每个流分别保存不完整尾字节，结束时再收尾。补测 stdout、stderr、GBK、截断和 EOF。

### P1 · 上一条异步输出并入下一条结果

在同一个终端用 wait=false 执行 `printf OLD`，等 400 毫秒，不读取，随后同步执行 `printf NEW`。第二条返回 OLDNEW，退出码只对应第二条。按单命令解析结果的客户端可能据此做出错误判断。

terminal.rs:259–271 重置执行状态但继续沿用已有输出，316–327 统一取走。建议有未读结果时要求先读取，或按命令保存独立结果。避免直接清空旧数据。验收应确保两条输出各可取回且不重复。

### P1 · Windows 检出后入口脚本无法启动

git ls-files --eol 显示 docker/entrypoint.sh 在 Git 中为 LF，在当前工作树为 CRLF。Dockerfile 直接复制并授权执行。容器内对工作树副本 chmod 后直接运行返回 127。仅将入口脚本改为 LF，并配合临时配置及 Release 程序启动后，健康检查返回 HTTP 200。此问题取决于检出方式，未判定所有 Linux 构建都会失败。

建议在 .gitattributes 指定 `docker/entrypoint.sh text eol=lf`，重新检出后用原始 Dockerfile 验证。此次对照只在隔离容器内进行。

### P2 · 异步超时原因丢失

wait=false 执行 sleep 4，超时设置为 1 秒，1.4 秒后读取仅得 TERMINAL_DISCONNECTED，与 Shell 异常退出后的重读相同。terminal.rs:497–504 只有等待方存在时才返回 timed_out。建议保留一次可读取的终态与超时原因。

## 实测记录

| 测试 | 结果 |
| --- | --- |
| Release 单元测试 | 234 通过，0 失败，0 忽略 |
| Release 构建 | 成功，Cargo 提示未使用的 vt100 依赖 |
| Linux agent_e2e.py 原版 | 退出 0，覆盖共享和独立执行、PTY、超时、权限撤销、连接复用、GBK 文件编辑、补丁和任务恢复 |
| HTTP 2025-06-18、2025-11-25 | 两轮退出 0，均断言 29 个工具，覆盖身份隔离、取消、上传中断、令牌过期与会话删除 |
| 关闭连接池 | MEATSHELL_POOL_IDLE_SECONDS=0 后两次 SSH 连接标识不同 |
| 断线和关闭 | Shell 被强制终止时状态 disconnected；exit 7 保留退出码；主动关闭运行中的终端后再读返回 TERMINAL_DISCONNECTED |

Release 二进制 SHA-256 为 `f101c6fb23ab4f121889e90ce4918fc61ea3293651a21a816022513fb4bcdd17`。

证据包内 native.py 从仓库根目录执行。linux_probe.py 基于上游 agent_e2e.py，在配置好的 Linux 回环测试环境以非特权用户执行，MS_BIN 指向 Release 绝对路径。探针只打印额外观察值，需核对 UTF8 和 NEXT，不能以退出码代替判断。首轮临时探针插入了额外连接，干扰原连接复用断言；移至断言之后复测，原套件单独运行也通过。
## 复测环境和范围

- 基线为 main 的 ba559c6，源码以只读方式挂载，实际编译、测试均在临时容器副本中执行。未切换生产部署，未修改仓库或 V1_PROGRESS.md。
- Linux 使用 Docker Desktop、Debian Bookworm、rustc 1.100.1、OpenSSH 和独立非特权测试用户。依次执行 cargo test --release --locked -j 6 和 cargo build --release --locked -j 6。测试二进制和发布二进制按各自 Cargo 配置构建。
- Windows 本机使用 Python 从 src/automation/impls/terminal.rs 提取并展开命令模板，经重定向标准输入驱动 cmd.exe、Windows PowerShell 和 pwsh。复现 prompt、chcp、ErrorActionPreference 和 UTF-8 输出初始化。此项验证 Shell 协议，未经过 Windows SSH 服务端或完整 Rust 客户端。
- 默认和 proxy 两种 Compose 配置解析通过。未构建正式镜像、部署、切换或回滚。未验证真实跨机网络中断、长时负载及外部 TLS 代理。

## Windows 结果

CMD 的普通输出、刻意保留首个空行、空输出均能在剥离一组提示符 CRLF 后得到预期值。外部命令退出 7 被正确保留。此测试只覆盖一次读取完整输出的情形。terminal.rs:316–325 每次读取都剥离开头的 CRLF，若后续分片恰好以业务空行开始，则可能误删。建议仅在每条命令开始时处理一次，补充跨读取测试。

PowerShell 与 pwsh 对单独的外部退出 7、Write-Error、正常输出分别报告 7、1、0。Windows PowerShell 另测 throw 和不存在路径，均返回 1。早期未初始化错误偏好的探针结果已排除。

两种 PowerShell 执行 `cmd /c exit 7; Write-Output ok` 都打印 ok 并报告 7。terminal.rs:21–23 使用最后的外部程序退出码，批处理在 450 行附近依据非零值判定失败。若启用 stop_on_error，后续命令可能被跳过。建议明确约定按最后外部进程还是最后语句判定成功，并锁定测试。

## 代码审查补充

- src/ssh/impls/pool.rs 的连接复用键覆盖调用者、会话、跳板和 known_hosts。终端每次操作会重新核对路由。terminal.rs:580–620 在完成 SSH 和 Shell 初始化后才检查数量限额，已满时仍会建立多余连接。建议在初始化前预留名额，失败或取消时归还，并保留并发上限测试。
- README.md:84、README.en.md:91 和 docs/REMOTE_MCP.md:378–380 仍是 0.9.0 的 24 工具说明。发布前应统一两种传输方式的工具清单与 Skill 示例。


## 仓库复现方法

在包含本报告的独立测试副本中（业务代码基线 ba559c6），从仓库根目录运行。Windows 需安装 Python 3.10+、Windows PowerShell 和 pwsh。Linux 依赖见 [V1 进度](V1_PROGRESS.md)。下方补丁仅向测试脚本添加观察项，先跑原版再应用。证据包中的 linux_probe.py 对应应用补丁后的脚本。

~~~powershell
python -X utf8 tests/acceptance/native.py
~~~

~~~sh
export MS_BIN="$PWD/target/release/meatshell"
python3 tests/agent_e2e.py
git apply tests/acceptance/linux.patch
python3 tests/agent_e2e.py
git apply -R tests/acceptance/linux.patch
~~~
