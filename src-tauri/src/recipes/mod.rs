//! Recipes: structured outputs written over one meeting. Owned by `recipes-webhooks`.
//!
//! Four built-in recipes are defined in code and cannot be changed; custom ones are stored.
//! A run goes through `insights::complete`, so the privacy gates of enhancement apply, is
//! grounded in `llm::grounding`, keeps only citations that `llm::validate_response` accepts,
//! and is saved as a `RecipeRun`. It never changes the meeting's notes.

pub mod commands;
