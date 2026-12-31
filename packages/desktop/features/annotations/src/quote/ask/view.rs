//! The floating Ask surface: the initial question card beside a selection (`ask-compose`) and the
//! thread's mini chat box (`ask-chat`): draggable header, close button, scrollable quoted passage
//! and replies, follow-up field, width/corner resize handles.

use std::cell::Cell;
use std::rc::Rc;

use rune::{Anim, Cx, Drag, El, Phase, ScrollPos, SelectionChange, Spring, TextEdit, TextStyle, Transition, Tx, col, el, icon, row, text};
use rune_kit::Markdown;
use rune_theme_opencode::icons as ic;
use session_view::composer::composer_fill;
use session_view::palette::{Elevate as _, Pal};
use session_view::user_parts::OUTLINE_QUOTE;

use super::super::QuoteHost;
use super::super::editor::{compact_field_scroller, compact_input_field, preview_bar};
use super::layout::{self, CHAT_MAX_H, CHAT_MIN_H, CHAT_MIN_W, CHAT_W, COMPOSE_W, GAP};
use super::{Asks, BoxDrag, Chat, Compose, Message, Mode, Role, ScrollMemo, Status, Thread, close, submit};

/// 13 at 440 on the 20 pt compact line (`line-comment-v2-textarea`).
const FIELD: TextStyle = TextStyle::new(13.0, 440.0).lh(20.0).tracking(-0.04);
const TITLE: TextStyle = TextStyle::new(13.0, 530.0).lh(18.0).tracking(-0.04);
const BODY: TextStyle = TextStyle::new(13.0, 440.0).lh(20.0).tracking(-0.02);
const SMALL: TextStyle = TextStyle::new(12.0, 440.0).lh(16.0);
const MUTED: TextStyle = TextStyle::new(12.0, 440.0).lh(18.0);

fn on_edit_draft(host: &mut dyn QuoteHost) -> &mut TextEdit {
    let Some(session) = host.quote_session().map(str::to_owned) else {
        return &mut host.quotes_mut().ask.spare;
    };
    let ask = &mut host.quotes_mut().ask;
    let Asks { open, spare, .. } = ask;
    match open.get_mut(&session) {
        Some(Mode::Compose(c)) => &mut c.draft,
        Some(Mode::Chat(c)) => &mut c.draft,
        _ => spare,
    }
}

fn on_input_change(host: &mut dyn QuoteHost, _tx: &mut Tx) {
    let Some(session) = host.quote_session().map(str::to_owned) else { return };
    let ask = &mut host.quotes_mut().ask;
    let Some(Mode::Chat(c)) = ask.open.get(&session) else { return };
    let id = c.thread;
    if let Some(t) = ask.thread_mut(&session, id)
        && matches!(t.status, Status::Failed { .. })
    {
        t.status = Status::Ready;
    }
}

fn send_button<H: QuoteHost + 'static>(
    p: &Pal,
    key: &'static str,
    enabled: bool,
    on: impl Fn(&mut H, &mut Tx) + 'static,
) -> El {
    let ink = session_view::composer::submit_ink(p, p.layer1, enabled);
    let label = opencode_i18n::t!("rune.ask.send");
    let b = session_view::composer::submit_button(p, enabled)
        .key(key)
        .size(24.0, 24.0)
        .radius(6.0)
        .label_static(label)
        .help(label)
        .child(icon(&ic::ARROW_UP, 16.0).color(ink));
    if enabled {
        b.on_press(on)
    } else {
        b
    }
}

fn field_element<H: QuoteHost + 'static>(
    host: &H,
    p: &Pal,
    draft: &TextEdit,
    key: &'static str,
    placeholder: &'static str,
) -> El {
    compact_input_field(draft, FIELD, key, opencode_i18n::t!("rune.ask.send"), placeholder, 20.0, host.spellcheck(), p)
        .on_edit(|s: &mut H| on_edit_draft(s))
        .on_input_change(|s: &mut H, tx: &mut Tx| on_input_change(s, tx))
        .on_submit(|s: &mut H, tx: &mut Tx| {
            if !tx.key_repeat() {
                submit(s, tx);
            }
        })
        .on_escape(|s: &mut H, tx: &mut Tx| close(s, tx))
}

/// The one open ask surface, if any, and this frame's highlight hit boxes.
pub fn view<H: QuoteHost + 'static>(s: &H, p: &Pal, cx: &mut Cx<H>) -> Option<El> {
    let active = s.quote_session().map(str::to_owned);
    let mut hits: Vec<(u64, Vec<[f32; 4]>)> = Vec::new();
    if let Some(session) = active.as_deref()
        && let Some(list) = s.quotes().ask.threads.get(session)
    {
        for t in list {
            if t.marks.is_empty() {
                continue;
            }
            let Some(a) = &t.anchor else { continue };
            let Some(o) = cx.window_layout(&a.path) else { continue };
            let rects: Vec<[f32; 4]> = a
                .rects
                .iter()
                .map(|r| [o[0] + r[0], o[1] + r[1], r[2], r[3]])
                .filter(|r| r[2] > 0.0 && r[3] > 0.0)
                .collect();
            if !rects.is_empty() {
                hits.push((t.id, rects));
            }
        }
    }
    *s.quotes().ask.hits.borrow_mut() = hits;
    let Some(session) = active.as_deref() else {
        s.quotes().ask.box_rect.set([0.0; 4]);
        s.quotes().ask.box_local.set([0.0; 4]);
        return None;
    };
    match s.quotes().ask.open.get(session) {
        Some(Mode::Compose(c)) if c.session == session => compose_view::<H>(s, p, cx, c),
        Some(Mode::Chat(c)) if c.session == session => {
            let Some(t) = s.quotes().ask.thread(session, c.thread) else {
                s.quotes().ask.box_rect.set([0.0; 4]);
                s.quotes().ask.box_local.set([0.0; 4]);
                return None;
            };
            chat_view::<H>(s, p, cx, c, t)
        }
        _ => {
            s.quotes().ask.box_rect.set([0.0; 4]);
            s.quotes().ask.box_local.set([0.0; 4]);
            None
        }
    }
}

fn compose_view<H: QuoteHost + 'static>(s: &H, p: &Pal, cx: &mut Cx<H>, c: &Compose) -> Option<El> {
    let m = layout::measure(cx, s.narrow(), &c.session, c.anchor.as_ref());
    let width = COMPOSE_W.min((m.vw - GAP * 2.0).max(220.0));
    let measured = cx.layout_size("ask-compose").map(|[_, h]| h).filter(|h| *h > 0.0);
    let height = measured.unwrap_or(0.0);
    let place_h = height.max(1.0);
    let fit = m.anchor_rects.as_ref().and_then(|rects| layout::anchor_fit(m.band, rects));
    let x = layout::clamp_x(m.band, width, fit.as_ref().map(|f| f.center_x));
    let top = match &fit {
        Some(f) => layout::beside_anchor(
            m.band,
            place_h,
            f,
            c.anchor.as_ref().is_some_and(|a| a.short),
            c.anchor.as_ref().is_some_and(|a| a.backward),
        ),
        None => layout::clamp_y(m.band, place_h, m.band[1] + m.band[3] - GAP - place_h),
    };
    s.quotes().ask.box_rect.set([x + m.origin[0], top + m.origin[1], width, height]);
    s.quotes().ask.box_local.set([x, top, width, height]);

    let preview = preview_bar(
        p,
        "ask-compose-preview",
        text(c.quote.clone())
            .key("quote")
            .font(FIELD)
            .color(p.muted)
            .wrap()
            .wrap_anywhere()
            .max_lines(4)
            .dir(rune::Direction::Auto)
            .selectable(true)
            .selection_color(p.timeline_selection)
            .pl(12.0)
            .shrink()
            .min_w(0.0)
            .grow(1.0),
    );
    let field = field_element::<H>(s, p, &c.draft, "ask-compose-field", opencode_i18n::t!("rune.ask.placeholder"));
    let input = compact_field_scroller::<H>(p, "ask-compose-field-scroll", 20.0, true, field);
    let send = send_button::<H>(
        p,
        "ask-compose-send",
        !c.draft.text.trim().is_empty(),
        |s: &mut H, tx: &mut Tx| {
            submit(s, tx);
        },
    );
    let input_row = row()
        .key("ask-compose-input")
        .w_full()
        .gap(8.0)
        .items_end()
        .min_h(20.0)
        .child(col().key("ask-compose-field-col").grow(1.0).shrink().min_w(0.0).child(input))
        .child(send);
    Some(
        col()
            .key("ask-compose")
            .absolute(x, top)
            .unmirrored()
            .paint_contained_self()
            .w(width)
            .padding(12.0)
            .gap(10.0)
            .radius(8.0)
            .fill(p.layer1)
            .elevate(p.floating)
            .clip_soft(0.0)
            .opacity(if measured.is_some() { 1.0 } else { 0.0 })
            .opacity_motion(Anim::INSTANT)
            .transition(Transition::none())
            .motion(Spring::NONE)
            .preserve_focus_on_press(true)
            .child(preview)
            .child(input_row),
    )
}

fn chat_view<H: QuoteHost + 'static>(s: &H, p: &Pal, cx: &mut Cx<H>, chat: &Chat, thread: &Thread) -> Option<El> {
    let m = layout::measure(cx, s.narrow(), &chat.session, thread.anchor.as_ref());
    let max_w = (m.vw - GAP * 2.0).max(220.0);
    let lo_w = CHAT_MIN_W.min(max_w);
    let width = thread.layout.width.unwrap_or(CHAT_W).clamp(lo_w, max_w);
    let band_h = m.band[3].max(0.0);
    let max_h = (band_h - GAP * 2.0).max(140.0).min(CHAT_MAX_H);
    let lo_h = CHAT_MIN_H.min(max_h);
    let default_h = (band_h - GAP * 2.0).clamp(220.0, 380.0);
    let height = thread.layout.height.unwrap_or(default_h).clamp(lo_h, max_h.max(lo_h));
    let fit = m.anchor_rects.as_ref().and_then(|rects| layout::anchor_fit(m.band, rects));
    let default_pos = match &fit {
        Some(f) => [
            layout::clamp_x(m.band, width, Some(f.center_x)),
            layout::beside_anchor(
                m.band,
                height,
                f,
                thread.anchor.as_ref().is_some_and(|a| a.short),
                thread.anchor.as_ref().is_some_and(|a| a.backward),
            ),
        ],
        None => [
            layout::clamp_x(m.band, width, None),
            layout::clamp_y(m.band, height, m.band[1] + (m.band[3] - height) * 0.5),
        ],
    };
    let pos = thread.layout.pos.map_or(default_pos, |p| layout::clamp_pos(m.band, p, width, height));
    s.quotes().ask.box_rect.set([pos[0] + m.origin[0], pos[1] + m.origin[1], width, height]);
    s.quotes().ask.box_local.set([pos[0], pos[1], width, height]);

    let drag_area = row()
        .key("ask-chat-drag")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .gap(8.0)
        .child(icon(&ic::HELP, 14.0).color(p.muted))
        .child(text(opencode_i18n::t!("rune.ask.title")).font(TITLE).color(p.text).truncate().shrink().min_w(0.0))
        .on_drag(|s: &mut H, d: &mut Drag, tx: &mut Tx| drag_move(s, d, tx));
    let close_label = opencode_i18n::t!("rune.ask.close");
    let close_button = el()
        .key("ask-chat-close")
        .role("button")
        .label_static(close_label)
        .help(close_label)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .hover(p.hover)
        .press(p.pressed)
        .child(icon(&ic::CLOSE, 16.0).color(p.icon_muted))
        .on_press(|s: &mut H, tx: &mut Tx| close(s, tx));
    let header = row()
        .key("ask-chat-header")
        .w_full()
        .h(38.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .shrink()
        .child(drag_area)
        .child(close_button);

    let inner_w = (width - 24.0).max(120.0);
    let style = session_view::style::markdown_style(p, p.text, inner_w);
    let mut content: Vec<El> = Vec::new();
    content.push(preview_bar(
        p,
        "ask-chat-quote",
        text(thread.quote.clone())
            .key("quote")
            .font(FIELD)
            .color(p.muted)
            .wrap()
            .wrap_anywhere()
            .dir(rune::Direction::Auto)
            .selectable(true)
            .selection_color(p.timeline_selection)
            .pl(10.0)
            .shrink()
            .min_w(0.0)
            .grow(1.0),
    ));
    for (i, m) in thread.messages.iter().enumerate() {
        content.push(message_row::<H>(p, thread.id, i, m, inner_w, &style));
    }
    match &thread.status {
        Status::Waiting { question, quote, .. } => {
            content.push(user_bubble(p, thread.id, "pending", question, quote.as_deref(), inner_w));
            content.push(
                row()
                    .key("ask-chat-thinking")
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(rune_kit::Loader::new().size(14.0).build(&session_view::palette::kit(p)))
                    .child(text(opencode_i18n::t!("rune.ask.thinking")).font(MUTED).color(p.muted)),
            );
        }
        Status::Failed { error, .. } => {
            let mut alert = col()
                .key("ask-chat-failed")
                .role("alert")
                .w_full()
                .gap(2.0)
                .child(text(opencode_i18n::t!("rune.ask.failed")).font(SMALL).color(p.danger).wrap());
            if !error.trim().is_empty() && error != opencode_i18n::t!("rune.ask.failed") {
                alert = alert.child(text(error.clone()).font(MUTED).color(p.faint).wrap().wrap_anywhere());
            }
            content.push(alert);
        }
        Status::Ready => {}
    }
    let content_col = col()
        .key(format!("ask-chat-content-{}", thread.id))
        .w_full()
        .px(12.0)
        .py(12.0)
        .gap(10.0)
        .selection_group(true)
        .on_selection_change({
            let thread_id = thread.id;
            move |s: &mut H, change: &SelectionChange, tx: &mut Tx| on_chat_selection(s, thread_id, change, tx)
        })
        .children(content);
    let scroll_key = format!("ask-chat-scroll-{}", thread.id);
    let restore = chat.scroll.get().filter(|memo| !memo.at_bottom);
    let mount_key = scroll_key.clone();
    let last_scroll = Rc::new(Cell::new(None::<ScrollMemo>));
    let seen = Rc::clone(&last_scroll);
    let memo = Rc::clone(&chat.scroll);
    let viewport = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_mount(move |_: &mut H, tx: &mut Tx| {
            if let Some(saved) = restore {
                tx.scroll_to_y(mount_key.clone(), saved.offset);
            }
            tx.live_only();
        })
        .on_scroll_offset(move |at: ScrollPos| {
            seen.set(Some(ScrollMemo {
                offset: at.offset[1],
                at_bottom: at.max[1] <= 0.0 || at.offset[1] >= at.max[1] - 0.5,
            }));
        })
        .on_unmount(move |_: &mut H, tx: &mut Tx| {
            if let Some(saved) = last_scroll.get() {
                memo.set(Some(saved));
            }
            tx.live_only();
        });
    let body = session_view::scroller::scroller(scroll_key)
        .stick_bottom()
        .bar(session_view::scroller::Bar::MenuScroll)
        .build::<H>(p, viewport, content_col);

    let waiting = thread.waiting();
    let field = field_element::<H>(s, p, &chat.draft, "ask-chat-field", opencode_i18n::t!("rune.ask.followUpPlaceholder"));
    let field_scroll = compact_field_scroller::<H>(p, "ask-chat-field-scroll", 20.0, true, field);
    let send = send_button::<H>(
        p,
        "ask-chat-send",
        !waiting && !chat.draft.text.trim().is_empty(),
        |s: &mut H, tx: &mut Tx| {
            submit(s, tx);
        },
    );
    let input_row = row()
        .key("ask-chat-input")
        .w_full()
        .gap(8.0)
        .items_end()
        .min_h(20.0)
        .child(col().key("ask-chat-field-col").grow(1.0).shrink().min_w(0.0).child(field_scroll))
        .child(send);
    let mut composer = col()
        .key("ask-chat-composer")
        .w_full()
        .shrink()
        .px(10.0)
        .pt(6.0)
        .pb(10.0)
        .gap(6.0);
    if let Some(q) = &chat.follow_quote {
        let remove_label = opencode_i18n::t!("rune.ask.removeQuote");
        let remove = el()
            .key("ask-chat-follow-quote-remove")
            .role("button")
            .label_static(remove_label)
            .help(remove_label)
            .size(20.0, 20.0)
            .radius(4.0)
            .center()
            .hover(p.hover)
            .press(p.pressed)
            .child(icon(&ic::CLOSE, 14.0).color(p.icon_muted))
            .on_press(|s: &mut H, tx: &mut Tx| clear_chat_follow_quote(s, tx));
        composer = composer.child(
            row()
                .key("ask-chat-follow-quote")
                .w_full()
                .gap(6.0)
                .child(el().key("rule").w(2.0).h_full().fill(p.layer3))
                .child(
                    text(q.clone())
                        .key("quote")
                        .font(MUTED)
                        .color(p.muted)
                        .wrap()
                        .wrap_anywhere()
                        .max_lines(4)
                        .dir(rune::Direction::Auto)
                        .shrink()
                        .min_w(0.0)
                        .grow(1.0),
                )
                .child(remove),
        );
    }
    composer = composer.child(input_row);

    let width_handle = el()
        .key("ask-chat-resize-width")
        .absolute((width - 8.0).max(0.0), 38.0)
        .w(8.0)
        .h((height - 38.0).max(0.0))
        .on_drag(|s: &mut H, d: &mut Drag, tx: &mut Tx| drag_resize_width(s, d, tx));
    let corner = el()
        .key("ask-chat-resize-corner")
        .absolute((width - 14.0).max(0.0), (height - 14.0).max(0.0))
        .size(12.0, 12.0)
        .children(grip_dots(p))
        .on_drag(|s: &mut H, d: &mut Drag, tx: &mut Tx| drag_resize_corner(s, d, tx));

    let selection_button = chat
        .selection
        .as_ref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|_| {
            let rects: Vec<[f32; 4]> = cx
                .selection_rects()
                .into_iter()
                .map(|r| [r[0] - m.origin[0] - pos[0], r[1] - m.origin[1] - pos[1], r[2], r[3]])
                .filter(|r| r[2] > 0.0 && r[3] > 0.0 && r[1] + r[3] > 38.0 && r[1] < height)
                .collect();
            let first = rects.first()?;
            let (mut left, mut right, mut top, mut bottom) = (first[0], first[0] + first[2], first[1], first[1] + first[3]);
            for r in &rects[1..] {
                left = left.min(r[0]);
                right = right.max(r[0] + r[2]);
                top = top.min(r[1]);
                bottom = bottom.max(r[1] + r[3]);
            }
            let btn_w = 76.0;
            let btn_h = 26.0;
            let gap = 6.0;
            let x = ((left + right) * 0.5 - btn_w * 0.5).clamp(8.0, (width - btn_w - 8.0).max(8.0));
            let above = top - btn_h - gap;
            let below = bottom + gap;
            let y = if above >= 42.0 {
                above
            } else if below + btn_h <= height - 8.0 {
                below
            } else {
                (height - btn_h - 8.0).max(42.0)
            };
            let label = opencode_i18n::t!("rune.ask.quote");
            Some(
                row()
                    .key("ask-chat-quote-selection")
                    .role("button")
                    .label_static(label)
                    .help(label)
                    .absolute(x, y)
                    .unmirrored()
                    .w(btn_w)
                    .h(btn_h)
                    .gap(5.0)
                    .justify_center()
                    .center_y()
                    .radius(6.0)
                    .fill(composer_fill(p))
                    .elevate(p.raised)
                    .keeps_text_selection()
                    .hover(p.hover)
                    .press(p.pressed)
                    .on_press(|s: &mut H, tx: &mut Tx| quote_chat_selection(s, tx))
                    .child(icon(&OUTLINE_QUOTE, 14.0).color(p.text))
                    .child(text(label).font(SMALL).color(p.text)),
            )
        });

    let mut root = col()
        .key("ask-chat")
        .absolute(pos[0], pos[1])
        .unmirrored()
        .paint_contained_self()
        .w(width)
        .h(height)
        .radius(10.0)
        .fill(p.layer1)
        .elevate(p.floating)
        .clip_soft(0.0)
        .preserve_focus_on_press(true)
        .child(header)
        .child(body)
        .child(composer)
        .child(width_handle)
        .child(corner);
    if let Some(button) = selection_button {
        root = root.child(button);
    }
    Some(root)
}

fn message_row<H: QuoteHost + 'static>(
    p: &Pal,
    thread_id: u64,
    index: usize,
    m: &Message,
    inner_w: f32,
    style: &rune_kit::MarkdownStyle,
) -> El {
    match m.role {
        Role::User => user_bubble(p, thread_id, &index.to_string(), &m.text, m.quote.as_deref(), inner_w),
        Role::Assistant => {
            let md = Markdown::new(m.text.clone())
                .key(format!("ask-reply-{thread_id}-{index}"))
                .selectable(true)
                .on_link_tx(|s: &mut H, url: &str, tx: &mut Tx| s.open_ask_link(url, tx))
                .render(style)
                .selection_group(false);
            col().key(format!("ask-answer-{thread_id}-{index}")).w_full().child(md)
        }
    }
}

fn user_bubble(p: &Pal, thread_id: u64, suffix: &str, body: &str, quote: Option<&str>, inner_w: f32) -> El {
    let mut bubble = col()
        .key("bubble")
        .max_w((inner_w * 0.86).max(120.0))
        .shrink()
        .px(10.0)
        .py(7.0)
        .gap(4.0)
        .radius(10.0)
        .fill(p.layer2);
    if let Some(q) = quote.filter(|q| !q.trim().is_empty()) {
        bubble = bubble.child(
            row()
                .key("quote")
                .w_full()
                .gap(6.0)
                .child(el().key("rule").w(2.0).h_full().fill(p.layer3))
                .child(
                    text(q.to_owned())
                        .key("quote-text")
                        .font(MUTED)
                        .color(p.muted)
                        .wrap()
                        .wrap_anywhere()
                        .max_lines(4)
                        .dir(rune::Direction::Auto)
                        .shrink()
                        .min_w(0.0)
                        .grow(1.0),
                ),
        );
    }
    bubble = bubble.child(
        text(body.to_owned())
            .font(BODY)
            .color(p.text)
            .wrap()
            .wrap_anywhere()
            .dir(rune::Direction::Auto)
            .selectable(true)
            .selection_color(p.timeline_selection),
    );
    row().key(format!("ask-row-{thread_id}-{suffix}")).w_full().justify_end().child(bubble)
}

fn on_chat_selection(host: &mut dyn QuoteHost, thread_id: u64, change: &SelectionChange, tx: &mut Tx) {
    let Some(session) = host.quote_session().map(str::to_owned) else { return };
    let text = if change.dragging() {
        None
    } else {
        change.selection().and_then(|sel| {
            let (text, truncated) = super::super::quote_text(sel.text());
            (!truncated && !text.is_empty()).then_some(text)
        })
    };
    let changed = {
        let ask = &mut host.quotes_mut().ask;
        let Some(chat) = ask.chat_mut(&session) else { return };
        if chat.thread != thread_id || chat.selection == text {
            return;
        }
        chat.selection = text;
        true
    };
    if changed {
        tx.instant();
    }
}

fn quote_chat_selection(host: &mut dyn QuoteHost, tx: &mut Tx) {
    let Some(session) = host.quote_session().map(str::to_owned) else { return };
    {
        let ask = &mut host.quotes_mut().ask;
        let Some(chat) = ask.chat_mut(&session) else { return };
        let Some(selected) = chat.selection.take() else { return };
        chat.follow_quote = Some(selected);
        chat.draft.focused = true;
    }
    tx.clear_text_selection();
    if !session_view::style::touch_controls() {
        host.set_composer_focused(false);
    }
    tx.instant();
}

fn clear_chat_follow_quote(host: &mut dyn QuoteHost, tx: &mut Tx) {
    let Some(session) = host.quote_session().map(str::to_owned) else { return };
    let ask = &mut host.quotes_mut().ask;
    let Some(chat) = ask.chat_mut(&session) else { return };
    if chat.follow_quote.take().is_some() {
        tx.instant();
    }
}

fn grip_dots(p: &Pal) -> Vec<El> {
    let c = p.icon_muted;
    let dot = |x: f32, y: f32| el().absolute(x, y).size(1.5, 1.5).fill(c);
    vec![dot(8.5, 2.5), dot(6.5, 4.5), dot(4.5, 6.5), dot(2.5, 8.5), dot(8.5, 6.5), dot(6.5, 8.5)]
}

fn chat_ids(host: &dyn QuoteHost) -> Option<(String, u64)> {
    let session = host.quote_session()?;
    match host.quotes().ask.open.get(session) {
        Some(Mode::Chat(c)) => Some((session.to_owned(), c.thread)),
        _ => None,
    }
}

fn drag_move(host: &mut dyn QuoteHost, d: &mut Drag, tx: &mut Tx) {
    let Some((session, id)) = chat_ids(host) else { return };
    tx.instant();
    let zoom = host.zoom().max(0.05);
    let ask = &mut host.quotes_mut().ask;
    let local = ask.box_local.get();
    match d.phase {
        Phase::Down => ask.drag = BoxDrag::Move { start: [local[0], local[1]] },
        Phase::Move => {
            if let BoxDrag::Move { start } = ask.drag
                && let Some(t) = ask.thread_mut(&session, id)
            {
                t.layout.pos = Some([start[0] + d.dx / zoom, start[1] + d.dy / zoom]);
            }
        }
        Phase::Up => {
            if let BoxDrag::Move { start } = ask.drag {
                if d.cancelled() {
                    if let Some(t) = ask.thread_mut(&session, id) {
                        t.layout.pos = Some(start);
                    }
                }
                ask.saved.touch(&session);
            }
            ask.drag = BoxDrag::Idle;
        }
    }
}

fn drag_resize_width(host: &mut dyn QuoteHost, d: &mut Drag, tx: &mut Tx) {
    let Some((session, id)) = chat_ids(host) else { return };
    tx.instant();
    let zoom = host.zoom().max(0.05);
    let ask = &mut host.quotes_mut().ask;
    let local = ask.box_local.get();
    match d.phase {
        Phase::Down => ask.drag = BoxDrag::ResizeWidth { start_w: local[2] },
        Phase::Move => {
            if let BoxDrag::ResizeWidth { start_w } = ask.drag
                && let Some(t) = ask.thread_mut(&session, id)
            {
                t.layout.width = Some((start_w + d.dx / zoom).max(CHAT_MIN_W));
            }
        }
        Phase::Up => {
            if let BoxDrag::ResizeWidth { start_w } = ask.drag
                && let Some(t) = ask.thread_mut(&session, id)
            {
                if d.cancelled() {
                    t.layout.width = Some(start_w);
                }
                ask.saved.touch(&session);
            }
            ask.drag = BoxDrag::Idle;
        }
    }
}

fn drag_resize_corner(host: &mut dyn QuoteHost, d: &mut Drag, tx: &mut Tx) {
    let Some((session, id)) = chat_ids(host) else { return };
    tx.instant();
    let zoom = host.zoom().max(0.05);
    let ask = &mut host.quotes_mut().ask;
    let local = ask.box_local.get();
    match d.phase {
        Phase::Down => {
            ask.drag = BoxDrag::ResizeCorner { start_w: local[2], start_h: local[3] };
        }
        Phase::Move => {
            if let BoxDrag::ResizeCorner { start_w, start_h } = ask.drag
                && let Some(t) = ask.thread_mut(&session, id)
            {
                t.layout.width = Some((start_w + d.dx / zoom).max(CHAT_MIN_W));
                t.layout.height = Some((start_h + d.dy / zoom).max(CHAT_MIN_H));
            }
        }
        Phase::Up => {
            if let BoxDrag::ResizeCorner { start_w, start_h } = ask.drag
                && let Some(t) = ask.thread_mut(&session, id)
            {
                if d.cancelled() {
                    t.layout.width = Some(start_w);
                    t.layout.height = Some(start_h);
                }
                ask.saved.touch(&session);
            }
            ask.drag = BoxDrag::Idle;
        }
    }
}

// Kept in this module so both cards share one surface type without leaking the state machine.
#[allow(dead_code)]
fn _assert_asks(_: &Asks) {}
