use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use super::{
    Customer, DetectionItem, DetectionItemInput, ParseSuggestionStatus, ProductModel, Repo,
    RepoError, RepoResult, TemplateFile, TemplateParseSuggestion, TemplateStatus, TemplateVersion,
    validate_item,
};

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
    next_item_id: i64,
    customers: HashMap<i64, Customer>,
    product_models: HashMap<i64, MemProductModel>,
    templates: HashMap<i64, MemTemplate>,
    parse_suggestions: HashMap<i64, TemplateParseSuggestion>,
}

struct MemTemplate {
    customer_id: i64,
    product_model_id: Option<i64>,
    version: Option<i32>,
    status: TemplateStatus,
    file: TemplateFile,
    created_at: i64,
    items: HashMap<i64, DetectionItem>,
}

struct MemProductModel {
    customer_id: i64,
    name: String,
    normalized_name: String,
}

fn normalize_model_name(name: &str) -> Option<(String, String)> {
    let display = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if display.is_empty() {
        None
    } else {
        Some((display.clone(), display.to_lowercase()))
    }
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
        product_models: &HashMap<i64, MemProductModel>,
        id: i64,
        t: &MemTemplate,
    ) -> TemplateVersion {
        let model_name = t
            .product_model_id
            .and_then(|id| product_models.get(&id).map(|model| model.name.clone()));
        TemplateVersion {
            id,
            customer_id: t.customer_id,
            product_model: model_name,
            version: t.version,
            status: t.status,
            filename: t.file.filename.clone(),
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
            .filter(|(_, model)| model.customer_id == id)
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
        file: &TemplateFile,
    ) -> RepoResult<TemplateVersion> {
        let mut mem = self.lock();
        self.require_customer(&mem, customer_id)?;
        if mem
            .templates
            .values()
            .any(|t| t.file.object_key == file.object_key)
        {
            return Err(RepoError::conflict("模板对象键冲突，请重试"));
        }
        mem.next_template_id += 1;
        let id = mem.next_template_id;
        let template = MemTemplate {
            customer_id,
            product_model_id: None,
            version: None,
            status: TemplateStatus::Pending,
            file: file.clone(),
            created_at: self.now(),
            items: HashMap::new(),
        };
        mem.templates.insert(id, template);
        Ok(Self::to_version(
            &mem.product_models,
            id,
            mem.templates.get(&id).expect("刚插入"),
        ))
    }

    async fn list_product_models(&self, search: Option<&str>) -> RepoResult<Vec<ProductModel>> {
        let mem = self.lock();
        let search = search.and_then(normalize_model_name).map(|(_, key)| key);
        let mut out: Vec<_> = mem
            .product_models
            .iter()
            .filter(|(_, model)| {
                search
                    .as_ref()
                    .is_none_or(|query| model.normalized_name.contains(query))
            })
            .map(|(id, model)| ProductModel {
                id: *id,
                customer_id: model.customer_id,
                name: model.name.clone(),
            })
            .collect();
        out.sort_by_key(|model| model.id);
        Ok(out)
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
        let Some((name, normalized_name)) = normalize_model_name(name) else {
            return Err(RepoError::conflict("产品型号不能为空"));
        };
        let (customer_id, status, current_model_id, current_version) = mem
            .templates
            .get(&template_id)
            .map(|t| (t.customer_id, t.status, t.product_model_id, t.version))
            .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        if status != TemplateStatus::Pending {
            return Err(RepoError::conflict(format!(
                "模板 {template_id} 不是待确认状态"
            )));
        }
        let model_id = match mem
            .product_models
            .iter()
            .find(|(_, model)| model.normalized_name == normalized_name)
        {
            Some((id, model)) if model.customer_id == customer_id => *id,
            Some(_) => {
                return Err(RepoError::conflict("产品型号已属于其他客户"));
            }
            None => {
                mem.next_model_id += 1;
                let mid = mem.next_model_id;
                mem.product_models.insert(
                    mid,
                    MemProductModel {
                        customer_id,
                        name,
                        normalized_name,
                    },
                );
                mid
            }
        };
        let version = if current_model_id == Some(model_id) {
            current_version
        } else {
            mem.templates
                .values()
                .filter(|t| t.product_model_id == Some(model_id))
                .filter_map(|t| t.version)
                .max()
                .unwrap_or(0)
                .checked_add(1)
        };
        {
            let template = mem
                .templates
                .get_mut(&template_id)
                .expect("刚检查过模板存在");
            template.product_model_id = Some(model_id);
            template.version = version;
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
        if template.items.is_empty() {
            return Err(RepoError::conflict("模板至少需要一个检测项才能生效"));
        }
        let model_id = template.product_model_id.expect("刚检查过型号");
        for other in mem.templates.values_mut() {
            if other.product_model_id == Some(model_id) && other.status == TemplateStatus::Active {
                other.status = TemplateStatus::Superseded;
            }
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

    async fn template_file(&self, id: i64) -> RepoResult<Option<TemplateFile>> {
        let mem = self.lock();
        Ok(mem.templates.get(&id).map(|t| t.file.clone()))
    }

    async fn list_items(&self, template_id: i64) -> RepoResult<Vec<DetectionItem>> {
        let mem = self.lock();
        let t = mem
            .templates
            .get(&template_id)
            .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        let mut out: Vec<_> = t.items.values().cloned().collect();
        out.sort_by_key(|i| i.id);
        Ok(out)
    }

    async fn create_item(
        &self,
        template_id: i64,
        item: &DetectionItemInput,
    ) -> RepoResult<DetectionItem> {
        validate_item(item)?;
        let mut mem = self.lock();
        let next_id = mem.next_item_id + 1;
        mem.next_item_id = next_id;
        let t = mem
            .templates
            .get_mut(&template_id)
            .ok_or_else(|| RepoError::not_found(format!("模板 {template_id}")))?;
        if t.status == TemplateStatus::Superseded {
            return Err(RepoError::conflict("已替代的模板不可编辑"));
        }
        if t.items
            .values()
            .any(|i| i.sheet_name == item.sheet_name && i.cell_reference == item.cell_reference)
        {
            return Err(RepoError::conflict("目标单元格已被其他检测项使用"));
        }
        let value = DetectionItem {
            id: next_id,
            template_id,
            name: item.name.trim().to_string(),
            unit: item.unit.clone(),
            measuring_tool: item.measuring_tool.clone(),
            value_type: item.value_type,
            lower_bound: item.lower_bound.clone(),
            upper_bound: item.upper_bound.clone(),
            standard_text: item.standard_text.clone(),
            sheet_name: item.sheet_name.trim().to_string(),
            cell_reference: item.cell_reference.trim().to_string(),
        };
        t.items.insert(value.id, value.clone());
        Ok(value)
    }

    async fn update_item(&self, id: i64, item: &DetectionItemInput) -> RepoResult<DetectionItem> {
        validate_item(item)?;
        let mut mem = self.lock();
        let (template_id, status) = mem
            .templates
            .values()
            .find_map(|t| t.items.get(&id).map(|i| (i.template_id, t.status)))
            .ok_or_else(|| RepoError::not_found(format!("检测项 {id}")))?;
        if status == TemplateStatus::Superseded {
            return Err(RepoError::conflict("已替代的模板不可编辑"));
        }
        let t = mem.templates.get_mut(&template_id).unwrap();
        if t.items.values().any(|i| {
            i.id != id && i.sheet_name == item.sheet_name && i.cell_reference == item.cell_reference
        }) {
            return Err(RepoError::conflict("目标单元格已被其他检测项使用"));
        }
        let value = DetectionItem {
            id,
            template_id,
            name: item.name.trim().to_string(),
            unit: item.unit.clone(),
            measuring_tool: item.measuring_tool.clone(),
            value_type: item.value_type,
            lower_bound: item.lower_bound.clone(),
            upper_bound: item.upper_bound.clone(),
            standard_text: item.standard_text.clone(),
            sheet_name: item.sheet_name.trim().to_string(),
            cell_reference: item.cell_reference.trim().to_string(),
        };
        t.items.insert(id, value.clone());
        Ok(value)
    }

    async fn delete_item(&self, id: i64) -> RepoResult<()> {
        let mut mem = self.lock();
        let (template_id, status) = mem
            .templates
            .values()
            .find_map(|t| t.items.get(&id).map(|i| (i.template_id, t.status)))
            .ok_or_else(|| RepoError::not_found(format!("检测项 {id}")))?;
        if status == TemplateStatus::Superseded {
            return Err(RepoError::conflict("已替代的模板不可编辑"));
        }
        mem.templates
            .get_mut(&template_id)
            .unwrap()
            .items
            .remove(&id);
        Ok(())
    }

    async fn save_parse_suggestion(
        &self,
        template_id: i64,
        product_model: Option<&str>,
        items: &[DetectionItemInput],
        source_text: Option<&str>,
    ) -> RepoResult<()> {
        for item in items {
            validate_item(item)?;
        }
        let mut mem = self.lock();
        if !mem.templates.contains_key(&template_id) {
            return Err(RepoError::not_found(format!("模板 {template_id}")));
        }
        mem.parse_suggestions.insert(
            template_id,
            TemplateParseSuggestion {
                template_id,
                status: ParseSuggestionStatus::Completed,
                product_model: product_model.map(str::to_string),
                items: items.to_vec(),
                source_text: source_text.map(str::to_string),
                error: None,
            },
        );
        Ok(())
    }

    async fn save_parse_failure(&self, template_id: i64, error: &str) -> RepoResult<()> {
        let mut mem = self.lock();
        if !mem.templates.contains_key(&template_id) {
            return Err(RepoError::not_found(format!("模板 {template_id}")));
        }
        mem.parse_suggestions.insert(
            template_id,
            TemplateParseSuggestion {
                template_id,
                status: ParseSuggestionStatus::Failed,
                product_model: None,
                items: Vec::new(),
                source_text: None,
                error: Some(error.to_string()),
            },
        );
        Ok(())
    }

    async fn get_parse_suggestion(
        &self,
        template_id: i64,
    ) -> RepoResult<Option<TemplateParseSuggestion>> {
        let mem = self.lock();
        if !mem.templates.contains_key(&template_id) {
            return Err(RepoError::not_found(format!("模板 {template_id}")));
        }
        Ok(mem.parse_suggestions.get(&template_id).cloned())
    }
}
