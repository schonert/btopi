// btopi — btop for remote machines. One window, one tab bar, nothing else.
// A tab is a connection; the empty tab is where connections are made.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod input;
mod ownership;
mod session;
mod termview;

use config::{Config, Host, SshHostEntry};
use egui::{Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Vec2};
use session::{Session, Status};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use termview::TermStyle;

const CHROME_BG: Color32 = Color32::from_gray(21);
const TERM_BG: Color32 = Color32::from_gray(15);
const TERM_FG: Color32 = Color32::from_gray(201);
const TEXT: Color32 = Color32::from_gray(221);
const BRIGHT: Color32 = Color32::from_gray(242);
const MUTED: Color32 = Color32::from_gray(166);
const SUBTLE: Color32 = Color32::from_gray(140);
const LINE: Color32 = Color32::from_gray(42);
const CONTROL_BG: Color32 = Color32::from_gray(38);
const CONTROL_HOVER: Color32 = Color32::from_gray(51);
const CONTROL_ACTIVE: Color32 = Color32::from_gray(67);
const FOCUS: Color32 = Color32::from_gray(163);
const CONTROL_RADIUS: u8 = 3;
const FAILED: Color32 = Color32::from_rgb(255, 129, 116);

const BAR_HEIGHT: f32 = 40.0;
const TAB_HEIGHT: f32 = 30.0;
const BAR_INSET: f32 = 6.0;
const NEW_TAB_CORNER_RADIUS: u8 = 8;
const TAB_FONT_SIZE: f32 = 13.0;
const TAB_LABEL_INSET: f32 = 14.0;
const TAB_CLOSE_SPACE: f32 = 30.0;
/// Clear space between the label and the ⌘-number beside it.
const TAB_NUMBER_GAP: f32 = 8.0;
/// How close the number comes to the ×, which keeps the last 30 points.
const TAB_NUMBER_INSET: f32 = TAB_CLOSE_SPACE - 2.0;
const PAGE_WIDTH: f32 = 592.0;
const FIELD_LABEL_WIDTH: f32 = 120.0;
const FIELD_GAP: f32 = 16.0;
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// ⌘1 … ⌘9 go to the tab showing that number. Later tabs are reached with
/// ⌘← and ⌘→, which is why the numbers stop rather than wrap round.
const TAB_NUMBER_KEYS: [egui::Key; 9] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

fn main() -> eframe::Result<()> {
    #[cfg(unix)]
    ownership::run_if_session_owner();

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icons/btopi-256.png"))
        .expect("embedded btopi icon must be a valid PNG");
    let viewport = egui::ViewportBuilder::default()
        .with_title("btopi")
        .with_app_id("btopi")
        .with_icon(icon)
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([720.0, 460.0]);
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "btopi",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)) as Box<dyn eframe::App>)),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// A connection.
    Host(u64),
    /// The empty tab: new connections, options, settings.
    New,
}

/// A tab being carried along the strip, and where inside it the pointer took
/// hold — so it keeps sitting under the cursor however wide it is.
#[derive(Clone, Copy)]
struct TabDrag {
    id: u64,
    grab: f32,
}

/// A tab lifted out of the strip, held back until its neighbours are painted
/// so it passes over them rather than under.
struct Carried {
    rect: Rect,
    response: egui::Response,
    selected: bool,
    galley: std::sync::Arc<egui::Galley>,
    color: Color32,
    number: Option<std::sync::Arc<egui::Galley>>,
}

/// The new-connection form. Numbers are kept as text so half-typed values are
/// no problem; they are parsed when you hit connect.
struct Form {
    host: Host,
    port: String,
    preset: String,
    update_ms: String,
    advanced: bool,
    error: String,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            host: Host::default(),
            port: String::new(),
            preset: String::new(),
            update_ms: String::new(),
            advanced: false,
            error: String::new(),
        }
    }
}

impl Form {
    /// Folds the text fields back into a host, or explains what is wrong.
    fn collect(&mut self) -> Option<Host> {
        let mut h = self.host.clone();
        h.target = h.target.trim().to_owned();
        h.label = h.label.trim().to_owned();
        if h.local {
            // Nothing is connected to, so the ssh fields are dropped rather
            // than written to hosts.toml where they would read as settings.
            h.target.clear();
            h.user.clear();
            h.identity_file.clear();
            h.jump_host.clear();
            h.extra_ssh_args.clear();
            h.port = None;
            // The tab is named after the machine, so a label would be ignored.
            h.label.clear();
        } else {
            if h.target.is_empty() {
                self.error = "A hostname or ~/.ssh/config alias is required.".into();
                return None;
            }
            h.port = match parse_opt::<u16>(&self.port) {
                Ok(Some(0)) | Err(()) => {
                    self.error = "Port must be a number between 1 and 65535.".into();
                    return None;
                }
                Ok(v) => v,
            };
        }
        h.preset = match parse_opt::<u8>(&self.preset) {
            Ok(Some(v)) if v > 9 => {
                self.error = "Preset must be between 0 and 9.".into();
                return None;
            }
            Ok(v) => v,
            Err(()) => {
                self.error = "Preset must be a number between 0 and 9.".into();
                return None;
            }
        };
        h.update_ms = match parse_opt::<u32>(&self.update_ms) {
            Ok(v) => v,
            Err(()) => {
                self.error = "Update rate must be a number of milliseconds.".into();
                return None;
            }
        };
        if h.btop_command.trim().is_empty() {
            h.btop_command = "btop".into();
        }
        Some(h)
    }
}

fn parse_opt<T: std::str::FromStr>(s: &str) -> Result<Option<T>, ()> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    s.parse::<T>().map(Some).map_err(|_| ())
}

struct App {
    cfg: Config,
    sessions: HashMap<u64, Session>,
    /// Connections whose ssh we could not even start.
    spawn_errors: HashMap<u64, String>,
    /// When a dropped connection may be retried.
    retry_at: HashMap<u64, Instant>,
    active: Tab,
    form: Form,
    ssh_entries: Vec<SshHostEntry>,
    ssh_loaded: bool,
    font: termview::FontReport,
    /// Font metrics and the first connection both need a live egui pass.
    first_frame: bool,
    notice: Option<(String, Instant)>,
    /// Last known terminal grid, used when opening a new connection.
    grid: (u16, u16),
    /// Bring the active tab into view on the next frame.
    scroll_to_active: bool,
    /// The tab being dragged to a new place in the strip.
    drag: Option<TabDrag>,
    save_pending: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (cfg, warning) = config::load();
        let source = termview::install_fonts(&cc.egui_ctx, &cfg.font_path);
        set_theme(&cc.egui_ctx);
        // ⌘+ / ⌘− / ⌘0 size the terminal font (see `shortcuts`); egui's own
        // keyboard zoom would scale the whole window, tab bar included.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let active = cfg
            .last_selected
            .filter(|id| cfg.hosts.iter().any(|h| h.id == *id))
            .or_else(|| cfg.hosts.first().map(|h| h.id))
            .map_or(Tab::New, Tab::Host);

        let mut app = Self {
            cfg,
            sessions: HashMap::new(),
            spawn_errors: HashMap::new(),
            retry_at: HashMap::new(),
            active,
            form: Form::default(),
            ssh_entries: Vec::new(),
            ssh_loaded: false,
            font: termview::FontReport::unprobed(source),
            first_frame: true,
            notice: None,
            grid: (40, 120),
            scroll_to_active: true,
            drag: None,
            save_pending: false,
        };
        if let Some(w) = warning {
            app.notify(w);
        }
        app
    }

    fn first_pass(&mut self, ctx: &egui::Context) {
        if !self.first_frame {
            return;
        }
        self.first_frame = false;
        self.font = termview::probe_glyphs(ctx, std::mem::take(&mut self.font.source));
        if !self.font.has_box_drawing {
            self.notify(
                "This font has no box-drawing glyphs, so btop's panels will look ragged. \
                 Pick another font below."
                    .to_owned(),
            );
        }
        if let Tab::Host(id) = self.active {
            self.connect(id, ctx);
        }
    }

    fn notify(&mut self, text: String) {
        self.notice = Some((text, Instant::now()));
    }

    // ------------------------------------------------------------ connections

    fn connect(&mut self, id: u64, ctx: &egui::Context) {
        if self.sessions.contains_key(&id) {
            return;
        }
        let Some(host) = self.cfg.host(id).cloned() else {
            return;
        };
        let (rows, cols) = self.grid;
        match Session::spawn(&host, rows, cols, ctx.clone()) {
            Ok(s) => {
                self.spawn_errors.remove(&id);
                self.sessions.insert(id, s);
            }
            Err(e) => {
                self.spawn_errors.insert(id, e.to_string());
            }
        }
        self.retry_at.remove(&id);
    }

    fn reconnect(&mut self, id: u64, ctx: &egui::Context) {
        self.sessions.remove(&id);
        self.connect(id, ctx);
    }

    /// Opens a connection for a host that is not in the list yet.
    fn open(&mut self, host: Host, ctx: &egui::Context) {
        let id = host.id;
        self.cfg.hosts.push(host);
        self.cfg.last_selected = Some(id);
        self.save_pending = true;
        self.active = Tab::Host(id);
        self.connect(id, ctx);
    }

    /// Closes a tab: the connection goes, and so does the entry.
    fn close(&mut self, id: u64) {
        if self.drag.is_some_and(|d| d.id == id) {
            self.drag = None;
        }
        self.sessions.remove(&id);
        self.spawn_errors.remove(&id);
        self.retry_at.remove(&id);
        let position = self.cfg.hosts.iter().position(|h| h.id == id);
        self.cfg.hosts.retain(|h| h.id != id);
        if self.active == Tab::Host(id) {
            // Step to the tab that took its place, else the one before it.
            self.active = position
                .and_then(|p| {
                    self.cfg
                        .hosts
                        .get(p)
                        .or_else(|| self.cfg.hosts.get(p.wrapping_sub(1)))
                })
                .map_or(Tab::New, |h| Tab::Host(h.id));
            self.cfg.last_selected = match self.active {
                Tab::Host(id) => Some(id),
                Tab::New => None,
            };
        }
        self.save_pending = true;
    }

    fn select(&mut self, tab: Tab, ctx: &egui::Context) {
        self.active = tab;
        if let Tab::Host(id) = tab {
            self.cfg.last_selected = Some(id);
            self.save_pending = true;
            self.connect(id, ctx);
        }
    }

    fn status_of(&self, id: u64) -> Option<Status> {
        if let Some(e) = self.spawn_errors.get(&id) {
            return Some(Status::Failed(e.clone()));
        }
        self.sessions.get(&id).map(Session::status)
    }

    /// Retries dropped connections and drops background ones when asked to.
    fn tick(&mut self, ctx: &egui::Context) {
        let dead: Vec<u64> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.status().is_over())
            .map(|(id, _)| *id)
            .collect();
        self.retry_at.retain(|id, _| dead.contains(id));

        if self.cfg.auto_reconnect {
            let now = Instant::now();
            for id in dead {
                let due = *self.retry_at.entry(id).or_insert(now + RETRY_AFTER);
                if now >= due {
                    self.reconnect(id, ctx);
                }
            }
            if !self.retry_at.is_empty() {
                ctx.request_repaint_after(Duration::from_millis(400));
            }
        }

        if !self.cfg.keep_warm {
            let keep = match self.active {
                Tab::Host(id) => Some(id),
                Tab::New => None,
            };
            self.sessions.retain(|id, _| Some(*id) == keep);
        }
        let ids: Vec<u64> = self.cfg.hosts.iter().map(|h| h.id).collect();
        self.sessions.retain(|id, _| ids.contains(id));
    }
}

fn set_theme(ctx: &egui::Context) {
    // The app has one look; it never follows the system theme.
    ctx.set_theme(egui::ThemePreference::Dark);

    let mut v = egui::Visuals::dark();
    v.panel_fill = TERM_BG;
    v.window_fill = CHROME_BG;
    v.extreme_bg_color = Color32::from_gray(29);
    v.faint_bg_color = CHROME_BG;
    v.weak_text_color = Some(SUBTLE);
    v.window_corner_radius = CornerRadius::same(4);
    v.menu_corner_radius = CornerRadius::same(CONTROL_RADIUS);
    v.window_stroke = Stroke::new(1.0, LINE);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow::NONE;
    v.selection.bg_fill = Color32::from_gray(63);
    v.selection.stroke = Stroke::new(1.0, FOCUS);
    v.hyperlink_color = BRIGHT;

    let w = &mut v.widgets;
    for part in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        part.corner_radius = CornerRadius::same(CONTROL_RADIUS);
        part.expansion = 0.0;
    }
    w.noninteractive.bg_fill = TERM_BG;
    w.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);

    w.inactive.bg_fill = CONTROL_BG;
    w.inactive.weak_bg_fill = CONTROL_BG;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);

    w.hovered.bg_fill = CONTROL_HOVER;
    w.hovered.weak_bg_fill = CONTROL_HOVER;
    w.hovered.bg_stroke = Stroke::NONE;
    w.hovered.fg_stroke = Stroke::new(1.0, BRIGHT);

    w.active.bg_fill = CONTROL_ACTIVE;
    w.active.weak_bg_fill = CONTROL_ACTIVE;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.0, BRIGHT);

    w.open = w.hovered;
    ctx.set_visuals(v);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.window_margin = egui::Margin::same(12);
        style.spacing.interact_size.y = 30.0;
        style.spacing.icon_width = 15.0;
        style.spacing.icon_width_inner = 8.0;
        style.spacing.icon_spacing = 8.0;
        style.spacing.scroll.bar_width = 6.0;
        style.animation_time = 0.12;
        use egui::TextStyle;
        style.text_styles = [
            (TextStyle::Heading, FontId::new(22.0, termview::ui_medium())),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::new(11.5, termview::mono())),
        ]
        .into();
    });
}

/// A short gradient over the end of the tab strip, so a tab scrolled past the
/// edge fades out instead of being sliced in half.
fn edge_fade(painter: &egui::Painter, rect: Rect, solid_on_left: bool) {
    let (left, right) = if solid_on_left {
        (CHROME_BG, Color32::TRANSPARENT)
    } else {
        (Color32::TRANSPARENT, CHROME_BG)
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_tab(
    painter: &egui::Painter,
    response: &egui::Response,
    rect: Rect,
    selected: bool,
    corners: CornerRadius,
) {
    let hover = response.ctx.animate_bool(response.id, response.hovered());
    let fill = if response.has_focus() {
        CONTROL_ACTIVE
    } else if selected {
        CONTROL_BG.lerp_to_gamma(CONTROL_HOVER, hover)
    } else {
        CHROME_BG.lerp_to_gamma(CONTROL_HOVER, hover)
    };
    painter.rect_filled(rect, corners, fill);
}

/// Everything written in a tab sits on one baseline, a little below the
/// middle. A line box keeps room for accents and descenders that a machine
/// name rarely uses, so centring the box leaves the lowercase — which is most
/// of what there is to look at — sitting low.
fn tab_baseline(rect: Rect) -> f32 {
    // Half an x-height, which runs about 0.52 of the size in these faces.
    rect.center().y + 0.26 * TAB_FONT_SIZE
}

/// A laid-out line's baseline, measured from the top of the galley.
fn galley_baseline(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
        .unwrap_or_else(|| galley.size().y)
}

/// Where a tab's label sits inside it.
fn tab_label_pos(rect: Rect, galley: &egui::Galley) -> egui::Pos2 {
    egui::pos2(
        rect.left() + TAB_LABEL_INSET,
        tab_baseline(rect) - galley_baseline(galley),
    )
}

/// The tab's ⌘-number, tucked up against the × space beside the label and on
/// the same baseline, smaller though it is.
fn paint_tab_number(painter: &egui::Painter, rect: Rect, galley: std::sync::Arc<egui::Galley>) {
    let pos = egui::pos2(
        rect.right() - TAB_NUMBER_INSET - galley.size().x,
        tab_baseline(rect) - galley_baseline(&galley),
    );
    painter.galley(pos, galley, SUBTLE);
}

fn tab_number_font() -> FontId {
    FontId::new(11.0, termview::ui_medium())
}

/// The × on a hovered tab.
fn paint_tab_close(painter: &egui::Painter, rect: Rect, over: bool) {
    if over {
        painter.rect_filled(rect, CONTROL_RADIUS, CONTROL_ACTIVE);
    }
    let c = rect.center();
    let r = 3.5;
    let stroke = Stroke::new(1.2, if over { BRIGHT } else { MUTED });
    painter.line_segment(
        [egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(c.x - r, c.y + r), egui::pos2(c.x + r, c.y - r)],
        stroke,
    );
}

/// Scrolls the strip when a tab is carried against either end, so the order
/// can be changed past what fits on screen.
fn carry_into_view(ui: &egui::Ui, center: f32) {
    const EDGE: f32 = 28.0;
    const SPEED: f32 = 700.0;
    let view = ui.clip_rect();
    let past = if center < view.left() + EDGE {
        (view.left() + EDGE - center).min(EDGE)
    } else if center > view.right() - EDGE {
        -((center - (view.right() - EDGE)).min(EDGE))
    } else {
        return;
    };
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    ui.scroll_with_delta_animation(
        Vec2::new(past / EDGE * SPEED * dt, 0.0),
        egui::style::ScrollAnimation::none(),
    );
}

fn new_tab_corners(zoom_factor: f32, fullscreen: bool) -> CornerRadius {
    let radius = if fullscreen {
        NEW_TAB_CORNER_RADIUS
    } else {
        platform_new_tab_corner_radius(zoom_factor).unwrap_or(NEW_TAB_CORNER_RADIUS)
    };
    CornerRadius {
        ne: radius,
        ..CornerRadius::same(CONTROL_RADIUS)
    }
}

#[cfg(target_os = "macos")]
fn platform_new_tab_corner_radius(zoom_factor: f32) -> Option<u8> {
    // Approximate the outer corner of our titlebar-only window in native points.
    static WINDOW_RADIUS: std::sync::LazyLock<Option<f32>> = std::sync::LazyLock::new(|| {
        let version = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
        match version.majorVersion {
            11..=15 => Some(10.0),
            26 => Some(18.0),
            _ => None,
        }
    });
    let radius = (*WINDOW_RADIUS)? / zoom_factor - BAR_INSET;
    Some(
        radius
            .round()
            .clamp(f32::from(CONTROL_RADIUS), TAB_HEIGHT / 2.0) as u8,
    )
}

#[cfg(target_os = "windows")]
fn platform_new_tab_corner_radius(_zoom_factor: f32) -> Option<u8> {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

    static RADIUS: std::sync::LazyLock<Option<u8>> = std::sync::LazyLock::new(|| {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: version is a writable OSVERSIONINFOW with its size initialized.
        let status = unsafe { RtlGetVersion(&mut version) };
        match (status, version.dwMajorVersion, version.dwBuildNumber) {
            (0, 10, 22000..) => Some(8),
            (0, 10, 10240..=21999) => Some(CONTROL_RADIUS),
            _ => None,
        }
    });
    *RADIUS
}

#[cfg(target_os = "linux")]
fn platform_new_tab_corner_radius(_zoom_factor: f32) -> Option<u8> {
    static RADIUS: std::sync::LazyLock<Option<u8>> = std::sync::LazyLock::new(|| {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
        if !desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("ubuntu"))
        {
            return None;
        }
        let release = std::fs::read_to_string("/etc/os-release")
            .or_else(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    std::fs::read_to_string("/usr/lib/os-release")
                } else {
                    Err(err)
                }
            })
            .ok()?;
        let id = release
            .lines()
            .rev()
            .find_map(|line| line.trim().strip_prefix("ID="))?;
        matches!(id.trim(), "ubuntu" | "\"ubuntu\"" | "'ubuntu'").then_some(6)
    });
    *RADIUS
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn platform_new_tab_corner_radius(_zoom_factor: f32) -> Option<u8> {
    None
}

/// Where a carried tab belongs: after every other tab whose centre it has
/// been dragged past. Taken on the slots as they stand, so the answer is the
/// index the tab lands on once it is lifted out of its own slot.
fn reorder_index(id: u64, center: f32, centers: &[(u64, f32)]) -> usize {
    centers
        .iter()
        .filter(|(other, x)| *other != id && *x < center)
        .count()
}

/// One stop along the bar from `here`, round the ends.
fn step_index(here: usize, delta: isize, stops: usize) -> usize {
    if stops == 0 {
        return 0;
    }
    (here as isize + delta).rem_euclid(stops as isize) as usize
}

/// White while btop is streaming, dimmed when it is not.
fn tab_label_color(status: Option<&Status>) -> Color32 {
    if matches!(status, Some(Status::Live)) {
        BRIGHT
    } else {
        SUBTLE
    }
}

/// macOS moves the window whenever the pointer drags inside the title bar,
/// and our tab bar sits in it: a dragged tab would take the whole window with
/// it. So the window is only left movable over the stretch of bar meant as a
/// grab area, where the drag is started by hand anyway.
#[cfg(target_os = "macos")]
fn set_window_movable(frame: &eframe::Frame, movable: bool) {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    // SAFETY: eframe draws on the main thread, and the window handle keeps the
    // view alive for as long as it is borrowed here.
    let view = unsafe { appkit.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    if let Some(window) = view.window() {
        // Only on a change: this runs every frame.
        if window.isMovable() != movable {
            window.setMovable(movable);
        }
    }
}

#[cfg(target_os = "macos")]
fn position_window_controls(ctx: &egui::Context, frame: &eframe::Frame) -> f32 {
    use raw_window_handle::HasWindowHandle as _;

    frame.set_traffic_lights_position(ctx, egui::Rangef::new(0.0, BAR_HEIGHT), 12.0);
    let native_width = frame
        .window_handle()
        .ok()
        .and_then(|handle| eframe::WindowChromeMetrics::from_window_handle(&handle.as_raw()))
        .map_or(80.0, |metrics| metrics.traffic_lights_size.x);
    // Leave room for the macOS sharing indicator when it replaces the buttons.
    native_width.max(80.0) / ctx.zoom_factor()
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        self.sessions.clear();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.first_pass(&ctx);
        self.tick(&ctx);
        self.shortcuts(&ctx);
        self.tab_bar(ui, frame);
        self.page(ui);

        if self.save_pending {
            self.save_pending = false;
            if let Err(e) = config::save(&self.cfg) {
                self.notify(format!("Could not save the connection list: {e}"));
            }
        }
    }
}

impl App {
    fn shortcuts(&mut self, ctx: &egui::Context) {
        let (bigger, smaller, reset, new_tab, close_tab, step, pick) = ctx.input(|i| {
            let c = i.modifiers.command;
            let step = match (
                c && i.key_pressed(egui::Key::ArrowLeft),
                c && i.key_pressed(egui::Key::ArrowRight),
            ) {
                (true, false) => -1,
                (false, true) => 1,
                _ => 0,
            };
            let pick = c
                .then(|| TAB_NUMBER_KEYS.iter().position(|k| i.key_pressed(*k)))
                .flatten();
            (
                c && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                c && i.key_pressed(egui::Key::Minus),
                c && i.key_pressed(egui::Key::Num0),
                c && i.key_pressed(egui::Key::T),
                c && i.key_pressed(egui::Key::W),
                step,
                pick,
            )
        });
        let before = self.cfg.font_size;
        if bigger {
            self.cfg.font_size = (self.cfg.font_size + 1.0).min(32.0);
        }
        if smaller {
            self.cfg.font_size = (self.cfg.font_size - 1.0).max(8.0);
        }
        if reset {
            self.cfg.font_size = 13.0;
        }
        if self.cfg.font_size != before {
            self.save_pending = true;
        }
        if new_tab {
            self.active = Tab::New;
        }
        if close_tab {
            if let Tab::Host(id) = self.active {
                self.close(id);
            }
        }
        if let Some(index) = pick {
            if let Some(host) = self.cfg.hosts.get(index) {
                let tab = Tab::Host(host.id);
                self.select(tab, ctx);
                self.scroll_to_active = true;
            }
        }
        // ⌘← and ⌘→ belong to the caret while a field is being typed in.
        if step != 0 && !ctx.text_edit_focused() {
            self.step_tab(step, ctx);
        }
    }

    /// ⌘← / ⌘→: one tab along the bar and round the ends. The empty tab is
    /// one of the stops, because it is one of the tabs.
    fn step_tab(&mut self, delta: isize, ctx: &egui::Context) {
        let stops = self.cfg.hosts.len() + 1;
        let here = match self.active {
            Tab::Host(id) => self
                .cfg
                .hosts
                .iter()
                .position(|h| h.id == id)
                .unwrap_or(stops - 1),
            // The empty tab is pinned to the right, so it is the last stop.
            Tab::New => stops - 1,
        };
        let next = step_index(here, delta, stops);
        let tab = self
            .cfg
            .hosts
            .get(next)
            .map_or(Tab::New, |h| Tab::Host(h.id));
        self.select(tab, ctx);
        self.scroll_to_active = true;
    }

    // --------------------------------------------------------------- tab bar

    /// A scrolling row of connections with the new tab pinned to the right.
    fn tab_bar(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let fullscreen = ui.input(|input| input.viewport().fullscreen == Some(true));
        let integrated_title_bar = cfg!(target_os = "macos") && !fullscreen;
        #[cfg(target_os = "macos")]
        let controls_width = if integrated_title_bar {
            position_window_controls(ui.ctx(), frame)
        } else {
            0.0
        };
        #[cfg(not(target_os = "macos"))]
        let controls_width = 0.0;

        egui::Panel::top("tabs")
            .exact_size(BAR_HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::default().fill(CHROME_BG))
            .show(ui, |ui| {
                let bar = Rect::from_min_size(
                    ui.available_rect_before_wrap().min,
                    Vec2::new(ui.available_width(), BAR_HEIGHT),
                );
                let row = bar.shrink2(egui::vec2(BAR_INSET, (BAR_HEIGHT - TAB_HEIGHT) / 2.0));
                let plus = Rect::from_min_size(
                    egui::pos2(row.right() - TAB_HEIGHT, row.top()),
                    Vec2::splat(TAB_HEIGHT),
                );
                // Leave a grab area even when the tabs overflow.
                let drag_width = if integrated_title_bar { 28.0 } else { 0.0 };
                let drag_right = plus.left() - BAR_INSET;
                let strip = Rect::from_min_max(
                    row.min + Vec2::new(controls_width, 0.0),
                    egui::pos2(drag_right - drag_width, row.bottom()),
                );
                let painter = ui.painter_at(bar);

                let mut select: Option<Tab> = None;
                let mut close: Option<u64> = None;
                // Where the tab being carried has got to, which is not where
                // its slot is.
                let mut carried: Option<(f32, f32)> = None;

                let content = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(strip)
                            .layout(egui::Layout::left_to_right(egui::Align::Min)),
                        |ui| {
                            egui::ScrollArea::horizontal()
                                .id_salt("tabstrip")
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .show(ui, |ui| {
                                    self.tabs(ui, &mut select, &mut close, &mut carried)
                                })
                                .inner
                        },
                    )
                    .inner;

                // Painted over the tabs, so whichever end runs off dissolves
                // into the bar instead of ending on a cut-off tab. A tab
                // carried against an end runs off it in just the same way.
                let past_left = |(left, _): (f32, f32)| left < strip.left() - 0.5;
                let past_right = |(_, right): (f32, f32)| right > strip.right() + 0.5;
                if content.is_some_and(past_left) || carried.is_some_and(past_left) {
                    let fade = 30.0_f32.min(strip.width() / 3.0);
                    edge_fade(
                        &painter,
                        Rect::from_min_size(strip.min, Vec2::new(fade, TAB_HEIGHT)),
                        true,
                    );
                }
                if content.is_some_and(past_right) || carried.is_some_and(past_right) {
                    let fade = 16.0_f32.min(strip.width() / 3.0);
                    edge_fade(
                        &painter,
                        Rect::from_min_size(
                            egui::pos2(strip.right() - fade, strip.top()),
                            Vec2::new(fade, TAB_HEIGHT),
                        ),
                        false,
                    );
                }

                let response = ui.interact(plus, ui.scope_id().with("tab_new"), Sense::click());
                let selected = self.active == Tab::New;
                paint_tab(
                    &painter,
                    &response,
                    plus,
                    selected,
                    new_tab_corners(ui.ctx().zoom_factor(), fullscreen),
                );
                let c = plus.center();
                let stroke = Stroke::new(
                    1.4,
                    if selected || response.hovered() {
                        BRIGHT
                    } else {
                        MUTED
                    },
                );
                painter.line_segment(
                    [egui::pos2(c.x - 5.0, c.y), egui::pos2(c.x + 5.0, c.y)],
                    stroke,
                );
                painter.line_segment(
                    [egui::pos2(c.x, c.y - 5.0), egui::pos2(c.x, c.y + 5.0)],
                    stroke,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Tab, true, selected, "New connection")
                });
                if response.clicked() {
                    select = Some(Tab::New);
                }
                response.on_hover_text("New connection  ⌘T");

                if integrated_title_bar {
                    let drag_left = content.map_or(strip.left(), |(_, last)| {
                        last.clamp(strip.left(), strip.right())
                    });
                    let drag_rect = Rect::from_min_max(
                        egui::pos2(drag_left, bar.top()),
                        egui::pos2(drag_right, bar.bottom()),
                    );
                    // The rest of the bar belongs to the tabs, so the window
                    // stays put while one of them is picked up.
                    #[cfg(target_os = "macos")]
                    set_window_movable(
                        frame,
                        self.drag.is_none()
                            && ui
                                .input(|i| i.pointer.latest_pos())
                                .is_none_or(|p| !bar.contains(p) || drag_rect.contains(p)),
                    );
                    let drag = ui.interact(
                        drag_rect,
                        ui.scope_id().with("window_drag"),
                        Sense::CLICK | Sense::DRAG,
                    );
                    if drag.double_clicked() {
                        if let Some(window) = frame.winit_window() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(
                                !window.is_maximized(),
                            ));
                        }
                    } else if drag.drag_started_by(egui::PointerButton::Primary) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                } else {
                    // Fullscreen: there is no title bar to take the drag.
                    #[cfg(target_os = "macos")]
                    set_window_movable(frame, true);
                }

                painter.hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, LINE));

                let ctx = ui.ctx().clone();
                if let Some(id) = close {
                    self.close(id);
                }
                if let Some(tab) = select {
                    self.select(tab, &ctx);
                    self.scroll_to_active = true;
                }
            });
    }

    /// Paints the connection tabs. Returns the span the tabs occupy on screen,
    /// which tells the caller whether the strip runs past either edge.
    fn tabs(
        &mut self,
        ui: &mut egui::Ui,
        select: &mut Option<Tab>,
        close: &mut Option<u64>,
        carried_span: &mut Option<(f32, f32)>,
    ) -> Option<(f32, f32)> {
        ui.spacing_mut().item_spacing.x = 4.0;
        let font = FontId::new(TAB_FONT_SIZE, termview::ui_medium());
        let painter = ui.painter().clone();
        let mut content: Option<(f32, f32)> = None;

        let drag = self.drag;
        let pointer = ui.ctx().pointer_interact_pos().map(|p| p.x);
        // A dragged tab is drawn under the pointer instead of in its slot.
        let carried_left = drag.zip(pointer).map(|(d, x)| x - d.grab);
        let mut carried: Option<Carried> = None;
        let mut start_drag: Option<TabDrag> = None;
        let mut stop_drag = false;
        // The slots in the order they stand, which is what a carried tab is
        // slotted back into once it has passed one of their centres.
        let mut centers: Vec<(u64, f32)> = Vec::with_capacity(self.cfg.hosts.len());
        // ⌘ held: every tab it can reach says which number reaches it,
        // written the way a menu would — ⌘1 — where the font has the symbol.
        let numbered = ui.input(|i| i.modifiers.command);
        let prefix = if numbered && ui.fonts_mut(|f| f.has_glyph(&tab_number_font(), '⌘')) {
            "⌘"
        } else {
            ""
        };
        // The widest of them decides what the labels give up while ⌘ is down,
        // so no label reflows as the numbers change.
        let number_space = if numbered {
            ui.fonts_mut(|f| {
                f.layout_no_wrap(format!("{prefix}9"), tab_number_font(), Color32::WHITE)
            })
            .size()
            .x + TAB_NUMBER_GAP
        } else {
            0.0
        };

        for (index, host) in self.cfg.hosts.iter().enumerate() {
            let number = (numbered && index < TAB_NUMBER_KEYS.len()).then(|| {
                let text = format!("{prefix}{}", index + 1);
                ui.fonts_mut(|f| f.layout_no_wrap(text, tab_number_font(), SUBTLE))
            });
            let name = host.display();
            let natural = ui
                .fonts_mut(|f| f.layout_no_wrap(name.into(), font.clone(), Color32::WHITE))
                .size()
                .x;
            let width = (natural + TAB_LABEL_INSET + TAB_CLOSE_SPACE).clamp(100.0, 240.0);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, TAB_HEIGHT), Sense::click_and_drag());
            content = Some(match content {
                Some((left, _)) => (left, rect.right()),
                None => (rect.left(), rect.right()),
            });
            centers.push((host.id, rect.center().x));
            let selected = self.active == Tab::Host(host.id);
            let carrying = drag.is_some_and(|d| d.id == host.id);
            // A drag holds the pointer, so nothing lights up underneath it.
            let hovered = response.hovered() && drag.is_none();

            // Reserve space for the × so the label stays put on hover.
            let color = tab_label_color(self.status_of(host.id).as_ref());
            let mut job =
                egui::text::LayoutJob::simple_singleline(name.into(), font.clone(), color);
            let taken = if number.is_some() { number_space } else { 0.0 };
            job.wrap.max_width = rect.width() - TAB_LABEL_INSET - TAB_CLOSE_SPACE - taken;
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            job.wrap.overflow_character = Some('…');
            let galley = ui.fonts_mut(|f| f.layout_job(job));

            let close_rect = Rect::from_center_size(
                egui::pos2(rect.right() - 16.0, rect.center().y),
                Vec2::splat(20.0),
            );
            let over_close = hovered && ui.rect_contains_pointer(close_rect);

            if carrying {
                let left = carried_left.unwrap_or(rect.left());
                carried = Some(Carried {
                    rect: Rect::from_min_size(egui::pos2(left, rect.top()), rect.size()),
                    response: response.clone(),
                    selected,
                    galley,
                    color,
                    number,
                });
            } else {
                paint_tab(&painter, &response, rect, selected, CONTROL_RADIUS.into());
                painter.galley(tab_label_pos(rect, &galley), galley, color);
                if let Some(number) = number {
                    paint_tab_number(&painter, rect, number);
                }
                if hovered {
                    paint_tab_close(&painter, close_rect, over_close);
                }
                if selected && std::mem::take(&mut self.scroll_to_active) {
                    response.scroll_to_me(None);
                }
            }

            // Picking a tab up does not select it: selecting opens a
            // connection, which is not what rearranging asks for.
            if !over_close && response.drag_started_by(egui::PointerButton::Primary) {
                if let Some(x) = pointer {
                    start_drag = Some(TabDrag {
                        id: host.id,
                        grab: x - rect.left(),
                    });
                }
            }
            if carrying && response.drag_stopped() {
                stop_drag = true;
            }

            if response.clicked() {
                if over_close {
                    *close = Some(host.id);
                } else {
                    *select = Some(Tab::Host(host.id));
                }
            }
            response
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, name));
            if drag.is_none() {
                if over_close {
                    response.on_hover_text(format!("Close {name}"));
                } else {
                    response.on_hover_text(self.tab_tooltip(host));
                }
            }
        }

        if let (Some(d), Some(carried)) = (drag, &carried) {
            *carried_span = Some((carried.rect.left(), carried.rect.right()));
            let center = carried.rect.center().x;
            self.reorder(d.id, center, &centers);
            carry_into_view(ui, center);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            ui.ctx().request_repaint();
        }
        if let Some(carried) = carried {
            paint_tab(
                &painter,
                &carried.response,
                carried.rect,
                carried.selected,
                CONTROL_RADIUS.into(),
            );
            let pos = tab_label_pos(carried.rect, &carried.galley);
            painter.galley(pos, carried.galley, carried.color);
            if let Some(number) = carried.number {
                paint_tab_number(&painter, carried.rect, number);
            }
        }

        if let Some(d) = start_drag {
            self.drag = Some(d);
        } else if stop_drag || (drag.is_some() && !ui.input(|i| i.pointer.any_down())) {
            // Dropped: the order it was left in is the one to keep.
            self.drag = None;
            self.save_pending = true;
        }

        content
    }

    /// Slots a carried tab in by where it has been dragged to.
    fn reorder(&mut self, id: u64, center: f32, centers: &[(u64, f32)]) {
        let Some(from) = self.cfg.hosts.iter().position(|h| h.id == id) else {
            return;
        };
        let target = reorder_index(id, center, centers);
        if from != target {
            let host = self.cfg.hosts.remove(from);
            self.cfg.hosts.insert(target, host);
        }
    }

    fn tab_tooltip(&self, host: &Host) -> String {
        let mut text = host.location();
        match self.status_of(host.id) {
            Some(Status::Live) => {
                if let Some(s) = self.sessions.get(&host.id) {
                    text.push_str(&format!(
                        "\nlive {}×{}, up {}",
                        s.cols,
                        s.rows,
                        short_duration(s.started.elapsed())
                    ));
                }
            }
            Some(Status::Connecting) => text.push_str("\nconnecting"),
            Some(s) => {
                text.push('\n');
                text.push_str(s.message());
            }
            None => text.push_str("\noffline"),
        }
        if let Some(s) = self.sessions.get(&host.id) {
            text.push('\n');
            text.push_str(&s.command);
        }
        text
    }

    // ------------------------------------------------------------------ page

    fn page(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::default().fill(TERM_BG);
        egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match self.active {
                Tab::New => self.new_page(ui),
                Tab::Host(id) => self.terminal(ui, id),
            });
    }

    fn terminal(&mut self, ui: &mut egui::Ui, id: u64) {
        let ctx = ui.ctx().clone();
        let status = self.status_of(id);

        if !self.sessions.contains_key(&id) {
            let text = match &status {
                Some(Status::Failed(e)) => e.clone(),
                _ => "Not connected".to_owned(),
            };
            centered(ui, |ui| {
                ui.label(RichText::new(text).color(MUTED));
                ui.add_space(8.0);
                if primary_button(ui, "Connect").clicked() {
                    self.connect(id, &ctx);
                }
            });
            return;
        }

        let viewport = ui.available_rect_before_wrap();
        let margin = 6.0;
        let cell = termview::cell_size(&ctx, self.cfg.font_size);
        let avail = ui.available_size() - Vec2::splat(margin * 2.0);
        let cols = ((avail.x / cell.x).floor() as i64).clamp(40, 600) as u16;
        let rows = ((avail.y / cell.y).floor() as i64).clamp(10, 400) as u16;
        self.grid = (rows, cols);
        if let Some(s) = self.sessions.get_mut(&id) {
            s.resize(rows, cols);
        }

        let style = TermStyle {
            fg: TERM_FG,
            bg: TERM_BG,
            font_size: self.cfg.font_size,
        };

        let Some(session) = self.sessions.get(&id) else {
            return;
        };
        let parser = session.parser.clone();
        let Ok(guard) = parser.lock() else {
            return;
        };
        let screen = guard.screen();
        let application_cursor = screen.application_cursor();

        // The grid is a whole number of cells, so it rarely fills the space
        // exactly. Split the remainder evenly on both sides of each axis
        // instead of leaving it all at the right and bottom, snapped to whole
        // physical pixels so box-drawing stays crisp.
        let ppp = ctx.pixels_per_point().max(0.5);
        let grid = Vec2::new(f32::from(cols) * cell.x, f32::from(rows) * cell.y);
        let pad =
            |avail: f32, used: f32| margin + ((avail - used).max(0.0) / 2.0 * ppp).floor() / ppp;
        let (pad_x, pad_y) = (pad(avail.x, grid.x), pad(avail.y, grid.y));

        ui.add_space(pad_y);
        let response = ui
            .horizontal(|ui| {
                ui.add_space(pad_x);
                termview::draw(ui, screen, cell, &style)
            })
            .inner;

        // Input, while nothing else has the keyboard.
        let mut outgoing: Vec<u8> = Vec::new();
        if self.cfg.forward_input && ctx.memory(|m| m.focused()).is_none() {
            let events = ui.input(|i| i.events.clone());
            outgoing.extend(input::keyboard_bytes(&events, application_cursor));

            let at = |pos: egui::Pos2| {
                let col = ((pos.x - response.rect.left()) / cell.x).floor().max(0.0) as u16;
                let row = ((pos.y - response.rect.top()) / cell.y).floor().max(0.0) as u16;
                (col.min(cols - 1), row.min(rows - 1))
            };
            if response.clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    let (c, r) = at(pos);
                    for ev in [input::MouseEvent::Press, input::MouseEvent::Release] {
                        if let Some(b) = input::mouse_bytes(screen, ev, c, r) {
                            outgoing.extend(b);
                        }
                    }
                }
            }
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll.abs() > 0.5 {
                    if let Some(pos) = response.hover_pos() {
                        let (c, r) = at(pos);
                        let ev = if scroll > 0.0 {
                            input::MouseEvent::WheelUp
                        } else {
                            input::MouseEvent::WheelDown
                        };
                        if let Some(b) = input::mouse_bytes(screen, ev, c, r) {
                            outgoing.extend(b);
                        }
                    }
                }
            }
        }
        drop(guard);

        if !outgoing.is_empty() {
            if let Some(s) = self.sessions.get_mut(&id) {
                s.send(&outgoing);
            }
        }

        if let Some(s) = status.filter(Status::is_over) {
            let bar = Rect::from_min_size(
                egui::pos2(viewport.left(), viewport.bottom() - 40.0),
                Vec2::new(viewport.width(), 40.0),
            );
            ui.painter().rect_filled(bar, 0, CHROME_BG);
            ui.painter()
                .hline(bar.x_range(), bar.top() + 0.5, Stroke::new(1.0, LINE));

            let content = bar.shrink2(egui::vec2(12.0, 6.0));
            let mut actions = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("connection_actions", id))
                    .max_rect(content)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            actions.spacing_mut().interact_size.y = content.height();
            actions.spacing_mut().button_padding.y = 4.0;
            let reconnect = actions.button("Reconnect");
            let message_rect = Rect::from_min_max(
                content.min,
                egui::pos2(reconnect.rect.left() - 12.0, content.bottom()),
            );
            let message = if self.cfg.auto_reconnect {
                format!("{} - Retrying", s.message())
            } else {
                s.message().to_owned()
            };
            ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("connection_status", id))
                    .max_rect(message_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            )
            .add(egui::Label::new(RichText::new(&message).small().color(FAILED)).truncate())
            .on_hover_text(message);
            if reconnect.clicked() {
                self.reconnect(id, &ctx);
            }
        }
    }
}

/// `1m 20s`, for connection uptime.
fn short_duration(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, (secs % 3600) / 60),
    }
}

fn centered(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(ui.available_height() * 0.36);
    ui.vertical_centered(contents);
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 20.0;
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = TEXT;
        widgets.hovered.weak_bg_fill = BRIGHT;
        widgets.active.weak_bg_fill = Color32::from_gray(191);
        ui.add(
            egui::Button::new(
                RichText::new(label)
                    .family(termview::ui_medium())
                    .color(CHROME_BG),
            )
            .min_size(Vec2::new(0.0, 32.0)),
        )
    })
    .inner
}

// --------------------------------------------------------------- empty tab

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(16.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new(title)
            .size(16.0)
            .family(termview::ui_medium())
            .color(BRIGHT),
    );
    ui.add_space(4.0);
}

fn form_grid(id: &str) -> egui::Grid {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(FIELD_LABEL_WIDTH)
        .spacing([FIELD_GAP, 8.0])
}

fn text_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    width: f32,
    hint: &'static str,
) -> egui::Response {
    let label = ui.label(RichText::new(label).color(MUTED));
    let response = ui
        .add(
            egui::TextEdit::singleline(value)
                .desired_width(width)
                .hint_text(hint),
        )
        .labelled_by(label.id);
    ui.end_row();
    response
}

fn checkbox_group(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 23.0;
        ui.spacing_mut().item_spacing.y = 2.0;
        contents(ui);
    });
}

impl App {
    /// The empty tab. Connections are made here, and this is also where the
    /// options and settings live — an open connection is never edited.
    fn new_page(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = (ui.available_width() - 48.0).clamp(0.0, PAGE_WIDTH);
                let x = (ui.available_width() - width) / 2.0;
                let rect = Rect::from_min_size(
                    ui.cursor().min + Vec2::new(x, 0.0),
                    Vec2::new(width, ui.available_height()),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    ui.set_width(width);
                    self.new_page_body(ui);
                });
            });
    }

    fn new_page_body(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(28.0);

        let notice = self
            .notice
            .clone()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(40));
        if let Some((text, _)) = &notice {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(text).small().color(MUTED));
                if ui.button("Dismiss").clicked() {
                    self.notice = None;
                }
            });
            ui.add_space(10.0);
        }

        ui.heading(RichText::new("New connection").color(BRIGHT));
        ui.add_space(12.0);
        let field_width = ui.available_width() - FIELD_LABEL_WIDTH - FIELD_GAP;
        let mut submit = false;
        checkbox_group(ui, |ui| {
            ui.checkbox(&mut self.form.host.local, "Show this machine")
                .on_hover_text("Runs btop here, with no ssh and no hostname.");
        });
        // Read once: the ssh fields are hidden for the rest of this frame.
        let local = self.form.host.local;
        ui.add_space(8.0);
        if local {
            // There is nothing to connect to and nothing to name: the tab is
            // this machine. Say so, rather than offering empty fields.
            ui.label(
                RichText::new(format!("The tab is called {}.", config::machine_name()))
                    .color(MUTED),
            );
        } else {
            form_grid("connection").show(ui, |ui| {
                let host = text_field(
                    ui,
                    "Host",
                    &mut self.form.host.target,
                    field_width,
                    "Hostname, IP address, or SSH alias",
                );
                submit |= host.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                text_field(
                    ui,
                    "Tab name",
                    &mut self.form.host.label,
                    field_width,
                    "Optional",
                );
                text_field(
                    ui,
                    "User",
                    &mut self.form.host.user,
                    field_width,
                    "Uses SSH config when blank",
                );
                text_field(ui, "Port", &mut self.form.port, 90.0, "22");
            });
        }

        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new("Advanced options").family(termview::ui_medium()))
            .default_open(self.form.advanced)
            .show_unindented(ui, |ui| {
                ui.add_space(6.0);
                form_grid("connection_advanced").show(ui, |ui| {
                    if !local {
                        text_field(
                            ui,
                            "Identity file",
                            &mut self.form.host.identity_file,
                            field_width,
                            "~/.ssh/id_ed25519",
                        );
                        text_field(
                            ui,
                            "Jump host",
                            &mut self.form.host.jump_host,
                            field_width,
                            "bastion.example.com",
                        );
                    }
                    text_field(
                        ui,
                        if local { "Command" } else { "Remote command" },
                        &mut self.form.host.btop_command,
                        field_width,
                        "btop",
                    );
                    text_field(ui, "Preset", &mut self.form.preset, 90.0, "0–9");
                    text_field(ui, "Update rate", &mut self.form.update_ms, 90.0, "ms");
                    if !local {
                        text_field(
                            ui,
                            "Extra SSH args",
                            &mut self.form.host.extra_ssh_args,
                            field_width,
                            "-o ProxyCommand=…",
                        );
                    }
                });
                ui.add_space(6.0);
                checkbox_group(ui, |ui| {
                    if !local || !cfg!(windows) {
                        ui.checkbox(&mut self.form.host.login_shell, "Start from a login shell")
                            .on_hover_text(if local {
                                "Loads your shell profile so btop is on PATH when the app is opened from the desktop."
                            } else {
                                "Loads the remote shell profile so btop can be found on its PATH."
                            });
                    }
                    ui.checkbox(&mut self.form.host.force_utf, "Force UTF-8 (--force-utf)");
                    ui.checkbox(&mut self.form.host.tty_mode, "Use block graphs and 16 colours (--tty)");
                    ui.checkbox(&mut self.form.host.low_color, "Use 256 colours (--low-color)");
                });
            });

        if local || !self.form.host.target.trim().is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(self.form.host.command_preview())
                    .monospace()
                    .color(MUTED),
            );
        }
        if !self.form.error.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(&self.form.error).small().color(FAILED));
        }
        ui.add_space(8.0);
        if primary_button(ui, "Connect").clicked() || submit {
            if let Some(mut host) = self.form.collect() {
                host.id = self.cfg.take_id();
                self.form = Form::default();
                self.open(host, &ctx);
                self.scroll_to_active = true;
                return;
            }
        }

        // ------------------------------------------------------- ssh config
        if !self.ssh_loaded {
            self.ssh_entries = config::read_ssh_config();
            self.ssh_loaded = true;
        }
        if !self.ssh_entries.is_empty() {
            section(ui, "SSH hosts");
            let open: Vec<String> = self
                .cfg
                .hosts
                .iter()
                .map(|h| h.target.to_ascii_lowercase())
                .collect();
            let mut chosen: Option<SshHostEntry> = None;
            ui.horizontal_wrapped(|ui| {
                for entry in &self.ssh_entries {
                    let already = open.contains(&entry.alias.to_ascii_lowercase());
                    let button = egui::Button::new(&entry.alias)
                        .truncate()
                        .frame_when_inactive(!already);
                    let detail = entry.detail();
                    let hint = if already {
                        format!("{} is already open", entry.alias)
                    } else if detail.is_empty() {
                        format!("Connect to {}", entry.alias)
                    } else {
                        format!("{}\n{detail}", entry.alias)
                    };
                    let response = ui.add_enabled(!already, button);
                    let response = if already {
                        response.on_disabled_hover_text(hint)
                    } else {
                        response.on_hover_text(hint)
                    };
                    if response.clicked() {
                        chosen = Some(entry.clone());
                    }
                }
            });
            if let Some(entry) = chosen {
                let host = Host {
                    id: self.cfg.take_id(),
                    label: entry.alias.clone(),
                    target: entry.alias,
                    ..Host::default()
                };
                self.open(host, &ctx);
                self.scroll_to_active = true;
                return;
            }
        }

        // ---------------------------------------------------------- settings
        section(ui, "Settings");
        let mut changed = false;
        checkbox_group(ui, |ui| {
            changed |= ui
                .checkbox(&mut self.cfg.auto_reconnect, "Reconnect automatically")
                .changed();
            changed |= ui
                .checkbox(&mut self.cfg.keep_warm, "Keep background connections open")
                .changed();
            changed |= ui
                .checkbox(&mut self.cfg.forward_input, "Send keys and clicks to btop")
                .changed();
        });

        ui.add_space(12.0);
        let mut refont = false;
        form_grid("font").show(ui, |ui| {
            let label = ui.label(RichText::new("Font size").color(MUTED));
            ui.horizontal(|ui| {
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.cfg.font_size)
                            .range(8.0..=28.0)
                            .speed(0.2)
                            .fixed_decimals(0)
                            .suffix(" pt"),
                    )
                    .labelled_by(label.id)
                    .changed();
                ui.label(RichText::new("⌘+ / ⌘− / ⌘0").small().color(SUBTLE));
            });
            ui.end_row();

            let label = ui.label(RichText::new("Font file").color(MUTED));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.cfg.font_path)
                        .desired_width(field_width - 76.0)
                        .hint_text("Automatic when blank"),
                )
                .labelled_by(label.id);
                if ui
                    .add(egui::Button::new("Apply").min_size(egui::vec2(68.0, 0.0)))
                    .clicked()
                {
                    refont = true;
                    changed = true;
                }
            });
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&self.font.source).monospace().color(SUBTLE));
            let (coverage, color) = if self.font.has_box_drawing {
                ("Box drawing supported", SUBTLE)
            } else {
                ("Box drawing unavailable", FAILED)
            };
            ui.label(RichText::new(coverage).small().color(color));
        });

        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(config::config_path().display().to_string())
                    .monospace()
                    .color(SUBTLE),
            );
            #[cfg(target_os = "macos")]
            if ui
                .add(egui::Button::new("Reveal").frame_when_inactive(false))
                .clicked()
            {
                let _ = std::process::Command::new("open")
                    .arg("-R")
                    .arg(config::config_path())
                    .spawn();
            }
        });
        ui.add_space(26.0);

        if refont {
            let source = termview::install_fonts(&ctx, &self.cfg.font_path);
            self.font = termview::probe_glyphs(&ctx, source);
        }
        if changed {
            self.save_pending = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Form, Host, parse_opt, reorder_index, short_duration, step_index};

    /// Three tabs of unequal width, laid out left to right.
    const SLOTS: [(u64, f32); 3] = [(1, 50.0), (2, 160.0), (3, 240.0)];

    #[test]
    fn a_tab_left_where_it_was_keeps_its_place() {
        assert_eq!(reorder_index(1, 50.0, &SLOTS), 0);
        assert_eq!(reorder_index(2, 160.0, &SLOTS), 1);
        assert_eq!(reorder_index(3, 240.0, &SLOTS), 2);
    }

    #[test]
    fn a_tab_moves_once_it_passes_a_neighbours_centre() {
        // Still short of the second tab's centre.
        assert_eq!(reorder_index(1, 159.0, &SLOTS), 0);
        assert_eq!(reorder_index(1, 161.0, &SLOTS), 1);
        assert_eq!(reorder_index(1, 999.0, &SLOTS), 2);
        assert_eq!(reorder_index(3, 49.0, &SLOTS), 0);
    }

    #[test]
    fn stepping_runs_round_the_ends() {
        // Three connections and the empty tab make four stops.
        assert_eq!(step_index(0, 1, 4), 1);
        assert_eq!(step_index(3, 1, 4), 0);
        assert_eq!(step_index(0, -1, 4), 3);
        // The empty tab on its own is the only stop there is.
        assert_eq!(step_index(0, 1, 1), 0);
        assert_eq!(step_index(0, -1, 1), 0);
    }

    #[test]
    fn the_order_settles_after_the_move() {
        // What the strip looks like after tab 1 has been dropped in the
        // middle: the same drag position must not push it on again.
        let moved = [(2, 40.0), (1, 150.0), (3, 240.0)];
        assert_eq!(reorder_index(1, 150.0, &moved), 1);
    }

    fn remote_form(target: &str) -> Form {
        Form {
            host: Host {
                target: target.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// The error a form gives with one of its number fields set.
    fn error_for(set: impl FnOnce(&mut Form)) -> String {
        let mut form = remote_form("box");
        set(&mut form);
        assert!(form.collect().is_none());
        form.error
    }

    #[test]
    fn number_fields_may_be_blank_or_padded() {
        assert_eq!(parse_opt::<u16>(""), Ok(None));
        assert_eq!(parse_opt::<u16>("   "), Ok(None));
        assert_eq!(parse_opt::<u16>(" 42 "), Ok(Some(42)));
        assert_eq!(parse_opt::<u16>("4 2"), Err(()));
        assert_eq!(parse_opt::<u16>("-1"), Err(()));
    }

    #[test]
    fn a_remote_connection_needs_a_target() {
        let mut form = remote_form("   ");
        assert!(form.collect().is_none());
        assert!(form.error.contains("required"), "{}", form.error);
    }

    #[test]
    fn a_complete_form_gives_a_trimmed_host() {
        let mut form = remote_form("  box  ");
        form.host.label = "  Box  ".into();
        form.port = " 2222 ".into();
        form.preset = "9".into();
        form.update_ms = "500".into();
        let host = form.collect().unwrap();
        assert_eq!(host.target, "box");
        assert_eq!(host.label, "Box");
        assert_eq!(host.port, Some(2222));
        assert_eq!(host.preset, Some(9));
        assert_eq!(host.update_ms, Some(500));
        assert_eq!(form.error, "");
    }

    #[test]
    fn ports_must_be_between_1_and_65535() {
        for port in ["0", "65536", "ssh", "-22"] {
            let error = error_for(|f| f.port = port.into());
            assert!(error.starts_with("Port"), "{port}: {error}");
        }
        let mut form = remote_form("box");
        form.port = "65535".into();
        assert_eq!(form.collect().unwrap().port, Some(65535));
    }

    #[test]
    fn presets_must_be_between_0_and_9() {
        for preset in ["10", "x", "-1"] {
            let error = error_for(|f| f.preset = preset.into());
            assert!(error.starts_with("Preset"), "{preset}: {error}");
        }
        let mut form = remote_form("box");
        form.preset = "0".into();
        assert_eq!(form.collect().unwrap().preset, Some(0));
    }

    #[test]
    fn update_rates_must_be_whole_milliseconds() {
        for rate in ["fast", "1.5", "-100"] {
            let error = error_for(|f| f.update_ms = rate.into());
            assert!(error.starts_with("Update rate"), "{rate}: {error}");
        }
    }

    #[test]
    fn a_blank_btop_command_is_saved_as_btop() {
        let mut form = remote_form("box");
        form.host.btop_command = "  ".into();
        assert_eq!(form.collect().unwrap().btop_command, "btop");
    }

    #[test]
    fn local_connections_drop_the_ssh_fields() {
        let mut form = Form {
            host: Host {
                local: true,
                label: "Mine".into(),
                target: "box".into(),
                user: "deploy".into(),
                identity_file: "~/.ssh/id".into(),
                jump_host: "bastion".into(),
                extra_ssh_args: "-v".into(),
                btop_command: "btop --utf-force".into(),
                ..Default::default()
            },
            // Not validated for a local tab, so a stale value is harmless.
            port: "nonsense".into(),
            ..Default::default()
        };
        let host = form.collect().unwrap();
        assert_eq!(
            host,
            Host {
                local: true,
                btop_command: "btop --utf-force".into(),
                ..Default::default()
            }
        );
    }

    #[test]
    fn uptime_is_shown_in_its_two_largest_units() {
        let at = |secs| short_duration(Duration::from_secs(secs));
        assert_eq!(at(0), "0s");
        assert_eq!(at(59), "59s");
        assert_eq!(at(60), "1m 0s");
        assert_eq!(at(3599), "59m 59s");
        assert_eq!(at(3600), "1h 0m");
        assert_eq!(at(3725), "1h 2m");
        assert_eq!(at(90_000), "25h 0m");
    }
}
