//! 独立游戏包。程序旁的只读清单固定入口、资源目录和源文件清单。
//! 清单不提供任意命令行、可执行文件或凭据路径。
use super::{CliArgs, parse_args_from, renderer::asset_path};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn user_directory() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
    }
}

pub fn player_args() -> Result<CliArgs, String> {
    let binary = std::env::current_exe().map_err(|e| e.to_string())?;
    let folder = binary.parent().ok_or("找不到程序目录")?;
    let root = if cfg!(target_os = "macos") && folder.file_name().is_some_and(|n| n == "MacOS") {
        folder.parent().unwrap().join("Resources")
    } else {
        folder.join("game")
    };
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("-psn_"))
        .collect();
    if !root.join("neko-game.json").is_file() {
        return parse_args_from(args);
    }
    let user = user_directory().ok_or("找不到用户存档目录")?;
    parse_package(&root, &user, args)
}

fn parse_package(root: &Path, user: &Path, args: Vec<String>) -> Result<CliArgs, String> {
    let manifest = asset_path(root, "neko-game.json")?;
    let data: Value = serde_json::from_slice(&std::fs::read(manifest).map_err(|e| e.to_string())?)
        .map_err(|e| format!("游戏清单无法解析：{e}"))?;
    let field = |k: &str| {
        data.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("游戏清单缺少 {k}"))
    };
    let id = field("id")?;
    if id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("游戏标识符无效".into());
    }
    let profile = user.join(id);
    let folder = data
        .get("saveFolder")
        .and_then(|v| v.as_str())
        .unwrap_or("saves");
    if folder.is_empty()
        || folder.len() > 64
        || !folder
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || v == b'_' || v == b'-')
    {
        return Err("存档目录名称无效".into());
    }
    let mut cli = vec![
        "--title".to_string(),
        field("title")?.into(),
        "--call".into(),
        field("entry")?.into(),
        "--desktop".into(),
        "--width".into(),
        "1280".into(),
        "--height".into(),
        "800".into(),
        "--asset-root".into(),
        root.to_string_lossy().into_owned(),
        "--save-dir".into(),
        profile.join(folder).to_string_lossy().into_owned(),
    ];
    let scripts = data["files"]
        .as_array()
        .ok_or("游戏清单必须列出 Faux 脚本")?;
    for s in scripts {
        let rel = s
            .as_str()
            .filter(|x| x.ends_with(".fox"))
            .ok_or("需要 .fox 脚本")?;
        let path = asset_path(root, rel)?;
        if !path.is_file() {
            return Err(format!("{rel} 不是文件"));
        }
        cli.push(path.to_string_lossy().into_owned());
    }
    let mut args = args.into_iter();
    let mut modded = false;
    let mut supplied_save = false;
    while let Some(s) = args.next() {
        match s.as_str() {
            "--mod" | "--width" | "--height" | "--present-mode" | "--save-dir" | "--replay"
            | "--open-image" | "--frames" | "--load-save" | "--send-input" | "--headless-png" => {
                if s == "--mod" {
                    modded = true;
                }
                if s == "--save-dir" {
                    supplied_save = true;
                }
                let arg = args.next().ok_or_else(|| format!("{s} 缺少参数"))?;
                cli.push(s);
                cli.push(arg);
            }
            _ => return Err("游戏包不支持该启动参数".into()),
        }
    }
    let mut game = parse_args_from(cli)?;
    if let Some(catalog) = data["atelier"].as_str() {
        asset_path(root, catalog)?;
        game.atelier = Some(catalog.to_string());
    }
    // 离屏重放按帧推进本地作品，不因主机快慢抢跑。回放不装入凭据。
    if game.atelier.is_some() && game.headless_png.is_some() && game.replay.is_some() {
        game.await_reply = true;
    }
    if let Some(added) = data.get("saveAdditions") {
        game.save_additions = if added
            .as_array()
            .is_some_and(|v| v.first().is_some_and(|s| s.is_string()))
        {
            vec![
                serde_json::from_value(added.clone())
                    .map_err(|_| "saveAdditions 应为资源全名数组")?,
            ]
        } else {
            serde_json::from_value(added.clone())
                .map_err(|_| "saveAdditions 应是按发行顺序排列的资源组")?
        };
    }
    if modded && !supplied_save {
        // 由用户显式加载的脚本有独立的营业记录。
        game.save_dir = Some(profile.join(format!("mod-{folder}")));
    }
    if !modded
        && game.headless_png.is_none()
        && game.replay.is_none()
        && game.send_inputs.is_empty()
        && let Some(prompt) = data["assistant"].as_str()
        && profile.join("flash.key").is_file()
    {
        game.assistant_key = Some(profile.join("flash.key"));
        game.assistant_prompt = Some(prompt.to_owned());
    }
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_keeps_identity_and_credentials_separate() {
        let root = std::env::temp_dir().join(format!("faux-package-test-{}", std::process::id()));
        let profile = root.join("TestGame");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("flash.key"), "").unwrap();
        std::fs::write(root.join("game.fox"), "module demo.game : sim").unwrap();
        let mut manifest = serde_json::json!({"title":"游戏","id":"TestGame","files":["game.fox"],"entry":"demo.game.setup","assistant":"prompt.txt"});
        let write =
            |data: &Value| std::fs::write(root.join("neko-game.json"), data.to_string()).unwrap();
        write(&manifest);
        let app = parse_package(&root, &root, vec![]).unwrap();
        assert_eq!(app.save_dir, Some(profile.join("saves")));
        assert_eq!(app.assistant_key, Some(profile.join("flash.key")));
        let test = parse_package(&root, &root, vec!["--replay".into(), "qa.json".into()]).unwrap();
        assert!(test.assistant_key.is_none());
        std::fs::write(root.join("atelier.json"), "{}").unwrap();
        let mut offline = manifest.clone();
        offline["atelier"] = serde_json::json!("atelier.json");
        write(&offline);
        let trial = parse_package(
            &root,
            &root,
            vec![
                "--replay".into(),
                "qa.json".into(),
                "--headless-png".into(),
                "qa.png".into(),
            ],
        )
        .unwrap();
        assert!(trial.assistant_key.is_none() && trial.await_reply);
        write(&manifest);
        let modded = parse_package(&root, &root, vec!["--mod".into(), "m.fox".into()]).unwrap();
        assert_eq!(modded.save_dir, Some(profile.join("mod-saves")));
        assert!(modded.assistant_key.is_none());
        assert!(
            parse_package(
                &root,
                &root,
                vec!["--assistant-key-file".into(), "secret".into()]
            )
            .is_err()
        );
        manifest["files"] = serde_json::json!(["../test.fox"]);
        write(&manifest);
        assert!(parse_package(&root, &root, vec![]).is_err());
        manifest["id"] = serde_json::json!("../bad");
        write(&manifest);
        assert!(parse_package(&root, &root, vec![]).is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
