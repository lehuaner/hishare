#![cfg(windows)]

//! 右键菜单的"合批"队列。
//!
//! 资源管理器对每个被选中的文件各起一个 `hishare.exe share --device X "%1"`，
//! 一次选 5 个文件就会来 5 个进程。这里让它们把路径追加到同一个小文件里，
//! 200 ms 后由抢到锁的那个进程一次性取走全部路径，只发一个传输会话。

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

/// 合批窗口：多选时最后到达的进程一般不会晚于这个时间
const WINDOW: Duration = Duration::from_millis(200);

fn dir() -> PathBuf {
    crate::store::path("queue")
}

fn pending_path() -> PathBuf {
    dir().join("pending.txt")
}

fn lock_path() -> PathBuf {
    dir().join("pending.lock")
}

/// 返回本次要发送的完整路径列表；返回 `None` 表示已经由别的进程负责。
pub fn collect(mine: Vec<String>) -> Option<Vec<String>> {
    let _ = fs::create_dir_all(dir());

    {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(pending_path())
            .ok()?;
        let mut file = file;
        for path in &mine {
            let _ = writeln!(file, "{path}");
        }
        let _ = file.flush();
    }

    std::thread::sleep(WINDOW);

    // 谁抢到锁谁负责这一批；抢不到说明另一个进程已经在发了
    let Ok(guard) = OpenOptions::new().create_new(true).write(true).open(lock_path()) else {
        return None;
    };

    std::thread::sleep(Duration::from_millis(60));

    let mut text = String::new();
    if let Ok(mut file) = fs::File::open(pending_path()) {
        let _ = file.read_to_string(&mut text);
    }
    // 先清空再放锁，避免下一批读到旧路径
    let _ = fs::write(pending_path(), b"");
    drop(guard);
    let _ = fs::remove_file(lock_path());

    let mut list: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || list.iter().any(|seen| seen == line) {
            continue;
        }
        list.push(line.to_string());
    }
    if list.is_empty() {
        list = mine;
    }
    Some(list)
}