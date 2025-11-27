use chrono::{DateTime, Local};
use gdk::keys::constants as key;
use gdk::FrameClockPhase;
use gio::{spawn_blocking, ApplicationFlags}; // Correct import for flags
use glib::{ControlFlow, Propagation}; // Signal return types and frame callbacks
use gtk::prelude::*;
use gtk::{
    glib, Application, ApplicationWindow, Button, CheckButton, CssProvider, DialogFlags, DrawingArea,
    Entry, FileChooserAction, FileChooserDialog, HeaderBar, IMMulticontext, Label, MessageType,
    Orientation, ResponseType, StyleContext, WindowPosition,
};
use pango::{FontDescription, WrapMode};
use quicknote::editor::{apply_editor_command, save_note_to_disk, EditorCommand, EditorState};
use quicknote::persistence::{
    clear_autosave, load_autosave, load_preferences, save_autosave, save_preferences, PersistedPreferences,
};
use quicknote::render_cache::RenderCache;
use quicknote::search::{find_all, MatchKind};
use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

// --- Configuration ---
const WINDOW_WIDTH: i32 = 500;
const WINDOW_HEIGHT: i32 = 350;
const DEFAULT_REFRESH_HZ: f64 = 60.0;
const TEXT_MARGIN: f64 = 18.0;
const CURSOR_WIDTH: f64 = 2.0;
const FG_COLOR: (f64, f64, f64) = (0.804, 0.839, 0.957);
const CURSOR_COLOR: (f64, f64, f64) = (0.960, 0.760, 0.905);
const BG_COLOR: (f64, f64, f64) = (0.117, 0.117, 0.180);
const AUTOSAVE_INTERVAL_SECS: u64 = 20;
const PREF_SAVE_INTERVAL_SECS: u64 = 60;

// --- Styling (Catppuccin Mocha) ---
const CSS_STYLE: &str = r#"
    window {
        background-color: #1e1e2e;
    }
    entry {
        background-color: #1e1e2e;
        color: #cdd6f4;
        border: none;
        font-size: 18px;
        font-weight: bold;
        padding: 15px;
        border-bottom: 2px solid #313244;
        font-family: 'Sans', monospace;
    }
    entry:focus {
        border-bottom: 2px solid #89b4fa;
        box-shadow: none;
    }
    textview {
        background-color: #1e1e2e;
        color: #a6adc8;
        font-family: 'Sans', monospace;
        font-size: 16px;
    }
    text {
        background-color: #1e1e2e;
        color: #a6adc8;
    }
    label {
        color: #f38ba8;
        font-size: 12px;
        padding-bottom: 5px;
    }
    .dim-label {
        color: #6c7086;
        font-size: 11px;
    }
    .status-bar {
        color: #94e2d5;
        font-size: 12px;
    }
"#;

#[derive(Default, Clone)]
struct SaveMetadata {
    path: Option<PathBuf>,
    timestamp: Option<DateTime<Local>>,
    revision: u64,
}

impl SaveMetadata {
    fn record_success(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.timestamp = Some(Local::now());
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Default)]
struct StatusSnapshot {
    last_generation: Option<u64>,
    last_dirty: Option<bool>,
    last_metadata_revision: Option<u64>,
}

#[derive(Clone, Copy)]
enum SaveIntent {
    KeepOpen,
    CloseWindow,
}

struct FrameSyncState {
    target_hz: f64,
    last_frame_time_us: Option<i64>,
    pending_frame_time_us: Option<i64>,
    pending_instant: Option<Instant>,
    last_latency_ms: Option<f64>,
    smoothed_latency_ms: Option<f64>,
}

impl FrameSyncState {
    fn new(target_hz: f64) -> Self {
        Self {
            target_hz,
            last_frame_time_us: None,
            pending_frame_time_us: None,
            pending_instant: None,
            last_latency_ms: None,
            smoothed_latency_ms: None,
        }
    }

    fn note_input(&mut self, frame_time_us: Option<i64>) {
        if let Some(ft) = frame_time_us {
            self.pending_frame_time_us = Some(ft);
        } else {
            self.pending_instant = Some(Instant::now());
        }
    }

    fn measure_frame_rate(&mut self, clock: &gdk::FrameClock) -> f64 {
        let frame_time = clock.frame_time();
        let fps = if let Some(previous) = self.last_frame_time_us {
            let delta = frame_time - previous;
            if delta > 0 {
                1_000_000.0 / delta as f64
            } else {
                self.target_hz
            }
        } else {
            self.target_hz
        };
        self.last_frame_time_us = Some(frame_time);
        fps
    }

    fn update_latency(&mut self, current_frame_time_us: i64) {
        let latency_ms = if let Some(pending_frame) = self.pending_frame_time_us.take() {
            ((current_frame_time_us - pending_frame).max(0) as f64) / 1000.0
        } else if let Some(instant) = self.pending_instant.take() {
            instant.elapsed().as_secs_f64() * 1000.0
        } else {
            return;
        };

        self.last_latency_ms = Some(latency_ms);
        let alpha = 0.3; // smoothing factor for display stability
        self.smoothed_latency_ms = Some(match self.smoothed_latency_ms {
            Some(previous) => previous + alpha * (latency_ms - previous),
            None => latency_ms,
        });
    }

    fn format_status(&self, actual_hz: f64) -> String {
        if let Some(lag) = self.smoothed_latency_ms.or(self.last_latency_ms) {
            format!(
                "Target {:.2} Hz | Actual {:.2} Hz | Input lag {:.2} ms",
                self.target_hz, actual_hz, lag
            )
        } else {
            format!(
                "Target {:.2} Hz | Actual {:.2} Hz | Waiting for input",
                self.target_hz, actual_hz
            )
        }
    }
}

fn request_frame<W: IsA<gtk::Widget>>(widget: &W, frame_state: &Rc<RefCell<FrameSyncState>>) {
    if let Some(clock) = widget.frame_clock() {
        {
            let mut state = frame_state.borrow_mut();
            state.note_input(Some(clock.frame_time()));
        }
        clock.request_phase(FrameClockPhase::BEFORE_PAINT);
    } else {
        frame_state.borrow_mut().note_input(None);
    }
}

fn flush_display() {
    if let Some(display) = gdk::Display::default() {
        display.flush();
    }
}

fn detect_refresh_rate() -> f64 {
    gdk::Display::default()
        .and_then(|display| display.primary_monitor())
        .map(|monitor| {
            let mhz = monitor.refresh_rate();
            if mhz > 0 {
                mhz as f64 / 1000.0
            } else {
                DEFAULT_REFRESH_HZ
            }
        })
        .unwrap_or(DEFAULT_REFRESH_HZ)
}

fn main() {
    // 1. Initialize GTK
    let application = Application::new(
        Some("com.github.quicknote"), // Internal AppID
        ApplicationFlags::FLAGS_NONE,
    );

    // 2. UI Setup on Activate
    application.connect_activate(|app| {
        build_ui(app);
    });

    // 3. Run
    application.run();
}

fn build_ui(app: &Application) {
    // Crucial for Hyprland window rules to match "class:quicknote"
    glib::set_prgname(Some("quicknote"));

    // Load CSS
    let provider = CssProvider::new();
    provider
        .load_from_data(CSS_STYLE.as_bytes())
        .expect("Failed to load CSS");
    StyleContext::add_provider_for_screen(
        &gdk::Screen::default().expect("Error initializing gtk css provider."),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // Window Setup
    let window = ApplicationWindow::new(app);
    window.set_app_paintable(true);
    window.connect_realize(|win| {
        if let Some(gdk_window) = win.window() {
            gdk_window.set_event_compression(false);
        }
    });
    window.set_title("QuickNote");
    window.set_default_size(WINDOW_WIDTH, WINDOW_HEIGHT);
    window.set_position(WindowPosition::Center);

    let header = HeaderBar::new();
    header.set_title(Some("QuickNote"));
    header.set_show_close_button(true);
    window.set_titlebar(Some(&header));

    let save_close_button = Button::with_label("Save & Close");
    save_close_button.set_tooltip_text(Some("Ctrl+Enter"));
    header.pack_end(&save_close_button);

    let save_button = Button::with_label("Save");
    save_button.set_tooltip_text(Some("Ctrl+S"));
    header.pack_end(&save_button);
    header.pack_end(&copy_button);

    let copy_button = Button::with_label("Copy");

    // Layout Container
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&vbox);

    // Title Input
    let title_entry = Entry::new();
    title_entry.set_placeholder_text(Some("Title..."));
    let title_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    title_box.pack_start(&title_entry, true, true, 0);
    vbox.pack_start(&title_box, false, false, 0);

    // Content Surface (custom renderer inside a ScrolledWindow)
    let scrolled_window =
        gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scrolled_window.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

    let editor_surface = DrawingArea::new();
    editor_surface.set_hexpand(true);
    editor_surface.set_vexpand(true);
    editor_surface.set_can_focus(true);
    editor_surface.set_focus_on_click(false);
    editor_surface.add_events(
        gdk::EventMask::KEY_PRESS_MASK
            | gdk::EventMask::KEY_RELEASE_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::POINTER_MOTION_MASK,
    );

    let editor_state = Rc::new(RefCell::new(EditorState::new()));
    let font_description = Rc::new(FontDescription::from_string("monospace 16"));
    let im_context = Rc::new(IMMulticontext::new());
    im_context.set_use_preedit(false);
    let render_cache = Rc::new(RefCell::new(RenderCache::new()));

    {
        let im_focus = im_context.clone();
        editor_surface.connect_focus_in_event(move |_, _| {
            im_focus.focus_in();
            Propagation::Proceed
        });
    }

    {
        let im_focus = im_context.clone();
        editor_surface.connect_focus_out_event(move |_, _| {
            im_focus.focus_out();
            Propagation::Proceed
        });
    }

    {
        let im_for_realize = im_context.clone();
        editor_surface.connect_realize(move |widget| {
            if let Some(gdk_window) = widget.window() {
                im_for_realize.set_client_window(Some(&gdk_window));
            }
        });
    }

    {
        let editor_state = editor_state.clone();
        let font_description = font_description.clone();
        let render_cache = render_cache.clone();
        editor_surface.connect_draw(move |widget, cr| {
            let allocation = widget.allocation();
            cr.set_source_rgb(BG_COLOR.0, BG_COLOR.1, BG_COLOR.2);
            cr.rectangle(
                0.0,
                0.0,
                f64::from(allocation.width().max(0)),
                f64::from(allocation.height().max(0)),
            );
            let _ = cr.fill();

            let usable_width = (allocation.width() as f64 - (TEXT_MARGIN * 2.0)).max(1.0);
            let mut state = editor_state.borrow_mut();
            let generation = state.render_generation();
            let cursor_index = state.cursor_byte_index() as i32;
            let needs_rebuild = {
                let cache = render_cache.borrow();
                cache.needs_rebuild(generation, usable_width)
            };
            let text_guard = if needs_rebuild {
                Some(state.render_text())
            } else {
                None
            };
            let text_slice = text_guard.as_ref().map(|snapshot| snapshot.as_str());
            drop(state);

            let prepared = render_cache.borrow_mut().prepare(
                widget,
                &font_description,
                text_slice,
                usable_width,
                cursor_index,
                generation,
                FG_COLOR,
            );

            let desired_height =
                ((prepared.content_height + TEXT_MARGIN * 2.0).ceil() as i32).max(WINDOW_HEIGHT);
            widget.set_size_request(-1, desired_height);

            cr.save().ok();
            let _ = cr.set_source_surface(&prepared.surface, TEXT_MARGIN, TEXT_MARGIN);
            let _ = cr.paint();
            cr.restore().ok();

            cr.set_source_rgb(CURSOR_COLOR.0, CURSOR_COLOR.1, CURSOR_COLOR.2);
            cr.rectangle(
                TEXT_MARGIN + prepared.cursor.x,
                TEXT_MARGIN + prepared.cursor.y,
                CURSOR_WIDTH,
                prepared.cursor.height,
            );
            let _ = cr.fill();

            Propagation::Proceed
        });
    }

    {
        let editor_state = editor_state.clone();
        let font_description = font_description.clone();
        editor_surface.connect_button_press_event(move |widget, event| {
            widget.grab_focus();
            let scale = pango::SCALE as f64;
            let allocation = widget.allocation();
            let usable_width = (allocation.width() as f64 - (TEXT_MARGIN * 2.0)).max(0.0);
            let pointer_x = ((event.position().0 - TEXT_MARGIN).max(0.0) * scale) as i32;
            let pointer_y = ((event.position().1 - TEXT_MARGIN).max(0.0) * scale) as i32;

            let text_snapshot = {
                let mut state = editor_state.borrow_mut();
                state.render_text()
            };

            let caret_target = {
                let layout = widget.create_pango_layout(Some(text_snapshot.as_str()));
                layout.set_font_description(Some(&font_description));
                layout.set_wrap(WrapMode::WordChar);
                layout.set_spacing(3 * pango::SCALE);
                layout.set_width((usable_width * scale) as i32);
                let (success, index, trailing) = layout.xy_to_index(pointer_x, pointer_y);
                if success {
                    (index + trailing) as usize
                } else {
                    text_snapshot.len()
                }
            };

            editor_state
                .borrow_mut()
                .set_cursor_from_byte(caret_target.min(text_snapshot.len()));

            widget.queue_draw();
            Propagation::Stop
        });
    }

    scrolled_window.add(&editor_surface);
    vbox.pack_start(&scrolled_window, true, true, 0);

    // Status Label (User feedback)
    let status_label = Label::new(None);
    status_label.set_xalign(0.0);
    status_label.set_line_wrap(true);
    status_label.set_lines(2);
    vbox.pack_start(&status_label, false, false, 0);

    let feedback_label = Label::new(None);
    feedback_label.set_xalign(0.0);
    feedback_label.style_context().add_class("dim-label");
    vbox.pack_start(&feedback_label, false, false, 0);

    // Latency/Frame telemetry
    let latency_label = Label::new(None);
    latency_label.set_xalign(0.0);
    vbox.pack_start(&latency_label, false, false, 0);

    let save_metadata = Rc::new(RefCell::new(SaveMetadata::default()));
    let status_snapshot = Rc::new(RefCell::new(StatusSnapshot::default()));
    let status_dirty = Rc::new(Cell::new(true));

    {
        let entry = title_entry.clone();
        let editor = editor_state.clone();
        let status = status_label.clone();
        let feedback = feedback_label.clone();
        let metadata = save_metadata.clone();
        let snapshot = status_snapshot.clone();
        let status_dirty_flag = status_dirty.clone();
        let window_ref = window.clone();
        save_button.connect_clicked(move |_| {
            trigger_save(
                &entry,
                &editor,
                &status,
                &feedback,
                &metadata,
                &snapshot,
                &status_dirty_flag,
                &window_ref,
                SaveIntent::KeepOpen,
            );
        });
    }

    {
        let entry = title_entry.clone();
        let editor = editor_state.clone();
        let status = status_label.clone();
        let feedback = feedback_label.clone();
        let metadata = save_metadata.clone();
        let snapshot = status_snapshot.clone();
        let status_dirty_flag = status_dirty.clone();
        let window_ref = window.clone();
        save_close_button.connect_clicked(move |_| {
            trigger_save(
                &entry,
                &editor,
                &status,
                &feedback,
                &metadata,
                &snapshot,
                &status_dirty_flag,
                &window_ref,
                SaveIntent::CloseWindow,
            );
        });
    }

    // --- Frame Clock Telemetry ---
    let refresh_hz = detect_refresh_rate();
    let frame_state = Rc::new(RefCell::new(FrameSyncState::new(refresh_hz)));
    let initial_status = {
        let state = frame_state.borrow();
        state.format_status(refresh_hz)
    };
    latency_label.set_text(&initial_status);

    refresh_document_status(
        &editor_state,
        &status_label,
        &save_metadata,
        &status_snapshot,
        true,
    );
    status_dirty.set(false);

    {
        let editor_state_status = editor_state.clone();
        let status_label_status = status_label.clone();
        let save_metadata_status = save_metadata.clone();
        let status_snapshot_status = status_snapshot.clone();
        let status_dirty_timer = status_dirty.clone();
        glib::timeout_add_local(Duration::from_millis(350), move || {
            if status_dirty_timer.replace(false) {
                refresh_document_status(
                    &editor_state_status,
                    &status_label_status,
                    &save_metadata_status,
                    &status_snapshot_status,
                    false,
                );
            }
            ControlFlow::Continue
        });
    }

    // Title enter -> focus editor
    let editor_surface_for_focus = editor_surface.clone();
    title_entry.connect_activate(move |_| {
        editor_surface_for_focus.grab_focus();
    });

    // Key handling + IME commits
    {
        let editor_state = editor_state.clone();
        let frame_state = frame_state.clone();
        let im_context_keys = im_context.clone();
        let status_dirty_keys = status_dirty.clone();
        editor_surface.connect_key_press_event(move |widget, event| {
            if im_context_keys.filter_keypress(event) {
                request_frame(widget, &frame_state);
                widget.queue_draw();
                flush_display();
                status_dirty_keys.set(true);
                return Propagation::Stop;
            }

            let mut handled = false;
            {
                let mut state = editor_state.borrow_mut();
                match event.keyval() {
                    key::Return | key::KP_Enter => {
                        apply_editor_command(&mut state, EditorCommand::InsertNewline);
                        handled = true;
                    }
                    key::BackSpace => {
                        apply_editor_command(&mut state, EditorCommand::DeleteBackward);
                        handled = true;
                    }
                    key::Delete => {
                        apply_editor_command(&mut state, EditorCommand::DeleteForward);
                        handled = true;
                    }
                    key::Left => {
                        apply_editor_command(&mut state, EditorCommand::MoveLeft);
                        handled = true;
                    }
                    key::Right => {
                        apply_editor_command(&mut state, EditorCommand::MoveRight);
                        handled = true;
                    }
                    key::Up => {
                        apply_editor_command(&mut state, EditorCommand::MoveUp);
                        handled = true;
                    }
                    key::Down => {
                        apply_editor_command(&mut state, EditorCommand::MoveDown);
                        handled = true;
                    }
                    key::Home => {
                        apply_editor_command(&mut state, EditorCommand::MoveLineStart);
                        handled = true;
                    }
                    key::End => {
                        apply_editor_command(&mut state, EditorCommand::MoveLineEnd);
                        handled = true;
                    }
                    key::Tab => {
                        apply_editor_command(&mut state, EditorCommand::InsertTab);
                        handled = true;
                    }
                    _ => {}
                }
            }

            if handled {
                request_frame(widget, &frame_state);
                widget.queue_draw();
                flush_display();
                status_dirty_keys.set(true);
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }

    {
        let im_context_release = im_context.clone();
        editor_surface.connect_key_release_event(move |_, event| {
            if im_context_release.filter_keypress(event) {
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
    }

    {
        let editor_state = editor_state.clone();
        let frame_state = frame_state.clone();
        let surface = editor_surface.clone();
        let status_dirty_commit = status_dirty.clone();
        im_context.connect_commit(move |_, text| {
            if text.is_empty() {
                return;
            }
            {
                let mut state = editor_state.borrow_mut();
                state.insert_text(text);
            }
            request_frame(&surface, &frame_state);
            surface.queue_draw();
            flush_display();
            status_dirty_commit.set(true);
        });
    }

    // Frame-clock driven telemetry updates
    let frame_state_for_tick = frame_state.clone();
    let latency_label_for_tick = latency_label.clone();
    editor_surface.add_tick_callback(move |widget, clock| {
        let mut state = frame_state_for_tick.borrow_mut();
        let actual_hz = state.measure_frame_rate(clock);
        state.update_latency(clock.frame_time());
        let status_text = state.format_status(actual_hz);
        drop(state);
        latency_label_for_tick.set_text(&status_text);
        widget.queue_draw();
        flush_display();
        ControlFlow::Continue
    });

    // 2. Global Key Events (Esc to Quit + Save combos)
    let title_entry_clone = title_entry.clone();
    let editor_state_clone = editor_state.clone();
    let window_clone = window.clone();
    let status_label_clone = status_label.clone();
    let feedback_label_clone = feedback_label.clone();
    let metadata_clone = save_metadata.clone();
    let snapshot_clone = status_snapshot.clone();
    let status_dirty_clone = status_dirty.clone();

    window.connect_key_press_event(move |win, event| {
        let keyval = event.keyval();
        let state = event.state();

        if keyval == key::Escape {
            win.close();
            return Propagation::Stop;
        }

        if state.contains(gdk::ModifierType::CONTROL_MASK) {
            match keyval {
                key::q => {
                    win.close();
                    return Propagation::Stop;
                }
                key::Return => {
                    trigger_save(
                        &title_entry_clone,
                        &editor_state_clone,
                        &status_label_clone,
                        &feedback_label_clone,
                        &metadata_clone,
                        &snapshot_clone,
                        &status_dirty_clone,
                        &window_clone,
                        SaveIntent::CloseWindow,
                    );
                    return Propagation::Stop;
                }
                key::s => {
                    trigger_save(
                        &title_entry_clone,
                        &editor_state_clone,
                        &status_label_clone,
                        &feedback_label_clone,
                        &metadata_clone,
                        &snapshot_clone,
                        &status_dirty_clone,
                        &window_clone,
                        SaveIntent::KeepOpen,
                    );
                    return Propagation::Stop;
                }
                _ => {}
            }
        }

        Propagation::Proceed
    });

    window.show_all();
    title_entry.grab_focus();
}

#[allow(clippy::too_many_arguments)]
fn trigger_save(
    entry: &Entry,
    editor: &Rc<RefCell<EditorState>>,
    status_label: &Label,
    feedback_label: &Label,
    metadata: &Rc<RefCell<SaveMetadata>>,
    snapshot: &Rc<RefCell<StatusSnapshot>>,
    status_dirty: &Rc<Cell<bool>>,
    window: &ApplicationWindow,
    intent: SaveIntent,
) {
    let title_text = entry.text().to_string();
    let (content_text, snapshot_generation) = {
        let state = editor.borrow();
        (state.text_snapshot(), state.render_generation())
    };
    feedback_label.set_text("Saving…");

    #[allow(deprecated)]
    let (sender, receiver) =
        glib::MainContext::channel::<(Result<PathBuf, String>, u64)>(glib::Priority::default());
    spawn_blocking(move || {
        let result = save_note_to_disk(&title_text, content_text).map_err(|err| err.to_string());
        let _ = sender.send((result, snapshot_generation));
    });

    let editor_clone = editor.clone();
    let status_label_clone = status_label.clone();
    let feedback_clone = feedback_label.clone();
    let metadata_clone = metadata.clone();
    let snapshot_clone = snapshot.clone();
    let window_clone = window.clone();
    let status_dirty_clone = status_dirty.clone();
    let intent_copy = intent;

    receiver.attach(None, move |(result, generation)| {
        match result {
            Ok(path) => {
                {
                    let mut state = editor_clone.borrow_mut();
                    if state.render_generation() == generation {
                        state.mark_clean();
                    }
                }
                {
                    metadata_clone.borrow_mut().record_success(path.clone());
                }
                refresh_document_status(
                    &editor_clone,
                    &status_label_clone,
                    &metadata_clone,
                    &snapshot_clone,
                    true,
                );
                status_dirty_clone.set(false);
                feedback_clone.set_text(&format!("Saved to {}", short_display_path(&path)));
                if matches!(intent_copy, SaveIntent::CloseWindow) {
                    window_clone.close();
                }
            }
            Err(err) => {
                feedback_clone.set_text(&format!("Save failed: {err}"));
                refresh_document_status(
                    &editor_clone,
                    &status_label_clone,
                    &metadata_clone,
                    &snapshot_clone,
                    true,
                );
                status_dirty_clone.set(false);
            }
        }
        ControlFlow::Break
    });
}

fn refresh_document_status(
    editor: &Rc<RefCell<EditorState>>,
    label: &Label,
    metadata: &Rc<RefCell<SaveMetadata>>,
    snapshot: &Rc<RefCell<StatusSnapshot>>,
    force: bool,
) {
    let (generation, dirty) = {
        let state = editor.borrow();
        (state.render_generation(), state.is_dirty())
    };
    let revision = metadata.borrow().revision;

    let should_update = {
        let mut cached = snapshot.borrow_mut();
        let needs = force
            || cached.last_generation != Some(generation)
            || cached.last_dirty != Some(dirty)
            || cached.last_metadata_revision != Some(revision);
        if needs {
            cached.last_generation = Some(generation);
            cached.last_dirty = Some(dirty);
            cached.last_metadata_revision = Some(revision);
        }
        needs
    };

    if !should_update {
        return;
    }

    let stats = editor.borrow().document_stats();
    let mut text = format!(
        "{} lines • {} words • {} chars",
        stats.lines, stats.words, stats.characters
    );
    if dirty {
        text.push_str(" • unsaved changes");
    } else {
        text.push_str(" • up to date");
    }

    let meta = metadata.borrow();
    if let Some(path) = &meta.path {
        text.push_str(" • ");
        text.push_str(&short_display_path(path));
    }

    if let Some(timestamp) = meta.timestamp.as_ref() {
        text.push_str(&format!(" @ {}", timestamp.format("%H:%M:%S")));
    }

    label.set_text(&text);
}

fn short_display_path(path: &Path) -> String {
    if let Ok(home) = env::var("HOME") {
        let home_path = Path::new(&home);
        if let Ok(stripped) = path.strip_prefix(home_path) {
            let mut short = String::from("~");
            if !stripped.as_os_str().is_empty() {
                short.push('/');
                short.push_str(&stripped.to_string_lossy());
            }
            return short;
        }
    }
    path.display().to_string()
}
