//! Render the application's paint meshes with fixture data. No OS window or screen access.
use super::*;
use egui::{Color32, ImageData, Pos2};
use image::{Rgb, RgbImage};

#[test]
#[ignore = "writes software-rendered previews to SM_PREVIEW"]
fn preview_frames() {
    let folder = PathBuf::from(std::env::var_os("SM_PREVIEW").unwrap());
    for (name, width, height, enabled) in [
        ("setup", 940, 706, true),
        ("restore", 940, 706, true),
        ("restore-small", 720, 650, true),
        ("network", 940, 706, false),
        ("small", 720, 650, true),
        ("dark", 940, 706, true),
        ("reboot-off", 940, 706, true),
        ("approval", 720, 650, true),
        ("complete", 940, 706, true),
        ("active", 940, 706, true),
        ("transfer", 940, 706, true),
        ("key", 940, 706, true),
    ] {
        let ctx = egui::Context::default();
        set_fonts(&ctx);
        let mut app = InstallerApp::new();
        app.username = "lab_user-2".to_owned();
        app.output_folder = r"C:\SM6225\InstallWork".to_owned();
        if name.starts_with("restore") {
            app.mode = Mode::Restore;
            app.restore_backup = r"D:\AndroidBackup".to_owned();
            app.output_folder = r"C:\SM6225\RestoreWork".to_owned();
        }
        app.target = enabled.then(|| "COM6".into());
        app.stage_label = "9008 기기 연결됨 · COM6".into();
        app.percent_label = "준비 완료".into();
        app.wifi_enabled = enabled;
        app.ssh_enabled = enabled;
        if name == "reboot-off" {
            app.auto_reboot = false;
        }
        if enabled {
            app.wifi_ssid = "Home WiFi".into();
            app.wifi_password = "sample-pass".into();
            app.password = "demo-password".into();
            app.password_again = app.password.clone();
        }
        if name == "key" {
            app.ssh_auth_public_key = true;
        }
        if name == "active" {
            app.busy = true;
            app.stage = Some(1);
            app.stage_started = Instant::now() - Duration::from_secs(370);
            app.stage_fraction = 0.435;
            app.percent_label = "43.5%".to_owned();
            app.stage_label = "Android 백업 중   ·   LU0   (1/6)".to_owned();
        }
        if name == "transfer" {
            app.busy = true;
            app.stage = Some(5);
            app.stage_started = Instant::now() - Duration::from_secs(540);
            app.stage_fraction = 0.50;
            app.percent_label = "50.0%".to_owned();
            app.stage_label = "Ubuntu 전송 중 · 전원과 USB를 유지하세요".to_owned();
        }
        let (reply, _rx) = mpsc::channel();
        if name == "approval" {
            app.busy = true;
            app.confirmation = Some(ConfirmDialog {
                serial: "12345678".into(),
                backup: PathBuf::from(r"C:\SM6225\InstallWork\Android"),
                wifi_summary: "Wi-Fi 사용".into(),
                ssh_summary: "SSH 공개키 전용".into(),
                reply,
            });
        }
        if name == "complete" {
            app.finished = Some((true, install_completion_message(&app.username, true)));
        }
        let mut atlas = Vec::new();
        let mut stride = 0;
        let mut shapes = vec![];
        for j in 0..4 {
            let input = egui::RawInput {
                system_theme: Some(if name == "dark" || name == "active" {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                }),
                time: Some(j as f64),
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(width as f32, height as f32),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| app.render(ctx));
            for (_, d) in out.textures_delta.set {
                let [w, h] = d.image.size();
                let pixels = match d.image {
                    ImageData::Font(f) => f.srgba_pixels(None).collect::<Vec<_>>(),
                    ImageData::Color(c) => c.pixels.clone(),
                };
                if let Some([x, y]) = d.pos {
                    for row in 0..h {
                        let k = (row + y) * stride + x;
                        atlas[k..k + w].copy_from_slice(&pixels[row * w..row * w + w]);
                    }
                } else {
                    atlas = pixels;
                    stride = w;
                }
            }
            shapes = out.shapes;
        }
        let mut canvas = RgbImage::from_pixel(width, height, Rgb([255; 3]));
        for item in ctx.tessellate(shapes, 1.0) {
            let egui::epaint::Primitive::Mesh(m) = item.primitive else {
                continue;
            };
            for abc in m.indices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| m.vertices[abc[i] as usize]);
                let bounds = egui::Rect::from_two_pos(a.pos, b.pos)
                    .union(egui::Rect::from_two_pos(c.pos, a.pos))
                    .intersect(item.clip_rect);
                let area = |p: Pos2, q: Pos2, r: Pos2| {
                    (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
                };
                let den = area(a.pos, b.pos, c.pos);
                if den.abs() < 0.00001 {
                    continue;
                }
                for y in
                    bounds.min.y.floor().max(0.) as u32..(bounds.max.y.ceil() as u32).min(height)
                {
                    for x in
                        bounds.min.x.floor().max(0.) as u32..(bounds.max.x.ceil() as u32).min(width)
                    {
                        let p = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                        let l = area(b.pos, c.pos, p) / den;
                        let r = area(c.pos, a.pos, p) / den;
                        let s = 1. - l - r;
                        if l < -0.00001 || r < -0.00001 || s < -0.00001 {
                            continue;
                        }
                        let uv = a.uv.to_vec2() * l + b.uv.to_vec2() * r + c.uv.to_vec2() * s;
                        let texel = atlas
                            .get(
                                ((uv.y * (atlas.len() / stride) as f32) as usize) * stride
                                    + (uv.x * stride as f32) as usize,
                            )
                            .copied()
                            .unwrap_or(Color32::WHITE);
                        let color = |i: usize| {
                            (a.color[i] as f32 * l + b.color[i] as f32 * r + c.color[i] as f32 * s)
                                * texel[i] as f32
                                / 255.
                        };
                        let dst = canvas.get_pixel_mut(x, y);
                        for k in 0..3 {
                            dst[k] =
                                (color(k) + dst[k] as f32 * (1. - color(3) / 255.)).round() as u8
                        }
                    }
                }
            }
        }
        canvas.save(folder.join(format!("{name}.png"))).unwrap();
    }
}
