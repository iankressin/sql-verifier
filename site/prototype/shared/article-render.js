(() => {
  const escapeHtml = (text) =>
    String(text)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
      .replaceAll("'", "&#39;");

  const inline = (text) => {
    const parts = String(text).split(/(`[^`]+`)/g);
    return parts
      .map((part) => {
        if (part.startsWith("`") && part.endsWith("`") && part.length > 1) {
          return `<code>${escapeHtml(part.slice(1, -1))}</code>`;
        }
        return escapeHtml(part)
          .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
          .replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+|#[\w-]+)\)/g, (match, label, href) => {
            const external = href.startsWith("http");
            const attrs = external ? ' target="_blank" rel="noopener"' : "";
            return `<a href="${href}"${attrs}>${label}</a>`;
          });
      })
      .join("");
  };

  const slugify = (text) =>
    String(text)
      .toLowerCase()
      .replace(/`/g, "")
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "");

  const headingId = (article, block) => block.id ?? `${article.slug}--${slugify(block.text)}`;

  const blockHtml = (article, block) => {
    switch (block.type) {
      case "p":
        return `<p>${inline(block.text)}</p>`;
      case "h2":
      case "h3": {
        const id = headingId(article, block);
        return `<${block.type} id="${id}">${inline(block.text)}</${block.type}>`;
      }
      case "list": {
        const tag = block.ordered ? "ol" : "ul";
        return `<${tag}>${block.items.map((item) => `<li>${inline(item)}</li>`).join("")}</${tag}>`;
      }
      case "code":
        return `<figure class="code" data-lang="${escapeHtml(block.lang ?? "")}">${
          block.caption ? `<figcaption>${inline(block.caption)}</figcaption>` : ""
        }<pre><code>${escapeHtml(block.code)}</code></pre></figure>`;
      case "note":
        return `<aside class="note${block.tone ? ` note-${escapeHtml(block.tone)}` : ""}">${
          block.title ? `<strong class="note-title">${inline(block.title)}</strong>` : ""
        }<p>${inline(block.text)}</p></aside>`;
      case "table":
        return `<div class="table-scroll"><table><thead><tr>${block.head
          .map((h) => `<th scope="col">${inline(h)}</th>`)
          .join("")}</tr></thead><tbody>${block.rows
          .map((row) => `<tr>${row.map((cell) => `<td>${inline(cell)}</td>`).join("")}</tr>`)
          .join("")}</tbody></table></div>`;
      case "quote":
        return `<blockquote><p>${inline(block.text)}</p></blockquote>`;
      default:
        return "";
    }
  };

  const renderBody = (article) => article.body.map((block) => blockHtml(article, block)).join("\n");

  const headings = (article) =>
    article.body
      .filter((block) => block.type === "h2")
      .map((block) => ({ id: headingId(article, block), text: block.text }));

  const plainText = (article) =>
    [article.title, article.summary, ...(article.tldr ?? [])]
      .concat(
        article.body.map((block) => {
          if (block.type === "list") return block.items.join(" ");
          if (block.type === "table") return [...block.head, ...block.rows.flat()].join(" ");
          if (block.type === "code") return block.code;
          return block.text ?? "";
        }),
      )
      .join(" ");

  const wordCount = (article) => plainText(article).split(/\s+/).filter(Boolean).length;

  const minutes = (article) => Math.max(1, Math.round(wordCount(article) / 220));

  window.SQLWS_RENDER = { escapeHtml, inline, slugify, renderBody, headings, plainText, wordCount, minutes };
})();
