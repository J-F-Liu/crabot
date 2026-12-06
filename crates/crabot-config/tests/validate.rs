use std::fs;
use std::path::Path;

use crabot_config::config::{CONFIG_FILES, validate_config_dir};
use crabot_config::model::{ModelConfig, ModelList};
use crabot_config::settings::Settings;
use crabot_tools::custom::{CustomTool, ToolKind, ToolList};
use crabot_tools::mcp::{McpList, McpServer, McpTransport};
use indexmap::IndexMap;

/// Serialize `value` into `dir/name` as RON.
fn write_ron<T: serde::Serialize>(dir: &Path, name: &str, value: &T) {
    let text = ron::ser::to_string_pretty(value, ron::ser::PrettyConfig::default()).unwrap();
    fs::write(dir.join(name), text).unwrap();
}

/// Write the four minimal, valid configuration files.
fn write_minimal(dir: &Path) {
    write_ron(dir, "settings.ron", &Settings::default());
    write_ron(dir, "models.ron", &ModelList::default());
    write_ron(dir, "tools.ron", &ToolList::default());
    write_ron(dir, "mcp.ron", &McpList::default());
}

#[test]
fn missing_files_are_reported_but_not_errors() {
    let dir = tempfile::tempdir().unwrap();
    let report = validate_config_dir(dir.path());
    assert!(report.is_valid());
    assert!(report.errors.is_empty());
    assert_eq!(report.missing.len(), CONFIG_FILES.len());
}

#[test]
fn minimal_valid_config_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    write_minimal(dir.path());
    let report = validate_config_dir(dir.path());
    assert!(report.is_valid(), "unexpected errors: {:?}", report.errors);
    assert!(report.missing.is_empty());
    assert!(
        report.warnings.is_empty(),
        "unexpected warnings: {:?}",
        report.warnings
    );
}

#[test]
fn invalid_ron_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("settings.ron"), "this is not ron").unwrap();
    let report = validate_config_dir(dir.path());
    assert!(!report.is_valid());
    assert!(
        report.errors.iter().any(|e| e.contains("invalid RON")),
        "errors: {:?}",
        report.errors
    );
}

#[test]
fn unknown_field_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("settings.ron"), "(typo_field: 1)").unwrap();
    let report = validate_config_dir(dir.path());
    assert!(!report.is_valid());
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.contains("unknown field 'typo_field'")),
        "errors: {:?}",
        report.errors
    );
}

#[test]
fn duplicate_custom_tool_names_are_errors() {
    let dir = tempfile::tempdir().unwrap();
    let tool = CustomTool {
        name: "duplicate".to_string(),
        description: "a tool".to_string(),
        parameters: Vec::new(),
        kind: ToolKind::Command("echo hi".to_string()),
    };
    write_minimal(dir.path());
    write_ron(
        dir.path(),
        "tools.ron",
        &ToolList {
            custom_tools: vec![tool.clone(), tool],
        },
    );

    let report = validate_config_dir(dir.path());
    assert!(!report.is_valid());
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.contains("duplicate custom tool name 'duplicate'")),
        "errors: {:?}",
        report.errors
    );
}

#[test]
fn non_http_mcp_url_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    write_minimal(dir.path());
    write_ron(
        dir.path(),
        "mcp.ron",
        &McpList {
            servers: vec![McpServer {
                name: "bad".to_string(),
                transport: McpTransport::Http {
                    url: "ftp://example.com".to_string(),
                    headers: IndexMap::new(),
                },
                qualify_tool_names: false,
                prompt: String::new(),
            }],
        },
    );

    let report = validate_config_dir(dir.path());
    assert!(!report.is_valid());
    assert!(
        report.errors.iter().any(|e| e.contains("unusable URL")),
        "errors: {:?}",
        report.errors
    );
}

#[test]
fn dangling_model_reference_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    write_minimal(dir.path());
    write_ron(
        dir.path(),
        "models.ron",
        &ModelList {
            providers: IndexMap::new(),
            models: IndexMap::from([(
                "broken".to_string(),
                ModelConfig {
                    provider_id: "missing".to_string(),
                    model_id: "missing".to_string(),
                    ..ModelConfig::default()
                },
            )]),
        },
    );

    let report = validate_config_dir(dir.path());
    assert!(!report.is_valid());
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.contains("references unknown provider 'missing'")),
        "errors: {:?}",
        report.errors
    );
}

#[test]
fn missing_preamble_is_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    write_minimal(dir.path());
    write_ron(
        dir.path(),
        "settings.ron",
        &Settings {
            selected_preamble: "missing".to_string(),
            ..Settings::default()
        },
    );

    let report = validate_config_dir(dir.path());
    assert!(report.is_valid(), "unexpected errors: {:?}", report.errors);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("selected preamble 'missing'")),
        "warnings: {:?}",
        report.warnings
    );
}
