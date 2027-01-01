//! Asking about a selected timeline or side-chat passage in a small floating chat: the
//! selection's Ask action opens a compose box beside it; sending starts a persisted thread whose
//! replies render inline, with follow-ups, a movable/resizable chat card, and the quoted text
//! left highlighted and clickable again.
//!
//! Each thread is backed by a hidden side-chat child agent session (`metadata.sidechat` +
//! `metadata.askThread`): the child inherits the parent conversation as context and runs the
//! normal agent loop, so tool calls and agent-to-agent messaging work while the parent
//! conversation is never modified. Threads are kept in the app database (`opencode.asks`, one
//! row per session), alongside the marks that keep the quoted passage highlighted and the anchor
//! boxes that make it clickable again.

mod layout;
mod saved;
mod view;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use rune::machine::{Attempt, Seq};
use rune::{TextEdit, Tx, Waker};

use super::{QuoteHost, quote_text};
use super::comment::{Anchor, Bounds};
use super::machine as quote_machine;

pub use view::view;

pub(crate) const MAX_HISTORY_CHARS: usize = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Role::User),
            "assistant" => Some(Role::Assistant),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: Role,
    pub text: String,
    /// Text quoted from an earlier mini-thread message that this turn asks about.
    pub quote: Option<String>,
}

/// A selected range of a timeline text, kept to repaint the highlight and re-find its thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Mark {
    pub fn from_text_mark(m: &rune::TextMark) -> Self {
        let range = m.range();
        Mark { path: m.path().to_owned(), start: range.start, end: range.end, text: m.text().to_owned() }
    }

    pub fn to_text_mark(&self) -> rune::TextMark {
        rune::TextMark::new(self.path.clone(), self.start..self.end, self.text.clone())
    }
}

/// Where the selection sat when the thread was created: its first text's key and the selected
/// line boxes relative to that text's top-left, so clicks on the lit text reopen the thread.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadAnchor {
    pub path: String,
    pub rects: Vec<[f32; 4]>,
    pub short: bool,
    pub backward: bool,
    /// Selection came from a plugin panel (the side chat): its box lives inside the zoomed shell
    /// rather than the timeline band.
    pub panel: bool,
}

impl ThreadAnchor {
    fn from_anchor(a: Anchor) -> Option<Self> {
        let panel = match a.bounds {
            Bounds::Timeline(_) => false,
            Bounds::Element(_) => true,
        };
        Some(ThreadAnchor { path: a.path, rects: a.rects, short: a.short, backward: a.backward, panel })
    }
}

/// Per-thread presentation prefs, persisted with the thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Top-left in the zoomed shell's points, once the user has moved the box.
    pub pos: Option<[f32; 2]>,
}

/// One answer's lifecycle: idle, one generation in flight, or its failure with the question kept
/// so the box can put it back in the field.
#[derive(Clone, Debug)]
pub enum Status {
    Ready,
    Waiting { attempt: Attempt, question: String, quote: Option<String> },
    Failed { error: String, question: String, quote: Option<String> },
}

#[derive(Clone, Debug)]
pub struct Thread {
    pub id: u64,
    pub quote: String,
    pub marks: Vec<Mark>,
    pub anchor: Option<ThreadAnchor>,
    pub messages: Vec<Message>,
    pub status: Status,
    pub layout: Layout,
    pub created: i64,
    /// Hidden child agent session backing this thread (`metadata.askThread`).
    pub session_id: Option<String>,
}

impl Thread {
    pub fn waiting(&self) -> bool {
        matches!(self.status, Status::Waiting { .. })
    }
}

/// The initial question's floating field, anchored beside its selection.
pub struct Compose {
    pub session: String,
    pub quote: String,
    pub marks: Vec<Mark>,
    pub anchor: Option<ThreadAnchor>,
    pub draft: TextEdit,
}

/// Where a thread's message list stood, kept in memory while its card is hidden by a tab switch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollMemo {
    pub offset: f32,
    /// The list was at its bottom, so returning should stick to the bottom again.
    pub at_bottom: bool,
}

/// One persisted thread's open chat card and its follow-up field.
pub struct Chat {
    pub session: String,
    pub thread: u64,
    pub draft: TextEdit,
    /// Current selectable text inside the mini chat, offered as a Quote action.
    pub selection: Option<String>,
    /// Selected mini-thread excerpt attached to the next follow-up.
    pub follow_quote: Option<String>,
    /// Last message-list scroll position, retained across tab switches.
    pub scroll: Rc<Cell<Option<ScrollMemo>>>,
}

/// What the one ask surface currently shows: nothing, the initial question, or a thread.
pub enum Mode {
    Closed,
    Compose(Box<Compose>),
    Chat(Box<Chat>),
}

impl Default for Mode {
    fn default() -> Self {
        Mode::Closed
    }
}

/// Interaction scratch for the chat card's move and resize drags.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BoxDrag {
    #[default]
    Idle,
    Move { start: [f32; 2] },
    ResizeWidth { start_w: f32 },
    ResizeCorner { start_w: f32, start_h: f32 },
}

pub(crate) struct Reply {
    pub attempt: Attempt,
    pub thread: u64,
    pub child: Option<String>,
    pub result: Result<String, String>,
}

/// Every session's ask threads and the open ask surface each session keeps while the app runs.
#[derive(Default)]
pub struct Asks {
    /// Each session's open ask surface (missing entry means closed). Kept across tab/session
    /// switches until the user closes it or the app exits.
    pub(crate) open: HashMap<String, Mode>,
    pub(crate) threads: HashMap<String, Vec<Thread>>,
    pub(crate) next_id: u64,
    pub(crate) seq: Seq,
    pub(crate) saved: saved::Saved,
    pub(crate) requests: HashMap<u64, rune::Latest<Reply>>,
    pub(crate) waker: Option<Waker>,
    pub(crate) drag: BoxDrag,
    /// Window-point hit boxes of visible ask highlights in the active session, rebuilt each frame.
    pub(crate) hits: RefCell<Vec<(u64, Vec<[f32; 4]>)>>,
    /// Last drawn ask surface rect in window points, so presses inside it aren't highlight clicks.
    pub(crate) box_rect: Cell<[f32; 4]>,
    /// Last drawn ask surface rect in zoomed-shell points, used as a drag's starting geometry.
    pub(crate) box_local: Cell<[f32; 4]>,
    pub(crate) spare: TextEdit,
}

impl Asks {
    pub fn estimated_bytes(&self) -> usize {
        use std::mem::size_of;
        let mut total = self
            .open
            .capacity()
            .saturating_mul(size_of::<(String, Mode)>() + 1)
            .saturating_add(self.spare.text.capacity());
        for (session, mode) in &self.open {
            total = total.saturating_add(session.capacity());
            match mode {
                Mode::Closed => {}
                Mode::Compose(c) => {
                    total = total
                        .saturating_add(c.session.capacity())
                        .saturating_add(c.quote.capacity())
                        .saturating_add(c.draft.text.capacity())
                        .saturating_add(c.marks.capacity().saturating_mul(size_of::<Mark>()));
                    for m in &c.marks {
                        total = total.saturating_add(m.path.capacity()).saturating_add(m.text.capacity());
                    }
                }
                Mode::Chat(c) => {
                    total = total
                        .saturating_add(c.session.capacity())
                        .saturating_add(c.draft.text.capacity())
                        .saturating_add(c.selection.as_ref().map_or(0, |s| s.capacity()))
                        .saturating_add(c.follow_quote.as_ref().map_or(0, |q| q.capacity()));
                }
            }
        }
        total = total.saturating_add(
            self.threads
                .capacity()
                .saturating_mul(size_of::<(String, Vec<Thread>)>() + 1),
        );
        for (sid, list) in &self.threads {
            total = total.saturating_add(sid.capacity()).saturating_add(list.capacity().saturating_mul(size_of::<Thread>()));
            for t in list {
                total = total
                    .saturating_add(t.quote.capacity())
                    .saturating_add(t.session_id.as_ref().map_or(0, |s| s.capacity()))
                    .saturating_add(t.marks.capacity().saturating_mul(size_of::<Mark>()))
                    .saturating_add(t.messages.capacity().saturating_mul(size_of::<Message>()));
                for m in &t.marks {
                    total = total.saturating_add(m.path.capacity()).saturating_add(m.text.capacity());
                }
                for m in &t.messages {
                    total = total
                        .saturating_add(m.text.capacity())
                        .saturating_add(m.quote.as_ref().map_or(0, |q| q.capacity()));
                }
                if let Some(a) = &t.anchor {
                    total = total.saturating_add(a.path.capacity()).saturating_add(a.rects.capacity().saturating_mul(size_of::<[f32; 4]>()));
                }
            }
        }
        total
            .saturating_add(self.saved.estimated_bytes())
            .saturating_add(self.hits.try_borrow().map_or(0, |h| h.capacity().saturating_mul(size_of::<(u64, Vec<[f32; 4]>)>())))
    }

    pub(crate) fn thread(&self, session: &str, id: u64) -> Option<&Thread> {
        self.threads.get(session).and_then(|list| list.iter().find(|t| t.id == id))
    }

    pub(crate) fn thread_mut(&mut self, session: &str, id: u64) -> Option<&mut Thread> {
        self.threads.get_mut(session).and_then(|list| list.iter_mut().find(|t| t.id == id))
    }

    pub(crate) fn chat_mut(&mut self, session: &str) -> Option<&mut Chat> {
        match self.open.get_mut(session) {
            Some(Mode::Chat(c)) => Some(&mut **c),
            _ => None,
        }
    }
}

/// Connects the window waker to ask generations.
pub fn setup(host: &mut dyn QuoteHost, waker: Waker) {
    let ask = &mut host.quotes_mut().ask;
    ask.waker = Some(waker.clone());
    for latest in ask.requests.values() {
        latest.set_waker(waker.clone());
    }
}

/// Marks keeping every active session's ask passages highlighted while they exist.
pub fn marks(host: &dyn QuoteHost) -> Vec<rune::TextMark> {
    let q = host.quotes();
    let Some(session) = host.quote_session() else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(Mode::Compose(c)) = q.ask.open.get(session)
        && c.session == session
    {
        out.extend(c.marks.iter().map(Mark::to_text_mark));
    }
    if let Some(list) = q.ask.threads.get(session) {
        for t in list {
            out.extend(t.marks.iter().map(Mark::to_text_mark));
        }
    }
    out
}

/// The toolbar's Ask action: turns the offered selection into the floating compose box.
pub fn open(host: &mut dyn QuoteHost, tx: &mut Tx) {
    let Some(offer) = host
        .quotes()
        .offer()
        .filter(|o| !o.truncated && matches!(o.origin, super::Origin::Timeline | super::Origin::Panel { .. }))
        .cloned()
    else {
        return;
    };
    if !super::origin_valid(host, &offer.session, &offer.origin) {
        return super::reset_watched(host, tx);
    }
    let (text, truncated) = quote_text(&offer.text);
    if truncated || text.is_empty() {
        return;
    }
    tx.clear_text_selection();
    tx.instant();
    let (marks, anchor) = {
        let q = host.quotes_mut();
        let marks = q.selection.take().map(|h| h.source.iter().map(Mark::from_text_mark).collect()).unwrap_or_default();
        let placed = q.placed.borrow_mut().take();
        let anchor = placed.and_then(ThreadAnchor::from_anchor);
        q.step(quote_machine::Event::Reset, tx);
        (marks, anchor)
    };
    open_compose(host, offer.session, text, marks, anchor, tx);
}

fn open_compose(
    host: &mut dyn QuoteHost,
    session: String,
    quote: String,
    marks: Vec<Mark>,
    anchor: Option<ThreadAnchor>,
    tx: &mut Tx,
) {
    let existing = host
        .quotes()
        .ask
        .threads
        .get(&session)
        .and_then(|list| list.iter().rev().find(|t| !marks.is_empty() && t.marks == marks).map(|t| t.id));
    if let Some(id) = existing {
        open_thread(host, &session, id, tx);
        return;
    }
    let mut draft = TextEdit::new("");
    draft.focused = true;
    let ask = &mut host.quotes_mut().ask;
    let key = session.clone();
    ask.open.insert(session, Mode::Compose(Box::new(Compose { session: key, quote, marks, anchor, draft })));
    ask.drag = BoxDrag::Idle;
    if !session_view::style::touch_controls() {
        host.set_composer_focused(false);
    }
    tx.instant();
}

pub(crate) fn open_thread(host: &mut dyn QuoteHost, session: &str, id: u64, tx: &mut Tx) {
    let Some((prefill, quote)) = host.quotes().ask.thread(session, id).map(|t| match &t.status {
        Status::Failed { question, quote, .. } => (question.clone(), quote.clone()),
        _ => (String::new(), None),
    }) else {
        return;
    };
    let mut draft = TextEdit::new(&prefill);
    draft.focused = true;
    {
        let q = host.quotes_mut();
        q.selection = None;
        *q.placed.borrow_mut() = None;
        q.step(quote_machine::Event::Reset, tx);
        q.ask.open.insert(
            session.to_owned(),
            Mode::Chat(Box::new(Chat {
                session: session.to_owned(),
                thread: id,
                draft,
                selection: None,
                follow_quote: quote,
                scroll: Rc::new(Cell::new(None)),
            })),
        );
        q.ask.drag = BoxDrag::Idle;
    }
    tx.clear_text_selection();
    tx.scroll_to_y(format!("ask-chat-scroll-{id}"), 0.0);
    if !session_view::style::touch_controls() {
        host.set_composer_focused(false);
    }
    tx.instant();
}

pub fn close(host: &mut dyn QuoteHost, tx: &mut Tx) {
    let Some(session) = host.quote_session().map(str::to_owned) else { return };
    let ask = &mut host.quotes_mut().ask;
    ask.open.remove(&session);
    ask.drag = BoxDrag::Idle;
    ask.box_rect.set([0.0; 4]);
    ask.box_local.set([0.0; 4]);
    if !session_view::style::touch_controls() {
        host.set_composer_focused(true);
    }
    tx.instant();
}

/// A press anywhere in the window: a primary click on a highlighted ask passage reopens its
/// thread while the ask surface is closed (or showing another thread).
pub fn on_any_press(host: &mut dyn QuoteHost, button: rune::PointerButton, at: rune::PointerEvent, tx: &mut Tx) -> bool {
    if button != rune::PointerButton::Primary {
        return false;
    }
    let Some(session) = host.quote_session().map(str::to_owned) else { return false };
    let id = {
        let q = host.quotes();
        if q.offered() || matches!(q.ask.open.get(&session), Some(Mode::Compose(_))) {
            return false;
        }
        let r = q.ask.box_rect.get();
        let (x, y) = (at.window_x, at.window_y);
        if r[2] > 0.0 && r[3] > 0.0 && x >= r[0] && y >= r[1] && x <= r[0] + r[2] && y <= r[1] + r[3] {
            return false;
        }
        let hit = {
            let hits = q.ask.hits.borrow();
            hits.iter()
                .rev()
                .find(|(_, rects)| rects.iter().any(|b| x >= b[0] && y >= b[1] && x <= b[0] + b[2] && y <= b[1] + b[3]))
                .map(|(id, _)| *id)
        };
        let Some(id) = hit else { return false };
        if matches!(q.ask.open.get(&session), Some(Mode::Chat(c)) if c.thread == id) {
            return false;
        }
        id
    };
    open_thread(host, &session, id, tx);
    true
}

/// Each frame: storage load/flush and in-flight answer landings. Open surfaces stay per session
/// across tab/session switches until closed or the app exits.
pub fn poll(host: &mut dyn QuoteHost, _now: f64, tx: &mut Tx) -> bool {
    let mut changed = saved::poll(host);
    let pending: Vec<(String, u64, Attempt)> = host
        .quotes()
        .ask
        .threads
        .iter()
        .flat_map(|(sid, list)| {
            list.iter().filter_map(move |t| match &t.status {
                Status::Waiting { attempt, .. } => Some((sid.clone(), t.id, *attempt)),
                _ => None,
            })
        })
        .collect();
    for (session, thread_id, attempt) in pending {
        let reply = host.quotes_mut().ask.requests.get_mut(&thread_id).and_then(|l| l.take());
        let Some(reply) = reply else { continue };
        if reply.attempt != attempt || reply.thread != thread_id {
            continue;
        }
        apply_reply(host, &session, thread_id, reply.child, reply.result, tx);
        tx.instant();
        changed = true;
    }
    changed |= saved::poll(host);
    changed
}

fn apply_reply(host: &mut dyn QuoteHost, session: &str, thread_id: u64, child: Option<String>, result: Result<String, String>, tx: &mut Tx) {
    let ask = &mut host.quotes_mut().ask;
    let Some(t) = ask.thread_mut(session, thread_id) else { return };
    let Status::Waiting { question, quote, .. } = &t.status else { return };
    let (question, quote) = (question.clone(), quote.clone());
    let mut session_changed = false;
    if let Some(child) = child
        && t.session_id.as_deref() != Some(child.as_str())
    {
        t.session_id = Some(child);
        session_changed = true;
    }
    match result {
        Ok(text) => {
            let first = t.messages.is_empty();
            t.messages.push(Message { role: Role::User, text: question, quote });
            t.messages.push(Message { role: Role::Assistant, text, quote: None });
            t.status = Status::Ready;
            ask.saved.touch(session);
            if first {
                tx.scroll_to_y(format!("ask-chat-scroll-{thread_id}"), 0.0);
            }
        }
        Err(error) => {
            t.status = Status::Failed { error, question: question.clone(), quote: quote.clone() };
            if let Some(chat) = ask.chat_mut(session)
                && chat.thread == thread_id
            {
                if chat.draft.text.trim().is_empty() {
                    chat.draft = TextEdit::new(&question);
                    chat.draft.focused = true;
                }
                if chat.follow_quote.is_none() {
                    chat.follow_quote = quote;
                }
            }
        }
    }
    if session_changed {
        ask.saved.touch(session);
    }
}

/// Enter or a send click: creates a thread from compose, or sends a follow-up in the open thread.
pub(crate) fn submit(host: &mut dyn QuoteHost, tx: &mut Tx) -> bool {
    let Some(session) = host.quote_session().map(str::to_owned) else { return false };
    enum Send {
        None,
        Compose { quote: String, marks: Vec<Mark>, anchor: Option<ThreadAnchor>, question: String },
        Chat { id: u64, question: String, follow_quote: Option<String> },
    }
    let send = match host.quotes().ask.open.get(&session) {
        Some(Mode::Compose(c)) => {
            let question = c.draft.text.trim().to_owned();
            if question.is_empty() {
                Send::None
            } else {
                Send::Compose { quote: c.quote.clone(), marks: c.marks.clone(), anchor: c.anchor.clone(), question }
            }
        }
        Some(Mode::Chat(c)) => {
            let question = c.draft.text.trim().to_owned();
            if question.is_empty() {
                Send::None
            } else {
                Send::Chat { id: c.thread, question, follow_quote: c.follow_quote.clone().filter(|q| !q.trim().is_empty()) }
            }
        }
        _ => Send::None,
    };
    match send {
        Send::None => false,
        Send::Compose { quote, marks, anchor, question } => start_new(host, session, quote, marks, anchor, question, tx),
        Send::Chat { id, question, follow_quote } => {
            let Some(t) = host.quotes().ask.thread(&session, id) else { return false };
            if t.waiting() {
                return false;
            }
            let (quote, history, child) = (t.quote.clone(), t.messages.clone(), t.session_id.clone());
            let attempt = host.quotes_mut().ask.seq.next();
            {
                let ask = &mut host.quotes_mut().ask;
                let Some(t) = ask.thread_mut(&session, id) else { return false };
                t.status = Status::Waiting { attempt, question: question.clone(), quote: follow_quote.clone() };
                if let Some(chat) = ask.chat_mut(&session) {
                    chat.draft = TextEdit::new("");
                    chat.draft.focused = true;
                    chat.selection = None;
                    chat.follow_quote = None;
                }
            }
            let prompt = build_prompt(&quote, &history, &question, child.is_some(), follow_quote.as_deref());
            let title = ask_title(&quote);
            let model = host.quote_model();
            run_ask(host, id, attempt, &session, child, prompt, title, model);
            tx.scroll_to_bottom(format!("ask-chat-scroll-{id}"));
            tx.instant();
            true
        }
    }
}

fn start_new(
    host: &mut dyn QuoteHost,
    session: String,
    quote: String,
    marks: Vec<Mark>,
    anchor: Option<ThreadAnchor>,
    question: String,
    tx: &mut Tx,
) -> bool {
    let attempt = host.quotes_mut().ask.seq.next();
    let prompt = build_prompt(&quote, &[], &question, false, None);
    let title = ask_title(&quote);
    let created = host.now_ms();
    let mut draft = TextEdit::new("");
    draft.focused = true;
    let id = {
        let ask = &mut host.quotes_mut().ask;
        ask.next_id += 1;
        let id = ask.next_id;
        ask.threads.entry(session.clone()).or_default().push(Thread {
            id,
            quote,
            marks,
            anchor,
            messages: Vec::new(),
            status: Status::Waiting { attempt, question, quote: None },
            layout: Layout::default(),
            created,
            session_id: None,
        });
        ask.saved.touch(&session);
        ask.open.insert(
            session.clone(),
            Mode::Chat(Box::new(Chat {
                session: session.clone(),
                thread: id,
                draft,
                selection: None,
                follow_quote: None,
                scroll: Rc::new(Cell::new(None)),
            })),
        );
        ask.drag = BoxDrag::Idle;
        id
    };
    let model = host.quote_model();
    run_ask(host, id, attempt, &session, None, prompt, title, model);
    if !session_view::style::touch_controls() {
        host.set_composer_focused(false);
    }
    tx.instant();
    true
}

fn run_ask(
    host: &mut dyn QuoteHost,
    thread_id: u64,
    attempt: Attempt,
    parent: &str,
    child: Option<String>,
    prompt: String,
    title: String,
    model: Option<opencode_kit::model::ModelRef>,
) {
    let server = host.live_server();
    let parent = parent.to_owned();
    let waker = host.quotes().ask.waker.clone();
    let latest = host
        .quotes_mut()
        .ask
        .requests
        .entry(thread_id)
        .or_insert_with(|| waker.map_or_else(rune::Latest::default, rune::Latest::new));
    latest.request((thread_id, attempt), move |(thread, attempt)| {
        let mut child = child;
        let result = match server {
            Some(server) => {
                let id = match child.clone() {
                    Some(id) => Some(id),
                    None => match server.create_ask_session(&parent, &title, model.as_ref()) {
                        Ok(id) => {
                            child = Some(id.clone());
                            Some(id)
                        }
                        Err(e) => return Reply { attempt, thread, child: None, result: Err(e.to_string()) },
                    },
                };
                match id {
                    Some(id) => server.run_ask_turn(&id, &prompt, model.as_ref()).map_err(|e| e.to_string()),
                    None => Err("No mini agent session.".to_owned()),
                }
            }
            None => Err("Not connected to a server.".to_owned()),
        };
        Reply { attempt, thread, child, result }
    });
}

fn ask_title(quote: &str) -> String {
    let line = quote.lines().next().unwrap_or("").trim();
    let mut snippet = String::new();
    for (i, ch) in line.chars().enumerate() {
        if i >= 60 {
            snippet.push('…');
            break;
        }
        snippet.push(ch);
    }
    if snippet.is_empty() { "Ask".to_owned() } else { format!("Ask: {snippet}") }
}

/// The prompt handed to a thread's hidden agent session: the quoted passage, its parent
/// conversation context (loaded by the server from `metadata.sidechat`), tool/agent-messaging
/// permission, and the new question. A thread migrated from the old transient-generation design
/// carries its stored mini-thread history until its first child session is created.
pub(crate) fn build_prompt(quote: &str, history: &[Message], question: &str, has_child: bool, follow_quote: Option<&str>) -> String {
    let mut out = String::with_capacity(quote.len() + question.len() + 320);
    out.push_str("You are a mini Ask agent answering a question about the quoted passage below. The parent conversation is available above as context; use it when relevant. You may use tools, including agent_lookup and agent_message, to communicate with other agents when needed. Reply concisely in Markdown.\n\nQuoted passage:\n");
    for line in quote.split('\n') {
        out.push_str("> ");
        out.push_str(line);
        out.push('\n');
    }
    if !has_child && !history.is_empty() {
        let mut start = history.len();
        let mut used = 0usize;
        for (i, m) in history.iter().enumerate().rev() {
            let len = m.text.len().saturating_add(12);
            if used > 0 && used.saturating_add(len) > MAX_HISTORY_CHARS {
                break;
            }
            used = used.saturating_add(len);
            start = i;
        }
        out.push_str("\nEarlier in this mini thread:\n");
        for m in &history[start..] {
            out.push_str(match m.role {
                Role::User => "User: ",
                Role::Assistant => "Assistant: ",
            });
            out.push_str(m.text.trim());
            if let Some(q) = &m.quote {
                out.push_str("\nQuoted excerpt:\n");
                for line in q.split('\n') {
                    out.push_str("> ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out.push_str("\n\n");
        }
    }
    if let Some(q) = follow_quote.filter(|q| !q.trim().is_empty()) {
        out.push_str("\nQuoted from this mini thread (the user selected this excerpt to ask about):\n");
        for line in q.split('\n') {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("\nQuestion:\n");
    out.push_str(question.trim());
    out
}
