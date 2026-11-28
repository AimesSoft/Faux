import hashlib
import os
import shutil
import subprocess
from pathlib import Path


def build():
    root=Path.cwd().parent; output=Path('/tmp/regionlab-c19-typed-src');output.mkdir(exist_ok=True)
    for name in ['exec','pipeline','runtime','compiler']:
        path=output/name
        if not path.exists():path.symlink_to(root/name)
    native=output/'native';native.mkdir(exist_ok=True)
    if not (native/'regions').exists():(native/'regions').symlink_to(root/'native/regions')
    shutil.copytree(root/'native/src',native/'src',dirs_exist_ok=True);shutil.copy2(root/'native/Cargo.toml',native)
    driver=output/'regionlab';driver.mkdir(exist_ok=True)
    shutil.copytree(root/'regionlab/src',driver/'src',dirs_exist_ok=True)
    for name in ['Cargo.toml','Cargo.lock']:shutil.copy2(root/'regionlab'/name,driver/name)
    path=native/'src/program/run.rs';src=path.read_text()
    assert hashlib.sha256(src.encode()).hexdigest()=='8050a562d0aa0bd06c66d6bef9709632c32876482ab29b76eddb48849b4eb40f','桥源码与实验快照不符'
    first=src.index('        let (row, next) = self');end=src.index('        Ok(row)',first)+len('        Ok(row)')
    src=src[:first]+'''        let world = unsafe { &*self.world.0.cast::<rt::Fast>() };
        Ok(world.row(&mut self.queries[cursor].next))'''+src[end:];path.write_text(src)
    subprocess.run(['cargo','build','--release','--locked','-j4'],cwd=driver,env=dict(os.environ,CARGO_TARGET_DIR='/tmp/regionlab-c19-target'),check=True)
    shutil.copy2('/tmp/regionlab-c19-target/release/regionlab','/tmp/regionlab-c19-target/release/c19-typed')


if __name__=='__main__':build()
