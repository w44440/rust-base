use async_trait::async_trait;
use sqlx::PgPool;

/// 数据库连通性探测的抽象，便于测试注入假实现。
#[async_trait]
pub trait Pinger: Send + Sync {
    async fn ping(&self) -> anyhow::Result<()>;
}

pub struct PgPinger(pub PgPool);

#[async_trait]
impl Pinger for PgPinger {
    async fn ping(&self) -> anyhow::Result<()> {
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.0)
            .await
            .map(|_| ())
            .map_err(Into::into)
    }
}
