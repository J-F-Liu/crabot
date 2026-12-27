//! Persistent input/select/slider state entities, subscriptions, and sync.

use std::collections::{HashMap, HashSet};

use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::component::input::{InputEvent, InputState, RopeExt as _, TextareaState};
use gpui_kit::component::searchable_list::{
    SearchableGroup, SearchableListDelegate, SearchableListItem, SearchableVec,
};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, Subscription, WeakEntity, Window,
};

use crate::app::{App, Message, PromptEvent};
use crate::app_view::{AppView, FieldKey, FieldKind, GroupSelectKey, SelectKey, SliderKey};
use crate::views::settings::{SettingsEvent, settings_event_message};
use crate::widgets::{PlainSelectState, SelectOption};
use crabot::settings::{FONT_SCALE_MAX, FONT_SCALE_MIN, FONT_SCALE_STEP};

use super::{fields, selects};

pub(crate) type GroupSelectStateType = SelectState<SearchableVec<SearchableGroup<SelectOption>>>;

/// Entity handles used by view builders; cheap to clone (`Entity` handles only).
#[derive(Clone, Default)]
pub(crate) struct Bindings {
    pub(crate) inputs: HashMap<FieldKey, Entity<InputState>>,
    pub(crate) textareas: HashMap<FieldKey, Entity<TextareaState>>,
    pub(crate) selects: HashMap<SelectKey, Entity<PlainSelectState>>,
    pub(crate) group_selects: HashMap<GroupSelectKey, Entity<GroupSelectStateType>>,
    pub(crate) sliders: HashMap<SliderKey, Entity<SliderState>>,
}

impl Bindings {
    pub(crate) fn input(&self, key: &FieldKey) -> Option<Entity<InputState>> {
        self.inputs.get(key).cloned()
    }

    pub(crate) fn textarea(&self, key: &FieldKey) -> Option<Entity<TextareaState>> {
        self.textareas.get(key).cloned()
    }

    pub(crate) fn composer(&self) -> Entity<TextareaState> {
        self.textareas
            .get(&FieldKey::Composer)
            .expect("composer TextareaState is created at AppView init")
            .clone()
    }

    pub(crate) fn select(&self, key: &SelectKey) -> Option<Entity<PlainSelectState>> {
        self.selects.get(key).cloned()
    }

    pub(crate) fn group_select(&self, key: GroupSelectKey) -> Option<Entity<GroupSelectStateType>> {
        self.group_selects.get(&key).cloned()
    }

    pub(crate) fn slider(&self, key: SliderKey) -> Option<Entity<SliderState>> {
        self.sliders.get(&key).cloned()
    }
}

#[derive(Default)]
pub(crate) struct BindingSubscriptions {
    pub(crate) input_subs: HashMap<FieldKey, Subscription>,
    pub(crate) textarea_subs: HashMap<FieldKey, Subscription>,
    pub(crate) select_subs: HashMap<SelectKey, Subscription>,
    pub(crate) group_select_subs: HashMap<GroupSelectKey, Subscription>,
    pub(crate) slider_subs: HashMap<SliderKey, Subscription>,
}

fn defer_messages<F>(
    cx: &mut Context<AppView>,
    weak: &WeakEntity<AppView>,
    window_handle: AnyWindowHandle,
    compute: F,
) where
    F: FnOnce(&App) -> Vec<Message> + 'static,
{
    let weak = weak.clone();
    cx.defer(move |app_cx| {
        let _ = window_handle.update(app_cx, |_, window, app_cx| {
            if let Some(view) = weak.upgrade() {
                let messages = {
                    let view_ref = view.read(app_cx);
                    compute(&view_ref.app)
                };
                if !messages.is_empty() {
                    view.update(app_cx, |view, vcx| {
                        view.dispatch_batch(messages, window, vcx);
                    });
                }
            }
        });
    });
}

/// Re-sync widget bindings after a direct `apply_field_edit` mutation.
/// Deferred until the input callback releases its borrows; unchanged values are
/// skipped by `reconcile_*` so normal typing never resets cursor or undo state.
fn defer_reconcile_bindings(
    cx: &mut Context<AppView>,
    weak: &WeakEntity<AppView>,
    window_handle: AnyWindowHandle,
) {
    let weak = weak.clone();
    cx.defer(move |app_cx| {
        let _ = window_handle.update(app_cx, |_, window, app_cx| {
            if let Some(view) = weak.upgrade() {
                view.update(app_cx, |view, vcx| {
                    view.reconcile_bindings(window, vcx);
                    vcx.notify();
                });
            }
        });
    });
}

/// Push an external selection change into a live select entity.
fn sync_select_selection<D>(
    entity: &Entity<SelectState<D>>,
    selected: &Option<String>,
    selected_in_options: bool,
    window: &mut Window,
    cx: &mut Context<AppView>,
) where
    D: SearchableListDelegate + 'static,
    <D as SearchableListDelegate>::Item: SearchableListItem<Value = String>,
{
    let current = entity.read(cx).selected_value().cloned();
    if current == *selected {
        return;
    }
    match selected {
        Some(value) if selected_in_options => {
            entity.update(cx, |s, cx| s.set_selected_value(value, window, cx));
        }
        _ if current.is_some() => {
            entity.update(cx, |s, cx| s.set_selected_index(None, window, cx));
        }
        _ => {}
    }
}

impl AppView {
    /// Push external domain value/placeholder changes into a live input entity.
    fn sync_text_entity<M: InputModeKind>(
        &mut self,
        entity: &Entity<InputBaseState<M>>,
        key: &FieldKey,
        domain_value: String,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !entity.read(cx).is_composing() {
            let domain_changed = self.reconciled_field_values.get(key) != Some(&domain_value);
            if domain_changed && entity.read(cx).value().as_str() != domain_value {
                entity.update(cx, |s, cx| s.set_value(domain_value.clone(), window, cx));
            }
            self.reconciled_field_values
                .insert(key.clone(), domain_value);
        }
        if self.input_placeholders.get(key).map(String::as_str) != Some(placeholder) {
            entity.update(cx, |s, cx| {
                s.set_placeholder(placeholder.to_string(), window, cx)
            });
            self.input_placeholders
                .insert(key.clone(), placeholder.to_string());
        }
    }
}

fn field_placeholder(key: &FieldKey, app: &App) -> String {
    let lang = app.settings.language;
    match key {
        FieldKey::Composer => lang
            .tr("Send user prompt to start dialog with LLM")
            .to_string(),
        FieldKey::Search => lang.tr("Search…").to_string(),
        FieldKey::ProviderName => lang.tr("Provider name").to_string(),
        FieldKey::ProviderBaseUrl => lang.tr("Base URL of the provider").to_string(),
        FieldKey::ProviderApiKey => lang
            .tr("API Key or its enviroment variable name")
            .to_string(),
        FieldKey::ProviderExtraBody => lang
            .tr("Extra request body merged into every request")
            .to_string(),
        FieldKey::ProviderHeaders => lang
            .tr("Extra HTTP headers, e.g. {\"X-Foo\":\"bar\"}")
            .to_string(),
        FieldKey::PromptDate => "YYYY-MM-DD".to_string(),
        FieldKey::ModelSearch => lang.tr("Search models…").to_string(),
        FieldKey::NewLabel => lang.tr("Label name").to_string(),
        FieldKey::NewModelId => lang.tr("Model ID").to_string(),
        FieldKey::Recipe(_) => lang.tr("Enter recipe prompt...").to_string(),
        FieldKey::CustomToolName(_) => lang.tr("snake_case name used by the model").to_string(),
        FieldKey::CustomToolDescription(_) => lang
            .tr("What the tool does — shown to the model")
            .to_string(),
        FieldKey::CustomToolCommand(_) => {
            lang.tr("Command template, e.g. git log {args}").to_string()
        }
        FieldKey::CustomToolUrl(_) => "https://api.example.com/v1/search".to_string(),
        FieldKey::CustomToolBody(_) => lang.tr("JSON or text; {param} inserts a value").to_string(),
        FieldKey::CustomToolResponseTemplate(_) => lang
            .tr("Optional TinyTemplate for the JSON response")
            .to_string(),
        FieldKey::CustomToolHeaderName(_) => lang.tr("Header name").to_string(),
        FieldKey::CustomToolHeaderValue(_) => lang.tr("Header value").to_string(),
        FieldKey::CustomToolParamName(_) => lang.tr("Parameter name").to_string(),
        FieldKey::CustomToolParamDesc(..) => lang
            .tr("Parameter description — shown to the model")
            .to_string(),
        FieldKey::McpName(_) => lang.tr("Unique name for this server").to_string(),
        FieldKey::McpCmd(_) => lang
            .tr("Command to spawn, e.g. npx -y @org/server")
            .to_string(),
        FieldKey::McpUrl(_) => lang
            .tr("Server URL, e.g. http://localhost:8000/mcp")
            .to_string(),
        FieldKey::McpMapKey(_) => lang.tr("Name").to_string(),
        FieldKey::McpMapValue(_) => lang.tr("value").to_string(),
        FieldKey::PlaygroundParam(name) => {
            let required = app
                .settings_dialog
                .playground_selected_index
                .and_then(|i| app.settings_dialog.playground_tools.get(i))
                .and_then(|info| info.schema_raw.get("required"))
                .and_then(|value| value.as_array())
                .is_some_and(|required| {
                    required
                        .iter()
                        .any(|value| value.as_str() == Some(name.as_str()))
                });
            lang.tr(if required { "required" } else { "optional" })
                .to_string()
        }
        _ => String::new(),
    }
}

impl AppView {
    /// Build the always-present composer state before first reconcile.
    pub(crate) fn init_composer_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self.app.prompt.user_prompt.clone();
        let placeholder = field_placeholder(&FieldKey::Composer, &self.app);
        let entity = cx.new(|cx| {
            TextareaState::new(window, cx)
                .submit_on_enter(true)
                .auto_grow(3, 12)
                .placeholder(placeholder.clone())
        });
        self.input_placeholders
            .insert(FieldKey::Composer, placeholder);
        entity.update(cx, |s, cx| s.set_value(initial, window, cx));
        let weak = self.weak_self.clone();
        let window_handle = self.window_handle;
        let sub = cx.subscribe(
            &entity,
            move |this: &mut AppView, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    this.app.prompt.user_prompt = text;
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    // Shift+Enter inserts a newline and also emits PressEnter.
                    if !shift {
                        defer_messages(cx, &weak, window_handle, |_| {
                            vec![Message::Prompt(PromptEvent::SendPrompt)]
                        });
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        self.subs.textarea_subs.insert(FieldKey::Composer, sub);
        self.bindings.textareas.insert(FieldKey::Composer, entity);
    }

    pub(crate) fn reconcile_bindings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reconcile_inputs(window, cx);
        self.reconcile_textareas(window, cx);
        self.reconcile_selects(window, cx);
        self.reconcile_group_selects(window, cx);
        self.reconcile_slider(window, cx);
    }

    fn reconcile_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all_active: HashSet<FieldKey> = fields::active_field_keys(&mut self.app)
            .into_iter()
            .collect();
        let active: HashSet<FieldKey> = all_active
            .iter()
            .filter(|key| key.kind() != FieldKind::Textarea)
            .cloned()
            .collect();

        self.bindings.inputs.retain(|key, _| active.contains(key));
        self.subs.input_subs.retain(|key, _| active.contains(key));
        self.input_placeholders
            .retain(|key, _| all_active.contains(key));
        self.reconciled_field_values
            .retain(|key, _| all_active.contains(key));

        for key in active {
            let placeholder = field_placeholder(&key, &self.app);
            let domain_value = fields::field_value(&self.app, &key);
            let entity = if let Some(existing) = self.bindings.inputs.get(&key) {
                existing.clone()
            } else {
                let masked = key.kind() == FieldKind::MaskedInput;
                let entity = cx.new(|cx| InputState::new(window, cx).masked(masked));

                let weak = self.weak_self.clone();
                let window_handle = self.window_handle;
                let key_for_sub = key.clone();
                let sub = cx.subscribe(
                    &entity,
                    move |this: &mut AppView, state, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            let value = state.read(cx).value().to_string();
                            fields::apply_field_edit(&mut this.app, &key_for_sub, value);
                            defer_reconcile_bindings(cx, &weak, window_handle);
                            this.settings_view.update(cx, |_, vcx| vcx.notify());
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            if let Some(msg) = fields::field_enter_message(&key_for_sub) {
                                defer_messages(cx, &weak, window_handle, move |_| vec![msg]);
                            }
                        }
                        InputEvent::Blur => {
                            // OS window deactivation also emits Blur; don't treat it
                            // as leaving the field (e.g. committing a draft label).
                            let window_active = window_handle
                                .update(cx, |_, window, _| window.is_window_active())
                                .unwrap_or(false);
                            if window_active
                                && let Some(msg) = fields::field_blur_message(&key_for_sub)
                            {
                                defer_messages(cx, &weak, window_handle, move |_| vec![msg]);
                            }
                        }
                        InputEvent::Focus => {}
                    },
                );
                self.subs.input_subs.insert(key.clone(), sub);
                self.bindings.inputs.insert(key.clone(), entity.clone());
                entity
            };

            self.sync_text_entity(&entity, &key, domain_value, &placeholder, window, cx);
        }
    }

    fn reconcile_textareas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active: HashSet<FieldKey> = fields::active_field_keys(&mut self.app)
            .into_iter()
            .filter(|key| key.kind() == FieldKind::Textarea)
            .collect();
        let keep_textarea = |key: &FieldKey| *key == FieldKey::Composer || active.contains(key);
        self.bindings.textareas.retain(|key, _| keep_textarea(key));
        self.subs.textarea_subs.retain(|key, _| keep_textarea(key));

        for key in active {
            // The composer has its own epoch-driven update below.
            if key == FieldKey::Composer {
                continue;
            }
            let placeholder = field_placeholder(&key, &self.app);
            let domain_value = fields::field_value(&self.app, &key);
            let entity = if let Some(existing) = self.bindings.textareas.get(&key) {
                existing.clone()
            } else {
                let entity = cx.new(|cx| TextareaState::new(window, cx));
                let weak = self.weak_self.clone();
                let window_handle = self.window_handle;
                let key_for_sub = key.clone();
                let sub = cx.subscribe(
                    &entity,
                    move |this: &mut AppView, state, event: &InputEvent, cx| {
                        if let InputEvent::Change = event {
                            let value = state.read(cx).value().to_string();
                            fields::apply_field_edit(&mut this.app, &key_for_sub, value);
                            defer_reconcile_bindings(cx, &weak, window_handle);
                            this.settings_view.update(cx, |_, vcx| vcx.notify());
                            cx.notify();
                        }
                    },
                );
                self.subs.textarea_subs.insert(key.clone(), sub);
                self.bindings.textareas.insert(key.clone(), entity.clone());
                entity
            };

            self.sync_text_entity(&entity, &key, domain_value, &placeholder, window, cx);
        }

        let composer = self.bindings.composer();
        let domain_text = self.app.prompt.user_prompt.clone();
        if !composer.read(cx).is_composing() {
            if composer.read(cx).value().as_str() != domain_text {
                let epoch_changed = self.app.composer_undoable_epoch != self.composer_epoch;
                if epoch_changed {
                    composer.update(cx, |s, cx| {
                        s.replace_all(domain_text.clone(), window, cx);
                        // replace_all resets multi-line caret to 0..0 and scrolls to
                        // start; put caret after the inserted text and reveal it.
                        let end_pos = s.text().offset_to_position(s.text().len());
                        s.set_cursor_position(end_pos, window, cx);
                    });
                } else {
                    composer.update(cx, |s, cx| s.set_value(domain_text, window, cx));
                }
            }
            self.composer_epoch = self.app.composer_undoable_epoch;
        }
        let placeholder = field_placeholder(&FieldKey::Composer, &self.app);
        if self.input_placeholders.get(&FieldKey::Composer) != Some(&placeholder) {
            composer.update(cx, |s, cx| {
                s.set_placeholder(placeholder.clone(), window, cx)
            });
            self.input_placeholders
                .insert(FieldKey::Composer, placeholder);
        }
    }

    fn reconcile_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = selects::active_select_keys(&self.app);
        self.bindings.selects.retain(|key, _| active.contains(key));
        self.subs.select_subs.retain(|key, _| active.contains(key));
        self.select_items_cache
            .retain(|key, _| active.contains(key));

        for key in active {
            let (options, selected) = selects::select_spec(&key, &self.app);
            let selected_in_options = selected
                .as_ref()
                .is_some_and(|value| options.iter().any(|option| option.value == *value));
            let entity = if let Some(existing) = self.bindings.selects.get(&key) {
                existing.clone()
            } else {
                let delegate = SearchableVec::new(options.clone());
                let entity = cx.new(|cx| SelectState::new(delegate, None, window, cx));
                let weak = self.weak_self.clone();
                let window_handle = self.window_handle;
                let key_for_sub = key.clone();
                let sub = cx.subscribe(
                    &entity,
                    move |_this: &mut AppView,
                          _state,
                          event: &SelectEvent<SearchableVec<SelectOption>>,
                          cx| {
                        if let SelectEvent::Confirm(Some(value)) = event {
                            let value = value.clone();
                            let k = key_for_sub.clone();
                            defer_messages(cx, &weak, window_handle, move |app| {
                                selects::select_confirm_message(&k, &value, app)
                                    .into_iter()
                                    .collect()
                            });
                        }
                    },
                );
                self.subs.select_subs.insert(key.clone(), sub);
                self.bindings.selects.insert(key.clone(), entity.clone());
                entity
            };

            if self.select_items_cache.get(&key) != Some(&options) {
                let delegate = SearchableVec::new(options.clone());
                entity.update(cx, |s, cx| s.set_items(delegate, window, cx));
                self.select_items_cache.insert(key.clone(), options);
            }
            sync_select_selection(&entity, &selected, selected_in_options, window, cx);
        }
    }

    fn reconcile_group_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = selects::active_group_select_keys(&self.app);
        self.bindings
            .group_selects
            .retain(|key, _| active.contains(key));
        self.subs
            .group_select_subs
            .retain(|key, _| active.contains(key));
        self.group_items_cache.retain(|key, _| active.contains(key));

        for key in active {
            let (groups, selected) = selects::group_select_spec(key, &self.app);
            let selected_in_options = selected.as_ref().is_some_and(|value| {
                groups
                    .iter()
                    .any(|group| group.items.iter().any(|option| option.value == *value))
            });
            let entity = if let Some(existing) = self.bindings.group_selects.get(&key) {
                existing.clone()
            } else {
                let delegate = SearchableVec::new(groups.clone());
                let entity = cx.new(|cx| SelectState::new(delegate, None, window, cx));
                let weak = self.weak_self.clone();
                let window_handle = self.window_handle;
                let sub = cx.subscribe(
                    &entity,
                    move |_this: &mut AppView,
                          _state,
                          event: &SelectEvent<SearchableVec<SearchableGroup<SelectOption>>>,
                          cx| {
                        if let SelectEvent::Confirm(Some(value)) = event {
                            let msg = selects::group_select_message(key, value);
                            defer_messages(cx, &weak, window_handle, move |_| vec![msg]);
                        }
                    },
                );
                self.subs.group_select_subs.insert(key, sub);
                self.bindings.group_selects.insert(key, entity.clone());
                entity
            };
            let items_changed = self
                .group_items_cache
                .get(&key)
                .is_none_or(|cached| !selects::group_lists_equal(cached, &groups));
            if items_changed {
                entity.update(cx, |s, cx| {
                    s.set_items(SearchableVec::new(groups.clone()), window, cx)
                });
                self.group_items_cache.insert(key, groups);
            }
            sync_select_selection(&entity, &selected, selected_in_options, window, cx);
        }
    }

    fn reconcile_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = SliderKey::FontScale;
        let target = self.app.settings.font_scale;
        if let Some(entity) = self.bindings.sliders.get(&key) {
            if (entity.read(cx).value().start() - target).abs() > 1e-4 {
                entity.update(cx, |s, cx| s.set_value(target, window, cx));
            }
            return;
        }
        let state = SliderState::new()
            .min(FONT_SCALE_MIN)
            .max(FONT_SCALE_MAX)
            .step(FONT_SCALE_STEP)
            .default_value(target);
        let entity = cx.new(|_| state);
        entity.update(cx, |s, cx| s.set_value(target, window, cx));
        let weak = self.weak_self.clone();
        let window_handle = self.window_handle;
        let slider_for_sub = entity.clone();
        let sub = cx.subscribe(
            &entity,
            move |_this: &mut AppView, _state, event: &SliderEvent, cx| {
                if !matches!(event, SliderEvent::Change(_)) {
                    return;
                }
                // Read the latest slider value when the defer runs, not the event's
                // captured value: several coalesced Change events in one effect pass
                // would otherwise push stale intermediate scales and reset the thumb.
                let slider = slider_for_sub.clone();
                let weak = weak.clone();
                cx.defer(move |app_cx| {
                    let _ = window_handle.update(app_cx, move |_, window, app_cx| {
                        if let Some(view) = weak.upgrade() {
                            let scale = slider.read(app_cx).value().start();
                            view.update(app_cx, |view, vcx| {
                                view.dispatch_batch(
                                    vec![settings_event_message(SettingsEvent::SetFontScale(
                                        scale,
                                    ))],
                                    window,
                                    vcx,
                                );
                            });
                        }
                    });
                });
            },
        );
        self.subs.slider_subs.insert(key, sub);
        self.bindings.sliders.insert(key, entity);
    }
}
