# Rusty Downloader browser extension

Sends downloads, videos and page links from Chrome, Edge, Brave and Firefox to the Rusty Downloader
app, which must be running (it listens on `http://127.0.0.1:8597`).

- **Downloads**: files of the types set in the app (Settings → Browser & Video) are taken over
  from the browser and replayed by the app with the browser's own request headers and cookies, so
  logins and signed links keep working. Downloads that came from a form (POST) are left to the
  browser. When the app is not running, the browser keeps its downloads.
- **Media**: videos, audio and HLS streams a page plays are listed in the popup and counted on the
  toolbar badge; click one to download it.
- **Links**: "Download Files Linked on This Page…" (popup or page context menu) sends every file
  link on the page to the app, which lets you pick. Links and media also get "Download … with
  Rusty Downloader" in their context menu.
- The switch in the popup turns capturing off without uninstalling.

## Install

From a [release](../../../releases):

- **Chrome / Edge / Brave**: unzip `rusty-downloader-chrome-<version>.zip`, open
  `chrome://extensions`, turn on *Developer mode*, choose *Load unpacked* and select the folder.
- **Firefox**: open `rusty-downloader-firefox-<version>.xpi`. Until the add-on is signed by
  Mozilla, Firefox only accepts it as a temporary add-on: open `about:debugging#/runtime/this-firefox`,
  choose *Load Temporary Add-on…* and pick the file (it stays until Firefox restarts). Firefox
  Developer Edition and Nightly can install it permanently with `xpinstall.signatures.required`
  set to `false` in `about:config`.

## Build

```sh
browser-extension/build.sh            # → browser-extension/dist/*.zip, *.xpi and unpacked folders
browser-extension/build.sh 0.2.0      # with another version
```

One source tree (`src/`) serves both browsers; `manifests/base.json` is merged with
`manifests/chrome.json` (service worker) or `manifests/firefox.json` (event page, add-on id).
Both builds use Manifest V3. The build checks that every file the manifest and pages name exists
and that there is no inline or remote code.

## How it talks to the app

The extension uses the protocol of the XDM extension (`/sync`, `/download`, `/media`, `/vid`,
`/batch`, `/clear-tab`, `/tab-update`, `/show`), served by `crates/rdm-integration`. The app only
accepts requests whose `Origin` is an extension and whose `Host` is the loopback address.

Icons: [MingCute](https://github.com/Richard9394/MingCute) (Apache-2.0, see `src/icons/ui/LICENSE-mingcute`).
