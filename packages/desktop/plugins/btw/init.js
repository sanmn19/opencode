// Desktop's built-in BTW plugin (`packages/gui-plugins/src/btw`): side chats are child sessions
// shown under their main chat, each in its own right-side Side chat tab. `/btw [question]` and
// "Quote in side chat" use the currently visible side chat window, or create a new one when none
// is open. The right panel's + picker can also create another side chat window.

const plugin = require("@opencode/plugin");

const SIDECHAT_METADATA = "sidechat";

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
    const Store = ctx.GetService("Store");
    const compose = Store.SessionValue("compose", { quote: "", draft: "" });
    const composer = ctx.CreateEditor("");
    const changed = ctx.CreateSignal();
    const activeSidechat = new Map();
    const sending = new Set();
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

    function visibleSidechat(mainId) {
        const remembered = activeSidechat.get(mainId);
        if (remembered && Layout.PanelState(`btw:${remembered}`, mainId) === "visible") {
            return remembered;
        }
        for (const key of Layout.StoredPanels(mainId)) {
            if (!key.startsWith("btw:")) continue;
            const instance = key.slice(4);
            if (instance === "" || instance === "main") continue;
            if (Layout.PanelState(key, mainId) === "visible") return instance;
        }
        return "";
    }

    function activateSidechat(mainId, sidechatId) {
        if (!sidechatId) return;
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

    function titleFor(prompt) {
        const clean = prompt.replace(/\s+/g, " ").trim();
        return clean.length > 80 ? `${clean.slice(0, 79)}…` : clean;
    }

    async function createSidechat(main, title) {
        const parentRes = await Server.RequestAsync("GET", `/api/session/${Server.EncodeUri(main.id)}`);
        const parentData = parentRes.ok ? payload(parentRes) : null;
        const inheritedMetadata =
            parentData && parentData.metadata != null && typeof parentData.metadata === "object"
                ? parentData.metadata
                : {};
        const body = {
            parentID: main.id,
            title: title && title.trim() !== "" ? title.trim() : I18n.T("sidechat.title"),
            metadata: { ...inheritedMetadata, [SIDECHAT_METADATA]: true },
        };
        if (main.agent) body.agent = main.agent;
        if (main.modelId && main.modelId !== "") {
            body.model = {
                providerID: main.providerId || "",
                id: main.modelId,
            };
            if (main.variant && main.variant !== "" && main.variant !== "default") {
                body.model.variant = main.variant;
            }
        }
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
        Layout.OpenPanel("main", { sessionId: main.id, instance: sidechatId });
    }

    async function focusComposer(main, sidechatId) {
        const shown = await waitFor(
            () => Layout.PanelState(`btw:${sidechatId}`, main.id) === "visible",
            120
        );
        if (!shown || disposed) return;
        await tick(0.02);
        if (!disposed) {
            activateSidechat(main.id, sidechatId);
            composer.Focus();
        }
    }

    async function sendQuestion(sidechatId, question, rename) {
        if (rename) {
            const side = Sessions.Get(sidechatId);
            const title = titleFor(question);
            if (side && side.title === I18n.T("sidechat.title") && title !== "") {
                const res = await Server.RequestAsync(
                    "PATCH",
                    `/api/session/${Server.EncodeUri(sidechatId)}`,
                    { title }
                );
                if (res.ok) {
                    changed.Fire();
                }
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
    }

    async function submit(sidechatId) {
        if (sidechatId === "" || sending.has(sidechatId)) return;
        const value = composeOf(sidechatId);
        const prompt = promptFrom(value.quote, composer.Text());
        if (prompt.trim() === "") return;
        sending.add(sidechatId);
        changed.Fire();
        try {
            await sendQuestion(sidechatId, prompt, true);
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
        const sidechat = await createSidechat(main, question !== "" ? titleFor(question) : I18n.T("sidechat.title"));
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
            await sendQuestion(sidechatId, question, false);
        }
        await focusComposer(main, sidechatId);
        changed.Fire();
    }

    async function useOrOpenSidechat(main, options) {
        const current = visibleSidechat(main.id);
        if (current === "") {
            await openNewSidechat(main, options);
            return;
        }
        activeSidechatId = current;
        restoreDraft(current);
        openPanel(main, current);
        if (options && typeof options.quote === "string" && options.quote.trim() !== "") {
            const value = composeOf(current);
            compose.Set(current, { ...value, quote: options.quote.trim() });
        }
        if (options && typeof options.question === "string" && options.question.trim() !== "") {
            await sendQuestion(current, options.question.trim(), true);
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
        list(_session, open) {
            const tabs = [];
            for (const id of open) {
                const info = Sessions.Get(id);
                const title = info && info.title && info.title !== "" ? info.title : I18n.T("sidechat.title");
                tabs.push({ instance: id, title });
            }
            return tabs;
        },
        render(view, props) {
            const mainId = mainIdFor(props);
            const sidechatId = props.instance || "";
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
            activateSidechat(mainIdFor(props), props.instance);
        },
        onClose(props) {
            if (!props.instance) return;
            const mainId = mainIdFor(props);
            if (activeSidechat.get(mainId) === props.instance) {
                activeSidechat.delete(mainId);
            }
            if (activeSidechatId === props.instance) {
                activeSidechatId = "";
            }
            changed.Fire();
        },
    });
});
