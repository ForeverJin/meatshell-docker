# Docker Compose

先确认 Docker 所在主机、项目目录、项目名、Compose 文件和启用的 profile。用 docker compose ps 与 docker compose config --services 核对服务，不要输出可能包含密钥的完整展开配置。检查数据挂载、镜像 ID 和端口。

只更新本次目标服务，先构建再切换。依赖无需变动时可以选择 --no-deps。避免 down -v、全局清理或重建其他项目。健康检查通过后再验证对外访问路径。若正在升级提供当前 MCP 连接的服务，切换前确保有独立管理通道，防止失去恢复能力。
