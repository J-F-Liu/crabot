use crabot_config::model::{Model, ModelChoice, ModelConfig, ModelList, Provider, THINKING_NONE};

fn models() -> ModelList {
    let mut list = ModelList::default();
    list.providers.insert(
        "p".into(),
        Provider {
            name: "Provider".into(),
            models: vec![
                Model {
                    id: "thinking".into(),
                    thinking: true,
                    thinking_levels: vec!["low".into(), "high".into()],
                    context_window: 1000,
                    ..Model::default()
                },
                Model {
                    id: "binary".into(),
                    thinking: true,
                    context_window: 2000,
                    ..Model::default()
                },
                Model {
                    id: "plain".into(),
                    context_window: 3000,
                    ..Model::default()
                },
            ],
            ..Provider::default()
        },
    );
    list.models.insert(
        "preset".into(),
        ModelConfig {
            provider_id: "p".into(),
            model_id: "thinking".into(),
            thinking_level: "high".into(),
            context_window: 1000,
            strict_mode: true,
        },
    );
    list.models.insert(
        "binary".into(),
        ModelConfig {
            provider_id: "p".into(),
            model_id: "binary".into(),
            context_window: 2000,
            ..ModelConfig::default()
        },
    );
    list.models.insert(
        "plain".into(),
        ModelConfig {
            provider_id: "p".into(),
            model_id: "plain".into(),
            thinking_level: "high".into(),
            context_window: 3000,
            ..ModelConfig::default()
        },
    );
    list
}

#[test]
fn from_label_reads_preset_and_sanitizes() {
    let models = models();
    let choice = ModelChoice::from_label(&models, "preset");
    assert_eq!(choice.label, "preset");
    assert_eq!(choice.thinking_level, "high");
    assert!(choice.strict_mode);

    // A non-thinking model drops a stale level.
    let plain = ModelChoice::from_label(&models, "plain");
    assert_eq!(plain.thinking_level, "");
    assert!(!plain.strict_mode);
}

#[test]
fn resolve_overlays_choice_on_preset() {
    let models = models();
    let choice = ModelChoice {
        label: "preset".into(),
        thinking_level: THINKING_NONE.into(),
        strict_mode: false,
    };
    let cfg = choice.resolve(&models).expect("resolved config");
    assert_eq!(cfg.provider_id, "p");
    assert_eq!(cfg.model_id, "thinking");
    assert_eq!(cfg.context_window, 1000);
    assert_eq!(cfg.thinking_level, THINKING_NONE);
    assert!(!cfg.strict_mode);
}

#[test]
fn invalid_or_stale_thinking_levels_fall_back() {
    let models = models();
    let mut choice = ModelChoice {
        label: "preset".into(),
        thinking_level: "max".into(),
        strict_mode: false,
    };
    assert_eq!(
        choice.resolve(&models).unwrap().thinking_level,
        "low",
        "resolve clamps to the model's first level"
    );
    choice.sanitize(&models);
    assert_eq!(choice.thinking_level, "low");

    // A model with thinking but no explicit levels accepts empty and none.
    let mut binary = ModelChoice {
        label: "binary".into(),
        thinking_level: "high".into(),
        strict_mode: false,
    };
    binary.sanitize(&models);
    assert_eq!(binary.thinking_level, "");
    binary.thinking_level = THINKING_NONE.into();
    binary.sanitize(&models);
    assert_eq!(binary.thinking_level, THINKING_NONE);
}

#[test]
fn from_config_sanitizes_and_copies_settings() {
    let models = models();
    let cfg = ModelConfig {
        provider_id: "p".into(),
        model_id: "thinking".into(),
        thinking_level: "max".into(),
        strict_mode: true,
        ..ModelConfig::default()
    };
    let choice = ModelChoice::from_config(&models, "preset", &cfg);
    assert_eq!(choice.label, "preset");
    assert_eq!(choice.thinking_level, "low");
    assert!(choice.strict_mode);
}
