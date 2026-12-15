// Entry of the `serve` page: loads a history file into the WebAssembly core
// and recomputes the bus factor whenever the mode, the metric, X or Y change.
// The server reads another repository when one is entered, and the page
// follows its progress.
//
// Not part of the self-contained report, so it may import the WebAssembly
// package, which only a server can deliver.

import { fromOutputFiles } from "./model.js";
import { metricName } from "./summary.js";
import { mount } from "./report.js";

const $ = (id) => document.getElementById(id);
const data = JSON.parse($("busfactor-data").textContent);

let wasm = null;
let analysis = null;
let update = null;
let scheduled = false;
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

/** The text of a history file, gzip-compressed or not. */
async function historyText(blob) {
  const head = new Uint8Array(await blob.slice(0, 2).arrayBuffer());
  if (head[0] !== 0x1f || head[1] !== 0x8b) return blob.text();
  return new Response(blob.stream().pipeThrough(new DecompressionStream("gzip"))).text();
}

async function load(blob, name, from = "") {
  say(`Reading ${name}…`);
  const text = await historyText(blob);
  const next = new wasm.Analysis(text);
  if (analysis) analysis.free();
  analysis = next;
  origin = from;
  $("again").hidden = true;
  document.title = `Bus factor of ${analysis.project}`;
  $("project").textContent = analysis.project;
  document.body.classList.remove("empty");
  recompute();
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
    const history = await fetch(status.history);
    if (!history.ok) throw new Error(`${status.history}: ${history.status}`);
    const from = status.cached
      ? " Read earlier: this server keeps every history it read."
      : ` Read in ${Math.round(status.seconds)} s.`;
    await load(await history.blob(), status.source, from);
    $("again").hidden = !status.cached;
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

function recompute() {
  if (!analysis) return;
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
  const started = performance.now();
  const result = JSON.parse(
    analysis.compute(settings.mode, settings.metric, settings.x ?? undefined, settings.y),
  );
  const outputs = {};
  for (const [name, text] of Object.entries(result.files)) outputs[name] = JSON.parse(text);
  const model = fromOutputFiles(outputs, settings);
  if (update) update(model);
  else update = mount(document, model);
  const ms = Math.round(performance.now() - started);
  let text = `${analysis.reference} · computed in ${ms} ms.${origin}`;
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
    try {
      recompute();
    } catch (e) {
      say(String(e), true);
    }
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
      await frame();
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
  if (!data.wasm) {
    say(
      "This busfactor-rs was built without its WebAssembly package: run " +
        "scripts/build-wasm.sh, then build busfactor-rs again.",
      true,
    );
    return;
  }
  wasm = await import("../pkg/busfactor_rs_wasm.js");
  await wasm.default();
  $("history-file").addEventListener("change", async (event) => {
    const file = event.target.files[0];
    if (!file) return;
    try {
      await load(file, file.name);
    } catch (e) {
      say(`${file.name}: ${e}`, true);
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
  if (!data.history) {
    say("Enter a repository URL, or the path of a repository on this machine.");
    $("source").focus();
    return;
  }
  const response = await fetch(data.history);
  if (!response.ok) throw new Error(`${data.history}: ${response.status} ${response.statusText}`);
  await load(await response.blob(), "the history");
  if (CHECK) {
    await check();
    report("done");
  }
}

main().catch((e) => say(String(e), true));
