// Entry of the `serve` page: asks the server to recompute the bus factor of
// the shown history whenever the mode, the metric, X or Y change. The server
// reads another repository when one is entered, and the page follows its
// progress; a history file opened here is uploaded to the server.
//
// Not part of the self-contained report, which has no server to ask.

import { fromOutputFiles } from "./model.js";
import { metricName } from "./summary.js";
import { mount } from "./report.js";

const $ = (id) => document.getElementById(id);
const data = JSON.parse($("busfactor-data").textContent);

/** The server's number of the shown history. */
let history = null;
let update = null;
let scheduled = false;
/** The number of the latest compute request; older answers are ignored. */
let latest = 0;
/** The latest recomputation, done when its answer is shown or ignored. */
let computing = Promise.resolve();
/** Said after the computing time: where the history came from. */
let origin = "";
/** The analysis the page waits for, if any. */
let pending = null;

// `#check` makes the page step through its controls and log what it shows
// (see scripts/serve-check.sh). `#check=<JSON>` first enters the repository
// that the JSON names (source, ref, depth) as a user would, twice: the second
// time it must come from the cache.
const CHECK = location.hash.startsWith("#check");
const CHECK_SOURCE = location.hash.startsWith("#check=")
  ? JSON.parse(decodeURIComponent(location.hash.slice("#check=".length)))
  : null;
const report = (text) => console.log(`busfactor-rs check: ${text}`);

function say(text, error = false) {
  $("status").textContent = text;
  $("status").classList.toggle("error", error);
  if (error && CHECK) report(`error ${text}`);
}

function fillControls() {
  const option = (value, text) => new Option(text, value);
  $("mode").replaceChildren(...data.modes.map((m) => option(m, m)));
  $("metric").replaceChildren(...data.metrics.map((m) => option(m, metricName(m))));
  const s = data.settings;
  $("mode").value = s.mode;
  $("metric").value = s.metric;
  $("x").value = s.x === null ? "" : String(s.x);
  $("y").value = String(s.y);
}

/** Posts `body` as JSON and returns the answer's JSON; throws the error
 * the server gave. */
async function post(path, body, type = "application/json") {
  const response = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": type },
    body: type === "application/json" ? JSON.stringify(body) : body,
  });
  const contentType = response.headers.get("Content-Type") ?? "";
  if (!contentType.startsWith("application/json")) {
    throw new Error(`${path}: ${response.status} ${await response.text()}`);
  }
  const answer = await response.json();
  if (!response.ok) throw new Error(answer.error ?? `${path}: ${response.status}`);
  return answer;
}

/** Shows history `number` of the server. */
function show(number, from = "") {
  history = number;
  origin = from;
  $("again").hidden = true;
  return recompute();
}

/** Uploads a history file from disk to the server and shows it. */
async function upload(file) {
  say(`Sending ${file.name} to the server…`);
  const answer = await post("histories", file, "application/octet-stream");
  await show(answer.history, ` From ${file.name}.`);
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const count = (n) => n.toLocaleString("en");

/** Shows how far the server's analysis is. */
function showProgress(status) {
  const bar = $("progress");
  const seconds = `${Math.round(status.seconds)} s`;
  let text = `Starting on ${status.source}…`;
  let total = null;
  if (status.stage === "cloning") {
    text = `Cloning ${status.source}`;
    if (status.task) text += `: ${status.task} ${status.amount}`;
    total = status.total;
  } else if (status.stage === "reading") {
    text = `Reading the commits of ${status.source}: ${count(status.done)} of ${count(status.total)}`;
    total = status.total;
  }
  bar.hidden = false;
  if (total) {
    bar.max = total;
    bar.value = status.done;
  } else {
    bar.removeAttribute("value");
  }
  say(`${text} · ${seconds}`);
}

/** Asks the server to read the repository of the form, follows its
 * progress and loads the history; returns the final status. */
async function analyze(again) {
  const depth = $("depth").value.trim();
  const request = {
    source: $("source").value.trim(),
    ref: $("ref").value.trim() || null,
    depth: depth === "" ? null : Number(depth),
    again,
  };
  if (!request.source) {
    say("Enter a repository URL, or the path of a repository on this machine.", true);
    return null;
  }
  $("again").hidden = true;
  $("analyze-button").disabled = true;
  try {
    const response = await fetch("analysis", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(request),
    });
    let status = await response.json();
    if (response.status === 409) {
      say(`Waiting for the analysis of ${status.source}, which is still running…`);
    } else if (!response.ok && status.state !== "failed") {
      throw new Error(`${response.status} ${response.statusText}`);
    }
    while (status.state === "running") {
      showProgress(status);
      await sleep(200);
      status = await (await fetch("analysis")).json();
    }
    $("progress").hidden = true;
    if (status.state === "failed") {
      say(status.error, true);
      return status;
    }
    const from = status.cached
      ? " Read earlier: this server keeps every history it read."
      : status.kept
        ? ` Read in ${Math.round(status.seconds)} s from the clone kept earlier.`
        : ` Read in ${Math.round(status.seconds)} s.`;
    await show(status.history, from);
    $("again").hidden = !(status.cached || status.kept);
    return status;
  } finally {
    $("progress").hidden = true;
    $("analyze-button").disabled = false;
  }
}

/** Runs `analyze` unless one is running, and reports its errors. */
function startAnalysis(again) {
  if (pending) return pending;
  pending = analyze(again)
    .catch((e) => {
      say(String(e), true);
      return null;
    })
    .finally(() => {
      pending = null;
    });
  return pending;
}

/** Asks the server for the bus factor with the controls' settings and shows
 * it, unless a newer request was sent meanwhile. */
async function recompute() {
  if (history === null) return;
  if (!$("controls").checkValidity()) {
    say("X and Y must be numbers between 0 and 1; X may be empty for 1/D.", true);
    return;
  }
  const x = $("x").value.trim();
  const settings = {
    mode: $("mode").value,
    metric: $("metric").value,
    x: x === "" ? null : Number(x),
    y: Number($("y").value),
  };
  const id = ++latest;
  const started = performance.now();
  const result = await post("compute", { history, ...settings });
  if (id !== latest) return;
  const outputs = {};
  for (const [name, text] of Object.entries(result.files)) outputs[name] = JSON.parse(text);
  const model = fromOutputFiles(outputs, settings);
  document.title = `Bus factor of ${result.project}`;
  $("project").textContent = result.project;
  document.body.classList.remove("empty");
  if (update) update(model);
  else update = mount(document, model);
  const ms = Math.round(performance.now() - started);
  let text = `${result.reference} · computed by the server in ${ms} ms.${origin}`;
  if (result.stop) {
    text +=
      ` Stopped at ${result.stop.file} after ${model.files.length} files, as Gitana's ` +
      `export did: commit ${result.stop.commit.slice(0, 10)} has an author or committer ` +
      `without email. Fixed mode reads every file.`;
  }
  say(text);
}

/** Recomputes once per frame, however many inputs changed. */
function schedule() {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(() => {
    scheduled = false;
    computing = recompute().catch((e) => say(String(e), true));
  });
}

/** Sets every mode and metric through the controls, as a user would. */
async function check() {
  const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
  for (const mode of data.modes) {
    for (const metric of data.metrics) {
      $("mode").value = mode;
      $("metric").value = metric;
      $("metric").dispatchEvent(new Event("input"));
      await frame();
      await computing;
      const files = $("files").querySelectorAll("rect.cell").length;
      report(`${mode} ${metric} factor=${$("factor").textContent} files=${files}`);
    }
  }
}

/** Enters the repository of `#check=` and reports whether it was cached. */
async function checkAnalysis() {
  $("source").value = CHECK_SOURCE.source;
  $("ref").value = CHECK_SOURCE.ref ?? "";
  $("depth").value = CHECK_SOURCE.depth ?? "";
  $("analyze").requestSubmit();
  const status = await pending;
  if (!status || status.state !== "done") throw new Error(status ? status.error : "no analysis");
  report(`analyzed cached=${status.cached}`);
}

async function main() {
  fillControls();
  for (const id of ["mode", "metric", "x", "y"]) $(id).addEventListener("input", schedule);
  $("controls").addEventListener("submit", (event) => event.preventDefault());
  if (data.source) {
    $("source").value = data.source.source;
    $("ref").value = data.source.ref ?? "";
    $("depth").value = data.source.depth ?? "";
  }
  $("history-file").addEventListener("change", async (event) => {
    const file = event.target.files[0];
    if (!file) return;
    try {
      await upload(file);
    } catch (e) {
      say(`${file.name}: ${e.message ?? e}`, true);
    }
  });
  $("analyze").addEventListener("submit", (event) => {
    event.preventDefault();
    startAnalysis(false);
  });
  $("again").addEventListener("click", () => startAnalysis(true));
  if (CHECK_SOURCE) {
    await checkAnalysis();
    await check();
    await checkAnalysis();
    report("done");
    return;
  }
  if (data.history === null) {
    say("Enter a repository URL, or the path of a repository on this machine.");
    $("source").focus();
    return;
  }
  await show(data.history);
  if (CHECK) {
    await check();
    report("done");
  }
}

main().catch((e) => say(String(e), true));
