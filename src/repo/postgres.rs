use sqlx::{PgPool, Row};

use super::{Customer, ExcelFile, Repo, RepoError, RepoResult, TemplateStatus, TemplateVersion};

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
        filename: &str,
        file: &[u8],
    ) -> RepoResult<TemplateVersion> {
        let version = sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM report_templates WHERE customer_id = $1",
        )
        .bind(customer_id)
        .fetch_one(&self.pool)
        .await?;
        let id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO report_templates (customer_id, version, status, filename, file)
             VALUES ($1, $2, 'pending', $3, $4)
             RETURNING id",
        )
        .bind(customer_id)
        .bind(version)
        .bind(filename)
        .bind(file)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            map_db_error_with_foreign_key(
                e,
                format!("客户 {customer_id}"),
                "版本号并发冲突，请重试".to_string(),
            )
        })?;
        Ok(self.get_template(id).await?.expect("刚插入的模板"))
    }

    async fn list_versions(&self, customer_id: i64) -> RepoResult<Vec<TemplateVersion>> {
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
        let name = name.trim();
        if name.is_empty() {
            return Err(RepoError::conflict("产品型号不能为空"));
        }
        let template = self
            .get_template(template_id)
            .await?
            .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        if template.status == TemplateStatus::Active {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 已生效，产品型号不可再修改"
            )));
        }
        let model_id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO product_models (customer_id, name) VALUES ($1, $2)
             ON CONFLICT (customer_id, name) DO UPDATE SET name = EXCLUDED.name
             RETURNING id",
        )
        .bind(template.customer_id)
        .bind(name)
        .fetch_one(&self.pool)
        .await?;
        sqlx::query("UPDATE report_templates SET product_model_id = $1 WHERE id = $2")
            .bind(model_id)
            .bind(template_id)
            .execute(&self.pool)
            .await?;
        Ok(self.get_template(template_id).await?.expect("刚更新过"))
    }

    async fn activate(&self, template_id: i64) -> RepoResult<TemplateVersion> {
        let existing = self.get_template(template_id).await?;
        match existing {
            None => Err(RepoError::not_found(format!("模板 {template_id}"))),
            Some(t) if t.status == TemplateStatus::Active => Err(RepoError::conflict(format!(
                "模板 {template_id} 已是已生效状态"
            ))),
            Some(t) if t.product_model.is_none() => Err(RepoError::conflict(format!(
                "模板 {template_id} 尚未确认产品型号，不能生效"
            ))),
            Some(_) => {
                // 条件更新原子生效，并发请求只有一个成功
                let updated = sqlx::query(
                    "UPDATE report_templates SET status = 'active'
                     WHERE id = $1 AND status = 'pending'",
                )
                .bind(template_id)
                .execute(&self.pool)
                .await?
                .rows_affected();
                if updated == 0 {
                    return Err(RepoError::conflict(format!(
                        "模板 {template_id} 不是待确认状态"
                    )));
                }
                Ok(self.get_template(template_id).await?.expect("刚更新过"))
            }
        }
    }

    async fn download(&self, id: i64) -> RepoResult<Option<ExcelFile>> {
        let row = sqlx::query("SELECT filename, file FROM report_templates WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| ExcelFile {
            filename: r.get("filename"),
            content: r.get("file"),
        }))
    }
}
