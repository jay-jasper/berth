//! 远程控制（ADE F6）的证书与设备：自签证书（数据目录 `webctl/`，私钥只给自己读写），
//! 6 位配对码（5 分钟、一次、输错 5 次作废），设备令牌（只存 SHA-256）。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// 配对码多久有效。
pub const CODE_LIFETIME: Duration = Duration::from_secs(300);
/// 配对码最多输错几次。
pub const MAX_TRIES: u32 = 5;
/// 最多几台设备。
const MAX_DEVICES: usize = 20;

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("webctl")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 读系统的随机数（不手写）。
fn random(n: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    getrandom(&mut buf)?;
    Ok(buf)
}

fn getrandom(buf: &mut [u8]) -> std::io::Result<()> {
    getrandom::getrandom(buf).map_err(|e| std::io::Error::other(e.to_string()))
}

/// 只给自己读写地写一个文件。
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    use std::io::Write;
    let mut f = open.open(path)?;
    // Windows：去掉继承来的权限，只留自己（写内容之前）。做不到就靠用户目录本身的默认权限，记一句。
    #[cfg(windows)]
    {
        let me = std::env::var("USERNAME").unwrap_or_default();
        use std::os::windows::process::CommandExt;
        let ok = !me.is_empty()
            && std::process::Command::new("icacls")
                .creation_flags(0x0800_0000)
                .arg(path)
                .args(["/inheritance:r", "/grant:r"])
                .arg(format!("{me}:F"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if !ok {
            log::warn!("could not restrict {} to the current user", path.display());
        }
    }
    f.write_all(bytes)
}

/// 证书：(证书 PEM, 私钥 PEM, 指纹)。没有就生成一份（对 `names` 有效）。指纹是证书 DER 的 SHA-256，冒号分开的大写十六进制。
pub fn cert(data_dir: &Path, names: &[String]) -> std::io::Result<(String, String, String)> {
    let (c, k) = (
        dir(data_dir).join("cert.pem"),
        dir(data_dir).join("key.pem"),
    );
    if let (Ok(cert), Ok(key)) = (std::fs::read_to_string(&c), std::fs::read_to_string(&k)) {
        let fp = fingerprint(&cert).ok_or_else(|| std::io::Error::other("bad cert.pem"))?;
        return Ok((cert, key, fp));
    }
    let made = rcgen::generate_simple_self_signed(names.to_vec()).map_err(std::io::Error::other)?;
    let cert = made.cert.pem();
    let key = made.signing_key.serialize_pem();
    write_private(&k, key.as_bytes())?;
    write_private(&c, cert.as_bytes())?;
    let fp = fingerprint(&cert).ok_or_else(|| std::io::Error::other("bad cert"))?;
    Ok((cert, key, fp))
}

/// PEM 证书的指纹。
pub fn fingerprint(pem: &str) -> Option<String> {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = decode_b64(&b64)?;
    let sum = Sha256::digest(&der);
    Some(
        sum.iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":"),
    )
}

fn decode_b64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s
        .bytes()
        .filter(|c| *c != b'=' && !c.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// 一台配过对的设备。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// 令牌的 SHA-256（十六进制）。
    pub hash: String,
    pub created_unix: u64,
}

/// 设备与正在用的配对码。设备存在 `webctl/devices`（一行一台：id、哈希、时间、名字，Tab 分开）。
pub struct Devices {
    file: PathBuf,
    pub list: Vec<Device>,
    /// (配对码, 发出的时间, 输错几次)。
    code: Option<(String, Instant, u32)>,
}

impl Devices {
    pub fn load(data_dir: &Path) -> Devices {
        let file = dir(data_dir).join("devices");
        let list = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(4, '\t');
                Some(Device {
                    id: p.next()?.to_string(),
                    hash: p.next()?.to_string(),
                    created_unix: p.next()?.parse().ok()?,
                    name: p.next()?.to_string(),
                })
            })
            .collect();
        Devices {
            file,
            list,
            code: None,
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let text: String = self
            .list
            .iter()
            .map(|d| format!("{}\t{}\t{}\t{}\n", d.id, d.hash, d.created_unix, d.name))
            .collect();
        write_private(&self.file, text.as_bytes())
    }

    /// 发一个新的 6 位配对码（旧的作废）。
    pub fn pair_code(&mut self) -> std::io::Result<String> {
        let r = random(4)?;
        let n = u32::from_le_bytes([r[0], r[1], r[2], r[3]]) % 1_000_000;
        let code = format!("{n:06}");
        self.code = Some((code.clone(), Instant::now(), 0));
        Ok(code)
    }

    /// 用配对码换一个设备令牌；码不对、过期、用过、输错太多：None。
    pub fn redeem(&mut self, code: &str, name: &str) -> Option<String> {
        let (want, at, tries) = self.code.as_mut()?;
        if at.elapsed() > CODE_LIFETIME || *tries >= MAX_TRIES {
            self.code = None;
            return None;
        }
        // 比较不提前退出（不从耗时猜出前几位）。
        let ok = want.len() == code.len()
            && want
                .bytes()
                .zip(code.bytes())
                .fold(0u8, |a, (x, y)| a | (x ^ y))
                == 0;
        if !ok {
            *tries += 1;
            return None;
        }
        self.code = None;
        let token = hex(&random(32).ok()?);
        let id = hex(&random(4).ok()?);
        let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
        self.list.push(Device {
            id,
            name: if name.trim().is_empty() {
                "device".into()
            } else {
                name
            },
            hash: hex(&Sha256::digest(token.as_bytes())),
            created_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        });
        if self.list.len() > MAX_DEVICES {
            self.list.remove(0);
        }
        self.save().ok()?;
        Some(token)
    }

    /// 这个令牌是哪台设备的。
    pub fn check(&self, token: &str) -> Option<&Device> {
        let h = hex(&Sha256::digest(token.as_bytes()));
        self.list.iter().find(|d| d.hash == h)
    }

    pub fn revoke(&mut self, id: &str) -> std::io::Result<bool> {
        let before = self.list.len();
        self.list.retain(|d| d.id != id);
        let gone = self.list.len() != before;
        if gone {
            self.save()?;
        }
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("berth-webctl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_certificate_is_made_once_and_kept_private() {
        let d = tmp("cert");
        let (_, _, fp) = cert(&d, &["127.0.0.1".into()]).unwrap();
        let (_, _, again) = cert(&d, &["127.0.0.1".into()]).unwrap();
        assert_eq!(fp, again);
        assert_eq!(fp.split(':').count(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d.join("webctl/key.pem"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn pairing_codes_are_single_use_and_limited() {
        let d = tmp("pair");
        let mut devs = Devices::load(&d);
        assert!(devs.redeem("000000", "x").is_none(), "no code yet");
        let code = devs.pair_code().unwrap();
        let wrong = if code == "000000" { "000001" } else { "000000" };
        for _ in 0..MAX_TRIES {
            assert!(devs.redeem(wrong, "x").is_none());
        }
        assert!(devs.redeem(&code, "x").is_none(), "too many tries");
        let code = devs.pair_code().unwrap();
        let token = devs.redeem(&code, "phone").unwrap();
        assert!(devs.redeem(&code, "again").is_none(), "used");
        let id = devs.check(&token).unwrap().id.clone();
        // 只存哈希；重新读出来照样认；吊销后不认。
        let saved = std::fs::read_to_string(d.join("webctl/devices")).unwrap();
        assert!(!saved.contains(&token));
        let mut again = Devices::load(&d);
        assert!(again.check(&token).is_some());
        assert!(again.revoke(&id).unwrap());
        assert!(again.check(&token).is_none());
    }
}
