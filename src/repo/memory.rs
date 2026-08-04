use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use super::{Customer, ExcelFile, Repo, RepoError, RepoResult, TemplateStatus, TemplateVersion};

/// 内存实现：供测试注入，行为与 Postgres 实现保持一致。
#[derive(Default)]
pub struct InMemoryRepo {
    inner: Mutex<Mem>,
}

#[derive(Default)]
struct Mem {
    next_customer_id: i64,
    next_model_id: i64,
    next_template_id: i64,
    customers: HashMap<i64, Customer>,
    product_models: HashMap<i64, (i64, String)>,
    templates: HashMap<i64, MemTemplate>,
}

struct MemTemplate {
    customer_id: i64,
    product_model_id: Option<i64>,
    version: i32,
    status: TemplateStatus,
    filename: String,
    file: Vec<u8>,
    created_at: i64,
}

impl InMemoryRepo {
    fn lock(&self) -> MutexGuard<'_, Mem> {
        self.inner.lock().expect("repo 锁中毒")
    }

    fn now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("系统时间早于 1970")
            .as_secs() as i64
    }

    fn to_version(
        product_models: &HashMap<i64, (i64, String)>,
        id: i64,
        t: &MemTemplate,
    ) -> TemplateVersion {
        let model_name = t
            .product_model_id
            .and_then(|id| product_models.get(&id).map(|(_, name)| name.clone()));
        TemplateVersion {
            id,
            customer_id: t.customer_id,
            product_model: model_name,
            version: t.version,
            status: t.status,
            filename: t.filename.clone(),
            created_at: t.created_at,
        }
    }
}

impl InMemoryRepo {
    fn require_customer(&self, mem: &Mem, id: i64) -> Result<(), RepoError> {
        if mem.customers.contains_key(&id) {
            Ok(())
        } else {
            Err(RepoError::not_found(format!("客户 {id}")))
        }
    }
}

#[async_trait::async_trait]
impl Repo for InMemoryRepo {
    async fn list_customers(&self) -> RepoResult<Vec<Customer>> {
        let mut out: Vec<_> = self.lock().customers.values().cloned().collect();
        out.sort_by_key(|c| c.id);
        Ok(out)
    }

    async fn create_customer(&self, name: &str) -> RepoResult<Customer> {
        let mut mem = self.lock();
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(RepoError::conflict("客户名称不能为空"));
        }
        if mem.customers.values().any(|c| c.name == name) {
            return Err(RepoError::conflict(format!("客户 {name:?} 已存在")));
        }
        mem.next_customer_id += 1;
        let customer = Customer {
            id: mem.next_customer_id,
            name,
            created_at: self.now(),
        };
        mem.customers.insert(customer.id, customer.clone());
        Ok(customer)
    }

    async fn rename_customer(&self, id: i64, name: &str) -> RepoResult<Customer> {
        let mut mem = self.lock();
        if !mem.customers.contains_key(&id) {
            return Err(RepoError::not_found(format!("客户 {id}")));
        }
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(RepoError::conflict("客户名称不能为空"));
        }
        if mem.customers.values().any(|c| c.id != id && c.name == name) {
            return Err(RepoError::conflict(format!("客户 {name:?} 已存在")));
        }
        let customer = mem.customers.get_mut(&id).expect("刚检查过存在");
        customer.name = name;
        Ok(customer.clone())
    }

    async fn delete_customer(&self, id: i64) -> RepoResult<()> {
        let mut mem = self.lock();
        if !mem.customers.contains_key(&id) {
            return Err(RepoError::not_found(format!("客户 {id}")));
        }
        if mem.templates.values().any(|t| t.customer_id == id) {
            return Err(RepoError::conflict(format!(
                "客户 {id} 名下仍有模板，不能删除"
            )));
        }
        mem.customers.remove(&id);
        let models: Vec<_> = mem
            .product_models
            .iter()
            .filter(|(_, (cid, _))| *cid == id)
            .map(|(mid, _)| *mid)
            .collect();
        for mid in models {
            mem.product_models.remove(&mid);
        }
        Ok(())
    }

    async fn upload_template(
        &self,
        customer_id: i64,
        filename: &str,
        file: &[u8],
    ) -> RepoResult<TemplateVersion> {
        let mut mem = self.lock();
        self.require_customer(&mem, customer_id)?;
        let version = mem
            .templates
            .values()
            .filter(|t| t.customer_id == customer_id)
            .map(|t| t.version)
            .max()
            .unwrap_or(0)
            + 1;
        mem.next_template_id += 1;
        let id = mem.next_template_id;
        let template = MemTemplate {
            customer_id,
            product_model_id: None,
            version,
            status: TemplateStatus::Pending,
            filename: filename.to_string(),
            file: file.to_vec(),
            created_at: self.now(),
        };
        mem.templates.insert(id, template);
        Ok(Self::to_version(
            &mem.product_models,
            id,
            mem.templates.get(&id).expect("刚插入"),
        ))
    }

    async fn list_versions(&self, customer_id: i64) -> RepoResult<Vec<TemplateVersion>> {
        let mem = self.lock();
        self.require_customer(&mem, customer_id)?;
        let mut out: Vec<_> = mem
            .templates
            .iter()
            .filter(|(_, t)| t.customer_id == customer_id)
            .map(|(id, t)| Self::to_version(&mem.product_models, *id, t))
            .collect();
        out.sort_by_key(|t| t.version);
        Ok(out)
    }

    async fn get_template(&self, id: i64) -> RepoResult<Option<TemplateVersion>> {
        let mem = self.lock();
        Ok(mem
            .templates
            .get(&id)
            .map(|t| Self::to_version(&mem.product_models, id, t)))
    }

    async fn set_product_model(&self, template_id: i64, name: &str) -> RepoResult<TemplateVersion> {
        let mut mem = self.lock();
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(RepoError::conflict("产品型号不能为空"));
        }
        let (customer_id, status) = mem
            .templates
            .get(&template_id)
            .map(|t| (t.customer_id, t.status))
            .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        if status == TemplateStatus::Active {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 已生效，产品型号不可再修改"
            )));
        }
        let key = (customer_id, name);
        let model_id = match mem
            .product_models
            .iter()
            .find(|(_, (cid, n))| *cid == key.0 && *n == key.1)
        {
            Some((id, _)) => *id,
            None => {
                mem.next_model_id += 1;
                let mid = mem.next_model_id;
                mem.product_models.insert(mid, key);
                mid
            }
        };
        {
            let template = mem
                .templates
                .get_mut(&template_id)
                .expect("刚检查过模板存在");
            template.product_model_id = Some(model_id);
        }
        Ok(Self::to_version(
            &mem.product_models,
            template_id,
            mem.templates.get(&template_id).expect("刚更新过"),
        ))
    }

    async fn activate(&self, template_id: i64) -> RepoResult<TemplateVersion> {
        let mut mem = self.lock();
        let template = mem
            .templates
            .get(&template_id)
            .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        if template.status == TemplateStatus::Active {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 已是已生效状态"
            )));
        }
        if template.product_model_id.is_none() {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 尚未确认产品型号，不能生效"
            )));
        }
        {
            let template = mem
                .templates
                .get_mut(&template_id)
                .expect("刚检查过模板存在");
            template.status = TemplateStatus::Active;
        }
        Ok(Self::to_version(
            &mem.product_models,
            template_id,
            mem.templates.get(&template_id).expect("刚更新过"),
        ))
    }

    async fn download(&self, id: i64) -> RepoResult<Option<ExcelFile>> {
        let mem = self.lock();
        Ok(mem.templates.get(&id).map(|t| ExcelFile {
            filename: t.filename.clone(),
            content: t.file.clone(),
        }))
    }
}
