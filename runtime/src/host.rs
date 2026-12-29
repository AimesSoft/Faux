//! 有明确完成事件的基础宿主请求。工作线程只持有复制的数据，不持有实例或其内部地址。
pub mod io_service;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    path::PathBuf,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Read {
        path: PathBuf,
    },
    Write {
        path: PathBuf,
        data: Vec<u8>,
    },
    /// 建立一次连接、发送消息、关闭写侧，读取至对方关闭。超时以毫秒计。
    Exchange {
        peer: SocketAddr,
        data: Vec<u8>,
        timeout_ms: u32,
    },
    /// UTC Unix 毫秒，十进制 ASCII 表示。
    Clock,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub data: Vec<u8>,
    pub error: String,
}

impl Request {
    fn execute(self) -> io::Result<Vec<u8>> {
        match self {
            Self::Read { path } => fs::read(path),
            Self::Write { path, data } => {
                fs::write(path, data)?;
                Ok(Vec::new())
            }
            Self::Clock => Ok(SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_millis()
                .to_string()
                .into_bytes()),
            Self::Exchange {
                peer,
                data,
                timeout_ms,
            } => {
                let wait = Duration::from_millis(timeout_ms.into());
                let mut stream = TcpStream::connect_timeout(&peer, wait)?;
                stream.set_write_timeout(Some(wait))?;
                stream.set_read_timeout(Some(wait))?;
                stream.write_all(&data)?;
                stream.shutdown(Shutdown::Write)?;
                let mut response = Vec::new();
                stream.read_to_end(&mut response)?;
                Ok(response)
            }
        }
    }

    /// 返回成功表示已提交。完成闭包恰调用一次，无需宿主保存请求缓冲区。
    pub fn submit(
        self,
        id: u64,
        complete: impl FnOnce(u64, Reply) + Send + 'static,
    ) -> io::Result<()> {
        thread::Builder::new()
            .name(format!("faux-io-{id}"))
            .spawn(move || {
                let reply = match self.execute() {
                    Ok(data) => Reply {
                        data,
                        error: String::new(),
                    },
                    Err(e) => Reply {
                        data: Vec::new(),
                        error: e.to_string(),
                    },
                };
                complete(id, reply);
            })?;
        Ok(())
    }
}
