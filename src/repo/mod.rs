use async_trait::async_trait;

pub mod memory;
pub mod postgres;

pub use memory::InMemoryRepo;
pub use postgres::PgRepo;

/// 领域模型与持久化抽象。
///
/// `Repo` 是唯一的数据访问 seam：handler 只依赖它，生产用 Postgres 实现，
/// 测试注入内存实现。错误通过 [`RepoError`] 区分 404 与冲突，便于映射 HTTP 状态码。

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum TemplateStatus {
    Pending,
    Active,
    Superseded,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Customer {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
}

/// 一份报告模板的 Excel 原件：原始文件名与内容。
#[derive(Debug, Clone)]
pub struct ExcelFile {
    pub filename: String,
    pub content: Vec<u8>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TemplateVersion {
    pub id: i64,
    pub customer_id: i64,
    pub product_model: Option<String>,
    pub version: Option<i32>,
    pub status: TemplateStatus,
    pub filename: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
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

    /// 上传报告模板的 Excel 原件：产品型号和正式版本号均暂未确认。
    async fn upload_template(
        &self,
        customer_id: i64,
        filename: &str,
        file: &[u8],
    ) -> RepoResult<TemplateVersion>;

    async fn list_versions(&self, customer_id: i64) -> RepoResult<Vec<TemplateVersion>>;

    async fn list_product_models(&self, search: Option<&str>) -> RepoResult<Vec<ProductModel>>;

    async fn get_template(&self, id: i64) -> RepoResult<Option<TemplateVersion>>;

    /// 确认阶段设置/修改版本的产品型号：按全局规范化名称复用记录；
    /// 已生效版本不可再改（版本内容锁定）。
    async fn set_product_model(&self, template_id: i64, name: &str) -> RepoResult<TemplateVersion>;

    /// 将待确认版本置为已生效；须已确认产品型号，非待确认状态返回冲突。
    async fn activate(&self, template_id: i64) -> RepoResult<TemplateVersion>;

    /// 返回报告模板的 Excel 原件，便于下载。
    async fn download(&self, id: i64) -> RepoResult<Option<ExcelFile>>;
}
