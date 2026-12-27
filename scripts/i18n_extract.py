#!/usr/bin/env python3
"""Collects every tr("en", "de") pair (and theme names) from src/ into
i18n/source.json, and reports which keys each i18n/<lang>.json lacks or no
longer needs. Run after adding texts: `python3 scripts/i18n_extract.py`."""
import json, re, pathlib, sys
root = pathlib.Path(__file__).resolve().parent.parent
LIT = r'"((?:[^"\\]|\\.)*)"'
pat = re.compile(r'\btr\(\s*' + LIT + r'\s*,\s*' + LIT + r'\s*,?\s*\)', re.S)
theme = re.compile(r'name_en:\s*' + LIT + r',\s*name_de:\s*' + LIT, re.S)
def unescape(s):
    return s.encode('utf-8').decode('unicode_escape').encode('latin-1').decode('utf-8') if '\\' in s else s
pairs = {}
for f in sorted((root / 'src').rglob('*.rs')):
    text = f.read_text()
    for rx in (pat, theme):
        for m in rx.finditer(text):
            en, de = unescape(m.group(1)), unescape(m.group(2))
            if en.startswith('__'):
                continue
            pairs.setdefault(en, de)
(root / 'i18n').mkdir(exist_ok=True)
(root / 'i18n' / 'source.json').write_text(json.dumps(pairs, ensure_ascii=False, indent=1, sort_keys=True) + '\n')
print(len(pairs), 'texts')
bad = 0
for lang in 'es fr it pt nl sv pl cs hr ru uk el tr id vi ja ko zh hi'.split():
    p = root / 'i18n' / f'{lang}.json'
    have = json.loads(p.read_text()) if p.exists() else {}
    missing = [k for k in pairs if k not in have]
    extra = [k for k in have if k not in pairs]
    if missing or extra:
        bad += 1
        print(f'{lang}: {len(missing)} missing, {len(extra)} unused')
    if '--missing' in sys.argv and missing:
        (root / 'i18n' / f'{lang}.missing.json').write_text(json.dumps({k: pairs[k] for k in missing}, ensure_ascii=False, indent=1) + '\n')
sys.exit(1 if bad and '--check' in sys.argv else 0)
