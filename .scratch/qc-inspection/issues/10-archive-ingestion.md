# 10 — 报告归档批次上传与 OCR

**What to build:** 用户上传一组已经盖章的报告图片或 PDF，系统异步逐页处理。每页恰好是一种产品型号的一份报告；现有 OCR 服务只建议产品型号，检验日期从上传文件名中的 `YYYYMMDD` 获取。OCR 与日期都是建议，整批确认前可以人工修正或排除页面。

**Blocked by:** 03 — RustFS 文件存储与 Postgres 异步任务基础

**Status:** ready-for-agent

- [ ] 批次支持一个 PDF 或一次上传多张 JPEG/PNG，总大小不超过 100 MB、总页数/图片数不超过 200
- [ ] 上传原件保存到 `archive-batches/`，立即返回异步任务标识；处理中、失败、待确认状态可查询，失败可幂等重试
- [ ] PDF 每页渲染为 PNG 仅供 OCR，最终归档仍提取原始 PDF 页面；JPEG/PNG 直接 OCR，最终封装为单页 PDF
- [ ] OCR 通过必填 `OCR_BASE_URL` 调用 `POST /v1/ocr/parse`，multipart `app=aqqc`，`file` 为图片
- [ ] 默认 `region` 为页面顶部三分之一：`x=0, y=0, width=图片宽度, height=图片高度/3`
- [ ] 正确处理 OCR 的 400 `empty_file`/`invalid_input`、415 `unsupported_media_type` 和 500 `ocr_failed`，保存 `request_id` 与可诊断错误
- [ ] 从响应 OCR 行文本中按产品型号规范化规则匹配现有型号；仅有一个匹配时给出建议，零个或多个匹配时保持未确定，不做模糊自动归档
- [ ] PDF 所有页面共用 PDF 文件名日期；多张图片分别使用各自文件名日期；解析失败时保持待补充
- [ ] 确认草稿允许修改型号和日期；未知型号可同时选择客户后创建，不知道客户时不能归档
- [ ] 空白、重复、模糊等页面可排除并记录原因；同批次两页确认成相同型号与日期时阻止确认
- [ ] 只有批次完成后才开始 30 天原始文件保留期；处理中、失败或待确认批次不自动删除
