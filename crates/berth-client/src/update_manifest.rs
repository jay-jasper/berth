//! 自动更新的清单（C1）：`latest.json` 与它的 Ed25519 签名 `latest.json.sig`（十六进制）。
//! 应用里内置公钥（`release/update-key.pub`）；没有公钥、签名不对，都当没有更新。

use ed25519_dalek::{Signature, VerifyingKey};

/// 清单最多多大（字节）：再大就不是我们的清单。
pub const MAX_MANIFEST: usize = 256 * 1024;

/// 一个平台 / 架构的安装包。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    /// `macos`、`windows`、`linux`。
    pub platform: String,
    /// `aarch64`、`x86_64`。
    pub arch: String,
    /// `app-tar`（macOS 的 .app 打包）、`msi`、`appimage`、`deb`、`rpm`。
    pub kind: String,
    /// 下载地址，按顺序试（只认 https）。
    pub urls: Vec<String>,
    /// SHA-256（十六进制小写）。
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    /// 签发时间（Unix 秒，在签名里）；旧清单没有这一项，是 0。
    pub issued: u64,
    pub notes: String,
    pub assets: Vec<Asset>,
}

impl Manifest {
    pub fn asset_for(&self, platform: &str, arch: &str) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.platform == platform && a.arch == arch)
    }

    /// 这台机器用的那个包。
    pub fn asset_here(&self) -> Option<&Asset> {
        let platform = match std::env::consts::OS {
            "macos" => "macos",
            "windows" => "windows",
            _ => "linux",
        };
        self.asset_for(platform, std::env::consts::ARCH)
    }
}

/// 内置的公钥；没配（文件里只有说明）时 None：不提供自动更新。
pub fn public_key() -> Option<[u8; 32]> {
    parse_key(include_str!("../../../release/update-key.pub"))
}

/// 公钥文件：`#` 开头的行是说明，第一行别的是 64 位十六进制。
pub fn parse_key(text: &str) -> Option<[u8; 32]> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    unhex(line)?.try_into().ok()
}

/// 用公钥验清单的签名（十六进制），对了再解析。签名不对、清单坏了：Err（文字只给日志看）。
pub fn verify(json: &[u8], sig_hex: &str, key: &[u8; 32]) -> Result<Manifest, String> {
    if json.len() > MAX_MANIFEST {
        return Err("manifest too large".into());
    }
    let key = VerifyingKey::from_bytes(key).map_err(|e| e.to_string())?;
    let sig: [u8; 64] = unhex(sig_hex.trim())
        .and_then(|b| b.try_into().ok())
        .ok_or("bad signature encoding")?;
    key.verify_strict(json, &Signature::from_bytes(&sig))
        .map_err(|_| "bad signature".to_string())?;
    parse(json)
}

/// 记着见过的最新清单（`data_dir/update-seen`：版本与签发时间）；比它旧的不认：
/// 拦住有人拿以前签过的清单重放、把用户留在旧版本上。见过的更新就记下来。
pub fn remember(data_dir: &std::path::Path, m: &Manifest) -> Result<(), String> {
    let file = data_dir.join("update-seen");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let (v, at) = text.trim().split_once(' ').unwrap_or(("", ""));
    let seen = crate::update::numbers(v).map(|n| (n, at.parse().unwrap_or(0u64)));
    let got = (
        crate::update::numbers(&m.version).ok_or("bad version")?,
        m.issued,
    );
    match seen {
        Some(seen) if got < seen => Err(format!(
            "manifest {} (issued {}) is older than one seen before ({v}, issued {at})",
            m.version, m.issued
        )),
        Some(seen) if got == seen => Ok(()),
        // 记不下不挡更新：只是这次少了一层防重放。
        _ => {
            let _ = std::fs::write(&file, format!("{} {}", m.version, m.issued));
            Ok(())
        }
    }
}

/// 不验签地读清单（只给签名工具在签之前列内容用）。
pub fn parse_unsigned(json: &[u8]) -> Result<Manifest, String> {
    parse(json)
}

fn parse(json: &[u8]) -> Result<Manifest, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let text = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let version = text(&v, "version");
    if crate::update::numbers(&version).is_none() {
        return Err(format!("bad version {version:?}"));
    }
    let assets = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let sha256 = text(a, "sha256").to_ascii_lowercase();
            let urls: Vec<String> = a["urls"]
                .as_array()?
                .iter()
                .filter_map(|u| u.as_str())
                .filter(|u| u.starts_with("https://"))
                .map(str::to_string)
                .collect();
            (!urls.is_empty() && unhex(&sha256).is_some_and(|h| h.len() == 32)).then(|| Asset {
                platform: text(a, "platform"),
                arch: text(a, "arch"),
                kind: text(a, "kind"),
                urls,
                sha256,
                size: a["size"].as_u64().unwrap_or(0),
            })
        })
        .collect();
    Ok(Manifest {
        version,
        issued: v["issued"].as_u64().unwrap_or(0),
        notes: text(&v, "notes").chars().take(4000).collect(),
        assets,
    })
}

/// `a` 比 `b` 新（都按 主.次.补 的数比；认不出的不算新）。
pub fn newer(a: &str, b: &str) -> bool {
    match (crate::update::numbers(a), crate::update::numbers(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// 清单所在：GitHub Releases 最新一版的附件（以后加镜像时改成列表）。
pub const MANIFEST_URL: &str =
    "https://github.com/jay-jasper/berth/releases/latest/download/latest.json";

/// 跑一次 `curl`（只走 https，跳转也只跟 https）。Windows 上不闪控制台窗口。
fn curl(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = std::process::Command::new("curl");
    cmd.args(["-fsSL", "--proto", "=https", "--proto-redir", "=https"])
        .args(args)
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output()
}

/// 取清单与签名、验签。没配公钥：Ok(None)（不提供自动更新）；不比现在的新：Ok(None)。
pub fn fetch_signed() -> Result<Option<Manifest>, String> {
    let Some(key) = public_key() else {
        return Ok(None);
    };
    let get = |url: &str| -> Result<Vec<u8>, String> {
        let max = MAX_MANIFEST.to_string();
        let out =
            curl(&["--max-time", "20", "--max-filesize", &max, url]).map_err(|e| e.to_string())?;
        match out.status.success() {
            true => Ok(out.stdout),
            false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        }
    };
    let json = get(MANIFEST_URL)?;
    let sig = get(&format!("{MANIFEST_URL}.sig"))?;
    let m = verify(&json, &String::from_utf8_lossy(&sig), &key)?;
    // 比见过的旧（被重放的旧清单，或者发版撤回到了更低的版本）：当没有更新，不报错——
    // 不让用户一直看到「检查更新失败」。撤回坏版本的办法是发一个更高的版本。
    if let Err(why) = remember(&crate::paths::Paths::from_env().data_dir, &m) {
        log::warn!("update manifest ignored: {why}");
        return Ok(None);
    }
    Ok(newer(&m.version, crate::update::CURRENT).then_some(m))
}

/// 地址最后一段（去掉 `?…`、`#…`）当文件名；只收字母、数字、`.`、`-`、`_`，不收 `.`、`..`。
pub fn file_name(url: &str) -> Option<String> {
    let last = url.split(['?', '#']).next()?.rsplit('/').next()?;
    let ok = !last.is_empty()
        && last != "."
        && last != ".."
        && last
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    ok.then(|| last.to_string())
}

/// 文件的大小与 SHA-256 对得上。
pub fn check_file(path: &std::path::Path, size: u64, sha256: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    if len != size {
        return Err(format!("size {len}, expected {size}"));
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    match hex(&h.finalize()) == sha256 {
        true => Ok(()),
        false => Err("SHA-256 does not match".into()),
    }
}

/// 下到 `dir` 里（断了下次接着下）：按顺序试每个地址，大小与 SHA-256 对得上才改成正式的名字。
/// 对不上的删掉（下次从头下）。返回下好的文件。
pub fn download(asset: &Asset, dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut last = String::from("no usable url");
    for url in &asset.urls {
        let Some(name) = file_name(url) else { continue };
        let done = dir.join(&name);
        if check_file(&done, asset.size, &asset.sha256).is_ok() {
            return Ok(done);
        }
        let part = dir.join(format!("{name}.part"));
        let part_s = part.to_string_lossy().into_owned();
        let size = asset.size.to_string();
        match curl(&[
            "-C",
            "-",
            "--max-time",
            "3600",
            "--max-filesize",
            &size,
            "-o",
            &part_s,
            url,
        ]) {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                last = String::from_utf8_lossy(&o.stderr).trim().to_string();
                continue;
            }
            Err(e) => {
                last = e.to_string();
                continue;
            }
        }
        if let Err(e) = check_file(&part, asset.size, &asset.sha256) {
            // 这个地址给的不对：删掉，试下一个。
            let _ = std::fs::remove_file(&part);
            last = e;
            continue;
        }
        std::fs::rename(&part, &done).map_err(|e| e.to_string())?;
        return Ok(done);
    }
    Err(last)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const JSON: &str = r#"{"version":"9.9.9","notes":"n","assets":[
        {"platform":"macos","arch":"aarch64","kind":"app-tar","urls":["https://example.invalid/a.tar.gz"],"sha256":"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824","size":5},
        {"platform":"linux","arch":"x86_64","kind":"appimage","urls":["http://example.invalid/plain"],"sha256":"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824","size":5}]}"#;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn sig(k: &SigningKey, data: &[u8]) -> String {
        hex(&k.sign(data).to_bytes())
    }

    #[test]
    fn only_a_good_signature_from_our_key_counts() {
        let k = key(7);
        let public = k.verifying_key().to_bytes();
        let m = verify(JSON.as_bytes(), &sig(&k, JSON.as_bytes()), &public).unwrap();
        assert_eq!(m.version, "9.9.9");
        assert_eq!(
            m.asset_for("macos", "aarch64").unwrap().urls[0],
            "https://example.invalid/a.tar.gz"
        );
        // 只有 http 地址的包不要。
        assert!(m.asset_for("linux", "x86_64").is_none());
        // 别的钥匙签的、改过的清单、坏的签名：都不认。
        assert!(verify(JSON.as_bytes(), &sig(&key(8), JSON.as_bytes()), &public).is_err());
        let tampered = JSON.replace("9.9.9", "9.9.8");
        assert!(verify(tampered.as_bytes(), &sig(&k, JSON.as_bytes()), &public).is_err());
        assert!(verify(JSON.as_bytes(), "zz", &public).is_err());
    }

    #[test]
    fn the_public_key_file_may_be_empty() {
        assert_eq!(parse_key("# comment only\n"), None);
        let k = key(1).verifying_key().to_bytes();
        assert_eq!(parse_key(&format!("# c\n{}\n", hex(&k))), Some(k));
        assert_eq!(parse_key("not hex"), None);
    }

    #[test]
    fn a_download_must_match_its_size_and_hash() {
        let dir = std::env::temp_dir().join(format!("berth-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("pkg.part");
        std::fs::write(&f, b"hello").unwrap();
        let sha = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(check_file(&f, 5, sha).is_ok());
        assert!(check_file(&f, 6, sha).is_err());
        assert!(check_file(&f, 5, &"0".repeat(64)).is_err());
        // 地址最后一段才是文件名；怪字符不要。
        assert_eq!(
            file_name("https://h/x/berth-1-macos-aarch64.app.tar.gz?a=1").as_deref(),
            Some("berth-1-macos-aarch64.app.tar.gz")
        );
        assert_eq!(file_name("https://h/x/..").as_deref(), None);
        assert_eq!(file_name("https://h/x/a%2Fb").as_deref(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issued_is_optional_and_older_manifests_are_refused_after_a_newer_one() {
        let k = key(7);
        let public = k.verifying_key().to_bytes();
        // 没有 issued 的旧清单照样验得过。
        assert_eq!(
            verify(JSON.as_bytes(), &sig(&k, JSON.as_bytes()), &public)
                .unwrap()
                .issued,
            0
        );
        let at = |v: &str, issued: u64| {
            let json = JSON.replace("9.9.9", v).replacen(
                "\"notes\"",
                &format!("\"issued\":{issued},\"notes\""),
                1,
            );
            verify(json.as_bytes(), &sig(&k, json.as_bytes()), &public).unwrap()
        };
        assert_eq!(at("1.0.0", 5).issued, 5);
        let dir = std::env::temp_dir().join(format!("berth-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(remember(&dir, &at("1.2.0", 100)).is_ok());
        assert!(remember(&dir, &at("1.2.0", 100)).is_ok(), "same one again");
        assert!(remember(&dir, &at("1.1.9", 900)).is_err(), "older version");
        assert!(
            remember(&dir, &at("1.2.0", 99)).is_err(),
            "same version, older issue"
        );
        assert!(remember(&dir, &at("1.3.0", 1)).is_ok());
        assert!(
            remember(&dir, &at("1.2.0", 100)).is_err(),
            "highest seen is kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.9.9", "0.10.0"));
        assert!(!newer("1.0.0", "1.0.0"));
        assert!(!newer("garbage", "1.0.0"));
    }
}
