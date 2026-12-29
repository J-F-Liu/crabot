//! Prompt Recipes tab events and state transitions.

use super::state::{SettingsState, toggle_expanded};
use super::types::SettingsTab;

/// Events for the Prompt Recipes tab.
#[derive(Debug, Clone)]
pub(crate) enum RecipesEvent {
    /// Expand/collapse the work-mode recipe card at the given index.
    ToggleRecipeMode(usize),
    /// Append a new blank recipe to a work mode.
    NewRecipe(String),
    /// Delete a recipe from a work mode by index.
    DeleteRecipe(String, usize),
    /// Edit a recipe text at the given index within a work mode.
    EditRecipe(String, usize, String),
    /// Persist working recipes to disk.
    SavePromptRecipes,
}

/// Handle a Prompt Recipes tab event, mutating `state.working_prompt_recipes`.
pub(super) fn update(state: &mut SettingsState, event: RecipesEvent) {
    match event {
        RecipesEvent::ToggleRecipeMode(index) => {
            toggle_expanded(&mut state.expanded_recipe_mode, index);
        }
        RecipesEvent::NewRecipe(mode_key) => {
            state
                .working_prompt_recipes
                .entry(mode_key)
                .or_default()
                .push(String::new());
        }
        RecipesEvent::DeleteRecipe(mode_key, index) => {
            if let Some(recipes) = state.working_prompt_recipes.get_mut(&mode_key)
                && index < recipes.len()
            {
                recipes.remove(index);
                state.recipe_row_uids.remove(&mode_key, index);
            }
        }
        RecipesEvent::EditRecipe(mode_key, index, v) => {
            if let Some(recipes) = state.working_prompt_recipes.get_mut(&mode_key)
                && index < recipes.len()
            {
                recipes[index] = v;
            }
        }
        RecipesEvent::SavePromptRecipes => {
            for (mode_key, recipes) in state.working_prompt_recipes.iter_mut() {
                for recipe in recipes.iter_mut() {
                    *recipe = recipe.trim().to_string();
                }
                state
                    .recipe_row_uids
                    .retain(mode_key, recipes, |r| !r.is_empty());
            }
            state
                .working_prompt_recipes
                .retain(|_, recipes| !recipes.is_empty());
            state.save_feedback = Some(SettingsTab::PromptRecipes);
        }
    }
}
