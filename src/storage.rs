use std::{collections::HashMap, sync::Mutex, time::Duration};

use anyhow::Context;
use async_trait::async_trait;
use aws_sdk_s3::{
    Client,
    config::{BehaviorVersion, Builder as S3ConfigBuilder, Credentials, Region},
    error::ProvideErrorMetadata,
    presigning::PresigningConfig,
    primitives::ByteStream,
};

fn s3_error<E>(operation: &str, err: aws_sdk_s3::error::SdkError<E>) -> anyhow::Error
where
    E: std::fmt::Debug + ProvideErrorMetadata,
{
    let code = err.code();
    let message = err.message();
    match (code, message) {
        (Some(code), Some(message)) => {
            anyhow::anyhow!("S3 {operation} 失败：{code}：{message}：{err}")
        }
        (Some(code), None) => anyhow::anyhow!("S3 {operation} 失败：{code}：{err}"),
        (None, Some(message)) => anyhow::anyhow!("S3 {operation} 失败：{message}：{err}"),
        (None, None) => anyhow::anyhow!("S3 {operation} 失败：{err}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
}

#[async_trait]
pub trait ObjectStore: Send + Sync {
    async fn put(&self, key: &str, data: &[u8], content_type: &str) -> anyhow::Result<()>;
    async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>>;
    async fn delete(&self, key: &str) -> anyhow::Result<()>;
    async fn presign_download(&self, key: &str, ttl: Duration) -> anyhow::Result<String>;
    async fn check_bucket(&self) -> anyhow::Result<()>;
}

pub struct S3Store {
    client: Client,
    bucket: String,
}

impl S3Store {
    pub fn new(config: &S3Config) -> anyhow::Result<Self> {
        if config.endpoint.trim().is_empty() {
            anyhow::bail!("S3_ENDPOINT 不能为空");
        }
        let s3_config = S3ConfigBuilder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(config.region.clone()))
            .credentials_provider(Credentials::new(
                config.access_key.clone(),
                config.secret_key.clone(),
                None,
                None,
                "static",
            ))
            .endpoint_url(&config.endpoint)
            .force_path_style(true)
            .build();
        Ok(Self {
            client: Client::from_conf(s3_config),
            bucket: config.bucket.clone(),
        })
    }

    fn bucket(&self) -> &str {
        &self.bucket
    }
}

#[async_trait]
impl ObjectStore for S3Store {
    async fn put(&self, key: &str, data: &[u8], content_type: &str) -> anyhow::Result<()> {
        self.client
            .put_object()
            .bucket(self.bucket())
            .key(key)
            .content_type(content_type)
            .body(ByteStream::from(data.to_vec()))
            .send()
            .await
            .map_err(|err| s3_error("PUT", err))?;
        Ok(())
    }

    async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        match self
            .client
            .get_object()
            .bucket(self.bucket())
            .key(key)
            .send()
            .await
        {
            Ok(output) => {
                let bytes = output.body.collect().await?.into_bytes();
                Ok(Some(bytes.to_vec()))
            }
            Err(err) => {
                if err.code() == Some("NoSuchKey") {
                    return Ok(None);
                }
                Err(s3_error("GET", err))
            }
        }
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.client
            .delete_object()
            .bucket(self.bucket())
            .key(key)
            .send()
            .await
            .map_err(|err| s3_error("DELETE", err))?;
        Ok(())
    }

    async fn presign_download(&self, key: &str, ttl: Duration) -> anyhow::Result<String> {
        let config = PresigningConfig::expires_in(ttl)
            .context("S3 presign TTL 配置不合法，需在 1 秒到 7 天之间")?;
        let presigned = self
            .client
            .get_object()
            .bucket(self.bucket())
            .key(key)
            .presigned(config)
            .await
            .context("生成 S3 预签名 GET URL 失败")?;
        Ok(presigned.uri().to_string())
    }

    async fn check_bucket(&self) -> anyhow::Result<()> {
        self.client
            .head_bucket()
            .bucket(self.bucket())
            .send()
            .await
            .map_err(|err| s3_error("HEAD bucket", err))?;
        Ok(())
    }
}

#[derive(Default)]
pub struct InMemoryStore {
    objects: Mutex<HashMap<String, (Vec<u8>, String)>>,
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
        Ok(format!("mem://{key}?expires_in={}", ttl.as_secs()))
    }

    async fn check_bucket(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_store_roundtrips_objects() {
        let store = InMemoryStore::default();
        store.put("example", b"hello", "text/plain").await.unwrap();
        assert_eq!(store.get("example").await.unwrap().unwrap(), b"hello");
        store.delete("example").await.unwrap();
        assert!(store.get("example").await.unwrap().is_none());
    }

    #[test]
    fn builds_path_style_s3_store() {
        S3Store::new(&S3Config {
            endpoint: "http://localhost:9000".to_string(),
            bucket: "test-bucket".to_string(),
            access_key: "access".to_string(),
            secret_key: "secret".to_string(),
            region: "us-east-1".to_string(),
        })
        .unwrap();
    }
}
