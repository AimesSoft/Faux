"""在 /tmp 的冻结副本安装实验字节码和计量钩子。"""
import argparse
import shutil
import subprocess
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument('directory', type=Path)
parser.add_argument('--revision', default='e1962ceab687be61faf54b14f9e30d932a61666a')
args = parser.parse_args()
root = args.directory.resolve()
if not root.is_relative_to(Path('/tmp').resolve()):
    parser.error('冻结副本须放在 /tmp')
here = Path(__file__).resolve().parent
root.mkdir(parents=True, exist_ok=True)
archive = subprocess.check_output(['git', 'archive', args.revision, 'compiler', 'exec', 'pipeline'], cwd=here.parents[1])
subprocess.run(['tar', 'xf', '-', '-C', root], input=archive, check=True)

def edit(path, replacements):
    path = root / path
    text = path.read_text()
    for old, new in replacements:
        if text.count(old) != 1:
            raise ValueError(f'冻结源锚点不唯一：{path} {old}')
        text = text.replace(old, new)
    path.write_text(text)

shutil.copyfile(here/'load.rs', root/'exec/src/c32.rs')
edit('exec/src/lib.rs', [('pub mod ir;', 'pub mod ir;\nmod c32;')])
edit('exec/src/reference.rs', [
    ('type Addresses', 'use crate::c32;\ntype Addresses'),
    ("Names<OnceLock<BTreeMap<&'a Site, usize>>>;", "Names<(OnceLock<BTreeMap<&'a Site, usize>>, Vec<c32::Code<'a>>)>;"),
    ('program.regions.keys().map(|id| (id.clone(), OnceLock::new())).collect()',
     'program.regions.iter().map(|(id, region)| (id.clone(), (OnceLock::new(), c32::lower(region)))).collect()'),
    ('let pc = self.addresses[&frame.region].get_or_init(|| {',
     'let (addresses, code) = &self.addresses[&frame.region];\n            let pc = addresses.get_or_init(|| {'),
    ('let step = &region.steps[pc];', '''let step = &region.steps[pc];
            c32::record(state.frame, self.segment, frame.activation, &frame.region, pc, &step.op);
            let bytecode = code.get(pc).unwrap_or(&c32::Code::Original);'''),
    ('                match &step.op {\n                    PackRecord', '''                if let c32::Code::Store(dst, value) = bytecode {
                    write = Some((*dst, Operand::Data(value.clone())));
                    return Ok(());
                }
                if let c32::Code::Reuse(dst, src) = bytecode {
                    write = Some((*dst, slots[*src].clone()));
                    return Ok(());
                }
                match &step.op {
                    PackRecord'''),
    ('int(a).checked_add(int(b)).ok_or(Fault::Overflow)?', '''if matches!(bytecode, c32::Code::AddProven) {
                                    int(a).wrapping_add(int(b))
                                } else {
                                    int(a).checked_add(int(b)).ok_or(Fault::Overflow)?
                                }'''),
])
edit('pipeline/src/main.rs', [
    ('    loaded.run_control(&script, &controls, |snapshot| println!("{snapshot}"))', '''    let start = std::time::Instant::now();
    let result = loaded.run_control(&script, &controls, |snapshot| println!("{snapshot}"));
    eprintln!("C32_NS {}", start.elapsed().as_nanos());
    result'''),
])
(root/'exec/src/bin').mkdir(exist_ok=True)
shutil.copyfile(here/'micro.rs', root/'exec/src/bin/c32-micro.rs')
