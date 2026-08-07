# 14 — 候选持有正式产品型号归属

**What to build:** 将产品型号归属的权威来源从报告模板迁移到模板候选，使每个工作表候选独立记录其确认的产品型号；报告模板只通过候选关联，不再直接保存产品型号。

**Blocked by:** None — can start immediately

**Status:** completed

- [x] `template_candidates` 能保存可为空的正式 `product_model_id`，并保留 Sheet 名作为独立的产品型号提示
- [x] `report_templates` 不再保存 `product_model_id`，其相关索引、约束和外键被安全移除
- [x] 候选与产品型号、候选与报告模板的外键关系及删除行为符合生命周期要求
- [x] 已有数据有明确迁移策略：能关联到候选的产品型号被回填，无法关联的数据不会静默丢失
- [x] Postgres 与内存仓储返回一致的候选归属模型
- [x] 数据库迁移和仓储测试覆盖空归属、已确认归属、重复产品型号和删除关联
