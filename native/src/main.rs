#![windows_subsystem = "windows"]
mod account;
mod fetch;
mod firmware;
mod gui;
mod hostname;
mod image;
mod job;
mod network;
mod online;
mod os_build;
mod pins;
mod programmer;
mod transport;
mod wlan;
mod xbl_recipe;
use job::{install, Event};
const ANDROID: [u64; 6] = [7000064, 2048, 2048, 8192, 786432, 8192];
const UBUNTU: [u64; 4] = [7787520, 2048, 2048, 15360];
fn chunks(sizes: &[u64]) -> Vec<(usize, u64, u64)> {
    let mut out = Vec::new();
    for i in std::iter::once(0).chain((1..sizes.len()).rev()) {
        if i == 1 {
            out.extend([(1, 0, 6), (1, 6, 896), (1, 902, sizes[i] - 902)]);
        } else {
            for x in (0..sizes[i]).step_by(65536) {
                out.push((i, x, 65536.min(sizes[i] - x)));
            }
        }
    }
    out
}
fn main() {
    if let Err(err) = job::entry() {
        let _ = rfd::MessageDialog::new()
            .set_title("SM6225 Installer")
            .set_description(format!("{err:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}
