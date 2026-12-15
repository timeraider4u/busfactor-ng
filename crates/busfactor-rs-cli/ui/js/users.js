import { esc, inBusFactor, percent } from "./model.js";

/**
 * One tile per user with a share of the knowledge, in the order of
 * user_relevance.json; users without a share are listed after them.
 */
export function renderUsers(model) {
  const tile = (u) =>
    `<button type="button" class="user${inBusFactor(u) ? " key" : ""}" data-user="${esc(u.name)}" title="${esc(u.name)}: ${esc(percent(u.knowledge))}">` +
    `<span class="name">${esc(u.name)}</span>` +
    `<span class="value">${esc(percent(u.knowledge))}</span>` +
    `<svg class="bar" viewBox="0 0 100 4" preserveAspectRatio="none" aria-hidden="true">` +
    `<rect class="track" width="100" height="4"/><rect class="fill" width="${+u.knowledge}" height="4"/></svg>` +
    `</button>`;
  const active = model.users.filter((u) => inBusFactor(u) || u.knowledge > 0);
  const idle = model.users.filter((u) => !(inBusFactor(u) || u.knowledge > 0));
  let html = `<div class="users">${active.map(tile).join("")}</div>`;
  if (idle.length) {
    html +=
      `<details class="idle"><summary>${idle.length} more with no share of the bus factor knowledge</summary>` +
      `<p>${idle.map((u) => esc(u.name)).join(", ")}</p></details>`;
  }
  return html;
}
