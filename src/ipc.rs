//! Requests are parsed and applied on the CPUI thread that owns the windows.
//! The IO thread only transports command arguments and a single response.
use crate::transport;
use anyhow::{Result, ensure};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

type Answer = std::result::Result<String, String>;
pub struct Job {
    pub args: Vec<String>,
    deadline: Instant,
    reply: Option<mpsc::Sender<Answer>>,
}
impl Job {
    #[cfg(target_os = "macos")]
    pub fn url(url: String) -> Self {
        Self {
            args: vec![url],
            deadline: Instant::now() + Duration::from_secs(10),
            reply: None,
        }
    }
    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
    pub fn finish(self, result: Result<String>) -> Option<String> {
        if let Some(reply) = self.reply {
            let _ = reply.send(result.map_err(|e| format!("{e:#}")));
            return None;
        }
        match result {
            Ok(msg) if msg.is_empty() => None,
            Ok(msg) => Some(msg),
            Err(e) => Some(format!("无法执行命令 • {e}")),
        }
    }
}
fn handle(data: &[u8], tx: &mpsc::Sender<Job>) -> Result<Answer> {
    let args: Vec<String> = serde_json::from_slice(data)?;
    ensure!((1..=12).contains(&args.len()), "无效的命令");
    let (reply, rx) = mpsc::channel();
    tx.send(Job {
        args,
        deadline: Instant::now() + Duration::from_secs(4),
        reply: Some(reply),
    })?;
    Ok(rx.recv_timeout(Duration::from_secs(5))?)
}
pub fn listen(tx: mpsc::Sender<Job>) -> Result<()> {
    transport::listen(move |data| {
        let result = handle(&data, &tx).unwrap_or_else(|e| Err(e.to_string()));
        let mut bytes = serde_json::to_vec(&result).unwrap();
        if bytes.len() > 65536 {
            bytes = serde_json::to_vec(&Answer::Err("结果超过 64 KiB".into())).unwrap();
        }
        bytes
    })
}
pub fn request(args: &[&str]) -> Result<Option<String>> {
    let raw = serde_json::to_vec(args)?;
    ensure!(raw.len() <= 65536, "命令超过 64 KiB");
    let Some(reply) = transport::request(&raw)? else {
        return Ok(None);
    };
    let output: Answer = serde_json::from_slice(&reply)?;
    output.map(Some).map_err(anyhow::Error::msg)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipc_returns_exactly_one_response() {
        let (tx, rx) = mpsc::channel();
        assert!(handle(b"[]", &tx).is_err());
        let client = std::thread::spawn(move || handle(br#"["run","undo"]"#, &tx).unwrap());
        let job = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(job.args, ["run", "undo"]);
        assert!(job.finish(Ok("done".into())).is_none());
        assert_eq!(client.join().unwrap().unwrap(), "done");
        assert!(rx.try_recv().is_err());
    }
}
