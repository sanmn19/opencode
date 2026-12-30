// The right-side Side chat tab (`packages/gui-plugins/src/btw`): the continuing side conversation
// of the main chat, read from its child session, with the composer that sends the next question.

const ui = require("@opencode/ui");

const panel = {};

const SESSION_W = 744;
const BUBBLE_MAX = 565;

const PANEL = Object.freeze({ key: "btw-panel", w: "full", h: "full", fill: "bg-base" });
const SCROLL = Object.freeze({
    key: "btw-scroll",
    w: "full",
    grow: 1,
    minH: 0,
    scrollY: true,
    stickBottom: true,
    align: "center",
});
const CONTENT = Object.freeze({ key: "btw-content", w: "full", maxW: SESSION_W, px: 20, pt: 16, pb: 20, gap: 14 });
const ROW = Object.freeze({ w: "full", justify: "end" });
const BUBBLE = Object.freeze({
    maxW: BUBBLE_MAX,
    shrink: true,
    px: 12,
    py: 8,
    radius: 10,
    fill: "surface-2",
});
const QUESTION = Object.freeze({
    size: 14,
    weight: "regular",
    lineHeight: 21,
    color: "text-chrome",
    wrap: true,
    selectable: true,
    dir: "auto",
});
const ANSWER = Object.freeze({ w: "full", lineHeight: 24.5 });
const EMPTY = Object.freeze({
    size: 13,
    weight: "regular",
    lineHeight: 20,
    color: "text-weak",
    wrap: true,
});
const WORKING = Object.freeze({ key: "btw-working", w: "full", role: "status", h: 24, align: "start" });
const WORKING_TEXT = Object.freeze({ size: 13, weight: "medium", lineHeight: 16 });
const COMPOSER_BAR = Object.freeze({
    key: "btw-composer-bar",
    w: "full",
    shrink: false,
    px: 16,
    pt: 8,
    pb: 14,
    gap: 8,
    align: "center",
});
const QUOTE_CARD = Object.freeze({
    key: "btw-quote-card",
    w: "full",
    gap: 8,
    align: "center",
    px: 10,
    py: 6,
    radius: 8,
    fill: "surface-1",
    border: "border-weak",
});
const QUOTE_TEXT = Object.freeze({
    size: 12,
    weight: "regular",
    lineHeight: 18,
    color: "text-weak",
    truncate: true,
    shrink: true,
    minW: 0,
    grow: 1,
    dir: "auto",
});

function messageRows(json) {
    const rows = [];
    if (!json || typeof json !== "object" || !Array.isArray(json.data)) return rows;
    const list = json.data.slice().reverse();
    for (const m of list) {
        if (!m || typeof m !== "object") continue;
        if (m.type === "user" && typeof m.text === "string" && m.text.trim() !== "") {
            rows.push({ role: "user", text: m.text.trim() });
        } else if (m.type === "assistant" && Array.isArray(m.content)) {
            const text = m.content
                .filter((p) => p && p.type === "text" && typeof p.text === "string")
                .map((p) => p.text)
                .join("\n")
                .trim();
            if (text !== "") rows.push({ role: "assistant", text });
        }
    }
    return rows;
}

function userBubble(env, view, key, text) {
    return ui.row({ key: `btw-row-${key}`, w: "full", justify: "end", shrink: true }, [
        ui.col(BUBBLE, [ui.text(text, QUESTION)]),
    ]);
}

function assistantReply(env, view, key, text) {
    return ui.col({ key: `btw-answer-${key}`, w: "full", shrink: true }, [
        ui.markdown(Object.assign({ source: text }, ANSWER)),
    ]);
}

function quoteCard(env, sidechatId, quote) {
    return ui.row(QUOTE_CARD, [
        ui.icon("comment", { size: 14, color: "text-muted" }),
        ui.text(quote, QUOTE_TEXT),
        ui.row(
            {
                key: "btw-quote-remove",
                role: "button",
                label: env.I18n.T("quote.remove"),
                help: env.I18n.T("quote.remove"),
                w: 22,
                h: 22,
                center: true,
                radius: 4,
                hover: "surface-hover",
                onPress: () => {
                    env.clearQuote(sidechatId);
                },
            },
            [ui.text("\u00d7", { size: 15, weight: "medium", lineHeight: 18, color: "text-muted" })]
        ),
    ]);
}

panel.render = function (env, view, props, sideId, mainId) {
    const I18n = env.I18n;
    const side = sideId !== "" ? env.Sessions.Get(sideId) : null;
    const version = side ? side.version : 0;
    const res = sideId !== ""
        ? env.Server.Resource(
              `/api/session/${env.Server.EncodeUri(sideId)}/message?limit=200&order=desc`,
              version
          )
        : null;
    const rows = res ? messageRows(res.json) : [];
    const busy = Boolean(side && side.busy);
    const compose = sideId !== "" ? env.compose.Get(sideId) || {} : {};
    const quote = typeof compose.quote === "string" ? compose.quote : "";
    const text = env.composer.Text();
    const prompt = env.promptFrom(quote, text);
    const sending = sideId !== "" && env.sending.has(sideId);
    const look = `${env.Theme.Current().id}:${env.Theme.IsDark()}:${I18n.Locale().id}`;
    const listKey = sideId === "" ? "none" : `${sideId}:${version}:${res ? res.generation : 0}:${busy}:${look}`;

    const body = view.Memo(`btw-messages-${sideId}`, listKey, () => {
        const nodes = [];
        if (sideId === "" || (res && res.status === "loading" && rows.length === 0)) {
            nodes.push(ui.text(I18n.T("loading"), Object.assign({ key: "btw-loading" }, EMPTY)));
        } else if (rows.length === 0) {
            nodes.push(ui.text(I18n.T("empty"), Object.assign({ key: "btw-empty" }, EMPTY)));
        } else {
            for (let i = 0; i < rows.length; i++) {
                const row = rows[i];
                if (row.role === "user") {
                    nodes.push(userBubble(env, view, i + 1, row.text));
                } else {
                    nodes.push(assistantReply(env, view, i + 1, row.text));
                }
            }
        }
        if (busy) {
            nodes.push(ui.row(WORKING, [ui.shimmer(I18n.T("working"), WORKING_TEXT)]));
        }
        return ui.col(CONTENT, nodes);
    });

    const composerChildren = [];
    if (quote !== "") {
        composerChildren.push(quoteCard(env, sideId, quote));
    }
    composerChildren.push(
        ui.row({ w: "full", gap: 8, align: "center" }, [
            ui.field({
                key: "btw-composer",
                editor: env.composer,
                w: "full",
                grow: 1,
                shrink: true,
                minW: 0,
                placeholder: I18n.T("composer.placeholder"),
                disabled: sending,
                onSubmit: () => {
                    env.submit(sideId);
                },
            }),
            ui.button({
                key: "btw-send",
                text: I18n.T("send"),
                variant: "primary",
                size: "normal",
                disabled: sending || prompt.trim() === "",
                onPress: () => {
                    env.submit(sideId);
                },
            }),
        ])
    );

    return view.Memo(
        `btw-panel-${sideId}:${mainId}`,
        `${listKey}:${quote}:${text}:${String(sending)}:${env.composer.Version()}:${env.compose.Version()}:${env.changed.Version()}`,
        () =>
            ui.col(PANEL, [
                ui.col(SCROLL, [body]),
                ui.col(
                    {
                        key: "btw-composer-region",
                        w: "full",
                        shrink: false,
                        align: "center",
                    },
                    [ui.col(COMPOSER_BAR, composerChildren)]
                ),
            ])
    );
};

module.exports = panel;
