import json
import os
from pathlib import Path
import subprocess

from trials import MODES, ROOTS


def array_limit(multiplier):
    cells = list(range(1,65))
    total = 0
    for outer in range(100000):
        for index, value in enumerate(cells):
            cells[index] = (value * multiplier + outer) % 1009
            if total + cells[index] > 2147483647:
                return dict(pass_index=outer,cell_index=index,before=total,operand=cells[index])
            total += cells[index]
    raise ValueError('未达到预期的有符号溢出')


def main():
    report = {}
    for case in ['math','fields','calls','array','same','different','mixed','rare']:
        workload = 'array' if case in ('same','different','mixed') else case
        fixture = case=='rare'
        folder = Path('variants') / case / ('fixture' if fixture else 'source')
        target = 'lab::nearest' if fixture else 'kernel::tick'
        args = ['fixture-core','products/fixture',*ROOTS,'lab::prepare','lab::shelter','lab::nearest'] if fixture else [
            'bench-core/'+workload,'products/'+workload,target]
        records = []
        for budget in [0,1,4,16,31]:
            env=dict(os.environ,REGIONLAB_VARIANTS=str(folder.resolve()),REGIONLAB_ROOT=target,
                     REGIONLAB_ORDER=','.join(MODES),REGIONLAB_REPS='0',REGIONLAB_BUDGET=str(budget))
            if fixture:
                env.update(REGIONLAB_COUNT='10',REGIONLAB_KIND='0')
            output = subprocess.check_output([os.environ.get('REGIONLAB_BIN','/tmp/regionlab-target/release/lab'),*args], env=env,text=True)
            rows={row['mode']:row for row in map(json.loads,output.splitlines())}
            expected = rows['ideal']
            for mode in MODES[2:]:
                assert rows[mode]['fault'] == expected['fault'] and rows[mode]['state'] == expected['state'], (case,mode,budget)
            records.append(dict(budget=budget,fault=expected['fault']))
        report[case]=records
    report['array_preflight']={str(multiplier):array_limit(multiplier) for multiplier in (3,4)}
    Path('faults.json').write_text(json.dumps(report,indent=2))


if __name__=='__main__':
    main()
