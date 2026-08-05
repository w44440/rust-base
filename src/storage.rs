//! 对象存储 seam：文件内容统一放 RustFS（S3 兼容），Postgres 只存对象键与元数据。
//!
//! 业务代码只依赖 [`ObjectStore`] 接口；生产用 [`S3Store`]，测试注入 [`InMemoryStore`]。
//! 对象一律私有：下载先经 API 鉴权，再签发短时预签名 URL。

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use async_trait::async_trait;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use sqlx::PgPool;

use crate::config::RustfsConfig;

/// 对象键前缀：报告模板 Excel 原件。
pub const PREFIX_TEMPLATES: &str = "templates/";
/// 对象键前缀：待盖章报告 PDF。
pub const PREFIX_PENDING_REPORTS: &str = "pending-reports/";
/// 对象键前缀：报告归档批次原始文件。
pub const PREFIX_ARCHIVE_BATCHES: &str = "archive-batches/";
/// 对象键前缀：最终检测报告 PDF。
pub const PREFIX_REPORTS: &str = "reports/";

/// 服务端操作的签名 URL 有效期；URL 不出服务端，只需够完成一次请求。
const SERVER_SIGN_TTL: Duration = Duration::from_secs(60);

#[async_trait]
pub trait ObjectStore: Send + Sync {
    /// 写入对象并记录内容类型；同键覆盖。
    async fn put(&self, key: &str, data: &[u8], content_type: &str) -> anyhow::Result<()>;

    /// 读取对象内容；不存在返回 `Ok(None)`。
    async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>>;

    /// 删除对象；不存在视为成功（幂等）。
    async fn delete(&self, key: &str) -> anyhow::Result<()>;

    /// 签发短时下载 URL；对象不公开，URL 到期失效。
    async fn presign_download(&self, key: &str, ttl: Duration) -> anyhow::Result<String>;

    /// 启动时检查 bucket 可用；不自动创建，不可用即报错。
    async fn check_bucket(&self) -> anyhow::Result<()>;
}

/// 连接 RustFS 的生产实现：S3 兼容 API + path-style 寻址。
pub struct S3Store {
    bucket: Bucket,
    credentials: Credentials,
    http: reqwest::Client,
}

impl S3Store {
    pub fn new(config: &RustfsConfig) -> anyhow::Result<Self> {
        let endpoint = config
            .endpoint
            .parse()
            .context("RUSTFS_ENDPOINT 不是合法 URL")?;
        let bucket = Bucket::new(
            endpoint,
            UrlStyle::Path,
            config.bucket.clone(),
            config.region.clone(),
        )
        .context("RUSTFS_ENDPOINT 与 RUSTFS_BUCKET 组合不合法")?;
        Ok(Self {
            bucket,
            credentials: Credentials::new(config.access_key.clone(), config.secret_key.clone()),
            http: reqwest::Client::new(),
        })
    }

    /// 非 2xx 响应统一转成带状态码与响应体的错误，便于诊断 RustFS 问题。
    async fn ensure_success(resp: reqwest::Response, op: &str, key: &str) -> anyhow::Result<()> {
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("对象存储 {op} {key:?} 失败：HTTP {status}：{body}");
    }
}

#[async_trait]
impl ObjectStore for S3Store {
    async fn put(&self, key: &str, data: &[u8], content_type: &str) -> anyhow::Result<()> {
        // content-type 作为签名头写入，RustFS 会保存为对象元数据，下载时原样返回。
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        action.headers_mut().insert("content-type", content_type);
        let url = action.sign(SERVER_SIGN_TTL);
        let resp = self
            .http
            .put(url)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(data.to_vec())
            .send()
            .await
            .context("对象存储 PUT 请求失败")?;
        Self::ensure_success(resp, "PUT", key).await
    }

    async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let action = self.bucket.get_object(Some(&self.credentials), key);
        let url = action.sign(SERVER_SIGN_TTL);
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .context("对象存储 GET 请求失败")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("对象存储 GET {key:?} 失败：HTTP {status}：{body}");
        }
        let bytes = resp.bytes().await.context("读取对象存储响应体失败")?;
        Ok(Some(bytes.to_vec()))
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        let action = self.bucket.delete_object(Some(&self.credentials), key);
        let url = action.sign(SERVER_SIGN_TTL);
        let resp = self
            .http
            .delete(url)
            .send()
            .await
            .context("对象存储 DELETE 请求失败")?;
        // S3 语义：删除不存在的对象返回 204，天然幂等。
        Self::ensure_success(resp, "DELETE", key).await
    }

    async fn presign_download(&self, key: &str, ttl: Duration) -> anyhow::Result<String> {
        let action = self.bucket.get_object(Some(&self.credentials), key);
        Ok(action.sign(ttl).to_string())
    }

    async fn check_bucket(&self) -> anyhow::Result<()> {
        let action = self.bucket.head_bucket(Some(&self.credentials));
        let url = action.sign(SERVER_SIGN_TTL);
        let resp = self
            .http
            .head(url)
            .send()
            .await
            .context("对象存储 HEAD bucket 请求失败")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            anyhow::bail!("对象存储 bucket 不存在，请预先创建私有 bucket");
        }
        Self::ensure_success(resp, "HEAD", "<bucket>").await
    }
}

/// 测试用内存实现：不依赖外部服务，预签名 URL 为可断言的确定形态。
#[derive(Default)]
pub struct InMemoryStore {
    objects: Mutex<HashMap<String, (Vec<u8>, String)>>,
}

impl InMemoryStore {
    /// 测试辅助：已存对象数量。
    pub fn len(&self) -> usize {
        self.objects.lock().expect("存储锁中毒").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[async_trait]
impl ObjectStore for InMemoryStore {
    async fn put(&self, key: &str, data: &[u8], content_type: &str) -> anyhow::Result<()> {
        self.objects
            .lock()
            .expect("存储锁中毒")
            .insert(key.to_string(), (data.to_vec(), content_type.to_string()));
        Ok(())
    }

    async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self
            .objects
            .lock()
            .expect("存储锁中毒")
            .get(key)
            .map(|(data, _)| data.clone()))
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.objects.lock().expect("存储锁中毒").remove(key);
        Ok(())
    }

    async fn presign_download(&self, key: &str, ttl: Duration) -> anyhow::Result<String> {
        Ok(format!(
            "mem://presigned/{key}?expires_in={}",
            ttl.as_secs()
        ))
    }

    async fn check_bucket(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

/// 启动数据迁移：把存量 `file` 字节搬入对象存储并回填元数据。
///
/// 幂等：只处理 `object_key IS NULL AND file IS NOT NULL` 的行，失败可在下次启动重试；
/// 对象键按模板 id 确定，重复搬迁只是覆盖同一对象。返回搬迁行数。
pub async fn migrate_legacy_template_files(
    pool: &PgPool,
    store: &dyn ObjectStore,
) -> anyhow::Result<u64> {
    let rows: Vec<(i64, Vec<u8>, String)> = sqlx::query_as(
        "SELECT id, file, filename FROM report_templates
         WHERE object_key IS NULL AND file IS NOT NULL
         ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .context("查询待迁移模板文件失败")?;
    let orphan: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM report_templates WHERE object_key IS NULL AND file IS NULL LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .context("检查模板文件元数据失败")?;
    if let Some(id) = orphan {
        anyhow::bail!("模板 {id} 既无对象键又无存量字节，数据不完整，需人工处理");
    }
    let mut migrated = 0u64;
    for (id, bytes, _filename) in rows {
        let key = format!("{PREFIX_TEMPLATES}{id}.xlsx");
        let checksum = sha256_hex(&bytes);
        let media_type = crate::templates::XLSX_MIME;
        store
            .put(&key, &bytes, media_type)
            .await
            .with_context(|| format!("迁移模板 {id} 文件到对象存储失败"))?;
        sqlx::query(
            "UPDATE report_templates
             SET object_key = $1, media_type = $2, size_bytes = $3, checksum_sha256 = $4, file = NULL
             WHERE id = $5 AND object_key IS NULL",
        )
        .bind(&key)
        .bind(media_type)
        .bind(bytes.len() as i64)
        .bind(checksum)
        .bind(id)
        .execute(pool)
        .await
        .with_context(|| format!("回填模板 {id} 对象键失败"))?;
        migrated += 1;
    }
    if migrated > 0 {
        tracing::info!(migrated, "模板 Excel 已从 bytea 迁移到对象存储");
    }
    Ok(migrated)
}

/// 内容的 SHA-256 十六进制校验值，上传时计算并随元数据保存。
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时间早于 1970")
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> S3Store {
        S3Store::new(&RustfsConfig {
            endpoint: "http://rustfs.local:9000".to_string(),
            bucket: "qc-files".to_string(),
            access_key: "ak".to_string(),
            secret_key: "sk".to_string(),
            region: "us-east-1".to_string(),
            presign_ttl_secs: 300,
        })
        .expect("构造 S3Store")
    }

    #[tokio::test]
    async fn memory_store_roundtrips_put_get_delete() {
        let store = InMemoryStore::default();
        assert_eq!(store.get("templates/a").await.unwrap(), None);

        store
            .put("templates/a", b"hello", "text/plain")
            .await
            .unwrap();
        assert_eq!(
            store.get("templates/a").await.unwrap().as_deref(),
            Some(b"hello".as_slice())
        );
        assert_eq!(store.len(), 1);

        store
            .put("templates/a", b"world", "text/plain")
            .await
            .unwrap();
        assert_eq!(
            store.get("templates/a").await.unwrap().as_deref(),
            Some(b"world".as_slice())
        );
        assert_eq!(store.len(), 1, "同键覆盖不新增对象");

        store.delete("templates/a").await.unwrap();
        assert_eq!(store.get("templates/a").await.unwrap(), None);
        store.delete("templates/a").await.unwrap();
    }

    #[tokio::test]
    async fn memory_store_presign_contains_key_and_ttl() {
        let store = InMemoryStore::default();
        let url = store
            .presign_download("templates/a", Duration::from_secs(120))
            .await
            .unwrap();
        assert!(url.contains("templates/a"));
        assert!(url.contains("120"));
    }

    #[tokio::test]
    async fn s3_presign_is_path_style_and_carries_expiry_and_signature() {
        let store = test_store();
        let url = store
            .presign_download("templates/abc", Duration::from_secs(300))
            .await
            .unwrap();
        // S3 预签名 URL 规范形态：path-style 寻址 + X-Amz 查询参数，无需网络即可断言。
        assert!(
            url.starts_with("http://rustfs.local:9000/qc-files/templates/abc?"),
            "应为 path-style URL：{url}"
        );
        assert!(url.contains("X-Amz-Expires=300"), "缺少有效期：{url}");
        assert!(url.contains("X-Amz-Signature="), "缺少签名：{url}");
        assert!(url.contains("X-Amz-Credential=ak"), "缺少访问键：{url}");
    }

    #[tokio::test]
    async fn s3_put_signs_content_type_header() {
        // content-type 必须进入签名头列表，否则 RustFS 不保存对象媒体类型。
        let store = test_store();
        let mut action = store.bucket.put_object(Some(&store.credentials), "k");
        action
            .headers_mut()
            .insert("content-type", "application/pdf");
        let url = action.sign(Duration::from_secs(60)).to_string();
        assert!(
            url.contains("X-Amz-SignedHeaders=content-type%3Bhost")
                || url.contains("X-Amz-SignedHeaders=host%3Bcontent-type"),
            "签名头应包含 content-type：{url}"
        );
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        // 独立事实源：SHA-256("abc") 的标准答案。
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(b"").len(), 64);
    }

    #[test]
    fn s3_store_rejects_bad_endpoint() {
        let cfg = RustfsConfig {
            endpoint: "not a url".to_string(),
            bucket: "qc-files".to_string(),
            access_key: "ak".to_string(),
            secret_key: "sk".to_string(),
            region: "us-east-1".to_string(),
            presign_ttl_secs: 300,
        };
        assert!(S3Store::new(&cfg).is_err());
    }
}
