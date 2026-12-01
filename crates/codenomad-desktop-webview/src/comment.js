(() => {
    const key = "__codenomadPreviewComment";
    if (!window[key]) {
        let selection = null;
        const click = event => {
            if (!event.isTrusted || !(event.target instanceof Element)) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            const element = event.target;
            const parts = [];
            for (let node = element; node && parts.length < 5; node = node.parentElement) {
                parts.unshift(node.localName + (node.id ? "#" + CSS.escape(node.id) : ""));
                if (node.id) break;
            }
            selection = {
                url: location.href,
                pagePath: location.pathname + location.search + location.hash,
                tagName: element.localName,
                text: element.textContent?.trim().slice(0, 120),
                role: element.getAttribute("role")?.slice(0, 128),
                ariaLabel: element.getAttribute("aria-label")?.slice(0, 256),
                selector: parts.join(" > ").slice(0, 512),
            };
        };
        const style = document.createElement("style");
        style.textContent = "* { cursor: crosshair !important; } :hover { outline: 1px solid Highlight; }";
        document.documentElement.append(style);
        window.addEventListener("click", click, true);
        window[key] = enabled => {
            if (!enabled) {
                style.remove();
                window.removeEventListener("click", click, true);
                delete window[key];
            }
            const result = selection;
            selection = null;
            return result ? JSON.stringify(result) : "";
        };
    }
    return window[key](true);
})()
