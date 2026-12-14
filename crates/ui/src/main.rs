use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;

use cpui::{App, IconName, Options, Style, Tone, Ui};
use recette_core::{
    Account, DiffChange, HttpErrorFact, NewProject, Project, RunDiff, RunnerEvent, TestPlan,
};
use recette_orchestrator::{GeminiClient, OpenAiCompatibleClient, Planner};
use recette_storage::{KeyringSecretStore, SecretStore, Storage};
use tokio::sync::mpsc;
use uuid::Uuid;

fn truncate_display(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

const DB_RELATIVE_PATH: &str = "data/recettepilot.db";

const PROVIDERS: [(usize, &str); 2] = [(0, "Gemini API"), (1, "OpenAI-Compatible")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Projects,
    TestPlans,
    LiveRunner,
    Reports,
    Settings,
}

impl NavTab {
    const WORKSPACE: [Self; 4] = [
        Self::Projects,
        Self::TestPlans,
        Self::LiveRunner,
        Self::Reports,
    ];

    const SYSTEM: [Self; 1] = [Self::Settings];

    fn label(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::TestPlans => "Test Plans",
            Self::LiveRunner => "Live Runner",
            Self::Reports => "Reports",
            Self::Settings => "Settings",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Projects => IconName::Folders,
            Self::TestPlans => IconName::FileCode,
            Self::LiveRunner => IconName::Play,
            Self::Reports => IconName::FileText,
            Self::Settings => IconName::Settings,
        }
    }
}

struct LiveRunnerState {
    runner_rx: Option<mpsc::Receiver<RunnerEvent>>,
    active_run_id: Option<Uuid>,
    run_status: String,
    step_traces: Vec<String>,
    http_errors: Vec<HttpErrorFact>,
    screenshots: Vec<(String, String)>,
    findings: Vec<(String, String)>,
    human_pause_reason: Option<String>,
    logs: Vec<String>,
}

impl Default for LiveRunnerState {
    fn default() -> Self {
        Self {
            runner_rx: None,
            active_run_id: None,
            run_status: "Idle".to_string(),
            step_traces: Vec::new(),
            http_errors: Vec::new(),
            screenshots: Vec::new(),
            findings: Vec::new(),
            human_pause_reason: None,
            logs: Vec::new(),
        }
    }
}

struct RecettePilotApp {
    storage: Option<Storage>,
    db_path: PathBuf,
    secrets: KeyringSecretStore,
    active_tab: NavTab,

    projects: Vec<Project>,
    selected_project_id: Option<Uuid>,
    accounts: Vec<Account>,

    // New project form state
    form_name: String,
    form_base_url: String,
    form_run_prefix: String,
    form_environment: String,

    // Settings / keychain state
    provider_idx: usize,
    api_key_input: String,
    status_message: Option<String>,
    error_message: Option<String>,

    // Live Runner stream state
    live_runner: LiveRunnerState,

    // Test Plans & Run Diff state
    plan_source_input: String,
    parsed_plan: Option<TestPlan>,
    plan_parse_error: Option<String>,
    plan_transform_rx: Option<std_mpsc::Receiver<Result<TestPlan, String>>>,
    plan_transforming: bool,
    latest_run_diff: Option<RunDiff>,
}

impl RecettePilotApp {
    fn new() -> Self {
        let db_path = PathBuf::from(DB_RELATIVE_PATH);
        let mut app = Self {
            storage: None,
            db_path: db_path.clone(),
            secrets: KeyringSecretStore,
            active_tab: NavTab::Projects,
            projects: Vec::new(),
            selected_project_id: None,
            accounts: Vec::new(),
            form_name: String::new(),
            form_base_url: String::new(),
            form_run_prefix: "RECETTE-".to_string(),
            form_environment: "staging".to_string(),
            provider_idx: 0,
            api_key_input: String::new(),
            status_message: None,
            error_message: None,
            live_runner: LiveRunnerState::default(),
            plan_source_input: String::new(),
            parsed_plan: None,
            plan_parse_error: None,
            plan_transform_rx: None,
            plan_transforming: false,
            latest_run_diff: None,
        };

        match Storage::open(&db_path) {
            Ok(storage) => {
                app.storage = Some(storage);
                app.reload_projects();
            }
            Err(err) => {
                app.error_message = Some(format!("Failed to open SQLite store: {err}"));
            }
        }

        app
    }

    fn current_provider_id(&self) -> &'static str {
        match self.provider_idx {
            1 => "openai_compatible",
            _ => "gemini",
        }
    }

    fn selected_project(&self) -> Option<&Project> {
        let id = self.selected_project_id?;
        self.projects.iter().find(|p| p.id == id)
    }

    fn reload_projects(&mut self) {
        let Some(storage) = &self.storage else {
            return;
        };
        match storage.list_projects() {
            Ok(list) => {
                self.projects = list;
                if self.selected_project_id.is_none()
                    || !self
                        .projects
                        .iter()
                        .any(|p| Some(p.id) == self.selected_project_id)
                {
                    self.selected_project_id = self.projects.first().map(|p| p.id);
                }
                self.reload_accounts();
            }
            Err(err) => {
                self.error_message = Some(format!("Failed to load projects: {err}"));
            }
        }
    }

    fn reload_accounts(&mut self) {
        let Some(storage) = &self.storage else {
            self.accounts.clear();
            return;
        };
        let Some(project_id) = self.selected_project_id else {
            self.accounts.clear();
            return;
        };
        match storage.list_accounts_for_project(project_id) {
            Ok(accounts) => self.accounts = accounts,
            Err(err) => {
                self.error_message = Some(format!("Failed to load accounts: {err}"));
            }
        }
    }

    fn add_project(&mut self) {
        self.error_message = None;
        self.status_message = None;

        if self.form_name.trim().is_empty() || self.form_base_url.trim().is_empty() {
            self.error_message = Some("Project name and Base URL are required.".to_string());
            return;
        }

        let Some(storage) = &self.storage else {
            self.error_message = Some("Database is not initialized.".to_string());
            return;
        };

        let input = NewProject {
            name: self.form_name.clone(),
            base_url: self.form_base_url.clone(),
            run_prefix: self.form_run_prefix.clone(),
            active_environment: self.form_environment.clone(),
        };

        match storage.create_project(&input) {
            Ok(created) => {
                self.form_name.clear();
                self.form_base_url.clear();
                self.selected_project_id = Some(created.id);
                self.status_message = Some(format!("Created project '{}'.", created.name));
                self.reload_projects();
            }
            Err(err) => {
                self.error_message = Some(format!("Failed to create project: {err}"));
            }
        }
    }

    fn delete_project(&mut self, project_id: Uuid) {
        self.error_message = None;
        self.status_message = None;
        let Some(storage) = &self.storage else {
            return;
        };
        match storage.delete_project(project_id) {
            Ok(_) => {
                if self.selected_project_id == Some(project_id) {
                    self.selected_project_id = None;
                }
                self.status_message = Some("Project removed.".to_string());
                self.reload_projects();
            }
            Err(err) => {
                self.error_message = Some(format!("Failed to delete project: {err}"));
            }
        }
    }

    fn save_api_key(&mut self) {
        self.error_message = None;
        self.status_message = None;
        let key = self.api_key_input.trim();
        if key.is_empty() {
            self.error_message = Some("Enter an API key before saving.".to_string());
            return;
        }
        let provider = self.current_provider_id();
        match self.secrets.set_api_key(provider, key) {
            Ok(()) => {
                self.api_key_input.clear();
                self.status_message =
                    Some(format!("Saved API key for '{provider}' in OS keychain."));
            }
            Err(err) => {
                self.error_message = Some(format!("Keychain save failed: {err}"));
            }
        }
    }

    fn check_api_key(&mut self) {
        self.error_message = None;
        self.status_message = None;
        let provider = self.current_provider_id();
        match self.secrets.get_api_key(provider) {
            Ok(Some(secret)) => {
                let len = secret.len();
                self.status_message = Some(format!(
                    "Keychain entry present for '{provider}' ({len} chars)."
                ));
            }
            Ok(None) => {
                self.status_message = Some(format!("No API key stored for '{provider}'."));
            }
            Err(err) => {
                self.error_message = Some(format!("Keychain lookup failed: {err}"));
            }
        }
    }

    fn delete_api_key(&mut self) {
        self.error_message = None;
        self.status_message = None;
        let provider = self.current_provider_id();
        match self.secrets.delete_api_key(provider) {
            Ok(()) => {
                self.status_message = Some(format!("Deleted API key for '{provider}'."));
            }
            Err(err) => {
                self.error_message = Some(format!("Keychain delete failed: {err}"));
            }
        }
    }

    fn render_sidebar(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let project_count = self.projects.len();
        let scenario_count = self.parsed_plan.as_ref().map(|p| p.scenarios.len());
        let trace_count = self.live_runner.step_traces.len();

        ui.column()
            .w(260)
            .h_fill()
            .bg_surface()
            .bordered()
            .p(14)
            .gap(12)
            .children(|ui| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.container(
                        Style::row()
                            .size(34, 34)
                            .center()
                            .rounded(theme.radius)
                            .bg(theme.accent),
                    )
                    .children(|ui| {
                        ui.icon(IconName::Rocket)
                            .size(18)
                            .text_color(theme.accent_foreground);
                    });

                    ui.column().gap(2).children(|ui| {
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.text("RecettePilot").font_bold();
                            ui.badge("v0.1").primary();
                        });
                        ui.text("E2E Functional Recette").text_sm().muted();
                    });
                });

                ui.container(Style::default().w_fill().h(1).bg(theme.border));

                ui.column().w_fill().gap(4).children(|ui| {
                    ui.sidebar_label("WORKSPACE");
                    for tab in NavTab::WORKSPACE {
                        let item = ui
                            .sidebar_item(&mut self.active_tab, tab, tab.label())
                            .icon(tab.icon());
                        match tab {
                            NavTab::Projects if project_count > 0 => {
                                item.badge(project_count);
                            }
                            NavTab::TestPlans => {
                                if let Some(count) = scenario_count {
                                    item.badge(count);
                                }
                            }
                            NavTab::LiveRunner if trace_count > 0 => {
                                item.badge(trace_count);
                            }
                            _ => {}
                        }
                    }

                    ui.sidebar_label("SYSTEM");
                    for tab in NavTab::SYSTEM {
                        ui.sidebar_item(&mut self.active_tab, tab, tab.label())
                            .icon(tab.icon());
                    }
                });

                ui.spacer();

                ui.column()
                    .w_fill()
                    .bg_muted()
                    .bordered()
                    .rounded_md()
                    .p(12)
                    .gap(8)
                    .children(|ui| {
                        ui.row().w_fill().justify_between().items_center().children(|ui| {
                            ui.text("ACTIVE PROJECT").text_sm().muted().font_bold();
                            if self.selected_project().is_some() {
                                ui.badge("Active").success();
                            } else {
                                ui.badge("None");
                            }
                        });

                        if let Some(project) = self.selected_project() {
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.icon(IconName::Globe)
                                    .size(15)
                                    .text_color(theme.accent);
                                ui.text(truncate_display(&project.name, 22))
                                    .font_semibold();
                            });
                            ui.text(truncate_display(&project.base_url, 30))
                                .text_sm()
                                .muted()
                                .mono();
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.badge(&project.active_environment).primary();
                                ui.kbd(&project.run_prefix);
                                ui.spacer();
                                ui.text(format_args!("{} roles", self.accounts.len()))
                                    .text_sm()
                                    .muted();
                            });
                        } else {
                            ui.text("No project selected").text_sm().font_medium();
                            ui.text("Select or create a project in Projects to bind URL & prefix.")
                                .text_sm()
                                .muted();
                        }
                    });
            });
    }

    fn render_banners(&self, ui: &mut Ui<'_>) {
        if let Some(msg) = &self.status_message {
            ui.alert(msg).success();
        }
        if let Some(err) = &self.error_message {
            ui.alert(err).danger();
        }
    }

    fn render_projects_view(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        ui.row().w_fill().justify_between().items_center().children(|ui| {
            ui.column().gap(2).children(|ui| {
                ui.heading("Projects");
                ui.text("Manage target web applications, base URLs, and test-data isolation prefixes.")
                    .muted();
            });
            ui.badge(format_args!("{} total", self.projects.len()))
                .primary();
        });

        ui.card().w_fill().p(16).gap(12).children(|ui| {
            ui.row().gap(8).items_center().children(|ui| {
                ui.icon(IconName::PlusCircle)
                    .size(18)
                    .text_color(theme.accent);
                ui.text("Create New Project").font_semibold();
                ui.spacer();
                ui.text("Target app, base URL & run prefix")
                    .text_sm()
                    .muted();
            });

            ui.row().w_fill().gap(12).children(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.field("Project Name").children(|ui| {
                        ui.text_input(&mut self.form_name)
                            .placeholder("Bluestocks")
                            .response()
                    });
                });
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.field("Base URL").children(|ui| {
                        ui.text_input(&mut self.form_base_url)
                            .placeholder("https://dev.bluestocks.xyz")
                            .response()
                    });
                });
            });

            ui.row().w_fill().gap(12).children(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.field("Run Prefix").children(|ui| {
                        ui.text_input(&mut self.form_run_prefix)
                            .placeholder("RECETTE-")
                            .response()
                    });
                });
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.field("Environment").children(|ui| {
                        ui.text_input(&mut self.form_environment)
                            .placeholder("staging")
                            .response()
                    });
                });
            });

            ui.row().w_fill().justify_end().gap(8).children(|ui| {
                if ui
                    .button("Create Project")
                    .icon(IconName::Plus)
                    .primary()
                    .clicked()
                {
                    self.add_project();
                }
            });
        });

        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text("Saved Projects").font_semibold();
            ui.badge(self.projects.len());
        });

        let project_snapshots: Vec<(Project, i64, i64, i64)> = self
            .projects
            .iter()
            .map(|p| {
                let (suites, runs, anomalies) = if let Some(storage) = &self.storage {
                    (
                        storage.count_suites_for_project(p.id).unwrap_or(0),
                        storage.count_runs_for_project(p.id).unwrap_or(0),
                        storage.count_anomalies_for_project(p.id).unwrap_or(0),
                    )
                } else {
                    (0, 0, 0)
                };
                (p.clone(), suites, runs, anomalies)
            })
            .collect();

        let mut select_id = None;
        let mut delete_id = None;

        if project_snapshots.is_empty() {
            ui.empty("No projects yet")
                .icon(IconName::Folders)
                .description(
                    "Create your first target web application above to start running E2E recette suites.",
                );
        } else {
            for (project, suites, runs, anomalies) in project_snapshots {
                let is_selected = self.selected_project_id == Some(project.id);
                ui.card().w_fill().p(14).gap(10).children(|ui| {
                    ui.row()
                        .w_fill()
                        .gap(12)
                        .justify_between()
                        .items_center()
                        .children(|ui| {
                            ui.column().gap(6).children(|ui| {
                                ui.row().gap(8).items_center().children(|ui| {
                                    ui.icon(IconName::Globe).size(16).text_color(if is_selected {
                                        theme.accent
                                    } else {
                                        theme.muted_foreground
                                    });
                                    ui.text(&project.name).font_semibold();
                                    ui.badge(&project.active_environment).primary();
                                    if is_selected {
                                        ui.badge("Active")
                                            .success()
                                            .icon(IconName::Check);
                                    }
                                });
                                ui.text(&project.base_url).text_sm().muted().mono();
                                ui.row().gap(6).items_center().children(|ui| {
                                    ui.kbd(&project.run_prefix);
                                    ui.badge(format_args!("{suites} suites"));
                                    ui.badge(format_args!("{runs} runs"));
                                    let anomaly_tone = if anomalies > 0 {
                                        Tone::Danger
                                    } else {
                                        Tone::Neutral
                                    };
                                    ui.badge(format_args!("{anomalies} anomalies"))
                                        .tone(anomaly_tone);
                                });
                            });
                            ui.row().gap(8).items_center().children(|ui| {
                                if !is_selected
                                    && ui.button("Set Active").primary().small().clicked()
                                {
                                    select_id = Some(project.id);
                                }
                                if ui
                                    .button("Delete")
                                    .icon(IconName::Trash)
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    delete_id = Some(project.id);
                                }
                            });
                        });
                });
            }
        }

        if let Some(id) = select_id {
            self.selected_project_id = Some(id);
            self.reload_accounts();
        }
        if let Some(id) = delete_id {
            self.delete_project(id);
        }
    }

    fn sample_plan_yaml(&self) -> String {
        let (suite_name, base_url, run_prefix) = if let Some(project) = self.selected_project() {
            (
                format!("{} Recette Suite", project.name),
                project.base_url.clone(),
                project.run_prefix.clone(),
            )
        } else {
            (
                "Sample E2E Recette Suite".to_string(),
                "https://staging.example.test".to_string(),
                "RECETTE-".to_string(),
            )
        };

        format!(
            "suite:\n  name: {suite_name}\n  base_url: {base_url}\n  language: en\nvariables:\n  RUN_PREFIX: {run_prefix}\naccounts:\n  manager:\n    role: Manager\n    email: manager@example.test\n    login_mode: form\nscenarios:\n  - id: SC-01\n    module: Auth\n    title: Sign in and verify dashboard for {{{{RUN_PREFIX}}}}run\n    account: manager\n    routes:\n      - /login\n      - /dashboard\n    steps:\n      - Navigate to /login\n      - Sign in using manager credentials\n      - Verify dashboard KPI cards load without HTTP errors\n    cross_checks:\n      - Active user badge displays Manager\n    capture_screenshot: true\n"
        )
    }

    fn parse_active_plan(&mut self) {
        self.plan_parse_error = None;
        match TestPlan::parse_auto(&self.plan_source_input) {
            Ok(plan) => {
                let mut overrides = BTreeMap::new();
                if let Some(project) = self.selected_project()
                    && !project.run_prefix.trim().is_empty()
                {
                    overrides.insert("RUN_PREFIX".to_string(), project.run_prefix.clone());
                }
                self.parsed_plan = Some(plan.materialize(&overrides));
            }
            Err(err) => {
                self.parsed_plan = None;
                self.plan_parse_error = Some(err.to_string());
            }
        }
    }

    fn transform_plan_with_llm(&mut self) {
        if self.plan_transforming {
            return;
        }
        self.plan_parse_error = None;
        self.error_message = None;
        self.status_message = None;

        let raw_input = self.plan_source_input.trim().to_string();
        if raw_input.is_empty() {
            self.plan_parse_error = Some(
                "Enter natural language instructions, notes, or YAML/JSON in the editor first."
                    .to_string(),
            );
            return;
        }

        let provider_id = self.current_provider_id();
        let api_key = match self.secrets.get_api_key(provider_id) {
            Ok(Some(key)) if !key.trim().is_empty() => key,
            Ok(_) => {
                self.plan_parse_error = Some(format!(
                    "No API key configured for '{provider_id}'. Open Settings and save your API key in the OS keychain."
                ));
                return;
            }
            Err(err) => {
                self.plan_parse_error = Some(format!("Failed to read API key from keychain: {err}"));
                return;
            }
        };

        let provider_idx = self.provider_idx;
        let (project_name, base_url, run_prefix) = self
            .selected_project()
            .map(|p| {
                (
                    Some(p.name.clone()),
                    Some(p.base_url.clone()),
                    Some(p.run_prefix.clone()),
                )
            })
            .unwrap_or((None, None, None));

        let (tx, rx) = std_mpsc::channel();
        self.plan_transform_rx = Some(rx);
        self.plan_transforming = true;

        std::thread::spawn(move || {
            let result = (|| -> Result<TestPlan, String> {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("Failed to start async runtime: {e}"))?;

                rt.block_on(async move {
                    let planner = Planner::new();
                    match provider_idx {
                        1 => {
                            let client = OpenAiCompatibleClient::new(api_key, "gpt-4o-mini", None)
                                .map_err(|e| e.to_string())?;
                            planner
                                .transform_to_test_plan(
                                    &client,
                                    &raw_input,
                                    project_name.as_deref(),
                                    base_url.as_deref(),
                                    run_prefix.as_deref(),
                                )
                                .await
                                .map_err(|e| e.to_string())
                        }
                        _ => {
                            let client = GeminiClient::new(api_key, "gemini-4-hydrogen")
                                .map_err(|e| e.to_string())?;
                            planner
                                .transform_to_test_plan(
                                    &client,
                                    &raw_input,
                                    project_name.as_deref(),
                                    base_url.as_deref(),
                                    run_prefix.as_deref(),
                                )
                                .await
                                .map_err(|e| e.to_string())
                        }
                    }
                })
            })();

            let _ = tx.send(result);
        });
    }

    fn drain_plan_transform_events(&mut self) {
        let Some(rx) = &self.plan_transform_rx else {
            return;
        };

        match rx.try_recv() {
            Ok(Ok(plan)) => {
                self.plan_transforming = false;
                self.plan_transform_rx = None;
                self.plan_parse_error = None;
                match plan.to_yaml() {
                    Ok(yaml) => self.plan_source_input = yaml,
                    Err(err) => {
                        self.plan_parse_error = Some(format!(
                            "Generated plan could not be serialized to YAML: {err}"
                        ));
                    }
                }
                let mut overrides = BTreeMap::new();
                if let Some(project) = self.selected_project()
                    && !project.run_prefix.trim().is_empty()
                {
                    overrides.insert("RUN_PREFIX".to_string(), project.run_prefix.clone());
                }
                let materialized = plan.materialize(&overrides);
                let count = materialized.scenarios.len();
                self.parsed_plan = Some(materialized);
                self.status_message = Some(format!(
                    "AI generated & materialized test plan ({count} scenarios)."
                ));
            }
            Ok(Err(err)) => {
                self.plan_transforming = false;
                self.plan_transform_rx = None;
                self.plan_parse_error = Some(err);
            }
            Err(std_mpsc::TryRecvError::Empty) => {}
            Err(std_mpsc::TryRecvError::Disconnected) => {
                self.plan_transforming = false;
                self.plan_transform_rx = None;
                self.plan_parse_error =
                    Some("LLM plan transformation worker terminated unexpectedly.".to_string());
            }
        }
    }

    fn render_test_plans_view(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        ui.column().gap(2).children(|ui| {
            ui.heading("Test Plans");
            ui.text("Write natural language specs, rough QA notes, or YAML/JSON — AI transforms any input into a structured, replayable suite.")
                .muted();
        });

        if let Some(project) = self.selected_project() {
            ui.card().w_fill().p(12).gap(8).children(|ui| {
                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::Globe)
                            .size(16)
                            .text_color(theme.accent);
                        ui.text(truncate_display(&project.name, 42))
                            .font_semibold();
                        ui.badge(&project.active_environment).primary();
                        ui.text(truncate_display(&project.base_url, 48))
                            .text_sm()
                            .muted()
                            .mono();
                    });
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.kbd(&project.run_prefix);
                        ui.badge(format_args!("{} roles", self.accounts.len()));
                    });
                });
            });
        } else {
            ui.alert("Select or create a project in Projects to bind base URL and RUN_PREFIX overrides.")
                .warning();
        }

        ui.card().w_fill().p(14).gap(10).children(|ui| {
            let line_count = self.plan_source_input.lines().count().max(1);
            let char_count = self.plan_source_input.chars().count();

            ui.row().w_fill().justify_between().items_center().children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.icon(IconName::Code)
                        .size(16)
                        .text_color(theme.accent);
                    ui.text("Plan Editor").font_semibold();
                    ui.badge("YAML / JSON / Natural Language").primary();
                });

                ui.row().gap(8).items_center().children(|ui| {
                    ui.text(format_args!("{line_count} ln · {char_count} ch"))
                        .text_sm()
                        .muted()
                        .mono();
                    if ui.button("Load Sample").outline().small().clicked() {
                        self.plan_source_input = self.sample_plan_yaml();
                        self.parse_active_plan();
                    }
                    if ui
                        .button("Clear")
                        .ghost()
                        .small()
                        .disabled(self.plan_source_input.is_empty() || self.plan_transforming)
                        .clicked()
                    {
                        self.plan_source_input.clear();
                        self.parsed_plan = None;
                        self.plan_parse_error = None;
                    }
                });
            });

            ui.textarea(&mut self.plan_source_input)
                .mono()
                .multiline(16)
                .w_fill()
                .placeholder(
                    "Write your test plan in plain English or French (e.g. 'Test login as manager, create an invoice with RECETTE- prefix, and verify totals'), paste notes, or enter YAML/JSON...",
                );

            ui.row().w_fill().justify_between().items_center().children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    if ui
                        .button("Transform with AI")
                        .icon(IconName::Sparkle)
                        .primary()
                        .disabled(self.plan_transforming)
                        .clicked()
                    {
                        self.transform_plan_with_llm();
                    }
                    if ui
                        .button("Parse & Materialize")
                        .icon(IconName::Check)
                        .outline()
                        .disabled(self.plan_transforming)
                        .clicked()
                    {
                        self.parse_active_plan();
                    }
                });

                if self.plan_transforming {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.spinner();
                        ui.text("Formatting & structuring plan with LLM...")
                            .text_sm()
                            .muted();
                    });
                }
            });

            if let Some(err) = &self.plan_parse_error {
                ui.alert(err).danger().title("Plan Error");
            }
        });

        if let Some(plan) = &self.parsed_plan {
            ui.card().w_fill().p(14).gap(10).children(|ui| {
                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::ClipboardCheck)
                            .size(18)
                            .text_color(theme.success);
                        ui.text(truncate_display(&plan.suite.name, 64))
                            .font_semibold();
                        ui.badge(&plan.suite.language).primary();
                    });
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.badge(format_args!("{} vars", plan.variables.len()));
                        ui.badge(format_args!("{} roles", plan.accounts.len()));
                        ui.badge(format_args!("{} scenarios", plan.scenarios.len()))
                            .success();
                    });
                });

                ui.text(format_args!("Base URL: {}", plan.suite.base_url))
                    .text_sm()
                    .muted()
                    .mono();
            });

            if !plan.variables.is_empty() {
                ui.card().w_fill().p(14).gap(8).children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::KeyValue)
                            .size(16)
                            .text_color(theme.accent);
                        ui.text("Resolved Variables").font_semibold();
                    });
                    for (key, val) in &plan.variables {
                        ui.row().gap(8).items_center().children(|ui| {
                            ui.kbd(key);
                            ui.text("=").text_sm().muted();
                            ui.text(val.to_string()).text_sm().mono();
                        });
                    }
                });
            }

            if !plan.accounts.is_empty() {
                ui.card().w_fill().p(14).gap(8).children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::Users)
                            .size(16)
                            .text_color(theme.accent);
                        ui.text("Roles & Accounts").font_semibold();
                    });
                    for (role_key, spec) in &plan.accounts {
                        ui.row().w_fill().justify_between().items_center().children(|ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                ui.badge(role_key).primary();
                                ui.text(truncate_display(&spec.role, 32)).font_medium();
                                ui.text(truncate_display(&spec.email, 48))
                                    .text_sm()
                                    .muted()
                                    .mono();
                            });
                            if !spec.login_mode.trim().is_empty() {
                                ui.badge(&spec.login_mode);
                            }
                        });
                    }
                });
            }

            ui.row().gap(8).items_center().children(|ui| {
                ui.icon(IconName::Layers)
                    .size(16)
                    .text_color(theme.accent);
                ui.text("Materialized Scenarios").font_semibold();
                ui.badge(plan.scenarios.len()).primary();
            });

            for scen in plan.scenarios.iter().take(30) {
                ui.card().w_fill().p(12).gap(8).children(|ui| {
                    ui.row().w_fill().justify_between().items_center().children(|ui| {
                        ui.row().gap(8).items_center().children(|ui| {
                            ui.badge(&scen.id).primary();
                            ui.badge(&scen.module);
                            ui.text(truncate_display(&scen.title, 72))
                                .font_semibold();
                        });
                        ui.row().gap(6).items_center().children(|ui| {
                            if let Some(account) = &scen.account {
                                ui.badge(account).icon(IconName::User);
                            }
                            if scen.capture_screenshot {
                                ui.badge("Screenshot")
                                    .success()
                                    .icon(IconName::Camera);
                            }
                        });
                    });

                    if !scen.routes.is_empty() {
                        ui.text(format_args!("Routes: {}", scen.routes.join(" · ")))
                            .text_sm()
                            .muted()
                            .mono();
                    }

                    if !scen.steps.is_empty() {
                        ui.column().gap(2).children(|ui| {
                            for (idx, step) in scen.steps.iter().enumerate() {
                                ui.text(format_args!("{}. {}", idx + 1, step)).text_sm();
                            }
                        });
                    }

                    if !scen.cross_checks.is_empty() {
                        ui.column().gap(2).children(|ui| {
                            ui.text("Cross-checks:").text_sm().muted().font_medium();
                            for check in &scen.cross_checks {
                                ui.text(format_args!("✓ {check}")).text_sm().muted();
                            }
                        });
                    }
                });
            }
        } else {
            ui.empty("No test plan materialized yet")
                .icon(IconName::FileCode)
                .description(
                    "Write natural language instructions or paste YAML/JSON in the editor above, then click Transform with AI or Parse & Materialize.",
                );
        }
    }

    fn drain_runner_events(&mut self) {
        let Some(rx) = self.live_runner.runner_rx.as_mut() else {
            return;
        };

        while let Ok(event) = rx.try_recv() {
            match event {
                RunnerEvent::RunStarted { run_id, .. } => {
                    self.live_runner.active_run_id = Some(run_id);
                    self.live_runner.run_status = "Running".to_string();
                    self.live_runner.step_traces.clear();
                    self.live_runner.http_errors.clear();
                    self.live_runner.screenshots.clear();
                    self.live_runner.findings.clear();
                    self.live_runner.human_pause_reason = None;
                    self.live_runner.logs.clear();
                }
                RunnerEvent::StepRecorded {
                    scenario_code,
                    step_index,
                    action,
                    observed,
                    ..
                } => {
                    self.live_runner.step_traces.push(format!(
                        "[{scenario_code} #{step_index}] {action}: {observed}"
                    ));
                }
                RunnerEvent::HttpErrorObserved { fact, .. } => {
                    self.live_runner.http_errors.push(fact);
                }
                RunnerEvent::ScreenshotCaptured {
                    label,
                    file_path,
                    sha256,
                    ..
                } => {
                    let short_hash = if sha256.len() >= 12 {
                        &sha256[..12]
                    } else {
                        &sha256
                    };
                    self.live_runner
                        .screenshots
                        .push((label, format!("{file_path} ({short_hash})")));
                }
                RunnerEvent::HumanInterventionRequired {
                    scenario_code,
                    reason,
                    ..
                } => {
                    self.live_runner.run_status = "Paused (Human Input Required)".to_string();
                    self.live_runner.human_pause_reason =
                        Some(format!("[{scenario_code}] {reason}"));
                }
                RunnerEvent::FindingRecorded {
                    scenario_code,
                    category,
                    title,
                    ..
                } => {
                    self.live_runner
                        .findings
                        .push((category, format!("[{scenario_code}] {title}")));
                }
                RunnerEvent::RunCompleted { status, .. } => {
                    self.live_runner.run_status = format!("Completed ({})", status.as_str());
                }
                RunnerEvent::Log { level, message } => {
                    self.live_runner
                        .logs
                        .push(format!("[{level}] {message}"));
                }
            }
        }
    }

    fn render_live_runner_view(&self, ui: &mut Ui<'_>) {
        ui.heading("Live Runner");
        ui.text("Planner -> Executor browser execution with Host-Verified Evidence.")
            .muted();

        ui.row().gap(8).items_center().children(|ui| {
            ui.text("Status:").font_semibold();
            ui.badge(&self.live_runner.run_status);
            if let Some(run_id) = self.live_runner.active_run_id {
                ui.text(format_args!("Run {run_id}")).text_sm().muted();
            }
        });

        if let Some(reason) = &self.live_runner.human_pause_reason {
            ui.column().w_fill().p(12).gap(4).children(|ui| {
                ui.text("Human Intervention Required").font_semibold();
                ui.text(reason).text_sm();
            });
        }

        ui.row().w_fill().gap(16).items_start().children(|ui| {
            ui.column().w_fill().p(12).gap(6).children(|ui| {
                ui.text(format_args!(
                    "Step Trace Stream ({})",
                    self.live_runner.step_traces.len()
                ))
                .font_semibold();
                if self.live_runner.step_traces.is_empty() {
                    ui.text("Waiting for orchestrator events...")
                        .text_sm()
                        .muted();
                } else {
                    for line in self.live_runner.step_traces.iter().rev().take(25).rev() {
                        ui.text(truncate_display(line, 140)).text_sm();
                    }
                }
            });
            ui.column().w_fill().p(12).gap(6).children(|ui| {
                ui.text("Host-Verified Evidence").font_semibold();
                ui.text(format_args!(
                    "HTTP >= 400 errors: {} · Screenshots: {} · Findings: {}",
                    self.live_runner.http_errors.len(),
                    self.live_runner.screenshots.len(),
                    self.live_runner.findings.len()
                ))
                .text_sm()
                .muted();

                for err in &self.live_runner.http_errors {
                    ui.text(format_args!("{} {} -> {}", err.method, err.url, err.status))
                        .text_sm();
                }
                for (label, details) in &self.live_runner.screenshots {
                    ui.text(format_args!("Screenshot [{label}]: {details}"))
                        .text_sm();
                }
                for (cat, title) in &self.live_runner.findings {
                    ui.text(format_args!("[{cat}] {}", truncate_display(title, 100)))
                        .text_sm();
                }
            });
        });
    }

    fn render_reports_view(&self, ui: &mut Ui<'_>) {
        ui.heading("Reports");
        ui.text("Dual export: Internal Technical Recette (.md) and Client-Ready Word Report (.docx).")
            .muted();

        ui.column().w_fill().p(12).gap(6).children(|ui| {
            ui.text("Run-to-Run Diff").font_semibold();
            if let Some(diff) = &self.latest_run_diff {
                ui.text(format_args!(
                    "Baseline {} -> Current {} · {} scenarios · Fixed: {} · Regressed: {} · Persistent: {}",
                    diff.baseline_run_id,
                    diff.current_run_id,
                    diff.scenario_diffs.len(),
                    diff.newly_fixed_anomalies.len(),
                    diff.regressed_anomalies.len(),
                    diff.persistent_anomalies.len()
                ))
                .text_sm();

                for sd in diff.scenario_diffs.iter().take(25) {
                    let change_label = match sd.change {
                        DiffChange::Regressed => "REGRESSED",
                        DiffChange::Fixed => "FIXED",
                        DiffChange::Added => "ADDED",
                        DiffChange::Removed => "REMOVED",
                        DiffChange::Unchanged => "UNCHANGED",
                    };
                    ui.text(format_args!(
                        "[{}] {}: {} -> {}",
                        change_label,
                        sd.scenario_id,
                        sd.baseline_status.as_deref().unwrap_or("-"),
                        sd.current_status.as_deref().unwrap_or("-")
                    ))
                    .text_sm();
                }
            } else {
                ui.text("No run comparison loaded yet. Complete at least two runs to compare scenario status and anomaly deltas.")
                    .text_sm()
                    .muted();
            }
        });

        ui.column().w_fill().p(12).gap(6).children(|ui| {
            ui.text("Mandatory Sanitization Gate Active").font_semibold();
            ui.text("recette-exporter validates every paragraph and table cell before .docx export to block internal paths, template braces, and AI jargon.")
                .text_sm()
                .muted();
        });
    }

    fn render_settings_view(&mut self, ui: &mut Ui<'_>) {
        ui.heading("Settings");
        ui.text("Configure AI provider credentials in the OS keychain and inspect local storage.")
            .muted();

        ui.column().w_fill().p(16).gap(12).children(|ui| {
            ui.text("LLM Provider & OS Keychain").font_semibold();

            ui.field("Provider").children(|ui| {
                ui.select(&mut self.provider_idx, &PROVIDERS)
                    .aria_label("LLM Provider")
                    .response()
            });

            ui.field("API Key (stored in OS Keychain)").children(|ui| {
                ui.text_input(&mut self.api_key_input)
                    .placeholder("Paste API key...")
                    .response()
            });

            ui.row().gap(8).children(|ui| {
                if ui.button("Save to Keychain").primary().clicked() {
                    self.save_api_key();
                }
                if ui.button("Verify Stored Key").outline().clicked() {
                    self.check_api_key();
                }
                if ui.button("Remove Key").outline().clicked() {
                    self.delete_api_key();
                }
            });
        });

        ui.column().w_fill().p(16).gap(4).children(|ui| {
            ui.text("Local Persistence").font_semibold();
            ui.text(format_args!("SQLite database: {}", self.db_path.display()))
                .text_sm()
                .muted();
        });
    }
}

impl App for RecettePilotApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.drain_runner_events();
        self.drain_plan_transform_events();
        ui.row().w_fill().h_fill().children(|ui| {
            self.render_sidebar(ui);

            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().p(24).gap(16).children(|ui| {
                    self.render_banners(ui);

                    match self.active_tab {
                        NavTab::Projects => self.render_projects_view(ui),
                        NavTab::TestPlans => self.render_test_plans_view(ui),
                        NavTab::LiveRunner => self.render_live_runner_view(ui),
                        NavTab::Reports => self.render_reports_view(ui),
                        NavTab::Settings => self.render_settings_view(ui),
                    }
                });
            });
        });
    }
}

fn main() -> Result<(), cpui::Error> {
    let options = Options::new("RecettePilot")
        .size(1180, 760)
        .min_size(820, 560);
    cpui::run(options, RecettePilotApp::new())
}
