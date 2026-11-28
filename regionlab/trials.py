import json
import os
import random
import statistics
import subprocess
import sys
from pathlib import Path

from measure import distribution
from variants import CASES, MODES, build

ROOTS = ['tidegarden.currents::drift','tidegarden.currents::advance_tide','tidegarden.production::absorb',
         'tidegarden.weather::shelter_at','tidegarden.rays::nearest_mote','tidegarden.commands::harvest']


def run(case, trips, rounds, reps):
    workload, name, _ = CASES[case]
    fixture = workload=='demo' and trips is not None
    folder = Path('variants') / case / str(trips or 'source')
    binaries = folder.parent/'fixture' if fixture else folder
    folder.mkdir(parents=True, exist_ok=True)
    if not (binaries/'sizes.json').exists():
        build(case, trips, fixture)
    if os.environ.get('REGIONLAB_CLOCK'):
        from clocks import instrument
        clocked=Path('clocked')/case/binaries.name
        if not (clocked/'dedicated.dylib').exists():
            instrument(binaries,clocked,'fixture' if fixture else workload,name)
        binaries=clocked
        folder=Path('timed')/case/folder.name
        folder.mkdir(parents=True,exist_ok=True)
    args = ['../native/generated/program/demo', 'products/demo', *ROOTS] if workload=='demo' else [
        'bench-core/'+workload,'products/'+workload,name]
    if fixture:
        args=['fixture-core','products/fixture',*ROOTS,'lab::prepare','lab::shelter','lab::nearest']
        name={'nearest_mote':'lab::nearest','rare':'lab::nearest','shelter_at':'lab::shelter'}.get(case,name)
    outputs = []
    rng = random.Random(713)
    for repeat in range(rounds):
        order = MODES.copy()
        rng.shuffle(order)
        env = dict(os.environ, REGIONLAB_VARIANTS=str(binaries.resolve()), REGIONLAB_ROOT=name,
                   REGIONLAB_REPS=str(reps), REGIONLAB_ORDER=','.join(order))
        if fixture:
            env.update(REGIONLAB_COUNT=str(trips),REGIONLAB_KIND=str(0 if case=='rare' else ['nearest_mote','drift','absorb','shelter_at','harvest','advance_tide'].index(case)))
        cmd = [os.environ.get('REGIONLAB_BIN','/tmp/regionlab-target/release/lab'), *args]
        output = subprocess.check_output(cmd, env=env,text=True)
        batch = {row['mode']:row for row in map(json.loads,output.splitlines())}
        assert all(batch[mode]['state']==batch['ideal']['state'] and batch[mode]['fault']==batch['ideal']['fault'] for mode in MODES[2:])
        for row in batch.values():
            import hashlib
            row['state']=hashlib.sha256(json.dumps(row['state'], sort_keys=True).encode()).hexdigest()
        outputs.append(batch)
        (folder/'raw.json').write_text(json.dumps(outputs,separators=(',',':')))
    if any(row['fault'] for batch in outputs for row in batch.values()):
        print(case,trips,'出现故障，不作完成调用统计',flush=True)
        return
    samples = {mode:[statistics.mean(batch[mode]['ns'][1:] if reps else batch[mode]['ns']) for batch in outputs] for mode in MODES}
    result = {mode:dict(ns=distribution(values), delta=distribution([item-base for item,base in zip(values,samples['ideal'])]),
                        ratio=statistics.median(item/base for item,base in zip(values,samples['ideal']))) for mode,values in samples.items()}
    (folder/'time.json').write_text(json.dumps(result,indent=2))
    print(case,trips,[round(result[mode]['ns'][0]) for mode in MODES],flush=True)


if __name__=='__main__':
    for spec in sys.argv[1:]:
        case,trips,rounds,reps = spec.split(':')
        run(case,int(trips) or None,int(rounds),int(reps))
