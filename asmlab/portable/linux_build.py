"""在工作站的独立副本构建 Linux 核心；不伪造进程计数。"""
import os, subprocess, sys
from pathlib import Path

root = Path.cwd()
target = sys.argv[1]
objects = root / 'objects' / target
objects.mkdir(parents=True, exist_ok=True)
machine = root / 'vm/src/machine.rs'
lines = machine.read_text().splitlines()
for index, line in enumerate(lines):
    if 'fn lab_counts(out:' in line: lines[index] = '        let start = std::time::Instant::now();'
    if 'lab_pmu_end();lab_counts' in line: lines[index] = '        let elapsed=start.elapsed().as_nanos();Ok(('
machine.write_text('\n'.join(lines)+'\n')
windows = 'windows' in target
compiler = os.environ.get('CORE_CC','clang-21')
files = []
for mode in ('proved','threaded','combined','operand','early'):
    obj = objects / (mode+'.o'); files.append(obj)
    subprocess.run([compiler, '-target', target.replace('riscv64gc-', 'riscv64-'), '-Werror', '-O3', '-ffreestanding', '-c', 'portable/'+mode+'.c', '-o', obj],check=True)
subprocess.run(['llvm-ar-21','rcs',objects/('labcore.lib' if windows else 'liblabcore.a'),*files],check=True)
(root/'vm/build.rs').write_text('fn main(){let dir=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../objects").join(std::env::var("TARGET").unwrap());println!("cargo:rerun-if-changed={}",dir.display());println!("cargo:rustc-link-search=native={}",dir.display());println!("cargo:rustc-link-lib=static=labcore");}')
if not windows:
    for crate in ('vm','oracle'):
        subprocess.run(['cargo','build','--locked','--offline','--release','-j1','--target',target],cwd=crate,check=True)
