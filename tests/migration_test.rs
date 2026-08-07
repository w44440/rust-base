use sqlx::postgres::PgPoolOptions;

#[tokio::test]
async fn migrations_apply_from_empty_schema_and_are_repeatable() {
    if std::env::var_os("CI").is_none() {
        dotenvy::from_filename_override(".env.test")
            .expect("数据库测试需要 .env.test；请从 .env.example 复制并指向专用测试库");
    }
    let database_url = std::env::var("DATABASE_URL")
        .expect("数据库测试需要在 .env.test 或 CI 中配置 DATABASE_URL");
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
        .expect("连接测试数据库失败");

    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await
        .expect("读取测试数据库名失败");
    assert!(
        database.ends_with("_test"),
        "拒绝重建非测试数据库 {database:?}；测试库名必须以 _test 结尾"
    );

    sqlx::query("DROP SCHEMA public CASCADE")
        .execute(&pool)
        .await
        .expect("重建测试 schema 失败");
    sqlx::query("CREATE SCHEMA public")
        .execute(&pool)
        .await
        .expect("创建测试 schema 失败");

    sqlx::migrate!().run(&pool).await.expect("首次迁移失败");
    sqlx::migrate!().run(&pool).await.expect("重复迁移失败");

    let probe: Option<String> = sqlx::query_scalar("SELECT to_regclass('migration_probe')::text")
        .fetch_one(&pool)
        .await
        .expect("检查占位表失败");
    assert_eq!(probe.as_deref(), Some("migration_probe"));
}
