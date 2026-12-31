//! Each session's ask threads, kept in the app's database (`opencode.asks`, one row per session)
//! so highlights and their mini chats come back after a restart. Written behind when a session's
//! list changes, never per keystroke; read once after the storage opens, off the UI thread.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::super::QuoteHost;
use super::{Layout, Mark, Message, Role, Status, Thread, ThreadAnchor};

pub const NAMESPACE: &str = "opencode.asks";
pub const KEY_PREFIX: &str = "asks:";

pub fn key(session: &str) -> String {
    [KEY_PREFIX, session].concat()
}

/// What's kept of the sessions' ask threads.
#[derive(Default)]
pub struct Saved {
    /// Sessions whose list changed since it was written.
    dirty: HashSet<String>,
    phase: Phase,
}

type LoadedAsks = Vec<(String, Vec<Thread>)>;
type SavedSlot = Arc<Mutex<Option<LoadedAsks>>>;

#[derive(Default)]
enum Phase {
    /// Nothing read yet.
    #[default]
    Unread,
    /// The rows are being read on the storage thread.
    Reading(SavedSlot),
    /// The stored lists are in.
    Read,
}

impl Saved {
    pub(super) fn estimated_bytes(&self) -> usize {
        let dirty_b = self
            .dirty
            .capacity()
            .saturating_mul(std::mem::size_of::<String>() + 1)
            .saturating_add(self.dirty.iter().fold(0usize, |a, s| a.saturating_add(s.capacity())));
        let phase_b = match &self.phase {
            Phase::Reading(slot) => slot
                .try_lock()
                .ok()
                .and_then(|g| g.as_ref().map(|rows| rows.capacity().saturating_mul(std::mem::size_of::<(String, Vec<Thread>)>())))
                .unwrap_or(0),
            Phase::Unread | Phase::Read => 0,
        };
        dirty_b.saturating_add(phase_b)
    }

    /// Session `sid`'s list changed.
    pub fn touch(&mut self, sid: &str) {
        self.dirty.insert(sid.to_owned());
    }
}

fn num_f32(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
}

fn anchor(v: &Value) -> Option<ThreadAnchor> {
    let path = v.get("path")?.as_str()?.to_owned();
    let rects = v
        .get("rects")?
        .as_array()?
        .iter()
        .filter_map(|r| {
            let a = r.as_array()?;
            Some([num_f32(a.first()?)?, num_f32(a.get(1)?)?, num_f32(a.get(2)?)?, num_f32(a.get(3)?)?])
        })
        .collect();
    Some(ThreadAnchor {
        path,
        rects,
        short: v.get("short").and_then(Value::as_bool).unwrap_or(false),
        backward: v.get("backward").and_then(Value::as_bool).unwrap_or(false),
        panel: v.get("panel").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn encode_layout(l: &Layout) -> Value {
    json!({
        "width": l.width,
        "height": l.height,
        "pos": l.pos,
    })
}

fn decode_layout(v: &Value) -> Layout {
    let pos = v.get("pos").and_then(Value::as_array).and_then(|a| {
        let x = num_f32(a.first()?)?;
        let y = num_f32(a.get(1)?)?;
        Some([x, y])
    });
    Layout { width: v.get("width").and_then(num_f32), height: v.get("height").and_then(num_f32), pos }
}

pub fn encode(list: &[Thread]) -> Value {
    let threads: Vec<Value> = list
        .iter()
        .map(|t| {
            let marks: Vec<Value> = t
                .marks
                .iter()
                .map(|m| json!({ "path": m.path, "start": m.start, "end": m.end, "text": m.text }))
                .collect();
            let messages: Vec<Value> = t.messages.iter().map(|m| json!({ "role": m.role.as_str(), "text": m.text, "quote": m.quote })).collect();
            json!({
                "id": t.id,
                "quote": t.quote,
                "marks": marks,
                "anchor": t.anchor.as_ref().map(|a| json!({
                    "path": a.path,
                    "rects": a.rects,
                    "short": a.short,
                    "backward": a.backward,
                    "panel": a.panel,
                })),
                "messages": messages,
                "layout": encode_layout(&t.layout),
                "created": t.created,
                "session": t.session_id,
            })
        })
        .collect();
    json!({ "threads": threads })
}

pub fn decode(v: &Value) -> Vec<Thread> {
    let Some(rows) = v.get("threads").and_then(Value::as_array) else { return Vec::new() };
    let mut list: Vec<Thread> = rows
        .iter()
        .filter_map(|t| {
            let id = t.get("id")?.as_u64()?;
            let quote = t.get("quote")?.as_str()?.to_owned();
            let marks = t
                .get("marks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    Some(Mark {
                        path: m.get("path")?.as_str()?.to_owned(),
                        start: m.get("start")?.as_u64()? as usize,
                        end: m.get("end")?.as_u64()? as usize,
                        text: m.get("text")?.as_str()?.to_owned(),
                    })
                })
                .collect();
            let messages = t
                .get("messages")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    Some(Message {
                        role: Role::parse(m.get("role")?.as_str()?)?,
                        text: m.get("text")?.as_str()?.to_owned(),
                        quote: m.get("quote").and_then(Value::as_str).filter(|q| !q.trim().is_empty()).map(str::to_owned),
                    })
                })
                .collect();
            let layout = t.get("layout").map(decode_layout).unwrap_or_default();
            Some(Thread {
                id,
                quote,
                marks,
                anchor: t.get("anchor").and_then(anchor),
                messages,
                status: Status::Ready,
                layout,
                created: t.get("created").and_then(Value::as_i64).unwrap_or(0),
                session_id: t.get("session").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
            })
        })
        .collect();
    list.sort_by_key(|t| t.created.max(t.id as i64));
    list
}

/// Every poll of a window that keeps state: the stored lists are read once, and lists that
/// changed are written. True when stored threads came in.
pub fn poll(host: &mut dyn QuoteHost) -> bool {
    let mut landed = false;
    enum Action {
        None,
        StartRead,
        Land(LoadedAsks),
    }
    let action = match &host.quotes().ask.saved.phase {
        Phase::Unread if host.ask_storage_ready() => Action::StartRead,
        Phase::Reading(slot) => {
            let got = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            match got {
                Some(lists) => Action::Land(lists),
                None => Action::None,
            }
        }
        _ => Action::None,
    };
    match action {
        Action::StartRead => {
            let slot: SavedSlot = Arc::default();
            let (out, wake) = (Arc::clone(&slot), host.waker());
            host.load_saved_asks(
                NAMESPACE,
                Box::new(move |rows| {
                    let lists = rows
                        .into_iter()
                        .filter_map(|(k, v)| Some((k.strip_prefix(KEY_PREFIX)?.to_owned(), decode(&serde_json::from_str(&v).ok()?))))
                        .collect();
                    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(lists);
                    if let Some(w) = wake {
                        w();
                    }
                }),
            );
            host.quotes_mut().ask.saved.phase = Phase::Reading(slot);
        }
        Action::Land(lists) => {
            let ask = &mut host.quotes_mut().ask;
            for (sid, loaded) in lists {
                let list = ask.threads.entry(sid).or_default();
                for mut t in loaded {
                    if ask.next_id < t.id {
                        ask.next_id = t.id;
                    }
                    if list.iter().any(|x| x.id == t.id) {
                        ask.next_id = ask.next_id.saturating_add(1);
                        t.id = ask.next_id;
                    }
                    list.push(t);
                }
                list.sort_by_key(|t| t.created.max(t.id as i64));
            }
            ask.saved.phase = Phase::Read;
            landed = true;
        }
        Action::None => {}
    }
    let should_flush = matches!(host.quotes().ask.saved.phase, Phase::Read) && !host.quotes().ask.saved.dirty.is_empty();
    if should_flush {
        let writes: Vec<(String, Option<Value>)> = {
            let ask = &mut host.quotes_mut().ask;
            std::mem::take(&mut ask.saved.dirty)
                .into_iter()
                .map(|sid| {
                    let payload = ask.threads.get(&sid).filter(|l| !l.is_empty()).map(|l| encode(l));
                    (sid, payload)
                })
                .collect()
        };
        for (sid, payload) in writes {
            match payload {
                Some(val) => host.save_asks_json(NAMESPACE, &key(&sid), &val),
                None => host.delete_saved_asks(NAMESPACE, &key(&sid)),
            }
        }
    }
    landed
}
