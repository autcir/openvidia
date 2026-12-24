//! Rune native desktop client for the harness. The window is a pure view over
//! `HarnessUi`: pure state in `HarnessState`, side effects only in queued press
//! handlers. It polls the persisted runtime state every two seconds and works
//! headless (`--snap`) for automated screenshots and element-tree checks.

use rune::tok::{self, radius, space, type_};
use rune::{AppSpec, Cx, El, ScrollSpec, col, el, row, text};
use std::path::{Path, PathBuf};

use crate::runtime::HarnessRuntime;
use crate::state::{HarnessState, WorkerStatus, load_state};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Board,
    Providers,
    Workers,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Board => "Board",
            Self::Providers => "Providers",
            Self::Workers => "Workers",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Board => "tab-board",
            Self::Providers => "tab-providers",
            Self::Workers => "tab-workers",
        }
    }
}

pub struct HarnessUi {
    pub root: PathBuf,
    pub state_dir: PathBuf,
    pub state: HarnessState,
    pub selected_round: Option<String>,
    pub tab: Tab,
    pub dark: bool,
    pub tick: f64,
    pub error: Option<String>,
    pub status_message: String,
}

impl HarnessUi {
    pub fn open(root: &Path, state_dir: &Path) -> Self {
        let mut ui = Self {
            root: root.to_path_buf(),
            state_dir: state_dir.to_path_buf(),
            state: load_state(state_dir).unwrap_or_default(),
            selected_round: None,
            tab: Tab::Board,
            dark: true,
            tick: 0.0,
            error: None,
            status_message: String::new(),
        };
        if ui.state.projects.is_empty()
            && let Ok(runtime) = HarnessRuntime::open(state_dir)
        {
            match runtime.register_project(root) {
                Ok(_) => ui.reload_state(),
                Err(error) => ui.error = Some(error),
            }
        } else if let Ok(runtime) = HarnessRuntime::open(state_dir)
            && runtime.rescan().is_ok()
        {
            ui.reload_state();
        }
        ui.selected_round = ui
            .state
            .active_project()
            .and_then(|project| project.rounds.first())
            .map(|round| round.id.clone());
        ui
    }

    pub fn reload_state(&mut self) {
        match load_state(&self.state_dir) {
            Ok(state) => {
                self.state = state;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn select_project(&mut self, project_id: &str) {
        self.state.active_project = Some(project_id.to_string());
        self.selected_round = self
            .state
            .project(project_id)
            .and_then(|project| project.rounds.first())
            .map(|round| round.id.clone());
        self.persist();
    }

    fn select_round(&mut self, round_id: &str) {
        self.selected_round = Some(round_id.to_string());
    }

    fn plan(&mut self, round_id: &str, role: &str) {
        let result = HarnessRuntime::open(&self.state_dir).and_then(|runtime| {
            let project = self
                .state
                .active_project()
                .map(|project| project.id.clone());
            runtime.plan_worker(project.as_deref(), round_id, role, None)
        });
        match result {
            Ok(worker) => {
                self.status_message = format!("planned {} ({})", worker.id, worker.model);
                self.reload_state();
                self.tab = Tab::Workers;
            }
            Err(error) => {
                self.error = Some(error);
            }
        }
    }

    fn persist(&self) {
        let _ = crate::state::save_state(&self.state_dir, &self.state);
    }

    fn refresh(&mut self) {
        self.reload_state();
        if self.error.is_none() {
            self.status_message = "state refreshed".to_string();
        }
    }

    fn start_round(&mut self, round_id: &str) {
        let Some(project) = self.state.active_project() else {
            self.error = Some("no active project".to_string());
            return;
        };
        let Some(round) = project.find_round(round_id) else {
            self.error = Some(format!("unknown round: {round_id}"));
            return;
        };
        let dir = PathBuf::from(&round.dir);
        let mut options = crate::swarm::RunOptions::default_cli();
        options.state_dir = self.state_dir.clone();
        self.status_message = format!("round started: {round_id}");
        self.error = None;
        std::thread::spawn(move || {
            if let Err(error) = crate::swarm::run_round(&dir, &options) {
                eprintln!("openvidia-harness round: {error}");
            }
        });
    }

    fn stop_worker(&mut self, worker_id: &str) {
        let result = crate::runtime::HarnessRuntime::open(&self.state_dir)
            .and_then(|runtime| runtime.stop_worker(worker_id));
        match result {
            Ok(worker) => {
                self.status_message = format!("stopped {}", worker.id);
                self.reload_state();
            }
            Err(error) => self.error = Some(error),
        }
    }
}

pub fn init() -> HarnessUi {
    let root = std::env::var("OPENVIDIA_HARNESS_ROOT")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    HarnessUi::open(&root, &crate::state::default_state_dir())
}

fn poll(ui: &mut HarnessUi, dt: f64, tx: &mut rune::Tx) -> bool {
    ui.tick += dt.max(0.0);
    if ui.tick < 2.0 {
        return false;
    }
    ui.tick = 0.0;
    let before = serde_json::to_string(&ui.state).unwrap_or_default();
    ui.reload_state();
    let after = serde_json::to_string(&ui.state).unwrap_or_default();
    if before != after {
        tx.instant();
        true
    } else {
        false
    }
}

fn status_color(ui: &HarnessUi, status: &WorkerStatus) -> rune::Color {
    match status {
        WorkerStatus::Done => tok::accent(0, ui.dark),
        WorkerStatus::Running | WorkerStatus::Gate => tok::accent(0, ui.dark),
        _ => tok::theme(ui.dark).text_secondary,
    }
}

fn badge(key: String, label: impl Into<String>, color: rune::Color) -> El {
    text(label.into())
        .key(key)
        .font(type_::LABEL)
        .px(space::S2)
        .py(2.0)
        .radius(radius::SM)
        .color(color)
}

fn button_simple(
    ui: &HarnessUi,
    key: &'static str,
    label: &'static str,
    action: impl Fn(&mut HarnessUi) + 'static,
) -> El {
    let t = tok::theme(ui.dark);
    el().key(key)
        .role("button")
        .label(label)
        .h(32.0)
        .px(space::S3)
        .center()
        .radius(radius::MD)
        .fill(t.card)
        .border(1.0, t.card_border)
        .on_press(move |s: &mut HarnessUi| action(s))
        .child(text(label).font(type_::LABEL).color(t.text))
}

fn sidebar(ui: &HarnessUi, t: tok::Theme) -> El {
    let mut panel = col()
        .key("sidebar")
        .w(280.0)
        .h_full()
        .gap(space::S2)
        .padding(space::S3)
        .fill(t.card)
        .border(1.0, t.card_border)
        .radius(radius::LG)
        .scroll(ScrollSpec::default());
    panel = panel.child(
        text("PROJECTS")
            .key("projects-label")
            .font(type_::LABEL)
            .color(t.text_secondary),
    );
    if ui.state.projects.is_empty() {
        panel = panel.child(
            text("No project registered. Run the harness in a repository or scan one.")
                .key("no-projects")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    }
    let active_id = ui.state.active_project().map(|project| project.id.clone());
    for project in &ui.state.projects {
        let id = project.id.clone();
        let selected = active_id.as_deref() == Some(project.id.as_str());
        let row = col()
            .key(format!("project-{}", project.id))
            .role("button")
            .label(format!("Project {}", project.name))
            .w_full()
            .gap(2.0)
            .padding(space::S2)
            .radius(radius::SM)
            .fill(if selected {
                tok::accent(0, ui.dark).alpha(0.14)
            } else {
                t.card
            })
            .border(1.0, t.card_border)
            .on_press(move |s: &mut HarnessUi| s.select_project(&id))
            .child(
                text(format!("{}  ({})", project.name, project.id))
                    .key(format!("project-name-{}", project.id))
                    .font(type_::LABEL)
                    .color(t.text),
            )
            .child(
                text(format!(
                    "{} rounds · {} orders · {} invalid",
                    project.rounds.len(),
                    project.order_count(),
                    project.error_count()
                ))
                .key(format!("project-meta-{}", project.id))
                .font(type_::BODY)
                .color(t.text_secondary),
            );
        panel = panel.child(row);
    }
    panel = panel.child(
        text("ROUNDS")
            .key("rounds-label")
            .font(type_::LABEL)
            .color(t.text_secondary),
    );
    if let Some(project) = ui.state.active_project() {
        if project.rounds.is_empty() {
            panel = panel.child(
                text(format!("No rounds in {}", project.config.giri))
                    .key("no-rounds")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            );
        }
        for round in &project.rounds {
            let round_id = round.id.clone();
            let selected = ui.selected_round.as_deref() == Some(round.id.as_str());
            panel = panel.child(
                el().key(format!("round-{}", round.id))
                    .role("button")
                    .label(format!("Round {}", round.id))
                    .w_full()
                    .h(34.0)
                    .px(space::S2)
                    .center_y()
                    .radius(radius::SM)
                    .fill(if selected {
                        tok::accent(0, ui.dark).alpha(0.14)
                    } else {
                        t.card
                    })
                    .border(1.0, t.card_border)
                    .on_press(move |s: &mut HarnessUi| s.select_round(&round_id))
                    .child(
                        text(format!(
                            "{} · {} valid{}",
                            round.id,
                            round.valid_count(),
                            if round.error_count() > 0 {
                                format!(" · {} bad", round.error_count())
                            } else {
                                String::new()
                            }
                        ))
                        .font(type_::LABEL)
                        .color(t.text),
                    ),
            );
        }
    }
    panel = panel.child(
        text("AGENTS")
            .key("agents-label")
            .font(type_::LABEL)
            .color(t.text_secondary),
    );
    if ui.state.workers.is_empty() {
        panel = panel.child(
            text("No workers planned yet.")
                .key("no-workers")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    }
    for worker in ui.state.workers.iter().rev().take(12) {
        let color = status_color(ui, &worker.status);
        panel = panel.child(
            col()
                .key(format!("agent-{}", worker.id))
                .w_full()
                .gap(1.0)
                .padding(space::S2)
                .radius(radius::SM)
                .fill(t.card)
                .border(1.0, t.card_border)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(
                            text(format!("{} · {}", worker.role, worker.round))
                                .key(format!("agent-name-{}", worker.id))
                                .font(type_::LABEL)
                                .color(t.text),
                        )
                        .child(
                            text(worker.status.label())
                                .key(format!("agent-status-{}", worker.id))
                                .font(type_::LABEL)
                                .color(color),
                        ),
                )
                .child(
                    text(format!("{} · {}", worker.model, worker.id))
                        .key(format!("agent-model-{}", worker.id))
                        .font(type_::BODY)
                        .color(t.text_secondary)
                        .wrap(),
                ),
        );
    }
    panel
}

fn summary_card(t: tok::Theme, key: &'static str, label: &'static str, value: String) -> El {
    col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .padding(space::S3)
        .radius(radius::MD)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(
            text(label)
                .key(format!("{key}-label"))
                .font(type_::LABEL)
                .color(t.text_secondary),
        )
        .child(
            text(value)
                .key(format!("{key}-value"))
                .font(type_::TITLE)
                .color(t.text),
        )
}

fn header(ui: &HarnessUi, t: tok::Theme) -> El {
    let bridge = ui
        .state
        .bridge
        .as_ref()
        .map(|bridge| {
            format!(
                "bridge {} · {} providers · {} models",
                bridge.url,
                bridge.providers.len(),
                bridge.models.len()
            )
        })
        .unwrap_or_else(|| "bridge not started".to_string());
    row()
        .key("header")
        .w_full()
        .justify_between()
        .center_y()
        .gap(space::S3)
        .child(
            col()
                .key("brand")
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("OpenVidia Harness")
                        .key("title")
                        .font(type_::TITLE)
                        .color(t.text),
                )
                .child(
                    text(format!(
                        "native TeamSwarm runtime · Rune desktop · {bridge}"
                    ))
                    .key("subtitle")
                    .font(type_::BODY)
                    .color(t.text_secondary),
                ),
        )
        .child(
            row()
                .key("header-actions")
                .gap(space::S2)
                .center_y()
                .child(button_simple(ui, "refresh", "Refresh", |s| s.refresh()))
                .child(button_simple(ui, "theme", "Theme", |s| s.dark = !s.dark)),
        )
}

fn tabs(ui: &HarnessUi, t: tok::Theme) -> El {
    let mut row = row().key("tabs").w_full().gap(space::S2);
    for tab in [Tab::Board, Tab::Providers, Tab::Workers] {
        let active = ui.tab == tab;
        let color = if active {
            tok::accent(0, ui.dark)
        } else {
            t.text_secondary
        };
        row = row.child(
            el().key(tab.key())
                .role("button")
                .label(tab.label())
                .h(32.0)
                .px(space::S3)
                .center()
                .radius(radius::MD)
                .fill(if active {
                    tok::accent(0, ui.dark).alpha(0.14)
                } else {
                    t.card
                })
                .border(1.0, t.card_border)
                .on_press(move |s: &mut HarnessUi| s.tab = tab)
                .child(text(tab.label()).font(type_::LABEL).color(color)),
        );
    }
    row
}

fn board(ui: &HarnessUi, t: tok::Theme) -> El {
    let mut panel = col().key("board").w_full().gap(space::S3);
    let Some(project) = ui.state.active_project() else {
        return panel.child(
            text("Register a project to discover TeamSwarm rounds and orders.")
                .key("board-empty")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    };
    panel = panel.child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(
                col()
                    .gap(2.0)
                    .child(
                        text(format!("{} · {}", project.name, project.root))
                            .key("active-project")
                            .font(type_::LABEL)
                            .color(t.text),
                    )
                    .child(
                        text(format!(
                            "{} · gate steps: {} · {}",
                            project.config.giri,
                            project.config.cancello.len(),
                            if project.config.descrizione.is_empty() {
                                "—"
                            } else {
                                &project.config.descrizione
                            }
                        ))
                        .key("active-config")
                        .font(type_::BODY)
                        .color(t.text_secondary),
                    ),
            )
            .child(badge(
                "project-badge".to_string(),
                format!(
                    "{} orders · {} invalid",
                    project.order_count(),
                    project.error_count()
                ),
                if project.error_count() == 0 {
                    tok::accent(0, ui.dark)
                } else {
                    t.text_secondary
                },
            )),
    );
    let Some(round) = ui
        .selected_round
        .as_deref()
        .and_then(|id| project.find_round(id))
        .or_else(|| project.rounds.first())
    else {
        return panel.child(
            text(format!("No rounds found under {}", project.config.giri))
                .key("no-rounds-main")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    };
    let round_id = round.id.clone();
    panel = panel.child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(
                text(format!(
                    "{} · {} · {}",
                    round.id,
                    round.dir,
                    round.orders.len()
                ))
                .key("round-title")
                .font(type_::LABEL)
                .color(t.text),
            )
            .child(
                el().key(format!("run-{}", round.id))
                    .role("button")
                    .label("Start round")
                    .h(30.0)
                    .px(space::S3)
                    .center()
                    .radius(radius::MD)
                    .fill(t.card)
                    .border(1.0, t.card_border)
                    .on_press(move |s: &mut HarnessUi| s.start_round(&round_id))
                    .child(
                        text("Start round")
                            .font(type_::LABEL)
                            .color(tok::accent(0, ui.dark)),
                    ),
            ),
    );
    if round.orders.is_empty() {
        panel = panel.child(
            text("This round has no orders yet.")
                .key("round-empty")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    }
    for loaded in &round.orders {
        let role = loaded.role.clone();
        let project_id = project.id.clone();
        let round_id = round.id.clone();
        let worker = ui
            .state
            .worker_for(&project.id, &round.id, &loaded.role)
            .cloned();
        let mut card = col()
            .key(format!("order-{}-{}", round.id, loaded.role))
            .w_full()
            .gap(space::S2)
            .padding(space::S3)
            .radius(radius::MD)
            .fill(t.card)
            .border(1.0, t.card_border);
        match &loaded.order {
            Some(order) => {
                card = card
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .center_y()
                            .child(
                                text(format!("{} · {}", loaded.role, order.kind))
                                    .key(format!("order-role-{}", loaded.role))
                                    .font(type_::TITLE)
                                    .color(t.text),
                            )
                            .child(badge(
                                format!("order-badge-{}", loaded.role),
                                worker
                                    .as_ref()
                                    .map(|w| w.status.label().to_string())
                                    .unwrap_or_else(|| "not planned".to_string()),
                                worker
                                    .as_ref()
                                    .map(|w| status_color(ui, &w.status))
                                    .unwrap_or(t.text_secondary),
                            )),
                    )
                    .child(
                        text(format!(
                            "model: {} · base: {}",
                            order.model,
                            order.base.as_deref().unwrap_or("—")
                        ))
                        .key(format!("order-model-{}", loaded.role))
                        .font(type_::BODY)
                        .color(t.text_secondary),
                    )
                    .child(
                        text(order.goal.clone())
                            .key(format!("order-goal-{}", loaded.role))
                            .font(type_::BODY)
                            .color(t.text),
                    )
                    .child(
                        text(format!(
                            "{} files · {} steps · {} checks · {}",
                            order.files.len(),
                            order.steps.len(),
                            order.checks.len(),
                            order.files.join(", ")
                        ))
                        .key(format!("order-meta-{}", loaded.role))
                        .font(type_::BODY)
                        .color(t.text_secondary),
                    )
                    .child(
                        row()
                            .gap(space::S2)
                            .center_y()
                            .child(
                                el().key(format!("plan-{}-{}", round.id, loaded.role))
                                    .role("button")
                                    .label(format!("Plan worker {}", loaded.role))
                                    .h(32.0)
                                    .px(space::S3)
                                    .center()
                                    .radius(radius::MD)
                                    .fill(t.card)
                                    .border(1.0, t.card_border)
                                    .on_press(move |s: &mut HarnessUi| {
                                        let _ = &project_id;
                                        s.plan(&round_id, &role);
                                    })
                                    .child(
                                        text("Plan worker")
                                            .font(type_::LABEL)
                                            .color(tok::accent(0, ui.dark)),
                                    ),
                            )
                            .child(
                                text(format!(
                                    "{} · {}",
                                    worker
                                        .as_ref()
                                        .map(|w| w.model.as_str())
                                        .unwrap_or("no worker yet"),
                                    loaded.path
                                ))
                                .key(format!("order-path-{}", loaded.role))
                                .font(type_::BODY)
                                .color(t.text_secondary),
                            ),
                    );
            }
            None => {
                card = card
                    .child(
                        text(format!("{} · invalid order", loaded.role))
                            .key(format!("order-bad-{}", loaded.role))
                            .font(type_::TITLE)
                            .color(t.text),
                    )
                    .child(
                        text(loaded.error.clone().unwrap_or_default())
                            .key(format!("order-error-{}", loaded.role))
                            .font(type_::BODY)
                            .color(t.text_secondary),
                    );
            }
        }
        panel = panel.child(card);
    }
    panel
}

fn providers(ui: &HarnessUi, t: tok::Theme) -> El {
    let mut panel = col().key("providers-panel").w_full().gap(space::S3);
    let Some(bridge) = &ui.state.bridge else {
        return panel.child(
            text("Start the headless runtime (`openvidia-harness serve`) to attach the embedded multi-provider bridge.")
                .key("bridge-empty")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    };
    panel = panel.child(
        text(format!(
            "{} · proxy :{} · api :{} · {} free models",
            bridge.url,
            bridge.proxy_port,
            bridge.api_port,
            bridge.models.len()
        ))
        .key("bridge-summary")
        .font(type_::LABEL)
        .color(t.text),
    );
    for provider in &bridge.providers {
        let free_count = bridge
            .models
            .iter()
            .filter(|model| model.provider == provider.id)
            .count();
        let catalog_count = if provider.id == "nim" {
            free_count
        } else {
            provider.catalog_models
        };
        panel = panel.child(
            row()
                .key(format!("provider-{}", provider.id))
                .w_full()
                .justify_between()
                .center_y()
                .padding(space::S3)
                .radius(radius::MD)
                .fill(t.card)
                .border(1.0, t.card_border)
                .child(
                    col()
                        .gap(2.0)
                        .child(
                            text(format!(
                                "{} · {}/{} · {}",
                                provider.label, provider.live_keys, provider.keys, provider.prefix
                            ))
                            .key(format!("provider-name-{}", provider.id))
                            .font(type_::LABEL)
                            .color(t.text),
                        )
                        .child(
                            text(format!(
                                "catalog {} free models · endpoints {}/{}",
                                catalog_count, provider.healthy_endpoints, provider.total_endpoints
                            ))
                            .key(format!("provider-detail-{}", provider.id))
                            .font(type_::BODY)
                            .color(t.text_secondary)
                            .wrap(),
                        ),
                )
                .child(badge(
                    format!("provider-badge-{}", provider.id),
                    provider
                        .catalog_error
                        .as_ref()
                        .map(|_| "catalog error".to_string())
                        .unwrap_or_else(|| "ready".to_string()),
                    if provider.catalog_error.is_some() {
                        t.text_secondary
                    } else {
                        tok::accent(0, ui.dark)
                    },
                )),
        );
    }
    panel = panel.child(
        text("FREE MODELS")
            .key("free-models-label")
            .font(type_::LABEL)
            .color(t.text_secondary),
    );
    for model in bridge.models.iter().take(24) {
        panel = panel.child(
            row()
                .key(format!("model-{}", model.id))
                .w_full()
                .justify_between()
                .gap(space::S2)
                .padding(space::S2)
                .radius(radius::SM)
                .fill(t.card)
                .border(1.0, t.card_border)
                .child(
                    text(model.id.clone())
                        .key(format!("model-id-{}", model.id))
                        .font(type_::BODY)
                        .color(t.text),
                )
                .child(
                    text(format!(
                        "{}{}",
                        model.provider,
                        model
                            .quality
                            .map(|q| format!(" · q {q:.2}"))
                            .unwrap_or_default()
                    ))
                    .key(format!("model-meta-{}", model.id))
                    .font(type_::LABEL)
                    .color(t.text_secondary),
                ),
        );
    }
    panel
}

/// The runner stops a worker at its time limit with code 124, as `timeout` does.
fn exit_label(code: Option<i32>) -> String {
    match code {
        Some(124) => "stopped at the time limit".to_string(),
        Some(code) => format!("exit {code}"),
        None => "exit —".to_string(),
    }
}

fn workers(ui: &HarnessUi, t: tok::Theme) -> El {
    let mut panel = col().key("workers-panel").w_full().gap(space::S3);
    if ui.state.workers.is_empty() {
        return panel.child(
            text("No workers yet. Plan one from the Board.")
                .key("workers-empty")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    }
    for worker in ui.state.workers.iter().rev() {
        let color = status_color(ui, &worker.status);
        let worker_id = worker.id.clone();
        let tail = worker
            .log_path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| crate::paths::tail_lines(&crate::worker::readable_text(&text), 12))
            .unwrap_or_default();
        let mut card = col()
            .key(format!("worker-{}", worker.id))
            .w_full()
            .gap(space::S1)
            .padding(space::S3)
            .radius(radius::MD)
            .fill(t.card)
            .border(1.0, t.card_border)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        text(format!(
                            "{} · {}/{}",
                            worker.id, worker.project, worker.round
                        ))
                        .key(format!("worker-id-{}", worker.id))
                        .font(type_::LABEL)
                        .color(t.text),
                    )
                    .child(
                        text(worker.status.label())
                            .key(format!("worker-status-{}", worker.id))
                            .font(type_::LABEL)
                            .color(color),
                    ),
            )
            .child(
                text(format!(
                    "role {} · model {} · pid {} · {} · {} files",
                    worker.role,
                    worker.model,
                    worker
                        .pid
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                    exit_label(worker.exit_code),
                    worker.files.len()
                ))
                .key(format!("worker-meta-{}", worker.id))
                .font(type_::BODY)
                .color(t.text_secondary),
            )
            .child(
                text(format!(
                    "goal: {} · {} steps · {} checks",
                    worker.goal, worker.steps, worker.checks
                ))
                .key(format!("worker-goal-{}", worker.id))
                .font(type_::BODY)
                .color(t.text_secondary)
                .wrap(),
            );
        if let Some(report) = &worker.report {
            card = card.child(
                text(report.clone())
                    .key(format!("worker-report-{}", worker.id))
                    .font(type_::BODY)
                    .color(t.text)
                    .wrap(),
            );
        }
        if !tail.is_empty() {
            card = card.child(
                text(format!("log:\n{tail}"))
                    .key(format!("worker-log-{}", worker.id))
                    .font(type_::BODY)
                    .color(t.text_secondary)
                    .wrap(),
            );
        }
        if worker.status.is_active() {
            card = card.child(
                row().gap(space::S2).child(
                    el().key(format!("stop-{}", worker.id))
                        .role("button")
                        .label(format!("Stop {}", worker.id))
                        .h(30.0)
                        .px(space::S3)
                        .center()
                        .radius(radius::MD)
                        .fill(t.card)
                        .border(1.0, t.card_border)
                        .on_press(move |s: &mut HarnessUi| s.stop_worker(&worker_id))
                        .child(
                            text("Stop")
                                .font(type_::LABEL)
                                .color(tok::accent(0, ui.dark)),
                        ),
                ),
            );
        }
        panel = panel.child(card);
    }
    panel
}

fn view(ui: &HarnessUi, _cx: &mut Cx<HarnessUi>) -> El {
    let t = tok::theme(ui.dark);
    let active = ui.state.active_project();
    let orders = active.map(|p| p.order_count()).unwrap_or(0);
    let invalid = active.map(|p| p.error_count()).unwrap_or(0);
    let active_workers = ui.state.active_workers();
    let provider_count = ui
        .state
        .bridge
        .as_ref()
        .map(|b| b.providers.len())
        .unwrap_or(0);
    let content = match ui.tab {
        Tab::Board => board(ui, t),
        Tab::Providers => providers(ui, t),
        Tab::Workers => workers(ui, t),
    };
    let mut root = col()
        .key("window")
        .w_full()
        .h_full()
        .padding(space::S6)
        .gap(space::S3)
        .fill(t.bg)
        .child(header(ui, t))
        .child(
            row()
                .key("summary")
                .w_full()
                .gap(space::S3)
                .child(summary_card(
                    t,
                    "summary-projects",
                    "PROJECTS",
                    format!("{}", ui.state.projects.len()),
                ))
                .child(summary_card(
                    t,
                    "summary-orders",
                    "ORDERS",
                    format!("{orders} · {invalid} invalid"),
                ))
                .child(summary_card(
                    t,
                    "summary-workers",
                    "WORKERS",
                    format!("{active_workers} active · {} total", ui.state.workers.len()),
                ))
                .child(summary_card(
                    t,
                    "summary-providers",
                    "PROVIDERS",
                    format!(
                        "{provider_count} · {} free models",
                        ui.state
                            .bridge
                            .as_ref()
                            .map(|b| b.models.len())
                            .unwrap_or(0)
                    ),
                )),
        )
        .child(
            row()
                .key("body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(space::S3)
                .child(sidebar(ui, t))
                .child(
                    col()
                        .key("main")
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .gap(space::S2)
                        .child(tabs(ui, t))
                        .child(
                            col()
                                .key("content")
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .scroll(ScrollSpec::default())
                                .child(content),
                        ),
                ),
        )
        .child(
            row()
                .key("footer")
                .w_full()
                .justify_between()
                .child(
                    text(if ui.status_message.is_empty() {
                        format!(
                            "root: {} · state: {}",
                            ui.root.display(),
                            ui.state_dir.display()
                        )
                    } else {
                        ui.status_message.clone()
                    })
                    .key("status-line")
                    .font(type_::BODY)
                    .color(t.text_secondary),
                )
                .child(
                    text(
                        ui.error
                            .clone()
                            .unwrap_or_else(|| "runtime ready".to_string()),
                    )
                    .key("error-line")
                    .font(type_::LABEL)
                    .color(if ui.error.is_some() {
                        tok::accent(0, ui.dark)
                    } else {
                        t.text_secondary
                    }),
                ),
        );
    root = root.child(el().key("spacer").h(0.0));
    root
}

pub fn run() {
    rune::run(AppSpec::<HarnessUi> {
        scenes: &[
            ("board", |s: &mut HarnessUi| s.tab = Tab::Board),
            ("providers", |s: &mut HarnessUi| s.tab = Tab::Providers),
            ("workers", |s: &mut HarnessUi| s.tab = Tab::Workers),
        ],
        poll: Some(poll),
        ..AppSpec::new("OpenVidia Harness", (1240.0, 800.0), init, view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select::ModelCandidate;
    use rune::{Env, Runtime};

    fn sample_ui() -> (tempfile::TempDir, tempfile::TempDir, HarnessUi) {
        let project = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let round = project.path().join("docs/squadra/giro-1");
        std::fs::create_dir_all(&round).unwrap();
        std::fs::write(
            round.join("alpha.md"),
            "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n---\nGOAL: add the native harness view\n\n1. Do exactly this.\n\nCHECK:\n- file exists\n",
        )
        .unwrap();
        let ui = HarnessUi::open(project.path(), state.path());
        (project, state, ui)
    }

    #[test]
    fn a_worker_stopped_at_the_time_limit_says_so() {
        assert_eq!(exit_label(Some(124)), "stopped at the time limit");
        assert_eq!(exit_label(Some(1)), "exit 1");
        assert_eq!(exit_label(None), "exit —");
    }

    #[test]
    fn view_renders_board_providers_and_workers() {
        let (_project, state, mut ui) = sample_ui();
        ui.state.bridge = Some(crate::state::BridgeInfo {
            url: "http://127.0.0.1:1919".into(),
            proxy_port: 1919,
            api_port: 1918,
            providers: vec![crate::state::ProviderRow {
                id: "tokenrouter".into(),
                prefix: "on-tkr".into(),
                label: "TokenRouter".into(),
                keys: 4,
                live_keys: 4,
                catalog_models: 4,
                healthy_endpoints: 1,
                total_endpoints: 1,
                catalog_error: None,
            }],
            models: vec![ModelCandidate {
                id: "on-tkr/free/model".into(),
                provider: "tokenrouter".into(),
                free: true,
                healthy: true,
                ..ModelCandidate::default()
            }],
        });
        crate::state::save_state(state.path(), &ui.state).unwrap();
        let mut rt = Runtime::new(ui, view, (1240.0, 800.0), Env::default());
        rt.frame(0.0);
        assert!(rt.find("title").is_some());
        assert!(rt.find("order-role-alpha").is_some());
        assert!(rt.find("plan-giro-1-alpha").is_some());
        // Provider tab renders the embedded bridge pool and free models.
        let (x, y) = rt.find("tab-providers").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("provider-tokenrouter").is_some());
        assert!(rt.find("model-on-tkr/free/model").is_some());
        // Workers tab before planning is empty; planning from Board adds one.
        let (x, y) = rt.find("tab-board").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        let (x, y) = rt.find("plan-giro-1-alpha").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        let ui = &rt.state;
        assert_eq!(ui.state.workers.len(), 1);
        assert_eq!(ui.state.workers[0].role, "alpha");
        assert_eq!(ui.tab, Tab::Workers);
        assert!(rt.find("worker-giro-1-alpha").is_some());
    }
}
