#!/usr/bin/env python3
"""Writes cargo-sources.json, the crates that the Flatpak build needs offline, from Cargo.lock.

Run from the project folder after Cargo.lock changes: python3 packaging/flatpak/cargo-sources.py
"""
import json
import pathlib
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())
sources = []
for p in lock['package']:
    if p.get('source') != 'registry+https://github.com/rust-lang/crates.io-index':
        continue  # the project's own crates
    name, version, sum_ = p['name'], p['version'], p['checksum']
    dest = f'cargo/vendor/{name}-{version}'
    sources.append({
        'type': 'archive',
        'archive-type': 'tar-gzip',
        'url': f'https://static.crates.io/crates/{name}/{name}-{version}.crate',
        'sha256': sum_,
        'dest': dest,
    })
    sources.append({
        'type': 'inline',
        'contents': json.dumps({'package': sum_, 'files': {}}),
        'dest': dest,
        'dest-filename': '.cargo-checksum.json',
    })
sources.append({
    'type': 'inline',
    'contents': '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
                '[source.crates-io]\nreplace-with = "vendored-sources"\n',
    'dest': 'cargo',
    'dest-filename': 'config.toml',
})
(ROOT / 'packaging' / 'flatpak' / 'cargo-sources.json').write_text(json.dumps(sources, indent=1) + '\n')
print(f'{len(sources) // 2} crates')
