use super::*;
use serde_json::json;

fn identity(repo: &str) -> String {
    json!({"id": REPOSITORY_ID, "full_name": repo, "owner": {"id": OWNER_ID}}).to_string()
}

fn sample_manifest() -> Value {
    json!({
        "schema": 1,
        "platforms": {
            "windows": {
                "version": "1.1.1",
                "tag": "1.1.1",
                "notes": "修复部分设备硬解异常",
                "assets": {
                    "x64": [
                        "simple_live_desktop-1.1.1-windows-x64-setup.exe",
                        "simple_live_desktop-1.1.1-windows-x64.zip"
                    ]
                }
            },
            "macos": {
                "version": "1.1.4",
                "tag": "v1.1.4",
                "notes": "修复启动闪退",
                "assets": { "arm64": ["simple_live_desktop-1.1.4-macos-arm64.dmg"] }
            },
            "linux": {
                "version": "1.1.0",
                "tag": "1.1.0",
                "notes": "全平台正式版",
                "assets": {
                    "x64": [
                        "simple_live_desktop-1.1.0-linux-x64.deb",
                        "simple_live_desktop-1.1.0-linux-x64.tar.gz"
                    ]
                }
            },
            "android": {
                "version": "1.1.3",
                "versionCode": 10103,
                "tag": "1.1.3",
                "notes": "修复手机播放",
                "assets": {
                    "arm64-v8a": ["simple_live-1.1.3-android-arm64-v8a.apk"],
                    "universal": ["simple_live-1.1.3-android-universal.apk"]
                }
            },
            "android-tv": {
                "version": "1.1.2",
                "versionCode": 10102,
                "tag": "1.1.2",
                "notes": "修复电视遥控",
                "assets": {
                    "universal": ["simple_live-1.1.2-android-tv-universal.apk"]
                }
            },
            "ios": {
                "version": "1.1.5",
                "versionCode": 5,
                "tag": "1.1.5",
                "notes": "修复折叠屏布局",
                "assets": {
                    "arm64": ["simple_live-1.1.5-ios.ipa"]
                }
            }
        }
    })
}

fn release_json(tag: &str, names: &[&str]) -> String {
    let assets: Vec<_> = names
        .iter()
        .map(|name| json!({"name": name, "state": "uploaded", "size": 1024}))
        .collect();
    json!({
        "tag_name": tag,
        "draft": false,
        "prerelease": false,
        "assets": assets
    })
    .to_string()
}

async fn simulate(
    repo: &str,
    responses: Vec<(&str, u16, String)>,
    target: Target<'_>,
) -> Option<UpdateCheck> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    let owned: Vec<(String, u16, String)> = responses
        .into_iter()
        .map(|(p, c, b)| (p.to_owned(), c, b))
        .collect();
    let task = tokio::spawn(async move {
        for (path, code, body) in owned {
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
    let http = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let result = check_with_endpoints(
        &http,
        &format!("{base}/api"),
        &format!("{base}/raw"),
        &format!("{base}/cdn"),
        &format!("https://github.com/{repo}"),
        target,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    result
}

#[test]
fn parses_valid_assets_and_sanitizes_notes() {
    let manifest = sample_manifest();
    let desktop = parse_manifest(
        &manifest,
        Target::Desktop {
            os: "windows",
            arch: "x86_64",
            current: "1.1.0",
        },
    )
    .unwrap();
    assert_eq!(desktop.version.to_string(), "1.1.1");
    assert_eq!(desktop.assets.len(), 2);

    let mut noisy = manifest.clone();
    noisy["platforms"]["windows"]["notes"] = json!("  第一行\x07\n第二行  ");
    let cleaned = parse_manifest(
        &noisy,
        Target::Desktop {
            os: "windows",
            arch: "x86_64",
            current: "1.0.0",
        },
    )
    .unwrap();
    assert_eq!(cleaned.notes, "第一行\n第二行");

    let mut long = manifest;
    long["platforms"]["windows"]["notes"] = json!("啊".repeat(MAX_NOTES_CHARS + 20));
    let truncated = parse_manifest(
        &long,
        Target::Desktop {
            os: "windows",
            arch: "x86_64",
            current: "1.0.0",
        },
    )
    .unwrap();
    assert_eq!(truncated.notes.chars().count(), MAX_NOTES_CHARS + 1);
    assert!(truncated.notes.ends_with('…'));
}

#[test]
fn rejects_unsupported_schema_bad_tags_and_tampered_assets() {
    let base = sample_manifest();
    let target = Target::Desktop {
        os: "windows",
        arch: "x86_64",
        current: "1.0.0",
    };

    let mut bad_schema = base.clone();
    bad_schema["schema"] = json!(2);
    assert!(parse_manifest(&bad_schema, target).is_none());

    for tag in [
        "1.1.2",
        "v01.1.1",
        "1.1.1-beta.1",
        "1.1.1/../../x",
        "1.1.1 ",
    ] {
        let mut bad_tag = base.clone();
        bad_tag["platforms"]["windows"]["tag"] = json!(tag);
        assert!(parse_manifest(&bad_tag, target).is_none(), "{tag}");
    }

    for assets in [
        json!([]),
        json!(["simple_live_desktop-1.1.1-windows-x64.zip.sha256"]),
        json!(["simple_live_desktop-1.1.2-windows-x64.zip"]),
        json!(["simple_live-1.1.1-android-universal.apk"]),
    ] {
        let mut bad_assets = base.clone();
        bad_assets["platforms"]["windows"]["assets"]["x64"] = assets;
        assert!(parse_manifest(&bad_assets, target).is_none());
    }

    let mut missing_code = base;
    missing_code["platforms"]["android"]
        .as_object_mut()
        .unwrap()
        .remove("versionCode");
    assert!(
        parse_manifest(
            &missing_code,
            Target::Android {
                tv: false,
                version_code: 10000,
                abis: &["arm64-v8a"],
            },
        )
        .is_none()
    );
}

#[tokio::test]
async fn partial_releases_isolate_each_desktop_platform_without_hitting_tag_api() {
    let manifest = sample_manifest().to_string();
    let raw_path = format!("raw/{RENAMED}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    let api_path = format!("api/{RENAMED}");
    let tag_path = format!("api/{RENAMED}/releases/tags/1.1.1");

    // Windows 1.1.0 -> 1.1.1
    let found = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, manifest.clone()),
            (
                &tag_path,
                200,
                release_json(
                    "1.1.1",
                    &[
                        "simple_live_desktop-1.1.1-windows-x64-setup.exe",
                        "simple_live_desktop-1.1.1-windows-x64.zip",
                    ],
                ),
            ),
        ],
        Target::Desktop {
            os: "windows",
            arch: "x86_64",
            current: "1.1.0",
        },
    )
    .await;
    let Some(UpdateCheck::Available(info)) = found else {
        panic!("expected Available, got {found:?}");
    };
    assert_eq!(info.version.to_string(), "1.1.1");
    assert_eq!(info.notes, "修复部分设备硬解异常");
    assert_eq!(
        info.page,
        format!("https://github.com/{RENAMED}/releases/tag/1.1.1")
    );

    // 桌面各端已是最新版本时，无需再查询 Release 附件。
    for (os, arch, current) in [
        ("windows", "x86_64", "1.1.1"),
        ("windows", "x86_64", "1.2.0"),
        ("macos", "aarch64", "1.1.4"),
        ("linux", "x86_64", "1.1.0"),
    ] {
        let result = simulate(
            RENAMED,
            vec![
                (&api_path, 200, identity(RENAMED)),
                (&raw_path, 200, manifest.clone()),
            ],
            Target::Desktop { os, arch, current },
        )
        .await;
        assert_eq!(result, Some(UpdateCheck::UpToDate), "{os} {current}");
    }
}

#[tokio::test]
async fn android_uses_version_code_prefers_abi_and_falls_back_to_universal() {
    let manifest = sample_manifest().to_string();
    let api_path = format!("api/{RENAMED}");
    let raw_path = format!("raw/{RENAMED}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    let cdn_path = format!("cdn/{RENAMED}@{MANIFEST_BRANCH}/{MANIFEST_FILE}");

    // Mobile ABI match via jsDelivr backup when Raw fails
    let mobile = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 503, "{}".into()),
            (&cdn_path, 200, manifest.clone()),
            (
                &format!("api/{RENAMED}/releases/tags/1.1.3"),
                200,
                release_json("1.1.3", &["simple_live-1.1.3-android-arm64-v8a.apk"]),
            ),
        ],
        Target::Android {
            tv: false,
            version_code: 10001,
            abis: &["arm64-v8a", "x86_64"],
        },
    )
    .await;
    assert!(matches!(
        mobile,
        Some(UpdateCheck::Available(ref info)) if info.version_code == Some(10103)
    ));

    // TV falls back to universal and compares against its own versionCode (10102)
    let tv_same = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, manifest.clone()),
        ],
        Target::Android {
            tv: true,
            version_code: 10102,
            abis: &["armeabi-v7a"],
        },
    )
    .await;
    assert_eq!(tv_same, Some(UpdateCheck::UpToDate));

    let tv_update = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, manifest),
            (
                &format!("api/{RENAMED}/releases/tags/1.1.2"),
                200,
                release_json("1.1.2", &["simple_live-1.1.2-android-tv-universal.apk"]),
            ),
        ],
        Target::Android {
            tv: true,
            version_code: 10001,
            abis: &["armeabi-v7a"],
        },
    )
    .await;
    let Some(UpdateCheck::Available(info)) = tv_update else {
        panic!("expected TV update");
    };
    assert_eq!(info.version_code, Some(10102));
    assert_eq!(
        info.assets,
        vec![ReleaseAsset {
            url: format!(
                "https://github.com/{RENAMED}/releases/download/1.1.2/simple_live-1.1.2-android-tv-universal.apk"
            ),
            size: 1024,
            digest: None,
        }]
    );
}

#[test]
fn tv_download_uses_only_the_verified_tag_and_matching_abi() {
    let mut manifest = sample_manifest();
    let tv = &mut manifest["platforms"]["android-tv"];
    tv["tag"] = json!("v1.1.2");
    let apk = "simple_live-1.1.2-android-tv-arm64-v8a.apk";
    tv["assets"]["arm64-v8a"] = json!([apk]);
    let target = Target::Android {
        tv: true,
        version_code: 1,
        abis: &["arm64-v8a", "armeabi-v7a"],
    };
    let candidate = parse_manifest(&manifest, target).unwrap();
    let digest = format!("sha256:{}", "ab".repeat(32));
    let mut release = json!({
        "tag_name": "v1.1.2", "draft": false, "prerelease": false,
        "assets": [
            {"name": "simple_live-1.1.2-android-universal.apk", "state": "uploaded", "size": 12},
            {"name": apk, "state": "uploaded", "size": 345, "digest": digest,
             "browser_download_url": "https://example.invalid/other.apk"}
        ]
    });
    let info = verify_release(&release, &candidate, RENAMED).unwrap();
    assert_eq!(
        info.assets,
        vec![ReleaseAsset {
            url: format!("https://github.com/{RENAMED}/releases/download/v1.1.2/{apk}"),
            size: 345,
            digest: Some(digest),
        }]
    );
    release["assets"][1]["state"] = json!("new");
    assert!(verify_release(&release, &candidate, RENAMED).is_none());
    manifest["platforms"]["android-tv"]["assets"]["arm64-v8a"] =
        json!(["simple_live-1.1.2-android-arm64-v8a.apk"]);
    assert!(parse_manifest(&manifest, target).is_none());
}

#[tokio::test]
async fn mirror_corruption_or_unverified_release_only_returns_manual() {
    let manifest = sample_manifest().to_string();
    let api_path = format!("api/{RENAMED}");
    let raw_path = format!("raw/{RENAMED}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    let cdn_path = format!("cdn/{RENAMED}@{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    let tag_path = format!("api/{RENAMED}/releases/tags/1.1.1");
    let page = format!("https://github.com/{RENAMED}/releases");
    let target = Target::Desktop {
        os: "windows",
        arch: "x86_64",
        current: "1.0.0",
    };

    for bad_manifest in [
        "bad json".into(),
        " ".repeat(MAX_BYTES + 1),
        json!({"schema": 2, "platforms": {}}).to_string(),
        json!({"schema": 1, "platforms": {}}).to_string(),
    ] {
        let result = simulate(
            RENAMED,
            vec![
                (&api_path, 200, identity(RENAMED)),
                (&raw_path, 200, bad_manifest),
            ],
            target,
        )
        .await;
        assert_eq!(result, Some(UpdateCheck::Manual { page: page.clone() }));
    }

    // Both Raw and jsDelivr fail -> Manual
    let both_fail = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 404, "{}".into()),
            (&cdn_path, 500, "{}".into()),
        ],
        target,
    )
    .await;
    assert_eq!(both_fail, Some(UpdateCheck::Manual { page: page.clone() }));

    // Release missing one expected asset, prerelease, draft, or zero size -> Manual
    let bad_releases = [
        release_json("1.1.1", &["simple_live_desktop-1.1.1-windows-x64.zip"]),
        json!({
            "tag_name": "1.1.1",
            "draft": true,
            "prerelease": false,
            "assets": [
                {"name": "simple_live_desktop-1.1.1-windows-x64-setup.exe", "state": "uploaded", "size": 10},
                {"name": "simple_live_desktop-1.1.1-windows-x64.zip", "state": "uploaded", "size": 10}
            ]
        })
        .to_string(),
        json!({
            "tag_name": "1.1.1",
            "draft": false,
            "prerelease": true,
            "assets": [
                {"name": "simple_live_desktop-1.1.1-windows-x64-setup.exe", "state": "uploaded", "size": 10},
                {"name": "simple_live_desktop-1.1.1-windows-x64.zip", "state": "uploaded", "size": 10}
            ]
        })
        .to_string(),
        json!({
            "tag_name": "1.1.1",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "simple_live_desktop-1.1.1-windows-x64-setup.exe", "state": "uploaded", "size": 0},
                {"name": "simple_live_desktop-1.1.1-windows-x64.zip", "state": "uploaded", "size": 10}
            ]
        })
        .to_string(),
    ];
    for body in bad_releases {
        let result = simulate(
            RENAMED,
            vec![
                (&api_path, 200, identity(RENAMED)),
                (&raw_path, 200, manifest.clone()),
                (&tag_path, 200, body),
            ],
            target,
        )
        .await;
        assert_eq!(result, Some(UpdateCheck::Manual { page: page.clone() }));
    }
}

#[tokio::test]
async fn current_and_legacy_urls_only_contact_the_pinned_current_repository() {
    assert_eq!(
        env!("CARGO_PKG_REPOSITORY"),
        format!("https://github.com/{RENAMED}")
    );
    let manifest = sample_manifest().to_string();
    let api_path = format!("api/{RENAMED}");
    let raw_path = format!("raw/{RENAMED}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    let target = Target::Desktop {
        os: "linux",
        arch: "x86_64",
        current: "1.1.0",
    };

    for repo in [RENAMED, ORIGINAL] {
        let result = simulate(
            repo,
            vec![
                (&api_path, 200, identity(RENAMED)),
                (&raw_path, 200, manifest.clone()),
            ],
            target,
        )
        .await;
        assert_eq!(result, Some(UpdateCheck::UpToDate));
    }

    for wrong in [
        json!({"id": 1, "full_name": RENAMED, "owner": {"id": OWNER_ID}}),
        json!({"id": REPOSITORY_ID, "full_name": RENAMED, "owner": {"id": 1}}),
        json!({"id": REPOSITORY_ID, "full_name": ORIGINAL, "owner": {"id": OWNER_ID}}),
        json!({"id": REPOSITORY_ID, "full_name": "other/repo", "owner": {"id": OWNER_ID}}),
    ] {
        let result = simulate(RENAMED, vec![(&api_path, 200, wrong.to_string())], target).await;
        assert!(result.is_none());
    }

    for code in [301, 302, 308, 403, 404, 429, 503] {
        let result = simulate(RENAMED, vec![(&api_path, code, "{}".into())], target).await;
        assert!(result.is_none());
    }

    assert!(simulate("other/unknown", vec![], target).await.is_none());
}

#[tokio::test]
async fn ios_uses_version_code_and_validates_ipa_asset() {
    let mut manifest = sample_manifest();
    assert!(parse_manifest(&manifest, Target::Ios { version_code: 1 }).is_some());

    manifest["platforms"]["ios"]["assets"]["arm64"] = json!(["simple_live-1.1.5-ios-nosign.ipa"]);
    let nosign = parse_manifest(&manifest, Target::Ios { version_code: 1 }).unwrap();
    assert_eq!(nosign.assets, vec!["simple_live-1.1.5-ios-nosign.ipa"]);

    manifest["platforms"]["ios"]["assets"]["arm64"] =
        json!(["simple_live-1.1.5-android-universal.apk"]);
    assert!(parse_manifest(&manifest, Target::Ios { version_code: 1 }).is_none());

    let mut missing_code = sample_manifest();
    missing_code["platforms"]["ios"]
        .as_object_mut()
        .unwrap()
        .remove("versionCode");
    assert!(parse_manifest(&missing_code, Target::Ios { version_code: 1 }).is_none());

    let mut nosign_manifest = sample_manifest();
    nosign_manifest["platforms"]["ios"]["assets"]["arm64"] =
        json!(["simple_live-1.1.5-ios-nosign.ipa"]);
    let valid = nosign_manifest.to_string();
    let api_path = format!("api/{RENAMED}");
    let raw_path = format!("raw/{RENAMED}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");

    let up_to_date = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, valid.clone()),
        ],
        Target::Ios { version_code: 5 },
    )
    .await;
    assert_eq!(up_to_date, Some(UpdateCheck::UpToDate));

    let available = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, valid),
            (
                &format!("api/{RENAMED}/releases/tags/1.1.5"),
                200,
                release_json("1.1.5", &["simple_live-1.1.5-ios-nosign.ipa"]),
            ),
        ],
        Target::Ios { version_code: 4 },
    )
    .await;
    assert!(matches!(
        available,
        Some(UpdateCheck::Available(ref info))
            if info.version.to_string() == "1.1.5" && info.version_code == Some(5)
    ));
}

#[tokio::test]
async fn harmonyos_uses_version_code_and_validates_hap_or_app_assets() {
    let mut manifest = sample_manifest();
    manifest["platforms"]["harmonyos"] = json!({
        "version": "1.1.6",
        "versionCode": 10106,
        "tag": "1.1.6",
        "notes": "鸿蒙全形态适配",
        "assets": {
            "arm64-v8a": ["simple_live-1.1.6-harmonyos-arm64-v8a.hap"],
            "universal": ["simple_live-1.1.6-harmonyos-universal.hap"]
        }
    });
    let arm64 = parse_manifest(
        &manifest,
        Target::HarmonyOs {
            version_code: 10100,
            abis: &["arm64-v8a", "x86_64"],
        },
    )
    .unwrap();
    assert_eq!(
        arm64.assets,
        vec!["simple_live-1.1.6-harmonyos-arm64-v8a.hap"]
    );

    let universal = parse_manifest(
        &manifest,
        Target::HarmonyOs {
            version_code: 10100,
            abis: &["x86_64"],
        },
    )
    .unwrap();
    assert_eq!(
        universal.assets,
        vec!["simple_live-1.1.6-harmonyos-universal.hap"]
    );

    manifest["platforms"]["harmonyos"]["assets"]["arm64-v8a"] =
        json!(["simple_live-1.1.6-harmonyos-nosign.hap"]);
    assert!(
        parse_manifest(
            &manifest,
            Target::HarmonyOs {
                version_code: 10100,
                abis: &["arm64-v8a"],
            },
        )
        .is_some()
    );

    manifest["platforms"]["harmonyos"]["assets"]["arm64-v8a"] =
        json!(["simple_live-1.1.6-android-universal.apk"]);
    assert!(
        parse_manifest(
            &manifest,
            Target::HarmonyOs {
                version_code: 10100,
                abis: &["arm64-v8a"],
            },
        )
        .is_none()
    );

    let mut clean = sample_manifest();
    clean["platforms"]["harmonyos"] = json!({
        "version": "1.1.6",
        "versionCode": 10106,
        "tag": "1.1.6",
        "notes": "鸿蒙全形态适配",
        "assets": {
            "universal": ["simple_live-1.1.6-harmonyos-universal.hap"]
        }
    });
    let api_path = format!("api/{RENAMED}");
    let raw_path = format!("raw/{RENAMED}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    let up_to_date = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, clean.to_string()),
        ],
        Target::HarmonyOs {
            version_code: 10106,
            abis: &["arm64-v8a"],
        },
    )
    .await;
    assert_eq!(up_to_date, Some(UpdateCheck::UpToDate));

    let available = simulate(
        RENAMED,
        vec![
            (&api_path, 200, identity(RENAMED)),
            (&raw_path, 200, clean.to_string()),
            (
                &format!("api/{RENAMED}/releases/tags/1.1.6"),
                200,
                release_json("1.1.6", &["simple_live-1.1.6-harmonyos-universal.hap"]),
            ),
        ],
        Target::HarmonyOs {
            version_code: 10100,
            abis: &["arm64-v8a", "x86_64"],
        },
    )
    .await;
    assert!(matches!(
        available,
        Some(UpdateCheck::Available(ref info))
            if info.version.to_string() == "1.1.6" && info.version_code == Some(10106)
    ));
}
