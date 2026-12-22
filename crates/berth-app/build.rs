//! Windows：把图标编进 berth-app.exe（任务栏、资源管理器里显示的就是它）。别的平台上什么也不做。
fn main() {
    println!("cargo:rerun-if-changed=berth.rc");
    println!("cargo:rerun-if-changed=../../packaging/windows/berth.ico");
    embed_resource::compile("berth.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
