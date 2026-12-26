# MeatShell Agent Skill

服务端提供 24 个 MCP 工具。Skill 安装在运行 Agent 的客户端，提供工作流和故障处理指导。它不包含密码、令牌或服务器地址，也不会自动建立 MCP 连接。先按 [远程 MCP 配置](../docs/REMOTE_MCP.md) 连接服务，确认客户端可以调用 `list_sessions`。

## 从仓库安装

选择实际使用的客户端。在仓库根目录运行对应命令。以下命令只创建新安装，已存在同名目录时请先比较本地改动。

### Codex

```sh
dest="${CODEX_HOME:-$HOME/.codex}/skills"
mkdir -p "$dest" && test ! -e "$dest/meatshell" && cp -R skills/meatshell "$dest/"
```

重新打开 Codex 会话，用 `$meatshell` 指定此 Skill。[Codex Skills](https://developers.openai.com/codex/skills/)

### Claude Code

```sh
dest="$HOME/.claude/skills"
mkdir -p "$dest" && test ! -e "$dest/meatshell" && cp -R skills/meatshell "$dest/"
```

在新会话中输入 `/meatshell`。单项目安装可用项目内的 `.claude/skills/`。[Claude Code Skills](https://code.claude.com/docs/en/skills)

### ZIP 安装

也可以把独立 ZIP 解压到以上任选一个客户端的 skills 目录，确认最终路径为 `skills/meatshell/SKILL.md`。Windows 使用用户主目录下对应的目录。无需复制整个项目。

在仓库根目录打包并校验：

```sh
mkdir -p out
(cd skills && zip -qr ../out/meatshell-skill-0.9.0.zip meatshell)
unzip -t out/meatshell-skill-0.9.0.zip
```

首次验证可要求 Agent “只读检查已授权会话的操作系统和可用权限，不执行任何变更”。客户端工具列表仍是旧版本时，断开并重新连接 MCP。容器重启不会替客户端安装或更新 Skill。
