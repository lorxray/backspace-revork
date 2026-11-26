fn main() {
    #[cfg(windows)]
    {
        let icon = "../../packages/desktop/build/icon.ico";
        println!("cargo:rerun-if-changed={icon}");
        if let Err(error) = winresource::WindowsResource::new().set_icon(icon).compile() {
            panic!("could not embed Windows application resources: {error}");
        }
    }
}
