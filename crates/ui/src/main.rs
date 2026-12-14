use std::path::PathBuf;

use cpui::{App, Options, Ui};
use recette_core::{Account, HttpErrorFact, NewProject, Project, RunnerEvent};
use recette_storage::{KeyringSecretStore, SecretStore, Storage};
use tokio::sync::mpsc;
use uuid::Uuid;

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
    const ALL: [Self; 5] = [
        Self::Projects,
        Self::TestPlans,
        Self::LiveRunner,
        Self::Reports,
        Self::Settings,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::TestPlans => "Test Plans",
            Self::LiveRunner => "Live Runner",
            Self::Reports => "Reports",
            Self::Settings => "Settings",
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
        ui.column().w(230).h_fill().p(16).gap(12).children(|ui| {
            ui.heading("RecettePilot");
            ui.text("Pure-Rust E2E Recette").text_sm().muted();
            ui.badge("Phase 0 · CPUI");

            ui.column().w_fill().gap(6).py(8).children(|ui| {
                for tab in NavTab::ALL {
                    let active = self.active_tab == tab;
                    let btn = ui.button(tab.label()).w_fill();
                    let clicked = if active {
                        btn.primary().clicked()
                    } else {
                        btn.ghost().clicked()
                    };
                    if clicked {
                        self.active_tab = tab;
                    }
                }
            });

            ui.spacer();

            ui.column().w_fill().p(10).gap(4).children(|ui| {
                ui.text("ACTIVE PROJECT").text_sm().muted();
                if let Some(project) = self.selected_project() {
                    ui.text(&project.name).font_semibold();
                    ui.text(&project.base_url).text_sm().muted();
                    ui.text(format_args!(
                        "{} · {}",
                        project.active_environment, project.run_prefix
                    ))
                    .text_sm()
                    .muted();
                } else {
                    ui.text("None selected").text_sm().muted();
                }
            });
        });
    }

    fn render_banners(&self, ui: &mut Ui<'_>) {
        if let Some(msg) = &self.status_message {
            ui.text(msg).text_sm();
        }
        if let Some(err) = &self.error_message {
            ui.text(err).text_sm();
        }
    }

    fn render_projects_view(&mut self, ui: &mut Ui<'_>) {
        ui.heading("Projects");
        ui.text("Manage target web applications, base URLs, and test-data prefixes.")
            .muted();

        ui.column().w_fill().p(16).gap(10).children(|ui| {
            ui.text("Add Project").font_semibold();
            ui.row().w_fill().gap(10).children(|ui| {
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

            ui.row().w_fill().gap(10).children(|ui| {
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

            ui.row().gap(8).children(|ui| {
                if ui.button("Create Project").primary().clicked() {
                    self.add_project();
                }
            });
        });

        ui.text(format_args!("Saved Projects ({})", self.projects.len()))
            .font_semibold();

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
            ui.text("No projects yet. Create your first project above.")
                .muted();
        } else {
            for (project, suites, runs, anomalies) in project_snapshots {
                let is_selected = self.selected_project_id == Some(project.id);
                ui.row()
                    .w_fill()
                    .p(12)
                    .gap(12)
                    .justify_between()
                    .items_center()
                    .children(|ui| {
                        ui.column().gap(2).children(|ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                ui.text(&project.name).font_semibold();
                                ui.badge(&project.active_environment);
                                if is_selected {
                                    ui.badge("Active");
                                }
                            });
                            ui.text(format_args!(
                                "{} · prefix {} · {} suites · {} runs · {} anomalies",
                                project.base_url, project.run_prefix, suites, runs, anomalies
                            ))
                            .text_sm()
                            .muted();
                        });
                        ui.row().gap(8).children(|ui| {
                            if !is_selected && ui.button("Select").outline().small().clicked() {
                                select_id = Some(project.id);
                            }
                            if ui.button("Delete").outline().small().clicked() {
                                delete_id = Some(project.id);
                            }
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

    fn render_test_plans_view(&self, ui: &mut Ui<'_>) {
        ui.heading("Test Plans");
        ui.text("Declarative YAML suites, variables, and multi-role RBAC accounts.")
            .muted();

        if let Some(project) = self.selected_project() {
            ui.text(format_args!(
                "Active Project: {} ({}) — {} configured role accounts",
                project.name,
                project.base_url,
                self.accounts.len()
            ));
            ui.text("YAML suite parser, {{RUN_PREFIX}} substitution, and deterministic replay arrive in Phase 3.")
                .text_sm()
                .muted();
        } else {
            ui.text("Select or create a project first to manage test plans.")
                .muted();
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
                        ui.text(line).text_sm();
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
                    ui.text(format_args!("[{cat}] {title}")).text_sm();
                }
            });
        });
    }

    fn render_reports_view(&self, ui: &mut Ui<'_>) {
        ui.heading("Reports");
        ui.text("Dual export: Internal Technical Recette (.md) and Client-Ready Word Report (.docx).")
            .muted();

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
