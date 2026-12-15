// Entry of the `serve` page: loads a history file into the WebAssembly core
// and recomputes the bus factor whenever the mode, the metric, X or Y change.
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

// `#check` makes the page step through its controls and log what it shows
// (see scripts/serve-check.sh).
const CHECK = location.hash === "#check";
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

async function load(blob, name) {
  say(`Reading ${name}…`);
  const text = await historyText(blob);
  const next = new wasm.Analysis(text);
  if (analysis) analysis.free();
  analysis = next;
  document.title = `Bus factor of ${analysis.project}`;
  recompute();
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
  let text = `${analysis.reference} · computed in ${ms} ms.`;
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
  report("done");
}

async function main() {
  fillControls();
  for (const id of ["mode", "metric", "x", "y"]) $(id).addEventListener("input", schedule);
  $("controls").addEventListener("submit", (event) => event.preventDefault());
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
  const response = await fetch("history");
  if (!response.ok) throw new Error(`history: ${response.status} ${response.statusText}`);
  await load(await response.blob(), "the history");
  if (CHECK) await check();
}

main().catch((e) => say(String(e), true));
