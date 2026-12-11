(() => {
  const GROUPS = {
    landing: {
      label: "Landing",
      variants: [
        { key: "A", name: "Story scroll", file: "a.html" },
        { key: "B", name: "Playground first", file: "b.html" },
        { key: "C", name: "Step-through deck", file: "c.html" },
        { key: "D", name: "Spot the bug", file: "d.html" },
      ],
    },
    articles: {
      label: "Articles",
      variants: [
        { key: "A", name: "Docs reader, three columns", file: "a.html" },
        { key: "B", name: "Index, then focused reader", file: "b.html" },
        { key: "C", name: "Handbook, one long page", file: "c.html" },
      ],
    },
  };

  const script = document.currentScript;
  const groupId = script?.dataset.group;
  const currentKey = script?.dataset.key;
  const group = GROUPS[groupId];
  if (!group) return;

  window.SQLWS_PROTOTYPE_GROUPS = GROUPS;

  try {
    sessionStorage.setItem(`sqlws-proto-${groupId}`, currentKey);
  } catch (error) {
    void error;
  }

  const isProduction = document.querySelector('meta[name="sqlws-env"][content="production"]');
  if (isProduction) return;

  const index = Math.max(0, group.variants.findIndex((v) => v.key === currentKey));
  const at = (offset) => group.variants[(index + offset + group.variants.length) % group.variants.length];

  const go = (variant) => {
    const hash = location.hash && groupId === "articles" ? location.hash : "";
    location.href = `${variant.file}${hash}`;
  };

  const css = `
    .proto-bar{position:fixed;left:50%;bottom:max(14px,env(safe-area-inset-bottom,0px));transform:translateX(-50%);z-index:2147483000;display:flex;align-items:center;gap:4px;padding:5px;border-radius:999px;background:#111;color:#fff;box-shadow:0 8px 28px rgba(0,0,0,.35),0 0 0 2px #ffd400;font:600 14px/1.2 system-ui,-apple-system,"Segoe UI",sans-serif;max-width:calc(100vw - 24px)}
    .proto-bar button{all:unset;cursor:pointer;display:grid;place-items:center;width:40px;height:40px;border-radius:999px;font-size:18px;color:#fff}
    .proto-bar button:hover{background:#333}
    .proto-bar button:focus-visible{outline:2px solid #ffd400;outline-offset:2px}
    .proto-bar .proto-label{padding:0 10px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;min-width:0}
    .proto-bar .proto-tag{color:#ffd400;margin-right:6px}
    @media print{.proto-bar{display:none}}
  `;

  const style = document.createElement("style");
  style.textContent = css;
  document.head.append(style);

  const bar = document.createElement("nav");
  bar.className = "proto-bar";
  bar.setAttribute("aria-label", "Prototype variant switcher");

  const prev = document.createElement("button");
  prev.type = "button";
  prev.textContent = "←";
  prev.title = `Previous variant: ${at(-1).key} (${at(-1).name})`;
  prev.setAttribute("aria-label", prev.title);
  prev.addEventListener("click", () => go(at(-1)));

  const label = document.createElement("span");
  label.className = "proto-label";
  const tag = document.createElement("span");
  tag.className = "proto-tag";
  tag.textContent = `Prototype · ${group.label}`;
  label.append(tag, document.createTextNode(`${at(0).key} (${at(0).name})`));

  const next = document.createElement("button");
  next.type = "button";
  next.textContent = "→";
  next.title = `Next variant: ${at(1).key} (${at(1).name})`;
  next.setAttribute("aria-label", next.title);
  next.addEventListener("click", () => go(at(1)));

  bar.append(prev, label, next);

  const mount = () => document.body.append(bar);
  if (document.body) mount();
  else document.addEventListener("DOMContentLoaded", mount);

  const isTyping = (el) =>
    !!el && (el.closest?.("input, textarea, select, [contenteditable=''], [contenteditable='true']") !== null);

  window.addEventListener("keydown", (event) => {
    if (event.defaultPrevented) return;
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (isTyping(document.activeElement)) return;
    if (event.key === "ArrowLeft") go(at(-1));
    if (event.key === "ArrowRight") go(at(1));
  });
})();
