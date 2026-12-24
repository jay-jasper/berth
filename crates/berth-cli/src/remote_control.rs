//! `berth remote-control status | pair | devices | revoke`（ADE F6）。

use berth_client::paths::Paths;
use berth_i18n::tr;
use term_proto::msg::{RemoteControlReply, RemoteControlRequest, request, response};

use crate::cli::RemoteControlCmd;
use crate::commands::{Fail, connect};

fn ask(paths: &Paths, r: RemoteControlRequest) -> Result<RemoteControlReply, Fail> {
    match connect(paths)?.request(
        request::Req::RemoteControl(r),
        std::time::Duration::from_secs(10),
    )? {
        response::Resp::RemoteControl(r) => Ok(r),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

pub fn run(paths: &Paths, cmd: RemoteControlCmd) -> Result<(), Fail> {
    let off = || {
        Fail::new(tr!(
            "远程控制没开：在配置里写 [remote_control] listen = \"地址:端口\"（只写你信得过的网卡的地址），再重启 daemon"
        ))
    };
    match cmd {
        RemoteControlCmd::Status => {
            let r = ask(paths, RemoteControlRequest::default())?;
            if r.listen.is_empty() {
                return Err(off());
            }
            println!("https://{}", r.listen);
            println!("{}", tr!("证书指纹：{fp}", fp = r.fingerprint));
            println!("{}", tr!("{n} 台设备", n = r.devices.len()));
        }
        RemoteControlCmd::Pair => {
            let r = ask(
                paths,
                RemoteControlRequest {
                    pair: true,
                    ..Default::default()
                },
            )?;
            if r.listen.is_empty() {
                return Err(off());
            }
            println!("{}", r.code);
            // 扫码打开网页，配对码在 # 后面（不发给服务器，网页自己填上）。
            if let Ok(qr) = qrcode::QrCode::new(format!("https://{}/#code={}", r.listen, r.code)) {
                use qrcode::render::unicode::Dense1x2;
                let image = qr
                    .render::<Dense1x2>()
                    .dark_color(Dense1x2::Light)
                    .light_color(Dense1x2::Dark)
                    .build();
                eprintln!("{image}");
            }
            eprintln!(
                "{}",
                tr!(
                    "在手机上打开 https://{listen}（核对证书指纹 {fp}），5 分钟内输入这个配对码",
                    listen = r.listen,
                    fp = r.fingerprint
                )
            );
        }
        RemoteControlCmd::Devices => {
            let r = ask(paths, RemoteControlRequest::default())?;
            for d in r.devices {
                println!("{}  {}  {}", d.id, d.name, d.created_unix);
            }
        }
        RemoteControlCmd::Revoke { id } => {
            ask(
                paths,
                RemoteControlRequest {
                    revoke: id,
                    ..Default::default()
                },
            )?;
        }
    }
    Ok(())
}
