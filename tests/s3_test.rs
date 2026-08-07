use std::{
    env,
    time::{SystemTime, UNIX_EPOCH},
};

use {{crate_name}}::storage::{ObjectStore, S3Config, S3Store};

/// 需要本地 RustFS 和 `.env.test`，默认不参与 `cargo test`。
#[tokio::test]
#[ignore = "需要运行中的 RustFS 和 .env.test"]
async fn s3_store_roundtrips_an_object() {
    dotenvy::from_filename_override(".env.test").expect("S3 集成测试需要 .env.test");

    let required = |key: &str| {
        env::var(key)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| panic!("S3 集成测试缺少 {key}"))
    };
    let config = S3Config {
        endpoint: required("S3_ENDPOINT"),
        bucket: required("S3_BUCKET"),
        access_key: required("S3_ACCESS_KEY"),
        secret_key: required("S3_SECRET_KEY"),
        region: env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".to_string()),
    };
    let store = S3Store::new(&config).expect("创建 S3 client 失败");
    store.check_bucket().await.expect("S3 bucket 检查失败");

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时间早于 Unix epoch")
        .as_nanos();
    let key = format!("test/s3-integration-{timestamp}");
    let data = b"s3 integration test payload";

    store
        .put(&key, data, "text/plain")
        .await
        .expect("S3 PUT 失败");
    assert_eq!(
        store.get(&key).await.expect("S3 GET 失败"),
        Some(data.to_vec())
    );
    store.delete(&key).await.expect("S3 DELETE 失败");
    assert_eq!(store.get(&key).await.expect("删除后 S3 GET 失败"), None);
}
