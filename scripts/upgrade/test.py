"""Run from the repository root with the v0.5.2 commit available locally."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile


def hashes(root):
    return {p.relative_to(root): hashlib.sha256(p.read_bytes()).digest()
            for p in root.rglob('*') if p.is_file()}


def run(tree, example, data):
    examples = tree / 'crates/mh-daemon/examples'
    examples.mkdir(exist_ok=True)
    shutil.copyfile(f'scripts/upgrade/{example}.rs', examples / f'{example}.rs')
    subprocess.run(['cargo', 'run', '--locked', '--offline', '-p', 'mh-daemon',
                    '--example', example, '--', data], cwd=tree, check=True)


os.environ.setdefault('CARGO_TARGET_DIR', str(Path('target').resolve()))
with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    archive = base / 'old.zip'
    subprocess.run(['git', 'archive', '--format=zip', '-o', archive,
                    'b2f0f3a6428776d24a267eb8ca105e91375302d7',
                    'Cargo.toml', 'Cargo.lock', 'crates'], check=True)
    with zipfile.ZipFile(archive) as z:
        z.extractall(base / 'old')
    new = base / 'new'
    shutil.copytree('crates', new / 'crates')
    for name in ('Cargo.toml', 'Cargo.lock'):
        shutil.copy(name, new)
    original = base / 'original'
    original.mkdir()
    run(base / 'old', 'seed', original)
    before = hashes(original)
    copy = base / 'copy'
    shutil.copytree(original, copy)
    run(new, 'check', copy)
    if hashes(original) != before:
        raise RuntimeError('Original data changed')
    print('Rollback source unchanged')
