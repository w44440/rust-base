use async_trait::async_trait;

pub mod memory;
pub mod postgres;

pub use memory::InMemoryRepo;
pub use postgres::PgRepo;

/// 领域模型与持久化抽象。
///
/// `Repo` 是唯一的数据访问 seam：handler 只依赖它，生产用 Postgres 实现，
/// 测试注入内存实现。错误通过 [`RepoError`] 区分 404 与冲突，便于映射 HTTP 状态码。

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, sqlx::Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum TemplateStatus {
    Pending,
    Active,
    Superseded,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct Customer {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
}

/// 模板 Excel 原件的文件元数据：内容在对象存储中，数据库只保存索引。
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct TemplateFile {
    pub object_key: String,
    pub filename: String,
    pub media_type: String,
    pub size_bytes: i64,
    pub checksum_sha256: String,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct TemplateWorkbook {
    pub id: i64,
    pub customer_id: i64,
    pub filename: String,
    pub media_type: String,
    pub size_bytes: i64,
    pub checksum_sha256: String,
    pub object_key: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStatus {
    Pending,
    Processing,
    Completed,
    Failed,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct TemplateCandidate {
    pub id: i64,
    pub workbook_id: i64,
    pub customer_id: i64,
    pub sheet_name: String,
    pub ordinal: i32,
    pub status: CandidateStatus,
    pub error: Option<String>,
    pub product_model_hint: Option<String>,
    /// 用户确认后的正式产品型号；为空表示尚未确认。
    pub product_model_id: Option<i64>,
    pub template_id: Option<i64>,
    pub file: TemplateFile,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct CandidateCell {
    pub reference: String,
    pub value: String,
    pub style_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct CandidatePreview {
    pub candidate_id: i64,
    pub sheet_name: String,
    pub cells: Vec<CandidateCell>,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct TemplateVersion {
    pub id: i64,
    pub customer_id: i64,
    pub product_model_id: Option<i64>,
    pub product_model: Option<String>,
    pub version: Option<i32>,
    pub status: TemplateStatus,
    pub filename: String,
    pub created_at: i64,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ItemType {
    Automatic,
    RecordOnly,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct DetectionItem {
    pub id: i64,
    pub template_id: i64,
    pub name: String,
    pub unit: Option<String>,
    pub measuring_tool: Option<String>,
    pub value_type: ItemType,
    pub lower_bound: Option<String>,
    pub upper_bound: Option<String>,
    pub standard_text: Option<String>,
    pub sheet_name: String,
    pub cell_reference: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct DetectionItemInput {
    pub name: String,
    pub unit: Option<String>,
    pub measuring_tool: Option<String>,
    pub value_type: ItemType,
    pub lower_bound: Option<String>,
    pub upper_bound: Option<String>,
    pub standard_text: Option<String>,
    pub sheet_name: String,
    pub cell_reference: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParseSuggestionStatus {
    Pending,
    Completed,
    Failed,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct TemplateParseSuggestion {
    pub template_id: i64,
    pub status: ParseSuggestionStatus,
    pub product_model_id: Option<i64>,
    pub items: Vec<DetectionItemInput>,
    pub source_text: Option<String>,
    pub error: Option<String>,
}

pub fn validate_item(item: &DetectionItemInput) -> RepoResult<()> {
    if item.name.trim().is_empty()
        || item.sheet_name.trim().is_empty()
        || item.cell_reference.trim().is_empty()
    {
        return Err(RepoError::conflict("检测项名称、工作表和单元格不能为空"));
    }
    if item.value_type == ItemType::RecordOnly {
        return Ok(());
    }
    if item.lower_bound.is_none() && item.upper_bound.is_none() {
        return Err(RepoError::conflict("自动判定项至少需要一个明确上下限"));
    }
    let parse = |v: &Option<String>| v.as_deref().map(str::parse::<f64>).transpose();
    let low = parse(&item.lower_bound).map_err(|_| RepoError::conflict("下限必须是数字"))?;
    let high = parse(&item.upper_bound).map_err(|_| RepoError::conflict("上限必须是数字"))?;
    if let (Some(low), Some(high)) = (low, high)
        && low > high
    {
        return Err(RepoError::conflict("下限不能大于上限"));
    }
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct ProductModel {
    pub id: i64,
    pub customer_id: i64,
    pub name: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RepoError {
    #[error("未找到：{0}")]
    NotFound(String),
    #[error("冲突：{0}")]
    Conflict(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl RepoError {
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(msg.into())
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::Conflict(msg.into())
    }
}

pub type RepoResult<T> = Result<T, RepoError>;

#[async_trait]
pub trait Repo: Send + Sync {
    async fn list_customers(&self) -> RepoResult<Vec<Customer>>;

    async fn create_customer(&self, name: &str) -> RepoResult<Customer>;

    async fn rename_customer(&self, id: i64, name: &str) -> RepoResult<Customer>;

    async fn delete_customer(&self, id: i64) -> RepoResult<()>;

    /// 登记报告模板原件的元数据：内容已由调用方写入对象存储；
    /// 产品型号和正式版本号均暂未确认。
    async fn upload_template(
        &self,
        customer_id: i64,
        file: &TemplateFile,
    ) -> RepoResult<TemplateVersion>;

    async fn list_versions(&self, customer_id: i64) -> RepoResult<Vec<TemplateVersion>>;

    async fn list_product_models(&self, search: Option<&str>) -> RepoResult<Vec<ProductModel>>;

    async fn get_template(&self, id: i64) -> RepoResult<Option<TemplateVersion>>;

    /// 确认阶段设置/修改版本的产品型号：按全局规范化名称复用记录；
    /// 已生效版本不可再改（版本内容锁定）。
    async fn set_product_model(&self, template_id: i64, name: &str) -> RepoResult<TemplateVersion>;

    /// 将待确认版本置为已生效；须已确认产品型号，非待确认状态返回冲突。
    async fn activate(&self, template_id: i64) -> RepoResult<TemplateVersion>;

    /// 返回模板原件的文件元数据（对象键、文件名、媒体类型、大小、校验值），
    /// 供签发下载地址或读取原件内容。
    async fn template_file(&self, id: i64) -> RepoResult<Option<TemplateFile>>;
    async fn list_items(&self, template_id: i64) -> RepoResult<Vec<DetectionItem>>;
    async fn create_item(
        &self,
        template_id: i64,
        item: &DetectionItemInput,
    ) -> RepoResult<DetectionItem>;
    async fn update_item(&self, id: i64, item: &DetectionItemInput) -> RepoResult<DetectionItem>;
    async fn delete_item(&self, id: i64) -> RepoResult<()>;

    async fn save_parse_suggestion(
        &self,
        template_id: i64,
        product_model: Option<&str>,
        items: &[DetectionItemInput],
        source_text: Option<&str>,
    ) -> RepoResult<()>;

    async fn save_parse_failure(&self, template_id: i64, error: &str) -> RepoResult<()>;

    async fn get_parse_suggestion(
        &self,
        template_id: i64,
    ) -> RepoResult<Option<TemplateParseSuggestion>>;

    /// 在候选上确认产品型号，并创建或复用对应的报告模板。
    async fn confirm_candidate(
        &self,
        candidate_id: i64,
        product_model: &str,
    ) -> RepoResult<TemplateVersion>;

    async fn create_workbook(
        &self,
        _customer_id: i64,
        _file: &TemplateFile,
    ) -> RepoResult<TemplateWorkbook> {
        Err(RepoError::Other(anyhow::anyhow!("工作簿候选未配置")))
    }
    async fn list_candidates(&self, _workbook_id: i64) -> RepoResult<Vec<TemplateCandidate>> {
        Err(RepoError::Other(anyhow::anyhow!("工作簿候选未配置")))
    }
    async fn create_candidate(
        &self,
        _candidate: &TemplateCandidate,
    ) -> RepoResult<TemplateCandidate> {
        Err(RepoError::Other(anyhow::anyhow!("工作簿候选未配置")))
    }
    async fn update_candidate(
        &self,
        _candidate: &TemplateCandidate,
    ) -> RepoResult<TemplateCandidate> {
        Err(RepoError::Other(anyhow::anyhow!("工作簿候选未配置")))
    }
    async fn get_candidate(&self, _id: i64) -> RepoResult<Option<TemplateCandidate>> {
        Err(RepoError::Other(anyhow::anyhow!("工作簿候选未配置")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(value_type: ItemType, low: Option<&str>, high: Option<&str>) -> DetectionItemInput {
        DetectionItemInput {
            name: "长度".into(),
            unit: None,
            measuring_tool: None,
            value_type,
            lower_bound: low.map(str::to_string),
            upper_bound: high.map(str::to_string),
            standard_text: None,
            sheet_name: "Sheet1".into(),
            cell_reference: "A1".into(),
        }
    }

    #[test]
    fn automatic_item_requires_valid_bounds_but_record_only_does_not() {
        assert!(validate_item(&item(ItemType::Automatic, None, None)).is_err());
        assert!(validate_item(&item(ItemType::Automatic, Some("10"), Some("1"))).is_err());
        assert!(validate_item(&item(ItemType::Automatic, Some("1"), Some("10"))).is_ok());
        assert!(validate_item(&item(ItemType::RecordOnly, None, None)).is_ok());
    }
}
