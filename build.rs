fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico").set("ProductName", "VieSay").set("FileDescription", "VieSay").set("OriginalFilename", "VieSay.exe");
    res.compile().expect("không gắn được biểu tượng vào exe");
}
