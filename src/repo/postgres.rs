use sqlx::{PgPool, Row};

use super::{
    Customer, ProductModel, Repo, RepoError, RepoResult, TemplateFile, TemplateStatus,
    TemplateVersion,
};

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
        match existing {
            None => Err(RepoError::not_found(format!("模板 {template_id}"))),
            Some(t) if t.status != TemplateStatus::Pending => Err(RepoError::conflict(format!(
                "模板 {template_id} 不是待确认状态"
            ))),
            Some(t) if t.product_model.is_none() => Err(RepoError::conflict(format!(
                "模板 {template_id} 尚未确认产品型号，不能生效"
            ))),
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
}
