use super::*;
use serde_json::json;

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
        let release = github(&json!({
            "tag_name": tag, "draft": false, "prerelease": false,
            "html_url": "https://example.invalid"
        }))
        .unwrap();
        assert!(release.newer_than("1.9.9"));
        assert!(release.newer_than("1.10.0-rc.1"));
        assert!(!release.newer_than("1.10.0"));
        assert!(!release.newer_than("1.10.0+local"));
        assert!(!release.newer_than("2.0.0"));
        assert_eq!(release.page(), format!("{REPOSITORY}/releases/tag/{tag}"));
    }
}

#[test]
fn ignores_drafts_prereleases_and_unusable_data() {
    for data in [
        json!({"tag_name":"2.0.0","draft":true,"prerelease":false}),
        json!({"tag_name":"2.0.0","draft":false,"prerelease":true}),
        json!({"tag_name":"2.0.0"}),
        json!({"message":"rate limited"}),
    ] {
        assert!(github(&data).is_none());
    }
    let data = json!({"versions":[
        {"version":"v1.9.0"}, {"version":"1.11.1"}, {"version":"1.10.2"},
        {"version":"2.0.0-beta"}, {"version":"main"}, null
    ]});
    let latest = jsdelivr(&data).unwrap();
    assert_eq!(latest.version.to_string(), "1.11.1");
    assert_eq!(latest.page(), format!("{REPOSITORY}/releases/latest"));
    assert!(jsdelivr(&json!({"versions":[]})).is_none());
}

// 测试只在回环地址提供一次响应，不修改生产环境的 HTTPS 限制。
async fn endpoint(code: u16, body: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let response = format!(
        "HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = server.accept().await {
            let mut request = [0; 2048];
            let _ = socket.read(&mut request).await;
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    url
}

#[tokio::test]
async fn primary_wins_and_failures_use_the_mirror() {
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let primary = endpoint(
        200,
        r#"{"tag_name":"v1.2.0","draft":false,"prerelease":false}"#,
    )
    .await;
    let mirror = endpoint(200, r#"{"versions":[{"version":"2.0.0"}]}"#).await;
    let result = latest(&client, &primary, &mirror).await.unwrap();
    assert!(!result.mirrored());
    assert_eq!(result.version.to_string(), "1.2.0");

    // 如果成功时也请求了备用通道，这个单次响应就已被消耗。
    let limited = endpoint(403, "{}").await;
    let result = latest(&client, &limited, &mirror).await.unwrap();
    assert!(result.mirrored());
    assert_eq!(result.version.to_string(), "2.0.0");
    for body in ["bad json", "{}", &" ".repeat(MAX_BYTES + 1)] {
        let bad = endpoint(200, body).await;
        let mirror = endpoint(200, r#"{"versions":[{"version":"1.0.1"}]}"#).await;
        assert!(latest(&client, &bad, &mirror).await.unwrap().mirrored());
    }
    let offline = "http://127.0.0.1:0";
    let mirror = endpoint(200, r#"{"versions":[{"version":"1.1.0"}]}"#).await;
    assert!(latest(&client, offline, &mirror).await.unwrap().mirrored());
    let failed = endpoint(503, "").await;
    assert!(
        latest(&client, &failed, &endpoint(502, "").await)
            .await
            .is_none()
    );
}

#[tokio::test]
#[ignore = "需要访问 GitHub Releases 和 jsDelivr 公共接口"]
async fn public_release_channels() {
    let client = client().unwrap();
    let (primary, mirror) = endpoints().unwrap();
    let direct = github(&json(&client, &primary).await.expect("GitHub 不可用")).unwrap();
    let backup = jsdelivr(&json(&client, &mirror).await.expect("jsDelivr 不可用")).unwrap();
    println!("GitHub {} · jsDelivr {}", direct.version, backup.version);
}
