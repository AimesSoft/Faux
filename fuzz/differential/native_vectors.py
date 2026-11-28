"""在临时包适配旧数值测试夹具，不替换原生代码或参考解释器。"""
from pathlib import Path
import os
import subprocess
import sys
import tempfile

root = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(dir='/tmp') as temp:
    package = Path(temp)
    (package/'tests').mkdir()
    fixture = (root/'native/tests/numeric.rs').read_text()
    for old, new in [('origin: vec![],','origin: vec![], sites: vec![],'),
                     ('Machine::new(Rc::new(program))','Machine::new(Rc::new(program), &[])')]:
        assert fixture.count(old) == 1
        fixture = fixture.replace(old,new)
    (package/'tests/numeric.rs').write_text(fixture)
    (package/'tests/numeric.py').write_bytes((root/'native/tests/numeric.py').read_bytes())
    (package/'Cargo.toml').write_text(f'''[package]
name = "faux-differential-native-vectors"
version = "0.1.0"
edition = "2024"
[dependencies]
faux = {{ path = "{root}/compiler" }}
faux-native = {{ path = "{root}/native" }}
serde_json = "1"
''')
    assert os.environ['CARGO_TARGET_DIR'].startswith('/tmp/')
    subprocess.run(['cargo','test','--offline','--release','-j1','--test','numeric','--','--nocapture'],cwd=package,check=True)
