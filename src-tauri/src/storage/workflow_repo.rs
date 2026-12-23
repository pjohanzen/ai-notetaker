//! Recipes, webhooks, agenda items and markers. Owned by `phase3-storage`.
//!
//! The signatures below are the contract: `recipes`, `webhooks` and `copilot` call them.
//! Every method validates nothing a caller already validated, but every query is
//! parameterized and every write that touches two tables runs in one transaction.

use crate::contracts::{
    AgendaItem, AgendaOwner, AgendaSource, AppError, AppResult, DeliveryUpdate, MarkerKind,
    MeetingMarker, NewDelivery, NewRecipeRun, Recipe, RecipeDraft, RecipeRun, Webhook,
    WebhookDelivery, WebhookFields,
};

use super::Store;

/// Deliveries kept in the log, newest first. Older ones are dropped as new ones arrive.
#[expect(dead_code, reason = "Wave 0 skeleton: phase3-storage fills this in")]
pub const MAX_DELIVERIES: u32 = 500;

fn pending(what: &str) -> AppError {
    AppError::NotImplemented(format!("{what} (phase3-storage)"))
}

impl Store {
    // ------------------------------------------------------------ recipes

    /// Custom recipes only, by name. The built-in ones live in `recipes`.
    pub fn list_custom_recipes(&self) -> AppResult<Vec<Recipe>> {
        Err(pending("list_custom_recipes"))
    }

    /// `NotFound` for an unknown id, built-in ids included.
    pub fn custom_recipe(&self, id: &str) -> AppResult<Recipe> {
        let _ = id;
        Err(pending("custom_recipe"))
    }

    /// The draft was validated by `recipes`.
    pub fn create_recipe(&self, draft: &RecipeDraft) -> AppResult<Recipe> {
        let _ = draft;
        Err(pending("create_recipe"))
    }

    /// `NotFound` for an unknown id.
    pub fn update_recipe(&self, id: &str, draft: &RecipeDraft) -> AppResult<Recipe> {
        let _ = (id, draft);
        Err(pending("update_recipe"))
    }

    /// Saved runs keep their own copy of the name. `NotFound` for an unknown id.
    pub fn delete_recipe(&self, id: &str) -> AppResult<()> {
        let _ = id;
        Err(pending("delete_recipe"))
    }

    /// Never touches the meeting's notes.
    pub fn save_recipe_run(&self, run: &NewRecipeRun) -> AppResult<RecipeRun> {
        let _ = run;
        Err(pending("save_recipe_run"))
    }

    /// Newest first.
    pub fn list_recipe_runs(&self, meeting_id: &str) -> AppResult<Vec<RecipeRun>> {
        let _ = meeting_id;
        Err(pending("list_recipe_runs"))
    }

    pub fn recipe_run(&self, id: &str) -> AppResult<RecipeRun> {
        let _ = id;
        Err(pending("recipe_run"))
    }

    pub fn delete_recipe_run(&self, id: &str) -> AppResult<()> {
        let _ = id;
        Err(pending("delete_recipe_run"))
    }

    // ----------------------------------------------------------- webhooks

    /// By name.
    pub fn list_webhooks(&self) -> AppResult<Vec<Webhook>> {
        Err(pending("list_webhooks"))
    }

    pub fn webhook(&self, id: &str) -> AppResult<Webhook> {
        let _ = id;
        Err(pending("webhook"))
    }

    /// `webhooks` picks the id and saves the secret in the Keychain first; this stores only
    /// the Keychain account name, never the secret.
    pub fn insert_webhook(
        &self,
        id: &str,
        fields: &WebhookFields,
        signing_secret_ref: &str,
    ) -> AppResult<Webhook> {
        let _ = (id, fields, signing_secret_ref);
        Err(pending("insert_webhook"))
    }

    pub fn update_webhook(&self, id: &str, fields: &WebhookFields) -> AppResult<Webhook> {
        let _ = (id, fields);
        Err(pending("update_webhook"))
    }

    /// The Keychain account that holds the signing secret.
    pub fn webhook_secret_ref(&self, id: &str) -> AppResult<String> {
        let _ = id;
        Err(pending("webhook_secret_ref"))
    }

    /// Deletes its deliveries too. The caller removes its Keychain items.
    pub fn delete_webhook(&self, id: &str) -> AppResult<()> {
        let _ = id;
        Err(pending("delete_webhook"))
    }

    /// Starts with zero attempts. Keeps the newest [`MAX_DELIVERIES`].
    pub fn create_delivery(&self, delivery: &NewDelivery) -> AppResult<WebhookDelivery> {
        let _ = delivery;
        Err(pending("create_delivery"))
    }

    pub fn update_delivery(&self, id: &str, update: &DeliveryUpdate) -> AppResult<WebhookDelivery> {
        let _ = (id, update);
        Err(pending("update_delivery"))
    }

    pub fn delivery(&self, id: &str) -> AppResult<WebhookDelivery> {
        let _ = id;
        Err(pending("delivery"))
    }

    /// Newest first. Every webhook's when `webhook_id` is `None`. `limit` is capped at
    /// [`MAX_DELIVERIES`].
    pub fn list_deliveries(
        &self,
        webhook_id: Option<&str>,
        limit: u32,
    ) -> AppResult<Vec<WebhookDelivery>> {
        let _ = (webhook_id, limit);
        Err(pending("list_deliveries"))
    }

    // ------------------------------------------------------------- agenda

    /// By position.
    pub fn agenda_items(&self, owner: &AgendaOwner) -> AppResult<Vec<AgendaItem>> {
        let _ = owner;
        Err(pending("agenda_items"))
    }

    /// Appends one item. Returns the owner's whole agenda.
    pub fn add_agenda_item(
        &self,
        owner: &AgendaOwner,
        text: &str,
        source: AgendaSource,
    ) -> AppResult<Vec<AgendaItem>> {
        let _ = (owner, text, source);
        Err(pending("add_agenda_item"))
    }

    /// Adds `texts` as calendar items, in order, only when the owner has no items yet;
    /// otherwise changes nothing. Returns the owner's whole agenda.
    pub fn seed_agenda(&self, owner: &AgendaOwner, texts: &[String]) -> AppResult<Vec<AgendaItem>> {
        let _ = (owner, texts);
        Err(pending("seed_agenda"))
    }

    /// Returns the owner's whole agenda.
    pub fn update_agenda_item(&self, id: &str, text: &str) -> AppResult<Vec<AgendaItem>> {
        let _ = (id, text);
        Err(pending("update_agenda_item"))
    }

    /// Unchecking clears `checked_at_ms`. Returns the owner's whole agenda.
    pub fn set_agenda_item_checked(
        &self,
        id: &str,
        checked: bool,
        checked_at_ms: Option<i64>,
    ) -> AppResult<Vec<AgendaItem>> {
        let _ = (id, checked, checked_at_ms);
        Err(pending("set_agenda_item_checked"))
    }

    /// Closes the gap in positions. Returns the owner's whole agenda.
    pub fn delete_agenda_item(&self, id: &str) -> AppResult<Vec<AgendaItem>> {
        let _ = id;
        Err(pending("delete_agenda_item"))
    }

    /// Moves an event's items to the meeting recorded for it, after any the meeting already
    /// has. Returns the meeting's whole agenda.
    pub fn claim_event_agenda(
        &self,
        event_id: &str,
        meeting_id: &str,
    ) -> AppResult<Vec<AgendaItem>> {
        let _ = (event_id, meeting_id);
        Err(pending("claim_event_agenda"))
    }

    /// Removes event agendas no meeting claimed, created before `before` (RFC 3339).
    /// Returns how many items were removed.
    pub fn prune_event_agendas(&self, before: &str) -> AppResult<usize> {
        let _ = before;
        Err(pending("prune_event_agendas"))
    }

    // ------------------------------------------------------------ markers

    /// An `Action` marker also creates an open, user-owned commitment with the same text and
    /// time, in the same transaction, and links it.
    pub fn create_marker(
        &self,
        meeting_id: &str,
        kind: MarkerKind,
        timestamp_ms: i64,
        text: &str,
    ) -> AppResult<MeetingMarker> {
        let _ = (meeting_id, kind, timestamp_ms, text);
        Err(pending("create_marker"))
    }

    /// Also rewrites its commitment's text while that commitment exists.
    pub fn update_marker(&self, id: &str, text: &str) -> AppResult<MeetingMarker> {
        let _ = (id, text);
        Err(pending("update_marker"))
    }

    /// Also deletes its commitment, which leaves a tombstone like any deleted commitment.
    pub fn delete_marker(&self, id: &str) -> AppResult<()> {
        let _ = id;
        Err(pending("delete_marker"))
    }

    /// By `timestamp_ms`.
    pub fn list_markers(&self, meeting_id: &str) -> AppResult<Vec<MeetingMarker>> {
        let _ = meeting_id;
        Err(pending("list_markers"))
    }
}
