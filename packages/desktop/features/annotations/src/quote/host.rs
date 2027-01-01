//! The host boundary quoting and comment cards reach the app through.

use opencode_kit::client::Server;
use rune::Tx;
use rune_knobs::Knobs;

use super::{FollowUp, Quotes, SendResult};

/// Callback invoked once persisted ask-thread rows have been read off the UI thread.
pub type SavedAsksLoaded = Box<dyn FnOnce(Vec<(String, String)>) + Send>;

/// Object-safe host boundary for timeline/terminal quoting, composer comment cards, and the
/// floating quote-comment editor.
///
/// Every state transition, polling entrypoint, and action operates on `&dyn QuoteHost` /
/// `&mut dyn QuoteHost`. Generic `H: QuoteHost + 'static` bounds appear only at `rune::El`
/// view/callback boundaries, delegating 1-line to non-generic handlers.
pub trait QuoteHost: opencode_kernel::AppEnv {
    /// Quote state (tracked read).
    fn quotes(&self) -> &Quotes;
    /// Quote state (tracked write — callers only invoke when mutating).
    fn quotes_mut(&mut self) -> &mut Quotes;

    /// The session ID whose composer can currently accept a quote (`None` for subagent sessions,
    /// shell mode, non-session routes, or while Settings covers the window).
    fn quote_session(&self) -> Option<&str>;

    /// Whether rendered Markdown file `(session, path)` is currently visible and rendered.
    fn markdown_quote_visible(&self, _session: &str, _path: &str) -> bool { false }

    /// Whether the routed session is currently working (chooses Send vs Steer/Queue label).
    fn quote_session_busy(&self) -> bool {
        false
    }

    /// Follow-up delivery preference while a session works (`Queue` or `Steer`).
    fn quote_follow_up(&self) -> FollowUp {
        FollowUp::Queue
    }

    /// Whether the alternate send action (`Ctrl+Return` / `Cmd+Return`) can send right now:
    /// routed to a session, no uploads in flight, and not opening a session.
    fn can_send_quote(&self) -> bool {
        self.quote_session().is_some()
    }

    /// Whether a browser, file, or review comment can be sent straight to the session right now
    /// (`mounted-session.ts:298`, `UP-137`): disabled on subagent/child sessions, shell mode,
    /// Settings, in-flight uploads, or while opening a session.
    fn can_send_comment(&self) -> bool {
        self.quote_session().is_some() && self.can_send_quote()
    }

    /// Sends a standalone prompt carrying only quote `key` (Desktop's `quote.send`).
    ///
    /// Returns:
    /// - `None` when nothing went (immediate failure),
    /// - `Some(None)` when it went locally with no server prompt id to wait on (fixture/story),
    /// - `Some(Some(id))` when it went out under prompt id `id` (settled via [`super::send_result`]).
    fn send_quote(&mut self, key: u64, from: Option<&str>, tx: &mut Tx) -> Option<Option<String>> {
        let _ = (key, from, tx);
        None
    }

    /// Sends a standalone browser, file, or review comment using the composer's default delivery
    /// (Send when idle; Steer or Queue matching the user's follow-up setting when busy; `UP-137`).
    fn send_comment(&mut self, key: u64, from: Option<&str>, tx: &mut Tx) -> Option<Option<String>> {
        let _ = (key, from, tx);
        None
    }

    /// Queries an already-known [`SendResult`] for prompt `id`, if settled synchronously.
    fn quote_send_result(&self, id: &str) -> Option<SendResult> {
        let _ = id;
        None
    }

    /// Deletes a failed prompt `id` from the outbox so only the quote editor's retry can resend it.
    fn delete_failed_quote_prompt(&mut self, id: &str) {
        let _ = id;
    }

    /// Whether the window is below Desktop's narrow (768 px) breakpoint.
    fn narrow(&self) -> bool {
        false
    }

    /// Live look-and-feel knobs (used for the quote editor's side-switch glide spring).
    fn knobs(&self) -> &Knobs;

    /// Whether main chat `session` can quote a selection into its side chat.
    fn can_quote_in_side_chat(&self, _session: &str) -> bool {
        false
    }

    /// Opens main chat `session`'s side chat with `selected` quoted in its composer.
    fn quote_in_side_chat(&mut self, _session: &str, _selected: &str, _tx: &mut Tx) {
        let _ = (_session, _selected, _tx);
    }

    /// Whether plugin panel `key` is visible for `session` and can quote its selection.
    fn panel_quote_visible(&self, _session: &str, _key: &str) -> bool {
        false
    }

    /// Quotes `selected` panel text into the visible side chat's composer.
    fn quote_panel_selection(&mut self, _selected: &str, _tx: &mut Tx) {
        let _ = (_selected, _tx);
    }

    /// Whether selecting text in main chat `session` offers the Ask action.
    fn can_ask(&self, session: &str) -> bool {
        self.quote_session() == Some(session)
    }

    /// Opens a link clicked in an ask answer.
    fn open_ask_link(&mut self, _url: &str, _tx: &mut Tx) {
        let _ = (_url, _tx);
    }

    /// Whether persistent storage is initialized and ready for loading/saving ask threads.
    fn ask_storage_ready(&self) -> bool {
        false
    }

    /// Loads all persisted ask rows in `namespace` off the UI thread and invokes `on_loaded`.
    fn load_saved_asks(&self, namespace: &'static str, on_loaded: SavedAsksLoaded) {
        drop((namespace, on_loaded));
    }

    /// Persists a session's encoded ask threads JSON under `(namespace, key)`.
    fn save_asks_json(&self, namespace: &'static str, key: &str, value: &serde_json::Value) {
        let _ = (namespace, key, value);
    }

    /// Deletes persisted ask threads under `(namespace, key)` when a session's list empties.
    fn delete_saved_asks(&self, namespace: &'static str, key: &str) {
        let _ = (namespace, key);
    }

    /// Whether quoting without a comment should move focus to the composer.
    fn auto_focus_composer(&self, tx: &Tx) -> bool {
        !session_view::style::touch_controls() || tx.by_keys()
    }

    /// Updates whether the session composer holds keyboard focus.
    fn set_composer_focused(&mut self, focused: bool) {
        let _ = focused;
    }

    /// Live OpenCode server connection for `@` file path searches (`/api/fs/find`), or `None`
    /// in fixture mode.
    fn live_server(&self) -> Option<Server> {
        None
    }

    /// The model currently selected in the routed session's composer picker, including a pick
    /// that has not been sent to the server yet. Ask threads follow it on creation and each turn.
    fn quote_model(&self) -> Option<opencode_kit::model::ModelRef> {
        None
    }

    /// Publishes Ask thread metadata records to `session`'s shared server metadata
    /// (`miniAgentThreads`) so other clients such as Mobile can import the same threads.
    fn sync_ask_metadata(&mut self, _session: &str, _records: Vec<serde_json::Value>) {}


    /// Active workspace directory for `@` file path searches.
    fn active_directory(&self) -> String {
        String::new()
    }

    /// Searches local/fixture paths for `@` mentions when [`Self::live_server`] is `None`.
    fn search_local_paths(&self, query: &str, limit: usize) -> Vec<String> {
        let _ = (query, limit);
        Vec::new()
    }

    /// Composer file-comment card currently highlighted as active (`line_comments.active_card`).
    fn active_line_comment_card(&self) -> Option<u64> {
        None
    }

    /// Handles clicking a file-comment card `key` in the composer ([`super::cards::chips`]).
    fn open_line_comment_card(&mut self, key: u64, tx: &mut Tx) {
        let _ = (key, tx);
    }

    /// Handles removing a file-comment card `key` from the composer ([`super::cards::chips`]).
    fn remove_line_comment_card(&mut self, key: u64) {
        self.quotes_mut().remove(key);
    }

    /// Handles clicking a plugin note card (e.g. a browser element/page comment) to reveal its source.
    fn open_note_card(&mut self, origin: &str, href: &str, tx: &mut Tx) {
        let _ = (origin, href, tx);
    }
}
