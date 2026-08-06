//! 基于 Postgres 的持久化任务队列，以及不依赖外部服务的内存测试实现。

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum JobStatus {
    Pending,
    Processing,
    AwaitingConfirmation,
    Failed,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    pub payload: Value,
    pub status: JobStatus,
    pub attempts: i32,
    pub max_attempts: i32,
    pub run_at: i64,
    pub lease_owner: Option<String>,
    pub lease_until: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobOutcome {
    AwaitingConfirmation,
    Completed,
}

#[async_trait]
pub trait JobQueue: Send + Sync {
    async fn enqueue(
        &self,
        kind: &str,
        payload: Value,
        dedupe_key: Option<&str>,
        max_attempts: i32,
    ) -> anyhow::Result<Job>;

    async fn claim_next(&self, owner: &str, lease: Duration) -> anyhow::Result<Option<Job>>;

    async fn mark_outcome(&self, job_id: i64, outcome: JobOutcome) -> anyhow::Result<()>;

    async fn mark_failed(&self, job_id: i64, error: &str) -> anyhow::Result<()>;
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时间早于 1970")
        .as_secs() as i64
}

fn retry_delay(attempts: i32) -> i64 {
    2_i64.pow(attempts.clamp(0, 8) as u32).min(300)
}

pub struct PgJobQueue {
    pool: PgPool,
}

impl PgJobQueue {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    fn row_to_job(row: &sqlx::postgres::PgRow) -> Job {
        Job {
            id: row.get("id"),
            kind: row.get("kind"),
            payload: row.get("payload"),
            status: row.get("status"),
            attempts: row.get("attempts"),
            max_attempts: row.get("max_attempts"),
            run_at: row.get("run_at"),
            lease_owner: row.get("lease_owner"),
            lease_until: row.get("lease_until"),
            last_error: row.get("last_error"),
        }
    }
}

#[async_trait]
impl JobQueue for PgJobQueue {
    async fn enqueue(
        &self,
        kind: &str,
        payload: Value,
        dedupe_key: Option<&str>,
        max_attempts: i32,
    ) -> anyhow::Result<Job> {
        let row = sqlx::query(
            "INSERT INTO jobs (kind, payload, dedupe_key, max_attempts)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (kind, dedupe_key) WHERE dedupe_key IS NOT NULL
             DO UPDATE SET status = CASE WHEN jobs.status = 'failed' THEN 'pending' ELSE jobs.status END,
                           run_at = CASE WHEN jobs.status = 'failed' THEN extract(epoch from now())::bigint ELSE jobs.run_at END,
                           last_error = CASE WHEN jobs.status = 'failed' THEN NULL ELSE jobs.last_error END
             RETURNING id, kind, payload, status, attempts, max_attempts, run_at,
                       lease_owner, lease_until, last_error",
        )
        .bind(kind)
        .bind(payload)
        .bind(dedupe_key)
        .bind(max_attempts.max(1))
        .fetch_one(&self.pool)
        .await?;
        Ok(Self::row_to_job(&row))
    }

    async fn claim_next(&self, owner: &str, lease: Duration) -> anyhow::Result<Option<Job>> {
        let now = now_secs();
        let lease_until = now + lease.as_secs().max(1) as i64;
        sqlx::query(
            "UPDATE jobs SET status = 'failed', lease_owner = NULL, lease_until = NULL,
             last_error = COALESCE(last_error, '任务租约耗尽'), updated_at = $1
             WHERE status = 'processing' AND lease_until <= $1 AND attempts >= max_attempts",
        )
        .bind(now)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query(
            "WITH candidate AS (
                SELECT id FROM jobs
                WHERE (status = 'pending' AND run_at <= $1)
                   OR (status = 'processing' AND lease_until <= $1 AND attempts < max_attempts)
                ORDER BY run_at, id
                FOR UPDATE SKIP LOCKED
                LIMIT 1
             )
             UPDATE jobs j
             SET status = 'processing', attempts = attempts + 1,
                 lease_owner = $2, lease_until = $3, updated_at = $1
             FROM candidate c
             WHERE j.id = c.id
             RETURNING j.id, j.kind, j.payload, j.status, j.attempts, j.max_attempts,
                       j.run_at, j.lease_owner, j.lease_until, j.last_error",
        )
        .bind(now)
        .bind(owner)
        .bind(lease_until)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(Self::row_to_job))
    }

    async fn mark_outcome(&self, job_id: i64, outcome: JobOutcome) -> anyhow::Result<()> {
        let status = match outcome {
            JobOutcome::AwaitingConfirmation => JobStatus::AwaitingConfirmation,
            JobOutcome::Completed => JobStatus::Completed,
        };
        sqlx::query(
            "UPDATE jobs SET status = $1, lease_owner = NULL, lease_until = NULL,
             updated_at = $2 WHERE id = $3 AND status = 'processing'",
        )
        .bind(status)
        .bind(now_secs())
        .bind(job_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn mark_failed(&self, job_id: i64, error: &str) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE jobs
             SET status = CASE WHEN attempts >= max_attempts THEN 'failed' ELSE 'pending' END,
                 run_at = CASE WHEN attempts >= max_attempts THEN run_at ELSE $1 + LEAST(POWER(2, attempts), 300)::bigint END,
                 lease_owner = NULL, lease_until = NULL, last_error = $3, updated_at = $1
             WHERE id = $4 AND status = 'processing'",
        )
        .bind(now_secs())
        .bind(error)
        .bind(job_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[derive(Default)]
pub struct InMemoryJobQueue {
    inner: Mutex<MemoryJobs>,
}

#[derive(Default)]
struct MemoryJobs {
    next_id: i64,
    jobs: HashMap<i64, Job>,
    dedupe: HashMap<(String, String), i64>,
}

impl InMemoryJobQueue {
    pub fn get(&self, id: i64) -> Option<Job> {
        self.inner
            .lock()
            .expect("任务队列锁中毒")
            .jobs
            .get(&id)
            .cloned()
    }
}

#[async_trait]
impl JobQueue for InMemoryJobQueue {
    async fn enqueue(
        &self,
        kind: &str,
        payload: Value,
        dedupe_key: Option<&str>,
        max_attempts: i32,
    ) -> anyhow::Result<Job> {
        let mut mem = self.inner.lock().expect("任务队列锁中毒");
        if let Some(key) = dedupe_key
            && let Some(id) = mem
                .dedupe
                .get(&(kind.to_string(), key.to_string()))
                .copied()
        {
            let job = mem.jobs.get_mut(&id).expect("去重任务存在");
            if job.status == JobStatus::Failed {
                job.status = JobStatus::Pending;
                job.run_at = now_secs();
                job.last_error = None;
            }
            return Ok(job.clone());
        }
        mem.next_id += 1;
        let job = Job {
            id: mem.next_id,
            kind: kind.to_string(),
            payload,
            status: JobStatus::Pending,
            attempts: 0,
            max_attempts: max_attempts.max(1),
            run_at: now_secs(),
            lease_owner: None,
            lease_until: None,
            last_error: None,
        };
        if let Some(key) = dedupe_key {
            mem.dedupe
                .insert((kind.to_string(), key.to_string()), job.id);
        }
        mem.jobs.insert(job.id, job.clone());
        Ok(job)
    }

    async fn claim_next(&self, owner: &str, lease: Duration) -> anyhow::Result<Option<Job>> {
        let mut mem = self.inner.lock().expect("任务队列锁中毒");
        let now = now_secs();
        for job in mem.jobs.values_mut() {
            if job.status == JobStatus::Processing
                && job.lease_until.is_some_and(|until| until <= now)
                && job.attempts >= job.max_attempts
            {
                job.status = JobStatus::Failed;
                job.lease_owner = None;
                job.lease_until = None;
                job.last_error = Some("任务租约耗尽".to_string());
            }
        }
        let id = mem
            .jobs
            .values()
            .filter(|job| {
                (job.status == JobStatus::Pending && job.run_at <= now)
                    || (job.status == JobStatus::Processing
                        && job.lease_until.is_some_and(|until| until <= now)
                        && job.attempts < job.max_attempts)
            })
            .min_by_key(|job| (job.run_at, job.id))
            .map(|job| job.id);
        let Some(id) = id else { return Ok(None) };
        let job = mem.jobs.get_mut(&id).expect("待领取任务存在");
        job.status = JobStatus::Processing;
        job.attempts += 1;
        job.lease_owner = Some(owner.to_string());
        job.lease_until = Some(now + lease.as_secs().max(1) as i64);
        Ok(Some(job.clone()))
    }

    async fn mark_outcome(&self, job_id: i64, outcome: JobOutcome) -> anyhow::Result<()> {
        let mut mem = self.inner.lock().expect("任务队列锁中毒");
        let job = mem.jobs.get_mut(&job_id).expect("任务存在");
        job.status = match outcome {
            JobOutcome::AwaitingConfirmation => JobStatus::AwaitingConfirmation,
            JobOutcome::Completed => JobStatus::Completed,
        };
        job.lease_owner = None;
        job.lease_until = None;
        Ok(())
    }

    async fn mark_failed(&self, job_id: i64, error: &str) -> anyhow::Result<()> {
        let mut mem = self.inner.lock().expect("任务队列锁中毒");
        let job = mem.jobs.get_mut(&job_id).expect("任务存在");
        job.status = if job.attempts >= job.max_attempts {
            JobStatus::Failed
        } else {
            JobStatus::Pending
        };
        if job.status == JobStatus::Pending {
            job.run_at = now_secs() + retry_delay(job.attempts);
        }
        job.last_error = Some(error.to_string());
        job.lease_owner = None;
        job.lease_until = None;
        Ok(())
    }
}

#[async_trait]
pub trait JobProcessor: Send + Sync {
    async fn process(&self, job: &Job) -> anyhow::Result<JobOutcome>;
}

pub struct Worker<Q: ?Sized, P: ?Sized> {
    pub queue: Arc<Q>,
    pub processor: Arc<P>,
    pub owner: String,
    pub lease: Duration,
}

impl<Q, P> Worker<Q, P>
where
    Q: JobQueue + ?Sized + 'static,
    P: JobProcessor + ?Sized + 'static,
{
    pub async fn run_once(&self) -> anyhow::Result<bool> {
        let Some(job) = self.queue.claim_next(&self.owner, self.lease).await? else {
            return Ok(false);
        };
        match self.processor.process(&job).await {
            Ok(outcome) => self.queue.mark_outcome(job.id, outcome).await?,
            Err(error) => self.queue.mark_failed(job.id, &error.to_string()).await?,
        }
        Ok(true)
    }

    /// 持续领取任务；具体业务处理器由后续模板解析/OCR 模块注入。
    pub async fn run_forever(&self, poll_interval: Duration) -> anyhow::Result<()> {
        loop {
            if !self.run_once().await? {
                tokio::time::sleep(poll_interval).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Complete;
    #[async_trait]
    impl JobProcessor for Complete {
        async fn process(&self, _: &Job) -> anyhow::Result<JobOutcome> {
            Ok(JobOutcome::Completed)
        }
    }

    #[tokio::test]
    async fn dedupe_and_worker_completion_are_idempotent() {
        let queue = Arc::new(InMemoryJobQueue::default());
        let first = queue
            .enqueue(
                "parse_template",
                serde_json::json!({"template_id": 7}),
                Some("7"),
                3,
            )
            .await
            .unwrap();
        let duplicate = queue
            .enqueue(
                "parse_template",
                serde_json::json!({"template_id": 7}),
                Some("7"),
                3,
            )
            .await
            .unwrap();
        assert_eq!(first.id, duplicate.id);

        let worker = Worker {
            queue: queue.clone(),
            processor: Arc::new(Complete),
            owner: "worker-a".to_string(),
            lease: Duration::from_secs(60),
        };
        assert!(worker.run_once().await.unwrap());
        assert!(!worker.run_once().await.unwrap());
        assert_eq!(queue.get(first.id).unwrap().status, JobStatus::Completed);
    }

    #[tokio::test]
    async fn expired_lease_can_be_reclaimed_and_failed_jobs_stop_after_limit() {
        let queue = InMemoryJobQueue::default();
        let job = queue.enqueue("ocr", Value::Null, None, 2).await.unwrap();
        let claimed = queue
            .claim_next("worker-a", Duration::from_secs(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(claimed.id, job.id);
        {
            let mut mem = queue.inner.lock().unwrap();
            mem.jobs.get_mut(&job.id).unwrap().lease_until = Some(now_secs() - 1);
        }
        assert!(
            queue
                .claim_next("worker-b", Duration::from_secs(1))
                .await
                .unwrap()
                .is_some()
        );
        queue.mark_failed(job.id, "永久失败").await.unwrap();
        assert_eq!(queue.get(job.id).unwrap().status, JobStatus::Failed);
    }

    #[tokio::test]
    async fn lease_is_reclaimable_at_the_exact_expiry_second() {
        let queue = InMemoryJobQueue::default();
        let job = queue.enqueue("ocr", Value::Null, None, 2).await.unwrap();
        let claimed = queue
            .claim_next("worker-a", Duration::from_secs(1))
            .await
            .unwrap()
            .unwrap();
        {
            let mut mem = queue.inner.lock().unwrap();
            mem.jobs.get_mut(&job.id).unwrap().lease_until = Some(now_secs());
        }

        let reclaimed = queue
            .claim_next("worker-b", Duration::from_secs(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reclaimed.id, claimed.id);
        assert_eq!(reclaimed.attempts, 2);
        assert_eq!(reclaimed.lease_owner.as_deref(), Some("worker-b"));
    }
}
