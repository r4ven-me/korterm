//! Rounded CSD for the main window, backed by `kor_ui::window_shape`.
//!
//! Keeps KorTerm's legacy `korterm-*` CSS classes in sync alongside KorKit's `kor-*` classes
//! because `chrome.rs` still targets them until Stage 4.

use gtk4::prelude::*;

pub use kor_ui::window_shape::content;

/// Apply only to the main window, never to dialogs or transient windows.
#[cfg(test)]
pub fn install(window: &impl IsA<gtk4::Window>, header: &gtk4::HeaderBar) {
    install_with_frame(window, header, false);
}

/// Apply to the main window. When `native_frame` is true, CSD rounding and shadows are skipped.
pub fn install_with_frame(
    window: &impl IsA<gtk4::Window>,
    header: &gtk4::HeaderBar,
    native_frame: bool,
) {
    let window = window.as_ref();
    if window.has_css_class("korterm-main-window") {
        return;
    }
    kor_ui::window_shape::install_with_frame(window, header, native_frame);
    window.add_css_class("korterm-main-window");
    if native_frame {
        window.add_css_class("korterm-native-frame");
    } else {
        window.remove_css_class("korterm-native-frame");
    }
    header.add_css_class("korterm-main-header");
    crate::chrome_theme::mark_window(window);
    sync_legacy_square(window);
    window.connect_maximized_notify(sync_legacy_square);
    window.connect_fullscreened_notify(sync_legacy_square);
    window.connect_css_classes_notify(sync_legacy_square);
}

fn sync_legacy_square(window: &gtk4::Window) {
    let square = kor_ui::window_shape::is_square(window);
    if square != window.has_css_class("korterm-square") {
        if square {
            window.add_css_class("korterm-square");
        } else {
            window.remove_css_class("korterm-square");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::glib;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    #[test]
    fn normal_and_tiled_state_radius() {
        assert_eq!(kor_ui::window_shape::radius(false, false, false), 12.0);
        assert_eq!(kor_ui::window_shape::radius(true, false, false), 0.0);
        assert_eq!(kor_ui::window_shape::radius(false, true, false), 0.0);
        assert_eq!(kor_ui::window_shape::radius(true, true, false), 0.0);
        assert_eq!(kor_ui::window_shape::radius(false, false, true), 0.0);
    }

    #[test]
    fn csd_rules_are_scoped_away_from_native_frame() {
        for selector in [
            "window.kor-main-window:not(.kor-native-frame) {",
            "window.kor-main-window:not(.kor-native-frame).csd {",
            "window.kor-main-window:not(.kor-native-frame).csd.kor-square {",
            "window.kor-main-window:not(.kor-native-frame) decoration {",
            "window.kor-main-window:not(.kor-native-frame) headerbar.kor-main-header {",
            "window.kor-main-window.kor-native-frame headerbar.kor-main-header {",
        ] {
            assert!(
                kor_ui::window_shape::STYLE.contains(selector),
                "missing selector: {selector}"
            );
        }
    }

    struct Process(Child);

    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Requires Xvfb, Metacity, ImageMagick and Python Pillow.
    /// Run with `cargo test -p korterm-ui isolated_screenshot_regression -- --ignored --nocapture`.
    /// This test never connects to the user's display.
    #[test]
    #[ignore = "requires an isolated X11 compositor and screenshot tools"]
    fn isolated_screenshot_regression() {
        let temporary = std::env::var_os("TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp/opencode"));
        let output = temporary.join(format!("korterm-shape-{}", std::process::id()));
        std::fs::create_dir_all(&output).unwrap();
        let number = (100..1000)
            .find(|number| {
                !std::path::Path::new(&format!("/tmp/.X11-unix/X{number}")).exists()
                    && !std::path::Path::new(&format!("/tmp/.X{number}-lock")).exists()
            })
            .expect("no unused X11 display");
        let display = format!(":{number}");
        let _xvfb = Process(
            Command::new("Xvfb")
                .args([&display, "-screen", "0", "1024x768x24", "-nolisten", "tcp"])
                .spawn()
                .expect("Xvfb must be installed"),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::path::Path::new(&format!("/tmp/.X11-unix/X{number}")).exists() {
            assert!(Instant::now() < deadline, "Xvfb did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let _wm = Process(
            Command::new("metacity")
                .args(["--composite", "--replace"])
                .env("DISPLAY", &display)
                .env_remove("WAYLAND_DISPLAY")
                .spawn()
                .expect("Metacity must be installed"),
        );
        std::thread::sleep(Duration::from_secs(1));
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "isolated_screenshot_fixture", "--nocapture"])
            .env("DISPLAY", &display)
            .env("GDK_BACKEND", "x11")
            .env("GDK_SCALE", "1")
            .env("GDK_DPI_SCALE", "1")
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            // GTK's Vulkan renderer runs on lavapipe under Xvfb and crashes there intermittently
            // (SIGSEGV/SIGILL in libvulkan_lvp.so, also on v0.9.26). The shape check does not
            // depend on the renderer, so use the GL one.
            .env("GSK_RENDERER", "ngl")
            .env("KORTERM_SHAPE_SCREENSHOTS", &output)
            .env_remove("WAYLAND_DISPLAY")
            .status()
            .unwrap();
        assert!(
            status.success(),
            "screenshot fixture failed: {}",
            output.display()
        );
        eprintln!("Screenshots: {}", output.display());
    }

    fn settle() {
        let deadline = Instant::now() + Duration::from_millis(700);
        while Instant::now() < deadline {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Internal subprocess fixture. The parent supplies a private Xvfb display.
    #[test]
    #[ignore = "internal fixture; run isolated_screenshot_regression instead"]
    fn isolated_screenshot_fixture() {
        let Ok(output) = std::env::var("KORTERM_SHAPE_SCREENSHOTS") else {
            eprintln!("Run isolated_screenshot_regression to start the private X11 display.");
            return;
        };
        gtk4::init().unwrap();
        let provider = gtk4::CssProvider::new();
        provider.load_from_data(
            "window.korterm-main-window { background: #ff0000; box-shadow: none; border: none; }
             window.korterm-main-window decoration { box-shadow: none; border: none; }
             window.korterm-main-window headerbar { background: #00ffff; box-shadow: none; border: none; }",
        );
        gtk4::style_context_add_provider_for_display(
            &gtk4::gdk::Display::default().unwrap(),
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        // A solid background makes compositor transparency measurable in root screenshots.
        let backdrop = gtk4::Window::builder()
            .title("shape-backdrop")
            .decorated(false)
            .build();
        let backdrop_css = gtk4::CssProvider::new();
        backdrop_css.load_from_data("window.shape-backdrop { background: #ff00ff; }");
        gtk4::style_context_add_provider_for_display(
            &WidgetExt::display(&backdrop),
            &backdrop_css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        backdrop.add_css_class("shape-backdrop");
        backdrop.fullscreen();
        backdrop.present();
        settle();
        let header = gtk4::HeaderBar::new();
        header.set_show_title_buttons(false);
        let menu = gtk4::MenuButton::new();
        let popover = gtk4::Popover::new();
        popover.set_child(Some(&gtk4::Label::new(Some("Popover remains visible"))));
        menu.set_popover(Some(&popover));
        menu.set_halign(gtk4::Align::End);
        menu.set_valign(gtk4::Align::Center);
        menu.set_margin_end(20);
        popover.set_position(gtk4::PositionType::Right);
        let area = gtk4::GLArea::builder().hexpand(true).vexpand(true).build();
        // Exercise a real GL render node without using or changing KorTerm's renderer.
        area.connect_render(|_, _| {
            unsafe {
                let gl = libloading::Library::new("libGL.so.1").unwrap();
                let color = gl
                    .get::<unsafe extern "C" fn(f32, f32, f32, f32)>(b"glClearColor\0")
                    .unwrap();
                let clear = gl.get::<unsafe extern "C" fn(u32)>(b"glClear\0").unwrap();
                color(0.0, 1.0, 1.0, 1.0);
                clear(0x00004000);
            }
            glib::Propagation::Stop
        });
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&area));
        overlay.add_overlay(&menu);
        let body = content(&overlay);
        let window = gtk4::Window::builder()
            .title("korterm-shape-fixture")
            .default_width(420)
            .default_height(300)
            .titlebar(&header)
            .child(&body)
            .build();
        install(&window, &header);
        window.present();
        settle();
        assert!(area.error().is_none(), "GLArea failed: {:?}", area.error());
        for phase in [
            "normal",
            "maximized",
            "restored",
            "fullscreen",
            "unfullscreen",
        ] {
            match phase {
                "maximized" => window.maximize(),
                "restored" => window.unmaximize(),
                "fullscreen" => window.fullscreen(),
                "unfullscreen" => window.unfullscreen(),
                _ => {}
            }
            settle();
            let square = matches!(phase, "maximized" | "fullscreen");
            assert_eq!(window.has_css_class("korterm-square"), square);
            assert_eq!(window.is_maximized() || window.is_fullscreen(), square);
            capture(&output, phase, square);
        }
        popover.popup();
        settle();
        assert!(
            popover.is_mapped(),
            "popover must retain its native surface"
        );
        capture(&output, "popover", false);
        popover.popdown();
        settle();
        window.close();
        backdrop.close();
    }

    fn capture(output: &str, phase: &str, square: bool) {
        let path = format!("{output}/{phase}.png");
        assert!(Command::new("import")
            .args(["-window", "root", &path])
            .status()
            .unwrap()
            .success());
        // Infer the cyan window rectangle from root pixels, excluding titlebar controls.
        // Check all four corners, including the GLArea's two bottom corners.
        let script = r#"
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert('RGB')
square = sys.argv[2] == 'true'
cyan = lambda p: p[0] < 20 and p[1] > 235 and p[2] > 235
points = [(x,y) for y in range(im.height) for x in range(im.width) if cyan(im.getpixel((x,y)))]
assert points, 'GL content is missing'
x0, x1 = min(x for x,y in points), max(x for x,y in points)
y0, y1 = min(y for x,y in points), max(y for x,y in points)
assert x1-x0 >= 400 and y1-y0 >= 250, (x0,y0,x1,y1)
for x,y in [(x0,y0), (x1,y0), (x0,y1), (x1,y1)]:
    p = im.getpixel((x,y))
    if square:
        assert cyan(p), ('square corner missing', x,y,p)
    else:
        assert p[0] > 235 and p[1] < 20 and p[2] > 235, ('corner not transparent',x,y,p)
        # At 12 logical pixels, the edge must become opaque after the corner arc.
        dx = 14 if x == x0 else -14
        dy = 14 if y == y0 else -14
        assert cyan(im.getpixel((x+dx,y))), ('horizontal edge missing', x,y)
        assert cyan(im.getpixel((x,y+dy))), ('vertical edge missing', x,y)
        p = im.getpixel((x+(5 if x == x0 else -5),y))
        assert p[0] > 235 and p[1] < 20 and p[2] > 235, ('radius too small',x,y,p)
assert all(cyan(im.getpixel((x0,y))) for y in range(y0+14,y1-14)), 'titlebar/body seam has a cutout'
print(sys.argv[1], 'square' if square else 'rounded', (x0,y0,x1,y1))
if sys.argv[1].endswith('/popover.png'):
    outside = [im.getpixel((x,y)) for y in range(y0,y1+1) for x in range(x1+2,im.width)]
    assert sum(1 for p in outside if max(p)-min(p) < 80 and max(p) < 235) > 100, 'popover was clipped'
"#;
        assert!(
            Command::new("python3")
                .args(["-c", script, &path, if square { "true" } else { "false" }])
                .status()
                .unwrap()
                .success(),
            "screenshot regression: {path}"
        );
    }
}
