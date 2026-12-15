import { fromOutputFiles } from "./model.js";
import { mount } from "./report.js";

// Entry of the self-contained report: the data sits in the page.
const data = JSON.parse(document.getElementById("busfactor-data").textContent);
mount(document, fromOutputFiles(data.outputs, data.settings));
