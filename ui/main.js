"use strict";

const { convertFileSrc, invoke } = window.__TAURI__.core;
const output = document.querySelector("#output");
const microphone = document.querySelector("#microphone");
const outputControl = document.querySelector("#output-control");
const microphoneControl = document.querySelector("#microphone-control");
const record = document.querySelector("#record");
const recordLabel = document.querySelector("#record-label");
const phaseLabel = document.querySelector("#phase-label");
const timer = document.querySelector("#timer");
const choose = document.querySelector("#choose");
const reset = document.querySelector("#reset-folder");
const refresh = document.querySelector("#refresh");
const open = document.querySelector("#open");
const folderLabel = document.querySelector("#folder");
const message = document.querySelector("#message");
const formats = [...document.querySelectorAll("input[name=format]")];
const modes = [...document.querySelectorAll("input[name=mode]")];
const tabs = [...document.querySelectorAll(".tabs button")];
const views = [...document.querySelectorAll(".view")];
const showHistory = document.querySelector("#show-history");
const playerPanel = document.querySelector("#player-panel");
const player = document.querySelector("#player");
const playerTitle = document.querySelector("#player-title");
const playerFolder = document.querySelector("#player-folder");
const removeRecording = document.querySelector("#remove-recording");
const search = document.querySelector("#history-search");
const historyList = document.querySelector("#history-list");
const historyEmpty = document.querySelector("#history-empty");
const historyMore = document.querySelector("#history-more");

let folder = "";
let defaultFolder = "";
let format = "mp3";
let mode = "system";
let outputId = "";
let microphoneId = "";
let phase = "idle";
let devicesLoaded = false;
let loadingDevices = false;
let view = "capture";
let savedIds = [];
let playing;
let playbackRequest = 0;
let historyRequest = 0;
let historyNext;
let searchTimer;

const labels = {
  idle: "Pronto",
  starting: "Avvio…",
  recording: "In registrazione",
  saving: "Salvataggio…",
  saved: "Registrazione salvata",
  failed: "Registrazione interrotta",
};

function isActive() {
  return ["starting", "recording", "saving"].includes(phase);
}

function render() {
  document.body.dataset.phase = phase;
  phaseLabel.textContent = labels[phase];
  recordLabel.textContent = phase === "recording" ? "STOP" : "REC";
  const needsOutput = mode !== "microphone";
  const needsMicrophone = mode !== "system";
  const ready = devicesLoaded
    && (!needsOutput || validSelection(output))
    && (!needsMicrophone || validSelection(microphone));
  record.disabled = phase !== "recording" && (!ready || !folder || isActive());
  outputControl.hidden = !needsOutput;
  microphoneControl.hidden = !needsMicrophone;
  [output, microphone].forEach((select) => { select.disabled = isActive() || select.options.length <= 1; });
  modes.forEach((radio) => {
    radio.checked = radio.value === mode;
    radio.disabled = isActive();
  });
  formats.forEach((radio) => {
    radio.checked = radio.value === format;
    radio.disabled = isActive();
  });
  choose.disabled = isActive() || !folder;
  reset.disabled = isActive() || !folder || folder === defaultFolder;
  refresh.disabled = isActive() || loadingDevices;
  open.disabled = !folder;
  folderLabel.textContent = folder || "Scegli una cartella";
  document.querySelector("#settings-folder").textContent = folder;
  open.title = folder;
  showHistory.hidden = !savedIds.length || view !== "capture" || isActive();
  showHistory.textContent = savedIds.length > 1 ? "Apri cronologia" : "Ascolta";
  playerPanel.hidden = !playing || isActive();
  syncHistoryControls();
}

function showMessage(text = "", error = false) {
  message.textContent = text;
  message.title = text;
  message.dataset.error = String(error);
}

function formatTime(milliseconds) {
  const seconds = Math.floor(milliseconds / 1000);
  const hours = Math.floor(seconds / 3600);
  const parts = [Math.floor(seconds / 60) % 60, seconds % 60];
  if (hours > 0) parts.unshift(hours);
  return parts.map((value) => String(value).padStart(2, "0")).join(":");
}

function showTime(milliseconds) {
  timer.textContent = formatTime(milliseconds);
}

function validSelection(select) {
  const selected = select.selectedOptions[0];
  return selected && !selected.disabled;
}

function populateDevices(select, list, selected, defaultLabel, emptyLabel) {
  const label = list.default_name
    ? `${defaultLabel} · ${list.default_name}`
    : list.devices.length ? "Scegli un dispositivo" : emptyLabel;
  const automatic = new Option(label, "");
  automatic.disabled = !list.default_name;
  select.replaceChildren(automatic);
  list.devices.forEach((device) => select.add(new Option(device.name, device.id)));
  select.value = list.devices.some((device) => device.id === selected) ? selected : "";
  select.title = select.selectedOptions[0]?.textContent ?? "";
  return select.value;
}

async function loadDevices() {
  if (isActive() || loadingDevices) return;
  loadingDevices = true;
  render();
  try {
    const result = await invoke("devices");
    if (isActive()) return;
    outputId = populateDevices(output, result.outputs, outputId, "Predefinita", "Nessuna uscita audio attiva");
    microphoneId = populateDevices(microphone, result.microphones, microphoneId, "Predefinito", "Nessun microfono attivo");
    devicesLoaded = true;
  } catch (error) {
    devicesLoaded = false;
    showMessage(String(error), true);
  } finally {
    loadingDevices = false;
    render();
  }
}

async function readStatus() {
  try {
    const status = await invoke("recording_status");
    const changed = phase !== status.phase;
    phase = status.phase;
    if (phase === "recording") showTime(status.elapsed_ms);
    if (phase === "saved") {
      const summary = status.files.length === 1
        ? status.files[0].split(/[\\/]/).at(-1)
        : "Due file salvati · Audio PC e microfono";
      savedIds = status.history_ids;
      showTime(status.elapsed_ms);
      showMessage(status.warning ? `${summary} · ${status.warning}` : summary, Boolean(status.warning));
      if (view === "history") void loadHistory();
    }
    if (phase === "failed") showMessage(status.message, true);
    if (changed) render();
    if (isActive()) setTimeout(readStatus, 180);
  } catch (error) {
    showMessage(String(error), true);
    if (isActive()) setTimeout(readStatus, 500);
  }
}

record.addEventListener("click", async () => {
  if (phase === "recording") {
    phase = "saving";
    render();
    try {
      await invoke("stop_recording");
    } catch (error) {
      showMessage(String(error), true);
    }
    return;
  }
  playbackRequest++;
  player.pause();
  phase = "starting";
  savedIds = [];
  showTime(0);
  showMessage();
  render();
  try {
    await invoke("start_recording", { options: captureOptions() });
    await readStatus();
  } catch (error) {
    phase = "failed";
    showMessage(String(error), true);
    render();
  }
});

function captureOptions() {
  return { mode, format, output: outputId || null, microphone: microphoneId || null };
}

async function saveCaptureOptions() {
  try {
    await invoke("set_capture_options", { options: captureOptions() });
  } catch (error) {
    showMessage(String(error), true);
  }
}

output.addEventListener("change", () => {
  outputId = output.value;
  output.title = output.selectedOptions[0].textContent;
  render();
  void saveCaptureOptions();
});
microphone.addEventListener("change", () => {
  microphoneId = microphone.value;
  microphone.title = microphone.selectedOptions[0].textContent;
  render();
  void saveCaptureOptions();
});
modes.forEach((radio) => radio.addEventListener("change", () => {
  mode = radio.value;
  render();
  void saveCaptureOptions();
}));
formats.forEach((radio) => radio.addEventListener("change", () => {
  format = radio.value;
  render();
  void saveCaptureOptions();
}));

choose.addEventListener("click", async () => {
  try {
    const chosen = await invoke("choose_folder");
    if (chosen) {
      folder = chosen;
      render();
    }
  } catch (error) {
    showMessage(String(error), true);
  }
});
reset.addEventListener("click", async () => {
  try {
    folder = await invoke("reset_folder");
    render();
  } catch (error) {
    showMessage(String(error), true);
  }
});
open.addEventListener("click", async () => {
  try {
    await invoke("open_folder");
  } catch (error) {
    showMessage(String(error), true);
  }
});

function setView(next) {
  view = next;
  if (view !== "history") {
    playbackRequest++;
    player.pause();
  }
  views.forEach((section) => { section.hidden = section.id !== `view-${view}`; });
  tabs.forEach((tab) => {
    if (tab.dataset.view === view) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  });
  render();
}

function syncHistoryControls() {
  historyList.querySelectorAll("button").forEach((button) => {
    button.disabled = isActive();
    const active = Number(button.dataset.id) === playing?.id && !player.paused;
    if (active) button.setAttribute("aria-current", "true");
    else button.removeAttribute("aria-current");
    const verb = active ? "Pausa" : "Riproduci";
    button.setAttribute("aria-label", `${verb} ${button.dataset.name}`);
  });
}

const dateFormat = new Intl.DateTimeFormat("it-IT", { dateStyle: "medium", timeStyle: "short" });

function historyRow(item) {
  const row = document.createElement("li");
  const button = document.createElement("button");
  button.type = "button";
  button.className = "history-entry";
  button.dataset.id = item.id;
  button.dataset.name = item.name;
  const icon = document.createElement("span");
  icon.className = "play-symbol";
  icon.setAttribute("aria-hidden", "true");
  const descriptions = document.createElement("span");
  descriptions.className = "entry-labels";
  const name = document.createElement("span");
  name.className = "entry-name";
  name.textContent = item.name;
  const details = document.createElement("span");
  details.className = "entry-details";
  details.textContent = `${item.format.toUpperCase()} · ${item.device} · ${dateFormat.format(item.recorded_at)}`;
  const length = document.createElement("span");
  length.className = "entry-length";
  length.textContent = formatTime(item.duration_ms);
  descriptions.append(name, details);
  button.append(icon, descriptions, length);
  button.title = item.name;
  button.addEventListener("click", () => playRecording(item.id, item.name));
  row.append(button);
  return row;
}

async function loadHistory(before = null) {
  const request = ++historyRequest;
  historyMore.disabled = true;
  try {
    const result = await invoke("history", { before, search: search.value });
    if (request !== historyRequest) return;
    if (before === null) historyList.replaceChildren();
    historyList.append(...result.items.map(historyRow));
    historyEmpty.hidden = historyList.children.length > 0;
    historyEmpty.textContent = search.value.trim()
      ? "Nessuna registrazione corrispondente."
      : "Le registrazioni salvate compariranno qui.";
    historyNext = result.next;
    historyMore.hidden = !historyNext;
    syncHistoryControls();
  } catch (error) {
    if (request === historyRequest) showMessage(String(error), true);
  } finally {
    if (request === historyRequest) historyMore.disabled = false;
  }
}

function clearPlayer() {
  player.pause();
  player.removeAttribute("src");
  player.load();
  playing = undefined;
  render();
}

async function playRecording(id, name) {
  if (isActive()) return;
  const request = ++playbackRequest;
  showMessage();
  if (playing?.id === id && !player.paused) {
    player.pause();
    return;
  }
  try {
    if (playing?.id !== id || !player.getAttribute("src")) {
      if (playing?.id !== id) clearPlayer();
      playing = { id };
      playerTitle.textContent = name || "Registrazione";
      render();
      const path = await invoke("playback_file", { id });
      if (request !== playbackRequest || isActive()) return;
      playerTitle.textContent = path.split(/[\\/]/).at(-1);
      player.src = convertFileSrc(path);
    }
    await player.play();
  } catch (error) {
    if (request === playbackRequest) showMessage(String(error), true);
  }
}

tabs.forEach((tab) => tab.addEventListener("click", () => {
  setView(tab.dataset.view);
  if (view === "history") void loadHistory();
}));
document.querySelector("#show-settings").addEventListener("click", () => setView("settings"));
showHistory.addEventListener("click", () => {
  if (!savedIds.length) return;
  search.value = "";
  setView("history");
  void loadHistory();
  if (savedIds.length === 1) void playRecording(savedIds[0]);
});
search.addEventListener("input", () => {
  historyRequest++;
  clearTimeout(searchTimer);
  historyMore.disabled = true;
  searchTimer = setTimeout(loadHistory, 140);
});
historyMore.addEventListener("click", () => {
  if (historyNext) void loadHistory(historyNext);
});
playerFolder.addEventListener("click", async () => {
  try {
    if (playing) await invoke("recording_folder", { id: playing.id });
  } catch (error) {
    showMessage(String(error), true);
  }
});
removeRecording.addEventListener("click", async () => {
  const id = playing?.id;
  if (!id || !window.confirm("Rimuovere questa voce dalla cronologia? Il file audio resta nella sua cartella.")) return;
  try {
    await invoke("remove_from_history", { id });
    savedIds = savedIds.filter((savedId) => savedId !== id);
    clearPlayer();
    await loadHistory();
  } catch (error) {
    showMessage(String(error), true);
  }
});
["play", "pause", "ended"].forEach((event) => player.addEventListener(event, syncHistoryControls));
player.addEventListener("error", () => {
  if (player.currentSrc && view === "history") showMessage("Impossibile riprodurre questo file.", true);
});
const savedVolume = localStorage.getItem("player-volume");
if (savedVolume !== null && Number(savedVolume) >= 0 && Number(savedVolume) <= 1) player.volume = Number(savedVolume);
player.addEventListener("volumechange", () => { localStorage.setItem("player-volume", player.volume); });

window.addEventListener("focus", loadDevices);
refresh.addEventListener("click", loadDevices);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) loadDevices();
});

async function initialize() {
  render();
  try {
    const settings = await invoke("settings");
    folder = settings.folder;
    defaultFolder = settings.default_folder;
    format = settings.format;
    mode = settings.mode;
    outputId = settings.output ?? "";
    microphoneId = settings.microphone ?? "";
  } catch (error) {
    showMessage(String(error), true);
  }
  await loadDevices();
}

initialize();
