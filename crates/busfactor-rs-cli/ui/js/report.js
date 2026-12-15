import { KINDS, extKey } from "./model.js";
import { busFactor, renderSettings, renderSummary } from "./summary.js";
import { renderUsers } from "./users.js";
import { remaining, renderGrid, renderLegend } from "./grid.js";
import { renderDetails, renderUserDetails } from "./details.js";

const HINT = `<p class="hint">Click a user or a square to see its details.</p>`;

/** The indices of `items` for which `test` holds. */
function indices(items, test) {
  const found = new Set();
  (items || []).forEach((item, i) => test(item) && found.add(i));
  return found;
}

const hasAuthor = (name) => (item) => item.bus_factor.some((e) => e.author === name);

/** What to highlight for a selected element or user. */
function related(model, selection) {
  const none = () => new Set();
  const out = { users: new Set(), refs: none(), dirs: none(), files: none(), exts: none() };
  if (!selection) return out;
  if (selection.user) {
    for (const k of KINDS) out[k.key] = indices(model[k.key], hasAuthor(selection.user.name));
    return out;
  }
  const item = selection.item;
  out.users = new Set(item.bus_factor.map((e) => e.author));
  switch (item.type) {
    case "reference":
      out.dirs = indices(model.dirs, (d) => d.ref === item.name);
      out.files = indices(model.files, (f) => f.ref === item.name);
      break;
    case "dir":
      out.refs = indices(model.refs, (r) => r.name === item.ref);
      out.files = indices(model.files, (f) => f.dirs.includes(item.name));
      break;
    case "file":
      out.refs = indices(model.refs, (r) => r.name === item.ref);
      out.dirs = indices(model.dirs, (d) => item.dirs.includes(d.name));
      out.exts = indices(model.exts, (e) => e.name === extKey(item.ext));
      break;
    case "ext":
      out.files = indices(model.files, (f) => extKey(f.ext) === item.name);
      break;
  }
  return out;
}

/** Identifies an element across recomputations. */
function itemKey(item) {
  return [item.type, item.ref, item.name, item.dirs && item.dirs[0]].join("\0");
}

/**
 * Renders the model into the page's placeholders (see report.html) and
 * handles selection and bus hitting: removing users and seeing which
 * elements lose their bus factor.
 *
 * Returns `update(model)`, which shows another result of the same history
 * and keeps the removed users and the selection where they still exist.
 */
export function mount(page, initial) {
  const $ = (id) => page.getElementById(id);
  const removed = new Set();
  let model = null;
  let selection = null;
  let hitting = false;

  function update(next) {
    model = next;
    const names = new Set(model.users.map((u) => u.name));
    for (const name of removed) if (!names.has(name)) removed.delete(name);
    if (selection?.user) {
      const user = model.users.find((u) => u.name === selection.user.name);
      selection = user ? { user } : null;
    } else if (selection) {
      const key = itemKey(selection.item);
      const i = (model[selection.kind] || []).findIndex((item) => itemKey(item) === key);
      selection = i < 0 ? null : { kind: selection.kind, i, item: model[selection.kind][i] };
    }

    $("project").textContent = model.project;
    if ($("settings")) $("settings").innerHTML = renderSettings(model);
    $("summary").innerHTML = renderSummary(model);
    $("legend").innerHTML = renderLegend(model.files.some((f) => f.bus_factor.length === 0));
    for (const k of KINDS) {
      $(k.key + "-count").textContent = model[k.key] ? model[k.key].length : "–";
    }
    render();
  }

  function render() {
    const standing = model.users.filter((u) => !removed.has(u.name));
    $("factor").textContent = busFactor(standing);

    $("users").innerHTML = renderUsers(model);
    for (const k of KINDS) {
      $(k.key).innerHTML = model[k.key]
        ? renderGrid(model[k.key], removed)
        : `<p class="empty">This output has no .references.json.</p>`;
    }

    const rel = related(model, selection);
    for (const tile of $("users").querySelectorAll("button.user")) {
      const name = tile.dataset.user;
      tile.classList.toggle("gone", removed.has(name));
      tile.classList.toggle("related", rel.users.has(name));
      tile.classList.toggle("selected", !!selection?.user && selection.user.name === name);
    }
    for (const k of KINDS) {
      for (const cell of $(k.key).querySelectorAll("rect.cell")) {
        const i = +cell.dataset.i;
        cell.classList.toggle("related", rel[k.key].has(i));
        cell.classList.toggle("selected", selection?.kind === k.key && selection.i === i);
      }
    }

    $("details").innerHTML = !selection
      ? HINT
      : selection.user
        ? renderUserDetails(selection.user, model)
        : renderDetails(selection.item, removed);

    $("hit").textContent = hitting ? "Done" : "Hit by a bus";
    $("hit").setAttribute("aria-pressed", String(hitting));
    $("reset").hidden = removed.size === 0;
    $("users").classList.toggle("hitting", hitting);
    $("hit-status").innerHTML = hitStatus();
  }

  function hitStatus() {
    if (hitting && removed.size === 0) return "Click users to remove them.";
    if (removed.size === 0) return "";
    const before = busFactor(model.users);
    const after = busFactor(model.users.filter((u) => !removed.has(u.name)));
    const orphans = model.files.filter(
      (f) => f.bus_factor.length > 0 && remaining(f, removed).length === 0,
    ).length;
    return (
      `Without ${removed.size} user${removed.size === 1 ? "" : "s"}: bus factor ` +
      `${before} → ${after}; <strong>${orphans}</strong> of ${model.files.length} files ` +
      `have nobody left in their bus factor.`
    );
  }

  page.addEventListener("click", (event) => {
    const target = event.target;
    const tile = target.closest && target.closest("button.user");
    if (tile) {
      const user = model.users.find((u) => u.name === tile.dataset.user);
      if (hitting) {
        removed.has(user.name) ? removed.delete(user.name) : removed.add(user.name);
      } else {
        selection = selection?.user === user ? null : { user };
      }
      render();
      return;
    }
    const cell = target.closest && target.closest("rect.cell[data-i]");
    if (cell) {
      const key = cell.closest("[data-kind]").dataset.kind;
      const i = +cell.dataset.i;
      const same = selection?.kind === key && selection.i === i;
      selection = same ? null : { kind: key, i, item: model[key][i] };
      render();
    }
  });
  $("hit").addEventListener("click", () => {
    hitting = !hitting;
    render();
  });
  $("reset").addEventListener("click", () => {
    removed.clear();
    render();
  });

  update(initial);
  return update;
}
