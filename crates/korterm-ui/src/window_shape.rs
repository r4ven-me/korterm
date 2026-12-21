//! Rounded CSD for the main window, including the GLArea render node.
//!
//! Wrap only the window body with `content(&body)`, then call `install(&window, &header)`.
//! The separate titlebar keeps its top corners; the body clips only its bottom corners.
//! Popovers retain their own native surfaces and never enter this snapshot clip.
//! X11 needs a compositing window manager to display transparent corners correctly.

use gtk4::prelude::*;
use gtk4::{glib, graphene, gsk};

const RADIUS: f32 = 12.0;
const STYLE: &str = r#"
window.korterm-main-window:not(.korterm-native-frame) {
    border-radius: 12px;
}
/* Theme outline shadows can leave a dark rim around the clipped bottom corners. */
window.korterm-main-window:not(.korterm-native-frame).csd {
    box-shadow: 0 3px 9px 1px rgba(0, 0, 0, 0.5);
}
window.korterm-main-window:not(.korterm-native-frame).csd.korterm-square {
    box-shadow: none;
}
window.korterm-main-window:not(.korterm-native-frame) decoration {
    border-radius: 12px;
}
window.korterm-main-window:not(.korterm-native-frame) headerbar.korterm-main-header {
    border-radius: 12px 12px 0 0;
}
window.korterm-main-window.korterm-native-frame headerbar.korterm-main-header {
    border-radius: 0;
}
window.korterm-main-window:not(.korterm-native-frame).korterm-square,
window.korterm-main-window:not(.korterm-native-frame).korterm-square decoration,
window.korterm-main-window:not(.korterm-native-frame).korterm-square headerbar.korterm-main-header {
    border-radius: 0;
}
"#;

/// Tiled windows (GTK sets the `tiled` class) touch their neighbours, so they stay square too.
/// Native-frame windows rely on the window manager / default decoration frame and are never clipped.
fn is_square(window: &gtk4::Window) -> bool {
    window.has_css_class("korterm-native-frame")
        || radius(
            window.is_maximized(),
            window.is_fullscreen(),
            window.has_css_class("tiled"),
        ) == 0.0
}

fn radius(maximized: bool, fullscreen: bool, tiled: bool) -> f32 {
    if maximized || fullscreen || tiled {
        0.0
    } else {
        RADIUS
    }
}

mod imp {
    use gtk4::subclass::prelude::*;

    use super::*;

    #[derive(Default)]
    pub struct Content;

    #[glib::object_subclass]
    impl ObjectSubclass for Content {
        const NAME: &'static str = "KorTermWindowContent";
        type Type = super::Content;
        type ParentType = gtk4::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_layout_manager_type::<gtk4::BinLayout>();
            class.set_css_name("korterm-window-content");
        }
    }

    impl ObjectImpl for Content {
        fn dispose(&self) {
            if let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Content {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            let Some(child) = widget.first_child() else {
                return;
            };
            let radius = widget
                .root()
                .and_downcast::<gtk4::Window>()
                .map_or(RADIUS, |window| {
                    if super::is_square(&window) {
                        0.0
                    } else {
                        RADIUS
                    }
                });
            if radius == 0.0 {
                // Nothing is rounded, so the extra clip pass is not needed.
                widget.snapshot_child(&child, snapshot);
                return;
            }
            let square = graphene::Size::new(0.0, 0.0);
            let rounded = graphene::Size::new(radius, radius);
            let clip = gsk::RoundedRect::new(
                graphene::Rect::new(0.0, 0.0, widget.width() as f32, widget.height() as f32),
                square,
                square,
                rounded,
                rounded,
            );
            snapshot.push_rounded_clip(&clip);
            widget.snapshot_child(&child, snapshot);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Content(ObjectSubclass<imp::Content>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

/// Preserve the body's measurement, allocation and expansion through GTK's bin layout.
pub fn content(body: &impl IsA<gtk4::Widget>) -> Content {
    let content: Content = glib::Object::builder().build();
    body.set_parent(&content);
    content
}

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
    // The class also makes installation idempotent for this window.
    if window.has_css_class("korterm-main-window") {
        return;
    }
    // The style is the same for every window, so it is added to the display once.
    thread_local!(static STYLE_ADDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if !STYLE_ADDED.with(|added| added.replace(true)) {
        let provider = gtk4::CssProvider::new();
        provider.load_from_data(STYLE);
        gtk4::style_context_add_provider_for_display(
            &WidgetExt::display(window),
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    window.add_css_class("korterm-main-window");
    if native_frame {
        window.add_css_class("korterm-native-frame");
    } else {
        window.remove_css_class("korterm-native-frame");
    }
    header.add_css_class("korterm-main-header");
    crate::chrome_theme::mark_window(window);
    update(window);
    window.connect_maximized_notify(update);
    window.connect_fullscreened_notify(update);
    window.connect_css_classes_notify(update);
}

fn update(window: &gtk4::Window) {
    // Change the class only when it differs, so the notify above cannot loop.
    let square = is_square(window);
    if square != window.has_css_class("korterm-square") {
        if square {
            window.add_css_class("korterm-square");
        } else {
            window.remove_css_class("korterm-square");
        }
    }
    if let Some(child) = window.child() {
        child.queue_draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    #[test]
    fn normal_and_tiled_state_radius() {
        assert_eq!(radius(false, false, false), 12.0);
        assert_eq!(radius(true, false, false), 0.0);
        assert_eq!(radius(false, true, false), 0.0);
        assert_eq!(radius(true, true, false), 0.0);
        assert_eq!(radius(false, false, true), 0.0);
    }

    #[test]
    fn csd_rules_are_scoped_away_from_native_frame() {
        for selector in [
            "window.korterm-main-window:not(.korterm-native-frame) {",
            "window.korterm-main-window:not(.korterm-native-frame).csd {",
            "window.korterm-main-window:not(.korterm-native-frame).csd.korterm-square {",
            "window.korterm-main-window:not(.korterm-native-frame) decoration {",
            "window.korterm-main-window:not(.korterm-native-frame) headerbar.korterm-main-header {",
            "window.korterm-main-window.korterm-native-frame headerbar.korterm-main-header {",
        ] {
            assert!(STYLE.contains(selector), "missing selector: {selector}");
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
