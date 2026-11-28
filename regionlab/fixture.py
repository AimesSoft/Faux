import json
import subprocess
from pathlib import Path

from census import CORE, GAME

directory = Path('fixture-core')
directory.mkdir(exist_ok=True)
source = Path('fixture-input')
source.mkdir(exist_ok=True)
(source/'model.fx').write_text((GAME/'model.fx').read_text().split('fn distance')[0])
(source/'rays.fx').write_text('module tidegarden.rays : sim\nuse tidegarden.model.*\nfn nearest_mote(from: Position, range: i32) -> Entity? { none }\n')
(source/'weather.fx').write_text('module tidegarden.weather : sim\nuse tidegarden.model.*\nfn shelter_at(cell: Cell) -> i32 { 0 }\n')
subprocess.run(['/tmp/regionlab-target/release/fauxc','emit',GAME/'data.fx',*sorted(source.glob('*.fx')),'fixture.fx','-o',source],check=True)
(directory/'lab.json').write_bytes((source/'lab.json').read_bytes())
for path in CORE.glob('*.json'):
    if path.name != 'script.json':
        (directory/path.name).write_bytes(path.read_bytes())
