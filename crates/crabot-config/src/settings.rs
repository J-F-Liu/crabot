use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

use crabot_tools::{ToolLimits, ToolRegistry};

use crate::i18n::Lang;
use crate::model::TaskModels;

/// Chat text-size zoom bounds, shared by the settings slider and Ctrl+/-.
pub const FONT_SCALE_MIN: f32 = 0.5;
pub const FONT_SCALE_MAX: f32 = 2.0;
/// Chat text-size zoom step (5%), used by Ctrl+/- and the settings slider.
pub const FONT_SCALE_STEP: f32 = 0.05;

/// Snap a font scale to the 5% step grid within the supported range.
pub fn snap_font_scale(scale: f32) -> f32 {
    ((scale / FONT_SCALE_STEP).round() * FONT_SCALE_STEP).clamp(FONT_SCALE_MIN, FONT_SCALE_MAX)
}

/// Persisted color-appearance preference.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    /// Follow the OS light/dark preference.
    #[default]
    System,
    /// Always use the light theme.
    Light,
    /// Always use the dark theme.
    Dark,
}

impl Appearance {
    /// All appearances, in display order.
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    /// English name of this appearance, also its translation key.
    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "Follow system",
            Appearance::Light => "Light mode",
            Appearance::Dark => "Dark mode",
        }
    }

    /// Resolve to light/dark; only [`Appearance::System`] asks the OS.
    pub fn is_dark(self) -> bool {
        match self {
            Appearance::System => system_is_dark(),
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// Color style applied while dark mode is active.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum ColorStyle {
    /// Cool graphite neutrals with a brightened brand teal.
    #[default]
    Graphite,
    /// Blue-slate surfaces with a sky-cyan accent.
    Ocean,
    /// Warm charcoal surfaces with an amber accent.
    Ember,
}

impl ColorStyle {
    /// All styles, in display order.
    pub const ALL: [ColorStyle; 3] = [ColorStyle::Graphite, ColorStyle::Ocean, ColorStyle::Ember];

    /// English name of this style, also its translation key.
    pub fn label(self) -> &'static str {
        match self {
            ColorStyle::Graphite => "Graphite Teal",
            ColorStyle::Ocean => "Deep Ocean",
            ColorStyle::Ember => "Warm Ember",
        }
    }
}

/// Whether the OS prefers dark; platforms that cannot be queried report light.
fn system_is_dark() -> bool {
    #[cfg(windows)]
    fn detect() -> bool {
        // HKCU\...\Themes\Personalize: `AppsUseLightTheme` = 0 means dark.
        windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_u32("AppsUseLightTheme"))
            .is_ok_and(|light| light == 0)
    }
    #[cfg(target_os = "macos")]
    fn detect() -> bool {
        // `defaults` reports AppleInterfaceStyle only while dark mode is on.
        command_stdout("defaults", &["read", "-g", "AppleInterfaceStyle"])
            .is_some_and(|mode| mode.eq_ignore_ascii_case("dark"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    fn detect() -> bool {
        // GNOME portals report the preference; older setups only name a theme.
        const INTERFACE: &str = "org.gnome.desktop.interface";
        command_stdout("gsettings", &["get", INTERFACE, "color-scheme"])
            .or_else(|| command_stdout("gsettings", &["get", INTERFACE, "gtk-theme"]))
            .is_some_and(|value| value.to_ascii_lowercase().contains("dark"))
    }
    detect()
}

/// Trimmed stdout of `program args...`; `None` when it fails or prints nothing.
#[cfg(not(windows))]
fn command_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Default tool-grid columns for one MCP server.
const DEFAULT_MCP_COLUMNS: usize = 3;

/// Persisted setting for one MCP server: enabled flag plus tool-grid UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServerSetting {
    /// Whether the server is enabled in the session.
    pub enabled: bool,
    /// Tool-grid width in columns; clamped to 1..=3 when applied.
    pub columns: usize,
    /// Whether the server's tool grid is collapsed.
    pub collapsed: bool,
}

impl Default for McpServerSetting {
    fn default() -> Self {
        Self {
            enabled: false,
            columns: DEFAULT_MCP_COLUMNS,
            collapsed: false,
        }
    }
}

/// All persistable app-level state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub left_pane_width: f32,
    pub right_pane_width: f32,
    pub window_size: (f32, f32),
    pub window_pos: (f32, f32),
    /// Model label used to seed the first session tab at startup.
    pub selected_model: String,
    pub selected_preamble: String,
    /// Skill files selected for the system prompt, in selection order.
    pub selected_skills: Vec<String>,
    /// Enabled status for each system-prompt component.
    pub preamble_enabled: bool,
    /// Whether the selected skills are included in the system prompt.
    pub skills_enabled: bool,
    pub workspace_enabled: bool,
    pub agents_md_enabled: bool,
    pub date_enabled: bool,
    /// Current workspace path.
    pub workspace: PathBuf,
    /// Recent workspaces as `(path, agents_md_enabled)` tuples, most recent first.
    pub recent_workspaces: Vec<(PathBuf, bool)>,
    /// Font scale factor for center pane dialog blocks (0.5 .. 2.0).
    pub font_scale: f32,
    /// MCP servers: server name → enabled flag and tool-grid prefs.
    pub mcp_servers: IndexMap<String, McpServerSetting>,
    /// Enabled agent tools: tool name → enabled.
    pub agent_tools: IndexMap<String, bool>,
    /// Leftover text in the user prompt input box, restored on startup.
    pub user_prompt: String,
    /// Prompt recipes: work-mode name (lowercase) → list of prompt templates.
    pub prompt_recipes: IndexMap<String, Vec<String>>,
    /// Context-window fill ratio threshold (%) that triggers a renew reminder.
    pub fill_ratio_threshold: f32,
    /// Max agent-loop iterations (tool-calling rounds) before giving up.
    pub max_iterations: usize,
    /// Max concurrently running `task` sub-agents; excess spawns queue up.
    pub task_max_concurrency: usize,
    /// Seconds of LLM stream silence before giving up (0 = off).
    pub stream_stall_timeout: u64,
    /// Configurable limits for the built-in tools (timeouts, output caps, …).
    pub tool_limits: ToolLimits,
    /// Sub-agent model per difficulty tier used by the `task` tool.
    pub task_models: TaskModels,
    /// Whether to automatically check for new versions on startup.
    pub auto_check_updates: bool,
    /// Route LLM API traffic through the Windows system proxy.
    pub use_system_proxy_for_llm: bool,
    /// Route tool HTTP (fetch, sandbox curl/wget, spawned processes) through it.
    pub use_system_proxy_for_tools: bool,
    /// Latest version found in the last check, if newer than current.
    pub last_update_version: Option<String>,
    /// Color appearance: follow system, light, or dark.
    pub appearance: Appearance,
    /// Color style applied while dark mode is active.
    pub color_style: ColorStyle,
    /// UI language.
    pub language: Lang,
    /// Renderer backend: `auto`, `wgpu`, `software`, or a custom iced name.
    /// Legacy `tiny_skia`/`vello-cpu` values are treated as `software`.
    pub iced_backend: String,
    /// Whether the built-in ACP HTTP server is enabled.
    pub acp_server_enabled: bool,
    /// Loopback port for the ACP HTTP server.
    pub acp_server_port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            left_pane_width: 300.0,
            right_pane_width: 280.0,
            window_size: (1200.0, 800.0),
            window_pos: (0.0, 0.0),
            selected_model: String::new(),
            selected_preamble: String::new(),
            selected_skills: Vec::new(),
            preamble_enabled: true,
            skills_enabled: true,
            workspace_enabled: true,
            agents_md_enabled: true,
            date_enabled: true,
            workspace: PathBuf::new(),
            recent_workspaces: Vec::new(),
            font_scale: 1.0,
            mcp_servers: IndexMap::new(),
            agent_tools: IndexMap::new(),
            user_prompt: String::new(),
            prompt_recipes: IndexMap::new(),
            fill_ratio_threshold: 50.0,
            max_iterations: 200,
            task_max_concurrency: 5,
            // Anthropic heartbeats every ~15-30s; 120s of silence means a dead stream.
            stream_stall_timeout: 120,
            tool_limits: ToolLimits::default(),
            task_models: TaskModels::default(),
            auto_check_updates: true,
            use_system_proxy_for_llm: false,
            use_system_proxy_for_tools: true,
            last_update_version: None,
            appearance: Appearance::default(),
            color_style: ColorStyle::default(),
            language: Lang::default(),
            iced_backend: String::from("auto"),
            acp_server_enabled: false,
            acp_server_port: 8787,
        }
    }
}

/// Adopt each disk field that `ours` did not change since `baseline`. The list
/// holds every setting not owned by live UI state (`App::synced_settings`); add
/// new persistent fields here or they will never merge across instances.
macro_rules! merge_untouched {
    ($ours:expr, $baseline:expr, $disk:expr, $merged:expr; $($field:ident),* $(,)?) => {
        $(
            if $ours.$field == $baseline.$field {
                $merged.$field = $disk.$field.clone();
            }
        )*
    };
}

impl Settings {
    /// Path to `~/.crabot/settings.ron`.
    pub fn path() -> PathBuf {
        crabot_tools::setup::config_dir().join("settings.ron")
    }

    /// Load settings from disk, returning defaults when the file is missing or
    /// unparsable; a malformed file is moved aside and its `.bak` is used when
    /// available.
    pub fn load() -> Self {
        crabot_tools::atomic::load_ron(&Self::path()).unwrap_or_default()
    }

    /// Refresh `mcp_servers` / `agent_tools` from the live registry. Unknown
    /// names stay while enabled (MCP tools appear only after discovery); stale
    /// disabled ones are pruned so the file stops growing.
    pub fn sync_tools(
        &mut self,
        registry: &ToolRegistry,
        enabled_tools: &HashSet<String>,
        enabled_mcp_servers: &HashSet<String>,
    ) {
        self.mcp_servers.retain(|name, setting| {
            setting.enabled || registry.mcp_servers.iter().any(|s| &s.name == name)
        });
        self.agent_tools
            .retain(|name, enabled| *enabled || registry.all_names().any(|n| n == name));
        for server in &registry.mcp_servers {
            self.mcp_servers
                .entry(server.name.clone())
                .or_default()
                .enabled = enabled_mcp_servers.contains(&server.name);
        }
        for name in registry.all_names() {
            let enabled = enabled_tools.contains(name);
            self.agent_tools.insert(name.clone(), enabled);
        }
    }

    /// Look up whether a tool is enabled in saved agent-tool preferences.
    pub fn is_tool_enabled(&self, name: &str) -> bool {
        self.agent_tools.get(name).copied().unwrap_or(false)
    }

    /// Set `agents_md_enabled` for a workspace path in recents.
    pub fn set_recent_workspace_enabled(&mut self, path: &PathBuf, enabled: bool) {
        if let Some(entry) = self.recent_workspaces.iter_mut().find(|(p, _)| p == path) {
            entry.1 = enabled;
        } else {
            self.recent_workspaces.push((path.clone(), enabled));
        }
    }

    /// Save, merging concurrent edits from another instance: locally changed
    /// fields win, untouched fields take the on-disk value. On error the file is
    /// untouched, so the caller can retry with the same baseline.
    pub fn save_merged(&self, baseline: &Settings) -> std::io::Result<Settings> {
        let path = Self::path();
        crabot_tools::atomic::with_lock(&path, || {
            // `load_ron` moves an unparsable file aside instead of overwriting it.
            let disk = crabot_tools::atomic::load_ron::<Settings>(&path);
            let merged = match &disk {
                Some(disk) if disk != baseline => merge_settings(baseline, self, disk),
                _ => self.clone(),
            };
            // Skip the write (and its mtime bump) when the file already holds this.
            if disk.as_ref() != Some(&merged) {
                crabot_tools::atomic::save_ron(&path, &merged, ron::ser::PrettyConfig::default())?;
            }
            Ok(merged)
        })
    }
}

/// Three-way merge: `ours` wins for locally changed fields, `disk` fills in the
/// rest.
fn merge_settings(baseline: &Settings, ours: &Settings, disk: &Settings) -> Settings {
    let mut merged = ours.clone();
    merge_untouched!(ours, baseline, disk, merged;
        left_pane_width,
        right_pane_width,
        recent_workspaces,
        font_scale,
        prompt_recipes,
        fill_ratio_threshold,
        max_iterations,
        task_max_concurrency,
        stream_stall_timeout,
        tool_limits,
        task_models,
        auto_check_updates,
        use_system_proxy_for_llm,
        use_system_proxy_for_tools,
        last_update_version,
        appearance,
        color_style,
        language,
        iced_backend,
        // Read only when the ACP listener next starts; never auto-restarted.
        acp_server_port,
    );
    merged
}
