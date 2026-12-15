import { KINDS, esc, inBusFactor, label, percent } from "./model.js";
import { itemName, remaining } from "./grid.js";

const TYPES = { reference: "Reference", dir: "Directory", file: "File", ext: "Extension" };
const SLICE_COLOURS = 6;

function row(name, value) {
  return `<dt>${name}</dt><dd>${value}</dd>`;
}

/**
 * Ring chart of shares in percent. Each slice is a dashed circle whose path
 * length is 100, so a dash of k is k percent.
 */
function ring(slices, centre) {
  let offset = 0;
  const arcs = slices.map((s) => {
    const arc =
      `<circle class="${s.cls}" r="40" cx="50" cy="50" pathLength="100" ` +
      `stroke-dasharray="${s.value} ${100 - s.value}" stroke-dashoffset="${-offset}"/>`;
    offset += s.value;
    return arc;
  });
  return (
    `<svg class="ring" viewBox="0 0 100 100" aria-hidden="true">` +
    `<g transform="rotate(-90 50 50)">${arcs.join("")}</g>` +
    `<text x="50" y="47" class="ring-label">Bus factor</text>` +
    `<text x="50" y="66" class="ring-value">${centre}</text></svg>`
  );
}

/** An element's type, place and bus factor, with a ring chart. */
export function renderDetails(item, removed) {
  const meta = [row("Type", TYPES[item.type] || esc(item.type))];
  if (item.ref !== undefined) meta.push(row("Reference", esc(item.ref)));
  if (item.type === "file") meta.push(row("Directory", esc(item.dirs[0])));
  meta.push(row("Name", esc(item.type === "file" ? item.name : itemName(item))));

  const left = remaining(item, removed);
  const sum = left.reduce((t, e) => t + e.knowledge, 0);
  const slices = left.map((e, i) => ({ cls: "s" + (i % SLICE_COLOURS), value: e.knowledge }));
  if (sum < 100) slices.push({ cls: "others", value: 100 - sum });

  const people = item.bus_factor.map((e) => {
    const gone = removed.has(e.author);
    const i = left.indexOf(e);
    const swatch = gone ? "" : `<i class="swatch s${i % SLICE_COLOURS}"></i>`;
    return (
      `<tr${gone ? ' class="gone"' : ""}><td>${swatch}${esc(e.author)}</td>` +
      `<td class="num">${esc(percent(e.knowledge))}</td></tr>`
    );
  });
  return (
    `<dl>${meta.join("")}</dl>` +
    ring(slices, left.length) +
    `<table class="experts"><thead><tr><th>Bus factor</th><th class="num">Knowledge</th></tr></thead>` +
    `<tbody>${people.join("")}</tbody></table>`
  );
}

/** A user's share and the elements whose bus factor includes them. */
export function renderUserDetails(user, model) {
  const counts = KINDS.filter((k) => model[k.key]).map((k) => {
    const n = model[k.key].filter((item) => item.bus_factor.some((e) => e.author === user.name)).length;
    return row(k.title, `${n} of ${model[k.key].length}`);
  });
  return (
    `<dl>${row("Type", "User")}${row("Name", esc(label(user.name)))}` +
    `${row("Knowledge", esc(percent(user.knowledge)))}` +
    `${row("Status", inBusFactor(user) ? "in the bus factor" : "not in the bus factor")}</dl>` +
    `<h3>In the bus factor of</h3><dl>${counts.join("")}</dl>`
  );
}
