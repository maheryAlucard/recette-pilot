use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};

use cpui::{App, IconName, Options, Style, Tone, Ui};
use recette_browser::{BrowserDriver, PlaywrightSidecarDriver, SidecarConfig};
use recette_core::{
    Account, DiffChange, HttpErrorFact, NewProject, Project, RunDiff, RunStatus, RunnerEvent,
    ScenarioSpec, TestPlan, TestSuite,
};
use recette_orchestrator::{
    Executor, ExecutorOutcome, GeminiClient, OpenAiCompatibleClient, Planner, ReplayOutcome,
    ReplayRunner, ReplayStep, RoleSessionManager,
};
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
const FALLBACK_PLAN_PATH: &str = "data/last_plan.yaml";

const PROVIDERS: [(usize, &str); 2] = [(0, "Gemini API"), (1, "OpenAI-Compatible")];
const GEMINI_EXECUTOR_MODELS: [(usize, &str); 3] = [
    (0, "gemini-3.5-flash-lite (Ultra-Fast — Default)"),
    (1, "gemini-4-hydrogen (Fast & Balanced)"),
    (2, "gemini-4-neon (High Reasoning)"),
];

fn gemini_executor_model_id(idx: usize) -> &'static str {
    match idx {
        1 => "gemini-4-hydrogen",
        2 => "gemini-4-neon",
        _ => "gemini-3.5-flash-lite",
    }
}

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
    is_running: bool,
    cancel_flag: Option<Arc<AtomicBool>>,
    headless: bool,
    record_video: bool,
    replay_mode: bool,
    recorded_replays: Arc<Mutex<BTreeMap<String, Vec<ReplayStep>>>>,
    selected_scenario_ids: BTreeSet<String>,
    scenario_statuses: BTreeMap<String, String>,
    current_scenario_id: Option<String>,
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
            is_running: false,
            cancel_flag: None,
            headless: false,
            record_video: false,
            replay_mode: false,
            recorded_replays: Arc::new(Mutex::new(BTreeMap::new())),
            selected_scenario_ids: BTreeSet::new(),
            scenario_statuses: BTreeMap::new(),
            current_scenario_id: None,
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
    executor_model_idx: usize,
    api_key_input: String,
    status_message: Option<String>,
    error_message: Option<String>,

    // Live Runner stream state
    live_runner: LiveRunnerState,

    // Test Plans & Run Diff state
    saved_suites: Vec<TestSuite>,
    active_suite_id: Option<Uuid>,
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
            executor_model_idx: 0,
            api_key_input: String::new(),
            status_message: None,
            error_message: None,
            live_runner: LiveRunnerState::default(),
            saved_suites: Vec::new(),
            active_suite_id: None,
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
                app.reload_suites();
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
                self.reload_suites();
            }
            Err(err) => {
                self.error_message = Some(format!("Failed to load projects: {err}"));
            }
        }
    }

    fn materialize_plan(&mut self, plan: &TestPlan) {
        let mut overrides = BTreeMap::new();
        if let Some(project) = self.selected_project()
            && !project.run_prefix.trim().is_empty()
        {
            overrides.insert("RUN_PREFIX".to_string(), project.run_prefix.clone());
        }
        self.parsed_plan = Some(plan.materialize(&overrides));
    }

    fn persist_current_plan(&mut self, plan: &TestPlan) {
        if let (Some(storage), Some(project_id)) = (&self.storage, self.selected_project_id) {
            match storage.upsert_test_suite(
                project_id,
                self.active_suite_id,
                &plan.suite.name,
                &plan.suite.language,
                &self.plan_source_input,
            ) {
                Ok(saved) => {
                    self.active_suite_id = Some(saved.id);
                    if let Ok(list) = storage.list_test_suites_for_project(project_id) {
                        self.saved_suites = list;
                    }
                }
                Err(err) => {
                    self.error_message = Some(format!("Failed to save test plan: {err}"));
                }
            }
        } else {
            let path = PathBuf::from(FALLBACK_PLAN_PATH);
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(err) = std::fs::write(&path, &self.plan_source_input) {
                self.error_message = Some(format!("Failed to persist test plan: {err}"));
            }
        }
    }

    fn reload_suites(&mut self) {
        self.plan_parse_error = None;
        if let (Some(storage), Some(project_id)) = (&self.storage, self.selected_project_id) {
            match storage.list_test_suites_for_project(project_id) {
                Ok(suites) => {
                    self.saved_suites = suites;
                    if let Some(first) = self.saved_suites.first().cloned() {
                        self.active_suite_id = Some(first.id);
                        self.plan_source_input = first.yaml_source;
                        match TestPlan::parse_auto(&self.plan_source_input) {
                            Ok(plan) => self.materialize_plan(&plan),
                            Err(err) => {
                                self.parsed_plan = None;
                                self.plan_parse_error = Some(err.to_string());
                            }
                        }
                    } else {
                        self.active_suite_id = None;
                        self.plan_source_input.clear();
                        self.parsed_plan = None;
                    }
                }
                Err(err) => {
                    self.error_message = Some(format!("Failed to load saved test plans: {err}"));
                }
            }
        } else {
            self.saved_suites.clear();
            self.active_suite_id = None;
            let path = PathBuf::from(FALLBACK_PLAN_PATH);
            if path.exists()
                && let Ok(yaml) = std::fs::read_to_string(&path)
                && !yaml.trim().is_empty()
            {
                self.plan_source_input = yaml;
                match TestPlan::parse_auto(&self.plan_source_input) {
                    Ok(plan) => self.materialize_plan(&plan),
                    Err(err) => {
                        self.parsed_plan = None;
                        self.plan_parse_error = Some(err.to_string());
                    }
                }
            } else {
                self.plan_source_input.clear();
                self.parsed_plan = None;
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
            self.reload_suites();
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
                self.materialize_plan(&plan);
                self.persist_current_plan(&plan);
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
                self.materialize_plan(&plan);
                self.persist_current_plan(&plan);
                let count = self
                    .parsed_plan
                    .as_ref()
                    .map(|p| p.scenarios.len())
                    .unwrap_or(0);
                self.status_message = Some(format!(
                    "AI generated & saved test plan ({count} scenarios)."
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

        if self.selected_project().is_some() && !self.saved_suites.is_empty() {
            let mut new_plan_clicked = false;
            let mut load_suite: Option<TestSuite> = None;
            let mut delete_suite_id: Option<Uuid> = None;

            ui.card().w_fill().p(14).gap(10).children(|ui| {
                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::Folders)
                            .size(16)
                            .text_color(theme.accent);
                        ui.text("Saved Test Plans").font_semibold();
                        ui.badge(self.saved_suites.len()).primary();
                    });
                    if ui
                        .button("New Plan")
                        .icon(IconName::Plus)
                        .outline()
                        .small()
                        .disabled(self.plan_transforming)
                        .clicked()
                    {
                        new_plan_clicked = true;
                    }
                });

                for suite in &self.saved_suites {
                    let is_active = self.active_suite_id == Some(suite.id);
                    ui.row()
                        .w_fill()
                        .bg_muted()
                        .bordered()
                        .rounded_md()
                        .p(10)
                        .justify_between()
                        .items_center()
                        .children(|ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                ui.text(truncate_display(&suite.name, 48)).font_medium();
                                ui.badge(&suite.language);
                                if is_active {
                                    ui.badge("Active").success().icon(IconName::Check);
                                }
                            });
                            ui.row().gap(6).items_center().children(|ui| {
                                if !is_active
                                    && ui
                                        .button("Load")
                                        .outline()
                                        .small()
                                        .disabled(self.plan_transforming)
                                        .clicked()
                                {
                                    load_suite = Some(suite.clone());
                                }
                                if ui
                                    .button("Delete")
                                    .icon(IconName::Trash)
                                    .outline()
                                    .small()
                                    .disabled(self.plan_transforming)
                                    .clicked()
                                {
                                    delete_suite_id = Some(suite.id);
                                }
                            });
                        });
                }
            });

            if new_plan_clicked {
                self.active_suite_id = None;
                self.plan_source_input.clear();
                self.parsed_plan = None;
                self.plan_parse_error = None;
            } else if let Some(suite) = load_suite {
                self.active_suite_id = Some(suite.id);
                self.plan_source_input = suite.yaml_source;
                self.plan_parse_error = None;
                match TestPlan::parse_auto(&self.plan_source_input) {
                    Ok(plan) => self.materialize_plan(&plan),
                    Err(err) => {
                        self.parsed_plan = None;
                        self.plan_parse_error = Some(err.to_string());
                    }
                }
            } else if let Some(suite_id) = delete_suite_id {
                if let Some(storage) = &self.storage {
                    match storage.delete_test_suite(suite_id) {
                        Ok(_) => {
                            if self.active_suite_id == Some(suite_id) {
                                self.active_suite_id = None;
                            }
                            self.reload_suites();
                            self.status_message = Some("Saved test plan deleted.".to_string());
                        }
                        Err(err) => {
                            self.error_message =
                                Some(format!("Failed to delete saved test plan: {err}"));
                        }
                    }
                }
            }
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
                        self.active_suite_id = None;
                        self.plan_source_input.clear();
                        self.parsed_plan = None;
                        self.plan_parse_error = None;
                        if self.selected_project_id.is_none() {
                            let _ = std::fs::remove_file(FALLBACK_PLAN_PATH);
                        }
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

        let mut quick_run_all = false;
        let mut quick_run_single: Option<String> = None;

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
                        if ui
                            .button("Run All in Live Runner")
                            .icon(IconName::Play)
                            .primary()
                            .small()
                            .disabled(self.live_runner.is_running || plan.scenarios.is_empty())
                            .clicked()
                        {
                            quick_run_all = true;
                        }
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
                            if ui
                                .button("Play")
                                .icon(IconName::Play)
                                .outline()
                                .small()
                                .disabled(self.live_runner.is_running)
                                .clicked()
                            {
                                quick_run_single = Some(scen.id.clone());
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

        if quick_run_all {
            self.active_tab = NavTab::LiveRunner;
            self.start_live_run(None);
        } else if let Some(scen_id) = quick_run_single {
            self.active_tab = NavTab::LiveRunner;
            self.start_live_run(Some(vec![scen_id]));
        }
    }

    fn stop_live_run(&mut self) {
        if let Some(flag) = &self.live_runner.cancel_flag {
            flag.store(true, Ordering::Relaxed);
            self.live_runner.run_status = "Stopping...".to_string();
        }
    }

    fn clear_live_runner_output(&mut self) {
        if self.live_runner.is_running {
            return;
        }
        self.live_runner.active_run_id = None;
        self.live_runner.run_status = "Idle".to_string();
        self.live_runner.step_traces.clear();
        self.live_runner.http_errors.clear();
        self.live_runner.screenshots.clear();
        self.live_runner.findings.clear();
        self.live_runner.human_pause_reason = None;
        self.live_runner.logs.clear();
        self.live_runner.scenario_statuses.clear();
        self.live_runner.current_scenario_id = None;
    }

    fn start_live_run(&mut self, scenario_filter: Option<Vec<String>>) {
        if self.live_runner.is_running {
            return;
        }
        self.error_message = None;
        self.status_message = None;

        let Some(plan) = self.parsed_plan.clone() else {
            self.error_message =
                Some("No test plan loaded. Load or generate a test plan first.".to_string());
            return;
        };

        let scenarios: Vec<ScenarioSpec> = match scenario_filter {
            Some(ids) => plan
                .scenarios
                .iter()
                .filter(|s| ids.iter().any(|id| id == &s.id))
                .cloned()
                .collect(),
            None => plan.scenarios.clone(),
        };

        if scenarios.is_empty() {
            self.error_message = Some("No scenarios selected to run.".to_string());
            return;
        }

        let provider_id = self.current_provider_id();
        let api_key = match self.secrets.get_api_key(provider_id) {
            Ok(Some(key)) if !key.trim().is_empty() => key,
            Ok(_) => {
                self.error_message = Some(format!(
                    "No API key configured for '{provider_id}'. Open Settings and save your API key in the OS keychain."
                ));
                return;
            }
            Err(err) => {
                self.error_message = Some(format!("Failed to read API key from keychain: {err}"));
                return;
            }
        };

        let base_url = if !plan.suite.base_url.trim().is_empty() {
            plan.suite.base_url.trim().to_string()
        } else if let Some(project) = self.selected_project() {
            project.base_url.trim().to_string()
        } else {
            String::new()
        };

        if base_url.is_empty() {
            self.error_message = Some(
                "No Base URL specified in the test plan or active project.".to_string(),
            );
            return;
        }

        let run_id = Uuid::new_v4();
        let project_id = self.selected_project_id.unwrap_or_else(Uuid::nil);
        let provider_idx = self.provider_idx;
        let executor_model_idx = self.executor_model_idx;
        let headless = self.live_runner.headless;
        let record_video = self.live_runner.record_video;
        let replay_mode = self.live_runner.replay_mode;
        let recorded_replays = Arc::clone(&self.live_runner.recorded_replays);
        let replay_vars = plan.resolve_variables(&BTreeMap::new());
        let accounts = plan.accounts.clone();

        let (tx, rx) = mpsc::channel::<RunnerEvent>(256);
        let cancel_flag = Arc::new(AtomicBool::new(false));

        self.live_runner.runner_rx = Some(rx);
        self.live_runner.active_run_id = Some(run_id);
        self.live_runner.is_running = true;
        self.live_runner.cancel_flag = Some(Arc::clone(&cancel_flag));
        self.live_runner.run_status = "Starting...".to_string();
        self.live_runner.step_traces.clear();
        self.live_runner.http_errors.clear();
        self.live_runner.screenshots.clear();
        self.live_runner.findings.clear();
        self.live_runner.human_pause_reason = None;
        self.live_runner.logs.clear();
        self.live_runner.scenario_statuses.clear();
        self.live_runner.current_scenario_id = None;
        for scen in &scenarios {
            self.live_runner
                .scenario_statuses
                .insert(scen.id.clone(), "Pending".to_string());
        }

        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };

            rt.block_on(async move {
                let _ = tx
                    .send(RunnerEvent::RunStarted {
                        run_id,
                        project_id,
                    })
                    .await;

                let mut config = SidecarConfig::new(
                    PathBuf::from("sidecar/driver.mjs"),
                    PathBuf::from("data/evidence").join(run_id.to_string()),
                );
                config.headless = headless;
                config.record_video = record_video;

                let _ = tx
                    .send(RunnerEvent::Log {
                        level: "info".to_string(),
                        message: format!(
                            "Launching Playwright browser (headless={headless}, video={record_video})..."
                        ),
                    })
                    .await;

                let mut driver = match PlaywrightSidecarDriver::start(config) {
                    Ok(driver) => driver,
                    Err(err) => {
                        let _ = tx
                            .send(RunnerEvent::Log {
                                level: "error".to_string(),
                                message: format!("Failed to start browser sidecar: {err}"),
                            })
                            .await;
                        let _ = tx
                            .send(RunnerEvent::RunCompleted {
                                run_id,
                                status: RunStatus::Failed,
                            })
                            .await;
                        return;
                    }
                };

                let client_box: Box<dyn recette_orchestrator::LlmClient> = match provider_idx {
                    1 => match OpenAiCompatibleClient::new(api_key, "gpt-4o-mini", None) {
                        Ok(c) => Box::new(c),
                        Err(err) => {
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "error".to_string(),
                                    message: format!("Failed to initialize OpenAI client: {err}"),
                                })
                                .await;
                            let _ = driver.close();
                            let _ = tx
                                .send(RunnerEvent::RunCompleted {
                                    run_id,
                                    status: RunStatus::Failed,
                                })
                                .await;
                            return;
                        }
                    },
                    _ => match GeminiClient::new(
                        api_key,
                        gemini_executor_model_id(executor_model_idx),
                    ) {
                        Ok(c) => Box::new(c),
                        Err(err) => {
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "error".to_string(),
                                    message: format!("Failed to initialize Gemini client: {err}"),
                                })
                                .await;
                            let _ = driver.close();
                            let _ = tx
                                .send(RunnerEvent::RunCompleted {
                                    run_id,
                                    status: RunStatus::Failed,
                                })
                                .await;
                            return;
                        }
                    },
                };

                let mut session_mgr = RoleSessionManager::new(accounts.clone());
                let executor = Executor::new(25, 3);
                let mut passed = 0usize;
                let mut failed = 0usize;
                let mut paused = 0usize;
                let mut aborted = false;
                let mut reported_http_errors = 0usize;

                for (idx, scen) in scenarios.iter().enumerate() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        aborted = true;
                        for rem in &scenarios[idx..] {
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "warn".to_string(),
                                    message: format!("[SCENARIO_STATUS:{}:Aborted]", rem.id),
                                })
                                .await;
                        }
                        break;
                    }

                    let _ = tx
                        .send(RunnerEvent::Log {
                            level: "info".to_string(),
                            message: format!("[SCENARIO_STATUS:{}:Running]", scen.id),
                        })
                        .await;
                    let _ = tx
                        .send(RunnerEvent::Log {
                            level: "info".to_string(),
                            message: format!("Starting scenario {} — {}", scen.id, scen.title),
                        })
                        .await;

                    if let Some(role_key) = &scen.account
                        && accounts.contains_key(role_key)
                        && let Err(err) = session_mgr.switch_role(role_key, &base_url, &mut driver)
                    {
                        let _ = tx
                            .send(RunnerEvent::Log {
                                level: "warn".to_string(),
                                message: format!(
                                    "Role switch to '{role_key}' for {} failed: {err}",
                                    scen.id
                                ),
                            })
                            .await;
                    }

                    let target_url = if let Some(first_route) = scen.routes.first() {
                        if first_route.starts_with("http://")
                            || first_route.starts_with("https://")
                        {
                            first_route.clone()
                        } else {
                            let clean_base = base_url.trim_end_matches('/');
                            let clean_route = if first_route.starts_with('/') {
                                first_route.clone()
                            } else {
                                format!("/{first_route}")
                            };
                            format!("{clean_base}{clean_route}")
                        }
                    } else {
                        base_url.clone()
                    };

                    let initial_snapshot = match driver.navigate(&target_url) {
                        Ok(snap) => snap,
                        Err(err) => {
                            failed += 1;
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "error".to_string(),
                                    message: format!("[SCENARIO_STATUS:{}:Failed]", scen.id),
                                })
                                .await;
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "error".to_string(),
                                    message: format!(
                                        "Initial navigation to '{target_url}' failed for {}: {err}",
                                        scen.id
                                    ),
                                })
                                .await;
                            continue;
                        }
                    };

                    let mut objective_parts = vec![format!("Title: {}", scen.title)];
                    if !scen.routes.is_empty() {
                        objective_parts.push(format!("Routes: {}", scen.routes.join(", ")));
                    }
                    if !scen.steps.is_empty() {
                        let steps_text = scen
                            .steps
                            .iter()
                            .enumerate()
                            .map(|(i, s)| format!("{}. {}", i + 1, s))
                            .collect::<Vec<_>>()
                            .join("\n");
                        objective_parts.push(format!("Steps:\n{steps_text}"));
                    }
                    if !scen.cross_checks.is_empty() {
                        let checks_text = scen
                            .cross_checks
                            .iter()
                            .map(|c| format!("- {c}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        objective_parts.push(format!("Cross-checks:\n{checks_text}"));
                    }
                    let objective = objective_parts.join("\n\n");

                    let cached_steps = if replay_mode {
                        recorded_replays
                            .lock()
                            .ok()
                            .and_then(|map| map.get(&scen.id).cloned())
                            .filter(|steps| !steps.is_empty())
                    } else {
                        None
                    };

                    if let Some(steps) = cached_steps {
                        let _ = tx
                            .send(RunnerEvent::Log {
                                level: "info".to_string(),
                                message: format!(
                                    "[{}] Replaying {} cached steps deterministically (0 LLM calls)...",
                                    scen.id,
                                    steps.len()
                                ),
                            })
                            .await;
                        let replay_runner = ReplayRunner::new(executor.clone());
                        match replay_runner
                            .replay_scenario(
                                run_id,
                                &scen.id,
                                &objective,
                                &steps,
                                &replay_vars,
                                &mut driver,
                                Some(client_box.as_ref()),
                                &tx,
                            )
                            .await
                        {
                            Ok(outcome) => {
                                let status_label = match outcome {
                                    ReplayOutcome::ReplayedDeterministically { steps_executed } => {
                                        passed += 1;
                                        let _ = tx
                                            .send(RunnerEvent::Log {
                                                level: "info".to_string(),
                                                message: format!(
                                                    "{} replayed deterministically ({steps_executed} steps, 0 LLM calls)",
                                                    scen.id
                                                ),
                                            })
                                            .await;
                                        "Passed"
                                    }
                                    ReplayOutcome::ReplayedWithAiFallback {
                                        deterministic_steps,
                                        fallback_outcome,
                                    } => match fallback_outcome {
                                        ExecutorOutcome::Completed { summary } => {
                                            passed += 1;
                                            let _ = tx
                                                .send(RunnerEvent::Log {
                                                    level: "info".to_string(),
                                                    message: format!(
                                                        "{} passed after {deterministic_steps} replay steps + AI fallback: {summary}",
                                                        scen.id
                                                    ),
                                                })
                                                .await;
                                            "Passed"
                                        }
                                        ExecutorOutcome::PausedForHuman { .. } => {
                                            paused += 1;
                                            "Paused"
                                        }
                                        ExecutorOutcome::Stalled { .. } => {
                                            failed += 1;
                                            "Stalled"
                                        }
                                        ExecutorOutcome::BudgetExhausted { .. }
                                        | ExecutorOutcome::Failed { .. } => {
                                            failed += 1;
                                            "Failed"
                                        }
                                    },
                                    ReplayOutcome::Failed { step_index, reason } => {
                                        failed += 1;
                                        let _ = tx
                                            .send(RunnerEvent::Log {
                                                level: "error".to_string(),
                                                message: format!(
                                                    "{} replay failed at step {step_index}: {reason}",
                                                    scen.id
                                                ),
                                            })
                                            .await;
                                        "Failed"
                                    }
                                };
                                let _ = tx
                                    .send(RunnerEvent::Log {
                                        level: "info".to_string(),
                                        message: format!("[SCENARIO_STATUS:{}:{status_label}]", scen.id),
                                    })
                                    .await;
                                if scen.capture_screenshot
                                    && let Ok(path) = driver.screenshot(&scen.id)
                                {
                                    let sha256 = driver
                                        .verified_screenshots()
                                        .last()
                                        .map(|s| s.sha256.clone())
                                        .unwrap_or_default();
                                    let _ = tx
                                        .send(RunnerEvent::ScreenshotCaptured {
                                            run_id,
                                            label: scen.id.clone(),
                                            file_path: path,
                                            sha256,
                                        })
                                        .await;
                                }
                            }
                            Err(err) => {
                                failed += 1;
                                let _ = tx
                                    .send(RunnerEvent::Log {
                                        level: "error".to_string(),
                                        message: format!("[SCENARIO_STATUS:{}:Failed]", scen.id),
                                    })
                                    .await;
                                let _ = tx
                                    .send(RunnerEvent::Log {
                                        level: "error".to_string(),
                                        message: format!("{} replay error: {err}", scen.id),
                                    })
                                    .await;
                            }
                        }
                        continue;
                    }

                    match executor
                        .run_scenario_with_snapshot(
                            run_id,
                            &scen.id,
                            &objective,
                            initial_snapshot,
                            &mut driver,
                            client_box.as_ref(),
                            &tx,
                        )
                        .await
                    {
                        Ok(res) => {
                            let status_label = match &res.outcome {
                                ExecutorOutcome::Completed { summary } => {
                                    passed += 1;
                                    let replay_steps: Vec<ReplayStep> = res
                                        .traces
                                        .iter()
                                        .filter(|t| {
                                            t.status == "ok"
                                                && matches!(
                                                    t.action.as_str(),
                                                    "navigate"
                                                        | "snapshot"
                                                        | "click"
                                                        | "fill"
                                                        | "select"
                                                        | "press"
                                                        | "wait_for"
                                                        | "reload"
                                                        | "screenshot"
                                                )
                                        })
                                        .map(|t| ReplayStep {
                                            index: t.step_index,
                                            action: t.action.clone(),
                                            target: t.target.clone(),
                                            value: t.value.clone(),
                                        })
                                        .collect();
                                    if !replay_steps.is_empty()
                                        && let Ok(mut map) = recorded_replays.lock()
                                    {
                                        map.insert(scen.id.clone(), replay_steps);
                                    }
                                    let _ = tx
                                        .send(RunnerEvent::Log {
                                            level: "info".to_string(),
                                            message: format!("{} passed: {summary}", scen.id),
                                        })
                                        .await;
                                    "Passed"
                                }
                                ExecutorOutcome::PausedForHuman { .. } => {
                                    paused += 1;
                                    "Paused"
                                }
                                ExecutorOutcome::Stalled { reason } => {
                                    failed += 1;
                                    let _ = tx
                                        .send(RunnerEvent::Log {
                                            level: "warn".to_string(),
                                            message: format!("{} stalled: {reason}", scen.id),
                                        })
                                        .await;
                                    "Stalled"
                                }
                                ExecutorOutcome::BudgetExhausted { max_steps } => {
                                    failed += 1;
                                    let _ = tx
                                        .send(RunnerEvent::Log {
                                            level: "warn".to_string(),
                                            message: format!(
                                                "{} reached step budget ({max_steps} steps)",
                                                scen.id
                                            ),
                                        })
                                        .await;
                                    "Failed"
                                }
                                ExecutorOutcome::Failed { reason } => {
                                    failed += 1;
                                    let _ = tx
                                        .send(RunnerEvent::Log {
                                            level: "error".to_string(),
                                            message: format!("{} failed: {reason}", scen.id),
                                        })
                                        .await;
                                    "Failed"
                                }
                            };

                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "info".to_string(),
                                    message: format!("[SCENARIO_STATUS:{}:{status_label}]", scen.id),
                                })
                                .await;

                            if scen.capture_screenshot && res.screenshots.is_empty()
                                && let Ok(path) = driver.screenshot(&scen.id)
                            {
                                let sha256 = driver
                                    .verified_screenshots()
                                    .last()
                                    .map(|s| s.sha256.clone())
                                    .unwrap_or_default();
                                let _ = tx
                                    .send(RunnerEvent::ScreenshotCaptured {
                                        run_id,
                                        label: scen.id.clone(),
                                        file_path: path,
                                        sha256,
                                    })
                                    .await;
                            }
                        }
                        Err(err) => {
                            failed += 1;
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "error".to_string(),
                                    message: format!("[SCENARIO_STATUS:{}:Failed]", scen.id),
                                })
                                .await;
                            let _ = tx
                                .send(RunnerEvent::Log {
                                    level: "error".to_string(),
                                    message: format!("Scenario {} execution error: {err}", scen.id),
                                })
                                .await;
                        }
                    }

                    let facts = driver.facts();
                    if facts.http_errors.len() > reported_http_errors {
                        for err_fact in &facts.http_errors[reported_http_errors..] {
                            let _ = tx
                                .send(RunnerEvent::HttpErrorObserved {
                                    run_id,
                                    fact: err_fact.clone(),
                                })
                                .await;
                        }
                        reported_http_errors = facts.http_errors.len();
                    }
                }

                let _ = driver.close();

                let final_status = if aborted {
                    RunStatus::Aborted
                } else if failed == 0 && paused == 0 && passed > 0 {
                    RunStatus::Passed
                } else if passed > 0 {
                    RunStatus::Partial
                } else {
                    RunStatus::Failed
                };

                let _ = tx
                    .send(RunnerEvent::RunCompleted {
                        run_id,
                        status: final_status,
                    })
                    .await;
            });
        });
    }

    fn drain_runner_events(&mut self) {
        let Some(rx) = self.live_runner.runner_rx.as_mut() else {
            return;
        };

        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(event) => match event {
                    RunnerEvent::RunStarted { run_id, .. } => {
                        self.live_runner.active_run_id = Some(run_id);
                        self.live_runner.is_running = true;
                        self.live_runner.run_status = "Running".to_string();
                    }
                    RunnerEvent::StepRecorded {
                        scenario_code,
                        step_index,
                        action,
                        observed,
                        ..
                    } => {
                        self.live_runner.current_scenario_id = Some(scenario_code.clone());
                        self.live_runner
                            .scenario_statuses
                            .insert(scenario_code.clone(), "Running".to_string());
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
                        self.live_runner
                            .scenario_statuses
                            .insert(scenario_code.clone(), "Paused".to_string());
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
                        self.live_runner.is_running = false;
                        self.live_runner.cancel_flag = None;
                        self.live_runner.current_scenario_id = None;
                        self.live_runner.run_status = format!("Completed ({})", status.as_str());
                    }
                    RunnerEvent::Log { level, message } => {
                        if let Some(rest) = message.strip_prefix("[SCENARIO_STATUS:")
                            && let Some(inner) = rest.strip_suffix(']')
                            && let Some((scen_id, status)) = inner.rsplit_once(':')
                        {
                            self.live_runner
                                .scenario_statuses
                                .insert(scen_id.to_string(), status.to_string());
                            if status == "Running" {
                                self.live_runner.current_scenario_id = Some(scen_id.to_string());
                            } else if self.live_runner.current_scenario_id.as_deref()
                                == Some(scen_id)
                            {
                                self.live_runner.current_scenario_id = None;
                            }
                        } else {
                            self.live_runner
                                .logs
                                .push(format!("[{level}] {message}"));
                        }
                    }
                },
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if disconnected {
            self.live_runner.runner_rx = None;
            if self.live_runner.is_running {
                self.live_runner.is_running = false;
                self.live_runner.cancel_flag = None;
                self.live_runner.current_scenario_id = None;
                if self.live_runner.run_status == "Running"
                    || self.live_runner.run_status == "Starting..."
                    || self.live_runner.run_status == "Stopping..."
                {
                    self.live_runner.run_status = "Stopped".to_string();
                }
            }
        }
    }

    fn render_live_runner_view(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let is_running = self.live_runner.is_running;

        let status_tone = if self.live_runner.run_status.contains("passed") {
            Tone::Success
        } else if self.live_runner.run_status.contains("failed")
            || self.live_runner.run_status.contains("Failed")
        {
            Tone::Danger
        } else if self.live_runner.run_status.contains("Paused")
            || self.live_runner.run_status.contains("Stopping")
            || self.live_runner.run_status.contains("partial")
            || self.live_runner.run_status.contains("aborted")
            || self.live_runner.run_status == "Stopped"
        {
            Tone::Warning
        } else if is_running {
            Tone::Accent
        } else {
            Tone::Neutral
        };

        ui.row().w_fill().justify_between().items_center().children(|ui| {
            ui.column().gap(2).children(|ui| {
                ui.heading("Live Runner");
                ui.text("Run all scenarios, a selected subset, or a single scenario in a live browser with Host-Verified Evidence.")
                    .muted();
            });
            ui.row().gap(8).items_center().children(|ui| {
                if is_running {
                    ui.spinner();
                }
                ui.badge(&self.live_runner.run_status).tone(status_tone);
                if let Some(run_id) = self.live_runner.active_run_id {
                    ui.kbd(truncate_display(&run_id.to_string(), 8));
                }
            });
        });

        let mut play_all = false;
        let mut play_selected = false;
        let mut play_single: Option<String> = None;
        let mut stop_run = false;
        let mut clear_output = false;
        let mut open_test_plans = false;
        let mut load_sample = false;
        let mut open_settings = false;
        let mut select_all = false;
        let mut select_none = false;
        let mut toggle_scenario: Option<String> = None;

        let provider_id = self.current_provider_id();
        let has_api_key = matches!(
            self.secrets.get_api_key(provider_id),
            Ok(Some(ref k)) if !k.trim().is_empty()
        );

        if let Some(plan) = self.parsed_plan.clone() {
            let total_scenarios = plan.scenarios.len();
            let selected_count = plan
                .scenarios
                .iter()
                .filter(|s| self.live_runner.selected_scenario_ids.contains(&s.id))
                .count();

            // Control Bar Card
            ui.card().w_fill().p(14).gap(12).children(|ui| {
                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        if ui
                            .button(format!("Play All ({total_scenarios})"))
                            .icon(IconName::Play)
                            .primary()
                            .disabled(is_running || total_scenarios == 0)
                            .clicked()
                        {
                            play_all = true;
                        }
                        if ui
                            .button(format!("Play Selected ({selected_count})"))
                            .icon(IconName::Play)
                            .outline()
                            .disabled(is_running || selected_count == 0)
                            .clicked()
                        {
                            play_selected = true;
                        }
                        if ui
                            .button("Stop")
                            .outline()
                            .disabled(!is_running)
                            .clicked()
                        {
                            stop_run = true;
                        }
                        if ui
                            .button("Clear")
                            .icon(IconName::Trash)
                            .ghost()
                            .small()
                            .disabled(is_running)
                            .clicked()
                        {
                            clear_output = true;
                        }
                    });

                    ui.row().gap(6).items_center().children(|ui| {
                        if ui
                            .button(if self.live_runner.headless {
                                "Headless: ON"
                            } else {
                                "Headless: OFF"
                            })
                            .outline()
                            .small()
                            .disabled(is_running)
                            .clicked()
                        {
                            self.live_runner.headless = !self.live_runner.headless;
                        }
                        if ui
                            .button(if self.live_runner.record_video {
                                "Video: ON"
                            } else {
                                "Video: OFF"
                            })
                            .outline()
                            .small()
                            .disabled(is_running)
                            .clicked()
                        {
                            self.live_runner.record_video = !self.live_runner.record_video;
                        }
                        let cached_count = self
                            .live_runner
                            .recorded_replays
                            .lock()
                            .map(|m| m.len())
                            .unwrap_or(0);
                        let replay_label = if self.live_runner.replay_mode {
                            format!("Replay: ON ({cached_count})")
                        } else {
                            format!("Replay: OFF ({cached_count})")
                        };
                        if ui
                            .button(replay_label)
                            .outline()
                            .small()
                            .disabled(is_running)
                            .clicked()
                        {
                            self.live_runner.replay_mode = !self.live_runner.replay_mode;
                        }
                    });
                });

                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::Globe)
                            .size(15)
                            .text_color(theme.accent);
                        ui.text(truncate_display(&plan.suite.name, 42))
                            .font_semibold();
                        ui.text(truncate_display(&plan.suite.base_url, 48))
                            .text_sm()
                            .muted()
                            .mono();
                    });
                    ui.row().gap(6).items_center().children(|ui| {
                        let provider_label = PROVIDERS
                            .iter()
                            .find(|(idx, _)| *idx == self.provider_idx)
                            .map(|(_, name)| *name)
                            .unwrap_or("Gemini API");
                        ui.badge(provider_label).primary();
                        if !has_api_key
                            && ui
                                .button("Set API Key")
                                .icon(IconName::Settings)
                                .outline()
                                .small()
                                .clicked()
                        {
                            open_settings = true;
                        }
                    });
                });

                if !has_api_key {
                    ui.alert(format!(
                        "No API key saved for '{provider_id}'. Add your key in Settings before starting a live run."
                    ))
                    .warning();
                }
            });

            // Scenario Queue Card
            ui.card().w_fill().p(14).gap(10).children(|ui| {
                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::Layers)
                            .size(16)
                            .text_color(theme.accent);
                        ui.text("Scenario Queue").font_semibold();
                        ui.badge(total_scenarios).primary();
                    });
                    ui.row().gap(6).items_center().children(|ui| {
                        if ui
                            .button("Select All")
                            .ghost()
                            .small()
                            .disabled(is_running || total_scenarios == 0)
                            .clicked()
                        {
                            select_all = true;
                        }
                        if ui
                            .button("Select None")
                            .ghost()
                            .small()
                            .disabled(is_running || selected_count == 0)
                            .clicked()
                        {
                            select_none = true;
                        }
                    });
                });

                for scen in &plan.scenarios {
                    let is_selected = self.live_runner.selected_scenario_ids.contains(&scen.id);
                    let scen_status = self
                        .live_runner
                        .scenario_statuses
                        .get(&scen.id)
                        .map(String::as_str)
                        .unwrap_or("Idle");

                    let scen_tone = match scen_status {
                        "Passed" => Tone::Success,
                        "Failed" | "Stalled" => Tone::Danger,
                        "Paused" | "Aborted" => Tone::Warning,
                        "Running" => Tone::Accent,
                        _ => Tone::Neutral,
                    };

                    ui.row()
                        .w_fill()
                        .bg_muted()
                        .bordered()
                        .rounded_md()
                        .p(10)
                        .justify_between()
                        .items_center()
                        .children(|ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                let select_btn = ui
                                    .button(if is_selected { "Selected" } else { "Select" })
                                    .small()
                                    .disabled(is_running);
                                let select_clicked = if is_selected {
                                    select_btn.icon(IconName::Check).primary().clicked()
                                } else {
                                    select_btn.outline().clicked()
                                };
                                if select_clicked {
                                    toggle_scenario = Some(scen.id.clone());
                                }

                                ui.badge(&scen.id).primary();
                                ui.badge(&scen.module);
                                ui.text(truncate_display(&scen.title, 56))
                                    .font_medium();
                                if let Some(account) = &scen.account {
                                    ui.badge(account).icon(IconName::User);
                                }
                            });

                            ui.row().gap(8).items_center().children(|ui| {
                                if scen_status != "Idle" {
                                    ui.badge(scen_status).tone(scen_tone);
                                }
                                if ui
                                    .button("Play")
                                    .icon(IconName::Play)
                                    .outline()
                                    .small()
                                    .disabled(is_running)
                                    .clicked()
                                {
                                    play_single = Some(scen.id.clone());
                                }
                            });
                        });
                }
            });
        } else {
            ui.card().w_fill().p(20).gap(12).children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.icon(IconName::Play)
                        .size(18)
                        .text_color(theme.accent);
                    ui.text("How to Start a Live Test").font_semibold();
                });
                ui.text("1. Load a sample plan or generate one from plain text in Test Plans.")
                    .text_sm()
                    .muted();
                ui.text("2. Make sure your AI provider API key is saved in Settings.")
                    .text_sm()
                    .muted();
                ui.text("3. Click Play All to run the full suite, or Play on any individual scenario.")
                    .text_sm()
                    .muted();

                ui.row().gap(8).items_center().children(|ui| {
                    if ui
                        .button("Open Test Plans")
                        .icon(IconName::FileCode)
                        .primary()
                        .clicked()
                    {
                        open_test_plans = true;
                    }
                    if ui
                        .button("Load Sample Plan")
                        .icon(IconName::Sparkle)
                        .outline()
                        .clicked()
                    {
                        load_sample = true;
                    }
                    if !has_api_key
                        && ui
                            .button("Configure API Key")
                            .icon(IconName::Settings)
                            .outline()
                            .clicked()
                    {
                        open_settings = true;
                    }
                });
            });
        }

        if let Some(reason) = &self.live_runner.human_pause_reason {
            ui.alert(reason)
                .warning()
                .title("Human Intervention Required");
        }

        ui.row().w_fill().gap(16).items_start().children(|ui| {
            ui.card().w_fill().p(14).gap(8).children(|ui| {
                ui.row().w_fill().justify_between().items_center().children(|ui| {
                    ui.text("Step Trace Stream").font_semibold();
                    ui.badge(self.live_runner.step_traces.len()).primary();
                });

                if self.live_runner.step_traces.is_empty() {
                    ui.text("No browser steps recorded yet. Click Play All or Play on a scenario to begin.")
                        .text_sm()
                        .muted();
                } else {
                    for line in self.live_runner.step_traces.iter().rev().take(30).rev() {
                        ui.text(truncate_display(line, 140)).text_sm().mono();
                    }
                }

                if !self.live_runner.logs.is_empty() {
                    ui.container(Style::default().w_fill().h(1).bg(theme.border));
                    ui.text(format_args!(
                        "Runner Logs ({})",
                        self.live_runner.logs.len()
                    ))
                    .text_sm()
                    .font_semibold();
                    for log_line in self.live_runner.logs.iter().rev().take(12).rev() {
                        ui.text(truncate_display(log_line, 140))
                            .text_sm()
                            .muted()
                            .mono();
                    }
                }
            });

            ui.card().w_fill().p(14).gap(8).children(|ui| {
                ui.text("Host-Verified Evidence").font_semibold();
                ui.row().gap(6).items_center().children(|ui| {
                    let http_tone = if self.live_runner.http_errors.is_empty() {
                        Tone::Neutral
                    } else {
                        Tone::Danger
                    };
                    let shot_tone = if self.live_runner.screenshots.is_empty() {
                        Tone::Neutral
                    } else {
                        Tone::Success
                    };
                    let finding_tone = if self.live_runner.findings.is_empty() {
                        Tone::Neutral
                    } else {
                        Tone::Warning
                    };
                    ui.badge(format_args!(
                        "{} HTTP errors",
                        self.live_runner.http_errors.len()
                    ))
                    .tone(http_tone);
                    ui.badge(format_args!(
                        "{} screenshots",
                        self.live_runner.screenshots.len()
                    ))
                    .tone(shot_tone);
                    ui.badge(format_args!(
                        "{} findings",
                        self.live_runner.findings.len()
                    ))
                    .tone(finding_tone);
                });

                if self.live_runner.http_errors.is_empty()
                    && self.live_runner.screenshots.is_empty()
                    && self.live_runner.findings.is_empty()
                {
                    ui.text("Verified HTTP errors (>= 400), SHA-256 screenshots, and AI findings will stream here during execution.")
                        .text_sm()
                        .muted();
                } else {
                    for err in &self.live_runner.http_errors {
                        ui.text(format_args!("{} {} -> {}", err.method, err.url, err.status))
                            .text_sm()
                            .mono();
                    }
                    for (label, details) in &self.live_runner.screenshots {
                        ui.text(format_args!("Screenshot [{label}]: {details}"))
                            .text_sm()
                            .mono();
                    }
                    for (cat, title) in &self.live_runner.findings {
                        ui.text(format_args!("[{cat}] {}", truncate_display(title, 100)))
                            .text_sm();
                    }
                }
            });
        });

        // Apply deferred actions
        if open_test_plans {
            self.active_tab = NavTab::TestPlans;
        }
        if open_settings {
            self.active_tab = NavTab::Settings;
        }
        if load_sample {
            self.plan_source_input = self.sample_plan_yaml();
            self.parse_active_plan();
        }
        if select_all {
            if let Some(plan) = &self.parsed_plan {
                for scen in &plan.scenarios {
                    self.live_runner
                        .selected_scenario_ids
                        .insert(scen.id.clone());
                }
            }
        }
        if select_none {
            self.live_runner.selected_scenario_ids.clear();
        }
        if let Some(id) = toggle_scenario {
            if !self.live_runner.selected_scenario_ids.remove(&id) {
                self.live_runner.selected_scenario_ids.insert(id);
            }
        }
        if clear_output {
            self.clear_live_runner_output();
        }
        if stop_run {
            self.stop_live_run();
        }
        if play_all {
            self.start_live_run(None);
        } else if play_selected {
            let ids: Vec<String> = self
                .parsed_plan
                .as_ref()
                .map(|p| {
                    p.scenarios
                        .iter()
                        .filter(|s| self.live_runner.selected_scenario_ids.contains(&s.id))
                        .map(|s| s.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            self.start_live_run(Some(ids));
        } else if let Some(scen_id) = play_single {
            self.start_live_run(Some(vec![scen_id]));
        }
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

            if self.provider_idx == 0 {
                ui.field("Live Runner Model (Gemini)").children(|ui| {
                    ui.select(&mut self.executor_model_idx, &GEMINI_EXECUTOR_MODELS)
                        .aria_label("Live Runner Model")
                        .response()
                });
            }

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
