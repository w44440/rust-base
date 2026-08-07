use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepSeekConfig {
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

pub struct DeepSeekClient {
    config: DeepSeekConfig,
    http: reqwest::Client,
}

impl DeepSeekClient {
    pub fn new(config: DeepSeekConfig) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !config.endpoint.trim().is_empty(),
            "DeepSeek endpoint 未配置"
        );
        anyhow::ensure!(!config.model.trim().is_empty(), "DeepSeek model 未配置");
        anyhow::ensure!(!config.api_key.trim().is_empty(), "DeepSeek API key 未配置");
        Ok(Self {
            config,
            http: reqwest::Client::new(),
        })
    }

    pub async fn chat(&self, messages: &[ChatMessage]) -> anyhow::Result<String> {
        anyhow::ensure!(!messages.is_empty(), "DeepSeek 消息不能为空");
        let response = self
            .http
            .post(&self.config.endpoint)
            .bearer_auth(&self.config.api_key)
            .json(&ChatRequest {
                model: &self.config.model,
                messages,
            })
            .send()
            .await
            .context("请求 DeepSeek 失败")?
            .error_for_status()
            .context("DeepSeek 返回错误状态")?
            .json::<ChatResponse>()
            .await
            .context("解析 DeepSeek 响应失败")?;

        response
            .choices
            .into_iter()
            .next()
            .map(|choice| choice.message.content)
            .context("DeepSeek 返回为空")
    }
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: ChatMessage,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_openai_compatible_request() {
        let messages = [ChatMessage {
            role: "user".to_string(),
            content: "你好".to_string(),
        }];
        let value = serde_json::to_value(ChatRequest {
            model: "deepseek-chat",
            messages: &messages,
        })
        .unwrap();
        assert_eq!(value["model"], "deepseek-chat");
        assert_eq!(value["messages"][0]["role"], "user");
        assert_eq!(value["messages"][0]["content"], "你好");
    }

    #[test]
    fn deserializes_assistant_content() {
        let response: ChatResponse = serde_json::from_value(serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "你好！"}}]
        }))
        .unwrap();
        assert_eq!(response.choices[0].message.content, "你好！");
    }
}
