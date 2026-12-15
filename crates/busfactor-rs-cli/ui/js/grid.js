import { esc, filePath, label } from "./model.js";

/** The bus factor members of an element still standing after `removed`. */
export function remaining(item, removed) {
  return item.bus_factor.filter((e) => !removed.has(e.author));
}

/** Colour class by bus factor size: 0 (nobody left), 1, 2, 3 or more. */
export function sizeClass(n) {
  return "bf" + Math.min(n, 3);
}

/** The name an element is shown under. */
export function itemName(item) {
  return item.type === "file" ? filePath(item) : label(item.name);
}

const CELL = 10;
const GAP = 2;

/**
 * One square per element, coloured by its bus factor; `data-i` is the
 * element's index in its list.
 */
export function renderGrid(items, removed) {
  if (!items.length) return `<p class="empty">None.</p>`;
  const cols = Math.min(60, Math.max(20, Math.ceil(Math.sqrt(items.length * 4))));
  const rows = Math.ceil(items.length / cols);
  const step = CELL + GAP;
  const cells = items.map((item, i) => {
    const n = remaining(item, removed).length;
    const x = (i % cols) * step;
    const y = Math.floor(i / cols) * step;
    return (
      `<rect class="cell ${sizeClass(n)}" data-i="${i}" x="${x}" y="${y}" width="${CELL}" height="${CELL}" rx="1.5">` +
      `<title>${esc(itemName(item))} · bus factor ${n}</title></rect>`
    );
  });
  return (
    `<svg class="grid" viewBox="-1 -1 ${cols * step} ${rows * step}" role="img">` +
    cells.join("") +
    `</svg>`
  );
}

/** The colour key for the grids. */
export function renderLegend() {
  const entry = (n, text) =>
    `<span><svg viewBox="0 0 10 10" aria-hidden="true"><rect class="cell ${sizeClass(n)}" width="10" height="10" rx="1.5"/></svg>${text}</span>`;
  return (
    `<div class="legend">Bus factor: ${entry(1, "1")}${entry(2, "2")}${entry(3, "3 or more")}` +
    `${entry(0, "nobody left")}</div>`
  );
}
