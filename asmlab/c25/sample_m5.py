"""由用户以 root 启动一次；共享锁内校验结果后发布，不抢占计数器。"""
import fcntl
import os
from pathlib import Path
import subprocess
import sys
import tempfile

if os.geteuid() != 0:
    sys.exit('请由用户以 root 身份启动；未进行采样')
lab = Path(__file__).resolve().parents[1]
output = Path('/tmp/langdesign/pmu/portable-pmu.json')
with open('/tmp/faux-pmu.lock', 'a') as lock:
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit('共享采样锁已被占用，未启动采样')
    if output.exists() and output.stat().st_size:
        sys.exit('已有非空采样文件，不覆盖')
    with tempfile.NamedTemporaryFile(dir=output.parent, prefix='c25-pmu-', suffix='.json', delete=False) as stream:
        snapshot = Path(stream.name)
        try:
            subprocess.run([sys.executable, '-I', lab/'portable/pmu.py'], stdout=stream, check=True)
            stream.flush()
            subprocess.run([sys.executable, '-I', lab/'c25/m5.py', snapshot], stdout=subprocess.DEVNULL, check=True)
            os.fchmod(stream.fileno(), 0o644)
            with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as published:
                stream.seek(0)
                published.write(stream.read())
                os.fchmod(published.fileno(), 0o644)
            os.replace(published.name, output)
        except BaseException:
            snapshot.unlink(missing_ok=True)
            raise
    print(f'已校验并发布；独立快照：{snapshot}')
