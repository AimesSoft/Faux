//! 仅在同一座岛上复用回调进程。每次调用都重新建立世界和会话，
//! 仅保存内置原画和无状态的指令。换存档、进程故障时全部丢弃。
use super::*;
use faux::code::Program;
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    process::Child,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    thread,
};

type Cache = VecDeque<(String, Rc<Program>)>;
thread_local! {
    static INSTRUCTIONS: RefCell<Option<Cache>>=const {RefCell::new(None)};
}

pub(super) fn instructions(text: &str) -> Result<Rc<Program>, String> {
    INSTRUCTIONS.with_borrow_mut(|cell| {
        let Some(cache) = cell else {
            return assemble(text).map(Rc::new);
        };
        while cache.len() > 1 && limits::trim_cache() {
            cache.pop_front();
        }
        if let Some(i) = cache.iter().position(|(source, _)| source == text) {
            let entry = cache.remove(i).unwrap();
            let code = entry.1.clone();
            cache.push_back(entry);
            return Ok(code);
        }
        let code = Rc::new(assemble(text)?);
        if cache.len() >= 32 {
            cache.pop_front();
        }
        cache.push_back((text.into(), code.clone()));
        Ok(code)
    })
}

pub(super) fn spawn(repeat: bool) -> Result<Child, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(me);
    cmd.arg("--faux-studio-pipe")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if repeat {
        cmd.arg("--callbacks");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
    }
    cmd.spawn().map_err(|e| format!("不能启动试做进程：{e}"))
}

fn get(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut n = [0u8; 4];
    reader.read_exact(&mut n)?;
    let size = u32::from_le_bytes(n) as usize;
    if size == 0 || size >= MAX_PACKET as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    reader.read_exact(&mut data)?;
    Ok(data)
}
fn put(writer: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() >= MAX_PACKET as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(bytes)?;
    writer.flush()
}

fn handle(job: Job, catalogue: &mut BTreeMap<i32, String>) -> Result<Work, String> {
    let mut job = job;
    if !(1..=LAST_MODE).contains(&job.mode) || job.trial || job.sketch || job.retune.is_some() {
        return Err("回调区只接受已完成作品的动作。".into());
    }
    // 负数是内置砖面，1..255 是内置零件。每次都从主程序重取玩家的自制图。
    if catalogue.is_empty() {
        catalogue.extend(
            job.world
                .stamps
                .range(..256)
                .map(|(&k, image)| (k, image.clone())),
        );
    } else {
        job.world.stamps.extend(catalogue.clone());
    }
    evaluate(job)
}

pub(super) fn listen() -> ExitCode {
    let mut catalogue = BTreeMap::new();
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    INSTRUCTIONS.set(Some(Cache::new()));
    while let Ok(bytes) = get(&mut input) {
        let work = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let job = serde_json::from_slice::<Job>(&bytes).map_err(|e| e.to_string())?;
            handle(job, &mut catalogue)
        }));
        let message = match work {
            Ok(Ok(w)) => Response {
                result: Some(w),
                ..Default::default()
            },
            Ok(Err(e)) => Response {
                error: e.chars().take(1024).collect(),
                ..Default::default()
            },
            Err(_) => return ExitCode::FAILURE,
        };
        let Ok(packet) = serde_json::to_vec(&message) else {
            return ExitCode::FAILURE;
        };
        if put(&mut output, &packet).is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

struct Worker {
    child: Child,
    tx: mpsc::SyncSender<Vec<u8>>,
    rx: mpsc::Receiver<Vec<u8>>,
    warm: bool,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn start() -> Result<Self, String> {
        let mut child = spawn(true)?;
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (tx, jobs) = mpsc::sync_channel::<Vec<u8>>(1);
        let (replies, rx) = mpsc::sync_channel(1);
        let worker = Self {
            child,
            tx,
            rx,
            warm: false,
        };
        thread::Builder::new()
            .name("faux-island-pipe".into())
            .spawn(move || {
                while let Ok(next) = jobs.recv() {
                    if put(&mut input, &next).is_err() {
                        break;
                    }
                    let Ok(response) = get(&mut output) else {
                        break;
                    };
                    if replies.send(response).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(worker)
    }

    fn exchange(&mut self, bytes: Vec<u8>) -> Result<Response, String> {
        self.tx
            .try_send(bytes)
            .map_err(|_| "作品的回调进程已停止")?;
        let data = self
            .rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => "作品计算超时，请缩小循环并分段试做",
                mpsc::RecvTimeoutError::Disconnected => "试做进程超出内存或异常退出",
            })?;
        let r = serde_json::from_slice(&data).map_err(|_| "试做结果无法读取")?;
        self.warm = true;
        Ok(r)
    }
}
#[derive(Default, Clone)]
pub(super) struct Lane(Arc<Mutex<Option<Worker>>>);
impl Lane {
    pub(super) fn call(&self, mut job: Job) -> Result<Work, String> {
        let mut cell = self.0.lock().map_err(|_| "回调工作室异常")?;
        if cell.is_none() {
            *cell = Some(Worker::start()?);
        }
        let worker = cell.as_mut().unwrap();
        if worker.warm {
            job.world.stamps.retain(|&k, _| k >= 256);
        }
        let bytes = serde_json::to_vec(&job).map_err(|e| e.to_string())?;
        if bytes.len() >= MAX_PACKET as usize {
            return Err("作品数据过大".into());
        }
        match worker.exchange(bytes) {
            Ok(r) => r.result.ok_or(r.error),
            Err(e) => {
                *cell = None;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pipes_require_exact_bounded_frames() {
        let mut data = vec![];
        put(&mut data, b"one").unwrap();
        put(&mut data, b"two").unwrap();
        let mut read = data.as_slice();
        assert_eq!(get(&mut read).unwrap(), b"one");
        assert_eq!(get(&mut read).unwrap(), b"two");
        assert!(get(&mut read).is_err());
        assert!(get(&mut &data[..6]).is_err());
        assert!(get(&mut &(MAX_PACKET as u32).to_le_bytes()[..]).is_err());
        assert!(get(&mut &[0u8; 4][..]).is_err());
    }
    #[test]
    fn reuse_never_shares_resources_or_board_state() {
        INSTRUCTIONS.set(Some(Cache::new()));
        let code = "resource tally { n:i32 }\nfn update(){world.tally.n+=1\n put(0,0,0,world.tally.n+block(0,0,0))}";
        let mut job = Job {
            code: code.into(),
            mode: 1,
            ..Default::default()
        };
        let k = index(0, 0, 0).unwrap();
        let mut catalogue = BTreeMap::new();
        let first = handle(job.clone(), &mut catalogue).unwrap();
        assert_eq!(first.effects[0].v as usize, k * 64 + 1);
        job.world.matter[k] = 5;
        let next = handle(job.clone(), &mut catalogue).unwrap();
        assert_eq!(next.effects[0].v as usize, k * 64 + 6);
        job.state = first.state;
        let saved = handle(job.clone(), &mut catalogue).unwrap();
        assert_eq!(saved.effects[0].v as usize, k * 64 + 7);
        job.trial = true;
        assert!(handle(job, &mut catalogue).is_err());
        let a = instructions(code).unwrap();
        let b = instructions(code).unwrap();
        assert!(Rc::ptr_eq(&a, &b));
        assert!(instructions("extern fn external()").is_err());
        INSTRUCTIONS.set(None);
    }
}
