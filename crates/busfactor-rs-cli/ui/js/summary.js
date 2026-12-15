import { esc, inBusFactor, label, listing, percent } from "./model.js";

/** Display names of the metrics, keyed by the old tool's names. */
export const METRICS = {
  last_change: "last change",
  multiple_changes: "multiple changes",
  distinct_changes: "distinct changes",
  weighted_distinct_changes: "weighted distinct changes",
};

export function metricName(metric) {
  return METRICS[metric] || metric;
}

/** The settings line: mode, metric, X and Y, when the report knows them. */
export function renderSettings(model) {
  const s = model.settings;
  if (!s) return "";
  const x = s.x === null ? "1/D" : String(s.x);
  return (
    `Mode: <strong>${esc(s.mode)}</strong> · ` +
    `Metric: <strong>${esc(metricName(s.metric))}</strong> · ` +
    `X = <strong>${esc(x)}</strong> · Y = <strong>${esc(String(s.y))}</strong>`
  );
}

/** The repository's bus factor: the users in it. */
export function busFactor(users) {
  return users.filter(inBusFactor).length;
}

/** The old viewer's summary sentences. */
export function renderSummary(model) {
  const users = model.users;
  const strong = (u) => `<strong>${esc(u.name)}</strong>`;
  const key = users.filter(inBusFactor);
  const max = Math.max(...key.map((u) => u.knowledge));
  const top = key.filter((u) => u.knowledge === max);
  const relied = key.filter((u) => u.knowledge < max);
  const exts = model.topExtensions.map(
    (e) => `<strong>${esc(label(e.name))}</strong> (${esc(percent(e.percentage))})`,
  );

  const parts = [
    `<p><strong>${users.length}</strong> developers contributed to ` +
      `<strong>${model.files.length}</strong> files` +
      (exts.length ? `; the most common extensions are ${listing(exts)}.` : ".") +
      `</p>`,
  ];
  if (top.length) {
    parts.push(
      `<p>The project will have a hard time if ${listing(top.map(strong))} ` +
        `${top.length === 1 ? "is" : "are"} hit by a bus.` +
        (relied.length ? ` It also relies on ${listing(relied.map(strong))}.` : "") +
        `</p>`,
    );
  }
  return parts.join("\n");
}
