//! 发版时在负责人本机签自动更新的清单（C1）。私钥从不进仓库、不进 CI。
//!
//! berth-sign keygen <私钥文件>                 生成密钥（私钥写进文件，只给自己读写），打印公钥（写进 release/update-key.pub）
//! berth-sign manifest <版本> <地址前缀> <文件…>  按本机下载、核对过的发布文件生成 latest.json（打到标准输出）
//! berth-sign sign <私钥文件> <latest.json>      列出要签的内容、等你输入 yes，写 latest.json.sig；用仓库里的公钥验一遍
//!
//! 不要签 CI 生成的清单：清单里的哈希就是你担保的东西，要在本机对着自己核对过的文件生成（docs/12 第 5 节）。

use std::path::Path;
use std::process::ExitCode;

use berth_client::update_manifest::{hex, parse_key, unhex, verify};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", file] => keygen(Path::new(file)),
        ["sign", key, manifest] => sign(Path::new(key), Path::new(manifest)),
        ["manifest", version, base, files @ ..] if !files.is_empty() => {
            manifest(version, base, files).map(|json| println!("{json}"))
        }
        _ => Err("usage: berth-sign keygen <key> | manifest <version> <url-prefix> <files…> | sign <key> <latest.json>".into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("berth-sign: {e}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(file: &Path) -> Result<(), String> {
    if file.exists() {
        return Err(format!("{} already exists", file.display()));
    }
    let mut seed = [0u8; 32];
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .map_err(|e| format!("random: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    use std::io::Write;
    open.open(file)
        .and_then(|mut f| writeln!(f, "{}", hex(&seed)))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    println!("{}", hex(&key.verifying_key().to_bytes()));
    Ok(())
}

fn load_key(file: &Path) -> Result<SigningKey, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let seed: [u8; 32] = unhex(text.trim())
        .and_then(|b| b.try_into().ok())
        .ok_or("not a berth-sign key")?;
    Ok(SigningKey::from_bytes(&seed))
}

fn sign(key: &Path, manifest: &Path) -> Result<(), String> {
    let key = load_key(key)?;
    let json = std::fs::read(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    // 签之前把要担保的东西摆出来，等人确认。
    let m = berth_client::update_manifest::parse_unsigned(&json)?;
    eprintln!("version {} issued {}", m.version, m.issued);
    for a in &m.assets {
        eprintln!(
            "  {} {} {} {} bytes sha256 {}",
            a.platform, a.arch, a.kind, a.size, a.sha256
        );
        for u in &a.urls {
            eprintln!("    {u}");
        }
    }
    eprint!("sign this manifest? type yes: ");
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if answer.trim() != "yes" {
        return Err("not signed".into());
    }
    let sig = hex(&key.sign(&json).to_bytes());
    // 自己验一遍（清单写错了这里就会说）；仓库里的公钥对不上也说。
    verify(&json, &sig, &key.verifying_key().to_bytes())?;
    if let Some(public) = repo_key()
        && public != key.verifying_key().to_bytes()
    {
        return Err("this key is not the one in release/update-key.pub".into());
    }
    let out = format!("{}.sig", manifest.display());
    std::fs::write(&out, format!("{sig}\n")).map_err(|e| format!("{out}: {e}"))?;
    println!("{out}");
    Ok(())
}

fn repo_key() -> Option<[u8; 32]> {
    parse_key(&std::fs::read_to_string("release/update-key.pub").ok()?)
}

/// 文件名 `berth-<版本>-<平台>-<架构>.<扩展名>` → 平台、架构、种类。
fn classify(name: &str, version: &str) -> Option<(String, String, &'static str)> {
    let rest = name.strip_prefix(&format!("berth-{version}-"))?;
    let kinds = [
        (".app.tar.gz", "app-tar"),
        (".msi", "msi"),
        (".AppImage", "appimage"),
        (".deb", "deb"),
        (".rpm", "rpm"),
    ];
    let (stem, kind) = kinds
        .iter()
        .find_map(|(ext, kind)| rest.strip_suffix(ext).map(|s| (s, *kind)))?;
    let (platform, arch) = stem.split_once('-')?;
    Some((platform.to_string(), arch.to_string(), kind))
}

fn manifest(version: &str, base: &str, files: &[&str]) -> Result<String, String> {
    if !base.starts_with("https://") {
        return Err("the url prefix must be https://".into());
    }
    let mut assets = Vec::new();
    for f in files {
        let path = Path::new(f);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("bad file name")?;
        let Some((platform, arch, kind)) = classify(name, version) else {
            continue;
        };
        let bytes = std::fs::read(path).map_err(|e| format!("{f}: {e}"))?;
        assets.push(serde_json::json!({
            "platform": platform,
            "arch": arch,
            "kind": kind,
            "urls": [format!("{}/{name}", base.trim_end_matches('/'))],
            "sha256": hex(&Sha256::digest(&bytes)),
            "size": bytes.len(),
        }));
    }
    if assets.is_empty() {
        return Err("no release files matched berth-<version>-<platform>-<arch>.<ext>".into());
    }
    let notes = format!("Berth {version}");
    // 签发时间进签名：应用记着见过的最新一份，拿旧清单重放就不认。
    let issued = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    Ok(serde_json::to_string_pretty(&serde_json::json!({
        "version": version, "issued": issued, "notes": notes, "assets": assets
    }))
    .expect("json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signed_manifest_verifies_with_the_printed_key() {
        let dir = std::env::temp_dir().join(format!("berth-sign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pkg = dir.join("berth-1.2.3-macos-aarch64.app.tar.gz");
        std::fs::write(&pkg, b"hello").unwrap();
        std::fs::write(dir.join("SHA256SUMS"), b"x").unwrap();
        let json = manifest(
            "1.2.3",
            "https://example.invalid/d",
            &[
                pkg.to_str().unwrap(),
                dir.join("SHA256SUMS").to_str().unwrap(),
            ],
        )
        .unwrap();
        let m = dir.join("latest.json");
        std::fs::write(&m, &json).unwrap();
        let key = SigningKey::from_bytes(&[3; 32]);
        let k = dir.join("key");
        std::fs::write(&k, hex(&[3; 32])).unwrap();
        // 这里的工作目录没有 release/update-key.pub 对得上的公钥：用不在仓库的目录跑签名那一步。
        let sig = hex(&key.sign(json.as_bytes()).to_bytes());
        let got = verify(json.as_bytes(), &sig, &key.verifying_key().to_bytes()).unwrap();
        assert!(
            got.issued > 1_700_000_000,
            "manifest carries its issue time"
        );
        let a = got.asset_for("macos", "aarch64").unwrap();
        assert_eq!(a.kind, "app-tar");
        assert_eq!(a.size, 5);
        assert_eq!(
            a.urls[0],
            "https://example.invalid/d/berth-1.2.3-macos-aarch64.app.tar.gz"
        );
        assert_eq!(
            a.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert!(manifest("1.2.3", "http://x", &[pkg.to_str().unwrap()]).is_err());
        assert_eq!(load_key(&k).unwrap().to_bytes(), [3; 32]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_file_names_are_classified() {
        assert_eq!(
            classify("berth-0.2.0-windows-x86_64.msi", "0.2.0"),
            Some(("windows".into(), "x86_64".into(), "msi"))
        );
        assert_eq!(classify("berth-0.2.0-aarch64-linux.tar.gz", "0.2.0"), None);
        assert_eq!(classify("other.msi", "0.2.0"), None);
    }
}
