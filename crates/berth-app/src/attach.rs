//! 贴进、拖进 Compose 框的图片（规格 B）：交给 daemon 存下，agent 在哪台机器上就存在哪台。

use berth_i18n::tr;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use berth_client::client::{Client, ClientError};
use berth_shell::form::{Dropped, path_text};
use term_proto::image;
use term_proto::msg::{ClientKind, PutFileRequest, Reason, request, response};

use crate::conn::DaemonAt;
use crate::worktree::error_text;

/// 远端可能很慢。
const TIMEOUT: Duration = Duration::from_secs(120);

/// 发送时换掉占位的文字、列在框里的说明；`Err` 是给用户看的原因。
type Outcome = Result<(String, String), String>;

/// 一张张传；每传完一张报一次。
pub fn attach(at: &DaemonAt, files: Vec<(String, Dropped)>, done: &dyn Fn(String, Outcome)) {
    let local = matches!(at, DaemonAt::Local(_));
    let mut client: Option<Client> = None;
    let mut put = |data: Vec<u8>| -> Result<String, String> {
        let c = match &mut client {
            Some(c) => c,
            none => none.insert(at.client(ClientKind::App).map_err(|e| error_text(&e))?),
        };
        match c.request(request::Req::PutFile(PutFileRequest { data }), TIMEOUT) {
            Ok(response::Resp::PutFile(r)) => Ok(r.path),
            Ok(_) => Err(tr!("意外的响应").into()),
            Err(ClientError::Rejected {
                reason: Reason::Unsupported,
                ..
            }) => Err(tr!("那边的 berthd 版本旧，不收图片：升级并重启它").into()),
            Err(e) => {
                client = None;
                Err(error_text(&e))
            }
        }
    };
    for (token, file) in files {
        done(token, one(file, local, &mut put));
    }
}

fn one(
    file: Dropped,
    local: bool,
    put: &mut dyn FnMut(Vec<u8>) -> Result<String, String>,
) -> Outcome {
    let name = file.name();
    let data = match file {
        Dropped::Data(_, data) => data,
        Dropped::Path(path) => match read_image(&path) {
            Some(data) => data,
            // 太大、或只有名字像图片：本机的 agent 自己去读原来那个。
            None if local => return Ok((path_text(&path).ok_or(odd_name())?, name)),
            None => return Err(tr!("读不出图片，或者超过 10 MB：用 berth cp 拷过去").into()),
        },
    };
    image::check(&data)?;
    let label = tr!("{name}（{v}）", name = name, v = size(data.len()));
    let path = put(data)?;
    Ok((path_text(Path::new(&path)).ok_or(odd_name())?, label))
}

fn odd_name() -> &'static str {
    berth_i18n::tr!("路径里有特殊字符，没法写进提示里")
}

/// 是我们收的图片、也不太大：它的内容。
fn read_image(path: &Path) -> Option<Vec<u8>> {
    // 先看是不是普通文件：打开一个没人写的管道会一直等下去。
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    let mut file = std::fs::File::open(path).ok()?;
    file.by_ref().take(16).read_to_end(&mut data).ok()?;
    image::kind(&data)?;
    file.take(image::MAX_IMAGE as u64)
        .read_to_end(&mut data)
        .ok()?;
    image::check(&data).ok()?;
    Some(data)
}

fn size(n: usize) -> String {
    match n {
        0..1_048_576 => format!("{} KB", n.div_ceil(1024)),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_uploaded_and_other_files_stay_where_they_are() {
        let dir = std::env::temp_dir().join(format!("attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (png, txt) = (dir.join("图 1.png"), dir.join("a.png"));
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n and some more bytes").unwrap();
        // 只有名字像图片。
        std::fs::write(&txt, "text").unwrap();
        let mut sent = Vec::new();
        let mut put = |d: Vec<u8>| {
            sent.push(d);
            Ok("/data/img-1.png".to_string())
        };
        let a = one(Dropped::Path(png.clone()), false, &mut put).unwrap();
        assert_eq!(a, ("/data/img-1.png".into(), "图 1.png（1 KB）".into()));
        let a = one(Dropped::Path(txt.clone()), true, &mut put).unwrap();
        assert_eq!(a, (path_text(&txt).unwrap(), "a.png".into()));
        assert!(one(Dropped::Path(txt), false, &mut put).is_err());
        assert!(one(Dropped::Data("x".into(), b"text".to_vec()), true, &mut put).is_err());
        assert_eq!(sent, [std::fs::read(&png).unwrap()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(
            [size(1), size(2048), size(1_258_291)],
            ["1 KB", "2 KB", "1.2 MB"]
        );
    }
}
