fn main() {
    // Only the Windows app embeds tauri.conf.json, the icon and the front
    // end (ui/dist).
    #[cfg(windows)]
    tauri_build::build();
}
