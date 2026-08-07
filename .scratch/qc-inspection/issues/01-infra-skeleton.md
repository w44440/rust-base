# 01 — 基础设施骨架

**What to build:** Rust/axum 后端、Postgres、Logto JWT 认证、OTLP 遥测、健康检查、Docker Compose 与 CI 基础设施。所有业务接口只要求有效身份，不设计管理员、测量人员或归档人员等业务角色。

**Blocked by:** None

**Status:** completed

- [x] Docker Compose 可启动后端与 Postgres，健康检查同时验证服务与数据库
- [x] 除健康检查外的 API 均验证 Logto JWT，未配置认证时默认拒绝请求
- [x] 日志与追踪支持通过 OTLP 导出，进程退出前冲刷遥测数据
- [x] CI 执行格式、静态检查、测试与 release 构建，Docker 镜像可构建
- [x] 所有已认证用户拥有相同业务权限，不实现角色授权
