#!/bin/sh
# Extract release UI metrics from a separate Craft project so that the development
# snapshot and its reference tests remain reproducible.
set -eu
cd "$(dirname "$0")/.."
work="$PWD/.local/craft"
export HOME="$work/home" TMPDIR="$work/tmp" CRAFT_ANYTHING_CONFIG_DIR="$work/config"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" XDG_DATA_HOME="$HOME/.local/share"
export PYTHONDONTWRITEBYTECODE=1 GIT_CONFIG_GLOBAL=/dev/null
mkdir -p "$HOME" "$TMPDIR" docs/craft
cli="${CRAFT_CLI:-$work/craft-anything-cli-0.7.0-macos-universal/craft-anything-cli}"
test -x "$cli" || { echo "Run scripts/research.sh to install Craft Anything or set CRAFT_CLI." >&2; exit 1; }
rev=742f321d9688049811e8dfecc5f508adc4277e56
ref="$PWD/.local/refs/Loop142"
if [ ! -d "$ref/.git" ]; then
    git clone --quiet --depth 1 --branch 1.4.2 https://github.com/mrkai77/Loop "$ref"
fi
test "$(git -C "$ref" rev-parse HEAD)" = "$rev"
python3 - "$cli" "$ref" "$rev" "$work/loop142.cany" <<'PY'
import json, re, subprocess, sys
from pathlib import Path
cli, root, revision, project = sys.argv[1:]
def inspect(*args):
    evidence=json.loads(subprocess.check_output([cli, '--deep', '--project', project, *args]))
    assert evidence['coverage']['status']=='complete'
    return evidence
graph=inspect('app-source-import','--path',root,'--max-file-bytes','33554432','--max-total-bytes','268435456')
files=graph['result']['files']
result={'release':'1.4.2','revision':revision, 'craft':graph['environment']['engine_version'],
        'file_count':len(files), 'graph_sha256': graph['subject']['sha256'], 'sources':{}}
def read(name):
    entry,=[f for f in files if f['path'].endswith('/'+name+'.swift')]
    data=inspect('core-text-read','--path',str(Path(root)/entry['path']),'--limit','2000')
    assert entry['sha256']==data['subject']['sha256']
    result['sources'][entry['path']]=entry['sha256']
    return data['result']['text']
view=read('SettingsContentView')
result['settings_widths']=[int(n) for n in re.findall(r'\.frame\(width: (\d+)\)',view)]
result['tabs']=re.findall(r'^    case (\w+)\s*$', read('SettingsTab'), re.MULTILINE)
assert len(result['tabs'])==9 and len(result['settings_widths'])==3
Path('docs/craft/loop-1.4.2.json').write_text(json.dumps(result,indent=2)+'\n')
print(graph['summary'])
PY
