export function viewerCaptures({ tool, capture, restore }) {
    const button = document.getElementById('snapshots-open');
    if (!button || !document.body) return null;
    const dialog = document.createElement('dialog');
    dialog.className = 'viewer-snapshots';
    dialog.setAttribute('aria-labelledby', 'snapshots-title');
    dialog.innerHTML = `
        <header><h2 id="snapshots-title">Snapshots</h2><button type="button" data-close aria-label="Close snapshots">Close</button></header>
        <form><input aria-label="Snapshot name" maxlength="80" placeholder="Optional name"><button type="submit">Save snapshot</button></form>
        <p data-status role="status"></p>
        <ul aria-label="Saved snapshots"></ul>`;
    document.body.append(dialog);
    const form = dialog.querySelector('form');
    const name = dialog.querySelector('input');
    const list = dialog.querySelector('ul');
    const status = dialog.querySelector('[data-status]');
    const id = globalThis.crypto?.randomUUID?.();
    let lastInteraction = Date.now();
    let published = '';
    let lastPublish = 0;
    let sending = false;
    let loading = false;
    let interval;

    async function read(path, options) {
        const reply = await fetch(path, options);
        const data = await reply.json();
        if (!reply.ok || data.ok !== true) throw new Error(data.error || 'Snapshot request failed');
        return data.result;
    }

    function write(request, keepalive = false) {
        return read('/api/viewer-context', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(request),
            keepalive,
        });
    }

    async function report(task) {
        try { await task(); }
        catch (error) { status.textContent = error.message; }
    }

    async function copy(reference) {
        try {
            await navigator.clipboard.writeText(reference);
        } catch {
            const fallback = document.createElement('textarea');
            fallback.value = reference;
            dialog.append(fallback);
            fallback.select();
            if (!document.execCommand('copy')) {
                throw new Error('Select and copy the reference below.');
            }
            fallback.remove();
        }
        status.textContent = 'Reference copied';
    }

    async function openSnapshot(snapshotId) {
        const capture = await read('/api/viewer-snapshots?' + new URLSearchParams({ id: snapshotId }));
        await restore(capture);
        if (capture.stale) status.textContent = 'The saved model changed. Available view settings were restored.';
        else status.textContent = 'Snapshot restored';
    }

    async function refresh() {
        if (loading) return;
        loading = true;
        try {
            const snapshots = await read('/api/viewer-snapshots', { cache: 'no-store' });
            list.replaceChildren();
            if (snapshots.length === 0) {
                const empty = document.createElement('li');
                empty.textContent = 'No saved snapshots';
                list.append(empty);
                return;
            }
            for (const snapshot of snapshots) {
                const item = document.createElement('li');
                const label = document.createElement('strong');
                label.textContent = snapshot.name;
                const session = document.createElement('small');
                session.textContent = snapshot.session;
                const actions = document.createElement('div');
                const button = (text, task) => {
                    const control = document.createElement('button');
                    control.type = 'button';
                    control.textContent = text;
                    control.setAttribute('aria-label', `${text} ${snapshot.name}`);
                    control.addEventListener('click', () => report(task));
                    return control;
                };
                actions.append(
                    button('Restore', () => openSnapshot(snapshot.id)),
                    button('Copy reference', () => copy(`${tool} snapshot ${snapshot.name} [${snapshot.id}]`)),
                    button('Delete', async () => {
                        await write({ action: 'delete', id: snapshot.id });
                        status.textContent = 'Snapshot deleted';
                        await refresh();
                    }),
                );
                item.append(label, session, actions);
                list.append(item);
            }
        } finally {
            loading = false;
        }
    }

    async function publish() {
        if (!id || sending) return;
        const context = capture();
        if (context === null) return;
        const serialized = JSON.stringify({ ...context, last_interaction_unix_ms: lastInteraction });
        if (serialized === published && Date.now() - lastPublish < 20000) return;
        sending = true;
        try {
            await write({ action: 'publish', id, context: { ...context, last_interaction_unix_ms: lastInteraction } });
            published = serialized;
            lastPublish = Date.now();
        } catch {
            // Viewing remains available when the local capture service is unavailable.
        } finally {
            sending = false;
        }
    }

    function show() {
        if (!dialog.open) dialog.showModal();
        form.querySelector('button').disabled = !id || capture() === null;
        status.textContent = id ? '' : 'Open the viewer at its local address to manage snapshots.';
        report(refresh);
    }

    button.addEventListener('click', show);
    dialog.querySelector('[data-close]').addEventListener('click', () => dialog.close());
    form.addEventListener('submit', event => {
        event.preventDefault();
        report(async () => {
            const context = capture();
            if (!id || context === null) throw new Error('Open a saved model before capturing a snapshot');
            const value = name.value.trim();
            await write({ action: 'save', id: crypto.randomUUID(), name: value, context });
            name.value = '';
            status.textContent = 'Snapshot saved';
            await refresh();
        });
    });
    for (const event of ['pointerdown', 'keydown']) {
        document.addEventListener(event, () => { lastInteraction = Date.now(); }, { passive: true });
    }

    function start() {
        clearInterval(interval);
        interval = setInterval(() => {
            if (dialog.open) form.querySelector('button').disabled = !id || capture() === null;
            publish();
        }, 750);
    }
    start();
    window.addEventListener('pagehide', () => {
        clearInterval(interval);
        if (id) write({ action: 'unpublish', id }, true).catch(() => {});
    });
    window.addEventListener('pageshow', event => {
        if (event.persisted) {
            published = '';
            start();
        }
    });

    const query = new URLSearchParams(location.search);
    if (query.has('view_snapshots')) show();

    return {
        afterLoad() {
            if (!query.has('view_snapshot') || capture() === null) return;
            const snapshotId = query.get('view_snapshot');
            query.delete('view_snapshot');
            const url = new URL(location.href);
            url.searchParams.delete('view_snapshot');
            history.replaceState(null, '', url);
            show();
            report(() => openSnapshot(snapshotId));
        },
    };
}
