use std::path::{Path, PathBuf};
use std::process::Command;

/// windres 是 ANSI 程序：路径里有中文（本仓库在 `未知`、用户名 `乐幻`）时
/// 预处理和输出都会失败，而且失败是静默的——表现就是 exe 永远没有图标。
/// 所以这里先把 .rc 和 .ico 复制到纯 ASCII 目录，再在那儿编译资源。
fn ascii_workdir() -> PathBuf {
    for cand in ["C:\\hishare-rc", "D:\\hishare-rc"] {
        let p = PathBuf::from(cand);
        if p.parent().map(|d| d.exists()).unwrap_or(false) {
            if std::fs::create_dir_all(&p).is_ok() {
                return p;
            }
        }
    }
    std::env::temp_dir().join("hishare-rc")
}

/// 找 windres：先环境变量，再 PATH，再几个常见安装位置。
/// 同时返回它所在目录（windres 调 gcc 做预处理，目录必须进 PATH）。
fn find_windres() -> Option<(PathBuf, PathBuf)> {
    if let Some(v) = std::env::var("HISHARE_WINDRES").ok().filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(v);
        if p.is_file() {
            return p.parent().map(|d| (p.clone(), d.to_path_buf()));
        }
    }
    let names = ["windres.exe", "windres"];
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for n in names {
                let cand = dir.join(n);
                if cand.is_file() {
                    return Some((cand, dir));
                }
            }
        }
    }
    for dir in [
        "C:\\msys64\\mingw64\\bin",
        "C:\\msys64\\ucrt64\\bin",
        "C:\\msys64\\usr\\bin",
        "C:\\mingw64\\bin",
    ] {
        let cand = Path::new(dir).join("windres.exe");
        if cand.is_file() {
            return Some((cand, PathBuf::from(dir)));
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/hishare.rc");
    println!("cargo:rerun-if-changed=assets/hishare-cli.rc");
    println!("cargo:rerun-if-changed=assets/hishare.ico");
    println!("cargo:rerun-if-env-changed=HISHARE_WINDRES");

    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    if out_dir.is_empty() {
        return;
    }

    let Some((windres, windres_dir)) = find_windres() else {
        println!("cargo:warning=找不到 windres，hishare.exe 不带图标/版本资源");
        return;
    };

    let work = ascii_workdir();
    if std::fs::create_dir_all(&work).is_err() {
        println!("cargo:warning=无法创建 {}，跳过图标资源", work.display());
        return;
    }
    if let Err(e) = std::fs::copy("assets/hishare.ico", work.join("hishare.ico")) {
        println!("cargo:warning=复制图标失败：{e}");
        return;
    }

    let mut path_env = std::ffi::OsString::from(&windres_dir);
    if let Some(old) = std::env::var_os("PATH") {
        path_env.push(";");
        path_env.push(old);
    }

    let jobs: [(&str, &str, &str); 2] = [
        ("hishare", "assets/hishare.rc", "hishare.res.o"),
        ("hishare-cli", "assets/hishare-cli.rc", "hishare-cli.res.o"),
    ];

    for (bin, rc, obj_name) in jobs {
        let rc_path = Path::new(rc);
        if !rc_path.exists() {
            println!("cargo:warning=缺少 {rc}，{bin}.exe 不带图标/版本资源");
            continue;
        }
        // rc 内容不动，只放到 ASCII 目录里编译；ico 相对路径指向同目录
        let Ok(text) = std::fs::read_to_string(rc_path) else {
            println!("cargo:warning=读不了 {rc}");
            continue;
        };
        let staged_rc = work.join(Path::new(rc).file_name().unwrap());
        if std::fs::write(&staged_rc, text).is_err() {
            println!("cargo:warning=写入 {rc} 的副本失败");
            continue;
        }
        let obj = work.join(obj_name);
        let result = Command::new(&windres)
            .args(["--codepage=65001", "-i"])
            .arg(&staged_rc)
            .arg("-o")
            .arg(&obj)
            .arg("--output-format=coff")
            .env("PATH", &path_env)
            .status();

        match result {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg-bin={bin}={}", obj.display());
            }
            Ok(status) => println!(
                "cargo:warning=windres 处理 {rc} 退出码 {status}，{bin}.exe 不带图标/版本资源"
            ),
            Err(e) => println!("cargo:warning=windres 跑不起来（{e}），{bin}.exe 不带图标/版本资源"),
        }
    }
}