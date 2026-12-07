/**
 * Zero-dependency remark plugin that turns fenced ```mermaid code blocks into
 * raw `<div class="mermaid">...</div>` HTML nodes so Mermaid renders client-side
 * without requiring headless Chromium at build time.
 */
function escapeHtml(text) {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

function walk(node) {
  if (!node || !Array.isArray(node.children)) return;
  for (let i = 0; i < node.children.length; i += 1) {
    const child = node.children[i];
    if (child.type === 'code' && child.lang === 'mermaid') {
      node.children[i] = {
        type: 'html',
        value: `<div class="mermaid-shell"><pre class="mermaid">${escapeHtml(child.value)}</pre></div>`,
      };
    } else {
      walk(child);
    }
  }
}

export default function remarkMermaid() {
  return (tree) => {
    walk(tree);
  };
}
