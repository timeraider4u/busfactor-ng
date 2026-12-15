// The report's input: the old tool's output files, as one object.
//
// Every view takes this model and returns HTML or SVG text, without touching
// the DOM, so the CLI's report and the v2 browser UI share them. Numbers are
// shown exactly as they appear in the JSON files.

/** Builds the model from the old JSON files, keyed by file name. */
export function fromOutputFiles(outputs, settings) {
  const get = (file, key) => (outputs[file] ? outputs[file][key] : null);
  return {
    project: get("project_info.json", "project_info").name,
    users: get("user_relevance.json", "user_relevance"),
    // Missing from the baseline runs in old-busfactor-podman/output.
    refs: get(".references.json", "references"),
    dirs: get("dirs.json", "dirs"),
    files: get("files.json", "files"),
    exts: get("exts.json", "exts"),
    topExtensions: get("extension_relevance.json", "extension_relevance"),
    settings: settings || null,
  };
}

/** The element lists, in display order. `key` names the model field. */
export const KINDS = [
  { key: "refs", type: "reference", title: "Branches and tags" },
  { key: "dirs", type: "dir", title: "Directories" },
  { key: "files", type: "file", title: "Files" },
  { key: "exts", type: "ext", title: "Extensions" },
];

export function inBusFactor(user) {
  return user.status === "in bus factor";
}

/** A file's path: its innermost directory plus its name. */
export function filePath(file) {
  const dir = file.dirs && file.dirs[0];
  return !dir || dir === "/" ? file.name : dir + file.name;
}

/** Shown for the empty extension and the empty name. */
export function label(name) {
  return name === "" ? "(none)" : name;
}

/** The exts.json key of a file's extension: last segment, lowercase. */
export function extKey(ext) {
  return ext.split(".").pop().toLowerCase();
}

/** A JSON number as the old viewer showed it, plus "%". */
export function percent(n) {
  return String(n) + "%";
}

const ESCAPES = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };

/** Escapes text for HTML and SVG content and attribute values. */
export function esc(text) {
  return String(text).replace(/[&<>"']/g, (c) => ESCAPES[c]);
}

/** "a", "a and b", "a, b and c". Items are HTML already. */
export function listing(items) {
  if (items.length <= 1) return items.join("");
  return items.slice(0, -1).join(", ") + " and " + items[items.length - 1];
}
