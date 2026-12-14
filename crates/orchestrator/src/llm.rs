use std::future::Future;
use std::pin::Pin;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{LlmProvider, OrchestratorError};

const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InlineImage {
    pub mime_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LlmMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<InlineImage>,
}

impl LlmMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            images: Vec::new(),
        }
    }

    pub fn user_with_image(content: impl Into<String>, image: InlineImage) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
            images: vec![image],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmRequest {
    pub system_instruction: Option<String>,
    pub messages: Vec<LlmMessage>,
    pub tools: Vec<ToolSpec>,
    pub json_mode: bool,
    #[serde(default)]
    pub force_tool_call: bool,
    #[serde(default)]
    pub thinking_level: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LlmResponse {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
}

pub trait LlmClient: Send + Sync {
    fn generate<'a>(
        &'a self,
        request: LlmRequest,
    ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, OrchestratorError>> + Send + 'a>>;
}

#[derive(Debug, Clone)]
pub struct GeminiClient {
    http: Client,
    api_key: String,
    model: String,
    base_url: String,
}

impl GeminiClient {
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Result<Self, OrchestratorError> {
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(OrchestratorError::MissingApiKey("gemini".to_string()));
        }
        Ok(Self {
            http: Client::new(),
            api_key,
            model: model.into(),
            base_url: DEFAULT_GEMINI_BASE_URL.to_string(),
        })
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    pub fn build_payload(&self, request: &LlmRequest) -> Value {
        let contents: Vec<Value> = request
            .messages
            .iter()
            .map(|msg| {
                let role = match msg.role.as_str() {
                    "assistant" | "model" => "model",
                    _ => "user",
                };
                let mut parts = vec![json!({ "text": msg.content })];
                for img in &msg.images {
                    parts.push(json!({
                        "inlineData": {
                            "mimeType": img.mime_type,
                            "data": img.data_base64,
                        }
                    }));
                }
                json!({
                    "role": role,
                    "parts": parts
                })
            })
            .collect();

        let mut body = serde_json::Map::new();
        body.insert("contents".to_string(), Value::Array(contents));

        if let Some(system) = &request.system_instruction
            && !system.trim().is_empty()
        {
            body.insert(
                "systemInstruction".to_string(),
                json!({ "parts": [{ "text": system }] }),
            );
        }

        if !request.tools.is_empty() {
            let declarations: Vec<Value> = request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    })
                })
                .collect();
            body.insert(
                "tools".to_string(),
                json!([{ "functionDeclarations": declarations }]),
            );
            if request.force_tool_call {
                body.insert(
                    "toolConfig".to_string(),
                    json!({ "functionCallingConfig": { "mode": "ANY" } }),
                );
            }
        }

        let mut gen_config = serde_json::Map::new();
        if request.json_mode {
            gen_config.insert(
                "responseMimeType".to_string(),
                Value::String("application/json".to_string()),
            );
        }
        if request.force_tool_call {
            gen_config.insert("temperature".to_string(), json!(0.1));
        }
        if let Some(level) = &request.thinking_level
            && !level.trim().is_empty()
        {
            gen_config.insert(
                "thinkingConfig".to_string(),
                json!({ "thinkingLevel": level }),
            );
        }
        if !gen_config.is_empty() {
            body.insert("generationConfig".to_string(), Value::Object(gen_config));
        }

        Value::Object(body)
    }

    pub fn parse_response_payload(payload: &Value) -> Result<LlmResponse, OrchestratorError> {
        let parts = payload
            .get("candidates")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|cand| cand.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(|parts| parts.as_array())
            .ok_or_else(|| {
                OrchestratorError::InvalidLlmResponse(
                    "Gemini response missing candidates[0].content.parts".to_string(),
                )
            })?;

        let mut text_segments = Vec::new();
        let mut tool_calls = Vec::new();

        for part in parts {
            if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                text_segments.push(text.to_string());
            }
            if let Some(func_call) = part.get("functionCall") {
                let name = func_call
                    .get("name")
                    .and_then(|n| n.as_str())
                    .ok_or_else(|| {
                        OrchestratorError::InvalidLlmResponse(
                            "Gemini functionCall missing name".to_string(),
                        )
                    })?
                    .to_string();
                let arguments = func_call.get("args").cloned().unwrap_or_else(|| json!({}));
                tool_calls.push(ToolCall { name, arguments });
            }
        }

        let text = if text_segments.is_empty() {
            None
        } else {
            Some(text_segments.join("\n"))
        };

        Ok(LlmResponse { text, tool_calls })
    }
}

impl LlmClient for GeminiClient {
    fn generate<'a>(
        &'a self,
        request: LlmRequest,
    ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, OrchestratorError>> + Send + 'a>> {
        Box::pin(async move {
            let url = format!("{}/models/{}:generateContent", self.base_url, self.model);
            let mut active_request = request;

            for attempt in 0..2 {
                let payload = self.build_payload(&active_request);
                let response = self
                    .http
                    .post(&url)
                    .header("x-goog-api-key", &self.api_key)
                    .json(&payload)
                    .send()
                    .await
                    .map_err(|e| OrchestratorError::Http(e.to_string()))?;

                let status = response.status();
                let raw_text = response
                    .text()
                    .await
                    .map_err(|e| OrchestratorError::Http(e.to_string()))?;

                if status.is_success() {
                    let json_val: Value = serde_json::from_str(&raw_text)
                        .map_err(|e| OrchestratorError::InvalidLlmResponse(e.to_string()))?;
                    return Self::parse_response_payload(&json_val);
                }

                if attempt == 0
                    && status.as_u16() == 400
                    && active_request.thinking_level.is_some()
                    && (raw_text.contains("thinkingConfig") || raw_text.contains("thinkingLevel"))
                {
                    active_request.thinking_level = None;
                    continue;
                }

                return Err(OrchestratorError::LlmApi(format!(
                    "Gemini HTTP {status}: {raw_text}"
                )));
            }

            Err(OrchestratorError::LlmApi(
                "Gemini request failed after retry".to_string(),
            ))
        })
    }
}

#[derive(Debug, Clone)]
pub struct OpenAiCompatibleClient {
    http: Client,
    api_key: String,
    model: String,
    base_url: String,
}

impl OpenAiCompatibleClient {
    pub fn new(
        api_key: impl Into<String>,
        model: impl Into<String>,
        base_url: Option<String>,
    ) -> Result<Self, OrchestratorError> {
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(OrchestratorError::MissingApiKey(
                "openai_compatible".to_string(),
            ));
        }
        let resolved_base = base_url
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_OPENAI_BASE_URL.to_string());
        Ok(Self {
            http: Client::new(),
            api_key,
            model: model.into(),
            base_url: resolved_base.trim_end_matches('/').to_string(),
        })
    }

    pub fn build_payload(&self, request: &LlmRequest) -> Value {
        let mut messages = Vec::new();
        if let Some(system) = &request.system_instruction
            && !system.trim().is_empty()
        {
            messages.push(json!({
                "role": "system",
                "content": system
            }));
        }
        for msg in &request.messages {
            if msg.images.is_empty() {
                messages.push(json!({
                    "role": msg.role,
                    "content": msg.content
                }));
            } else {
                let mut parts = vec![json!({
                    "type": "text",
                    "text": msg.content
                })];
                for img in &msg.images {
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:{};base64,{}", img.mime_type, img.data_base64)
                        }
                    }));
                }
                messages.push(json!({
                    "role": msg.role,
                    "content": parts
                }));
            }
        }

        let mut body = serde_json::Map::new();
        body.insert("model".to_string(), json!(self.model));
        body.insert("messages".to_string(), Value::Array(messages));

        if !request.tools.is_empty() {
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        }
                    })
                })
                .collect();
            body.insert("tools".to_string(), Value::Array(tools));
            if request.force_tool_call {
                body.insert("tool_choice".to_string(), json!("required"));
                body.insert("temperature".to_string(), json!(0.1));
            }
        }

        if request.json_mode {
            body.insert(
                "response_format".to_string(),
                json!({ "type": "json_object" }),
            );
        }

        Value::Object(body)
    }

    pub fn parse_response_payload(payload: &Value) -> Result<LlmResponse, OrchestratorError> {
        let message = payload
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .and_then(|choice| choice.get("message"))
            .ok_or_else(|| {
                OrchestratorError::InvalidLlmResponse(
                    "OpenAI response missing choices[0].message".to_string(),
                )
            })?;

        let text = message
            .get("content")
            .and_then(|c| c.as_str())
            .map(|s| s.to_string());

        let mut tool_calls = Vec::new();
        if let Some(raw_calls) = message.get("tool_calls").and_then(|tc| tc.as_array()) {
            for call in raw_calls {
                let func = call.get("function").ok_or_else(|| {
                    OrchestratorError::InvalidLlmResponse(
                        "OpenAI tool_call missing function field".to_string(),
                    )
                })?;
                let name = func
                    .get("name")
                    .and_then(|n| n.as_str())
                    .ok_or_else(|| {
                        OrchestratorError::InvalidLlmResponse(
                            "OpenAI tool_call missing function.name".to_string(),
                        )
                    })?
                    .to_string();
                let args_val = func.get("arguments");
                let arguments = match args_val {
                    Some(Value::String(raw_args)) => serde_json::from_str(raw_args)
                        .map_err(|e| OrchestratorError::InvalidLlmResponse(e.to_string()))?,
                    Some(other) => other.clone(),
                    None => json!({}),
                };
                tool_calls.push(ToolCall { name, arguments });
            }
        }

        Ok(LlmResponse { text, tool_calls })
    }
}

impl LlmClient for OpenAiCompatibleClient {
    fn generate<'a>(
        &'a self,
        request: LlmRequest,
    ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, OrchestratorError>> + Send + 'a>> {
        Box::pin(async move {
            let url = format!("{}/chat/completions", self.base_url);
            let payload = self.build_payload(&request);
            let response = self
                .http
                .post(&url)
                .bearer_auth(&self.api_key)
                .json(&payload)
                .send()
                .await
                .map_err(|e| OrchestratorError::Http(e.to_string()))?;

            let status = response.status();
            let raw_text = response
                .text()
                .await
                .map_err(|e| OrchestratorError::Http(e.to_string()))?;

            if !status.is_success() {
                return Err(OrchestratorError::LlmApi(format!(
                    "OpenAI-compatible HTTP {status}: {raw_text}"
                )));
            }

            let json_val: Value = serde_json::from_str(&raw_text)
                .map_err(|e| OrchestratorError::InvalidLlmResponse(e.to_string()))?;
            Self::parse_response_payload(&json_val)
        })
    }
}

#[derive(Debug, Clone)]
pub enum HttpLlmClient {
    Gemini(GeminiClient),
    OpenAiCompatible(OpenAiCompatibleClient),
}

impl HttpLlmClient {
    pub fn from_provider(
        provider: LlmProvider,
        model: impl Into<String>,
        api_key: impl Into<String>,
        base_url: Option<String>,
    ) -> Result<Self, OrchestratorError> {
        match provider {
            LlmProvider::Gemini => Ok(Self::Gemini(GeminiClient::new(api_key, model)?)),
            LlmProvider::OpenAiCompatible => Ok(Self::OpenAiCompatible(
                OpenAiCompatibleClient::new(api_key, model, base_url)?,
            )),
        }
    }
}

impl LlmClient for HttpLlmClient {
    fn generate<'a>(
        &'a self,
        request: LlmRequest,
    ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, OrchestratorError>> + Send + 'a>> {
        match self {
            Self::Gemini(client) => client.generate(request),
            Self::OpenAiCompatible(client) => client.generate(request),
        }
    }
}
