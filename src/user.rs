use arrayvec::ArrayString;
use genai::chat::ContentPart;
use regex::Regex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::i18n::Lang;

/// A work mode parsed from `assets/workmode.md` at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkMode {
    pub name: ArrayString<16>,
}

impl WorkMode {
    /// All work modes extracted from the embedded `workmode.md`.
    pub fn all() -> &'static [WorkMode] {
        static MODES: LazyLock<Vec<WorkMode>> = LazyLock::new(|| {
            let content = crate::setup::ASSETS
                .get_file("workmode.md")
                .and_then(|f| f.contents_utf8())
                .unwrap_or("");
            // Match: ## {Name} Mode (`work-mode: {tag}`)
            let re = Regex::new(r"## (\w+) Mode \(`work-mode: \w+`\)").unwrap();
            re.captures_iter(content)
                .filter_map(|cap| {
                    ArrayString::from(&cap[1])
                        .ok()
                        .map(|name| WorkMode { name })
                })
                .collect()
        });
        &MODES
    }

    /// Localized display name; falls back to the English name when untranslated.
    pub fn label(&self, lang: Lang) -> &str {
        lang.tr(self.name.as_str())
    }

    /// Whether this is the built-in `review` work mode.
    pub fn is_review(&self) -> bool {
        self.name.eq_ignore_ascii_case("review")
    }

    /// The default mode (the one named `"Code"`, or the first mode).
    pub fn default_mode() -> WorkMode {
        WorkMode::all()
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case("code"))
            .or_else(|| WorkMode::all().first())
            .copied()
            .unwrap_or(WorkMode {
                name: ArrayString::from("Code").unwrap(),
            })
    }
}

impl From<&str> for WorkMode {
    /// Look up a work mode by name (case-insensitive).
    fn from(name: &str) -> Self {
        WorkMode::all()
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
            .copied()
            .unwrap_or_else(WorkMode::default_mode)
    }
}

/// How a user-selected attachment reaches the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    /// Textual content is inserted; non-text files are referenced by path.
    Text,
    /// File bytes are sent as an image content part.
    Image,
}

impl AttachmentKind {
    /// Marker label stored in history.
    pub const fn marker(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
        }
    }

    /// Parse the marker label written by [`marker`](Self::marker).
    pub fn from_marker(label: &str) -> Option<Self> {
        match label {
            "text" => Some(Self::Text),
            "image" => Some(Self::Image),
            _ => None,
        }
    }

    /// Infer the kind from the file's image extension; everything else is text.
    pub fn from_path(path: &Path) -> Self {
        if crate::tools::media_type_for_extension(path).is_some() {
            Self::Image
        } else {
            Self::Text
        }
    }

    /// Compact icon used by the attachment row and message block.
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Text => "📄",
            Self::Image => "🖼️",
        }
    }

    /// Open the native file picker filtered to this attachment kind.
    pub async fn pick_files(self, title: String) -> Option<Vec<PathBuf>> {
        let dialog = rfd::AsyncFileDialog::new().set_title(title);
        let dialog = match self {
            Self::Text => dialog
                .add_filter("Text files", TEXT_EXTENSIONS)
                .add_filter("All files", &["*"]),
            Self::Image => dialog.add_filter("Image files", &crate::tools::IMAGE_EXTENSIONS),
        };
        let files = dialog.pick_files().await?;
        Some(
            files
                .into_iter()
                .map(|file| file.path().to_path_buf())
                .collect(),
        )
    }
}

/// File types offered by the attachment picker's text filter.
const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "rs", "toml", "json", "yaml", "yml", "xml", "html", "css", "js",
    "jsx", "ts", "tsx", "py", "go", "java", "c", "h", "cpp", "hpp", "cs", "rb", "php", "sh",
    "bash", "zsh", "ps1", "bat", "cmd", "sql", "csv", "log", "ini", "cfg", "conf", "lock", "env",
];

/// A file attached by the user to the next prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAttachment {
    pub kind: AttachmentKind,
    /// Absolute path as returned by the file picker; history stores only this.
    pub path: String,
}

impl UserAttachment {
    pub fn new(kind: AttachmentKind, path: impl Into<String>) -> Self {
        Self {
            kind,
            path: path.into(),
        }
    }

    /// Validate one candidate file: text files must exist and be regular files;
    /// images must decode (`probe` includes the file name in every error).
    pub fn validated(kind: AttachmentKind, path: &Path) -> Result<Self, String> {
        let stored = path.to_string_lossy().into_owned();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&stored);
        if kind == AttachmentKind::Text {
            match std::fs::metadata(path) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => return Err(format!("{name}: not a file")),
                Err(error) => return Err(format!("{name}: {error}")),
            }
        } else {
            crate::tools::probe(path, name)?;
        }
        Ok(Self::new(kind, stored))
    }

    /// File name for display, falling back to the full path.
    pub fn display_name(&self) -> &str {
        Path::new(&self.path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.path)
    }
}

/// Placeholder body for a prompt that carries only attachments.
pub const ATTACHMENT_ONLY_PROMPT: &str = "Attached files:";

/// Files one prompt may carry; matches the request image allowance.
pub const MAX_ATTACHMENTS_PER_PROMPT: usize = 20;

/// Validate attachment candidates synchronously, dropping duplicate paths.
/// Callers should run this off the UI thread since images are fully decoded.
pub fn validate_attachments(
    candidates: Vec<(AttachmentKind, PathBuf)>,
) -> (Vec<UserAttachment>, Vec<String>) {
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    let mut seen = HashSet::new();
    for (kind, path) in candidates {
        if !seen.insert(path.to_string_lossy().into_owned()) {
            continue;
        }
        match UserAttachment::validated(kind, &path) {
            Ok(item) => accepted.push(item),
            Err(reason) => rejected.push(reason),
        }
    }
    (accepted, rejected)
}

/// Merge accepted attachments, skipping duplicates and noting ones over the limit.
pub fn add_attachments(
    existing: &mut Vec<UserAttachment>,
    accepted: Vec<UserAttachment>,
    lang: Lang,
) -> Vec<String> {
    let mut rejected = Vec::new();
    for item in accepted {
        if existing.iter().any(|a| a.path == item.path) {
            continue;
        }
        if existing.len() >= MAX_ATTACHMENTS_PER_PROMPT {
            let note = lang
                .tr("Attachment limit reached ({} per prompt).")
                .replacen("{}", &MAX_ATTACHMENTS_PER_PROMPT.to_string(), 1);
            rejected.push(format!("{}: {note}", item.display_name()));
            continue;
        }
        existing.push(item);
    }
    rejected
}

#[derive(Debug, Clone)]
pub struct UserPrompt {
    pub mode: Option<WorkMode>,
    pub workspace_tree: Option<String>,
    pub content: String,
    /// Files whose contents ride along with this prompt.
    pub attachments: Vec<UserAttachment>,
}

impl UserPrompt {
    pub fn new(mode: Option<WorkMode>, content: String, workspace_tree: Option<String>) -> Self {
        Self {
            mode,
            content,
            workspace_tree,
            attachments: Vec::new(),
        }
    }

    /// Attach files to this prompt.
    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<UserAttachment>) -> Self {
        self.attachments = attachments;
        self
    }

    /// Text the user typed, without the attachment-only placeholder.
    pub fn draft_text(&self) -> &str {
        if self.content == ATTACHMENT_ONLY_PROMPT {
            ""
        } else {
            &self.content
        }
    }

    /// Attachment file names, comma-separated.
    pub fn attachment_names(&self) -> String {
        self.attachments
            .iter()
            .map(UserAttachment::display_name)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Build multi-part content parts for sending to the LLM. Attachments are
    /// materialized from their history markers by the request builder.
    pub fn to_content_parts(&self) -> Vec<ContentPart> {
        let mut parts: Vec<ContentPart> = Vec::with_capacity(3);

        if let Some(mode) = self.mode {
            parts.push(ContentPart::Text(format!(
                "work-mode: {}",
                mode.name.to_ascii_lowercase()
            )));
        }

        if let Some(tree) = &self.workspace_tree
            && !tree.is_empty()
        {
            parts.push(ContentPart::Text(format!(
                "Working directory layout (sorted by mtime, recent first; depth ≤ 3):\n{}",
                tree
            )));
        }

        parts.push(ContentPart::Text(self.content.clone()));
        parts
    }
}
