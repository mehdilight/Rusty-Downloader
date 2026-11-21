"use strict";

const $ = id => document.getElementById(id);

async function activeTab() {
    // `popup.html?tab=<id>` shows a given tab (for opening the popup as a page while debugging).
    const forced = Number(new URLSearchParams(location.search).get("tab"));
    if (forced) return chrome.tabs.get(forced);
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    return tab;
}

function iconFor(name) {
    return /\.(mp3|m4a|aac|ogg|opus|flac|wav)$/i.test(name) ? "icons/ui/music.svg" : "icons/ui/video.svg";
}

function say(text) {
    const m = $("message");
    m.textContent = text;
    m.hidden = !text;
}

function renderMedia(videos) {
    const list = $("media");
    list.replaceChildren();
    $("media-empty").hidden = videos.length > 0;
    for (const v of videos) {
        const li = document.createElement("li");
        li.className = "item";
        li.title = "Download with Rusty Downloader";
        li.innerHTML = `
            <span class="tile"><span class="icon"></span></span>
            <span class="item-text"><div class="item-name"></div><div class="item-info"></div></span>
            <span class="get"><span class="icon" style="--icon: url(icons/ui/download.svg)"></span></span>`;
        li.querySelector(".tile .icon").style.setProperty("--icon", `url(${iconFor(v.text)})`);
        li.querySelector(".item-name").textContent = v.text;
        li.querySelector(".item-info").textContent = v.info || "";
        li.addEventListener("click", async () => {
            const r = await chrome.runtime.sendMessage({ type: "pickVideo", id: v.id });
            if (r?.ok) window.close();
            else say("Couldn’t reach Rusty Downloader.");
        });
        list.appendChild(li);
    }
}

async function refresh() {
    const tab = await activeTab();
    const state = await chrome.runtime.sendMessage({ type: "state", tabId: tab?.id });
    const status = $("status");
    status.classList.toggle("on", state.connected && state.enabled);
    $("status-text").textContent = !state.connected
        ? "Not running"
        : !state.enabled
            ? "Paused — the browser keeps its downloads"
            : `Connected${state.appVersion ? " · " + state.appVersion : ""}`;
    $("enabled").checked = state.enabled;
    $("offline").hidden = state.connected;
    $("media-section").hidden = !state.connected;
    $("grab").disabled = !state.connected || !tab || !/^https?:/.test(tab.url || "");
    $("open").disabled = !state.connected;
    renderMedia(state.videos || []);
}

$("enabled").addEventListener("change", async e => {
    await chrome.runtime.sendMessage({ type: "setEnabled", value: e.target.checked });
    refresh();
});

$("grab").addEventListener("click", async () => {
    const tab = await activeTab();
    const r = await chrome.runtime.sendMessage({ type: "grabLinks", tabId: tab.id });
    if (r?.ok && r.count > 0) window.close();
    else if (r?.ok) say("No downloadable files are linked on this page.");
    else say("Couldn’t read this page.");
});

$("open").addEventListener("click", async () => {
    await chrome.runtime.sendMessage({ type: "showApp" });
    window.close();
});

refresh();
