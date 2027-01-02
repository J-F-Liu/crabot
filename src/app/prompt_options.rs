//! Per-session left-pane prompt options.
//!
//! Sessions record last-sent [`SessionOptions`], restored into the live pane on tab switch.
//! Prompt drafts, attachments, and MCP connections stay shared.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crabot::HashSetExt;
use crabot::model::{ModelChoice, ModelList};
use crabot::prompt::PromptSettings;
use crabot::session::{Session, SessionOptions};
use crabot::user::WorkMode;

use crate::app::task::AppTask;
use crate::app::{App, PromptWorkspaceState, ToolState};

/// Left-pane options for one session request.
#[derive(Debug, Clone)]
pub(crate) struct PromptOptions {
    /// Model label picked in the model-config tab bar plus per-session request overrides.
    pub(crate) model: ModelChoice,
    /// Preamble file picked next to the Preamble checkbox.
    pub(crate) selected_preamble: String,
    /// Whether the preamble section joins the system prompt.
    pub(crate) preamble_enabled: bool,
    /// Whether the selected skills join the system prompt.
    pub(crate) skills_enabled: bool,
    /// Skill files picked for this session, in selection order.
    pub(crate) selected_skills: Vec<String>,
    /// Whether the workspace line joins the system prompt.
    pub(crate) workspace_enabled: bool,
    /// Workspace picked for this session.
    pub(crate) workspace: PathBuf,
    /// AGENTS.md content of `workspace` when the options were built.
    pub(crate) agents_md: String,
    /// Whether the workspace's AGENTS.md joins the system prompt.
    pub(crate) agents_md_enabled: bool,
    /// Whether the current date joins the system prompt.
    pub(crate) date_enabled: bool,
    /// Whether the next prompt carries the workspace tree.
    pub(crate) files_enabled: bool,
    /// Selected work mode and whether it is active.
    pub(crate) workmode: WorkMode,
    pub(crate) workmode_enabled: bool,
    /// Enabled built-in, custom, and MCP tools.
    pub(crate) enabled_tools: HashSet<String>,
    /// Enabled MCP servers (connections themselves are shared).
    pub(crate) enabled_mcp_servers: HashSet<String>,
}

impl PromptOptions {
    /// Prompt-section settings consumed by `crabot::prompt` assembly.
    pub(crate) fn prompt_settings(&self) -> PromptSettings<'_> {
        PromptSettings {
            selected_preamble: &self.selected_preamble,
            preamble_enabled: self.preamble_enabled,
            skills_enabled: self.skills_enabled,
            selected_skills: &self.selected_skills,
            workspace_enabled: self.workspace_enabled,
            workspace: &self.workspace,
            agents_md: &self.agents_md,
            agents_md_enabled: self.agents_md_enabled,
            date_enabled: self.date_enabled,
            workmode_enabled: self.workmode_enabled,
            enabled_mcp_servers: &self.enabled_mcp_servers,
        }
    }

    /// This session's workspace when it still exists, else `fallback`.
    pub(crate) fn workspace_or(&self, fallback: &Path) -> PathBuf {
        if self.workspace.is_dir() {
            self.workspace.clone()
        } else {
            fallback.to_path_buf()
        }
    }

    /// Snapshot the live left-pane state.
    pub(crate) fn from_live(prompt: &PromptWorkspaceState, tools: &ToolState) -> Self {
        Self {
            model: prompt.model.clone(),
            selected_preamble: prompt.selected_preamble.clone(),
            preamble_enabled: prompt.preamble_enabled,
            skills_enabled: prompt.skills_enabled,
            selected_skills: prompt.selected_skills.clone(),
            workspace_enabled: prompt.workspace.0,
            workspace: prompt.workspace.1.clone(),
            agents_md: prompt.agents_md.1.clone(),
            agents_md_enabled: prompt.agents_md.0,
            date_enabled: prompt.date.0,
            files_enabled: prompt.files.enabled,
            workmode: prompt.workmode,
            workmode_enabled: prompt.workmode_enabled,
            enabled_tools: tools.enabled_tools.clone(),
            enabled_mcp_servers: tools.enabled_mcp_servers.clone(),
        }
    }

    /// Build options from recorded session state and cached `agents_md`.
    pub(crate) fn from_session(
        session: &Session,
        models: &ModelList,
        tools: &ToolState,
        agents_md: &str,
    ) -> Self {
        let recorded = session.options.clone().unwrap_or_default();
        let selected_model = recorded.model_label(models, session.model.as_ref());
        let model = recorded.model_choice(models, &selected_model);
        let enabled_tools: HashSet<String> = if session.options.is_some() {
            recorded.enabled_tools.into_iter().collect()
        } else {
            // Legacy sessions without recorded options fall back to their tools record.
            session.tool_names().cloned().unwrap_or_default()
        };
        let workspace = session.workspace.clone();
        let mut options = Self {
            model,
            selected_preamble: recorded.selected_preamble,
            preamble_enabled: recorded.preamble_enabled,
            skills_enabled: recorded.skills_enabled,
            selected_skills: recorded.selected_skills,
            workspace_enabled: recorded.workspace_enabled,
            agents_md: if recorded.agents_md_enabled {
                agents_md.to_string()
            } else {
                String::new()
            },
            agents_md_enabled: recorded.agents_md_enabled,
            date_enabled: recorded.date_enabled,
            files_enabled: recorded.files_enabled,
            workmode: WorkMode::from(recorded.workmode.as_str()),
            workmode_enabled: recorded.workmode_enabled,
            workspace,
            enabled_tools,
            enabled_mcp_servers: HashSet::new(),
        };
        options.sync_mcp_servers(tools);
        options
    }

    /// Serializable session record of these options.
    pub(crate) fn to_session_options(&self) -> SessionOptions {
        SessionOptions {
            model: self.model.label.clone(),
            thinking_level: self.model.thinking_level.clone(),
            strict_mode: self.model.strict_mode,
            selected_preamble: self.selected_preamble.clone(),
            preamble_enabled: self.preamble_enabled,
            skills_enabled: self.skills_enabled,
            selected_skills: self.selected_skills.clone(),
            workspace_enabled: self.workspace_enabled,
            agents_md_enabled: self.agents_md_enabled,
            date_enabled: self.date_enabled,
            files_enabled: self.files_enabled,
            workmode: self.workmode.name.to_string(),
            workmode_enabled: self.workmode_enabled,
            enabled_tools: self.enabled_tools.iter().cloned().collect(),
        }
    }

    /// Drop tools that task sub-agents must not call.
    pub(crate) fn drop_task_filtered_tools(&mut self) {
        self.enabled_tools.remove("renew");
    }

    /// Copy model choice and work mode from a recorded snapshot.
    pub(crate) fn apply_control_options(&mut self, recorded: &SessionOptions, models: &ModelList) {
        let label = recorded.model_label(models, None);
        self.model = recorded.model_choice(models, &label);
        self.workmode = WorkMode::from(recorded.workmode.as_str());
        self.workmode_enabled = recorded.workmode_enabled;
    }

    /// A listed server is on iff one of its tools is checked.
    pub(crate) fn sync_mcp_servers(&mut self, tools: &ToolState) {
        let registry = &tools.tool_registry;
        for (server, _) in &registry.mcp {
            let on = registry.mcp_server_has_enabled_tools(server, &self.enabled_tools);
            self.enabled_mcp_servers.set(server.clone(), on);
        }
    }
}

impl App {
    /// Snapshot of the live left-pane options.
    pub(crate) fn capture_options(&self) -> PromptOptions {
        PromptOptions::from_live(&self.prompt, &self.tools)
    }

    /// Seed legacy session options (absent from Meta) from live defaults and session state.
    pub(crate) fn seed_session_options(&self, session: &mut Session) {
        if session.options.is_some() {
            return;
        }
        let mut options = self.capture_options();
        if let Some(label) = session
            .model
            .as_ref()
            .and_then(|model| self.models.find_label(model))
        {
            options.model.label = label;
        }
        if let Some(names) = session.tool_names() {
            options.enabled_tools.clone_from(names);
        }
        session.options = Some(options.to_session_options());
    }

    /// Cached AGENTS.md content for `workspace` (live pane or last workspace scan).
    pub(crate) fn agents_md_content(&self, workspace: &Path) -> &str {
        if workspace == self.prompt.workspace.1 {
            &self.prompt.agents_md.1
        } else {
            self.prompt
                .agents_md_cache
                .get(workspace)
                .map_or("", String::as_str)
        }
    }

    /// Options recorded for the tab at `pos` (its session's last-sent state).
    pub(crate) fn committed_options(&self, pos: usize) -> PromptOptions {
        let tab = &self.conversation.session_tabs[pos];
        let agents_md = self.agents_md_content(&tab.session.workspace);
        let mut options =
            PromptOptions::from_session(&tab.session, &self.models, &self.tools, agents_md);
        // Drop skill files that vanished since the session was recorded.
        crabot::system::retain_available_skills(
            &self.prompt.skills_options,
            &mut options.selected_skills,
        );
        if tab.task_path.is_some() {
            options.drop_task_filtered_tools();
        }
        options
    }

    /// Options of the tab at `pos`: live state when it is viewing, else its session record.
    pub(crate) fn tab_options(&self, pos: usize) -> PromptOptions {
        if pos == self.conversation.viewing {
            self.capture_options()
        } else {
            self.committed_options(pos)
        }
    }

    /// Options for a new tab: the live pane with the workspace tree toggle on.
    pub(crate) fn new_tab_options(&self) -> PromptOptions {
        PromptOptions {
            files_enabled: true,
            ..self.capture_options()
        }
    }

    /// Persist `options` on the tab at `pos` and mirror client controls to the live pane.
    pub(crate) fn write_tab_options(&mut self, pos: usize, options: &PromptOptions) {
        let tab = &mut self.conversation.session_tabs[pos];
        tab.session.options = Some(options.to_session_options());
        // Keep `tab_model_config` (ACP prompts, pending dispatches, resends) in sync.
        tab.session.model = options.model.resolve(&self.models);
        if tab.session.save_path().is_some_and(|path| path.is_file()) {
            let _ = tab.session.save();
        }
        if pos == self.conversation.viewing {
            self.prompt.restore_controls(options);
        }
    }

    /// Make `pos` the viewing tab and restore its session's options.
    pub(crate) fn set_viewing(&mut self, pos: usize) -> AppTask {
        self.conversation.viewing = pos;
        self.apply_prompt_options()
    }

    /// Load the viewing tab's recorded options into the live left-pane state.
    fn apply_prompt_options(&mut self) -> AppTask {
        let options = self.committed_options(self.conversation.viewing);
        let workspace = options.workspace.clone();
        // Switch first, then apply the toggles so the scans cannot win.
        let switch = workspace.is_dir() && workspace != self.prompt.workspace.1;
        let workspace_task = if switch {
            crate::app::prompt::restore_workspace(self, workspace)
        } else if workspace == self.prompt.workspace.1 {
            // Refresh AGENTS.md without changing its toggle.
            crate::app::prompt::scan_workspace_content(workspace, None)
        } else {
            AppTask::none()
        };

        self.prompt.restore(&options);
        self.tools.enabled_tools = options.enabled_tools;
        self.tools.enabled_mcp_servers = options.enabled_mcp_servers;

        // A workspace switch clears the tree; refill it when the pane is open.
        let tree_task = if self.prompt.files.expanded && self.prompt.files.tree.is_empty() {
            crate::app::prompt::request_files_tree(self)
        } else {
            AppTask::none()
        };
        workspace_task
            .chain(tree_task)
            .chain(connect_missing_mcp_servers(self))
    }
}

impl PromptWorkspaceState {
    /// Update only the client-controllable fields (model, work mode).
    pub(crate) fn restore_controls(&mut self, options: &PromptOptions) {
        self.model.clone_from(&options.model);
        self.workmode = options.workmode;
        self.workmode_enabled = options.workmode_enabled;
    }

    /// Load the per-session components and toggles from `options`.
    fn restore(&mut self, options: &PromptOptions) {
        self.restore_controls(options);
        self.selected_preamble
            .clone_from(&options.selected_preamble);
        self.preamble_enabled = options.preamble_enabled;
        self.skills_enabled = options.skills_enabled;
        self.selected_skills.clone_from(&options.selected_skills);
        self.workspace.0 = options.workspace_enabled;
        // A workspace switch rescans AGENTS.md content off-thread.
        self.agents_md = (options.agents_md_enabled, options.agents_md.clone());
        self.date.0 = options.date_enabled;
        self.files.enabled = options.files_enabled;
        // Multi is a view mode, not session state; the checked set stays global.
        self.multi_model.active = false;
        // Dropdowns never stay open across tabs.
        self.skills_menu_expanded = false;
        self.recipe_dropdown_expanded = false;
        self.workspace_menu_expanded = false;
    }
}

/// Start discovery for enabled MCP servers that lack a live connection.
fn connect_missing_mcp_servers(app: &mut App) -> AppTask {
    let servers: Vec<String> = app.tools.enabled_mcp_servers.iter().cloned().collect();
    AppTask::batch(
        servers
            .into_iter()
            .map(|server| app.tools.ensure_connection(&server, false)),
    )
}
