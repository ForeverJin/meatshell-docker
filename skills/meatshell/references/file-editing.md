# 文件编辑

1. 从明确的目标目录开始，先按 pattern 文件名通配符缩小范围，再用 query 搜索区分大小写的普通文本。检查 skipped 和 truncated。内容搜索最多检查 256 个候选文件。
2. 用 start_line、end_line 和 line_numbers 定位，上下界从 1 起且包含端点。替换文本不含显示行号。字节窗口与按行读取分开请求。整文件读取和编辑原文件上限 512 KiB。
3. 用 edit_remote_text_file 提交 old_text、new_text 与 expected_matches，默认恰好匹配一次。多处关联改动可用 apply_remote_patch，指定 path 和一个文件的统一 Diff，保留精确上下文和行号。
4. 先 dry_run=true 检查 diff，应用时传 expected_sha256 为预览中的 original_sha256。冲突时重新读取。默认保留 .bak，已有备份会阻止写入。不要擅自删除旧备份。
5. 再读文件并比对 sha256，运行目标程序的配置检查。SFTP 连续重命名有短暂切换窗口，遇到断线先检查原路径和备份。精确文本替换自行保持 CRLF。
