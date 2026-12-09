fn main() {
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("data/icons/application-rnote.ico")
        .compile()
        .expect("embedding the application icon failed");
}
