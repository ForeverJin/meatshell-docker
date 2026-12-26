# 任务与错误恢复

list_jobs 返回缓存。用 poll_job 刷新具体任务。running 时按任务时长逐步增加轮询间隔。read_job_output 首次传 offset=0，后续原样传回 next_offset，按字节计数。仅需最近日志时改用 tail_lines。结束后再读取一次剩余输出。

断线后重连同一会话，用 list_jobs 找回任务。unknown 可能表示进程身份无法核实或日志被清理。先检查目标产物和远端状态。停止任务只针对用户要求或本次操作需要结束的已核对任务。exited 时检查 exit_code，stopped 与成功结束含义不同。

发现 PERMISSION_DENIED 时报告具体缺少的能力。CONFLICT 时重新读取目标。遇到 TIMEOUT、网络中断或 execution_state 为 unknown 时，先做只读检查。不要把工具返回成功等同于命令执行成功。
