// Desktop's built-in BTW plugin (`packages/gui-plugins/src/btw`): side chats are child sessions
// shown under their main chat, each in its own right-side Side chat tab. `/btw [question]` and
// "Quote in side chat" use the currently visible side chat window, or create a new one when none
// is open. The right panel's + picker can also create another side chat window.

const plugin = require("@opencode/plugin");
const ui = require("@opencode/ui");

const SIDECHAT_METADATA = "sidechat";

function firstUserText(json) {
    if (!json || typeof json !== "object" || !Array.isArray(json.data)) return "";
    for (const m of json.data) {
        if (m && m.type === "user" && typeof m.text === "string") {
            const text = m.text.replace(/\s+/g, " ").trim();
            if (text !== "") return text.length > 80 ? `${text.slice(0, 79)}…` : text;
        }
    }
    return "";
}

let _panel = null;
function getPanel() {
    return _panel || (_panel = require("./panel"));
}

module.exports = plugin.defineWindow((ctx) => {
    const I18n = ctx.GetService("I18n");
    const Sessions = ctx.GetService("Sessions");
    const Server = ctx.GetService("Server");
    const Layout = ctx.GetService("Layout");
    const Theme = ctx.GetService("Theme");
    const Toast = ctx.GetService("Toast");
    const Composer = ctx.GetService("Composer");
    const Store = ctx.GetService("Store");
    const compose = Store.SessionValue("compose", { quote: "", draft: "" });
    // Single-side-chat builds keyed the panel as `btw:main` and kept the sidechat id here.
    const legacySidechat = Store.SessionValue("sidechat", { id: "" });
    const composer = ctx.CreateEditor("");
    const changed = ctx.CreateSignal();
    const activeSidechat = new Map();
    const sending = new Set();
    const titleRequested = new Set();
    let activeSidechatId = "";
    let disposed = false;
    let syncingEditor = false;

    ctx.Disposing.Connect(() => {
        disposed = true;
    });

    function payload(res) {
        const json = res && res.json;
        if (json && typeof json === "object") {
            return json.data && typeof json.data === "object" ? json.data : json;
        }
        return null;
    }

    function tick(seconds) {
        return new Promise((resolve) => {
            task.delay(seconds, resolve);
        });
    }

    function waitFor(check, attempts) {
        return new Promise((resolve) => {
            const poll = (left) => {
                if (disposed) return resolve(false);
                const value = check();
                if (value) return resolve(value);
                if (left <= 0) return resolve(false);
                task.delay(0.016, () => poll(left - 1));
            };
            poll(attempts);
        });
    }

    // The main chat a side chat belongs to: the routed root session.
    function mainOf(session) {
        let current = session;
        const seen = new Set();
        while (current && current.parentId && !seen.has(current.id)) {
            seen.add(current.id);
            const parent = Sessions.Get(current.parentId);
            if (!parent) break;
            current = parent;
        }
        return current;
    }

    function currentMain() {
        const routed = Sessions.Routed();
        if (routed == null || routed.id === "") return null;
        return mainOf(routed);
    }

    function mainIdFor(props) {
        const base = Sessions.Get(props.sessionId);
        const main = base ? mainOf(base) : null;
        return main ? main.id : props.sessionId;
    }

    function legacySidechatId(mainId) {
        const saved = legacySidechat.Get(mainId);
        const id = saved && typeof saved.id === "string" ? saved.id : "";
        return id !== "" && id !== "main" ? id : "";
    }

    // A panel tab's `instance` is its sidechat session id, except for the legacy `btw:main`
    // tab that the single-side-chat plugin saved.
    function sidechatIdFor(mainId, instance) {
        if (instance === "main") return legacySidechatId(mainId);
        return instance || "";
    }

    function migrateLegacyCompose(mainId, sidechatId) {
        if (mainId === "" || sidechatId === "" || mainId === sidechatId) return;
        const old = compose.Get(mainId);
        if (!old || typeof old !== "object") return;
        const oldDraft = typeof old.draft === "string" ? old.draft : "";
        const oldQuote = typeof old.quote === "string" ? old.quote : "";
        if (oldDraft === "" && oldQuote === "") return;
        const current = composeOf(sidechatId);
        if (typeof current.draft === "string" && current.draft !== "") return;
        if (typeof current.quote === "string" && current.quote !== "") return;
        compose.Set(sidechatId, { draft: oldDraft, quote: oldQuote });
        compose.Set(mainId, { draft: "", quote: "" });
    }

    function composeOf(sidechatId) {
        const value = compose.Get(sidechatId);
        return value && typeof value === "object" ? value : {};
    }

    function restoreDraft(sidechatId) {
        const value = composeOf(sidechatId);
        const draft = typeof value.draft === "string" ? value.draft : "";
        if (composer.Text() === draft) return;
        syncingEditor = true;
        composer.SetText(draft);
        syncingEditor = false;
    }

    function clearQuote(sidechatId) {
        const value = composeOf(sidechatId);
        compose.Set(sidechatId, { ...value, quote: "" });
        changed.Fire();
    }

    function promptFrom(quote, text) {
        const q = typeof quote === "string" ? quote.trim() : "";
        const t = typeof text === "string" ? text.trim() : "";
        if (q === "") return t;
        const quoted = q
            .split(/\r?\n/)
            .map((line) => `> ${line}`)
            .join("\n");
        return t === "" ? quoted : `${quoted}\n\n${t}`;
    }

    // The main session's composer pick when that session is the routed one (including a pick not
    // yet sent to the server), else the model stored on the main session.
    function mainModel(main) {
        if (!main) return null;
        const routed = Sessions.Routed();
        if (routed && routed.id === main.id) {
            const cm = Composer.Model();
            if (cm && cm.providerId && cm.modelId) {
                return { providerID: cm.providerId, id: cm.modelId, variant: cm.variant || "" };
            }
        }
        if (main.modelId && main.modelId !== "") {
            return { providerID: main.providerId || "", id: main.modelId, variant: main.variant || "" };
        }
        return null;
    }

    function modelBody(model) {
        const body = { providerID: model.providerID || "", id: model.id };
        if (model.variant && model.variant !== "default") body.variant = model.variant;
        return body;
    }

    function panelInstanceFor(mainId, sidechatId) {
        const stored = Layout.StoredPanels(mainId);
        if (stored.includes(`btw:${sidechatId}`)) return sidechatId;
        if (stored.includes("btw:main") && legacySidechatId(mainId) === sidechatId) return "main";
        return sidechatId;
    }

    function visibleSidechat(mainId) {
        for (const key of Layout.StoredPanels(mainId)) {
            if (!key.startsWith("btw:")) continue;
            const instance = key.slice(4);
            if (instance === "") continue;
            if (Layout.PanelState(key, mainId) !== "visible") continue;
            const sidechatId = sidechatIdFor(mainId, instance);
            if (sidechatId !== "") return sidechatId;
        }
        return "";
    }

    function activateSidechat(mainId, sidechatId) {
        if (!sidechatId) return;
        migrateLegacyCompose(mainId, sidechatId);
        activeSidechat.set(mainId, sidechatId);
        if (activeSidechatId !== sidechatId) {
            activeSidechatId = sidechatId;
            restoreDraft(sidechatId);
        }
        changed.Fire();
    }

    composer.Changed.Connect((text) => {
        if (syncingEditor || activeSidechatId === "") return;
        const value = composeOf(activeSidechatId);
        if ((typeof value.draft === "string" ? value.draft : "") === text) return;
        compose.Set(activeSidechatId, { ...value, draft: text });
        changed.Fire();
    });

    Sessions.RoutedChanged.Connect(() => {
        const main = currentMain();
        if (main == null) return;
        const current = visibleSidechat(main.id);
        if (current !== "") activateSidechat(main.id, current);
        changed.Fire();
    });

    async function createSidechat(main) {
        const parentRes = await Server.RequestAsync("GET", `/api/session/${Server.EncodeUri(main.id)}`);
        const parentData = parentRes.ok ? payload(parentRes) : null;
        const inheritedMetadata =
            parentData && parentData.metadata != null && typeof parentData.metadata === "object"
                ? parentData.metadata
                : {};
        const body = {
            parentID: main.id,
            metadata: { ...inheritedMetadata, [SIDECHAT_METADATA]: true },
        };
        if (main.agent) body.agent = main.agent;
        const model = mainModel(main);
        if (model) body.model = modelBody(model);
        const res = await Server.RequestAsync("POST", "/api/session", body);
        if (!res.ok) {
            throw new Error((res.error || I18n.T("requestFailed")).trim());
        }
        const data = payload(res);
        if (!data || typeof data.id !== "string" || data.id === "") {
            throw new Error(I18n.T("requestFailed"));
        }
        changed.Fire();
        return data;
    }

    function openPanel(main, sidechatId) {
        Layout.OpenPanel("main", { sessionId: main.id, instance: panelInstanceFor(main.id, sidechatId) });
    }

    async function focusComposer(main, sidechatId) {
        const shown = await waitFor(
            () => Layout.PanelState(`btw:${panelInstanceFor(main.id, sidechatId)}`, main.id) === "visible",
            120
        );
        if (!shown || disposed) return;
        await tick(0.02);
        if (!disposed) {
            activateSidechat(main.id, sidechatId);
            composer.Focus();
        }
    }

    async function waitForFirstMessage(sidechatId) {
        for (let i = 0; i < 80 && !disposed; i++) {
            const res = await Server.RequestAsync(
                "GET",
                `/api/session/${Server.EncodeUri(sidechatId)}/message?limit=1&order=asc`
            );
            const data = res.ok ? payload(res) : null;
            if (Array.isArray(data) && data.length > 0) return true;
            await tick(0.25);
        }
        return false;
    }

    // Let the session's model name the side chat after its first message; the server's title
    // agent reads the prompt and renames the child session, which updates the tab and the list.
    function requestSidechatTitle(sidechatId) {
        if (!sidechatId || titleRequested.has(sidechatId)) return;
        const info = Sessions.Get(sidechatId);
        const fallback = I18n.T("sidechat.title");
        if (info && info.title && info.title !== "" && info.title !== fallback) return;
        titleRequested.add(sidechatId);
        task.spawn(async () => {
            try {
                if (!(await waitForFirstMessage(sidechatId))) {
                    titleRequested.delete(sidechatId);
                    return;
                }
                const res = await Server.RequestAsync(
                    "PATCH",
                    `/api/session/${Server.EncodeUri(sidechatId)}`,
                    { title: "" }
                );
                if (!res.ok) titleRequested.delete(sidechatId);
                changed.Fire();
            } catch {
                titleRequested.delete(sidechatId);
            }
        });
    }

    async function sendQuestion(sidechatId, question) {
        const side = Sessions.Get(sidechatId);
        const main = side ? mainOf(side) : null;
        const model = mainModel(main);
        if (model) {
            const switched = await Server.RequestAsync(
                "POST",
                `/api/session/${Server.EncodeUri(sidechatId)}/model`,
                { model: modelBody(model) },
            );
            if (!switched.ok) {
                throw new Error((switched.error || I18n.T("requestFailed")).trim());
            }
        }
        const res = await Server.RequestAsync(
            "POST",
            `/api/session/${Server.EncodeUri(sidechatId)}/prompt`,
            { text: question },
        );
        if (!res.ok) {
            throw new Error((res.error || I18n.T("requestFailed")).trim());
        }
        requestSidechatTitle(sidechatId);
    }

    async function submit(sidechatId) {
        if (sidechatId === "" || sending.has(sidechatId)) return;
        const value = composeOf(sidechatId);
        const prompt = promptFrom(value.quote, composer.Text());
        if (prompt.trim() === "") return;
        sending.add(sidechatId);
        changed.Fire();
        try {
            await sendQuestion(sidechatId, prompt);
            const latest = composeOf(sidechatId);
            compose.Set(sidechatId, { ...latest, quote: "", draft: "" });
            if (activeSidechatId === sidechatId) {
                syncingEditor = true;
                composer.SetText("");
                syncingEditor = false;
            }
        } catch (err) {
            Toast.Error(I18n.T("requestFailed"), err && err.message ? err.message : String(err));
        } finally {
            sending.delete(sidechatId);
            changed.Fire();
        }
    }

    async function openNewSidechat(main, options) {
        const question = options && typeof options.question === "string" ? options.question.trim() : "";
        const sidechat = await createSidechat(main);
        await waitFor(() => Sessions.Get(sidechat.id), 120);
        const sidechatId = sidechat.id;
        if (options && typeof options.quote === "string" && options.quote.trim() !== "") {
            const value = composeOf(sidechatId);
            compose.Set(sidechatId, { ...value, quote: options.quote.trim() });
        }
        activeSidechat.set(main.id, sidechatId);
        activeSidechatId = sidechatId;
        restoreDraft(sidechatId);
        openPanel(main, sidechatId);
        if (question !== "") {
            await sendQuestion(sidechatId, question);
        }
        await focusComposer(main, sidechatId);
        changed.Fire();
    }

    function openExistingSidechat(mainId, sidechatId) {
        if (!mainId || !sidechatId) return;
        requestSidechatTitle(sidechatId);
        activeSidechat.set(mainId, sidechatId);
        activateSidechat(mainId, sidechatId);
        openPanel({ id: mainId }, sidechatId);
        focusComposer({ id: mainId }, sidechatId);
    }

    async function useOrOpenSidechat(main, options) {
        const current = visibleSidechat(main.id);
        if (current === "") {
            await openNewSidechat(main, options);
            return;
        }
        activateSidechat(main.id, current);
        openPanel(main, current);
        if (options && typeof options.quote === "string" && options.quote.trim() !== "") {
            const value = composeOf(current);
            compose.Set(current, { ...value, quote: options.quote.trim() });
        }
        requestSidechatTitle(current);
        if (options && typeof options.question === "string" && options.question.trim() !== "") {
            await sendQuestion(current, options.question.trim());
        }
        await focusComposer(main, current);
        changed.Fire();
    }

    ctx.AddCommand({
        id: "ask",
        title: I18n.T("command.title"),
        description: I18n.T("command.description"),
        group: I18n.T("category.session"),
        section: "session",
        slash: { name: "btw", arguments: true },
        hidden: true,
        requiresSession: true,
        enabled: () => !Layout.Narrow(),
        run: (input) => {
            const main = currentMain();
            if (main == null) {
                Toast.Info(I18n.T("question.required"));
                return null;
            }
            const question = (input || "").trim();
            task.spawn(async () => {
                try {
                    await useOrOpenSidechat(main, { question });
                } catch (err) {
                    Toast.Error(I18n.T("requestFailed"), err && err.message ? err.message : String(err));
                }
            });
            return null;
        },
    });

    // Called by the host's quote toolbar (`Quote in side chat`): uses the open side chat window,
    // or creates a new one, and adds the selected text as a quote in its composer.
    ctx.AddCommand({
        id: "quote",
        title: I18n.T("command.title"),
        description: I18n.T("command.description"),
        group: I18n.T("category.session"),
        section: "session",
        hidden: true,
        requiresSession: true,
        enabled: () => !Layout.Narrow(),
        run: (input) => {
            const text = typeof input === "string" ? input : "";
            if (text.trim() === "") return null;
            const main = currentMain();
            if (main == null) return null;
            task.spawn(async () => {
                try {
                    await useOrOpenSidechat(main, { quote: text });
                } catch (err) {
                    Toast.Error(I18n.T("requestFailed"), err && err.message ? err.message : String(err));
                }
            });
            return null;
        },
    });

    // The + picker's and New tab's Side chat row: always creates another side chat window.
    ctx.AddMenuItem({
        menu: "session.panel",
        id: "sidechat",
        title: I18n.T("sidechat.title"),
        icon: "comment",
        order: 25,
        when(sid) {
            return Sessions.Get(sid) != null && !Layout.Narrow();
        },
        run(sid) {
            const base = sid ? Sessions.Get(sid) : Sessions.Routed();
            const main = base ? mainOf(base) : null;
            if (main == null) return;
            task.spawn(async () => {
                try {
                    await openNewSidechat(main, {});
                } catch (err) {
                    Toast.Error(I18n.T("requestFailed"), err && err.message ? err.message : String(err));
                }
            });
        },
    });

    // The side panel's New tab view lists every non-empty side chat of the routed main chat
    // under a Side chat heading, so a side chat can be reopened after its window closed.
    ctx.AddSlot({
        id: "sidechats",
        at: "session.panel.new.list",
        order: 25,
        render(_view, props) {
            const routedId = props && typeof props.sessionId === "string" ? props.sessionId : "";
            if (routedId === "") return null;
            const routed = Sessions.Get(routedId);
            const main = routed ? mainOf(routed) : null;
            const mainId = main ? main.id : routedId;
            const sessionVersion = Sessions.List()
                .filter((s) => s && (s.id === mainId || s.parentId === mainId))
                .map((s) => `${s.id}:${s.version}:${s.title || ""}`)
                .join("|");
            const res = Server.Resource(
                `/api/session?parentID=${Server.EncodeUri(mainId)}&order=desc&limit=50`,
                sessionVersion
            );
            const list = res && res.json && Array.isArray(res.json.data) ? res.json.data : [];
            const sidechats = list.filter(
                (s) => s && s.id !== mainId && s.metadata && s.metadata.sidechat === true && s.metadata.askThread !== true
            );
            const fallbackTitle = I18n.T("sidechat.title");
            const rows = [];
            for (const s of sidechats) {
                const id = s.id;
                const updated = s.time && typeof s.time.updated === "number" ? s.time.updated : 0;
                const messagesRes = Server.Resource(
                    `/api/session/${Server.EncodeUri(id)}/message?limit=20&order=asc`,
                    updated
                );
                const messages = messagesRes && messagesRes.json && Array.isArray(messagesRes.json.data)
                    ? messagesRes.json.data
                    : null;
                if (!messages || messages.length === 0) continue;
                const custom = s.title && s.title !== "" && s.title !== fallbackTitle ? s.title : "";
                if (custom === "") requestSidechatTitle(id);
                const preview = firstUserText(messagesRes.json);
                const title = custom !== "" ? custom : preview !== "" ? preview : fallbackTitle;
                rows.push(
                    ui.row(
                        {
                            key: `btw-sidechat-${id}`,
                            role: "button",
                            label: title,
                            help: title,
                            w: "full",
                            h: 41,
                            px: 14,
                            gap: 8,
                            align: "center",
                            radius: 8,
                            fill: "surface-1",
                            border: "border-weak",
                            hover: "surface-hover",
                            onPress: () => {
                                openExistingSidechat(mainId, id);
                            },
                        },
                        [
                            ui.icon("comment", { size: 16, color: "text-muted" }),
                            ui.text(title, {
                                size: 13,
                                weight: "regular",
                                lineHeight: 18,
                                color: "text-chrome",
                                grow: 1,
                                minW: 0,
                                truncate: true,
                            }),
                        ]
                    )
                );
            }
            if (rows.length === 0) return null;
            return ui.col({ key: "btw-sidechats-section", w: "full", gap: 8, pt: 8 }, [
                ui.text(fallbackTitle, {
                    key: "btw-sidechats-heading",
                    size: 12,
                    weight: "medium",
                    lineHeight: 16,
                    color: "text-weak",
                }),
                ui.col({ key: "btw-sidechats-list", w: "full", gap: 8 }, rows),
            ]);
        },
    });

    const env = {
        I18n,
        Sessions,
        Server,
        Layout,
        Theme,
        Toast,
        compose,
        composer,
        changed,
        sending,
        promptFrom,
        clearQuote,
        submit,
    };

    ctx.AddPanel({
        id: "main",
        title: I18n.T("sidechat.title"),
        icon: "comment",
        launcher: false,
        list(session, open) {
            const routed = Sessions.Get(session);
            const mainId = routed ? mainOf(routed).id : session;
            const tabs = [];
            for (const id of open) {
                const sidechatId = sidechatIdFor(mainId, id);
                if (sidechatId === "") continue;
                const info = Sessions.Get(sidechatId);
                const title = info && info.title && info.title !== "" ? info.title : I18n.T("sidechat.title");
                tabs.push({ instance: id, title });
            }
            return tabs;
        },
        render(view, props) {
            const mainId = mainIdFor(props);
            const sidechatId = sidechatIdFor(mainId, props.instance || "");
            if (props.active && sidechatId !== "" && activeSidechatId !== sidechatId) {
                activeSidechat.set(mainId, sidechatId);
                task.defer(() => {
                    if (!disposed) activateSidechat(mainId, sidechatId);
                });
            }
            return getPanel().render(env, view, props, sidechatId, mainId);
        },
        onFocus(props) {
            if (!props.instance) return;
            const mainId = mainIdFor(props);
            const sidechatId = sidechatIdFor(mainId, props.instance);
            if (sidechatId !== "") activateSidechat(mainId, sidechatId);
        },
        onClose(props) {
            if (!props.instance) return;
            const mainId = mainIdFor(props);
            const sidechatId = sidechatIdFor(mainId, props.instance);
            if (sidechatId === "") return;
            if (activeSidechat.get(mainId) === sidechatId) {
                activeSidechat.delete(mainId);
            }
            if (activeSidechatId === sidechatId) {
                activeSidechatId = "";
            }
            changed.Fire();
        },
    });
});
