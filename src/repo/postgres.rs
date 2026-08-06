use sqlx::{PgPool, Row};

use super::{
    Customer, DetectionItem, DetectionItemInput, ItemType, ParseSuggestionStatus, ProductModel,
    Repo, RepoError, RepoResult, TemplateFile, TemplateParseSuggestion, TemplateStatus,
    TemplateVersion, validate_item,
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
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            map_db_error_with_foreign_key(
                e,
                format!("客户 {customer_id}"),
                "模板对象键冲突，请重试".to_string(),
            )
        })?;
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
               t.id, t.customer_id, pm.name AS product_model, t.version, t.status,
               t.filename, t.created_at
             FROM report_templates t
             LEFT JOIN product_models pm ON pm.id = t.product_model_id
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
               t.id, t.customer_id, pm.name AS product_model, t.version, t.status,
               t.filename, t.created_at
             FROM report_templates t
             LEFT JOIN product_models pm ON pm.id = t.product_model_id
             WHERE t.id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| Self::row_to_template(&r)))
    }

    async fn set_product_model(&self, template_id: i64, name: &str) -> RepoResult<TemplateVersion> {
        let Some((name, normalized_name)) = Self::normalize_model_name(name) else {
            return Err(RepoError::conflict("产品型号不能为空"));
        };
        let mut tx = self.pool.begin().await?;
        let template = sqlx::query(
            "SELECT customer_id, product_model_id, version, status
             FROM report_templates WHERE id = $1 FOR UPDATE",
        )
        .bind(template_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        let customer_id: i64 = template.get("customer_id");
        let current_model_id: Option<i64> = template.get("product_model_id");
        let current_version: Option<i32> = template.get("version");
        let status: TemplateStatus = template.get("status");
        if status != TemplateStatus::Pending {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 不是待确认状态"
            )));
        }
        sqlx::query(
            "INSERT INTO product_models (customer_id, name, normalized_name)
             VALUES ($1, $2, $3) ON CONFLICT (normalized_name) DO NOTHING",
        )
        .bind(customer_id)
        .bind(&name)
        .bind(&normalized_name)
        .execute(&mut *tx)
        .await
        .map_err(|e| map_db_error(e, "产品型号已存在".to_string()))?;
        let model = sqlx::query(
            "SELECT id, customer_id FROM product_models
             WHERE normalized_name = $1 FOR UPDATE",
        )
        .bind(&normalized_name)
        .fetch_one(&mut *tx)
        .await?;
        let model_id: i64 = model.get("id");
        let model_customer_id: i64 = model.get("customer_id");
        if model_customer_id != customer_id {
            return Err(RepoError::conflict("产品型号已属于其他客户"));
        }
        let version = if current_model_id == Some(model_id) {
            current_version
        } else {
            Some(
                sqlx::query_scalar::<_, i32>(
                    "SELECT COALESCE(MAX(version), 0) + 1
                     FROM report_templates WHERE product_model_id = $1",
                )
                .bind(model_id)
                .fetch_one(&mut *tx)
                .await?,
            )
        };
        sqlx::query(
            "UPDATE report_templates SET product_model_id = $1, version = $2 WHERE id = $3",
        )
        .bind(model_id)
        .bind(version)
        .bind(template_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(self.get_template(template_id).await?.expect("刚更新过"))
    }

    async fn activate(&self, template_id: i64) -> RepoResult<TemplateVersion> {
        let existing = self.get_template(template_id).await?;
        let has_items = if existing.is_some() {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM template_items WHERE template_id=$1)",
            )
            .bind(template_id)
            .fetch_one(&self.pool)
            .await?
        } else {
            false
        };
        match existing {
            None => Err(RepoError::not_found(format!("模板 {template_id}"))),
            Some(t) if t.status != TemplateStatus::Pending => Err(RepoError::conflict(format!(
                "模板 {template_id} 不是待确认状态"
            ))),
            Some(t) if t.product_model.is_none() => Err(RepoError::conflict(format!(
                "模板 {template_id} 尚未确认产品型号，不能生效"
            ))),
            Some(_) if !has_items => Err(RepoError::conflict("模板至少需要一个检测项才能生效")),
            Some(_) => {
                let mut tx = self.pool.begin().await?;
                let model_id: Option<i64> = sqlx::query_scalar(
                    "SELECT product_model_id FROM report_templates
                     WHERE id = $1 AND status = 'pending' FOR UPDATE",
                )
                .bind(template_id)
                .fetch_optional(&mut *tx)
                .await?;
                let Some(model_id) = model_id else {
                    return Err(RepoError::conflict(format!(
                        "模板 {template_id} 不是待确认状态"
                    )));
                };
                sqlx::query(
                    "UPDATE report_templates SET status = 'superseded'
                     WHERE product_model_id = $1 AND status = 'active'",
                )
                .bind(model_id)
                .execute(&mut *tx)
                .await?;
                sqlx::query("UPDATE report_templates SET status = 'active' WHERE id = $1")
                    .bind(template_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                Ok(self.get_template(template_id).await?.expect("刚更新过"))
            }
        }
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
        product_model: Option<&str>,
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
             VALUES ($1, 'completed', $2, $3, $4, NULL)
             ON CONFLICT (template_id) DO UPDATE SET status='completed', product_model=$2,
             items=$3, source_text=$4, error=NULL, updated_at=extract(epoch from now())::bigint",
        )
        .bind(template_id)
        .bind(product_model)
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
                product_model: row.get("product_model"),
                items: serde_json::from_value(row.get("items")).map_err(anyhow::Error::from)?,
                source_text: row.get("source_text"),
                error: row.get("error"),
            })
        })
        .transpose()
    }
}
