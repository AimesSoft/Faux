import subprocess,shutil,os
from .emit import modes,source

llvm='/opt/homebrew/opt/llvm/bin/'
hosts={'arm64':'aarch64-apple-darwin','x86_64':'x86_64-apple-darwin'}

def build_objects(work,vm,lab):
    root=work/'portable';root.mkdir(exist_ok=True)
    targets={**hosts,'riscv64':'riscv64-unknown-elf','wasm32':'wasm32-unknown-unknown','trampoline':'wasm32-unknown-unknown'}
    for arch,triple in targets.items():
        dest=root/triple/arch;dest.mkdir(parents=True,exist_ok=True);objects=[]
        for mode in modes:
            src=root/(mode+'.c');src.write_text(source(mode)); flags=['-target',triple,'-Werror','-O3','-ffreestanding',*(['-mtail-call'] if arch=='wasm32' else ['-DTRAMPOLINE'] if arch=='trampoline' else [])]
            for flag,ext in [('-S','.s'),('-c','.o')]:subprocess.run([llvm+'clang',*flags,flag,src,'-o',dest/(mode+ext)],check=True)
            objects.append(dest/(mode+'.o'))
        if arch not in hosts:continue
        for file in [lab/'counters.c',lab/'portable/pmu.c',*([lab/'tuned.S'] if arch=='arm64' else [])]:
            obj=dest/(file.stem+'.o' if file.stem!='tuned' else 'hand.o');subprocess.run(['cc','-arch',arch,'-O2','-c',file,'-o',obj],check=True);objects.append(obj)
        subprocess.run(['libtool','-static','-o',dest/'liblabcore.a',*objects],check=True)
    (vm/'build.rs').write_text('fn main(){let target=std::env::var("TARGET").unwrap();let arch=if target.starts_with("x86_64"){"x86_64"}else{"arm64"};let dir=format!("'+str(root)+'/{target}/{arch}");println!("cargo:rerun-if-changed={dir}/liblabcore.a");println!("cargo:rustc-link-search=native={dir}");println!("cargo:rustc-link-lib=static=labcore");}')
    oracle=work/'oracle';(oracle/'src').mkdir(parents=True,exist_ok=True);shutil.copyfile(lab/'oracle.rs',oracle/'src/main.rs');(oracle/'build.rs').write_text('fn main(){}');(oracle/'Cargo.toml').write_text('[package]\nname="lab-check"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nfaux-vm={path="../vm"}\nfaux-exec={path="../exec"}\nserde_json="1"\n')
    env=dict(os.environ,CARGO_TARGET_DIR='/tmp/asmlab-portable-target');
    for triple in hosts.values():
        for crate,binary in [(vm,'faux-vm'),(oracle,'lab-check')]:subprocess.run(['cargo','build','--offline','--release','--target',triple,'--bin',binary],cwd=crate,env=env,check=True)
