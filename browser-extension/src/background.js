// Rusty Downloader browser extension: background script, shared by Chrome (service worker) and
// Firefox (event page).
//
// It talks to the app's local endpoint (http://127.0.0.1:8597), which speaks the protocol of the
// XDM extension. What it does:
//   * takes over file downloads of the types the app asks for (`fileExts`), replaying them with the
//     request headers and cookies the browser used, so logins and signed links keep working;
//   * reports media responses (videos, audio, HLS playlists) the page loads, which the app lists in
//     the popup;
//   * adds "Download with Rusty Downloader" to the context menu of links and media, and "Download
//     all links" to pages.
//
// Every listener is registered synchronously at the top level, as a Manifest V3 service worker must,
// and the state the worker needs after waking (the app's settings) lives in storage.session.

"use strict";

const APP = "http://127.0.0.1:8597";
const IS_FIREFOX = typeof browser !== "undefined" && typeof browser.runtime?.getBrowserInfo === "function";
const EXT_HEADERS = {
    "Content-Type": "application/json",
    "X-Rusty-Extension": (IS_FIREFOX ? "firefox/" : "chrome/") + chrome.runtime.getManifest().version,
};
const REQUEST_TIMEOUT_MS = 5000;
/** How long a seen request is remembered for a download that follows it. */
const OBSERVED_TTL_MS = 2 * 60 * 1000;
const OBSERVED_MAX = 500;
/** Media segments are never offered on their own: the app gets the playlist instead. */
const SEGMENT_EXTS = new Set(["TS", "M4S", "M4F", "KEY"]);
const SEGMENT_TYPES = ["video/mp2t", "video/iso.segment", "audio/mp2t"];

// ---------------------------------------------------------------------------------------------
// State

/** The app's last answer to /sync (see ConfigDto in rdm-integration), or null. */
let config = null;
let connected = false;
/** Whether the user has capture switched on in the popup. */
let enabled = true;
/** Requests seen in the last minutes: URL -> { method, headers, tabId, at }. */
const observed = new Map();
/** Media URLs already reported, so range requests of one video are reported once. */
const reported = new Set();
/** Downloads handed back to the browser because the app could not take them: never captured again. */
const passThrough = new Set();

const ready = (async () => {
    try {
        const local = await chrome.storage.local.get({ enabled: true });
        enabled = local.enabled !== false;
        if (chrome.storage.session) {
            const s = await chrome.storage.session.get({ config: null, connected: false });
            config = s.config;
            connected = s.connected;
        }
    } catch (e) {
        console.warn("Could not load state", e);
    }
    if (!config) {
        await sync();
    }
})();

// ---------------------------------------------------------------------------------------------
// Talking to the app

async function request(path, body) {
    const init = body === undefined
        ? { method: "GET", headers: EXT_HEADERS }
        : { method: "POST", headers: EXT_HEADERS, body: JSON.stringify(body) };
    init.signal = AbortSignal.timeout(REQUEST_TIMEOUT_MS);
    const response = await fetch(APP + path, init);
    if (!response.ok) {
        throw new Error(`${path}: HTTP ${response.status}`);
    }
    const text = await response.text();
    await setConnected(true);
    // Every reply carries the current settings and video list.
    if (text) {
        await applyConfig(JSON.parse(text));
    }
}

/** Asks the app for its settings; true when it answered. */
async function sync() {
    try {
        await request("/sync");
        return true;
    } catch (e) {
        await setConnected(false);
        return false;
    }
}

/** Sends a message to the app; true when it was delivered. */
async function post(path, body) {
    try {
        await request(path, body);
        return true;
    } catch (e) {
        console.warn("Rusty Downloader is not reachable", path, e.message);
        await setConnected(false);
        return false;
    }
}

async function setConnected(value) {
    if (connected === value) return;
    connected = value;
    if (chrome.storage.session) await chrome.storage.session.set({ connected });
    await updateBadges();
}

async function applyConfig(c) {
    config = c;
    if (chrome.storage.session) await chrome.storage.session.set({ config: c });
    await updateBadges();
}

function capturing() {
    return enabled && connected && config && config.enabled !== false;
}

// ---------------------------------------------------------------------------------------------
// Helpers

/** The upper-case extension of a URL's path or a file name, without the dot. */
function extensionOf(value) {
    if (!value) return null;
    let path = value;
    try {
        path = new URL(value).pathname;
    } catch (_) { /* a file name */ }
    const m = /\.([A-Za-z0-9]{1,10})$/.exec(path.split(/[?#]/)[0]);
    return m ? m[1].toUpperCase() : null;
}

function baseName(path) {
    return path ? path.split(/[\\/]/).pop() : "";
}

function isHttp(url) {
    return typeof url === "string" && /^https?:\/\//i.test(url);
}

function hostBlocked(url) {
    let host = "";
    try {
        host = new URL(url).hostname;
    } catch (_) {
        return true;
    }
    return (config?.blockedHosts || []).some(b => b && (host === b || host.endsWith("." + b)));
}

function isAppUrl(url) {
    return url.startsWith(APP + "/") || url.startsWith("http://localhost:8597/");
}

async function cookiesFor(url, storeId) {
    try {
        const query = { url };
        if (storeId) query.storeId = storeId;
        const cookies = await chrome.cookies.getAll(query);
        return cookies.map(c => `${c.name}=${c.value}`).join("; ");
    } catch (_) {
        return "";
    }
}

/** The cookie store of a tab, so a private window sends its own cookies. */
async function storeOfTab(tabId) {
    if (tabId === undefined || tabId < 0) return undefined;
    try {
        const stores = await chrome.cookies.getAllCookieStores();
        return stores.find(s => s.tabIds.includes(tabId))?.id;
    } catch (_) {
        return undefined;
    }
}

function headerMap(headers) {
    const map = {};
    for (const h of headers || []) {
        if (h.value === undefined) continue;
        (map[h.name] = map[h.name] || []).push(h.value);
    }
    return map;
}

function headerValue(headers, name) {
    const h = (headers || []).find(h => h.name.toLowerCase() === name);
    return h ? h.value : undefined;
}

// ---------------------------------------------------------------------------------------------
// Watching requests: headers for downloads, and media detection

function remember(url, entry) {
    observed.delete(url);
    observed.set(url, entry);
    if (observed.size > OBSERVED_MAX) {
        observed.delete(observed.keys().next().value);
    }
}

function recall(url) {
    const e = url && observed.get(url);
    if (!e) return null;
    if (Date.now() - e.at > OBSERVED_TTL_MS) {
        observed.delete(url);
        return null;
    }
    return e;
}

const REQUEST_FILTER = { urls: ["http://*/*", "https://*/*"] };

const sendHeadersOptions = ["requestHeaders"];
if (chrome.webRequest.OnSendHeadersOptions?.EXTRA_HEADERS) sendHeadersOptions.push("extraHeaders");
chrome.webRequest.onSendHeaders.addListener(details => {
    if (isAppUrl(details.url)) return;
    remember(details.url, {
        method: details.method,
        headers: headerMap(details.requestHeaders),
        tabId: details.tabId,
        at: Date.now(),
    });
}, REQUEST_FILTER, sendHeadersOptions);

// A download's final URL is reached through redirects: remember the original request under it too.
chrome.webRequest.onBeforeRedirect.addListener(details => {
    const e = recall(details.url);
    if (e) remember(details.redirectUrl, { ...e, at: Date.now() });
}, REQUEST_FILTER);

const headersReceivedOptions = ["responseHeaders"];
if (chrome.webRequest.OnHeadersReceivedOptions?.EXTRA_HEADERS) headersReceivedOptions.push("extraHeaders");
chrome.webRequest.onHeadersReceived.addListener(details => {
    onResponse(details).catch(e => console.warn("media check failed", e));
}, REQUEST_FILTER, headersReceivedOptions);

/** Reports a response to the app when it is media the user may want to download. */
async function onResponse(details) {
    if (details.tabId < 0 || isAppUrl(details.url) || reported.has(details.url)) return;
    if (details.statusCode < 200 || details.statusCode > 299) return;
    await ready;
    if (!capturing()) return;
    const contentType = (headerValue(details.responseHeaders, "content-type") || "").toLowerCase();
    const ext = extensionOf(details.url);
    if ((ext && SEGMENT_EXTS.has(ext)) || SEGMENT_TYPES.some(t => contentType.includes(t))) return;
    const mediaExts = (config.requestFileExts || []).map(e => e.replace(/^\./, "").toUpperCase());
    const byExt = ext && mediaExts.includes(ext);
    const byType = contentType && (config.mediaTypes || []).some(t => contentType.includes(t.toLowerCase()));
    if (!byExt && !byType) return;
    if (hostBlocked(details.url)) return;

    reported.add(details.url);
    if (reported.size > 2000) reported.clear();
    let tab = null;
    try {
        tab = await chrome.tabs.get(details.tabId);
    } catch (_) { /* the tab closed */ }
    const seen = recall(details.url);
    const length = Number(headerValue(details.responseHeaders, "content-length")) || undefined;
    await post("/media", {
        url: details.url,
        method: details.method,
        requestHeaders: seen?.headers,
        responseHeaders: headerMap(details.responseHeaders),
        cookie: await cookiesFor(details.url, tab ? await storeOfTab(tab.id) : undefined),
        tabId: String(details.tabId),
        tabUrl: tab?.url,
        tabTitle: tab?.title,
        referer: tab?.url,
        userAgent: navigator.userAgent,
        mimeType: contentType || undefined,
        fileSize: length,
        resourceType: details.type,
    });
}

// ---------------------------------------------------------------------------------------------
// Taking over downloads

/** Whether the app should download `item` instead of the browser. */
async function shouldTakeOver(item) {
    await ready;
    if (!enabled) return false;
    if (!connected && !(await sync())) return false;
    if (!capturing()) return false;
    const url = item.finalUrl || item.url;
    if (passThrough.delete(item.url) || passThrough.delete(url)) return false;
    if (!isHttp(url) || hostBlocked(url)) return false;
    const seen = recall(url) || recall(item.url);
    // A POST (a form that answers with a file) cannot be replayed by the app.
    if (seen && seen.method !== "GET") return false;
    const exts = (config.fileExts || []).map(e => e.toUpperCase());
    const ext = extensionOf(item.filename) || extensionOf(url);
    return !!ext && exts.includes(ext);
}

/** Cancels the browser's download and hands it to the app; restarts it in the browser on failure. */
async function takeOver(item) {
    const url = item.finalUrl || item.url;
    try {
        await chrome.downloads.cancel(item.id);
        await chrome.downloads.erase({ id: item.id });
    } catch (_) { /* already gone */ }
    const seen = recall(url) || recall(item.url);
    const store = await storeOfTab(seen?.tabId);
    const size = item.totalBytes > 0 ? item.totalBytes : item.fileSize > 0 ? item.fileSize : undefined;
    const sent = await post("/download", {
        url,
        filename: baseName(item.filename) || undefined,
        fileSize: size,
        mimeType: item.mime || undefined,
        requestHeaders: seen?.headers,
        cookie: await cookiesFor(url, store),
        referer: item.referrer || undefined,
        tabUrl: item.referrer || undefined,
        userAgent: navigator.userAgent,
        sourceUrl: item.url !== url ? item.url : undefined,
    });
    if (!sent) {
        // The app went away between the check and now: the browser downloads it after all, and
        // this download is let through rather than captured again.
        passThrough.add(url);
        await chrome.downloads.download({ url }).catch(() => passThrough.delete(url));
    }
}

if (chrome.downloads.onDeterminingFilename) {
    // Chrome: decide before the file is created. Returning true keeps the download waiting for
    // suggest(), which is called exactly once on every path.
    chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
        shouldTakeOver(item).then(take => {
            suggest();
            if (take) takeOver(item);
        }, () => suggest());
        return true;
    });
} else {
    // Firefox has no onDeterminingFilename: cancel right after the download starts.
    chrome.downloads.onCreated.addListener(item => {
        shouldTakeOver(item).then(take => {
            if (take) takeOver(item);
        });
    });
}

// ---------------------------------------------------------------------------------------------
// Context menus

function createMenus() {
    chrome.contextMenus.removeAll(() => {
        chrome.contextMenus.create({ id: "rd-link", title: "Download Link with Rusty Downloader", contexts: ["link"] });
        chrome.contextMenus.create({ id: "rd-media", title: "Download Media with Rusty Downloader", contexts: ["video", "audio"] });
        chrome.contextMenus.create({ id: "rd-all", title: "Download All Files on This Page…", contexts: ["page"] });
    });
}

chrome.contextMenus.onClicked.addListener((info, tab) => {
    if (info.menuItemId === "rd-link") sendLink(info.linkUrl, tab);
    else if (info.menuItemId === "rd-media") sendLink(info.srcUrl, tab);
    else if (info.menuItemId === "rd-all" && tab) grabLinks(tab);
});

/** Sends one link to the app, with the page's cookies. */
async function sendLink(url, tab) {
    if (!isHttp(url)) return false;
    const store = tab ? await storeOfTab(tab.id) : undefined;
    return post("/download", {
        url,
        cookie: await cookiesFor(url, store),
        referer: tab?.url,
        tabUrl: tab?.url,
        tabTitle: tab?.title,
        tabId: tab ? String(tab.id) : undefined,
        userAgent: navigator.userAgent,
    });
}

/** Runs in the page: the file links on it (anchors, media sources). */
function collectPageLinks() {
    const links = [];
    const add = (href, text) => {
        try {
            const url = new URL(href, document.baseURI).href;
            if (/^https?:/i.test(url)) links.push({ url, text: (text || "").trim().slice(0, 200) });
        } catch (_) { }
    };
    document.querySelectorAll("a[href]").forEach(a => add(a.getAttribute("href"), a.textContent || a.title));
    document.querySelectorAll("video[src], audio[src], source[src]").forEach(m => add(m.getAttribute("src"), ""));
    return links;
}

/** Sends the files linked on the page to the app, which lets the user pick. */
async function grabLinks(tab) {
    await ready;
    let links = [];
    try {
        const [result] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: collectPageLinks });
        links = result?.result || [];
    } catch (e) {
        console.warn("Could not read the page", e);
        return { ok: false, count: 0 };
    }
    const exts = new Set([...(config?.fileExts || []), ...(config?.requestFileExts || [])]
        .map(e => e.replace(/^\./, "").toUpperCase()));
    const seen = new Set();
    const byOrigin = new Map();
    for (const link of links) {
        const ext = extensionOf(link.url);
        if (!ext || !exts.has(ext) || seen.has(link.url) || SEGMENT_EXTS.has(ext)) continue;
        seen.add(link.url);
        const origin = new URL(link.url).origin;
        if (!byOrigin.has(origin)) byOrigin.set(origin, []);
        byOrigin.get(origin).push({ url: link.url });
        if (seen.size >= 5000) break;
    }
    if (seen.size === 0) return { ok: true, count: 0 };
    const store = await storeOfTab(tab.id);
    const groups = [];
    for (const [origin, items] of byOrigin) {
        groups.push({ cookie: await cookiesFor(origin + "/", store), items });
    }
    const ok = await post("/batch", {
        tabUrl: tab.url,
        tabTitle: tab.title,
        referer: tab.url,
        userAgent: navigator.userAgent,
        groups,
    });
    return { ok, count: seen.size };
}

// ---------------------------------------------------------------------------------------------
// Tabs: the app names videos after their page and drops them when the page goes away.

function videosForTab(tabId) {
    return (config?.videoList || []).filter(v => v.tabId === String(tabId));
}

chrome.tabs.onRemoved.addListener(tabId => {
    if (connected && videosForTab(tabId).length > 0) post("/clear-tab", { tabId: String(tabId) });
});

chrome.tabs.onUpdated.addListener(async (tabId, change, tab) => {
    await ready;
    if (!connected) return;
    if (change.status === "loading" && change.url && videosForTab(tabId).length > 0) {
        // A new page in this tab: what was found on the last one no longer applies.
        for (const v of videosForTab(tabId)) reported.delete(v.url);
        await post("/clear-tab", { tabId: String(tabId), tabUrl: change.url });
    } else if (change.title && videosForTab(tabId).length > 0) {
        await post("/tab-update", { tabId: String(tabId), tabTitle: change.title, tabUrl: tab.url });
    }
});

// ---------------------------------------------------------------------------------------------
// Toolbar badge: how many media items were found in each tab.

async function updateBadges() {
    try {
        const tabs = await chrome.tabs.query({});
        await chrome.action.setBadgeBackgroundColor({ color: "#636366" });
        for (const tab of tabs) {
            const n = connected ? videosForTab(tab.id).length : 0;
            await chrome.action.setBadgeText({ tabId: tab.id, text: n > 0 ? String(n) : "" });
        }
        await chrome.action.setTitle({
            title: connected ? "Rusty Downloader" : "Rusty Downloader (not running)",
        });
    } catch (_) { /* no tabs yet */ }
}

// ---------------------------------------------------------------------------------------------
// Popup

chrome.runtime.onMessage.addListener((message, sender, reply) => {
    handlePopup(message).then(reply, e => reply({ error: String(e) }));
    return true;
});

async function handlePopup(message) {
    await ready;
    switch (message.type) {
        case "state": {
            await sync();
            return {
                connected,
                enabled,
                appVersion: config?.appVersion || null,
                captureOn: config ? config.enabled !== false : false,
                videos: message.tabId !== undefined ? videosForTab(message.tabId) : [],
            };
        }
        case "setEnabled":
            enabled = !!message.value;
            await chrome.storage.local.set({ enabled });
            return { enabled };
        case "pickVideo":
            return { ok: await post("/vid", { vid: message.id }) };
        case "grabLinks": {
            const tab = await chrome.tabs.get(message.tabId);
            return grabLinks(tab);
        }
        case "showApp":
            return { ok: await post("/show", { args: [] }) };
        case "debug": {
            // For troubleshooting from an extension page: what the extension knows, and what it
            // would do with a download of `message.item`.
            await sync();
            return {
                enabled, connected, observed: observed.size,
                fileExts: config?.fileExts || [],
                takeOver: message.item ? await shouldTakeOver(message.item) : undefined,
            };
        }
        default:
            return { error: "unknown message" };
    }
}

// ---------------------------------------------------------------------------------------------
// Lifecycle: look for the app now and then, so a freshly started app is found without a click.

chrome.runtime.onInstalled.addListener(() => {
    createMenus();
    chrome.alarms.create("sync", { periodInMinutes: 0.5 });
    sync();
});
chrome.runtime.onStartup.addListener(() => {
    chrome.alarms.create("sync", { periodInMinutes: 0.5 });
    sync();
});
chrome.alarms.onAlarm.addListener(alarm => {
    if (alarm.name === "sync") sync();
});

