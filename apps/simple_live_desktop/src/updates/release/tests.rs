use super::*;
use serde_json::json;

fn published(tag: &str) -> Value {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let assets: Vec<_> = ["windows-x64.zip", "macos-arm64.dmg", "linux-x64.deb"]
        .into_iter()
        .map(|suffix| {
            json!({
                "name": format!("simple_live_desktop-{version}-{suffix}"),
                "size": 7,
                "state": "uploaded",
                "browser_download_url": "https://example.invalid"
            })
        })
        .collect();
    json!({
        "tag_name": tag, "draft": false, "prerelease": false,
        "html_url": "https://example.invalid", "assets": assets
    })
}

pub(in crate::updates) fn version(tag: &str) -> Option<Check> {
    github(&published(tag), ORIGINAL).map(Check::Published)
}

#[test]
fn desktop_asset_must_match_platform_version_and_uploaded_state() {
    let mut row = published("v1.2.3");
    assert!(github(&row, ORIGINAL).is_some());
    row["tag_name"] = json!("2.3.4");
    assert!(github(&row, ORIGINAL).is_none());
    for invalid in [
        json!([]),
        json!([{"name":"tv-2.3.4.apk","size":8,"state":"uploaded"}]),
        json!([{"name":"simple_live_desktop-2.3.4-windows-x64.zip.sha256","size":8,"state":"uploaded"}]),
    ] {
        row["assets"] = invalid;
        assert!(github(&row, ORIGINAL).is_none());
    }
    for (key, value) in [("state", json!("new")), ("size", json!(0))] {
        let mut row = published("1.2.3");
        for asset in row["assets"].as_array_mut().unwrap() {
            asset[key] = value.clone();
        }
        assert!(github(&row, ORIGINAL).is_none());
    }
}

#[test]
fn strict_stable_tags_and_numeric_ordering() {
    for tag in [
        "main",
        "1.2",
        "1.2.3-beta.1",
        "1.2.3+build",
        "v01.0.0",
        "v2.0.0/../../x",
        "2.0.0?x",
        "v1.0.0 ",
    ] {
        assert!(stable(tag).is_none(), "{tag}");
    }
    for tag in ["1.10.0", "v1.10.0"] {
        let release = github(&published(tag), ORIGINAL).unwrap();
        assert!(release.newer_than("1.9.9"));
        assert!(release.newer_than("1.10.0-rc.1"));
        assert!(!release.newer_than("1.10.0"));
        assert!(!release.newer_than("1.10.0+local"));
        assert!(!release.newer_than("2.0.0"));
        assert_eq!(
            release.page,
            format!("https://github.com/{ORIGINAL}/releases/tag/{tag}")
        );
    }
}

#[test]
fn ignores_drafts_prereleases_and_unusable_data() {
    for key in ["draft", "prerelease"] {
        let mut data = published("2.0.0");
        data[key] = json!(true);
        assert!(github(&data, ORIGINAL).is_none());
    }
    for data in [
        json!({"tag_name":"2.0.0"}),
        json!({"message":"rate limited"}),
    ] {
        assert!(github(&data, ORIGINAL).is_none());
    }
    let data = json!({"versions":[
        {"version":"v1.9.0"}, {"version":"1.11.1"}, {"version":"1.10.2"},
        {"version":"2.0.0-beta"}, {"version":"main"}, null
    ]});
    assert_eq!(jsdelivr(&data).unwrap().to_string(), "1.11.1");
    assert!(jsdelivr(&json!({"versions":[]})).is_none());
}

fn identity(repo: &str) -> String {
    json!({"id":REPOSITORY_ID,"full_name":repo,"owner":{"id":OWNER_ID}}).to_string()
}

// 回环地址依次核对请求路径。重定向中的路径绝不能被请求。
async fn simulate(responses: Vec<(String, u16, String)>) -> Option<Check> {
    simulate_from(ORIGINAL, responses).await
}

async fn simulate_from(repo: &str, responses: Vec<(String, u16, String)>) -> Option<Check> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    let task = tokio::spawn(async move {
        for (path, code, body) in responses {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut request = String::new();
            BufReader::new(&mut socket)
                .read_line(&mut request)
                .await
                .unwrap();
            assert_eq!(request, format!("GET /{path} HTTP/1.1\r\n"));
            let response = format!(
                "HTTP/1.1 {code} Test\r\nLocation: /forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    let client = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let result = latest(
        &client,
        &base,
        &format!("{base}/mirror"),
        &format!("https://github.com/{repo}"),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    result
}

fn list(repo: &str) -> String {
    format!("{repo}/releases?per_page={PAGE_SIZE}")
}

#[tokio::test]
async fn mixed_channels_and_untrusted_links_do_not_hide_desktop() {
    let tags = [
        "tv-v9.0.0",
        "android-v8.0.0",
        "ios-v7.0.0",
        "harmonyos-v6.0.0",
        "v1.10.0",
        "1.9.9",
    ];
    let rows = Value::Array(tags.into_iter().map(published).collect());
    let result = simulate(vec![
        (ORIGINAL.into(), 200, identity(ORIGINAL)),
        (list(ORIGINAL), 200, rows.to_string()),
    ])
    .await;
    let Some(Check::Published(found)) = result else {
        panic!()
    };
    assert_eq!(found.version.to_string(), "1.10.0");
    assert_eq!(
        found.page,
        format!("https://github.com/{ORIGINAL}/releases/tag/v1.10.0")
    );
}

#[tokio::test]
async fn renamed_build_does_not_fall_back_to_the_old_name() {
    let result = simulate_from(
        RENAMED,
        vec![
            (RENAMED.into(), 200, identity(RENAMED)),
            (list(RENAMED), 200, json!([published("1.10.0")]).to_string()),
        ],
    )
    .await;
    assert!(matches!(result, Some(Check::Published(_))));
    assert!(
        simulate_from(RENAMED, vec![(RENAMED.into(), 404, "{}".into())])
            .await
            .is_none()
    );
    assert!(simulate_from("other/unknown", vec![]).await.is_none());
}

#[tokio::test]
async fn a_move_must_keep_the_pinned_identity() {
    for code in [301, 308, 404] {
        let result = simulate(vec![
            (ORIGINAL.into(), code, "{}".into()),
            (RENAMED.into(), 200, identity(RENAMED)),
            (list(RENAMED), 200, json!([published("1.10.0")]).to_string()),
        ])
        .await;
        let Some(Check::Published(found)) = result else {
            panic!()
        };
        assert_eq!(
            found.page,
            format!("https://github.com/{RENAMED}/releases/tag/1.10.0")
        );
    }
    for wrong in [
        json!({"id":1,"full_name":RENAMED,"owner":{"id":OWNER_ID}}),
        json!({"id":REPOSITORY_ID,"full_name":RENAMED,"owner":{"id":1}}),
        json!({"id":REPOSITORY_ID,"full_name":"other/repo","owner":{"id":OWNER_ID}}),
    ] {
        assert!(
            simulate(vec![
                (ORIGINAL.into(), 301, "{}".into()),
                (RENAMED.into(), 200, wrong.to_string()),
            ])
            .await
            .is_none()
        );
    }
    for code in [302, 403, 429, 503] {
        assert!(
            simulate(vec![(ORIGINAL.into(), code, "{}".into())])
                .await
                .is_none()
        );
    }
}

#[tokio::test]
async fn a_mirror_or_missing_assets_never_confirm_a_download() {
    for (code, body, mirror_tag) in [
        (403, "{}".into(), "2.0.0"),
        (429, "{}".into(), "1.0.0"),
        (200, "bad json".into(), "2.0.0"),
        (200, " ".repeat(MAX_BYTES + 1), "2.0.0"),
        (200, "[]".into(), "not-a-version"),
        (200, json!([published("tv-v9.0.0")]).to_string(), "1.2.3"),
    ] {
        let result = simulate(vec![
            (ORIGINAL.into(), 200, identity(ORIGINAL)),
            (list(ORIGINAL), code, body),
            (
                format!("mirror/{ORIGINAL}"),
                200,
                json!({"versions":[{"version":mirror_tag}]}).to_string(),
            ),
        ])
        .await;
        let Some(Check::Manual { page, tag }) = result else {
            panic!()
        };
        assert_eq!(tag, stable(mirror_tag));
        assert_eq!(page, format!("https://github.com/{ORIGINAL}/releases"));
    }
}

#[tokio::test]
#[ignore = "需要访问 GitHub Releases 和 jsDelivr 公共接口"]
async fn public_release_channels() {
    let client = client().unwrap();
    let repo = verified(&client, API, REPOSITORY)
        .await
        .expect("无法确认仓库身份");
    let Some(Check::Published(release)) = latest(&client, API, MIRROR, REPOSITORY).await else {
        panic!("未找到桌面附件")
    };
    let data = json(&client, &format!("{MIRROR}/{repo}"))
        .await
        .expect("jsDelivr 不可用");
    println!(
        "GitHub {} · jsDelivr {}",
        release.version,
        jsdelivr(&data).unwrap()
    );
}
