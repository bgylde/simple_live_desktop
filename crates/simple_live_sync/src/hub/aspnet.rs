//! 可选 .NET 8 框架互通检查。使用本机引用程序集与 Roslyn，既不调用还原也不下载包。
use super::{Event, Hub, List};
use serde_json::json;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

fn installed(dir: &Path, runtime: bool) -> PathBuf {
    fs::read_dir(dir)
        .expect("需要本机 .NET 8 运行库、引用程序集和 .NET 8 或更新 SDK")
        .flatten()
        .filter_map(|f| {
            let v = f
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            (v.len() == 3 && if runtime { v[0] == 8 } else { v[0] >= 8 }).then(|| (v, f.path()))
        })
        .max()
        .expect("缺少适用的 .NET 版本")
        .1
}

// 只编译原版公开 DTO，不启动 UWP、读取其设置或引用应用程序集。
// 使用已有的 UWP x64 构建产物，以免还原包或触碰用户目录。
fn legacy_client(dir: &Path, source: &Path, refs: &mut String) {
    let uwp = PathBuf::from(
        env::var_os("SIMPLE_LIVE_DESKTOP_UWP_DIR")
            .expect("请设置原 UWP 项目目录 SIMPLE_LIVE_DESKTOP_UWP_DIR"),
    );
    let bin = ["Debug", "Release"]
        .map(|mode| uwp.join("bin/x64").join(mode))
        .into_iter()
        .find(|path| {
            path.join("Microsoft.AspNetCore.SignalR.Client.dll")
                .is_file()
        })
        .expect("需要已有的 UWP x64 SignalR.Client 和 Newtonsoft.Json 构建依赖");
    for assembly in [
        "Microsoft.AspNetCore.Http.Connections.Client",
        "Microsoft.AspNetCore.SignalR.Client.Core",
        "Microsoft.AspNetCore.SignalR.Client",
        "Newtonsoft.Json",
    ] {
        let file = format!("{assembly}.dll");
        fs::copy(bin.join(&file), dir.join(&file)).unwrap();
        refs.push_str(&format!("-r:{file}\n"));
    }
    // UWP 的 netstandard 客户端在运行期还需要此兼容程序集。
    let compat = "Microsoft.Bcl.AsyncInterfaces.dll";
    fs::copy(bin.join(compat), dir.join(compat)).unwrap();
    let mut dtos = String::from("using Newtonsoft.Json;\nnamespace Legacy {\n");
    for (file, first_class) in [
        ("FavoriteVM.cs", "FavoriteJsonItem"),
        ("SyncVM.cs", "Resp<T>"),
    ] {
        let text = fs::read_to_string(uwp.join("ViewModels").join(file)).unwrap();
        let first = text.find(&format!("public class {first_class}")).unwrap();
        dtos.push_str(text[first..].trim_end().strip_suffix('}').unwrap());
    }
    dtos.push('}');
    fs::write(dir.join("Models.cs"), dtos).unwrap();
    fs::copy(
        source.join("tests/fixtures/Legacy.cs"),
        dir.join("Legacy.cs"),
    )
    .unwrap();
    refs.push_str("-define:LEGACY\nModels.cs\nLegacy.cs\n");
}

fn start(dir: &Path, source: &Path, legacy: bool) -> Child {
    let root = PathBuf::from(env::var_os("ProgramFiles").unwrap()).join("dotnet");
    let dotnet = || {
        let mut cmd = Command::new(root.join("dotnet.exe"));
        cmd.current_dir(dir).env_clear();
        for key in ["SystemRoot", "WINDIR", "SystemDrive"] {
            cmd.env(key, env::var_os(key).unwrap());
        }
        for key in [
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
            "TEMP",
            "TMP",
            "DOTNET_CLI_HOME",
        ] {
            cmd.env(key, dir);
        }
        cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1");
        cmd
    };
    let mut refs = String::new();
    for pack in ["Microsoft.NETCore.App.Ref", "Microsoft.AspNetCore.App.Ref"] {
        let files = installed(&root.join("packs").join(pack), true).join("ref/net8.0");
        for entry in fs::read_dir(files).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "dll") {
                refs.push_str(&format!("-r:\"{}\"\n", path.display()));
            }
        }
    }
    if legacy {
        legacy_client(dir, source, &mut refs);
    }
    fs::write(dir.join("refs.rsp"), refs).unwrap();
    fs::copy(
        source.join("tests/fixtures/SyncHub.cs"),
        dir.join("SyncHub.cs"),
    )
    .unwrap();
    let compiler = installed(&root.join("sdk"), false).join("Roslyn/bincore/csc.dll");
    let status = dotnet()
        .arg(compiler)
        .args([
            "-nologo",
            "-noconfig",
            "-nostdlib",
            "-out:SyncHub.dll",
            "@refs.rsp",
            "SyncHub.cs",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "无法编译本机 SignalR 夹具");
    fs::write(
        dir.join("SyncHub.runtimeconfig.json"),
        r#"{"runtimeOptions":{
        "tfm":"net8.0","framework":{"name":"Microsoft.AspNetCore.App","version":"8.0.0"}
    }}"#,
    )
    .unwrap();
    dotnet()
        .arg("SyncHub.dll")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap()
}

fn poll_event(hub: &mut Hub) -> Event {
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(event) = hub.poll() {
            return event;
        }
        assert!(Instant::now() < limit, "未收到预期事件");
        sleep(Duration::from_millis(5));
    }
}

fn next(hub: &mut Hub) -> Event {
    match poll_event(hub) {
        Event::Failed(reason) | Event::Closed(reason) => panic!("同步失败: {reason}"),
        event => event,
    }
}

// 生成完整调用（含二次 JSON 转义与 RS）恰好达到指定字节数的合成列表。
// 不能用内层数组的长度近似。两个样本的数组本身都小于 32 KiB。
fn favorites_at(size: usize) -> Vec<u8> {
    let mut rows = vec![];
    let mut wire = super::Socket::invocation("3", "SendFavorite", json!(["TEST17", false, "[]"]))
        .unwrap()
        .len();
    for n in 1.. {
        let row = json!({"siteId":"huya","id":format!("huya_{n:03}"),"roomId":format!("{n:03}"),
            "userName":"甲","face":"","addTime":"2024-02-29 00:00:00.2"});
        let delta = json!(row.to_string()).to_string().len() - 2 + usize::from(!rows.is_empty());
        if wire + delta > size {
            break;
        }
        wire += delta;
        rows.push(row);
    }
    rows[0]["userName"] = format!("甲{}", "x".repeat(size - wire)).into();
    let data = serde_json::to_string(&rows).unwrap();
    assert!(data.len() < 32 * 1024);
    assert_eq!(
        super::Socket::invocation("3", "SendFavorite", json!(["TEST17", false, data]))
            .unwrap()
            .len(),
        size
    );
    data.into_bytes()
}

fn exchange(port: u16) {
    let url = format!("http://127.0.0.1:{port}/sync");
    let mut host = Hub::connect(&url, None).unwrap();
    assert!(
        matches!(next(&mut host), Event::Connected{ creator: true, room_id } if room_id == "TEST17")
    );
    assert!(matches!(next(&mut host), Event::Users(1)));
    let mut guest = Hub::connect(&url, Some("test17")).unwrap();
    assert!(matches!(
        next(&mut guest),
        Event::Connected { creator: false, .. }
    ));
    for (client, local) in [(&mut host, 0), (&mut guest, 1)] {
        assert!(matches!(next(client), Event::Users(2)));
        assert!(client.participants()[local].is_current);
        assert!(client.participants()[0].is_creator);
    }
    let Event::Incoming {
        list: List::Favorites,
        overlay: false,
        data,
    } = next(&mut guest)
    else {
        panic!("加入时遗漏关注推送");
    };
    let favorite: serde_json::Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(favorite[0]["userName"], "甲");
    assert_eq!(favorite[0]["roomId"], "007");
    assert_eq!(favorite[0]["addTime"], "2024-02-29 00:00:00.2");

    let history = r#"[{"siteId":"huya","id":"huya_007","roomId":"007","userName":"甲","face":"","updateTime":"2024-02-29 12:34:56.2"}]"#;
    guest
        .send(List::History, false, history.as_bytes().to_vec())
        .unwrap();
    assert!(matches!(
        next(&mut guest),
        Event::Sent {
            list: List::History
        }
    ));
    assert!(
        matches!(next(&mut host), Event::Incoming { list: List::History, overlay: false, data }
        if serde_json::from_slice::<serde_json::Value>(&data).unwrap() == serde_json::from_str::<serde_json::Value>(history).unwrap())
    );
    let words = r#"["合成词"]"#.as_bytes();
    host.send(List::Keywords, true, words.to_vec()).unwrap();
    assert!(matches!(
        next(&mut host),
        Event::Sent {
            list: List::Keywords
        }
    ));
    assert!(
        matches!(next(&mut guest), Event::Incoming { list: List::Keywords, overlay: true, data } if data == words)
    );
    // 默认 AddSignalR。超长请求必须留在本地，不能把房间断开或拆成多次替换。
    host.send(List::Favorites, false, favorites_at(32769))
        .unwrap();
    match poll_event(&mut host) {
        Event::Failed(super::OVERSIZE) => (),
        Event::Closed(reason) => panic!("超长关注列表导致房间断开: {reason}"),
        _ => panic!("未在本地拒绝超长列表"),
    }
    let favorites = favorites_at(32768);
    host.send(List::Favorites, false, favorites.clone())
        .unwrap();
    assert!(matches!(
        next(&mut host),
        Event::Sent {
            list: List::Favorites
        }
    ));
    assert!(
        matches!(next(&mut guest), Event::Incoming { list: List::Favorites, overlay:false,data } if data == favorites)
    );
    drop(host);
    assert!(matches!(
        poll_event(&mut guest),
        Event::Closed("同步房间已关闭")
    ));
    assert!(guest.participants().is_empty() && guest.poll().is_none());
}

#[test]
#[ignore = "需本机 .NET 8 ASP.NET Core 运行库及 SDK，仅监听 IPv4 回环"]
fn aspnetcore_loopback() {
    run_fixture(false, |port, _| exchange(port));
}

#[test]
#[ignore = "需 .NET 8 与已有 UWP x64 构建依赖，仅在本机与旧版 .NET 客户端双向交换合成数据"]
fn syncvm_dotnet_loopback() {
    run_fixture(true, legacy_exchange);
}

fn legacy_exchange(port: u16, dir: &Path) {
    use crate::webdav;
    use simple_live_store::{Room, Store};
    use std::sync::atomic::AtomicBool;

    let mut db = Store::open(dir.join("synthetic.db")).unwrap();
    let room = Room {
        site: "douyu".into(),
        id: "007".into(),
        anchor: "本地".into(),
        ..Default::default()
    };
    db.set_favorite(&room, true).unwrap();
    db.record_watch(&room).unwrap();
    db.save_player_settings(
        json!({"keywords":["本地"],"volume":7}),
        &db.player_defaults().unwrap(),
    )
    .unwrap();
    let original = (
        db.favorites(0, 10).unwrap(),
        db.history_entries(0, 10).unwrap(),
    );
    // 每个导入仅追加合成数据。旧端的 overlay 不能跳过本地预览或清除同号的其他站点。
    let merge_then_undo = |db: &mut Store, list, bytes: &[u8]| {
        assert_eq!(webdav::list_len(bytes, list), Some(1));
        let preview = db.preview_list(bytes, list).unwrap();
        // 词表若整表替换会移除一个本地词，预览会将其列为冲突。
        assert_eq!(
            (preview.added, preview.conflicts, preview.skipped),
            (1, usize::from(list == List::Keywords), 0)
        );
        assert_eq!(db.favorites(0, 10).unwrap(), original.0);
        assert_eq!(db.history_entries(0, 10).unwrap(), original.1);
        assert_eq!(
            db.export_list(List::Keywords).unwrap(),
            r#"["本地"]"#.as_bytes()
        );
        assert_eq!(db.apply_exchange(preview, false).unwrap(), 1);
        let export = db.export_list(list).unwrap();
        assert_eq!(webdav::list_len(&export, list), Some(2));
        assert_eq!(db.undo_exchange().unwrap(), 1);
        assert_eq!(db.favorites(0, 10).unwrap(), original.0);
        assert_eq!(db.history_entries(0, 10).unwrap(), original.1);
        assert_eq!(
            db.export_list(List::Keywords).unwrap(),
            r#"["本地"]"#.as_bytes()
        );
        export
    };
    let cancel = AtomicBool::new(false);
    let dav = webdav::loopback_favorites(port, &cancel).unwrap();
    let merged = merge_then_undo(&mut db, List::Favorites, dav.bytes().unwrap());
    dav.upload(merged, &cancel).unwrap();

    let mut guest = Hub::connect(&format!("http://127.0.0.1:{port}/sync"), Some("test17")).unwrap();
    assert!(matches!(
        next(&mut guest),
        Event::Connected { creator: false, .. }
    ));
    assert!(matches!(next(&mut guest), Event::Users(2)));
    let participants = guest.participants();
    assert_eq!(participants[0].app, "聚合直播");
    assert!(participants[0].is_creator && !participants[0].is_current);
    assert!(participants[1].is_current && !participants[1].is_creator);
    let mut replies = vec![];
    for (expected, replace) in [
        (List::Favorites, true),
        (List::History, false),
        (List::Keywords, true),
    ] {
        let Event::Incoming {
            list,
            overlay,
            data,
        } = next(&mut guest)
        else {
            panic!("未收到旧端交换数据");
        };
        assert_eq!((list, overlay), (expected, replace));
        replies.push((list, !overlay, merge_then_undo(&mut db, list, &data)));
    }
    for (list, overlay, data) in replies {
        guest.send(list, overlay, data).unwrap();
        assert!(matches!(next(&mut guest), Event::Sent { list: sent } if sent == list));
    }
    // Sent 只代表 Hub 已受理；另等旧端回调完成反序列化和逐字段核对。
    let end = Instant::now() + Duration::from_secs(3);
    while fs::read(dir.join("verified")).as_deref().ok() != Some(b"ok") {
        assert!(Instant::now() < end, "旧端未验证合并后的数据");
        sleep(Duration::from_millis(10));
    }
}

fn run_fixture(legacy: bool, exchange: fn(u16, &Path)) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = source.ancestors().nth(2).unwrap().join("target");
    fs::create_dir_all(&target).unwrap();
    let temp = tempfile::Builder::new()
        .prefix("signalr-")
        .tempdir_in(target)
        .unwrap();
    let port_file = temp.path().join("port");
    let mut child = start(temp.path(), source, legacy);
    // 关闭子进程的 stdin 即通知 Kestrel 退出。异常路径由夹具的 12 秒自限兜底。
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(port) = fs::read_to_string(&port_file)
                .ok()
                .and_then(|s| s.parse().ok())
            {
                exchange(port, temp.path());
                return;
            }
            assert!(
                child.try_wait().unwrap().is_none() && Instant::now() < end,
                "本地 Hub 未启动"
            );
            sleep(Duration::from_millis(10));
        }
    }));
    drop(child.stdin.take());
    let status = child.wait().unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
    assert!(status.success());
    temp.close().unwrap();
}
