(() => {
    const key = "__codenomadPreviewComment";
    if (!window[key]) {
        let selection = null;
        const truncate = (value, limit) => value?.slice(0, limit).replace(/[\uD800-\uDBFF]$/, "");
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
                text: truncate(element.textContent?.trim(), 120),
                role: truncate(element.getAttribute("role"), 128),
                ariaLabel: truncate(element.getAttribute("aria-label"), 256),
                selector: truncate(parts.join(" > "), 512),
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
