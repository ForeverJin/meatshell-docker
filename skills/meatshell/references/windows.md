# Windows

普通 run_command 不加 cwd、env、shell 时沿用 SSH 默认 Shell。run_script 自动选择 Windows PowerShell，明确区分 powershell、pwsh 和 cmd。只有探测到 pwsh 才选择它。PowerShell 用 LiteralPath 处理含空格、方括号的路径。JSON 里的反斜杠要转义。

只读示例可用 run_script 执行 `Get-Location; Get-Date -Format o`。调用原生程序后检查 $LASTEXITCODE。遇到输出乱码先核对 code_page。默认 UTF-8 解码失败时尝试 GBK，必要时给原生命令传 encoding。无需修改系统默认代码页。

CMD 包装会在临时目录创建并清理批处理文件。长脚本超出命令行长度时，在授权目录上传脚本并按路径调用。后台任务依赖 Windows PowerShell 与本地 CIM 进程创建权限。受限环境中将错误报告给用户，不调整系统策略。
