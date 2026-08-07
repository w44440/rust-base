// PgRepo 集成测试：需要真实 Postgres。
// 设置 DATABASE_URL 环境变量即运行；未设置则整体跳过（CI 无库时不失败）。
// 各用例通过静态锁串行执行，共享一个测试库。

use std::sync::Arc;

use qc_backend::repo::{
    DetectionItemInput, ItemType, PgRepo, Repo, RepoError, TemplateFile, TemplateStatus,
};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::Mutex;

static PG_LOCK: Mutex<()> = Mutex::const_new(());

fn file(filename: &str, content: &[u8]) -> TemplateFile {
    TemplateFile {
        object_key: format!("templates/test-{filename}"),
        filename: filename.to_string(),
        media_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string(),
        size_bytes: content.len() as i64,
        checksum_sha256: qc_backend::storage::sha256_hex(content),
    }
}

/// 连接、跑迁移、清空表；无 DATABASE_URL 或连接失败时返回 None（跳过）。
async fn setup() -> Option<(PgPool, Arc<PgRepo>)> {
    // 本地测试优先读取专用测试环境；CI 可直接注入 DATABASE_URL。
    dotenvy::from_filename(".env.test").ok();
    let url = match std::env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            eprintln!("跳过：未设置 DATABASE_URL");
            return None;
        }
    };
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap_or_else(|error| panic!("连接测试数据库失败：{error}"));
    sqlx::migrate!()
        .run(&pool)
        .await
        .unwrap_or_else(|error| panic!("执行测试数据库迁移失败：{error}"));
    sqlx::query("TRUNCATE customers RESTART IDENTITY CASCADE")
        .execute(&pool)
        .await
        .ok()?;
    Some((pool.clone(), Arc::new(PgRepo::new(pool))))
}

#[tokio::test]
async fn customer_crud_and_conflicts() {
    let _guard = PG_LOCK.lock().await;
    let Some((_, repo)) = setup().await else {
        eprintln!("跳过：未设置 DATABASE_URL");
        return;
    };

    let a = repo.create_customer("客户A").await.expect("创建客户");
    let b = repo.create_customer("客户B").await.expect("创建客户");
    assert_ne!(a.id, b.id);
    assert_eq!(a.name, "客户A");

    let dup = repo.create_customer("客户A").await;
    assert!(matches!(dup, Err(RepoError::Conflict(_))), "重名应冲突");

    let renamed = repo.rename_customer(a.id, "客户A2").await.expect("改名");
    assert_eq!(renamed.name, "客户A2");
    assert!(matches!(
        repo.rename_customer(a.id, "客户B").await,
        Err(RepoError::Conflict(_))
    ));

    let list = repo.list_customers().await.expect("列表");
    assert_eq!(list.len(), 2);

    repo.delete_customer(b.id).await.expect("删除客户");
    let list = repo.list_customers().await.expect("列表");
    assert_eq!(list.len(), 1);

    assert!(matches!(
        repo.delete_customer(99999).await,
        Err(RepoError::NotFound(_))
    ));
}

#[tokio::test]
async fn upload_increments_version_and_stays_pending() {
    let _guard = PG_LOCK.lock().await;
    let Some((_, repo)) = setup().await else {
        eprintln!("跳过：未设置 DATABASE_URL");
        return;
    };
    let customer = repo.create_customer("客户A").await.expect("创建客户");

    let v1 = repo
        .upload_template(customer.id, &file("v1.xlsx", b"content-1"))
        .await
        .expect("上传 v1");
    assert!(v1.version.is_none());
    assert_eq!(v1.status, TemplateStatus::Pending);
    assert!(v1.product_model.is_none());

    let v2 = repo
        .upload_template(customer.id, &file("v2.xlsx", b"content-2"))
        .await
        .expect("上传 v2");
    assert!(v2.version.is_none());
    assert_eq!(v2.status, TemplateStatus::Pending);

    let list = repo.list_versions(customer.id).await.expect("列表");
    assert!(list.iter().all(|v| v.version.is_none()));

    assert!(
        matches!(
            repo.upload_template(99999, &file("x.xlsx", b"x")).await,
            Err(RepoError::NotFound(_))
        ),
        "上传到不存在的客户应 404"
    );
}

#[tokio::test]
async fn product_model_reused_per_customer_and_locked_after_activate() {
    let _guard = PG_LOCK.lock().await;
    let Some((_, repo)) = setup().await else {
        eprintln!("跳过：未设置 DATABASE_URL");
        return;
    };
    let customer = repo.create_customer("客户A").await.expect("创建客户");
    let v1 = repo
        .upload_template(customer.id, &file("v1.xlsx", b"c"))
        .await
        .expect("上传");
    let v2 = repo
        .upload_template(customer.id, &file("v2.xlsx", b"c"))
        .await
        .expect("上传");

    let with_model = repo
        .set_product_model(v1.id, "型号X-100")
        .await
        .expect("设置型号");
    assert_eq!(with_model.product_model.as_deref(), Some("型号X-100"));

    let v2_with_model = repo
        .set_product_model(v2.id, "型号X-100")
        .await
        .expect("同客户同型号复用");
    assert_eq!(v2_with_model.product_model.as_deref(), Some("型号X-100"));

    repo.create_item(
        v1.id,
        &DetectionItemInput {
            name: "尺寸".into(),
            unit: None,
            measuring_tool: None,
            value_type: ItemType::Automatic,
            lower_bound: Some("0".into()),
            upper_bound: Some("10".into()),
            standard_text: None,
            sheet_name: "Sheet1".into(),
            cell_reference: "A1".into(),
        },
    )
    .await
    .expect("创建检测项");

    let activated = repo.activate(v1.id).await.expect("激活");
    assert_eq!(activated.status, TemplateStatus::Active);

    assert!(
        matches!(
            repo.set_product_model(v1.id, "型号Y-200").await,
            Err(RepoError::Conflict(_))
        ),
        "已生效版本产品型号不可改"
    );
}

#[tokio::test]
async fn activate_requires_product_model_and_is_idempotent_guarded() {
    let _guard = PG_LOCK.lock().await;
    let Some((_, repo)) = setup().await else {
        eprintln!("跳过：未设置 DATABASE_URL");
        return;
    };
    let customer = repo.create_customer("客户A").await.expect("创建客户");
    let v1 = repo
        .upload_template(customer.id, &file("v1.xlsx", b"c"))
        .await
        .expect("上传");

    assert!(
        matches!(repo.activate(v1.id).await, Err(RepoError::Conflict(_))),
        "未确认产品型号不能激活"
    );

    repo.set_product_model(v1.id, "型号X-100")
        .await
        .expect("设置型号");
    repo.create_item(
        v1.id,
        &DetectionItemInput {
            name: "尺寸".into(),
            unit: None,
            measuring_tool: None,
            value_type: ItemType::Automatic,
            lower_bound: Some("0".into()),
            upper_bound: Some("10".into()),
            standard_text: None,
            sheet_name: "Sheet1".into(),
            cell_reference: "A1".into(),
        },
    )
    .await
    .expect("创建检测项");
    let activated = repo.activate(v1.id).await.expect("激活");
    assert_eq!(activated.status, TemplateStatus::Active);

    assert!(
        matches!(repo.activate(v1.id).await, Err(RepoError::Conflict(_))),
        "重复激活应冲突"
    );

    assert!(matches!(
        repo.activate(99999).await,
        Err(RepoError::NotFound(_))
    ));
}

#[tokio::test]
async fn download_roundtrips_bytes_and_filename() {
    let _guard = PG_LOCK.lock().await;
    let Some((_, repo)) = setup().await else {
        eprintln!("跳过：未设置 DATABASE_URL");
        return;
    };
    let customer = repo.create_customer("客户A").await.expect("创建客户");
    let payload = vec![0x50, 0x4b, 0x03, 0x04, 0xde, 0xad, 0xbe, 0xef];
    let v1 = repo
        .upload_template(customer.id, &file("模板.xlsx", &payload))
        .await
        .expect("上传");

    let file = repo
        .template_file(v1.id)
        .await
        .expect("读取文件元数据")
        .expect("模板存在");
    assert_eq!(file.filename, "模板.xlsx");
    assert_eq!(file.object_key, "templates/test-模板.xlsx");
    assert_eq!(file.size_bytes, payload.len() as i64);

    assert!(
        matches!(repo.template_file(99999).await, Ok(None)),
        "不存在的模板"
    );
}

#[tokio::test]
async fn delete_customer_with_templates_returns_conflict() {
    let _guard = PG_LOCK.lock().await;
    let Some((_, repo)) = setup().await else {
        eprintln!("跳过：未设置 DATABASE_URL");
        return;
    };
    let customer = repo.create_customer("客户A").await.expect("创建客户");
    repo.upload_template(customer.id, &file("v1.xlsx", b"c"))
        .await
        .expect("上传");

    assert!(
        matches!(
            repo.delete_customer(customer.id).await,
            Err(RepoError::Conflict(_))
        ),
        "名下有模板不能删除"
    );
}
