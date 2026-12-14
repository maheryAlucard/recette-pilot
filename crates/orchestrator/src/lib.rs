pub mod executor;
pub mod llm;
pub mod planner;
pub mod replay;
pub mod session;

pub use executor::{
    Executor, ExecutorOutcome, ScenarioExecutionResult, browser_tool_specs, detect_human_gate,
    format_compact_snapshot,
};
pub use llm::{
    GeminiClient, HttpLlmClient, InlineImage, LlmClient, LlmMessage, LlmRequest, LlmResponse,
    OpenAiCompatibleClient, ToolCall, ToolSpec,
};
pub use planner::{
    ClassifiedFinding, FindingCategory, PlannedScenario, Planner, ReplanDecision,
};
pub use replay::{ReplayOutcome, ReplayRunner, ReplayStep};
pub use session::RoleSessionManager;

use recette_core::RunnerEvent;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error("Missing API key for provider {0}")]
    MissingApiKey(String),
    #[error("Event channel closed")]
    ChannelClosed,
    #[error("HTTP request failed: {0}")]
    Http(String),
    #[error("LLM API returned error: {0}")]
    LlmApi(String),
    #[error("Invalid LLM response: {0}")]
    InvalidLlmResponse(String),
    #[error("Unknown role '{0}'")]
    UnknownRole(String),
    #[error("Browser driver error: {0}")]
    Browser(#[from] recette_browser::BrowserError),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    Gemini,
    OpenAiCompatible,
}

impl LlmProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::OpenAiCompatible => "openai_compatible",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Gemini => "Gemini API",
            Self::OpenAiCompatible => "OpenAI-Compatible",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorConfig {
    pub provider: LlmProvider,
    pub planner_model: String,
    pub executor_model: String,
    pub openai_base_url: Option<String>,
    pub max_steps_per_scenario: usize,
    pub stall_threshold: usize,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            provider: LlmProvider::Gemini,
            planner_model: "gemini-4-neon".to_string(),
            executor_model: "gemini-4-hydrogen".to_string(),
            openai_base_url: None,
            max_steps_per_scenario: 25,
            stall_threshold: 3,
        }
    }
}

pub struct Orchestrator {
    pub config: OrchestratorConfig,
    event_tx: mpsc::Sender<RunnerEvent>,
}

impl Orchestrator {
    pub fn new(config: OrchestratorConfig, event_tx: mpsc::Sender<RunnerEvent>) -> Self {
        Self { config, event_tx }
    }

    pub async fn emit(&self, event: RunnerEvent) -> Result<(), OrchestratorError> {
        self.event_tx
            .send(event)
            .await
            .map_err(|_| OrchestratorError::ChannelClosed)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;

    use recette_browser::{BrowserDriver, BrowserError, InteractiveElement, PageSnapshot};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    struct MockLlmClient {
        responses: Mutex<VecDeque<LlmResponse>>,
        recorded_requests: Mutex<Vec<LlmRequest>>,
    }

    impl MockLlmClient {
        fn new(responses: Vec<LlmResponse>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                recorded_requests: Mutex::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<LlmRequest> {
            self.recorded_requests.lock().unwrap().clone()
        }
    }

    impl LlmClient for MockLlmClient {
        fn generate<'a>(
            &'a self,
            request: LlmRequest,
        ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, OrchestratorError>> + Send + 'a>>
        {
            Box::pin(async move {
                self.recorded_requests.lock().unwrap().push(request);
                let mut guard = self.responses.lock().unwrap();
                guard.pop_front().ok_or_else(|| {
                    OrchestratorError::InvalidLlmResponse("No mock response remaining".to_string())
                })
            })
        }
    }

    struct MockBrowserDriver {
        snapshot: PageSnapshot,
        actions: Vec<String>,
    }

    impl MockBrowserDriver {
        fn new(snapshot: PageSnapshot) -> Self {
            Self {
                snapshot,
                actions: Vec::new(),
            }
        }
    }

    impl BrowserDriver for MockBrowserDriver {
        fn navigate(&mut self, url: &str) -> Result<PageSnapshot, BrowserError> {
            self.actions.push(format!("navigate:{url}"));
            self.snapshot.url = url.to_string();
            Ok(self.snapshot.clone())
        }

        fn snapshot(&mut self) -> Result<PageSnapshot, BrowserError> {
            self.actions.push("snapshot".to_string());
            Ok(self.snapshot.clone())
        }

        fn click(&mut self, target: &str) -> Result<PageSnapshot, BrowserError> {
            self.actions.push(format!("click:{target}"));
            Ok(self.snapshot.clone())
        }

        fn fill(&mut self, target: &str, value: &str) -> Result<PageSnapshot, BrowserError> {
            self.actions.push(format!("fill:{target}={value}"));
            Ok(self.snapshot.clone())
        }

        fn select(&mut self, target: &str, option: &str) -> Result<PageSnapshot, BrowserError> {
            self.actions.push(format!("select:{target}={option}"));
            Ok(self.snapshot.clone())
        }

        fn press(&mut self, key: &str) -> Result<PageSnapshot, BrowserError> {
            self.actions.push(format!("press:{key}"));
            Ok(self.snapshot.clone())
        }

        fn wait_for(&mut self, condition: &str) -> Result<(), BrowserError> {
            self.actions.push(format!("wait_for:{condition}"));
            Ok(())
        }

        fn reload(&mut self) -> Result<PageSnapshot, BrowserError> {
            self.actions.push("reload".to_string());
            Ok(self.snapshot.clone())
        }

        fn screenshot(&mut self, label: &str) -> Result<String, BrowserError> {
            self.actions.push(format!("screenshot:{label}"));
            Ok(format!("evidence/{label}.png"))
        }

        fn capture_viewport_jpeg(&mut self, quality: u8) -> Result<String, BrowserError> {
            self.actions.push(format!("capture_viewport_jpeg:{quality}"));
            Ok("ZmFrZS1qcGVn".to_string())
        }

        fn click_at(&mut self, x: f64, y: f64) -> Result<PageSnapshot, BrowserError> {
            self.actions.push(format!("click_at:{x},{y}"));
            Ok(self.snapshot.clone())
        }
    }

    fn sample_snapshot(title: &str) -> PageSnapshot {
        PageSnapshot {
            url: "https://example.test/login".to_string(),
            title: title.to_string(),
            active_modal: None,
            alerts: Vec::new(),
            elements: vec![InteractiveElement {
                index: 0,
                role: "textbox".to_string(),
                label: "Email".to_string(),
                name: Some("email".to_string()),
                value: None,
                disabled: false,
                required: true,
            }],
        }
    }

    #[tokio::test]
    async fn executor_happy_path_records_traces_and_events() {
        let client = MockLlmClient::new(vec![
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "fill".to_string(),
                    arguments: json!({"target": "0", "value": "qa@example.test"}),
                }],
            },
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "screenshot".to_string(),
                    arguments: json!({"label": "after_login"}),
                }],
            },
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "complete_scenario".to_string(),
                    arguments: json!({"summary": "Logged in cleanly"}),
                }],
            },
        ]);

        let mut driver = MockBrowserDriver::new(sample_snapshot("Sign in"));
        let (tx, mut rx) = mpsc::channel(16);
        let executor = Executor::new(10, 3);
        let run_id = Uuid::new_v4();

        let result = executor
            .run_scenario(run_id, "SCEN-01", "Log in", &mut driver, &client, &tx)
            .await
            .unwrap();

        assert_eq!(
            result.outcome,
            ExecutorOutcome::Completed {
                summary: "Logged in cleanly".to_string()
            }
        );
        assert_eq!(result.traces.len(), 3);
        assert_eq!(result.screenshots, vec!["evidence/after_login.png"]);

        drop(tx);
        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        assert_eq!(events.len(), 4);
    }

    #[tokio::test]
    async fn executor_stops_on_budget_exhaustion() {
        let client = MockLlmClient::new(vec![
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "click".to_string(),
                    arguments: json!({"target": "0"}),
                }],
            },
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "reload".to_string(),
                    arguments: json!({}),
                }],
            },
        ]);

        let mut driver = MockBrowserDriver::new(sample_snapshot("Dashboard"));
        let (tx, _rx) = mpsc::channel(16);
        let executor = Executor::new(2, 3);

        let result = executor
            .run_scenario(
                Uuid::new_v4(),
                "SCEN-02",
                "Verify budget",
                &mut driver,
                &client,
                &tx,
            )
            .await
            .unwrap();

        assert_eq!(result.outcome, ExecutorOutcome::BudgetExhausted { max_steps: 2 });
        assert_eq!(result.traces.len(), 2);
    }

    #[tokio::test]
    async fn executor_detects_stall_on_repeated_calls() {
        let repeated = LlmResponse {
            text: None,
            tool_calls: vec![ToolCall {
                name: "click".to_string(),
                arguments: json!({"target": "0"}),
            }],
        };
        let client = MockLlmClient::new(vec![repeated.clone(), repeated.clone(), repeated]);

        let mut driver = MockBrowserDriver::new(sample_snapshot("Stuck Page"));
        let (tx, _rx) = mpsc::channel(16);
        let executor = Executor::new(10, 3);

        let result = executor
            .run_scenario(
                Uuid::new_v4(),
                "SCEN-03",
                "Click submit",
                &mut driver,
                &client,
                &tx,
            )
            .await
            .unwrap();

        assert!(matches!(result.outcome, ExecutorOutcome::Stalled { .. }));
        assert_eq!(result.traces.len(), 2);
    }

    #[tokio::test]
    async fn executor_pauses_on_captcha_snapshot_and_tool_call() {
        let client_unused = MockLlmClient::new(vec![]);
        let mut captcha_driver =
            MockBrowserDriver::new(sample_snapshot("Please complete reCAPTCHA"));
        let (tx, mut rx) = mpsc::channel(16);
        let executor = Executor::new(10, 3);

        let res1 = executor
            .run_scenario(
                Uuid::new_v4(),
                "SCEN-04",
                "Checkout",
                &mut captcha_driver,
                &client_unused,
                &tx,
            )
            .await
            .unwrap();
        assert!(matches!(res1.outcome, ExecutorOutcome::PausedForHuman { .. }));
        assert!(matches!(
            rx.recv().await,
            Some(RunnerEvent::HumanInterventionRequired { .. })
        ));

        let client_tool = MockLlmClient::new(vec![LlmResponse {
            text: None,
            tool_calls: vec![ToolCall {
                name: "request_human_intervention".to_string(),
                arguments: json!({"reason": "2FA SMS code required"}),
            }],
        }]);
        let mut normal_driver = MockBrowserDriver::new(sample_snapshot("Account Login"));
        let res2 = executor
            .run_scenario(
                Uuid::new_v4(),
                "SCEN-05",
                "Login with 2FA",
                &mut normal_driver,
                &client_tool,
                &tx,
            )
            .await
            .unwrap();
        assert_eq!(
            res2.outcome,
            ExecutorOutcome::PausedForHuman {
                reason: "2FA SMS code required".to_string()
            }
        );
    }

    #[tokio::test]
    async fn planner_parses_scenarios_and_five_finding_categories() {
        let scenarios_json = r#"```json
[
  {
    "code": "AUTH-01",
    "module_name": "Authentication",
    "title": "Valid user login",
    "objective": "Sign in as manager and reach dashboard",
    "expected_outcomes": ["Dashboard loads without 5xx"]
  }
]
```"#;
        let findings_json = r#"[
  {"category":"blocking_bug","title":"500 on save","description":"Server returned 500","http_status":500,"route":"/api/save"},
  {"category":"critical_bug","title":"Wrong total","description":"Tax calculation off"},
  {"category":"medium_bug","title":"Stale badge","description":"Counter lags"},
  {"category":"ui_ux_issue","title":"Clipped button","description":"Overflows on 820px"},
  {"category":"change_request","title":"Add CSV export","description":"Requested by QA","rationale":"Speeds up audits"}
]"#;

        let client = MockLlmClient::new(vec![
            LlmResponse {
                text: Some(scenarios_json.to_string()),
                tool_calls: Vec::new(),
            },
            LlmResponse {
                text: Some(findings_json.to_string()),
                tool_calls: Vec::new(),
            },
        ]);

        let planner = Planner::new();
        let scenarios = planner
            .generate_scenarios(&client, "User must log in and land on dashboard")
            .await
            .unwrap();
        assert_eq!(scenarios.len(), 1);
        assert_eq!(scenarios[0].code, "AUTH-01");

        let findings = planner
            .classify_findings(&client, "Save order", &[], &Default::default())
            .await
            .unwrap();
        assert_eq!(findings.len(), 5);
        assert_eq!(findings[0].category.display_label(), "Blocking Bug");
        assert_eq!(findings[1].category.display_label(), "Critical Bug");
        assert_eq!(findings[2].category.display_label(), "Medium Bug");
        assert_eq!(findings[3].category.display_label(), "UI/UX Issue");
        assert_eq!(
            findings[4].category.display_label(),
            "Change Request / Product Question"
        );
    }

    #[test]
    fn llm_payload_parsers_handle_gemini_and_openai_shapes() {
        let gemini_payload = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "Clicking submit" },
                        { "functionCall": { "name": "click", "args": { "target": "3" } } }
                    ]
                }
            }]
        });
        let gemini_resp = GeminiClient::parse_response_payload(&gemini_payload).unwrap();
        assert_eq!(gemini_resp.text.as_deref(), Some("Clicking submit"));
        assert_eq!(gemini_resp.tool_calls.len(), 1);
        assert_eq!(gemini_resp.tool_calls[0].name, "click");
        assert_eq!(gemini_resp.tool_calls[0].arguments["target"], "3");

        let openai_payload = json!({
            "choices": [{
                "message": {
                    "content": "Filling email",
                    "tool_calls": [{
                        "type": "function",
                        "function": {
                            "name": "fill",
                            "arguments": "{\"target\":\"0\",\"value\":\"a@b.com\"}"
                        }
                    }]
                }
            }]
        });
        let openai_resp = OpenAiCompatibleClient::parse_response_payload(&openai_payload).unwrap();
        assert_eq!(openai_resp.text.as_deref(), Some("Filling email"));
        assert_eq!(openai_resp.tool_calls.len(), 1);
        assert_eq!(openai_resp.tool_calls[0].name, "fill");
        assert_eq!(openai_resp.tool_calls[0].arguments["value"], "a@b.com");
    }

    #[test]
    fn role_session_manager_switches_and_logs_out_cleanly() {
        let mut accounts = std::collections::BTreeMap::new();
        accounts.insert(
            "gerant".to_string(),
            recette_core::AccountSpec {
                role: "Gérant".to_string(),
                email: "gerant@magasin.mg".to_string(),
                login_mode: "test_account_button".to_string(),
            },
        );
        accounts.insert(
            "magasinier".to_string(),
            recette_core::AccountSpec {
                role: "Magasinier".to_string(),
                email: "magasinier@magasin.mg".to_string(),
                login_mode: "email_password".to_string(),
            },
        );

        let mut mgr = RoleSessionManager::new(accounts);
        let mut driver = MockBrowserDriver::new(sample_snapshot("Login"));

        assert!(mgr.switch_role("gerant", "https://example.test", &mut driver).unwrap());
        assert!(!mgr.switch_role("gerant", "https://example.test", &mut driver).unwrap());
        assert!(mgr.switch_role("magasinier", "https://example.test", &mut driver).unwrap());

        assert_eq!(mgr.active_role(), Some("magasinier"));
        assert_eq!(
            driver.actions,
            vec![
                "navigate:https://example.test/login",
                "click:Gérant",
                "navigate:https://example.test/logout",
                "navigate:https://example.test/login",
                "fill:email=magasinier@magasin.mg",
                "press:Enter",
            ]
        );
    }

    struct FailingClickDriver {
        inner: MockBrowserDriver,
    }

    impl BrowserDriver for FailingClickDriver {
        fn navigate(&mut self, url: &str) -> Result<PageSnapshot, BrowserError> {
            self.inner.navigate(url)
        }
        fn snapshot(&mut self) -> Result<PageSnapshot, BrowserError> {
            self.inner.snapshot()
        }
        fn click(&mut self, _target: &str) -> Result<PageSnapshot, BrowserError> {
            Err(BrowserError::ActionFailed("Selector changed".to_string()))
        }
        fn fill(&mut self, target: &str, value: &str) -> Result<PageSnapshot, BrowserError> {
            self.inner.fill(target, value)
        }
        fn select(&mut self, target: &str, option: &str) -> Result<PageSnapshot, BrowserError> {
            self.inner.select(target, option)
        }
        fn press(&mut self, key: &str) -> Result<PageSnapshot, BrowserError> {
            self.inner.press(key)
        }
        fn wait_for(&mut self, condition: &str) -> Result<(), BrowserError> {
            self.inner.wait_for(condition)
        }
        fn reload(&mut self) -> Result<PageSnapshot, BrowserError> {
            self.inner.reload()
        }
        fn screenshot(&mut self, label: &str) -> Result<String, BrowserError> {
            self.inner.screenshot(label)
        }
        fn capture_viewport_jpeg(&mut self, quality: u8) -> Result<String, BrowserError> {
            self.inner.capture_viewport_jpeg(quality)
        }
        fn click_at(&mut self, x: f64, y: f64) -> Result<PageSnapshot, BrowserError> {
            self.inner.click_at(x, y)
        }
    }

    #[tokio::test]
    async fn replay_runner_runs_deterministically_and_falls_back_to_ai_on_selector_failure() {
        let runner = ReplayRunner::default();
        let (tx, _rx) = mpsc::channel(16);
        let mut vars = std::collections::BTreeMap::new();
        vars.insert("RUN_PREFIX".to_string(), "R2-".to_string());

        let steps = vec![
            ReplayStep {
                index: 1,
                action: "navigate".to_string(),
                target: Some("https://example.test/create".to_string()),
                value: None,
            },
            ReplayStep {
                index: 2,
                action: "fill".to_string(),
                target: Some("invoice_no".to_string()),
                value: Some("{{RUN_PREFIX}}T08".to_string()),
            },
        ];

        let mut driver = MockBrowserDriver::new(sample_snapshot("Create"));
        let res = runner
            .replay_scenario(
                Uuid::new_v4(),
                "T08",
                "Create invoice",
                &steps,
                &vars,
                &mut driver,
                None,
                &tx,
            )
            .await
            .unwrap();
        assert_eq!(res, ReplayOutcome::ReplayedDeterministically { steps_executed: 2 });
        assert_eq!(driver.actions[1], "fill:invoice_no=R2-T08");

        // Now trigger selector failure and verify AI fallback is used
        let failing_steps = vec![
            ReplayStep {
                index: 1,
                action: "navigate".to_string(),
                target: Some("https://example.test/create".to_string()),
                value: None,
            },
            ReplayStep {
                index: 2,
                action: "click".to_string(),
                target: Some("OldSubmitBtn".to_string()),
                value: None,
            },
        ];
        let mut failing_driver = FailingClickDriver {
            inner: MockBrowserDriver::new(sample_snapshot("Create")),
        };
        let fallback_llm = MockLlmClient::new(vec![LlmResponse {
            text: None,
            tool_calls: vec![ToolCall {
                name: "complete_scenario".to_string(),
                arguments: json!({"summary": "Recovered via new selector"}),
            }],
        }]);

        let fallback_res = runner
            .replay_scenario(
                Uuid::new_v4(),
                "T08",
                "Create invoice",
                &failing_steps,
                &vars,
                &mut failing_driver,
                Some(&fallback_llm),
                &tx,
            )
            .await
            .unwrap();
        assert_eq!(
            fallback_res,
            ReplayOutcome::ReplayedWithAiFallback {
                deterministic_steps: 1,
                fallback_outcome: ExecutorOutcome::Completed {
                    summary: "Recovered via new selector".to_string(),
                },
            }
        );
    }

    #[tokio::test]
    async fn planner_transforms_natural_language_into_test_plan() {
        let fenced_plan_json = r#"```json
{
  "suite": {
    "name": "Bluestocks Checkout Recette",
    "base_url": "https://staging.bluestocks.xyz",
    "language": "en"
  },
  "variables": {
    "RUN_PREFIX": "RECETTE-"
  },
  "accounts": {
    "cashier": {
      "role": "Caissière",
      "email": "cashier@bluestocks.xyz",
      "login_mode": "form"
    }
  },
  "scenarios": [
    {
      "id": "SC-01",
      "module": "POS",
      "title": "Create sale with {{RUN_PREFIX}}item",
      "account": "cashier",
      "routes": ["/pos"],
      "steps": ["Log in as cashier", "Add item to cart", "Complete checkout"],
      "cross_checks": ["Order appears in sales ledger"],
      "capture_screenshot": true
    }
  ]
}
```"#;

        let client = MockLlmClient::new(vec![LlmResponse {
            text: Some(fenced_plan_json.to_string()),
            tool_calls: Vec::new(),
        }]);

        let planner = Planner::new();
        let plan = planner
            .transform_to_test_plan(
                &client,
                "Test that a cashier can log in, ring up an item, and verify it in the sales ledger.",
                Some("Bluestocks"),
                Some("https://staging.bluestocks.xyz"),
                Some("RECETTE-"),
            )
            .await
            .expect("transform natural language into TestPlan");

        assert_eq!(plan.suite.name, "Bluestocks Checkout Recette");
        assert_eq!(plan.suite.base_url, "https://staging.bluestocks.xyz");
        assert!(plan.accounts.contains_key("cashier"));
        assert_eq!(plan.scenarios.len(), 1);
        assert_eq!(plan.scenarios[0].id, "SC-01");
        assert!(plan.scenarios[0].capture_screenshot);
    }

    #[tokio::test]
    async fn executor_batches_multiple_tool_calls_in_one_turn() {
        let client = MockLlmClient::new(vec![
            LlmResponse {
                text: None,
                tool_calls: vec![
                    ToolCall {
                        name: "fill".to_string(),
                        arguments: json!({"target": "@0", "value": "qa@example.test"}),
                    },
                    ToolCall {
                        name: "click".to_string(),
                        arguments: json!({"target": "@1"}),
                    },
                ],
            },
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "complete_scenario".to_string(),
                    arguments: json!({"summary": "Submitted form in one batch"}),
                }],
            },
        ]);

        let mut driver = MockBrowserDriver::new(sample_snapshot("Sign in"));
        let (tx, _rx) = mpsc::channel(16);
        let executor = Executor::new(10, 3);

        let result = executor
            .run_scenario_with_snapshot(
                Uuid::new_v4(),
                "SC-BATCH",
                "Fill and submit",
                sample_snapshot("Sign in"),
                &mut driver,
                &client,
                &tx,
            )
            .await
            .unwrap();

        assert_eq!(
            result.outcome,
            ExecutorOutcome::Completed {
                summary: "Submitted form in one batch".to_string()
            }
        );
        assert_eq!(result.traces.len(), 3);
        assert_eq!(client.requests().len(), 2);
        // run_scenario_with_snapshot must NOT perform a redundant initial snapshot() RPC
        assert_eq!(
            driver.actions,
            vec!["fill:@0=qa@example.test", "click:@1"]
        );
    }

    #[tokio::test]
    async fn executor_attaches_vision_on_error_and_inspect_visual() {
        let client = MockLlmClient::new(vec![
            // Turn 1: failing click triggers auto-vision capture for Turn 2
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "click".to_string(),
                    arguments: json!({"target": "@99"}),
                }],
            },
            // Turn 2: sees attached failure JPEG, requests explicit inspect_visual
            LlmResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    name: "inspect_visual".to_string(),
                    arguments: json!({"reason": "Check canvas button position"}),
                }],
            },
            // Turn 3: sees inspect_visual JPEG, uses click_at and completes
            LlmResponse {
                text: None,
                tool_calls: vec![
                    ToolCall {
                        name: "click_at".to_string(),
                        arguments: json!({"x": 120.0, "y": 240.0}),
                    },
                    ToolCall {
                        name: "complete_scenario".to_string(),
                        arguments: json!({"summary": "Clicked canvas via vision"}),
                    },
                ],
            },
        ]);

        let mut failing_driver = FailingClickDriver {
            inner: MockBrowserDriver::new(sample_snapshot("Canvas Page")),
        };
        let (tx, _rx) = mpsc::channel(16);
        let executor = Executor::new(10, 3);

        let result = executor
            .run_scenario(
                Uuid::new_v4(),
                "SC-VIS",
                "Click canvas control",
                &mut failing_driver,
                &client,
                &tx,
            )
            .await
            .unwrap();

        assert_eq!(
            result.outcome,
            ExecutorOutcome::Completed {
                summary: "Clicked canvas via vision".to_string()
            }
        );
        let reqs = client.requests();
        assert_eq!(reqs.len(), 3);
        assert!(reqs[0].messages[0].images.is_empty());
        assert_eq!(reqs[1].messages[0].images.len(), 1);
        assert_eq!(reqs[1].messages[0].images[0].mime_type, "image/jpeg");
        assert_eq!(reqs[2].messages[0].images.len(), 1);
        assert!(
            failing_driver
                .inner
                .actions
                .iter()
                .any(|a| a == "click_at:120,240")
        );
    }

    #[test]
    fn llm_build_payload_includes_inline_image_and_force_tool_call() {
        let client = GeminiClient::new("test-key", "gemini-4-hydrogen").unwrap();
        let req = LlmRequest {
            system_instruction: Some("Sys".to_string()),
            messages: vec![LlmMessage::user_with_image(
                "Inspect page",
                InlineImage {
                    mime_type: "image/jpeg".to_string(),
                    data_base64: "AAAA".to_string(),
                },
            )],
            tools: browser_tool_specs(),
            json_mode: false,
            force_tool_call: true,
            thinking_level: Some("minimal".to_string()),
        };
        let payload = client.build_payload(&req);
        assert_eq!(
            payload["toolConfig"]["functionCallingConfig"]["mode"],
            "ANY"
        );
        assert_eq!(payload["generationConfig"]["temperature"], 0.1);
        assert_eq!(
            payload["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "minimal"
        );
        assert_eq!(
            payload["contents"][0]["parts"][1]["inlineData"]["mimeType"],
            "image/jpeg"
        );
        assert_eq!(
            payload["contents"][0]["parts"][1]["inlineData"]["data"],
            "AAAA"
        );
    }

    #[test]
    fn compact_snapshot_format_is_concise() {
        let mut snap = sample_snapshot("Login");
        snap.active_modal = Some("Auth Modal".to_string());
        snap.alerts = vec!["Invalid password".to_string()];
        let text = format_compact_snapshot(&snap);
        assert!(text.contains("URL: https://example.test/login"));
        assert!(text.contains("Modal: Auth Modal"));
        assert!(text.contains("Alerts: Invalid password"));
        assert!(text.contains("[@0] textbox \"Email\" name=email req"));
    }
}
