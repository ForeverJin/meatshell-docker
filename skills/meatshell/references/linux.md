# Linux 和 NAS

默认脚本使用 sh。需要数组、source 或 pipefail 时先检查 Bash 是否存在，明确指定 shell。独立执行的命令不能沿用前一个命令的 cd。用 cwd 设置起点，用 env 传普通变量，避免把秘密写入命令、任务名或日志。

NAS 可能只有 BusyBox。先核实工具和进程管理方式，避免假设有 systemd、GNU 参数或 sudo。检查磁盘时同时确认实际挂载路径、空间与 inode。远端临时目录的日志可能被系统清理。
