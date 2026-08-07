use sqlx::{PgPool, Row};

use super::{
    CandidateStatus, Customer, DetectionItem, DetectionItemInput, ItemType, ParseSuggestionStatus,
    ProductModel, Repo, RepoError, RepoResult, TemplateCandidate, TemplateFile,
    TemplateParseSuggestion, TemplateStatus, TemplateVersion, TemplateWorkbook, validate_item,
};

fn item_type_name(value: ItemType) -> &'static str {
    match value {
        ItemType::Automatic => "automatic",
        ItemType::RecordOnly => "record_only",
    }
}

fn parse_item_type(value: String) -> ItemType {
    match value.as_str() {
        "automatic" => ItemType::Automatic,
        _ => ItemType::RecordOnly,
    }
}

fn parse_candidate_status(value: String) -> CandidateStatus {
    match value.as_str() {
        "processing" => CandidateStatus::Processing,
        "completed" => CandidateStatus::Completed,
        "failed" => CandidateStatus::Failed,
        _ => CandidateStatus::Pending,
    }
}

/// Postgres 持久化实现。
pub struct PgRepo {
    pool: PgPool,
}

impl From<sqlx::Error> for RepoError {
    fn from(e: sqlx::Error) -> Self {
        RepoError::Other(anyhow::Error::new(e))
    }
}

impl PgRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    fn normalize_model_name(name: &str) -> Option<(String, String)> {
        let display = name.split_whitespace().collect::<Vec<_>>().join(" ");
        (!display.is_empty()).then(|| (display.clone(), display.to_lowercase()))
    }

    fn row_to_customer(row: &sqlx::postgres::PgRow) -> Customer {
        Customer {
            id: row.get("id"),
            name: row.get("name"),
            created_at: row.get("created_at"),
        }
    }

    fn row_to_template(row: &sqlx::postgres::PgRow) -> TemplateVersion {
        TemplateVersion {
            id: row.get("id"),
            customer_id: row.get("customer_id"),
            product_model_id: row.get("product_model_id"),
            product_model: row.get("product_model"),
            version: row.get("version"),
            status: row.get("status"),
            filename: row.get("filename"),
            created_at: row.get("created_at"),
        }
    }
}

/// 数据库约束错误 → 冲突语义；其余原样转发。
fn map_db_error(e: sqlx::Error, conflict_msg: String) -> RepoError {
    match e {
        sqlx::Error::Database(db) if db.constraint().is_some() => RepoError::conflict(conflict_msg),
        other => RepoError::Other(anyhow::Error::new(other)),
    }
}

/// 外键违反（23503）→ 未找到；唯一约束（23505）→ 冲突；其余转发。
fn map_db_error_with_foreign_key(
    e: sqlx::Error,
    not_found_msg: String,
    conflict_msg: String,
) -> RepoError {
    match e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23503") => {
            RepoError::not_found(not_found_msg)
        }
        sqlx::Error::Database(db) if db.constraint().is_some() => RepoError::conflict(conflict_msg),
        other => RepoError::Other(anyhow::Error::new(other)),
    }
}

#[async_trait::async_trait]
impl Repo for PgRepo {
    async fn list_customers(&self) -> RepoResult<Vec<Customer>> {
        let rows = sqlx::query("SELECT id, name, created_at FROM customers ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(Self::row_to_customer).collect())
    }

    async fn create_customer(&self, name: &str) -> RepoResult<Customer> {
        let name = name.trim();
        if name.is_empty() {
            return Err(RepoError::conflict("客户名称不能为空"));
        }
        let row = sqlx::query(
            "INSERT INTO customers (name) VALUES ($1)
             RETURNING id, name, created_at",
        )
        .bind(name)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| map_db_error(e, format!("客户 {name:?} 已存在")))?;
        Ok(Self::row_to_customer(&row))
    }

    async fn rename_customer(&self, id: i64, name: &str) -> RepoResult<Customer> {
        let name = name.trim();
        if name.is_empty() {
            return Err(RepoError::conflict("客户名称不能为空"));
        }
        let row = sqlx::query(
            "UPDATE customers SET name = $1 WHERE id = $2
             RETURNING id, name, created_at",
        )
        .bind(name)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_db_error(e, format!("客户 {name:?} 已存在")))?
        .ok_or_else(|| RepoError::not_found(format!("客户 {id}")))?;
        Ok(Self::row_to_customer(&row))
    }

    async fn delete_customer(&self, id: i64) -> RepoResult<()> {
        let result = sqlx::query("DELETE FROM customers WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| map_db_error(e, format!("客户 {id} 名下仍有模板，不能删除")))?;
        if result.rows_affected() == 0 {
            return Err(RepoError::not_found(format!("客户 {id}")));
        }
        Ok(())
    }

    async fn upload_template(
        &self,
        customer_id: i64,
        file: &TemplateFile,
    ) -> RepoResult<TemplateVersion> {
        let mut tx = self.pool.begin().await?;
        let id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO report_templates
               (customer_id, status, filename, object_key, media_type, size_bytes, checksum_sha256)
             VALUES ($1, 'pending', $2, $3, $4, $5, $6)
             RETURNING id",
        )
        .bind(customer_id)
        .bind(&file.filename)
        .bind(&file.object_key)
        .bind(&file.media_type)
        .bind(file.size_bytes)
        .bind(&file.checksum_sha256)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            map_db_error_with_foreign_key(
                e,
                format!("客户 {customer_id}"),
                "模板对象键冲突，请重试".to_string(),
            )
        })?;
        let workbook_id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO template_workbooks
             (customer_id, filename, media_type, size_bytes, checksum_sha256, object_key)
             VALUES ($1,$2,$3,$4,$5,$6) RETURNING id",
        )
        .bind(customer_id)
        .bind(&file.filename)
        .bind(&file.media_type)
        .bind(file.size_bytes)
        .bind(&file.checksum_sha256)
        .bind(format!("legacy://template/{id}"))
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO template_candidates
             (workbook_id, customer_id, sheet_name, ordinal, status,
              product_model_hint, product_model_id, template_id, filename,
              media_type, size_bytes, checksum_sha256, object_key)
             VALUES ($1,$2,'Legacy',0,'completed',NULL,NULL,$3,$4,$5,$6,$7,$8)",
        )
        .bind(workbook_id)
        .bind(customer_id)
        .bind(id)
        .bind(&file.filename)
        .bind(&file.media_type)
        .bind(file.size_bytes)
        .bind(&file.checksum_sha256)
        .bind(&file.object_key)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(self.get_template(id).await?.expect("刚插入的模板"))
    }

    async fn list_versions(&self, customer_id: i64) -> RepoResult<Vec<TemplateVersion>> {
        let customer_exists =
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM customers WHERE id = $1)")
                .bind(customer_id)
                .fetch_one(&self.pool)
                .await?;
        if !customer_exists {
            return Err(RepoError::not_found(format!("客户 {customer_id}")));
        }
        let rows = sqlx::query(
            "SELECT
               t.id, t.customer_id, c.product_model_id, pm.name AS product_model, t.version, t.status,
               t.filename, t.created_at
             FROM report_templates t
             LEFT JOIN template_candidates c ON c.template_id = t.id
             LEFT JOIN product_models pm ON pm.id = c.product_model_id
             WHERE t.customer_id = $1
             ORDER BY t.version",
        )
        .bind(customer_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(Self::row_to_template).collect())
    }

    async fn list_product_models(&self, search: Option<&str>) -> RepoResult<Vec<ProductModel>> {
        let search = search
            .and_then(Self::normalize_model_name)
            .map(|(_, key)| key);
        let rows = sqlx::query(
            "SELECT id, customer_id, name FROM product_models
             WHERE ($1::text IS NULL OR normalized_name LIKE '%' || $1 || '%')
             ORDER BY id",
        )
        .bind(search)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|row| ProductModel {
                id: row.get("id"),
                customer_id: row.get("customer_id"),
                name: row.get("name"),
            })
            .collect())
    }

    async fn get_template(&self, id: i64) -> RepoResult<Option<TemplateVersion>> {
        let row = sqlx::query(
            "SELECT
               t.id, t.customer_id, c.product_model_id, pm.name AS product_model, t.version, t.status,
               t.filename, t.created_at
             FROM report_templates t
             LEFT JOIN template_candidates c ON c.template_id = t.id
             LEFT JOIN product_models pm ON pm.id = c.product_model_id
             WHERE t.id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| Self::row_to_template(&r)))
    }

    async fn set_product_model(&self, template_id: i64, name: &str) -> RepoResult<TemplateVersion> {
        let candidate_id =
            sqlx::query_scalar::<_, i64>("SELECT id FROM template_candidates WHERE template_id=$1")
                .bind(template_id)
                .fetch_optional(&self.pool)
                .await?
                .ok_or_else(|| RepoError::conflict("模板没有关联候选，必须通过候选确认产品型号"))?;
        self.confirm_candidate(candidate_id, name).await
    }

    async fn activate(&self, template_id: i64) -> RepoResult<TemplateVersion> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT t.customer_id, t.status, c.product_model_id
             FROM report_templates t LEFT JOIN template_candidates c ON c.template_id=t.id
             WHERE t.id=$1 FOR UPDATE OF t",
        )
        .bind(template_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        let status: TemplateStatus = row.get("status");
        if status != TemplateStatus::Pending {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 不是待确认状态"
            )));
        }
        let model_id: Option<i64> = row.get("product_model_id");
        let Some(model_id) = model_id else {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 尚未确认产品型号，不能生效"
            )));
        };
        let has_items: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM template_items WHERE template_id=$1)")
                .bind(template_id)
                .fetch_one(&mut *tx)
                .await?;
        if !has_items {
            return Err(RepoError::conflict("模板至少需要一个检测项才能生效"));
        }
        sqlx::query(
            "UPDATE report_templates t SET status='superseded'
             FROM template_candidates c
             WHERE c.template_id=t.id AND c.product_model_id=$1 AND t.status='active'",
        )
        .bind(model_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE report_templates SET status='active' WHERE id=$1")
            .bind(template_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(self.get_template(template_id).await?.expect("刚更新过"))
    }

    async fn template_file(&self, id: i64) -> RepoResult<Option<TemplateFile>> {
        let row = sqlx::query(
            "SELECT object_key, filename, media_type, size_bytes, checksum_sha256
             FROM report_templates WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|r| {
            let object_key: Option<String> = r.get("object_key");
            object_key
                .map(|object_key| TemplateFile {
                    object_key,
                    filename: r.get("filename"),
                    media_type: r.get("media_type"),
                    size_bytes: r.get("size_bytes"),
                    checksum_sha256: r.get("checksum_sha256"),
                })
                .ok_or_else(|| {
                    RepoError::Other(anyhow::anyhow!("模板 {id} 缺少对象键，启动数据迁移未完成"))
                })
        })
        .transpose()
    }

    async fn list_items(&self, template_id: i64) -> RepoResult<Vec<DetectionItem>> {
        let rows = sqlx::query("SELECT id, template_id, name, unit, measuring_tool, value_type, lower_bound, upper_bound, standard_text, sheet_name, cell_reference FROM template_items WHERE template_id = $1 ORDER BY id")
            .bind(template_id).fetch_all(&self.pool).await?;
        Ok(rows
            .iter()
            .map(|r| DetectionItem {
                id: r.get("id"),
                template_id: r.get("template_id"),
                name: r.get("name"),
                unit: r.get("unit"),
                measuring_tool: r.get("measuring_tool"),
                value_type: parse_item_type(r.get("value_type")),
                lower_bound: r.get("lower_bound"),
                upper_bound: r.get("upper_bound"),
                standard_text: r.get("standard_text"),
                sheet_name: r.get("sheet_name"),
                cell_reference: r.get("cell_reference"),
            })
            .collect())
    }

    async fn create_item(
        &self,
        template_id: i64,
        item: &DetectionItemInput,
    ) -> RepoResult<DetectionItem> {
        validate_item(item)?;
        let row = sqlx::query("INSERT INTO template_items (template_id, name, unit, measuring_tool, value_type, lower_bound, upper_bound, standard_text, sheet_name, cell_reference) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10 WHERE EXISTS (SELECT 1 FROM report_templates WHERE id=$1 AND status IN ('pending','active')) RETURNING id, template_id, name, unit, measuring_tool, value_type, lower_bound, upper_bound, standard_text, sheet_name, cell_reference")
            .bind(template_id).bind(&item.name).bind(&item.unit).bind(&item.measuring_tool).bind(item_type_name(item.value_type)).bind(&item.lower_bound).bind(&item.upper_bound).bind(&item.standard_text).bind(&item.sheet_name).bind(&item.cell_reference).fetch_optional(&self.pool).await
            .map_err(|e| map_db_error(e, "目标单元格已被其他检测项使用".to_string()))?.ok_or_else(|| RepoError::conflict("模板不存在或已锁定"))?;
        Ok(DetectionItem {
            id: row.get("id"),
            template_id: row.get("template_id"),
            name: row.get("name"),
            unit: row.get("unit"),
            measuring_tool: row.get("measuring_tool"),
            value_type: parse_item_type(row.get("value_type")),
            lower_bound: row.get("lower_bound"),
            upper_bound: row.get("upper_bound"),
            standard_text: row.get("standard_text"),
            sheet_name: row.get("sheet_name"),
            cell_reference: row.get("cell_reference"),
        })
    }

    async fn update_item(&self, id: i64, item: &DetectionItemInput) -> RepoResult<DetectionItem> {
        validate_item(item)?;
        let row = sqlx::query("UPDATE template_items i SET name=$1,unit=$2,measuring_tool=$3,value_type=$4,lower_bound=$5,upper_bound=$6,standard_text=$7,sheet_name=$8,cell_reference=$9 FROM report_templates t WHERE i.id=$10 AND i.template_id=t.id AND t.status IN ('pending','active') RETURNING i.id,i.template_id,i.name,i.unit,i.measuring_tool,i.value_type,i.lower_bound,i.upper_bound,i.standard_text,i.sheet_name,i.cell_reference")
            .bind(&item.name).bind(&item.unit).bind(&item.measuring_tool).bind(item_type_name(item.value_type)).bind(&item.lower_bound).bind(&item.upper_bound).bind(&item.standard_text).bind(&item.sheet_name).bind(&item.cell_reference).bind(id).fetch_optional(&self.pool).await
            .map_err(|e| map_db_error(e, "目标单元格已被其他检测项使用".to_string()))?.ok_or_else(|| RepoError::not_found(format!("检测项 {id}")))?;
        Ok(DetectionItem {
            id: row.get("id"),
            template_id: row.get("template_id"),
            name: row.get("name"),
            unit: row.get("unit"),
            measuring_tool: row.get("measuring_tool"),
            value_type: parse_item_type(row.get("value_type")),
            lower_bound: row.get("lower_bound"),
            upper_bound: row.get("upper_bound"),
            standard_text: row.get("standard_text"),
            sheet_name: row.get("sheet_name"),
            cell_reference: row.get("cell_reference"),
        })
    }

    async fn delete_item(&self, id: i64) -> RepoResult<()> {
        let result = sqlx::query("DELETE FROM template_items i USING report_templates t WHERE i.id=$1 AND i.template_id=t.id AND t.status IN ('pending','active')").bind(id).execute(&self.pool).await?;
        if result.rows_affected() == 0 {
            return Err(RepoError::not_found(format!("检测项 {id}")));
        }
        Ok(())
    }

    async fn save_parse_suggestion(
        &self,
        template_id: i64,
        _product_model: Option<&str>,
        items: &[DetectionItemInput],
        source_text: Option<&str>,
    ) -> RepoResult<()> {
        for item in items {
            validate_item(item)?;
        }
        let items = serde_json::to_value(items).map_err(anyhow::Error::from)?;
        sqlx::query(
            "INSERT INTO template_parse_suggestions
             (template_id, status, product_model, items, source_text, error)
             VALUES ($1, 'completed', NULL, $2, $3, NULL)
             ON CONFLICT (template_id) DO UPDATE SET status='completed', product_model=NULL,
             items=$2, source_text=$3, error=NULL, updated_at=extract(epoch from now())::bigint",
        )
        .bind(template_id)
        .bind(items)
        .bind(source_text)
        .execute(&self.pool)
        .await
        .map_err(anyhow::Error::from)?;
        Ok(())
    }

    async fn save_parse_failure(&self, template_id: i64, error: &str) -> RepoResult<()> {
        sqlx::query(
            "INSERT INTO template_parse_suggestions
             (template_id, status, items, error) VALUES ($1, 'failed', '[]'::jsonb, $2)
             ON CONFLICT (template_id) DO UPDATE SET status='failed', items='[]'::jsonb,
             error=$2, updated_at=extract(epoch from now())::bigint",
        )
        .bind(template_id)
        .bind(error)
        .execute(&self.pool)
        .await
        .map_err(anyhow::Error::from)?;
        Ok(())
    }

    async fn get_parse_suggestion(
        &self,
        template_id: i64,
    ) -> RepoResult<Option<TemplateParseSuggestion>> {
        let row = sqlx::query(
            "SELECT status, product_model, items, source_text, error
             FROM template_parse_suggestions WHERE template_id=$1",
        )
        .bind(template_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            let status: String = row.get("status");
            let status = match status.as_str() {
                "pending" => ParseSuggestionStatus::Pending,
                "completed" => ParseSuggestionStatus::Completed,
                "failed" => ParseSuggestionStatus::Failed,
                _ => return Err(RepoError::Other(anyhow::anyhow!("未知解析状态"))),
            };
            Ok(TemplateParseSuggestion {
                template_id,
                status,
                product_model_id: None,
                items: serde_json::from_value(row.get("items")).map_err(anyhow::Error::from)?,
                source_text: row.get("source_text"),
                error: row.get("error"),
            })
        })
        .transpose()
    }

    async fn create_workbook(
        &self,
        customer_id: i64,
        file: &TemplateFile,
    ) -> RepoResult<TemplateWorkbook> {
        let row = sqlx::query("INSERT INTO template_workbooks (customer_id, filename, media_type, size_bytes, checksum_sha256, object_key) VALUES ($1,$2,$3,$4,$5,$6) RETURNING id, customer_id, filename, media_type, size_bytes, checksum_sha256, object_key, created_at")
            .bind(customer_id).bind(&file.filename).bind(&file.media_type).bind(file.size_bytes).bind(&file.checksum_sha256).bind(&file.object_key)
            .fetch_one(&self.pool).await.map_err(|e| map_db_error_with_foreign_key(e, format!("客户 {customer_id}"), "工作簿对象键冲突，请重试".into()))?;
        Ok(TemplateWorkbook {
            id: row.get("id"),
            customer_id: row.get("customer_id"),
            filename: row.get("filename"),
            media_type: row.get("media_type"),
            size_bytes: row.get("size_bytes"),
            checksum_sha256: row.get("checksum_sha256"),
            object_key: row.get("object_key"),
            created_at: row.get("created_at"),
        })
    }

    async fn list_candidates(&self, workbook_id: i64) -> RepoResult<Vec<TemplateCandidate>> {
        let rows = sqlx::query("SELECT c.id, c.workbook_id, c.customer_id, c.sheet_name, c.ordinal, c.status, c.error, c.product_model_hint, c.product_model_id, pm.name AS product_model, c.template_id, c.filename, c.media_type, c.size_bytes, c.checksum_sha256, c.object_key FROM template_candidates c LEFT JOIN product_models pm ON pm.id=c.product_model_id WHERE c.workbook_id=$1 ORDER BY c.ordinal, c.id").bind(workbook_id).fetch_all(&self.pool).await?;
        Ok(rows.iter().map(candidate_from_row).collect())
    }

    async fn create_candidate(
        &self,
        candidate: &TemplateCandidate,
    ) -> RepoResult<TemplateCandidate> {
        let row = sqlx::query("INSERT INTO template_candidates (workbook_id, customer_id, sheet_name, ordinal, status, error, product_model_hint, product_model_id, template_id, filename, media_type, size_bytes, checksum_sha256, object_key) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14) RETURNING id")
            .bind(candidate.workbook_id).bind(candidate.customer_id).bind(&candidate.sheet_name).bind(candidate.ordinal).bind(format!("{:?}", candidate.status).to_lowercase()).bind(&candidate.error).bind(&candidate.product_model_hint).bind(candidate.product_model_id).bind(candidate.template_id).bind(&candidate.file.filename).bind(&candidate.file.media_type).bind(candidate.file.size_bytes).bind(&candidate.file.checksum_sha256).bind(&candidate.file.object_key).fetch_one(&self.pool).await.map_err(|e| map_db_error(e, "候选 Sheet 已存在".into()))?;
        let mut value = candidate.clone();
        value.id = row.get("id");
        Ok(value)
    }

    async fn update_candidate(
        &self,
        candidate: &TemplateCandidate,
    ) -> RepoResult<TemplateCandidate> {
        sqlx::query("UPDATE template_candidates SET status=$1, error=$2, product_model_hint=$3, product_model_id=$4, template_id=$5 WHERE id=$6").bind(format!("{:?}", candidate.status).to_lowercase()).bind(&candidate.error).bind(&candidate.product_model_hint).bind(candidate.product_model_id).bind(candidate.template_id).bind(candidate.id).execute(&self.pool).await?;
        Ok(candidate.clone())
    }

    async fn get_candidate(&self, id: i64) -> RepoResult<Option<TemplateCandidate>> {
        Ok(sqlx::query("SELECT c.id, c.workbook_id, c.customer_id, c.sheet_name, c.ordinal, c.status, c.error, c.product_model_hint, c.product_model_id, c.template_id, c.filename, c.media_type, c.size_bytes, c.checksum_sha256, c.object_key FROM template_candidates c WHERE c.id=$1").bind(id).fetch_optional(&self.pool).await?.map(|row| candidate_from_row(&row)))
    }

    async fn confirm_candidate(
        &self,
        candidate_id: i64,
        product_model: &str,
    ) -> RepoResult<TemplateVersion> {
        let (display, normalized) = Self::normalize_model_name(product_model)
            .ok_or_else(|| RepoError::conflict("产品型号不能为空"))?;
        let mut tx = self.pool.begin().await?;
        let candidate = sqlx::query(
            "SELECT id, customer_id, status, product_model_id, template_id,
                    filename, media_type, size_bytes, checksum_sha256, object_key
             FROM template_candidates WHERE id=$1 FOR UPDATE",
        )
        .bind(candidate_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| RepoError::not_found(format!("候选 {candidate_id}")))?;
        let status: String = candidate.get("status");
        if status != "completed" {
            return Err(RepoError::conflict("候选尚未处理完成"));
        }
        let customer_id: i64 = candidate.get("customer_id");
        sqlx::query(
            "INSERT INTO product_models (customer_id, name, normalized_name)
             VALUES ($1,$2,$3) ON CONFLICT (normalized_name) DO NOTHING",
        )
        .bind(customer_id)
        .bind(&display)
        .bind(&normalized)
        .execute(&mut *tx)
        .await
        .map_err(|e| map_db_error(e, "产品型号已存在".into()))?;
        let model = sqlx::query(
            "SELECT id, customer_id FROM product_models WHERE normalized_name=$1 FOR UPDATE",
        )
        .bind(&normalized)
        .fetch_one(&mut *tx)
        .await?;
        let model_id: i64 = model.get("id");
        let model_customer_id: i64 = model.get("customer_id");
        if model_customer_id != customer_id {
            return Err(RepoError::conflict("产品型号已属于其他客户"));
        }
        let existing_template: Option<i64> = candidate.get("template_id");
        if let Some(template_id) = existing_template {
            let old_model: Option<i64> = candidate.get("product_model_id");
            if old_model.is_some_and(|id| id != model_id) {
                return Err(RepoError::conflict("已创建候选不能更换产品型号"));
            }
            let template =
                sqlx::query("SELECT status, version FROM report_templates WHERE id=$1 FOR UPDATE")
                    .bind(template_id)
                    .fetch_one(&mut *tx)
                    .await?;
            let status: TemplateStatus = template.get("status");
            let version: Option<i32> = template.get("version");
            if status != TemplateStatus::Pending && old_model.is_none() {
                return Err(RepoError::conflict("已生效模板不能补充产品型号"));
            }
            if version.is_none() {
                let next_version: i32 = sqlx::query_scalar(
                    "SELECT COALESCE(MAX(t.version),0)+1 FROM report_templates t
                     JOIN template_candidates c ON c.template_id=t.id
                     WHERE c.product_model_id=$1",
                )
                .bind(model_id)
                .fetch_one(&mut *tx)
                .await?;
                sqlx::query("UPDATE report_templates SET version=$1 WHERE id=$2")
                    .bind(next_version)
                    .bind(template_id)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("UPDATE template_candidates SET product_model_id=$1 WHERE id=$2")
                .bind(model_id)
                .bind(candidate_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(self.get_template(template_id).await?.expect("刚关联的模板"));
        }
        let checksum: String = candidate.get("checksum_sha256");
        let reused: Option<i64> = sqlx::query_scalar(
            "SELECT t.id FROM report_templates t
             JOIN template_candidates c ON c.template_id=t.id
             WHERE t.customer_id=$1 AND c.product_model_id=$2 AND t.checksum_sha256=$3
             ORDER BY t.id LIMIT 1",
        )
        .bind(customer_id)
        .bind(model_id)
        .bind(&checksum)
        .fetch_optional(&mut *tx)
        .await?;
        let template_id = if let Some(id) = reused {
            id
        } else {
            let version: i32 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(t.version),0)+1 FROM report_templates t
                 JOIN template_candidates c ON c.template_id=t.id
                 WHERE c.product_model_id=$1",
            )
            .bind(model_id)
            .fetch_one(&mut *tx)
            .await?;
            let row = sqlx::query(
                "INSERT INTO report_templates
                 (customer_id, version, status, filename, object_key, media_type, size_bytes, checksum_sha256)
                 SELECT $1,$2,'pending',$4,object_key,media_type,size_bytes,checksum_sha256
                 FROM template_candidates WHERE id=$3 RETURNING id",
            ).bind(customer_id).bind(version).bind(candidate_id).bind(format!("{display}.xlsx"))
                .fetch_one(&mut *tx).await
                .map_err(|e| map_db_error(e, "模板版本冲突，请重试".into()))?;
            row.get("id")
        };
        sqlx::query(
            "UPDATE template_candidates SET product_model_id=$1, template_id=$2 WHERE id=$3",
        )
        .bind(model_id)
        .bind(template_id)
        .bind(candidate_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(self
            .get_template(template_id)
            .await?
            .expect("刚创建或复用的模板"))
    }
}

fn candidate_from_row(row: &sqlx::postgres::PgRow) -> TemplateCandidate {
    TemplateCandidate {
        id: row.get("id"),
        workbook_id: row.get("workbook_id"),
        customer_id: row.get("customer_id"),
        sheet_name: row.get("sheet_name"),
        ordinal: row.get("ordinal"),
        status: parse_candidate_status(row.get("status")),
        error: row.get("error"),
        product_model_hint: row.get("product_model_hint"),
        product_model_id: row.get("product_model_id"),
        template_id: row.get("template_id"),
        file: TemplateFile {
            object_key: row.get("object_key"),
            filename: row.get("filename"),
            media_type: row.get("media_type"),
            size_bytes: row.get("size_bytes"),
            checksum_sha256: row.get("checksum_sha256"),
        },
    }
}
