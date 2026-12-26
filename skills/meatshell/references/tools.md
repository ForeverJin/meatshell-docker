# 工具选择

| 任务 | 调用 |
| --- | --- |
| 会话与环境 | list_sessions、get_session、get_capabilities、test_connection、get_system_info |
| 短命令 | run_command、run_commands、run_script |
| 长任务 | start_job、list_jobs、poll_job、read_job_output、stop_job |
| 浏览与定位 | list_remote_files、search_remote_files、search_remote_content、read_remote_text_file |
| 编辑与传输 | edit_remote_text_file、apply_remote_patch、write_remote_text_file、remote_file_op、upload_file、download_file |
| 导入 | import_sessions 默认预览，确认来源和授权后再应用 |

工具名可能带客户端前缀。命令默认 30 秒，最多 300 秒。批量最多 64 条，默认遇错停止。客户端和令牌时限仍可能提前终止整个请求。建议先用几 KB 输出做定向检查。

上传和下载使用 MCP 服务端可访问的路径。Docker 中先核对实际挂载，避免把客户端桌面路径传给容器。小段新文本可以直接用 write_remote_text_file。大文件需要双方可用的交换目录。
