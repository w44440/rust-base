//! 模板解析供应商 seam。业务层只依赖结构化建议，不依赖 DeepSeek 协议。
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::repo::{DetectionItemInput, ItemType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateParseResult {
    pub product_model: Option<String>,
    pub items: Vec<DetectionItemInput>,
    pub source_text: Option<String>,
}

#[async_trait]
pub trait TemplateParser: Send + Sync {
    async fn parse(&self, filename: &str, bytes: &[u8]) -> anyhow::Result<TemplateParseResult>;
}

/// 只做 Excel 结构校验的本地 fallback；返回空建议，用户仍可完整手工配置。
#[derive(Default)]
pub struct LocalXlsxParser;

#[async_trait]
impl TemplateParser for LocalXlsxParser {
    async fn parse(&self, _filename: &str, bytes: &[u8]) -> anyhow::Result<TemplateParseResult> {
        anyhow::ensure!(bytes.starts_with(b"PK"), "不是有效的 xlsx 压缩包");
        Ok(TemplateParseResult {
            product_model: None,
            items: Vec::new(),
            source_text: None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct DeepSeekConfig {
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
}

pub struct DeepSeekParser {
    config: DeepSeekConfig,
    http: reqwest::Client,
    fallback: Arc<dyn TemplateParser>,
}

impl DeepSeekParser {
    pub fn new(config: DeepSeekConfig) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !config.endpoint.trim().is_empty(),
            "DeepSeek endpoint 未配置"
        );
        anyhow::ensure!(!config.model.trim().is_empty(), "DeepSeek model 未配置");
        anyhow::ensure!(!config.api_key.trim().is_empty(), "DeepSeek 凭证未配置");
        Ok(Self {
            config,
            http: reqwest::Client::new(),
            fallback: Arc::new(LocalXlsxParser),
        })
    }
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    response_format: ResponseFormat,
}
#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}
#[derive(Serialize)]
struct ResponseFormat {
    r#type: &'static str,
}
#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}
#[derive(Deserialize)]
struct Choice {
    message: Message,
}
#[derive(Deserialize)]
struct Message {
    content: String,
}

#[async_trait]
impl TemplateParser for DeepSeekParser {
    async fn parse(&self, filename: &str, bytes: &[u8]) -> anyhow::Result<TemplateParseResult> {
        self.fallback.parse(filename, bytes).await?;
        let prompt = format!(
            "分析 Excel 模板 {filename}，只返回 JSON：{{product_model: string|null, items: []}}。检测项必须包含 name、value_type、sheet_name、cell_reference；不确定标准时使用 record_only 并保留 standard_text。文件大小：{} 字节。",
            bytes.len()
        );
        let response = self
            .http
            .post(&self.config.endpoint)
            .bearer_auth(&self.config.api_key)
            .json(&ChatRequest {
                model: &self.config.model,
                messages: vec![ChatMessage {
                    role: "user",
                    content: &prompt,
                }],
                response_format: ResponseFormat {
                    r#type: "json_object",
                },
            })
            .send()
            .await?
            .error_for_status()?
            .json::<ChatResponse>()
            .await?;
        let content = response
            .choices
            .first()
            .ok_or_else(|| anyhow::anyhow!("DeepSeek 返回为空"))?
            .message
            .content
            .clone();
        Ok(serde_json::from_str(&content)?)
    }
}

#[allow(dead_code)]
fn _default_item_shape() -> DetectionItemInput {
    DetectionItemInput {
        name: String::new(),
        unit: None,
        measuring_tool: None,
        value_type: ItemType::RecordOnly,
        lower_bound: None,
        upper_bound: None,
        standard_text: None,
        sheet_name: String::new(),
        cell_reference: String::new(),
    }
}
