// Compiles po/<lang>.po into $OUT_DIR/locale/<lang>/LC_MESSAGES/talkfast.mo, used by
// development builds. Packages set TALKFAST_LOCALEDIR to the system locale directory.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let linguas = std::fs::read_to_string("po/LINGUAS").expect("po/LINGUAS");
    println!("cargo::rerun-if-changed=po/LINGUAS");
    println!("cargo::rerun-if-env-changed=TALKFAST_LOCALEDIR");
    let languages = linguas
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace);
    for lang in languages {
        let po = format!("po/{lang}.po");
        println!("cargo::rerun-if-changed={po}");
        let dir = out.join("locale").join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).expect("locale dir");
        let status = Command::new("msgfmt")
            .args(["--check", "-o"])
            .arg(dir.join("talkfast.mo"))
            .arg(&po)
            .status()
            .expect("msgfmt (gettext) is required to build translations");
        assert!(status.success(), "msgfmt failed for {po}");
    }
    let locale_dir = std::env::var("TALKFAST_LOCALEDIR")
        .unwrap_or_else(|_| out.join("locale").display().to_string());
    println!("cargo::rustc-env=TALKFAST_LOCALEDIR={locale_dir}");
}
