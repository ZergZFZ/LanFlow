use super::{DOWNLOAD_BUDGET, MAX_ASSET, RELEASES_URL, Release, Verified, download_with,
    feed::{self, MAX_PAGE_BYTES, MAX_PAGES, PAGE_SIZE, Version}, http::{self, Reply, Target, Transport}};
use serde_json::{Value, json};
use std::{collections::VecDeque, time::{Duration, Instant}};

struct Fake {
    replies: VecDeque<Result<Reply, String>>,
    calls: Vec<(String, String, usize, Instant)>,
}

impl Fake {
    fn new(replies: impl IntoIterator<Item = Result<Reply, String>>) -> Self {
        Self { replies: replies.into_iter().collect(), calls: Vec::new() }
    }
}

impl Transport for Fake {
    fn get(&mut self, target: &Target, limit: usize, deadline: Instant) -> Result<Reply, String> {
        self.calls.push((target.host.to_owned(), target.path.clone(), limit, deadline));
        self.replies.pop_front().expect("unexpected request")
    }
}

fn page(entries: Vec<Value>) -> Result<Reply, String> {
    Ok(Reply::Body(serde_json::to_vec(&entries).unwrap()))
}

fn release(tag: &str, assets: Vec<Value>) -> Value {
    json!({ "tag_name": tag, "draft": false, "prerelease": false, "assets": assets })
}

fn asset(version: &str) -> Value {
    let name = format!("FlickD-Rust-{version}-win-x64.exe");
    json!({ "name": name, "state": "uploaded", "size": 3,
        "digest": "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "browser_download_url": format!("{RELEASES_URL}/download/rust-v{version}/{name}") })
}

fn entry(version: &str) -> Value {
    release(&format!("rust-v{version}"), vec![asset(version)])
}

fn check(transport: &mut Fake, current: &str) -> Result<Option<Release>, String> {
    feed::check(transport, current, Instant::now() + Duration::from_secs(30))
}

fn download(transport: &mut Fake, release: &Release) -> Result<Verified, String> {
    download_with(transport, release, Instant::now() + DOWNLOAD_BUDGET)
}

#[test]
fn stable_versions_are_canonical_and_compared_numerically() {
    assert!(Version::parse("3.10.0").unwrap() > Version::parse("3.9.99").unwrap());
    for invalid in ["", " 3.0.1", "3.0.1 ", "3.0", "3.0.1.0", "3.0.01", "3.0.+1", "3.0.1-rc.1",
        "3.0.1+build", "4294967296.0.1", "３.0.1", "v3.0.1"] {
        assert_eq!(Version::parse(invalid), None, "{invalid}");
    }
    let mut transport = Fake::new([]);
    assert!(check(&mut transport, "3.0.1-dev").is_err());
    assert!(transport.calls.is_empty());
}

#[test]
fn check_scans_fixed_pages_and_selects_the_highest_rust_stable_tag() {
    let mut draft = entry("9.0.0");
    draft["draft"] = json!(true);
    let mut prerelease = entry("10.0.0");
    prerelease["prerelease"] = json!(true);
    let mut first = vec![entry("3.0.1"), entry("3.9.99"), draft, prerelease, entry("22.0.0-rc.1"), entry("23.0.01")];
    while first.len() < PAGE_SIZE { first.push(release("v99.0.0", Vec::new())); }
    let mut transport = Fake::new([page(first), page(vec![entry("3.10.0"), entry("3.8.1"), entry("2.99.9")])]);
    let update = check(&mut transport, "3.0.0").unwrap().unwrap();
    assert_eq!(update.version(), "3.10.0");
    assert_eq!(update.tag(), "rust-v3.10.0");
    assert_eq!(update.release_url(), format!("{RELEASES_URL}/tag/rust-v3.10.0"));
    assert_eq!(update.download_url(), format!("{RELEASES_URL}/download/rust-v3.10.0/FlickD-Rust-3.10.0-win-x64.exe"));
    assert_eq!(update.size(), 3);
    assert_eq!(transport.calls.len(), 2);
    for (i, (host, path, limit, deadline)) in transport.calls.iter().enumerate() {
        assert_eq!(host, "api.github.com");
        assert_eq!(path, &format!("/repos/ZergZFZ/LanFlow/releases?per_page={PAGE_SIZE}&page={}", i + 1));
        assert_eq!(*limit, MAX_PAGE_BYTES);
        assert_eq!(*deadline, transport.calls[0].3);
    }

    let mut current = Fake::new([page(vec![entry("3.0.0"), entry("3.0.1"), release("v10.0.0", vec![])])]);
    assert_eq!(check(&mut current, "3.0.1").unwrap(), None);
}

#[test]
fn missing_or_wrong_assets_do_not_fall_back_to_an_older_release() {
    let baseline = asset("3.0.2");
    let mut rejected = vec![vec![], vec![baseline.clone(), baseline.clone()]];
    for (key, value) in [
        ("digest", Value::Null), ("digest", json!("sha256:bad")), ("digest", json!("SHA256:bad")),
        ("size", json!(0)), ("size", json!(MAX_ASSET + 1)), ("size", Value::Null),
        ("browser_download_url", json!("https://example.test/file.exe")), ("state", json!("new")),
        ("name", json!("FlickD-Rust-3.0.2-win-x64.zip")), ("name", json!("FlickD-Rust-3.0.2-win-arm64.exe")),
        ("name", json!("FlickD-Rust-3.0.1-win-x64.exe")),
    ] {
        let mut wrong = baseline.clone();
        wrong[key] = value;
        rejected.push(vec![wrong]);
    }
    for assets in rejected {
        let mut transport = Fake::new([page(vec![entry("3.0.1"), release("rust-v3.0.2", assets)])]);
        let error = check(&mut transport, "3.0.0").unwrap_err();
        assert!(error.contains("3.0.2") && error.contains("手动"), "{error}");
    }
    for entries in [vec![entry("3.0.0")], vec![release("rust-v3.0.0", vec![])]] {
        let mut transport = Fake::new([page(entries)]);
        assert!(check(&mut transport, "2.0.0").unwrap_err().contains("手动"));
    }
    let mut duplicate = Fake::new([page(vec![entry("3.0.1"), entry("3.0.1")])]);
    assert!(check(&mut duplicate, "3.0.0").is_err());
}

#[test]
fn partial_or_malformed_feed_is_not_reported_as_current() {
    let mut full = Fake::new((0..MAX_PAGES).map(|_| page(vec![release("v99.0.0", vec![]); PAGE_SIZE])));
    assert!(check(&mut full, "3.0.0").unwrap_err().contains("超出检查范围"));
    assert_eq!(full.calls.len(), MAX_PAGES);

    for reply in [Ok(Reply::Body(vec![b' '; MAX_PAGE_BYTES + 1])), Ok(Reply::Body(b"{}".to_vec())),
        page(vec![release("v99.0.0", vec![]); PAGE_SIZE + 1]), Err("network failed".into()),
        Ok(Reply::Redirect("https://release-assets.githubusercontent.com/path".into()))]
    {
        let mut transport = Fake::new([reply]);
        assert!(check(&mut transport, "3.0.0").is_err());
        assert_eq!(transport.calls.len(), 1);
    }
    let mut no_calls = Fake::new([]);
    assert!(http::fetch(&mut no_calls, Target::new("api.github.com", String::new()), 1, false,
        Instant::now() - Duration::from_secs(1)).is_err());
    assert!(no_calls.calls.is_empty());
}

#[test]
fn download_enforces_exact_size_and_sha256() {
    let mut feed = Fake::new([page(vec![entry("3.0.1")])]);
    let release = check(&mut feed, "3.0.0").unwrap().unwrap();
    for (bytes, problem) in [(&b"abd"[..], "SHA-256"), (&b"ab"[..], "大小"), (&b"abcd"[..], "大小")] {
        let mut transport = Fake::new([Ok(Reply::Body(bytes.to_vec()))]);
        assert!(matches!(download(&mut transport, &release), Err(error) if error.contains(problem)));
    }
    let mut transport = Fake::new([
        Ok(Reply::Redirect("https://release-assets.githubusercontent.com/object?sig=a%2Fb".into())),
        Ok(Reply::Body(b"abc".to_vec())),
    ]);
    let verified = download(&mut transport, &release).unwrap();
    assert_eq!(verified.release(), &release);
    assert_eq!(verified.bytes(), b"abc");
    assert_eq!(verified.into_bytes().as_slice(), b"abc");
    assert_eq!(transport.calls[0].0, "github.com");
    assert_eq!(transport.calls[0].1, "/ZergZFZ/LanFlow/releases/download/rust-v3.0.1/FlickD-Rust-3.0.1-win-x64.exe");
    assert_eq!(transport.calls[1].0, "release-assets.githubusercontent.com");
    assert_eq!(transport.calls[1].1, "/object?sig=a%2Fb");
    assert_eq!((transport.calls[0].2, transport.calls[1].2), (3, 3));
    assert_eq!(transport.calls[0].3, transport.calls[1].3);
}

#[test]
fn hard_caller_deadline_does_not_wait_for_a_late_result() {
    use std::sync::mpsc::sync_channel;
    let (release, wait) = sync_channel::<()>(0);
    let error = super::bounded(Duration::from_millis(25), move |_| {
        let _ = wait.recv();
        Ok(())
    }).unwrap_err();
    assert_eq!(error, http::TIMEOUT);
    // Allow a scheduled worker to finish; the caller never sees its result.
    drop(release);
}

#[test]
fn redirect_allowlist_is_exact_https_and_bounded() {
    for location in ["http://release-assets.githubusercontent.com/p", "https://release-assets.githubusercontent.com.evil.test/p",
        "https://release-assets.githubusercontent.com@evil.test/p", "https://evil.test@release-assets.githubusercontent.com/p",
        "https://release-assets.githubusercontent.com:443/p", "https://release-assets.githubusercontent.com./p",
        "https://raw.githubusercontent.com/p", "https://github.com/ZergZFZ/LanFlow/p", "/relative", "//objects.githubusercontent.com/p",
        "https://objects.githubusercontent.com//evil.test/p", "https://objects.githubusercontent.com/p#fragment",
        "https://objects.githubusercontent.com/p?x=\r\nCookie:", "https://objects.githubusercontent.com\\evil/p"]
    {
        let mut fake = Fake::new([Ok(Reply::Redirect(location.into()))]);
        assert!(http::fetch(&mut fake, Target::new("github.com", "/start".into()), 3, true,
            Instant::now() + Duration::from_secs(1)).is_err(), "{location}");
        assert_eq!(fake.calls.len(), 1);
    }
    let mut looped = Fake::new((0..4).map(|_| Ok(Reply::Redirect("https://objects.githubusercontent.com/loop".into()))));
    assert!(http::fetch(&mut looped, Target::new("github.com", "/start".into()), 3, true,
        Instant::now() + Duration::from_secs(1)).is_err());
    assert_eq!(looped.calls.len(), 4);
}

#[test]
#[ignore = "opt-in public GitHub metadata, no downloads"]
fn public_github_metadata_only_from_3_0_1() {
    match crate::update::check("3.0.1") {
        Ok(None) => (),
        Ok(Some(release)) => panic!("公开发行状态已变化（{}）；请记录并复核本用例预期。", release.tag()),
        Err(error) => panic!("{error}"),
    }
}
