#!/usr/bin/env python3
"""Writes the app's open-source licences list (app/build/generated/licences/licences.json).

Run by build-native.sh, so the list always matches what the APK holds:

    licences.py METADATA_JSON MODEM73_SRC OUT_JSON

METADATA_JSON is `cargo metadata --filter-platform aarch64-linux-android`
for android/core; only crates the phone build links (normal dependencies)
are listed. Each licence text is read from the crate itself and stored once.
"""
import json
import os
import re
import sys

LICENCE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)", re.I)


def main(metadata_path, modem73, out_path):
    here = os.path.dirname(os.path.abspath(__file__))
    repo = os.path.dirname(here)
    texts, index = [], {}

    def text(body):
        body = body.strip()
        if body not in index:
            index[body] = len(texts)
            texts.append(body)
        return index[body]

    def read(path):
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()

    def files_in(folder):
        names = sorted(n for n in os.listdir(folder) if LICENCE_FILE.match(n) and os.path.isfile(os.path.join(folder, n)))
        return [text(read(os.path.join(folder, n))) for n in names]

    def c_comment(path, start, end):
        # A licence kept in a source file's comment (cJSON, miniaudio).
        body = read(path)
        a = body.index(start)
        return [text(body[a:body.index(end, a)])]

    apache = text(read(os.path.join(repo, "LICENSE")))
    m73_tag = os.path.basename(modem73.rstrip("/")).replace("modem73-", "")
    components = [
        {"name": "WeeChat Radio (this app and the wcr core)", "version": "", "licence": "Apache-2.0", "texts": [apache]},
        {"name": "modem73 (with WeeChat Radio patches)", "version": m73_tag, "licence": "Unlicense", "texts": files_in(modem73)},
        {"name": "aicodix dsp", "version": "", "licence": "0BSD", "texts": files_in(os.path.join(modem73, "deps/aicodix/dsp"))},
        {"name": "aicodix code", "version": "", "licence": "0BSD", "texts": files_in(os.path.join(modem73, "deps/aicodix/code"))},
        {"name": "aicodix modem (RFnexus fork)", "version": "", "licence": "0BSD", "texts": files_in(os.path.join(modem73, "deps/aicodix/modem"))},
        {"name": "miniaudio", "version": "", "licence": "Unlicense OR MIT-0",
         "texts": c_comment(os.path.join(modem73, "deps/miniaudio.h"), "This software is available as a choice", "*/")},
        {"name": "cJSON", "version": "", "licence": "MIT",
         "texts": c_comment(os.path.join(modem73, "deps/cJSON.c"), "Copyright (c)", "*/")},
        {"name": "Roboto Mono (font)", "version": "", "licence": "OFL-1.1", "texts": [text(read(os.path.join(here, "licences/OFL-RobotoMono.txt")))]},
        {"name": "AndroidX, Jetpack Compose and Material 3", "version": "", "licence": "Apache-2.0", "texts": [apache]},
        {"name": "Kotlin standard library", "version": "", "licence": "Apache-2.0", "texts": [apache]},
        {"name": "JNA (Java Native Access)", "version": "5.17.0", "licence": "Apache-2.0 OR LGPL-2.1-or-later", "texts": [apache]},
    ]

    meta = json.load(open(metadata_path))
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    # Walk normal (linked) dependencies only: build scripts and tests do not ship.
    seen, todo = set(), [root]
    while todo:
        n = nodes[todo.pop()]
        for d in n["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]) and d["pkg"] not in seen:
                seen.add(d["pkg"])
                todo.append(d["pkg"])
    crates = []
    for pid in seen:
        p = pkgs[pid]
        if p["source"] is None:
            continue  # wcr itself, listed above
        folder = os.path.dirname(p["manifest_path"])
        crates.append({"name": p["name"], "version": p["version"], "licence": p.get("license") or "see its text", "texts": files_in(folder)})
    crates.sort(key=lambda c: (c["name"], c["version"]))

    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump({"components": components, "crates": crates, "texts": texts}, f, ensure_ascii=False)
    print(f"licences: {len(components)} components, {len(crates)} Rust crates, {len(texts)} licence texts")


if __name__ == "__main__":
    main(*sys.argv[1:4])
