#!/usr/bin/env bash
# Builds the browser extension from one source tree:
#   dist/rusty-downloader-chrome-<version>.zip    (Chrome, Edge, Brave… — load unpacked or upload to a store)
#   dist/rusty-downloader-firefox-<version>.xpi   (Firefox 128+)
# and the unpacked folders dist/chrome and dist/firefox.
#
# The manifest is manifests/base.json with manifests/<browser>.json merged over it. Before packing,
# the script checks that every file the manifest and pages name exists, that no page has inline
# script (blocked by the Manifest V3 content security policy) or remote code.
#
# Usage: browser-extension/build.sh [version]   (the version defaults to the one in base.json)
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SRC="$HERE/src"
DIST="$HERE/dist"

fail() { echo "error: $*" >&2; exit 1; }
command -v python3 >/dev/null || fail "python3 is needed"
command -v zip >/dev/null || fail "zip is needed"

rm -rf "$DIST"
mkdir -p "$DIST"

for browser in chrome firefox; do
    out="$DIST/$browser"
    mkdir -p "$out"
    cp -R "$SRC"/. "$out"/
    VERSION="$(python3 - "$HERE/manifests/base.json" "$HERE/manifests/$browser.json" "$out/manifest.json" "${1:-}" <<'PY'
import json, re, sys
base, extra, out, version = sys.argv[1:5]
manifest = json.load(open(base))
for key, value in json.load(open(extra)).items():
    manifest[key] = value
if version:
    manifest["version"] = version.lstrip("v")
if not re.fullmatch(r"\d+(\.\d+){0,3}", manifest["version"]):
    sys.exit(f"bad version: {manifest['version']}")
if len(manifest["description"]) > 132:
    sys.exit("description is over 132 characters")
json.dump(manifest, open(out, "w"), indent=2)
print(manifest["version"])
PY
)" || fail "manifest for $browser"

    # Every file the manifest names must exist.
    python3 - "$out" <<'PY' || fail "$browser: missing file"
import json, os, sys
root = sys.argv[1]
m = json.load(open(os.path.join(root, "manifest.json")))
files = list(m.get("icons", {}).values()) + list(m["action"].get("default_icon", {}).values()) + [m["action"]["default_popup"]]
bg = m["background"]
files += [bg["service_worker"]] if "service_worker" in bg else bg["scripts"]
missing = [f for f in files if not os.path.isfile(os.path.join(root, f))]
if missing:
    sys.exit("manifest names missing files: " + ", ".join(missing))
PY

    for page in "$out"/*.html; do
        while IFS= read -r ref; do
            case "$ref" in http:*|https:*|//*) fail "$(basename "$page") loads remote code: $ref" ;; esac
            [[ -f "$out/$ref" ]] || fail "$(basename "$page") references missing $ref"
        done < <(grep -oE '<(script|link)[^>]+(src|href)="[^"]+"' "$page" | sed -E 's/.*(src|href)="([^"]+)"/\2/')
        if grep -qE '<script>|<script [^>]*>[^<]' "$page"; then fail "$(basename "$page") has inline script"; fi
    done
    if grep -nE '\beval\s*\(|new Function\s*\(|importScripts\s*\(' "$out"/*.js; then fail "dynamic code found"; fi
    if command -v node >/dev/null; then
        for js in "$out"/*.js; do node --check "$js" || fail "syntax error in $js"; done
    fi

    ext=zip; [[ $browser == firefox ]] && ext=xpi
    pkg="$DIST/rusty-downloader-$browser-$VERSION.$ext"
    (cd "$out" && zip -q -r -X "$pkg" . -x '.*' -x '*/.*')
    echo "Built $(basename "$pkg") ($(du -h "$pkg" | cut -f1 | tr -d ' '))"
done
