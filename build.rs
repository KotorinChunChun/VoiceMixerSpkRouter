use std::env;

use winresource::{VersionInfo, WindowsResource};

fn main() {
    println!("cargo:rerun-if-changed=tool.json");
    println!("cargo:rerun-if-changed=assets/SpkRouter.ico");

    let definition: serde_json::Value =
        serde_json::from_str(include_str!("tool.json")).expect("製品定義のJSONを読み取れません");
    let version = definition["version"]
        .as_str()
        .expect("製品定義に版番号がありません");
    let base = env::var("CARGO_PKG_VERSION").expect("Cargoの基準版がありません");
    let correction = version.strip_prefix(&format!("{base}."));
    assert!(
        version == base
            || correction.is_some_and(|part| {
                !part.starts_with('0')
                    && part.bytes().all(|byte| byte.is_ascii_digit())
                    && part.parse::<u16>().is_ok()
            }),
        "製品の版はCargoの3成分の基準版か、正の第4成分を付けた版にしてください"
    );

    let mut parts = [0_u16; 4];
    for (index, part) in version.split('.').enumerate() {
        parts[index] = part
            .parse()
            .expect("Windowsの版番号の各成分は0から65535です");
    }
    let windows_version = parts
        .into_iter()
        .fold(0, |value, part| (value << 16) | u64::from(part));

    println!("cargo:rustc-env=SPK_PRODUCT_VERSION={version}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        WindowsResource::new()
            .set("ProductName", "VoiceMixerSpkRouter")
            .set("FileDescription", "VoiceMixerSpkRouter")
            .set("OriginalFilename", "VoiceMixerSpkRouter.exe")
            .set("FileVersion", version)
            .set("ProductVersion", version)
            .set_version_info(VersionInfo::FILEVERSION, windows_version)
            .set_version_info(VersionInfo::PRODUCTVERSION, windows_version)
            .set_icon("assets/SpkRouter.ico")
            .compile()
            .expect("Windows製品リソースの生成に失敗しました");
    }
}
