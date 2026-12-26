# MeatShell v1.0.0 开发进度

本次提交保存开发现场。Cargo 和 Compose 默认版本已改为 1.0.0，当前部署仍为 0.9.0。尚未构建或部署 1.0.0 正式镜像。

## 已实现

- 本次一并收录此前尚未提交的命令、后台任务、SFTP、Windows 中文解码、Agent 工具和配套 Skill 修改。0.9.0 的 24 个工具扩展至 29 个。
- `run_commands` 默认保持 `execution_mode=isolated`。选择 `shared` 可在同一批次保留工作目录、变量和环境。支持 `return_cwd`、单步和整批超时、整批输出上限及逐条耗时。共享 Shell 失效时停止后续命令。
- 新增 `open_terminal`、`terminal_exec`、`terminal_write`、`terminal_read`、`close_terminal`。同一 MCP 服务进程内可跨请求保留状态。交互输入使用 `wait=false`，POSIX 可选 PTY。终端默认空闲 600 秒后释放，每位调用者最多 5 个，全局最多 32 个。进程重启后终端失效。
- SSH 连接池按调用者、会话、跳板配置和主机信任记录区分连接。命令和常用 SFTP 操作可以复用连接，上传和下载仍使用独立传输任务。默认空闲 300 秒，设置 `MEATSHELL_POOL_IDLE_SECONDS=0` 可关闭复用。

## 已验证

- Rust 单元测试 234 项通过。Linux 回环 SSH 测试覆盖共享及独立执行、跨命令和 SFTP 操作的连接复用、交互输入、PTY、输出限制、超时、权限撤销和空闲回收。
- HTTP 回归测试覆盖 MCP 2025-06-18 和 2025-11-25。后者还验证了另一个 OAuth 用户无法读取或关闭已有终端。
- Windows 真机已验证 PowerShell 和 CMD 共享批量执行、跨调用变量、目录切换与中文输出。此后调整了 CMD 空行处理，待用最终构建复测。

## 发布前待办

1. 继续检查终端增量读取时的中文分包、异步输出边界、取消与断线行为。复测 Windows CMD 空行处理及 PowerShell 退出码。
2. 将中英文 README、远程 MCP 文档和 Skill 示例更新为 29 个工具，补充执行模式选择、终端清理及连接池配置，重新校验并打包 Skill。
3. 构建 Release，在正式二进制上重跑单元、Linux、HTTP 和 Windows 测试。验证候选容器后再切换部署并检查回滚路径。

## 本地复测

在仓库根目录执行。Linux 集成测试需要 OpenSSH 服务端和非特权用户。HTTP 测试需要 Python cryptography、paramiko。

```sh
cargo test --locked
cargo build --locked
python3 tests/agent_e2e.py
python3 tests/remote_mcp_e2e.py --exe target/debug/meatshell
python3 tests/remote_mcp_e2e.py --exe target/debug/meatshell --protocol-version 2025-11-25
```
