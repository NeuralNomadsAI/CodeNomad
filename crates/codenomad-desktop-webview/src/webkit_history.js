// Injected at document start in every frame of the isolated browser world.
// A child traversal changes joint history but dispatches popstate only there.
(() => {
    const slot = Symbol.for("codenomad.history");
    let state = globalThis[slot];
    if (!state || state.document !== document) {
        state = globalThis[slot] = {
            document,
            token: crypto.getRandomValues(new Uint32Array(4)).join("-"),
            pops: 0,
        };
        addEventListener("popstate", event => {
            if (!event.isTrusted) return;
            try {
                const root = top[slot];
                if (root) root.pops++;
            } catch {
                // Cross-origin frames cannot access the top document's witness.
            }
        }, true);
    }
    return JSON.stringify({document: state.token, pops: state.pops});
})()
